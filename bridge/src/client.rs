//! The bridge's connection to the session server, and how a snapshot reaches the game.

use crate::mailbox::{
    Mailbox, NAME_ORDER_BYTES, NameOrder, ObjectsOut, PING_BYTES, PingText, REMOTE_SLOT_COUNT,
    REMOTE_SLOTS, RemoteSlot, RingCoin, RingInteraction,
};
use crate::objects::ObjectNews;
use crate::ram::ProcessMemory;
use crate::text;
use b3313_protocol::metrics::{LinkMeter, LinkReport};
use b3313_protocol::secure::{
    Binding, Channel, Initiator, Key, PublicKey, Salt, Token, derive_key,
};
use b3313_protocol::{
    Ack, ChatLine, Claim, Coin, DecodeError, Hit, HitKind, Hurt, Inbox, Interaction,
    MAX_COIN_VALUE, MAX_COINS_PER_PACKET, MAX_DATAGRAM_SIZE, MAX_HITS_PER_PACKET,
    MAX_INTERACTIONS_PER_PACKET, MAX_STARS_PER_PACKET, Message, Mode, Name, ObjectState, Outbox,
    Outfit, PROTOCOL_VERSION, Packet, Ping, PlayerId, PlayerState, PlayerUpdate, Progress,
    RejectReason, RemoveReason, RosterEntry, Rules, Sighting, Star, StarNews, Stream, Terms, Timer,
    UNCOUNTED_COIN, Whereabouts, WorldInputs, game, is_oversized_datagram,
};
use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// How long to keep asking to join before giving up.
pub const JOIN_TIMEOUT: Duration = Duration::from_secs(10);
const HELLO_INTERVAL: Duration = Duration::from_millis(250);
const PING_INTERVAL: Duration = Duration::from_secs(1);
/// Pings older than this many are taken as lost and forgotten.
const PINGS_IN_FLIGHT: usize = 8;
/// How often `poll` checks the socket while it waits. Not a socket timeout: on Windows those round
/// up to the 15.6 ms system timer, which turned a 33 ms wait into 47.
const POLL_STEP: Duration = Duration::from_millis(1);
/// The server sends a snapshot every tick, so this much silence means it is gone.
const SERVER_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a join waits on, once refused outside the handshake (`is_unproven_refusal`), for
/// an Accept that says otherwise: nobody seals such a refusal, and anyone who can send from the
/// server's address could have sent one. The server's own answer comes within a round trip,
/// and a refusal it means is told when the wait is over.
const REFUSAL_SETTLES: Duration = Duration::from_millis(1500);
/// How often, at most, the bridge tells the server how far it has taken the events it sends
/// again until told: as often as the server sends them again, once a tick.
const ACK_INTERVAL: Duration = b3313_protocol::TICK_INTERVAL;

/// The game slot that shows player `other`, as seen by player `me`, who has no slot of their own.
///
/// Stable while both stay connected, so a puppet does not jump between slots.
#[must_use]
pub fn slot_for(me: PlayerId, other: PlayerId) -> Option<RemoteSlot> {
    match other.get().cmp(&me.get()) {
        std::cmp::Ordering::Less => RemoteSlot::new(other.get()),
        std::cmp::Ordering::Equal => None,
        std::cmp::Ordering::Greater => RemoteSlot::new(other.get() - 1),
    }
}

/// The player that game slot `slot` shows, as seen by player `me`: the reverse of `slot_for`.
#[must_use]
pub fn player_for(me: PlayerId, slot: RemoteSlot) -> Option<PlayerId> {
    if slot.index() < me.get() {
        PlayerId::new(slot.index())
    } else {
        PlayerId::new(slot.index() + 1)
    }
}

/// The farthest from the origin along any axis a player shown in the game may be. Super Mario
/// 64's levels end at 8192 units, and B3313's scaled ones not many times farther, so this is
/// far beyond any level. The game turns a player's place on its screen into whole numbers for
/// their name tag, and on its processor a float too large for that conversion stops the game:
/// a state from another player's bridge, which may send anything, is shown only within this.
const FARTHEST_SHOWN: f32 = 1.0e6;

/// Whether `state` is one the game may be given to show: its place is a number, and within
/// `FARTHEST_SHOWN` on every axis.
fn may_show(state: &PlayerState) -> bool {
    Whereabouts::of(state)
        .position
        .iter()
        .all(|value| value.abs() <= FARTHEST_SHOWN)
}

/// A player is written again after this many draws even if nothing about them changed: a
/// game whose slots were cleared under the bridge, as when its lease ran out while the PC
/// slept, has everyone back within a second.
const REFRESH_DRAWS: u8 = 60;

/// What a remote slot was last given, and how many draws ago.
#[derive(Clone, Copy, Debug)]
struct Shown {
    state: PlayerState,
    draws_since: u8,
}

/// What each remote slot shows, so departures can be cleared, and a player who has not
/// changed since the last draw is not written into the game again: each write is four calls
/// into the emulator's process, sixty times a second for every player.
#[derive(Debug, Default)]
pub struct ShownPlayers([Option<Shown>; REMOTE_SLOT_COUNT]);

impl ShownPlayers {
    fn slots(&self) -> impl Iterator<Item = RemoteSlot> + '_ {
        (0..REMOTE_SLOTS)
            .zip(self.0)
            .filter_map(|(index, shown)| shown.and(RemoteSlot::new(index)))
    }
}

/// Writes every player in a snapshot into the game, and clears slots of players who left. A
/// player whose state the game may not be given (`may_show`) is shown as one who left.
///
/// # Errors
/// Fails if the game's memory cannot be written.
pub fn apply_snapshot<M: ProcessMemory>(
    mailbox: &Mailbox<M>,
    me: PlayerId,
    players: &[(PlayerId, PlayerState)],
    shown: &mut ShownPlayers,
) -> io::Result<()> {
    let mut present = ShownPlayers::default();
    for (other, state) in players.iter().filter(|(_, state)| may_show(state)) {
        let Some(slot) = slot_for(me, *other) else {
            continue;
        };
        let index = usize::from(slot.index());
        let now_shown = match shown.0.get(index).copied().flatten() {
            Some(last) if last.state == *state && last.draws_since < REFRESH_DRAWS => Shown {
                draws_since: last.draws_since + 1,
                ..last
            },
            _ => {
                mailbox.write_remote_player(slot, state)?;
                Shown {
                    state: *state,
                    draws_since: 0,
                }
            }
        };
        if let Some(entry) = present.0.get_mut(index) {
            *entry = Some(now_shown);
        }
    }
    for slot in shown.slots() {
        let is_present = present.0.get(usize::from(slot.index()));
        if is_present.is_none_or(Option::is_none) {
            mailbox.clear_remote_player(slot)?;
        }
    }
    *shown = present;
    Ok(())
}

/// Removes every player this bridge put into the game.
///
/// # Errors
/// Fails if the game's memory cannot be written.
pub fn clear_all<M: ProcessMemory>(
    mailbox: &Mailbox<M>,
    shown: &mut ShownPlayers,
) -> io::Result<()> {
    for slot in shown.slots() {
        mailbox.clear_remote_player(slot)?;
    }
    *shown = ShownPlayers::default();
    Ok(())
}

/// The remote slots in the order the game is to put names over their Marios, nearest first, as
/// the mailbox's `nameOrder` has them: the players in the local Mario's level and area, at
/// `here`, by how near, then everyone else and the empty slots in the slots' order. Each slot
/// is its number plus one. With no state of the local Mario, the slots' own order.
#[must_use]
pub fn name_order(
    me: PlayerId,
    here: Option<&PlayerState>,
    players: &[(PlayerId, PlayerState)],
) -> NameOrder {
    let mut distances = [f32::INFINITY; REMOTE_SLOT_COUNT];
    if let Some(here) = here.map(Whereabouts::of) {
        for (other, state) in players {
            let distance = here.distance_to(&Whereabouts::of(state));
            let slot = slot_for(me, *other).map(|slot| usize::from(slot.index()));
            if let (Some(distance), Some(entry)) =
                (distance, slot.and_then(|at| distances.get_mut(at)))
            {
                // A place that is no number is nowhere near.
                *entry = if distance.is_nan() {
                    f32::INFINITY
                } else {
                    distance
                };
            }
        }
    }
    let mut slots: Vec<(f32, u8)> = distances.into_iter().zip(0..REMOTE_SLOTS).collect();
    // Stable, so that slots as near, as those far off, keep their own order.
    slots.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut order = [0; NAME_ORDER_BYTES];
    for (entry, (_, slot)) in order.iter_mut().zip(slots) {
        *entry = slot + 1;
    }
    order
}

/// How seldom the game is given the order of names again while it changes: players at about
/// the same distance would otherwise swap names in the game at every frame.
const NAME_ORDER_EVERY: Duration = Duration::from_millis(250);
/// How often it is given again though nothing changed, for a game that was reset.
const NAME_ORDER_REFRESH: Duration = Duration::from_secs(5);

/// The order of names the game was last given, and when.
#[derive(Debug, Default)]
pub struct NamesTold(Option<(NameOrder, Instant)>);

