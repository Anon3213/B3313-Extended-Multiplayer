//! The link between the bridge and a recompiled game that runs Lua mods (`crate::recomp`): a
//! TCP connection on 127.0.0.1, which the game opens to the address `Recomp::start` names in
//! its environment (`ADDRESS_VARIABLE`) and proves by the secret named beside it
//! (`SECRET_VARIABLE`), as anything on the PC may connect to that port.
//!
//! The link carries the mods' messages of the protocol (`b3313_protocol::mods`) as the network
//! does, and two of its own. It is reliable and the network is not, so the bridge does all the
//! network needs and the game none of it: it says the game's list of mods to the server again
//! until the server answers it, sends the items of each lane again until the server has taken
//! them, passes on how far the game has applied each mod at most ten times a second, and keeps
//! within its own share of the server's limit on messages (`packets_per_second`), which the
//! game's other messages leave about half of.
//!
//! A frame is its length in two bytes, high byte first, then a message:
//! - `Hello`, the game's first: kind 1, then the secret's 16 bytes. Anything else first, or a
//!   wrong secret, closes the connection.
//! - `Session`, to the game: kind 2, then this player's number in the session. Each one begins
//!   anew: the game plays its mods alone until the server shares them again, as after the
//!   bridge joined again, when it is told whatever the number. A game whose link closes plays
//!   them alone from then on.
//! - Every other frame is a `ModMessage` as `to_bytes` writes it. A game gives its whole list
//!   of mods as `ModsRun` parts one after another; the bridge says it to the server under a
//!   number of its own, and tells the game the server's `ModsShared` under the game's. A game
//!   sends each lane item once, numbered from 1 in each round, keeps at most
//!   `LANE_BYTES_MOST` of a lane not yet taken (`network_send` is refused past it), and says
//!   `ModApplied` after each `ModIn` it applied.

use crate::client::Connection;
use b3313_protocol::mods::{MODS_PER_MESSAGE, ModId, ModMessage, Out, outs_that_fit};
use b3313_protocol::secure::random_bytes;
use b3313_protocol::{MAX_BUNDLE_SIZE, PlayerId};
use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

/// The variable that tells the game where the link listens, as `127.0.0.1:<port>`.
pub const ADDRESS_VARIABLE: &str = "B3313_MOD_LINK";
/// The variable that tells the game the link's secret, as 32 hexadecimal digits.
pub const SECRET_VARIABLE: &str = "B3313_MOD_LINK_SECRET";

const SECRET_SIZE: usize = 16;
const KIND_HELLO: u8 = 1;
const KIND_SESSION: u8 = 2;
/// The longest frame: every mod message fits a bundle.
const FRAME_MOST: usize = MAX_BUNDLE_SIZE;
/// The most of a lane's items that a game keeps sent and not yet taken, each counted as the
/// bytes of a `ModOut` holding it alone.
pub const LANE_BYTES_MOST: usize = 16 * 1024;
/// The most the bridge keeps of a lane before it closes the link: twice what the game keeps,
/// so that a game counting a little otherwise is not cut off for it, and the bridge's memory
/// is bounded all the same.
const LANE_BYTES_HELD: usize = 2 * LANE_BYTES_MOST;
/// The most waiting to be written to the game: one that reads none of it is lost.
const TO_GAME_MOST: usize = 1 << 20;
/// The most read from the game in one turn, so that a game sending fast cannot hold the
/// session up.
const FROM_GAME_PER_TURN: usize = 64 * 1024;
/// How long a connection has to say its `Hello`.
const HELLO_WITHIN: Duration = Duration::from_secs(5);
/// How long the list is waited on before it is said again.
const RUN_AGAIN_AFTER: Duration = Duration::from_secs(1);
/// How long a lane's oldest item sent is waited on before the lane is sent again from it, as
/// the server sends its own again (`RESEND_AFTER` there).
const OUT_AGAIN_AFTER: Duration = Duration::from_millis(300);
/// How often how far the game has applied each mod is passed on.
const APPLIED_EVERY: Duration = Duration::from_millis(100);
/// One message to the server may go every so often, beyond a few at once: 40 a second, where
/// the server takes 120 (`packets_per_second`) and the game's own messages are about 60.
const MESSAGE_EVERY: Duration = Duration::from_millis(25);
const MESSAGES_AT_ONCE: u32 = 8;

