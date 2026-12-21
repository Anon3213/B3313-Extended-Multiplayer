//! The bridge's connection to the session server; the handshake that joins it is in
//! `handshake`. How a snapshot reaches the game is in `shown`.

mod handshake;
mod newest;
mod offer_link;
mod refusals;
#[cfg(test)]
mod tests;

pub use offer_link::OfferLink;
pub(crate) use refusals::is_no_network;
pub use refusals::{
    OtherSave, WrongPassword, WrongServer, is_other_save, is_session_full, is_wrong_password,
    wrong_server,
};

use crate::mailbox::{ObjectsOut, RemoteSlot, RingCoin, RingInteraction};
use crate::objects::ObjectNews;
use b3313_protocol::metrics::{LinkMeter, LinkReport};
use b3313_protocol::secure::{Channel, PublicKey, Token};
use b3313_protocol::{
    Ack, ChatLine, Claim, Coin, Features, GameSettings, Hit, HitKind, Hurt, Inbox, Interaction,
    MAX_COIN_VALUE, MAX_COINS_PER_PACKET, MAX_DATAGRAM_SIZE, MAX_HITS_PER_PACKET,
    MAX_INTERACTIONS_PER_PACKET, MAX_STARS_PER_PACKET, Message, ModMessage, Mode, Name,
    ObjectState, Outbox, Outfit, Packet, Ping, PlayerId, PlayerState, PlayerUpdate, Progress,
    RemoveReason, RosterEntry, Rules, Sighting, Star, StarNews, Stream, Terms, Timer,
    UNCOUNTED_COIN, WorldInputs, is_oversized_datagram, seal_all, unbundle,
};
use newest::LastWords;
use refusals::{OtherVersion, refusal};
use std::collections::VecDeque;
use std::io;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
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
/// How long a join waits on, once refused outside the handshake (of the password, or of the
/// protocol's version), for an Accept that says otherwise: nobody seals such a refusal, and
/// anyone who can send from the server's address could have sent one. The server's own answer
/// comes within a round trip, and a refusal it means is told when the wait is over, and is
/// final: a join tried again would show the server a wrong password more.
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
    /// How the game plays in the session, if the server sent it.
    pub settings: Option<GameSettings>,
    /// Places other players marked, as the server sent them: each comes more than once.
    pub pings: Vec<Ping>,
    /// The game the session plays, or that none is, if the server sent it.
    pub mode: Option<Option<Mode>>,
    /// The session's timer and each player's stars since it was reset, if the server sent it.
    pub timer: Option<Timer>,
    /// What the server sent of the recompiled game's mods, in the order it arrived, for the
    /// game's link (`crate::mod_link`) to pass on.
    pub mods: Vec<ModMessage>,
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
    /// The latest of what the server sends whole, so that none come late takes it back.
    last_words: LastWords,
    /// What both this program and the server can do, as the handshake listed it: messages of
    /// no other feature are sent.
    features: Features,
    /// What was sent since the last `flush`, to go out bundled.
    outgoing: Vec<Packet>,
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
            Ok(Packet::Welcome {
                player,
                token,
                features,
            }) => {
                let met = shaken.met;
                let welcome = (player, token, features);
                let mut joined = Self::joined(shaken.socket, welcome, shaken.channel, met)?;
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
    ///
    /// Where the terms say the server offers mods, the asking's channel comes too: the server
    /// keeps it a while for the mods to be fetched over.
    pub fn ask(
        (server, key): (SocketAddr, Option<PublicKey>),
        password: &str,
        game: u8,
        limit: Duration,
        go_on: &mut dyn FnMut() -> bool,
    ) -> io::Result<(Terms, Option<OfferLink>)> {
        let asking = Playing {
            game,
            claim: Claim::Ask,
        };
        let shaken = Self::shake_hands(server, password, asking, limit, go_on)?;
        let met = shaken.met;
        let mut link = None;
        let terms = match Packet::decode(&shaken.payload) {
            Ok(Packet::Terms(terms)) => {
                if terms.mods > 0 {
                    link = Some(OfferLink::new(shaken.socket, shaken.channel)?);
                }
                terms
            }
            Ok(Packet::Welcome {
                player,
                token,
                features,
            }) => {
                let welcome = (player, token, features);
                Self::joined(shaken.socket, welcome, shaken.channel, met)?.leave();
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
            _ => Ok((terms, link)),
        }
    }

    /// The connection the server welcomed this player to, as `player` with `token`, saying it
    /// can do `features`.
    fn joined(
        socket: UdpSocket,
        (player, token, features): (PlayerId, Token, Features),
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
            last_words: LastWords::default(),
            features: features.shared(Features::OURS),
            outgoing: Vec::new(),
        })
    }

    /// Tells the server who this player is: the name they chose, if any, and the host password,
    /// if this bridge has one. Sent until the server's roster lists this player.
    pub fn introduce(&mut self, name: Option<&Name>, outfit: Option<Outfit>, host_password: &str) {
        self.send(Packet::Introduce {
            name: name.cloned(),
            outfit,
            host_password: host_password.to_owned(),
            returning: self.returning,
        });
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
    pub fn wear(&mut self, outfit: Outfit) {
        self.send(Packet::Wear(outfit));
    }

    /// Tells the server that a warp took this player's game to `level` and `area`, as a game's
    /// trip there would: a place it may send players to. Sent once; one lost is made good by
    /// the next warp there.
    pub fn reached(&mut self, (level, area): (i16, u8)) {
        self.send(Packet::Reached { level, area });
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
    pub fn send_says(&mut self) {
        if let Some((id, text)) = self.says.batch(1).pop() {
            self.send(Packet::Say { id, text });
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
            self.send(Packet::Acks(acks));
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
    pub fn send_stars(&mut self) {
        if !self.stars.is_empty() {
            let batch = self.stars.batch(MAX_STARS_PER_PACKET);
            self.send(Packet::Stars(batch));
        }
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
    pub fn send_state(&mut self, state: PlayerState) {
        self.sequence = self.sequence.wrapping_add(1);
        self.send(Packet::State {
            sequence: self.sequence,
            state,
        });
    }

    /// Keeps this player in the session while the game has no state to send, as in menus.
    pub fn keep_alive(&mut self, away: bool) {
        self.sequence = self.sequence.wrapping_add(1);
        self.send(Packet::Alive {
            sequence: self.sequence,
            away,
        });
    }

    /// Queues a message of the recompiled game's mods, which goes only to a server that
    /// shares them.
    pub fn send_mod(&mut self, message: ModMessage) {
        self.send(Packet::Mods(message));
    }

    /// Queues `packet` to go with whatever else is sent before the next `flush`, as `poll` does
    /// first: one datagram for all a send slot sends, where each message was one before. A
    /// message of a feature the server did not list is never sent.
    fn send(&mut self, packet: Packet) {
        if packet
            .feature()
            .is_none_or(|feature| self.features.has(feature))
        {
            self.outgoing.push(packet);
        }
    }

    /// Sends what was queued, bundled, in as few datagrams as hold it. A poll does it first, so
    /// only what must leave before this connection's next poll needs it.
    ///
    /// # Errors
    /// Fails if the socket fails, or the channel's nonces are used up.
    pub fn flush(&mut self) -> io::Result<()> {
        if self.outgoing.is_empty() {
            return Ok(());
        }
        let messages = std::mem::take(&mut self.outgoing);
        let leaving = Instant::now();
        for message in &messages {
            if let Packet::Ping { id } = message
                && let Some((_, sent)) = self.pings.iter_mut().find(|(ping, _)| ping == id)
            {
                *sent = leaving;
            }
        }
        for datagram in seal_all(&mut self.channel, &messages).map_err(io::Error::other)? {
            match self.socket.send(&datagram) {
                Err(error) if !is_lost_in_sending(&error) => return Err(error),
                // A datagram not sent is counted as one lost on the way.
                _ => self.meter.sent(datagram.len()),
            }
        }
        Ok(())
    }

    /// Offers this game's world to the session, which adopts it if this player is the world
    /// owner, the player longest in the session.
    pub fn offer_world(&mut self, world: &WorldInputs) {
        self.send(Packet::OfferWorld(Box::new(*world)));
    }

    /// Sends a ping once a `PING_INTERVAL` has passed since the last one.
    pub fn ping_if_due(&mut self, now: Instant) {
        if self
            .last_ping
            .is_some_and(|sent| now.saturating_duration_since(sent) < PING_INTERVAL)
        {
            return;
        }
        let id = self.next_ping;
        self.next_ping = id.wrapping_add(1);
        self.last_ping = Some(now);
        if self.pings.len() == PINGS_IN_FLIGHT {
            self.pings.pop_front();
        }
        // Timed again as it leaves (`flush`), so the round trip is the network's alone.
        self.pings.push_back((id, now));
        self.send(Packet::Ping { id });
    }

    /// Returns a report of this link once per `REPORT_INTERVAL`.
    pub fn report_if_due(&mut self, now: Instant) -> Option<LinkReport> {
        self.meter.report_if_due(now)
    }

    /// Sends what was queued since the last poll, then waits until `until` and returns what
    /// arrived (`Received`): the snapshots, the world, and what else the server sent.
    ///
    /// It checks the socket every `POLL_STEP` while waiting, so each Pong is timed within that of
    /// its arrival. When `until` has passed, it still takes what is already waiting. Its
    /// acknowledgements of what arrived go with what is sent next.
    ///
    /// # Errors
    /// Fails if the socket fails.
    pub fn poll(&mut self, until: Instant) -> io::Result<Received> {
        self.flush()?;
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
        // A bundle is taken whole or not at all, as a datagram is.
        let Ok(messages) = unbundle(&inner) else {
            return;
        };
        self.last_heard = arrived;
        self.meter.received(data.len());
        for message in messages {
            self.take(message, nonce, arrived, received);
        }
    }

    /// Takes one message of what the server sent, which arrived at `arrived` in the datagram
    /// sealed under `nonce`; one of the kinds it never sends is passed over.
    fn take(&mut self, message: Packet, nonce: u64, arrived: Instant, received: &mut Received) {
        match message {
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
                if self.last_words.roster.take(nonce) {
                    received.roster = Some(roster);
                }
            }
            Packet::Said(lines) => {
                self.take_said(lines, received);
                self.acknowledge(Stream::Chat);
            }
            Packet::Acks(acks) => self.acknowledged(&acks),
            Packet::Rules(rules) => {
                if self.last_words.rules.take(nonce) {
                    received.rules = Some(rules);
                }
            }
            Packet::Settings(settings) => {
                if self.last_words.settings.take(nonce) {
                    received.settings = Some(settings);
                }
            }
            Packet::Pinged(ping) => received.pings.push(ping),
            Packet::Mode(mode) => {
                if self.last_words.mode.take(nonce) {
                    received.mode = Some(mode);
                }
            }
            Packet::Timer(timer) => {
                if self.last_words.timer.take(nonce) {
                    received.timer = Some(timer);
                }
            }
            Packet::Mods(message) => received.mods.push(message),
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
                let Some(news) = self.last_words.objects.take(news, nonce) else {
                    return;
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
    pub fn send_hits(&mut self) {
        if !self.hits.is_empty() {
            let batch = self.hits.batch(MAX_HITS_PER_PACKET);
            self.send(Packet::Hits(batch));
        }
    }

    /// Reports the game's synced objects: which are gone, and `states` of those it owns.
    pub fn send_objects(
        &mut self,
        out: &ObjectsOut,
        states: Vec<ObjectState>,
        gone_children: Vec<u16>,
    ) {
        let (level, area) = out.place;
        self.send(Packet::Objects {
            level,
            area,
            // The slot this player's state went in just now: both were read together.
            sequence: self.sequence,
            gone: out.gone,
            gone_children,
            states,
        });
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
    pub fn send_coins(&mut self) {
        if !self.coins.is_empty() {
            let batch = self.coins.batch(MAX_COINS_PER_PACKET);
            self.send(Packet::Coins(batch));
        }
    }

    /// Reports what this game got during the session.
    pub fn send_progress(&mut self, gains: &Progress) {
        self.send(Packet::Progress(Box::new(*gains)));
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
    pub fn send_interactions(&mut self) {
        if !self.interactions.is_empty() {
            let batch = self.interactions.batch(MAX_INTERACTIONS_PER_PACKET);
            self.send(Packet::Interactions(batch));
        }
    }

    #[must_use]
    pub fn is_server_alive(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_heard) < SERVER_TIMEOUT
    }

    /// Tells the server this player is leaving for good, so their name and role are free at
    /// once. Best effort: the server times out silent players.
    pub fn leave(&mut self) {
        self.send(Packet::Bye { returning: false });
        let _ = self.flush();
    }

    /// Tells the server this connection is over and the player will join again, as before
    /// each try to: a server that still has them frees their place and keeps their name and
    /// role for the token. Best effort, as `leave`.
    pub fn leave_to_return(&mut self) {
        self.send(Packet::Bye { returning: true });
        let _ = self.flush();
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
                let features = b3313_protocol::Features::OURS;
                let welcome = Packet::Welcome {
                    player,
                    token,
                    features,
                }
                .encode();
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