impl NamesTold {
    /// Gives the game the order of names for the players as they are now, if it changed and
    /// was not given a moment ago, or was given long ago.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn tell<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        order: NameOrder,
        now: Instant,
    ) -> io::Result<()> {
        let is_due = self.0.is_none_or(|(told, at)| {
            let since = now.saturating_duration_since(at);
            since >= NAME_ORDER_REFRESH || (told != order && since >= NAME_ORDER_EVERY)
        });
        if is_due {
            mailbox.write_name_order(&order)?;
            self.0 = Some((order, now));
        }
        Ok(())
    }
}

/// The most milliseconds the game's list shows for a round trip, which fills its field.
const PING_MOST: u128 = 999;

/// The player's round trip as the game's list of players shows it: whole milliseconds, at
/// most `PING_MOST`, or nothing before one is known.
#[must_use]
pub fn ping_text(round_trip: Option<Duration>) -> PingText {
    let shown = round_trip.map(|took| took.as_millis().min(PING_MOST).to_string());
    text::field::<PING_BYTES>(shown.as_deref().unwrap_or_default())
}

/// The round trip the game was last given to show, as text.
#[derive(Debug, Default)]
pub struct PingTold(Option<PingText>);

impl PingTold {
    /// Gives the game the player's round trip, if it is not what the game shows already.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn tell<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        round_trip: Option<Duration>,
    ) -> io::Result<()> {
        let text = ping_text(round_trip);
        if self.0 != Some(text) {
            mailbox.write_ping(&text)?;
            self.0 = Some(text);
        }
        Ok(())
    }
}

/// Every other player's state at one server tick.
#[derive(Debug)]
pub struct Snapshot {
    pub arrived: Instant,
    /// Everyone else in the session, one bit each; players elsewhere get no state every tick.
    pub present: u16,
    pub players: Vec<PlayerUpdate>,
}

/// What the server sent since the last poll.
#[derive(Debug, Default)]
pub struct Received {
    /// Snapshots of everyone else newer than any before them, oldest first. Each is given to
    /// the interpolator, not only the newest: a player elsewhere is in one only now and then,
    /// and a burst after a delay would leave gaps in everyone's path.
    pub snapshots: Vec<Snapshot>,
    /// The session's world, once it has one.
    pub world: Option<Box<WorldInputs>>,
    /// Hits on this player that the server accepted, each once, oldest first.
    pub hurts: Vec<Hurt>,
    /// Set if the server removed this player from the session.
    pub removed: Option<RemoveReason>,
    /// What the server said about the objects where this player is.
    pub objects: Option<ObjectNews>,
    /// The session's progress, if the server sent it.
    pub progress: Option<Box<Progress>>,
    /// Coins other players in this level collected, each once, oldest first.
    pub coins: Vec<RingCoin>,
    /// Everyone in the session with their roles and names, if the server sent it.
    pub roster: Option<Vec<RosterEntry>>,
    /// Chat lines for this player, each once, oldest first.
    pub said: Vec<ChatLine>,
    /// What the session allows, if the server sent it.
    pub rules: Option<Rules>,
    /// Places other players marked, as the server sent them: each comes more than once.
    pub pings: Vec<Ping>,
    /// The game the session plays, or that none is, if the server sent it.
    pub mode: Option<Option<Mode>>,
    /// The session's timer and each player's stars since it was reset, if the server sent it.
    pub timer: Option<Timer>,
}

#[derive(Debug)]
pub struct Connection {
    socket: UdpSocket,
    player: PlayerId,
    /// What the server gave this player as they joined, for their bridge to show if it joins
    /// again; never sent anywhere else.
    token: Token,
    /// The token of the connection before this one, if this one is joining again: shown in
    /// the introduction, so the server knows the player.
    returning: Option<Token>,
    /// Whether the server's roster has listed this player, so that it took the introduction
    /// and the token is this connection's own from now on.
    listed: bool,
    /// The key the server proved it holds in the handshake.
    server_key: PublicKey,
    /// Seals every packet sent and opens every packet received after the handshake.
    channel: Channel,
    sequence: u32,
    last_heard: Instant,
    /// Snapshot ticks arrive in order unless lost, so the meter's losses are the server's.
    meter: LinkMeter,
    /// Pings awaiting a Pong, oldest first.
    pings: VecDeque<(u32, Instant)>,
    next_ping: u32,
    last_ping: Option<Instant>,
    /// The round trip the latest ping answered took.
    round_trip: Option<Duration>,
    /// Hits landed, each sent until the server acknowledges it; and which hurts have been taken,
    /// so repeats are dropped.
    hits: Outbox<Hit>,
    hurts: Inbox,
    /// The objects others' games run that this Mario attacked or picked up.
    interactions: Outbox<Interaction>,
    /// Coins this Mario collected, and others' coins.
    coins: Outbox<Coin>,
    coins_collected: Inbox,
    /// What this player typed, and the chat lines for them.
    says: Outbox<(u16, Message)>,
    said: Inbox,
    /// Stars this game came to know of, each sent until the server has it.
    stars: Outbox<StarNews>,
    /// The streams of events from the server taken since they were last acknowledged.
    acks_due: AcksDue,
}

/// The streams whose events the bridge has taken and has yet to tell the server of, and when
/// it last told it: one `Acks` names them all, at most once an `ACK_INTERVAL`. One for each
/// packet the server sends again would cost a packet for every one, many a tick in a busy
/// session, beyond what the server takes from a bridge.
#[derive(Debug, Default)]
struct AcksDue {
    streams: Vec<Stream>,
    last: Option<Instant>,
}

impl AcksDue {
    fn note(&mut self, stream: Stream) {
        if !self.streams.contains(&stream) {
            self.streams.push(stream);
        }
    }

    /// The streams to acknowledge `now`, if any are and it is time to.
    fn take(&mut self, now: Instant) -> Vec<Stream> {
        let is_soon =
            (self.last).is_some_and(|last| now.saturating_duration_since(last) < ACK_INTERVAL);
        if self.streams.is_empty() || is_soon {
            return Vec::new();
        }
        self.last = Some(now);
        std::mem::take(&mut self.streams)
    }
}

/// Which of a name's `addresses` to join at: the first IPv4 one, if it has any. A server
/// listens on IPv4 unless told otherwise, and a name may put an IPv6 address first, as
/// Windows does for `localhost`, where that server hears nothing.
fn preferred(addresses: &[SocketAddr]) -> Option<SocketAddr> {
    let ipv4 = addresses.iter().find(|address| address.is_ipv4());
    ipv4.or(addresses.first()).copied()
}

/// The address of the server the player gave as `server`: a name or an address, with its port.
///
/// # Errors
/// Fails if the name cannot be looked up or has no address.
pub fn resolve(server: &str) -> io::Result<SocketAddr> {
    let addresses: Vec<SocketAddr> = server.to_socket_addrs()?.collect();
    preferred(&addresses)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the name has no address"))
}

/// Looks `server` up as `resolve` does, giving up after `limit`: for a bridge with a game to
/// keep going meanwhile, as a name's lookup can take many seconds to fail. None if there was
/// no answer in time, or no address.
///
/// An address written out needs no lookup and is answered at once. A lookup given up on runs
/// to its end on a thread of its own, and its answer is dropped.
#[must_use]
pub fn resolve_within(server: &str, limit: Duration) -> Option<SocketAddr> {
    if let Ok(address) = server.parse() {
        return Some(address);
    }
    let (answer, answered) = mpsc::channel();
    let name = server.to_owned();
    thread::spawn(move || {
        // Nobody waits any more if the limit has passed.
        let _ = answer.send(resolve(&name).ok());
    });
    answered.recv_timeout(limit).ok().flatten()
}

/// Why a join was given up though the server answered and knew the password: it is not the
/// server the player meant, whose key they had from a join code or an earlier join.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrongServer {
    pub expected: PublicKey,
    pub met: PublicKey,
}

impl fmt::Display for WrongServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the server that answered is not the one expected: its key is {}, and the one \
             expected is {}. If its owner set it up anew or moved it to another PC, ask them \
             for its new join code",
            self.met, self.expected
        )
    }
}

impl std::error::Error for WrongServer {}

/// The two keys, if `error` is a join given up because another server answered.
#[must_use]
pub fn wrong_server(error: &io::Error) -> Option<WrongServer> {
    error.get_ref()?.downcast_ref().copied()
}

/// Why a join was refused by the server: the session's password was wrong. Its own type, as
/// other refusals share its kind, `PermissionDenied`: on Linux, the emulator's memory that the
/// system will not let the bridge read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrongPassword;

impl fmt::Display for WrongPassword {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the session password is wrong")
    }
}

impl std::error::Error for WrongPassword {}

/// Whether `error` is the server refusing the session's password.
#[must_use]
pub fn is_wrong_password(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(<dyn std::error::Error + Send + Sync>::is::<WrongPassword>)
}

/// Why a join was refused by the server: it runs another version of the protocol, newer than
/// this bridge's or older.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OtherVersion {
    newer: bool,
}

impl fmt::Display for OtherVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.newer {
            "the server runs a newer version of B3313 Extended Multiplayer than yours; update \
             yours to join"
        } else {
            "the server runs an older version of B3313 Extended Multiplayer than yours; its \
             owner needs to update it"
        })
    }
}

impl std::error::Error for OtherVersion {}

/// Whether `error` is a refusal the server says outside the handshake, of the password or of
/// the protocol's version: sealed by nobody, so anyone who can send from the server's address
/// could have said it in its place.
#[must_use]
pub fn is_unproven_refusal(error: &io::Error) -> bool {
    is_wrong_password(error)
        || error
            .get_ref()
            .is_some_and(<dyn std::error::Error + Send + Sync>::is::<OtherVersion>)
}