/// Where the server's messages go: the session's connection, or a test's.
pub trait ToServer {
    /// This player's number in the session.
    fn player(&self) -> PlayerId;
    fn send_mod(&mut self, message: ModMessage);
}

impl ToServer for Connection {
    fn player(&self) -> PlayerId {
        Self::player(self)
    }

    fn send_mod(&mut self, message: ModMessage) {
        Self::send_mod(self, message);
    }
}

/// The port the game connects to, and the secret it proves itself by. It lasts as long as the
/// session's options, through every time the bridge joins again.
#[derive(Clone)]
pub struct ModListener {
    listener: Arc<TcpListener>,
    secret: [u8; SECRET_SIZE],
}

// Without the secret, which the options' printing must never show.
impl std::fmt::Debug for ModListener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModListener")
            .field("listener", &self.listener)
            .finish_non_exhaustive()
    }
}

impl ModListener {
    /// Listens on a port of 127.0.0.1 the system chooses, with a new secret.
    ///
    /// # Errors
    /// Fails if no port can be had, or the system gives no random numbers.
    pub fn open() -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let secret = random_bytes().map_err(io::Error::other)?;
        Ok(Self {
            listener: Arc::new(listener),
            secret,
        })
    }

    /// The variables the game is started with, to find the link and prove itself to it.
    ///
    /// # Errors
    /// Fails if the system cannot say which port it listens on.
    pub fn environment(&self) -> io::Result<[(&'static str, String); 2]> {
        let address = self.listener.local_addr()?.to_string();
        let secret = self
            .secret
            .iter()
            .flat_map(|byte| [byte >> 4, byte & 0xF])
            .filter_map(|digit| char::from_digit(u32::from(digit), 16))
            .collect();
        Ok([(ADDRESS_VARIABLE, address), (SECRET_VARIABLE, secret)])
    }

    /// Whether `said` is the secret, compared in a time that does not tell how much of it is.
    fn is_secret(&self, said: &[u8]) -> bool {
        said.len() == SECRET_SIZE
            && said
                .iter()
                .zip(self.secret)
                .fold(0, |differ, (a, b)| differ | (a ^ b))
                == 0
    }
}

/// The game's connection.
#[derive(Debug)]
struct GameLink {
    stream: TcpStream,
    proven: bool,
    opened: Instant,
    incoming: Vec<u8>,
    outgoing: Vec<u8>,
    /// The game's list being given in parts: its number, how many it has, and those so far.
    part: Option<(u16, u8, Vec<ModId>)>,
}