/// Why a join was refused by the server: its session has every place taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SessionFull;

impl fmt::Display for SessionFull {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the session is full")
    }
}

impl std::error::Error for SessionFull {}

/// Whether `error` is the server refusing a player for a session with every place taken.
#[must_use]
pub fn is_session_full(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(<dyn std::error::Error + Send + Sync>::is::<SessionFull>)
}

/// Whether `error` says this PC has no network to reach the server over just now.
pub(crate) fn is_no_network(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::HostUnreachable
            | io::ErrorKind::NetworkDown
            | io::ErrorKind::AddrNotAvailable
    )
}

/// What a player is told whose game is the version of B3313 numbered `own`, on being refused
/// by a session that plays the one numbered `session`.
fn wrong_game(session: u8, own: u8) -> String {
    format!(
        "this session is playing {}, and your game is {}; everyone in a session must play the \
         same version of B3313",
        game::describe(session),
        game::describe(own)
    )
}

/// Why a join was refused by the server: its session wants another save played than the game
/// has (`b3313_protocol::joining`). The server keeps the save its players play and the game
/// was not started with it as it now is, as after its owner emptied it; or the game was
/// started with a server's save and the session's players play their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OtherSave;

impl fmt::Display for OtherSave {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "the game was not started with the save this server's session plays, which may \
             have been emptied or changed by its owner since; join again, and the game is \
             started with the right one",
        )
    }
}

impl std::error::Error for OtherSave {}

/// Whether `error` is the server refusing the save the game plays.
#[must_use]
pub fn is_other_save(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(<dyn std::error::Error + Send + Sync>::is::<OtherSave>)
}

/// What a bridge joins with: the version of its game, and what it says of the save the game
/// plays. A game's number alone is a bridge whose game plays the player's own save.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Playing {
    /// The version of B3313 the game is, as `b3313_protocol::game` numbers them, or 0 if it
    /// is not known.
    pub game: u8,
    pub claim: Claim,
}

impl From<u8> for Playing {
    fn from(game: u8) -> Self {
        Self {
            game,
            claim: Claim::OwnSave,
        }
    }
}

/// A handshake carried through: the socket it was made on, the channel it made, what the
/// server's reply carried, and the server's key, which the reply proved.
struct Shaken {
    socket: UdpSocket,
    channel: Channel,
    payload: Vec<u8>,
    met: PublicKey,
}

/// The most first handshake messages a join keeps. A cookie period that turns between two
/// Hellos in flight gives two cookies; more come only from an address that changed as it
/// joined, a server started again, or Challenges forged on the way.
const FIRST_MESSAGES_KEPT: usize = 4;

/// A first handshake message, made for the cookie and under the salt of a Challenge.
#[derive(Debug)]
struct FirstMessage {
    cookie: u64,
    salt: Salt,
    initiator: Initiator,
    message: Vec<u8>,
}

/// The first handshake messages a join has made, one for each Challenge's cookie, as one made
/// for another is refused. The newest is sent, but the server may have let in an earlier one,
/// whose Accept it then sends to whatever comes after: so the earlier ones are kept to read it.
#[derive(Debug, Default)]
struct FirstMessages {
    /// The password's key, made once the server's salt is known, and again if a restarted
    /// server sends another.
    derived: Option<(Salt, Key)>,
    /// Oldest first.
    made: VecDeque<FirstMessage>,
}

impl FirstMessages {
    /// The Hello that asks the server now, with the newest first message, or with none before
    /// a Challenge has come.
    fn hello(&self, game: u8) -> Packet {
        let newest = self.made.back();
        Packet::Hello {
            cookie: newest.map_or(0, |made| made.cookie),
            game,
            handshake: newest.map_or_default(|made| made.message.clone()),
        }
    }

    /// Whether a Hello has carried a first message, and with it a proof of the password.
    fn has_shown(&self) -> bool {
        !self.made.is_empty()
    }

    /// Takes a Challenge: the newest first message is then the one made for its cookie, which
    /// is made now unless it was before.
    fn challenged(
        &mut self,
        (cookie, salt): (u64, Salt),
        password: &str,
        playing: Playing,
    ) -> io::Result<()> {
        let is_it = |made: &FirstMessage| made.cookie == cookie && made.salt == salt;
        if let Some(made) = (self.made.iter().position(is_it)).and_then(|at| self.made.remove(at)) {
            self.made.push_back(made);
            return Ok(());
        }
        let key = match self.derived {
            Some((known, key)) if known == salt => key,
            _ => {
                // Argon2 runs here, once a salt: tens of milliseconds by design.
                let key = derive_key(password, &salt).map_err(io::Error::other)?;
                self.derived = Some((salt, key));
                key
            }
        };
        let binding = Binding {
            cookie,
            game: playing.game,
        };
        let (initiator, message) =
            Initiator::start(&key, binding, &playing.claim.encode()).map_err(io::Error::other)?;
        if self.made.len() >= FIRST_MESSAGES_KEPT {
            self.made.pop_front();
        }
        self.made.push_back(FirstMessage {
            cookie,
            salt,
            initiator,
            message,
        });
        Ok(())
    }

    /// Reads an Accept with the first message it answers, trying the newest first, and returns
    /// the channel, what the server's reply carried, and the server's key; or none if it
    /// answers none of them, which leaves every one as it was.
    ///
    /// # Errors
    /// Fails if the handshake cannot be completed with a reply it read, which only a broken
    /// build would cause.
    fn accepted(&mut self, reply: &[u8]) -> io::Result<Option<(Channel, Vec<u8>, PublicKey)>> {
        let mut newest_first = self.made.iter_mut().enumerate().rev();
        let read = newest_first.find_map(|(at, made)| {
            let payload = made.initiator.read_reply(reply).ok()?;
            Some((at, payload))
        });
        let Some((made, payload)) = read.and_then(|(at, payload)| {
            let made = self.made.remove(at)?;
            Some((made, payload))
        }) else {
            return Ok(None);
        };
        let (channel, met) = (made.initiator.into_channel())
            .map_err(|_| io::Error::other("the server's handshake did not check out"))?;
        Ok(Some((channel, payload, met)))
    }
}

/// Why the server's reply did not let a player of `game` in, as the join's error.
fn refusal(reason: RejectReason, game: u8) -> io::Error {
    match reason {
        RejectReason::Full => io::Error::other(SessionFull),
        RejectReason::WrongGame(session) => io::Error::other(wrong_game(session, game)),
        RejectReason::OtherSave => io::Error::other(OtherSave),
        // Said outside the handshake, never in its reply.
        RejectReason::WrongVersion | RejectReason::WrongPassword => {
            io::Error::other("the server's answer made no sense")
        }
    }
}

fn is_quiet(error: &io::Error) -> bool {
    // An earlier send to a closed port is reported on the next receive or send: as
    // `ConnectionReset` on Windows, and as `ConnectionRefused` on Linux, whose connected UDP
    // socket keeps the ICMP error for the next call. The server timeout covers that case, so
    // here it means only that no packet arrived. Nor is a datagram too long to be a packet one.
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock
            | io::ErrorKind::TimedOut
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionRefused
    ) || is_oversized_datagram(error)
}

/// Whether `error`, from sending a packet in a session, is one more packet lost, as the network
/// loses some, and no reason to leave: as well as what `is_quiet` takes, a network gone for a
/// moment, as while Wi-Fi moves to another access point. One gone for longer leaves the server
/// unheard from, which `is_server_alive` tells.
fn is_lost_in_sending(error: &io::Error) -> bool {
    is_quiet(error) || is_no_network(error)
}

impl Connection {
    /// Joins the session at `server` with the session's `password`, empty for an open session.
    /// `game` is the version of B3313 the player's game is, as `b3313_protocol::game` numbers
    /// them, or 0 if it is not known: a session takes only players of the game it plays.
    ///
    /// The server first challenges the client to prove it receives at its address, and sends the
    /// salt for the password's key; the client then completes the encrypted handshake.
    ///
    /// Whatever server answers there is joined: `join_unless` takes the key it must have.
    ///
    /// # Errors
    /// Fails if the password is wrong, the server is full, plays another version of B3313, runs
    /// another protocol version, or does not answer.
    pub fn join(server: SocketAddr, password: &str, game: u8) -> io::Result<Self> {
        Self::join_within(server, password, game, JOIN_TIMEOUT)
    }

    /// Joins as `join` does, giving up after `limit` if the server has not answered: for a
    /// bridge that is joining again, and has a game to keep going between its tries.
    ///
    /// # Errors
    /// As `join`; a server that did not answer in time is `io::ErrorKind::TimedOut`.
    pub fn join_within(
        server: SocketAddr,
        password: &str,
        game: u8,
        limit: Duration,
    ) -> io::Result<Self> {
        Self::join_unless((server, None), password, game, limit, &mut || true)
    }