impl GameLink {
    fn new(stream: TcpStream, now: Instant) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        stream.set_nodelay(true)?;
        Ok(Self {
            stream,
            proven: false,
            opened: now,
            incoming: Vec::new(),
            outgoing: Vec::new(),
            part: None,
        })
    }

    /// Reads what the game sent, up to `FROM_GAME_PER_TURN`.
    ///
    /// # Errors
    /// Fails if the connection did, or the game closed it.
    fn read(&mut self) -> io::Result<()> {
        let mut buffer = [0; 4096];
        let mut taken = 0;
        while taken < FROM_GAME_PER_TURN {
            match self.stream.read(&mut buffer) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(count) => {
                    self.incoming
                        .extend_from_slice(buffer.get(..count).unwrap_or_default());
                    taken += count;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// The next whole frame read, if any.
    ///
    /// # Errors
    /// Fails for a frame empty or longer than any message.
    fn next_frame(&mut self) -> io::Result<Option<Vec<u8>>> {
        let Some(&[high, low]) = self.incoming.get(..2) else {
            return Ok(None);
        };
        let length = usize::from(u16::from_be_bytes([high, low]));
        if length == 0 || length > FRAME_MOST {
            return Err(io::Error::other(
                "a frame of the mods' link out of its bounds",
            ));
        }
        if self.incoming.len() < 2 + length {
            return Ok(None);
        }
        let frame = self.incoming.get(2..2 + length).map(<[u8]>::to_vec);
        self.incoming.drain(..2 + length);
        Ok(frame)
    }

    /// Queues `frame` for the game.
    ///
    /// # Errors
    /// Fails if the game has left too much unread.
    fn queue(&mut self, frame: &[u8]) -> io::Result<()> {
        let length = u16::try_from(frame.len()).map_err(io::Error::other)?;
        if self.outgoing.len() + frame.len() > TO_GAME_MOST {
            return Err(io::Error::other("the game reads none of its mods' link"));
        }
        self.outgoing.extend_from_slice(&length.to_be_bytes());
        self.outgoing.extend_from_slice(frame);
        Ok(())
    }

    /// Writes what is queued, as much as the connection takes now.
    ///
    /// # Errors
    /// Fails if the connection did.
    fn write(&mut self) -> io::Result<()> {
        while !self.outgoing.is_empty() {
            match self.stream.write(&self.outgoing) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => {
                    self.outgoing.drain(..count);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

/// The game's list of mods as the server is told it.
#[derive(Debug)]
struct RunList {
    /// The number the server knows it by, the bridge's own.
    number: u16,
    /// The game's own number for it; none for the empty list the bridge says when the game is
    /// gone, so that the server lets it leave every mod.
    games: Option<u16>,
    mods: Vec<ModId>,
}

/// A lane's items the server has not yet taken, oldest first.
#[derive(Debug, Default)]
struct Lane {
    items: VecDeque<(u32, Out, usize)>,
    bytes: usize,
    /// The number the game's next item must have.
    next: u32,
    /// The last item sent.
    sent_to: u32,
    /// Since when the oldest item sent has waited to be taken.
    waiting_since: Option<Instant>,
}

impl Lane {
    fn first(&self) -> Option<u32> {
        self.items.front().map(|&(id, _, _)| id)
    }

    /// Lets go of the items the server took, up to `out`.
    fn taken(&mut self, out: u32, now: Instant) {
        let before = self.items.len();
        while let Some(&(id, _, size)) = self.items.front()
            && id <= out
        {
            self.items.pop_front();
            self.bytes -= size;
        }
        if self.items.len() != before {
            self.waiting_since = (self.sent_to >= self.first().unwrap_or(u32::MAX)).then_some(now);
        }
    }
}

/// Messages to the server allowed now: one every `MESSAGE_EVERY`, up to `MESSAGES_AT_ONCE`.
#[derive(Debug)]
struct Pace {
    allowed: u32,
    at: Instant,
}

impl Pace {
    fn take(&mut self, now: Instant) -> bool {
        let earned = now.saturating_duration_since(self.at).as_millis() / MESSAGE_EVERY.as_millis();
        let earned = u32::try_from(earned).unwrap_or(u32::MAX);
        if earned > 0 {
            self.allowed = self.allowed.saturating_add(earned).min(MESSAGES_AT_ONCE);
            self.at = if self.allowed == MESSAGES_AT_ONCE {
                now
            } else {
                self.at + MESSAGE_EVERY * earned
            };
        }
        let allowed = self.allowed > 0;
        self.allowed = self.allowed.saturating_sub(1);
        allowed
    }
}

/// The link, kept by the session from one turn to the next.
#[derive(Debug)]
pub struct ModLink {
    listener: ModListener,
    game: Option<GameLink>,
    /// The number the game was last told is its own; none until it is told.
    told: Option<PlayerId>,
    list: Option<RunList>,
    /// The last number a list was said under.
    numbers: u16,
    /// Whether the server answered the list.
    answered: bool,
    list_sent: Option<Instant>,
    lanes: BTreeMap<(u8, u8), Lane>,
    applied: BTreeMap<(u8, u8), u32>,
    applied_sent: Option<Instant>,
    pace: Pace,
}

impl ModLink {
    #[must_use]
    pub fn new(listener: ModListener, now: Instant) -> Self {
        Self {
            listener,
            game: None,
            told: None,
            list: None,
            numbers: 0,
            answered: false,
            list_sent: None,
            lanes: BTreeMap::new(),
            applied: BTreeMap::new(),
            applied_sent: None,
            pace: Pace {
                allowed: MESSAGES_AT_ONCE,
                at: now,
            },
        }
    }

    /// The bridge joined the session again, as another player perhaps, whom the server knows
    /// in no mod: the game begins anew, and its list is said again.
    #[must_use]
    pub fn joined_again(mut self) -> Self {
        self.told = None;
        self.lanes.clear();
        self.applied.clear();
        if let Some(list) = self.list.take() {
            self.say_list(list.mods, list.games);
        }
        self
    }

    /// One turn: takes in a game that connects and what it sent, passes on what the server sent
    /// (`from_server`), and sends what is due.
    pub fn turn(&mut self, server: &mut impl ToServer, from_server: Vec<ModMessage>, now: Instant) {
        self.accept(now);
        if let Err(_lost) = self.hear_game(server, now) {
            self.lose_game();
        }
        self.tell_number(server.player());
        self.hear_server(from_server, now);
        self.send_due(server, now);
        let written = self.game.as_mut().map_or(Ok(()), GameLink::write);
        if written.is_err() {
            self.lose_game();
        }
    }

    /// Takes a game that connects, unless one has proven itself already, and lets go of one
    /// that has not said its `Hello` in time.
    fn accept(&mut self, now: Instant) {
        loop {
            match self.listener.listener.accept() {
                Ok((stream, _)) => {
                    if self.game.as_ref().is_some_and(|game| game.proven) {
                        continue;
                    }
                    self.game = GameLink::new(stream, now).ok();
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        if self.game.as_ref().is_some_and(|game| {
            !game.proven && now.saturating_duration_since(game.opened) >= HELLO_WITHIN
        }) {
            self.game = None;
        }
    }

    /// Takes in what the game sent.
    ///
    /// # Errors
    /// Fails if the game broke the link's rules, or its connection failed: it is then lost.
    fn hear_game(&mut self, server: &mut impl ToServer, now: Instant) -> io::Result<()> {
        let Some(game) = &mut self.game else {
            return Ok(());
        };
        game.read()?;
        while let Some(game) = &mut self.game
            && let Some(frame) = game.next_frame()?
        {
            if game.proven {
                let message = ModMessage::from_bytes(&frame).map_err(io::Error::other)?;
                self.take_from_game(message, server, now)?;
            } else if frame.first() == Some(&KIND_HELLO)
                && self.listener.is_secret(frame.get(1..).unwrap_or_default())
            {
                game.proven = true;
                self.game_proven();
            } else {
                return Err(io::Error::other(
                    "a connection to the mods' link not proven",
                ));
            }
        }
        Ok(())
    }

    /// A game proved itself: it is told its number, and whatever an earlier one ran is left.
    fn game_proven(&mut self) {
        self.told = None;
        self.lanes.clear();
        self.applied.clear();
        if self.list.as_ref().is_some_and(|list| !list.mods.is_empty()) {
            self.say_list(Vec::new(), None);
        }
    }

    /// The game is gone: the server is told it runs no mod.
    fn lose_game(&mut self) {
        self.game = None;
        self.told = None;
        self.lanes.clear();
        self.applied.clear();
        if self.list.as_ref().is_some_and(|list| !list.mods.is_empty()) {
            self.say_list(Vec::new(), None);
        }
    }

    /// Says `mods` to the server, as the game's list numbered `games`, under the next number.
    fn say_list(&mut self, mods: Vec<ModId>, games: Option<u16>) {
        self.numbers = self.numbers.wrapping_add(1);
        self.list = Some(RunList {
            number: self.numbers,
            games,
            mods,
        });
        self.answered = false;
        self.list_sent = None;
    }

    /// Takes one message of the game's.
    ///
    /// # Errors
    /// Fails if the game kept more of a lane than it may.
    fn take_from_game(
        &mut self,
        message: ModMessage,
        server: &mut impl ToServer,
        now: Instant,
    ) -> io::Result<()> {
        match message {
            ModMessage::ModsRun {
                list,
                first,
                total,
                mods,
            } => self.take_list_part(list, (first, total), mods),
            ModMessage::ModOut {
                number,
                round,
                items,
            } => {
                let lane = self.lanes.entry((number, round)).or_default();
                for (id, item) in items {
                    // The first of a lane is numbered 1, and each after the one before.
                    if id != lane.next.max(1) {
                        continue;
                    }
                    let size = ModMessage::ModOut {
                        number,
                        round,
                        items: vec![(id, item.clone())],
                    }
                    .to_bytes()
                    .len();
                    if lane.bytes + size > LANE_BYTES_HELD {
                        return Err(io::Error::other("a mod's lane past its room"));
                    }
                    lane.bytes += size;
                    lane.items.push_back((id, item, size));
                    lane.next = id.wrapping_add(1);
                }
            }
            ModMessage::ModApplied {
                number,
                round,
                applied,
            } => {
                self.applied.insert((number, round), applied);
            }
            ModMessage::ModCast { .. } => {
                // Sent once, and lost past the allowance, as the network may lose it anyway.
                if self.pace.take(now) {
                    server.send_mod(message);
                }
            }
            // What the server alone sends.
            ModMessage::ModsShared { .. }
            | ModMessage::ModTaken { .. }
            | ModMessage::ModIn { .. } => {}
        }
        Ok(())
    }

    /// Takes a part of the game's list, which is said to the server once whole.
    fn take_list_part(&mut self, list: u16, (first, total): (u8, u8), mods: Vec<ModId>) {
        let Some(game) = &mut self.game else {
            return;
        };
        if first == 0 {
            game.part = Some((list, total, Vec::new()));
        }
        let whole = match &mut game.part {
            Some((number, count, so_far))
                if *number == list && *count == total && usize::from(first) == so_far.len() =>
            {
                so_far.extend(mods);
                so_far.len() >= usize::from(total)
            }
            // A part out of its place: the list is given again from its first.
            _ => {
                game.part = None;
                false
            }
        };
        if whole && let Some((number, _, mods)) = game.part.take() {
            self.say_list(mods, Some(number));
        }
    }

    /// Tells the game its number in the session, if it was not told it.
    fn tell_number(&mut self, player: PlayerId) {
        let Some(game) = self.game.as_mut().filter(|game| game.proven) else {
            return;
        };
        if self.told == Some(player) {
            return;
        }
        if game.queue(&[KIND_SESSION, player.get()]).is_ok() {
            self.told = Some(player);
        } else {
            self.lose_game();
        }
    }

    /// Passes on what the server sent, and lets go of what it took.
    fn hear_server(&mut self, messages: Vec<ModMessage>, now: Instant) {
        for message in messages {
            let forward = match message {
                ModMessage::ModsShared { list, shares } => {
                    let Some(ours) = self.list.as_ref().filter(|ours| ours.number == list) else {
                        continue;
                    };
                    self.answered = true;
                    let shared = |&(number, round): &(u8, u8)| {
                        shares
                            .iter()
                            .flatten()
                            .any(|share| share.number == number && share.round == round)
                    };
                    self.lanes.retain(|key, _| shared(key));
                    self.applied.retain(|key, _| shared(key));
                    let Some(games) = ours.games else {
                        continue;
                    };
                    ModMessage::ModsShared {
                        list: games,
                        shares,
                    }
                }
                ModMessage::ModTaken {
                    number, round, out, ..
                } => {
                    if let Some(lane) = self.lanes.get_mut(&(number, round)) {
                        lane.taken(out, now);
                    }
                    message
                }
                ModMessage::ModIn { .. } | ModMessage::ModCast { .. } => message,
                // What games alone send.
                ModMessage::ModsRun { .. }
                | ModMessage::ModOut { .. }
                | ModMessage::ModApplied { .. } => continue,
            };
            self.pass_to_game(&forward);
        }
    }

    /// Passes `message` on to the game, if one has proven itself and been told its number.
    fn pass_to_game(&mut self, message: &ModMessage) {
        let Some(game) = self.game.as_mut().filter(|game| game.proven) else {
            return;
        };
        if self.told.is_some() && game.queue(&message.to_bytes()).is_err() {
            self.lose_game();
        }
    }

    /// Sends the server what is due: the list until answered, how far the game applied each
    /// mod, and the lanes' items, within the allowance.
    fn send_due(&mut self, server: &mut impl ToServer, now: Instant) {
        let list_due = self
            .list_sent
            .is_none_or(|sent| now.saturating_duration_since(sent) >= RUN_AGAIN_AFTER);
        if let Some(list) = self.list.as_ref().filter(|_| !self.answered && list_due) {
            // Not paced: a few parts a second at most.
            send_list(server, list);
            self.list_sent = Some(now);
        }
        let applied_due = self
            .applied_sent
            .is_none_or(|sent| now.saturating_duration_since(sent) >= APPLIED_EVERY);
        if applied_due && !self.applied.is_empty() {
            self.applied_sent = Some(now);
            while let Some(entry) = self.applied.first_entry() {
                if !self.pace.take(now) {
                    break;
                }
                let ((number, round), applied) = entry.remove_entry();
                server.send_mod(ModMessage::ModApplied {
                    number,
                    round,
                    applied,
                });
            }
        }
        for (&(number, round), lane) in &mut self.lanes {
            send_lane(server, (number, round), lane, &mut self.pace, now);
        }
    }
}

/// Says `list` to the server, in as many parts as it takes.
fn send_list(server: &mut impl ToServer, list: &RunList) {
    let total = u8::try_from(list.mods.len()).unwrap_or(u8::MAX);
    let mut parts = list.mods.chunks(MODS_PER_MESSAGE).peekable();
    if parts.peek().is_none() {
        server.send_mod(ModMessage::ModsRun {
            list: list.number,
            first: 0,
            total: 0,
            mods: Vec::new(),
        });
    }
    let mut first = 0_u8;
    for part in parts {
        server.send_mod(ModMessage::ModsRun {
            list: list.number,
            first,
            total,
            mods: part.to_vec(),
        });
        first = first.saturating_add(u8::try_from(part.len()).unwrap_or(u8::MAX));
    }
}

/// Sends a lane's items not yet sent, or all again from its oldest if that has waited too
/// long, as many as the allowance lets.
fn send_lane(
    server: &mut impl ToServer,
    (number, round): (u8, u8),
    lane: &mut Lane,
    pace: &mut Pace,
    now: Instant,
) {
    let Some(first) = lane.first() else {
        return;
    };
    if lane
        .waiting_since
        .is_some_and(|since| now.saturating_duration_since(since) >= OUT_AGAIN_AFTER)
    {
        lane.sent_to = first.wrapping_sub(1);
        lane.waiting_since = None;
    }
    let unsent: Vec<(u32, Out)> = lane
        .items
        .iter()
        .filter(|&&(id, _, _)| id > lane.sent_to)
        .map(|(id, item, _)| (*id, item.clone()))
        .collect();
    let mut rest = unsent.as_slice();
    while !rest.is_empty() && pace.take(now) {
        let count = outs_that_fit(rest).max(1);
        let (these, after) = rest.split_at(count.min(rest.len()));
        rest = after;
        if let Some(&(last, _)) = these.last() {
            lane.sent_to = last;
        }
        lane.waiting_since.get_or_insert(now);
        server.send_mod(ModMessage::ModOut {
            number,
            round,
            items: these.to_vec(),
        });
    }
}