    /// Joins as `join_within` does, asking `go_on` every `HELLO_INTERVAL` while the server
    /// has not answered, and giving up as soon as it says no: for a session that may be left
    /// while it is still joining, which must not wait out a server that never answers, and
    /// that keeps its game going meanwhile. The server is its address and, if the player knows
    /// it, the key it must have: an address may come to be another server's, and the password
    /// is known to every player, so only the key says that this is the server meant.
    ///
    /// # Errors
    /// As `join_within`; one given up for `go_on` is `io::ErrorKind::Interrupted`, a server
    /// with another key than the one given is told by `wrong_server`, and one that wants
    /// another save played than the game has by `is_other_save`.
    pub fn join_unless(
        (server, key): (SocketAddr, Option<PublicKey>),
        password: &str,
        playing: impl Into<Playing>,
        limit: Duration,
        go_on: &mut dyn FnMut() -> bool,
    ) -> io::Result<Self> {
        let playing = playing.into();
        let shaken = Self::shake_hands(server, password, playing, limit, go_on)?;
        match Packet::decode(&shaken.payload) {
            Ok(Packet::Welcome { player, token }) => {
                let met = shaken.met;
                let mut joined = Self::joined(shaken.socket, (player, token), shaken.channel, met)?;
                match key {
                    Some(expected) if expected != met => {
                        // It has this player down as joined: free the place.
                        joined.leave();
                        let wrong = WrongServer { expected, met };
                        Err(io::Error::new(io::ErrorKind::InvalidData, wrong))
                    }
                    _ => Ok(joined),
                }
            }
            Ok(Packet::Rejected(reason)) => Err(refusal(reason, playing.game)),
            _ => Err(io::Error::other("the server's answer made no sense")),
        }
    }

    /// Asks the server what its session of `game` asks of whoever joins (`Terms`), without
    /// joining: before the game is started, as a server may want it started with a save of
    /// the server's own. The server is given as to `join_unless`, and the asking given up
    /// as a join is.
    ///
    /// A server of before any could be asked takes the asking for a join, and lets the asker
    /// in: left at once, that is the answer that it asks nothing, as none of those do.
    ///
    /// # Errors
    /// As `join_unless`: what would keep the player from joining keeps them from asking.
    pub fn ask(
        (server, key): (SocketAddr, Option<PublicKey>),
        password: &str,
        game: u8,
        limit: Duration,
        go_on: &mut dyn FnMut() -> bool,
    ) -> io::Result<Terms> {
        let asking = Playing {
            game,
            claim: Claim::Ask,
        };
        let shaken = Self::shake_hands(server, password, asking, limit, go_on)?;
        let met = shaken.met;
        let terms = match Packet::decode(&shaken.payload) {
            Ok(Packet::Terms(terms)) => terms,
            Ok(Packet::Welcome { player, token }) => {
                Self::joined(shaken.socket, (player, token), shaken.channel, met)?.leave();
                Terms::default()
            }
            Ok(Packet::Rejected(reason)) => return Err(refusal(reason, game)),
            _ => return Err(io::Error::other("the server's answer made no sense")),
        };
        match key {
            Some(expected) if expected != met => {
                let wrong = WrongServer { expected, met };
                Err(io::Error::new(io::ErrorKind::InvalidData, wrong))
            }
            _ => Ok(terms),
        }
    }

    /// Carries the handshake through with the server at `server`, saying what `playing`
    /// has to say, and returns what came of it for `join_unless` or `ask` to read.
    fn shake_hands(
        server: SocketAddr,
        password: &str,
        playing: Playing,
        limit: Duration,
        go_on: &mut dyn FnMut() -> bool,
    ) -> io::Result<Shaken> {
        let game = playing.game;
        let local: SocketAddr = if server.is_ipv4() {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        } else {
            (Ipv6Addr::UNSPECIFIED, 0).into()
        };
        let socket = UdpSocket::bind(local)?;
        // A connected socket drops datagrams from anyone but the server.
        socket.connect(server)?;
        socket.set_read_timeout(Some(HELLO_INTERVAL))?;

        let deadline = Instant::now() + limit;
        let mut buffer = [0; MAX_DATAGRAM_SIZE + 1];
        let mut first = FirstMessages::default();
        // A refusal said outside the handshake, and when it came: see `REFUSAL_SETTLES`.
        let mut refused: Option<(io::Error, Instant)> = None;
        while Instant::now() < deadline {
            // Asked every `HELLO_INTERVAL`, which is as long as a receive waits.
            if !go_on() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if refused
                .as_ref()
                .is_some_and(|(_, since)| since.elapsed() >= REFUSAL_SETTLES)
            {
                break;
            }
            let asked = Instant::now();
            // Not asked again once refused: a server counts each wrong password it is shown,
            // and stops answering an address that showed it a few.
            if refused.is_none() {
                let hello = first.hello(game);
                // An error kept from an earlier send to a closed port may come back here too.
                if let Err(error) = socket.send(&hello.encode())
                    && !is_quiet(&error)
                {
                    return Err(error);
                }
            }
            let length = match socket.recv(&mut buffer) {
                Ok(length) => length,
                Err(error) if is_quiet(&error) => {
                    // A port nobody listens at is said at once, where a silent server is
                    // waited out: either way the next Hello goes an interval after this one.
                    thread::sleep(HELLO_INTERVAL.saturating_sub(asked.elapsed()));
                    continue;
                }
                Err(error) => return Err(error),
            };
            match Packet::decode(buffer.get(..length).unwrap_or_default()) {
                Ok(Packet::Challenge { cookie, salt }) => {
                    first.challenged((cookie, salt), password, playing)?;
                }
                // One that answers none of the first messages made here was not made by the
                // server, or answers one given up, and is not trusted: the server answers the
                // next Hello again.
                Ok(Packet::Accept { handshake: reply }) => {
                    if let Some((channel, payload, met)) = first.accepted(&reply)? {
                        return Ok(Shaken {
                            socket,
                            channel,
                            payload,
                            met,
                        });
                    }
                }
                // Only once a password was shown: no server refuses one before.
                Ok(Packet::Rejected(RejectReason::WrongPassword)) if first.has_shown() => {
                    let wrong = io::Error::new(io::ErrorKind::PermissionDenied, WrongPassword);
                    refused.get_or_insert((wrong, Instant::now()));
                }
                // A server of another version rejects in its own version's packets, which do
                // not decode here; their version number is what says so.
                Err(DecodeError::WrongVersion(theirs)) => {
                    let newer = theirs > PROTOCOL_VERSION;
                    let other = io::Error::other(OtherVersion { newer });
                    refused.get_or_insert((other, Instant::now()));
                }
                // Noise, or a late answer to an earlier Hello; keep asking.
                Ok(_) | Err(_) => {}
            }
        }
        Err(refused.map_or_else(
            || io::Error::new(io::ErrorKind::TimedOut, "the server did not answer"),
            |(error, _)| error,
        ))
    }

    fn joined(
        socket: UdpSocket,
        (player, token): (PlayerId, Token),
        channel: Channel,
        server_key: PublicKey,
    ) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        let now = Instant::now();
        Ok(Self {
            socket,
            player,
            token,
            returning: None,
            listed: false,
            server_key,
            channel,
            sequence: 0,
            last_heard: now,
            meter: LinkMeter::new(now),
            pings: VecDeque::with_capacity(PINGS_IN_FLIGHT),
            next_ping: 0,
            last_ping: None,
            round_trip: None,
            hits: Outbox::default(),
            hurts: Inbox::default(),
            interactions: Outbox::default(),
            coins: Outbox::default(),
            coins_collected: Inbox::default(),
            says: Outbox::default(),
            said: Inbox::default(),
            stars: Outbox::default(),
            acks_due: AcksDue::default(),
        })
    }

    /// Tells the server who this player is: the name they chose, if any, and the host password,
    /// if this bridge has one. Sent until the server's roster lists this player.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn introduce(
        &mut self,
        name: Option<&Name>,
        outfit: Option<Outfit>,
        host_password: &str,
    ) -> io::Result<()> {
        self.send(&Packet::Introduce {
            name: name.cloned(),
            outfit,
            host_password: host_password.to_owned(),
            returning: self.returning,
        })
    }

    /// Takes this connection, which joins again, for the player of `before`, whose server
    /// went silent or was started again: its introduction shows the token that says so.
    ///
    /// That is `before`'s own, if the server's roster listed `before`, as it took its
    /// introduction then; otherwise the one `before` showed, which the server still knows
    /// the player by.
    pub fn come_back_from(&mut self, before: &Self) {
        let token = match before.returning {
            Some(shown) if !before.listed => shown,
            _ => before.token,
        };
        self.returning = Some(token);
    }

    /// Tells the server the outfit this player now chooses. Nothing acknowledges it but the
    /// roster, so send it until that shows the outfit worn.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn wear(&mut self, outfit: Outfit) -> io::Result<()> {
        self.send(&Packet::Wear(outfit))
    }

    /// Tells the server that a warp took this player's game to `level` and `area`, as a game's
    /// trip there would: a place it may send players to. Sent once; one lost is made good by
    /// the next warp there.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn reached(&mut self, (level, area): (i16, u8)) -> io::Result<()> {
        self.send(&Packet::Reached { level, area })
    }

    /// Queues something this player typed; `send_says` carries it until the server has it.
    pub fn queue_say(&mut self, text: Message) {
        self.says.push(|id| (id, text));
    }

    /// How many typed messages the server has yet to acknowledge.
    #[must_use]
    pub fn says_waiting(&self) -> usize {
        self.says.len()
    }

    /// Sends the oldest message the server has not acknowledged, if any. Call it once per send
    /// slot.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn send_says(&mut self) -> io::Result<()> {
        match self.says.batch(1).pop() {
            Some((id, text)) => self.send(&Packet::Say { id, text }),
            None => Ok(()),
        }
    }

    /// Takes the chat lines the server sent, each once.
    fn take_said(&mut self, lines: Vec<ChatLine>, received: &mut Received) {
        for line in lines {
            if self.said.take(line.id) {
                received.said.push(line);
            }
        }
    }

    /// Notes that this bridge has taken events of `stream`, which `send_acks` tells the server
    /// of, so it stops sending those again.
    fn acknowledge(&mut self, stream: Stream) {
        self.acks_due.note(stream);
    }

    /// Tells the server how far this bridge has taken the events of each stream it took some
    /// of since it last did, if it is time to (`AcksDue`). The server repeats what is not
    /// acknowledged, so a lost one costs nothing.
    fn send_acks(&mut self, now: Instant) {
        let acks: Vec<Ack> = (self.acks_due.take(now).into_iter())
            .filter_map(|stream| {
                let inbox = match stream {
                    Stream::Attacks => self.hurts,
                    // The server sends none of these: it answers a claim with who owns what,
                    // and a star with nothing.
                    Stream::Interactions | Stream::Stars => return None,
                    Stream::Coins => self.coins_collected,
                    Stream::Chat => self.said,
                };
                inbox.ack(stream)
            })
            .collect();
        if !acks.is_empty() {
            // A socket that fails here fails the next send too, which reports it.
            let _ = self.send(&Packet::Acks(acks));
        }
    }

    /// Takes the server's word on how far it has taken this bridge's events.
    fn acknowledged(&mut self, acks: &[Ack]) {
        for ack in acks {
            match ack.stream {
                Stream::Attacks => self.hits.acknowledge(ack.id),
                Stream::Interactions => self.interactions.acknowledge(ack.id),
                Stream::Coins => self.coins.acknowledge(ack.id),
                Stream::Chat => self.says.acknowledge(ack.id),
                Stream::Stars => self.stars.acknowledge(ack.id),
            }
        }
    }

    /// Queues a star this game came to know of; `send_stars` carries it until the server has
    /// it.
    pub fn queue_star(&mut self, sighting: Sighting, star: Star) {
        self.stars.push(|id| StarNews { id, sighting, star });
    }

    /// Sends the stars the server has not acknowledged, if any. Call it once per send slot.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn send_stars(&mut self) -> io::Result<()> {
        if self.stars.is_empty() {
            return Ok(());
        }
        let batch = self.stars.batch(MAX_STARS_PER_PACKET);
        self.send(&Packet::Stars(batch))
    }

    #[must_use]
    pub const fn player(&self) -> PlayerId {
        self.player
    }

    /// How long the round trip to the server the latest answered ping took, once one has
    /// been: pings go each second.
    #[must_use]
    pub const fn round_trip(&self) -> Option<Duration> {
        self.round_trip
    }

    /// The key of the server joined, which it proved it holds: what to know it by next time.
    #[must_use]
    pub const fn server_key(&self) -> PublicKey {
        self.server_key
    }

    /// Sends this player's latest state, in this send slot.
    ///
    /// Call this or `keep_alive` once per `SEND_INTERVAL`: other bridges time this player's states
    /// by their sequence numbers.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn send_state(&mut self, state: PlayerState) -> io::Result<()> {
        self.sequence = self.sequence.wrapping_add(1);
        self.send(&Packet::State {
            sequence: self.sequence,
            state,
        })
    }

    /// Keeps this player in the session while the game has no state to send, as in menus.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn keep_alive(&mut self, away: bool) -> io::Result<()> {
        self.sequence = self.sequence.wrapping_add(1);
        self.send(&Packet::Alive {
            sequence: self.sequence,
            away,
        })
    }

    fn send(&mut self, packet: &Packet) -> io::Result<()> {
        let (nonce, sealed) = self
            .channel
            .seal(&packet.encode())
            .map_err(io::Error::other)?;
        let encoded = Packet::Sealed { nonce, sealed }.encode();
        match self.socket.send(&encoded) {
            Err(error) if !is_lost_in_sending(&error) => Err(error),
            // A packet not sent is counted as one lost on the way.
            _ => {
                self.meter.sent(encoded.len());
                Ok(())
            }
        }
    }

    /// Offers this game's world to the session, which adopts it if this player is the world
    /// owner, the player longest in the session.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn offer_world(&mut self, world: &WorldInputs) -> io::Result<()> {
        self.send(&Packet::OfferWorld(Box::new(*world)))
    }

    /// Sends a ping once a `PING_INTERVAL` has passed since the last one.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn ping_if_due(&mut self, now: Instant) -> io::Result<()> {
        if self
            .last_ping
            .is_some_and(|sent| now.saturating_duration_since(sent) < PING_INTERVAL)
        {
            return Ok(());
        }
        let id = self.next_ping;
        self.next_ping = id.wrapping_add(1);
        self.last_ping = Some(now);
        if self.pings.len() == PINGS_IN_FLIGHT {
            self.pings.pop_front();
        }
        self.pings.push_back((id, now));
        self.send(&Packet::Ping { id })
    }

    /// Returns a report of this link once per `REPORT_INTERVAL`.
    pub fn report_if_due(&mut self, now: Instant) -> Option<LinkReport> {
        self.meter.report_if_due(now)
    }

    /// Waits until `until` and returns what arrived (`Received`): the snapshots, the world, and
    /// what else the server sent.
    ///
    /// It checks the socket every `POLL_STEP` while waiting, so each Pong is timed within that of
    /// its arrival. When `until` has passed, it still takes what is already waiting.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn poll(&mut self, until: Instant) -> io::Result<Received> {
        let mut received = Received::default();
        let mut buffer = [0; MAX_DATAGRAM_SIZE + 1];
        loop {
            loop {
                let length = match self.socket.recv(&mut buffer) {
                    Ok(length) => length,
                    Err(error) if is_quiet(&error) => break,
                    Err(error) => return Err(error),
                };
                let data = buffer.get(..length).unwrap_or_default();
                self.receive(data, Instant::now(), &mut received);
            }
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.send_acks(Instant::now());
                return Ok(received);
            }
            thread::sleep(remaining.min(POLL_STEP));
        }
    }

    fn receive(&mut self, data: &[u8], arrived: Instant, received: &mut Received) {
        // Only what the server sealed on this channel counts; anything else is noise or forged.
        let Ok(Packet::Sealed { nonce, sealed }) = Packet::decode(data) else {
            return;
        };
        let Some(inner) = self.channel.open(nonce, &sealed) else {
            return;
        };
        let Ok(
            packet @ (Packet::Snapshot { .. }
            | Packet::World(_)
            | Packet::Pong { .. }
            | Packet::Hurts(_)
            | Packet::Removed(_)
            | Packet::ObjectUpdates { .. }
            | Packet::SessionProgress(_)
            | Packet::CoinsCollected(_)
            | Packet::Roster(_)
            | Packet::Said(_)
            | Packet::Acks(_)
            | Packet::Rules(_)
            | Packet::Pinged(_)
            | Packet::Mode(_)
            | Packet::Timer(_)),
        ) = Packet::decode(&inner)
        else {
            return;
        };
        self.last_heard = arrived;
        self.meter.received(data.len());
        match packet {
            Packet::Snapshot {
                tick,
                present,
                players,
            } => {
                if self.meter.arrived(tick, arrived) {
                    received.snapshots.push(Snapshot {
                        arrived,
                        present,
                        players,
                    });
                }
            }
            Packet::World(world) => received.world = Some(world),
            Packet::Pong { id } => {
                if let Some(index) = self.pings.iter().position(|&(sent, _)| sent == id) {
                    // Pings sent before this one and still unanswered are lost.
                    if let Some((_, sent)) = self.pings.drain(..=index).next_back() {
                        let round_trip = arrived.saturating_duration_since(sent);
                        self.meter.round_trip(round_trip);
                        self.round_trip = Some(round_trip);
                    }
                }
            }
            Packet::Removed(reason) => received.removed = Some(reason),
            Packet::SessionProgress(progress) => received.progress = Some(progress),
            Packet::CoinsCollected(coins) => {
                self.take_coins(coins, received);
                self.acknowledge(Stream::Coins);
            }
            Packet::Roster(roster) => {
                self.listed |= roster.iter().any(|entry| entry.player == self.player);
                received.roster = Some(roster);
            }
            Packet::Said(lines) => {
                self.take_said(lines, received);
                self.acknowledge(Stream::Chat);
            }
            Packet::Acks(acks) => self.acknowledged(&acks),
            Packet::Rules(rules) => received.rules = Some(rules),
            Packet::Pinged(ping) => received.pings.push(ping),
            Packet::Mode(mode) => received.mode = Some(mode),
            Packet::Timer(timer) => received.timer = Some(timer),
            Packet::ObjectUpdates {
                level,
                area,
                owned,
                gone,
                children,
                states,
            } => {
                let news = ObjectNews {
                    place: (level, area),
                    owned,
                    gone,
                    children,
                    states,
                };
                match &mut received.objects {
                    Some(earlier) => earlier.merge(news),
                    None => received.objects = Some(news),
                }
            }
            Packet::Hurts(hurts) => self.take_hurts(hurts, received),
            _ => {}
        }
    }

    /// Takes the hurts the server sent, and acknowledges them. Each comes until acknowledged;
    /// only ids newer than any taken are new.
    fn take_hurts(&mut self, hurts: Vec<Hurt>, received: &mut Received) {
        for hurt in hurts {
            if self.hurts.take(hurt.id) {
                received.hurts.push(hurt);
            }
        }
        self.acknowledge(Stream::Attacks);
    }

    /// Queues a hit this player landed on `target`; `send_hits` carries it until the server
    /// has it.
    pub fn queue_hit(&mut self, target: PlayerId, kind: HitKind) {
        self.hits.push(|id| Hit { target, kind, id });
    }

    /// Sends the hits the server has not acknowledged, if any. Call it once per send slot.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn send_hits(&mut self) -> io::Result<()> {
        if self.hits.is_empty() {
            return Ok(());
        }
        let batch = self.hits.batch(MAX_HITS_PER_PACKET);
        self.send(&Packet::Hits(batch))
    }

    /// Reports the game's synced objects: which are gone, and `states` of those it owns.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn send_objects(
        &mut self,
        out: &ObjectsOut,
        states: Vec<ObjectState>,
        gone_children: Vec<u16>,
    ) -> io::Result<()> {
        let (level, area) = out.place;
        self.send(&Packet::Objects {
            level,
            area,
            // The slot this player's state went in just now: both were read together.
            sequence: self.sequence,
            gone: out.gone,
            gone_children,
            states,
        })
    }

    /// Takes the coins others in this level collected, each once.
    fn take_coins(&mut self, coins: Vec<Coin>, received: &mut Received) {
        for coin in coins {
            if self.coins_collected.take(coin.id) {
                received.coins.push(RingCoin {
                    place: (coin.level, coin.area),
                    name: coin.name,
                    value: coin.value,
                });
            }
        }
    }

    /// Queues a coin this Mario collected; `send_coins` carries it until the server has it.
    /// One worth nothing or too much, as B3313's green, orange, purple and white coins are to
    /// the game, did what it did for this Mario alone: it goes from the others' games
    /// uncounted, if it has a name to be found by there, and is dropped if not.
    pub fn queue_coin(&mut self, coin: &RingCoin) {
        let counts = (1..=MAX_COIN_VALUE).contains(&coin.value);
        if !counts && coin.name == 0 {
            return;
        }
        let (level, area) = coin.place;
        let name = coin.name;
        let value = if counts { coin.value } else { UNCOUNTED_COIN };
        self.coins.push(|id| Coin {
            level,
            area,
            name,
            value,
            id,
        });
    }

    /// Takes over the coins `before`, a connection lost, had not had acknowledged, for a server
    /// joined again with this one, numbered anew as the server counts each connection's from
    /// nothing. One the server took just before its word that it had it was lost would go to
    /// the others again: those are the last moments before a break, when little arrives, and
    /// dropping every coin not acknowledged loses them all.
    pub fn carry_coins_from(&mut self, before: &Self) {
        for &coin in before.coins.waiting() {
            self.coins.push(|id| Coin { id, ..coin });
        }
    }

    /// How many coins this Mario collected the server has yet to acknowledge.
    #[cfg(test)]
    pub(crate) fn coins_waiting(&self) -> usize {
        self.coins.len()
    }

    /// Sends the coins the server has not acknowledged, if any. Call it once per send slot.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn send_coins(&mut self) -> io::Result<()> {
        if self.coins.is_empty() {
            return Ok(());
        }
        let batch = self.coins.batch(MAX_COINS_PER_PACKET);
        self.send(&Packet::Coins(batch))
    }

    /// Reports what this game got during the session.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn send_progress(&mut self, gains: &Progress) -> io::Result<()> {
        self.send(&Packet::Progress(Box::new(*gains)))
    }

    /// Queues this game's claim on an object another game runs, which its Mario attacked or
    /// picked up; `send_interactions` carries it until the server has it.
    pub fn queue_interaction(&mut self, interaction: &RingInteraction) {
        let (level, area) = interaction.place;
        let (object, status) = (interaction.object, interaction.status);
        self.interactions.push(|id| Interaction {
            level,
            area,
            object,
            status,
            id,
        });
    }

    /// Sends the interactions the server has not acknowledged, if any. Call it once per send
    /// slot.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn send_interactions(&mut self) -> io::Result<()> {
        if self.interactions.is_empty() {
            return Ok(());
        }
        let batch = self.interactions.batch(MAX_INTERACTIONS_PER_PACKET);
        self.send(&Packet::Interactions(batch))
    }

    #[must_use]
    pub fn is_server_alive(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_heard) < SERVER_TIMEOUT
    }

    /// Tells the server this player is leaving for good, so their name and role are free at
    /// once. Best effort: the server times out silent players.
    pub fn leave(&mut self) {
        let _ = self.send(&Packet::Bye { returning: false });
    }

    /// Tells the server this connection is over and the player will join again, as before
    /// each try to: a server that still has them frees their place and keeps their name and
    /// role for the token. Best effort, as `leave`.
    pub fn leave_to_return(&mut self) {
        let _ = self.send(&Packet::Bye { returning: true });
    }
}

/// Servers for the tests of a join and of a session.
#[cfg(test)]
pub(crate) mod testing {
    use b3313_protocol::secure::{Binding, Responder, ServerKey, Token, derive_key};
    use b3313_protocol::{Packet, PlayerId, RejectReason};
    use std::collections::HashMap;
    use std::io;
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

    /// A server, with an empty password, whose cookie period turns as each client joins after
    /// the first `calm` ones. The client asks twice before its first Challenge is back, as
    /// over a slow link, and the period turns between the two: the answer to the first gives
    /// cookie 1, and the answer to the second, cookie 2, comes late, after the server has let
    /// in the first handshake message, made for cookie 1. From then on, as the real gate does,
    /// the server answers a Hello with either cookie with the Accept it made for that message,
    /// whatever message the Hello carries. Its thread runs until the test ends.
    pub fn server_whose_cookie_period_turns(calm: usize) -> io::Result<SocketAddr> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = socket.local_addr()?;
        let salt = [6; 16];
        let key = derive_key("", &salt).map_err(io::Error::other)?;
        let identity = ServerKey::generate().map_err(io::Error::other)?;
        std::thread::spawn(move || {
            let mut buffer = [0; 2048];
            // The Accept made for each client.
            let mut accepted: HashMap<SocketAddr, Vec<u8>> = HashMap::new();
            while let Ok((length, from)) = socket.recv_from(&mut buffer) {
                let Ok(Packet::Hello {
                    cookie,
                    game,
                    handshake,
                }) = Packet::decode(buffer.get(..length).unwrap_or_default())
                else {
                    continue;
                };
                let send = |packet: &Packet| socket.send_to(&packet.encode(), from);
                if cookie == 0 {
                    let _ = send(&Packet::Challenge { cookie: 1, salt });
                    continue;
                }
                if let Some(reply) = accepted.get(&from) {
                    let _ = send(&Packet::Accept {
                        handshake: reply.clone(),
                    });
                    continue;
                }
                let binding = Binding { cookie, game };
                let Ok((responder, _)) = Responder::accept(&key, &identity, binding, &handshake)
                else {
                    let _ = send(&Packet::Rejected(RejectReason::WrongPassword));
                    continue;
                };
                let (Ok(token), Some(player)) = (Token::generate(), PlayerId::new(3)) else {
                    return;
                };
                let welcome = Packet::Welcome { player, token }.encode();
                let Ok((_, reply)) = responder.finish(&welcome) else {
                    return;
                };
                if accepted.len() >= calm {
                    // The late answer to the second Hello, in the period that has begun.
                    let _ = send(&Packet::Challenge { cookie: 2, salt });
                }
                accepted.insert(from, reply.clone());
                let _ = send(&Packet::Accept { handshake: reply });
            }
        });
        Ok(address)
    }
}

#[cfg(test)]
mod tests {
    use super::{Connection, ShownPlayers, apply_snapshot, clear_all, player_for, slot_for};
    use crate::layout::len;
    use crate::mailbox::testing::{game, raw};
    use crate::mailbox::{Mailbox, RemoteSlot};
    use crate::ram::N64Ram;
    use b3313_protocol::{PLAYER_STATE_SIZE, PlayerId};
    use b3313_protocol::{PROTOCOL_VERSION, Packet, RejectReason};
    use std::io;
    use std::time::{Duration, Instant};

    #[test]
    fn a_name_with_both_kinds_of_address_is_joined_at_its_ipv4_one() {
        let parse = |text: &str| text.parse::<std::net::SocketAddr>().ok();
        let (v6, v4) = (parse("[::1]:41313"), parse("127.0.0.1:41313"));
        let both: Vec<_> = [v6, v4].into_iter().flatten().collect();
        assert_eq!(super::preferred(&both), v4);
        let only_v6: Vec<_> = v6.into_iter().collect();
        assert_eq!(super::preferred(&only_v6), v6);
        assert_eq!(super::preferred(&[]), None);
    }

    fn id(value: u8) -> PlayerId {
        PlayerId::new(value).unwrap_or_else(|| unreachable!())
    }

    /// A player's state as the game lays it out, in `level` and area 1 at `x` along the X axis.
    fn standing(level: u8, x: f32) -> b3313_protocol::PlayerState {
        let mut state = [0; PLAYER_STATE_SIZE];
        state[..8].copy_from_slice(&[1, 1, 0, level, 0, 0, 0, 0]);
        state[4..8].copy_from_slice(&x.to_be_bytes());
        state
    }

    #[test]
    fn names_go_to_the_nearest_players_in_the_same_area_first() {
        // Player 2's game: player 3, in slot 2, is nearest; player 0, in slot 0, farther;
        // player 1 is in another level and player 4's place is no number, so both come after
        // with the empty slots, in the slots' order. Each slot is its number plus one, and the
        // last byte, for no slot, is 0.
        let players = [
            (id(0), standing(9, 500.0)),
            (id(1), standing(6, 10.0)),
            (id(3), standing(9, -100.0)),
            (id(4), standing(9, f32::NAN)),
        ];
        let order = super::name_order(id(2), Some(&standing(9, 0.0)), &players);
        let mut expected = [3, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 0];
        assert_eq!(order, expected);
        // With no Mario of its own the game goes by the slots.
        expected = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 0];
        assert_eq!(super::name_order(id(2), None, &players), expected);
    }

    #[test]
    fn the_order_of_names_is_given_again_only_when_it_changed_and_not_at_once() -> io::Result<()> {
        use crate::mailbox::testing::written;
        let process = game();
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut told = super::NamesTold::default();
        let start = Instant::now();
        let first = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 0];
        let mut second = first;
        second.swap(0, 1);
        // struct MpPeople at 0x5170 has the order at 0x154.
        let order_at = 0x5170 + 0x154;
        told.tell(&mailbox, first, start)?;
        assert!(written(&process).contains(&order_at));
        assert_eq!(raw(&process, order_at, 16)?, first);
        // A change a moment later waits; one a quarter second on is given.
        told.tell(&mailbox, second, start + Duration::from_millis(100))?;
        assert_eq!(written(&process), Vec::<usize>::new());
        told.tell(&mailbox, second, start + Duration::from_millis(250))?;
        assert_eq!(raw(&process, order_at, 16)?, second);
        // No change is given again only after five seconds.
        written(&process);
        told.tell(&mailbox, second, start + Duration::from_secs(4))?;
        assert_eq!(written(&process), Vec::<usize>::new());
        told.tell(&mailbox, second, start + Duration::from_secs(6))?;
        assert!(written(&process).contains(&order_at));
        Ok(())
    }

    #[test]
    fn the_round_trip_is_given_the_game_as_whole_milliseconds_when_it_changes() -> io::Result<()> {
        use crate::mailbox::testing::written;
        let process = game();
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut told = super::PingTold::default();
        // struct MpPeople at 0x5170 has the round trip at 0x164: up to three characters and
        // the end, as the game draws text.
        let ping_at = 0x5170 + 0x164;
        told.tell(&mailbox, Some(Duration::from_micros(85_700)))?;
        assert_eq!(raw(&process, ping_at, 4)?, b"85\0\0");
        written(&process);
        told.tell(&mailbox, Some(Duration::from_micros(85_200)))?;
        assert_eq!(written(&process), Vec::<usize>::new());
        // A round trip of more than the field holds is the most it does.
        told.tell(&mailbox, Some(Duration::from_secs(3)))?;
        assert_eq!(raw(&process, ping_at, 4)?, b"999\0");
        // None known, as after joining again: none shown.
        told.tell(&mailbox, None)?;
        assert_eq!(raw(&process, ping_at, 4)?, [0; 4]);
        Ok(())
    }

    fn slot_contents(process: &crate::ram::testing::FakeProcess, slot: usize) -> io::Result<u8> {
        let at = len::MAILBOX_PLAYERS_OFFSET + slot * len::PLAYER_SLOT_SIZE;
        Ok(raw(process, at, 4)?.first().copied().unwrap_or_default())
    }

    /// A server of another version: it answers every packet as the real one answers a `Hello`
    /// it cannot read, with a rejection in its own version's packets.
    fn server_of_version(version: u8) -> io::Result<std::net::SocketAddr> {
        let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let address = socket.local_addr()?;
        let mut answer = Packet::Rejected(RejectReason::WrongVersion).encode();
        if let Some(byte) = answer.get_mut(4) {
            *byte = version;
        }
        std::thread::spawn(move || {
            let mut buffer = [0; 2048];
            while let Ok((_, from)) = socket.recv_from(&mut buffer) {
                let _ = socket.send_to(&answer, from);
            }
        });
        Ok(address)
    }

    #[test]
    fn a_server_of_another_version_is_named_not_waited_for() -> io::Result<()> {
        for (version, word) in [
            (PROTOCOL_VERSION + 1, "newer"),
            (PROTOCOL_VERSION - 1, "older"),
        ] {
            let started = std::time::Instant::now();
            let Err(error) = Connection::join(server_of_version(version)?, "", 0) else {
                unreachable!("a server of another version cannot be joined");
            };
            assert!(error.to_string().contains(word), "{error}");
            // Said at the first answer, not after the whole wait for a silent server.
            assert!(started.elapsed() < std::time::Duration::from_secs(5));
        }
        Ok(())
    }

    /// A server that gives a second cookie when the first comes back, as one does to a client
    /// whose address changed as it joined, and lets in only a first handshake message made for
    /// the cookie it came with.
    fn server_giving_a_second_cookie() -> io::Result<std::net::SocketAddr> {
        use b3313_protocol::secure::{Binding, Responder, ServerKey, derive_key};
        let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let address = socket.local_addr()?;
        let salt = [5; 16];
        let key = derive_key("", &salt).map_err(io::Error::other)?;
        let identity = ServerKey::generate().map_err(io::Error::other)?;
        std::thread::spawn(move || {
            let mut buffer = [0; 2048];
            while let Ok((length, from)) = socket.recv_from(&mut buffer) {
                let Ok(Packet::Hello {
                    cookie,
                    game,
                    handshake,
                }) = Packet::decode(buffer.get(..length).unwrap_or_default())
                else {
                    continue;
                };
                let answer = if cookie < 2 {
                    Packet::Challenge {
                        cookie: cookie + 1,
                        salt,
                    }
                } else {
                    let binding = Binding { cookie, game };
                    let accepted = Responder::accept(&key, &identity, binding, &handshake);
                    let Ok(token) = b3313_protocol::secure::Token::generate() else {
                        return;
                    };
                    let welcome = Packet::Welcome {
                        player: id(3),
                        token,
                    }
                    .encode();
                    match accepted.and_then(|(responder, _)| responder.finish(&welcome)) {
                        Ok((_, handshake)) => Packet::Accept { handshake },
                        Err(_) => Packet::Rejected(RejectReason::WrongPassword),
                    }
                };
                let _ = socket.send_to(&answer.encode(), from);
            }
        });
        Ok(address)
    }

    #[test]
    fn a_new_cookie_has_the_first_handshake_message_made_anew_for_it() -> io::Result<()> {
        let server = server_giving_a_second_cookie()?;
        let joined = Connection::join_within(server, "", 0, Duration::from_secs(5))?;
        assert_eq!(joined.player(), id(3));
        Ok(())
    }

    /// Two Challenges with different cookies, as when the server's cookie period turns
    /// between two Hellos in flight: the server let in the first message the client made, and
    /// answers with the Accept for it while the client is already asking with a second.
    #[test]
    fn a_join_whose_first_message_was_let_in_finishes_though_a_second_cookie_came_after_it()
    -> io::Result<()> {
        let server = super::testing::server_whose_cookie_period_turns(0)?;
        let joined = Connection::join_within(server, "", 0, Duration::from_secs(5))?;
        assert_eq!(joined.player(), id(3));
        Ok(())
    }

    #[test]
    fn every_other_player_gets_a_distinct_slot_and_nobody_gets_their_own() {
        for me in 0..16 {
            let slots: Vec<_> = (0..16)
                .filter_map(|other| slot_for(id(me), id(other)))
                .map(RemoteSlot::index)
                .collect();
            assert_eq!(slots, (0..15).collect::<Vec<_>>(), "player {me}");
        }
    }

    #[test]
    fn each_slot_leads_back_to_the_player_it_shows() {
        for me in 0..16 {
            for other in (0..16).filter(|&other| other != me) {
                let slot = slot_for(id(me), id(other));
                let back = slot.and_then(|slot| player_for(id(me), slot));
                assert_eq!(back, Some(id(other)), "player {me} seeing {other}");
            }
        }
    }

    #[test]
    fn snapshots_fill_slots_and_departures_are_cleared() -> io::Result<()> {
        let process = game();
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut shown = ShownPlayers::default();
        let me = id(2);

        apply_snapshot(
            &mailbox,
            me,
            &[
                (id(0), [10; PLAYER_STATE_SIZE]),
                (id(5), [15; PLAYER_STATE_SIZE]),
            ],
            &mut shown,
        )?;
        assert_eq!(slot_contents(&process, 0)?, 10);
        assert_eq!(slot_contents(&process, 4)?, 15);

        apply_snapshot(
            &mailbox,
            me,
            &[(id(5), [15; PLAYER_STATE_SIZE])],
            &mut shown,
        )?;
        assert_eq!(slot_contents(&process, 0)?, 0);
        assert_eq!(slot_contents(&process, 4)?, 15);

        clear_all(&mailbox, &mut shown)?;
        assert_eq!(slot_contents(&process, 4)?, 0);
        Ok(())
    }

    #[test]
    fn a_player_who_has_not_changed_is_written_again_only_now_and_then() -> io::Result<()> {
        let process = game();
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut shown = ShownPlayers::default();
        // How many times slot 0 was written: each write moves its sequence on by two.
        let writes = || -> io::Result<u32> {
            let at = len::MAILBOX_PLAYERS_OFFSET + len::PLAYER_SLOT_SEQUENCE_OFFSET;
            let sequence = raw(&process, at, 4)?;
            Ok(sequence.first_chunk().map_or(0, |b| u32::from_be_bytes(*b)) / 2)
        };
        let draw = |state: u8, shown: &mut ShownPlayers| {
            let players = [(id(0), [state; PLAYER_STATE_SIZE])];
            apply_snapshot(&mailbox, id(1), &players, shown)
        };

        for _ in 0..super::REFRESH_DRAWS {
            draw(10, &mut shown)?;
        }
        assert_eq!(writes()?, 1, "standing still");
        draw(11, &mut shown)?;
        assert_eq!(writes()?, 2, "a change is written at once");
        // Wiped under the bridge, as a lease that ran out wipes the players.
        let players = crate::layout::MAILBOX_ADDR + crate::layout::MAILBOX_PLAYERS_OFFSET;
        N64Ram::new(&process, 0).write(players, &[0; 4])?;
        for _ in 0..=super::REFRESH_DRAWS {
            draw(11, &mut shown)?;
        }
        assert_eq!(slot_contents(&process, 0)?, 11, "back within the refresh");
        Ok(())
    }

    #[test]
    fn a_snapshot_listing_the_local_player_does_not_overwrite_another_slot() -> io::Result<()> {
        let process = game();
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut shown = ShownPlayers::default();

        apply_snapshot(
            &mailbox,
            id(0),
            &[(id(0), [9; PLAYER_STATE_SIZE])],
            &mut shown,
        )?;

        for slot in 0..15 {
            assert_eq!(slot_contents(&process, slot)?, 0);
        }
        Ok(())
    }

    #[test]
    fn a_join_is_asked_whether_to_go_on_while_it_waits_and_stops_when_told() -> io::Result<()> {
        // A server that is there and never answers: its socket takes what is sent.
        let silent = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let server = silent.local_addr()?;
        let started = Instant::now();
        let mut asked = 0;
        let mut go_on = || {
            asked += 1;
            asked < 4
        };
        let joined =
            Connection::join_unless((server, None), "", 0, Duration::from_secs(30), &mut go_on);
        assert_eq!(
            joined.err().map(|error| error.kind()),
            Some(io::ErrorKind::Interrupted)
        );
        // Asked again as it waits, which keeps a game going meanwhile, and let go at the no,
        // nowhere near the thirty seconds allowed.
        assert_eq!(asked, 4);
        assert!(started.elapsed() < Duration::from_secs(5));
        Ok(())
    }

    #[test]
    fn a_port_nobody_listens_at_is_waited_out_as_a_silent_server_is() -> io::Result<()> {
        // Linux reports an earlier send to a closed port as a refused connection, where
        // Windows reports it as a reset one: either is no answer yet, not the end of the join.
        assert!(super::is_quiet(&io::ErrorKind::ConnectionRefused.into()));
        assert!(super::is_quiet(&io::ErrorKind::ConnectionReset.into()));
        let closed = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))?.local_addr()?;
        let limit = Duration::from_millis(800);
        let started = Instant::now();
        let joined = Connection::join_within(closed, "", 0, limit);
        assert_eq!(
            joined.err().map(|error| error.kind()),
            Some(io::ErrorKind::TimedOut)
        );
        assert!(started.elapsed() >= limit);
        Ok(())
    }

    /// Acknowledgements taken over many packets go to the server as one, naming every stream,
    /// and no more often than the server sends again what it has not had acknowledged.
    #[test]
    fn acknowledgements_go_together_once_a_tick() {
        use b3313_protocol::Stream;
        let start = Instant::now();
        let mut due = super::AcksDue::default();
        for stream in [Stream::Chat, Stream::Coins, Stream::Chat, Stream::Attacks] {
            due.note(stream);
        }
        assert_eq!(
            due.take(start),
            [Stream::Chat, Stream::Coins, Stream::Attacks]
        );
        assert_eq!(due.take(start), []);
        // More, a moment later: kept until a tick has passed since the last.
        due.note(Stream::Chat);
        let soon = start + super::ACK_INTERVAL / 2;
        assert_eq!(due.take(soon), []);
        assert_eq!(due.take(start + super::ACK_INTERVAL), [Stream::Chat]);
    }

    /// A network gone for a moment, as while Wi-Fi moves to another access point, loses the
    /// packets sent meanwhile and is no reason to leave the session; whatever else a send says
    /// is.
    #[test]
    fn a_network_gone_for_a_moment_only_loses_what_is_sent() {
        for kind in [
            io::ErrorKind::NetworkUnreachable,
            io::ErrorKind::HostUnreachable,
            io::ErrorKind::NetworkDown,
            io::ErrorKind::AddrNotAvailable,
            io::ErrorKind::WouldBlock,
            io::ErrorKind::ConnectionReset,
        ] {
            assert!(super::is_lost_in_sending(&kind.into()), "{kind:?}");
        }
        for kind in [io::ErrorKind::PermissionDenied, io::ErrorKind::InvalidInput] {
            assert!(!super::is_lost_in_sending(&kind.into()), "{kind:?}");
        }
    }

    /// A link to `server` on which someone sends the bridge a refusal of its password, as from
    /// the server, at once each of the first two times it asks: before it has a cookie, and as
    /// it shows its password, ahead of the server's answer. Its threads run until the test
    /// ends.
    fn link_with_a_forged_refusal(
        server: std::net::SocketAddr,
    ) -> io::Result<std::net::SocketAddr> {
        use std::net::{Ipv4Addr, UdpSocket};
        use std::sync::{Arc, Mutex};
        let near = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?);
        let far = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?);
        far.connect(server)?;
        let address = near.local_addr()?;
        let bridge = Arc::new(Mutex::new(None));
        let (out_near, out_far, out_bridge) = (near.clone(), far.clone(), bridge.clone());
        std::thread::spawn(move || {
            let mut buffer = [0; 2048];
            let forged = Packet::Rejected(RejectReason::WrongPassword).encode();
            let mut asked = 0;
            while let Ok((length, from)) = out_near.recv_from(&mut buffer) {
                if let Ok(mut bridge) = out_bridge.lock() {
                    *bridge = Some(from);
                }
                let shows_password = Packet::decode(buffer.get(..length).unwrap_or_default())
                    .is_ok_and(
                        |hello| matches!(hello, Packet::Hello { cookie, .. } if cookie != 0),
                    );
                if asked == 0 || (asked == 1 && shows_password) {
                    asked += 1;
                    let _ = out_near.send_to(&forged, from);
                }
                let _ = out_far.send(buffer.get(..length).unwrap_or_default());
            }
        });
        std::thread::spawn(move || {
            let mut buffer = [0; 2048];
            while let Ok(length) = far.recv(&mut buffer) {
                if let Some(to) = bridge.lock().ok().and_then(|bridge| *bridge) {
                    let _ = near.send_to(buffer.get(..length).unwrap_or_default(), to);
                }
            }
        });
        Ok(address)
    }

    /// A refusal outside the handshake proves nothing: one forged does not keep a player out
    /// of a server that lets them in, and one the server means is still told within seconds.
    #[test]
    fn a_forged_refusal_is_outlasted_and_a_real_one_still_told_at_once() -> io::Result<()> {
        use b3313_server::{Config, StopOnDrop, serve};
        let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = std::sync::atomic::AtomicBool::new(false);
        let config = Config {
            password: "right".to_owned(),
            ..Config::default()
        };
        std::thread::scope(|scope| {
            scope.spawn(|| serve(&socket, config, &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let forging = link_with_a_forged_refusal(server)?;
            let joined = Connection::join_within(forging, "right", 0, Duration::from_secs(5));
            assert!(joined.is_ok(), "{:?}", joined.err());

            let started = Instant::now();
            let refused = Connection::join_within(server, "wrong", 0, Duration::from_secs(10));
            let error = refused.err().ok_or_else(|| io::Error::other("joined"))?;
            assert!(super::is_wrong_password(&error), "{error}");
            assert!(started.elapsed() < Duration::from_millis(2500));
            Ok(())
        })
    }

    #[test]
    fn a_player_said_to_be_beyond_any_level_is_not_given_to_the_game() -> io::Result<()> {
        let process = game();
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut shown = ShownPlayers::default();
        let at = |x: f32| {
            let mut state = [1; PLAYER_STATE_SIZE];
            if let Some(position) = state.get_mut(4..8) {
                position.copy_from_slice(&x.to_be_bytes());
            }
            state
        };
        // Far, but in a level as large as any; then a number too large for the game to turn
        // into a place on its screen, which a bridge may send though no game would.
        apply_snapshot(&mailbox, id(5), &[(id(0), at(-9000.0))], &mut shown)?;
        assert_eq!(slot_contents(&process, 0)?, 1);
        for beyond in [1.0e30, -2.0e6, f32::INFINITY, f32::NAN] {
            apply_snapshot(&mailbox, id(5), &[(id(0), at(beyond))], &mut shown)?;
            assert_eq!(slot_contents(&process, 0)?, 0, "{beyond}");
            apply_snapshot(&mailbox, id(5), &[(id(0), at(0.0))], &mut shown)?;
        }
        Ok(())
    }
}
