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
//! game's other messages leave about half of. Of that share a message sent once (`ModCast`)
//! goes first, as it is lost where a lane's item waits.
//!
//! A frame is its length in two bytes, high byte first, then a message:
//! - `Hello`, the game's first: kind 1, the version of the link it speaks (`LINK_VERSION`, or
//!   an older one back to `OLDEST_LINK_VERSION`, whose frames the bridge then sends it and no
//!   other), then the secret's 16 bytes. Anything else first, or a wrong secret, closes the
//!   connection. A few connections may wait to prove themselves at once, so that another
//!   program connecting cannot keep the game out; the first to prove itself is the game's, and
//!   the rest are closed.
//! - `Refused`, to a game that proved itself by the secret but speaks another version: kind 3,
//!   then the bridge's version; the connection is then closed, and the game says which program
//!   to update. The kind and version of a `Hello`, the secret after them, and this frame keep
//!   their places in every version, so any two programs can tell each other apart.
//! - `Session`, to the game: kind 2, then this player's number in the session, before anything
//!   else is passed to it. Each one begins anew: the game plays its mods alone until the server
//!   shares them again, as after the bridge joined again, when it is told whatever the number.
//!   A game whose link closes plays them alone from then on.
//! - Every other frame is a `ModMessage` as `to_bytes` writes it. A game gives its whole list
//!   of mods as `ModsRun` parts one after another; the bridge says it to the server under a
//!   number of its own, and tells the game the server's `ModsShared` under the game's. The same
//!   list given again is the same request: the answer it had is passed on again. A game sends
//!   each lane item of a share the server gave once, numbered from 1 in each round, with none
//!   missing (one missing closes the link), keeps at most `LANE_BYTES_MOST` of a lane not yet
//!   taken (`network_send` is refused past it), and says `ModApplied` after each `ModIn`.
//! - The chat, which a game linked draws itself (`crate::game_chat`), sent only after the
//!   `Session`, every line kept once a game proves itself and each new one after; text is UTF-8
//!   to the frame's end, a name its length in a byte then its bytes, a color three bytes:
//!   - `ChatLine`: kind 4, who said it (0 a player, 1 the server, 2 the bridge, 3 the bridge
//!     saying how things stand, which takes the place of such a line just before it, 4 this
//!     bridge's own player), the color, the name (empty but for a player), the text.
//!   - `ChatView`: kind 5, flags (1 the chat is open, 2 the mouse rests on it, 4 large text),
//!     the most lines shown while closed, the seconds each shows, the pages scrolled back in
//!     two bytes, high byte first, then (version 4 and later only) `cursor` and `anchor`, two
//!     bytes: offsets in bytes into the line, equal if nothing is selected, both 0 while the
//!     chat is closed, then the line being typed.
//!   - `ChatCommand`, version 4 and later: kind 8, the command line the player typed for one of
//!     the game's mods, without its slash. Sent only to a game of version 4 or later.
//!   - `ChatCommands`, version 4 and later, from the game: kind 9, then the chat commands its
//!     mods gave, the whole list each time it changes: for each, the name's length in a byte
//!     and the name, then the description's length and the description (the game cuts each
//!     to 255 bytes). Names are printable ASCII without a space or slash, at most
//!     `NAME_MOST` bytes; the bridge keeps the first `COMMANDS_MOST`.
//!   - `Notice`: kind 6, the color, the name, then what became of them, which may hold a line
//!     end.
//! - `Players`, who is in the session for the list and the names a game linked draws itself
//!   (`crate::game_people`), sent with the chat whenever it changes: kind 7, flags (none
//!   now, always 0: a game released before read 1 as the others' health shown over their
//!   names, and so shows none), then a row for each player to the frame's end,
//!   the game's own first: the remote slot their state is in (255 for the game's own player),
//!   the role (0 a player, 1 a moderator, 2 the host), the color, the name, then what follows
//!   it, as a name is.
//! - The game's own menu (`crate::game_menu`), version 5 and later:
//!   - `MenuState`, to the game: kind 10, how the session stands (`State::body`), whole, with the
//!     chat and whenever it changes.
//!   - `MenuLists`, to the game: kind 11, what the menus are made of (`lists_body`), once with
//!     the chat whole.
//!   - `Say`, from the game: kind 12, a line as if typed in the chat, a command with its slash.
//!   - `Set`, from the game: kind 13, the number of one of the player's settings, its value.
//!   - `MenuOpen`, from the game: kind 14, 1 as its menu opens and 0 as it closes.

use crate::client::Connection;
use crate::game_menu::{self, Change, FromGame};
use b3313_protocol::mods::{
    ITEMS_BYTES_MOST, MODS_PER_MESSAGE, Mario, ModId, ModMessage, Out, Share, outs_that_fit,
};
use b3313_protocol::secure::random_bytes;
use b3313_protocol::{MAX_BUNDLE_SIZE, PlayerId};
use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

mod commands;
#[cfg(test)]
mod contract;
#[cfg(test)]
mod tests;

/// The variable that tells the game where the link listens, as `127.0.0.1:<port>`.
pub const ADDRESS_VARIABLE: &str = "B3313_MOD_LINK";
/// The variable that tells the game the link's secret, as 32 hexadecimal digits.
pub const SECRET_VARIABLE: &str = "B3313_MOD_LINK_SECRET";

pub use commands::ModCommand;

/// The version of the link: raised by one whenever its frames, or the mod messages it carries,
/// change. The recompiled game takes it, with every other number it must agree on, from the
/// link's header, `bridge/link/b3313_link.h`, which the test in `mod_link/contract.rs` writes.
const LINK_VERSION: u8 = 5;
/// The oldest version a game may speak and still be linked: the bridge sends it the frames of
/// its own version and none of a later one, which would close the link as an unknown kind.
/// The game says its version first, in its `Hello`, so no more need be negotiated.
const OLDEST_LINK_VERSION: u8 = 3;
/// The first version with the chat's cursor in a `ChatView`, `ChatCommand` and `ChatCommands`.
const COMMANDS_VERSION: u8 = 4;
/// The first version whose game has the session in its menu (`crate::game_menu`).
const MENU_VERSION: u8 = 5;
const SECRET_SIZE: usize = 16;
const KIND_HELLO: u8 = 1;
const KIND_SESSION: u8 = 2;
const KIND_REFUSED: u8 = 3;
const KIND_CHAT_LINE: u8 = 4;
const KIND_CHAT_VIEW: u8 = 5;
const KIND_NOTICE: u8 = 6;
const KIND_PLAYERS: u8 = 7;
const KIND_CHAT_COMMAND: u8 = 8;
const KIND_CHAT_COMMANDS: u8 = 9;
const KIND_MENU_STATE: u8 = 10;
const KIND_MENU_LISTS: u8 = 11;
const KIND_SAY: u8 = 12;
const KIND_SET: u8 = 13;
const KIND_MENU_OPEN: u8 = 14;
/// The most of the menu's acts kept from one turn to the next: a person does far fewer, and
/// past these the rest are let go.
const MENU_ACTS_MOST: usize = 32;
/// The most lines for the chat among them: a person presses one button at a time, and a line is
/// sent to the whole session.
const MENU_SAYS_MOST: usize = 2;
/// The slot a `Players` row names for the game's own player.
const OWN_ROW: u8 = 255;
/// The most bytes of what follows a name in a `Players` row: " 120* 1:23:45" fits.
const AFTER_MOST: usize = 16;
/// The longest frame: every mod message fits a bundle.
const FRAME_MOST: usize = MAX_BUNDLE_SIZE;
/// The most of a lane's items that a game keeps sent and not yet taken, each counted as the
/// bytes of a `ModOut` holding it alone.
pub const LANE_BYTES_MOST: usize = 16 * 1024;
/// The most the bridge keeps of a lane before it closes the link: twice what the game keeps,
/// so that a game counting a little otherwise is not cut off for it, and the bridge's memory
/// is bounded all the same, as a lane is kept only for one of the game's shares.
const LANE_BYTES_HELD: usize = 2 * LANE_BYTES_MOST;
/// The most items looked at to fill one `ModOut`: each takes at least a byte of its room.
const ITEMS_LOOKED_AT: usize = ITEMS_BYTES_MOST;
/// The most waiting to be written to the game: one that reads none of it is lost.
const TO_GAME_MOST: usize = 1 << 20;
/// The most read from the game in one turn, so that a game sending fast cannot hold the
/// session up.
const FROM_GAME_PER_TURN: usize = 64 * 1024;
/// How long a connection has to say its `Hello`.
const HELLO_WITHIN: Duration = Duration::from_secs(5);
/// The most connections waiting to say their `Hello` at once; one more is closed.
const PENDING_MOST: usize = 4;
/// How long the list is waited on before it is said again.
const RUN_AGAIN_AFTER: Duration = Duration::from_secs(1);
/// How long a lane's oldest item sent is waited on before the lane is sent again from it, as
/// the server sends its own again (`RESEND_AFTER` there); twice the round trip if longer.
const OUT_AGAIN_AFTER: Duration = Duration::from_millis(300);
/// How often how far the game has applied each mod is passed on.
const APPLIED_EVERY: Duration = Duration::from_millis(100);
/// One message to the server may go every so often, beyond a few at once: 40 a second, where
/// the server takes 120 (`packets_per_second`) and the game's own messages are about 60.
const MESSAGE_EVERY: Duration = Duration::from_millis(25);
const MESSAGES_AT_ONCE: u32 = 8;
/// The most messages sent once (`ModCast`) kept for the pace: they go before anything else, and
/// past these the oldest is lost, as the network may lose it anyway.
const CASTS_HELD: usize = 8;
/// How often the game's Mario goes to the server at most: what mods read of other players is
/// seen at this rate, and the newest replaces one not yet sent.
const MARIO_EVERY: Duration = Duration::from_millis(100);

/// Where the server's messages go: the session's connection, or a test's.
pub trait ToServer {
    /// This player's number in the session.
    fn player(&self) -> PlayerId;
    /// The round trip to the server as last measured, if it was.
    fn round_trip(&self) -> Option<Duration>;
    fn send_mod(&mut self, message: ModMessage);
}

impl ToServer for Connection {
    fn player(&self) -> PlayerId {
        Self::player(self)
    }

    fn round_trip(&self) -> Option<Duration> {
        Self::round_trip(self)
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

/// What a connection's first frame proved it to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Proof {
    /// The game, speaking this version of the link, or an older one still taken.
    Game(u8),
    /// The game, by the secret, speaking another version of the link.
    OtherVersion,
    /// Anything else.
    Stranger,
}

/// A connection to the link: the game's, or one yet to prove it is.
#[derive(Debug)]
struct GameLink {
    stream: TcpStream,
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

    /// What the connection proved itself by its first frame; none until that has come whole.
    ///
    /// # Errors
    /// Fails if the connection did.
    fn proves(&mut self, listener: &ModListener) -> io::Result<Option<Proof>> {
        self.read()?;
        let first = self.next_frame()?;
        Ok(first.map(|frame| match frame.as_slice() {
            [KIND_HELLO, version, rest @ ..]
                if rest
                    .get(..SECRET_SIZE)
                    .is_some_and(|secret| listener.is_secret(secret)) =>
            {
                let taken = (OLDEST_LINK_VERSION..=LINK_VERSION).contains(version);
                match (taken, rest.len() == SECRET_SIZE) {
                    (true, true) => Proof::Game(*version),
                    (true, false) => Proof::Stranger,
                    // Another version may say more after the secret.
                    (false, _) => Proof::OtherVersion,
                }
            }
            _ => Proof::Stranger,
        }))
    }

    /// Tells a game that speaks another version of the link this one's, before it is closed.
    /// The game sent nothing past its `Hello` and waits for its `Session`, so the connection
    /// closes with nothing unread and the frame is not lost to a reset.
    fn refuse(&mut self) {
        let told = self
            .queue(&[KIND_REFUSED, LINK_VERSION])
            .and_then(|()| self.write());
        if told.is_ok() {
            // Closed as it is dropped, if this fails.
            let _ = self.stream.shutdown(std::net::Shutdown::Write);
        }
    }

    /// Queues `frame` for the game.
    ///
    /// # Errors
    /// Fails if the game has left too much unread, or for a frame longer than the game takes
    /// (`FRAME_MOST`), which no frame built here is.
    fn queue(&mut self, frame: &[u8]) -> io::Result<()> {
        if frame.len() > FRAME_MOST {
            return Err(io::Error::other(
                "a frame longer than the mods' link carries",
            ));
        }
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

/// Whether `shares` hold the share of the mod numbered `number` in `round`.
fn holds(shares: &[Option<Share>], (number, round): (u8, u8)) -> bool {
    shares
        .iter()
        .flatten()
        .any(|share| share.number == number && share.round == round)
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
    /// The server's answer, the game's share in each mod; none until it came.
    shares: Option<Vec<Option<Share>>>,
}

impl RunList {
    /// Whether the server's answer gave the game the share of the mod `number` in `round`.
    fn has_share(&self, share: (u8, u8)) -> bool {
        self.shares
            .as_ref()
            .is_some_and(|shares| holds(shares, share))
    }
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
    /// Connections yet to say their `Hello`, while no game holds the link.
    pending: Vec<GameLink>,
    /// The number the game was last told is its own; none until it is told.
    told: Option<PlayerId>,
    list: Option<RunList>,
    /// The game's list, and its number for it, waiting until the server has answered the
    /// empty list said for a game before it.
    next_list: Option<(Vec<ModId>, u16)>,
    /// The last number a list was said under.
    numbers: u16,
    list_sent: Option<Instant>,
    lanes: BTreeMap<(u8, u8), Lane>,
    applied: BTreeMap<(u8, u8), u32>,
    applied_sent: Option<Instant>,
    /// The game's messages sent once, waiting for the pace.
    casts: VecDeque<ModMessage>,
    /// The game's newest Mario not yet sent, and when the last went.
    mario: Option<Mario>,
    mario_sent: Option<Instant>,
    pace: Pace,
    /// Turns taken, which lane goes first goes by.
    turns: usize,
    /// Whether the game linked now is yet to be given the whole chat.
    chat_owed: bool,
    /// The version of the link the game linked now speaks.
    game_version: u8,
    /// The chat commands the game's mods gave, as it last said them.
    commands: Vec<ModCommand>,
    /// What the player did in the game's menu since the session last asked.
    menu_acts: Vec<FromGame>,
}

/// The `MenuState` frame of how the session stands.
pub(crate) fn menu_state_frame(state: &game_menu::State) -> Vec<u8> {
    [vec![KIND_MENU_STATE], state.body()].concat()
}

/// The `MenuLists` frame for the version of B3313 numbered `game`.
pub(crate) fn menu_lists_frame(game: u8) -> Vec<u8> {
    [vec![KIND_MENU_LISTS], game_menu::lists_body(game)].concat()
}

/// What the player did in the game's menu, if `frame` is one that says so.
///
/// # Errors
/// Fails for such a frame with another shape than its kind's.
fn menu_act(frame: &[u8]) -> io::Result<Option<FromGame>> {
    Ok(Some(match *frame {
        // A line cut within a letter keeps the rest: the chat takes plain characters alone anyway.
        [KIND_SAY, ref line @ ..] => FromGame::Say(String::from_utf8_lossy(line).into_owned()),
        [KIND_SET, setting, value] => FromGame::Set(Change { setting, value }),
        [KIND_MENU_OPEN, open @ (0 | 1)] => FromGame::Open(open == 1),
        [KIND_SET | KIND_MENU_OPEN, ..] => {
            return Err(io::Error::other("a frame of the menu's of another shape"));
        }
        _ => return Ok(None),
    }))
}

/// Puts text at a frame's end, cut at a character's start to what the frame has room for.
fn put_text(frame: &mut Vec<u8>, text: &str) {
    let room = FRAME_MOST.saturating_sub(frame.len());
    let mut end = text.len().min(room);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    frame.extend_from_slice(text.get(..end).unwrap_or_default().as_bytes());
}

/// Puts a name, its length in a byte before it: a name is far shorter than that allows.
fn put_name(frame: &mut Vec<u8>, name: &str) {
    let mut end = name.len().min(usize::from(u8::MAX));
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    let name = name.get(..end).unwrap_or_default();
    frame.push(u8::try_from(name.len()).unwrap_or(u8::MAX));
    frame.extend_from_slice(name.as_bytes());
}

/// The `ChatLine` frame of a line.
pub(crate) fn chat_line_frame(line: &crate::game_chat::Line) -> Vec<u8> {
    use crate::game_chat::Speaker;
    let (who, color, name) = match &line.speaker {
        Speaker::Player { name, color } => (0, *color, name.as_str()),
        Speaker::Server => (1, [0; 3], ""),
        Speaker::Bridge if line.status => (3, [0; 3], ""),
        Speaker::Bridge => (2, [0; 3], ""),
        Speaker::Me { name, color } => (4, *color, name.as_str()),
    };
    let mut frame = vec![KIND_CHAT_LINE, who];
    frame.extend_from_slice(&color);
    put_name(&mut frame, name);
    put_text(&mut frame, &line.text);
    frame
}

/// The `Notice` frame of a popup.
pub(crate) fn notice_frame(notice: &crate::game_chat::Notice) -> Vec<u8> {
    let mut frame = vec![KIND_NOTICE];
    frame.extend_from_slice(&notice.color);
    put_name(&mut frame, &notice.name);
    put_text(&mut frame, &notice.words);
    frame
}

/// The `ChatView` frame of what the game shows of the chat besides its lines.
pub(crate) fn chat_view_frame(view: &crate::game_chat::View) -> Vec<u8> {
    let flags =
        u8::from(view.draft.is_some()) | u8::from(view.hovering) << 1 | u8::from(view.large) << 2;
    let mut frame = vec![KIND_CHAT_VIEW, flags, view.lines_most, view.seconds];
    frame.extend_from_slice(&view.pages_back.to_be_bytes());
    if let Some((cursor, anchor)) = view.cursor {
        frame.extend_from_slice(&[cursor, anchor]);
    }
    put_text(&mut frame, view.draft.as_deref().unwrap_or_default());
    frame
}

/// The `Players` frame of who is in the session. A row is at most 39 bytes, as a name is at
/// most `MAX_NAME_LENGTH` and what follows it is cut to `AFTER_MOST`, so a session's whole
/// list fits a frame.
pub(crate) fn players_frame(players: &crate::game_people::Players) -> Vec<u8> {
    use b3313_protocol::Role;
    let mut frame = vec![KIND_PLAYERS, 0];
    for row in &players.rows {
        frame.push(row.slot.map_or(OWN_ROW, crate::mailbox::RemoteSlot::index));
        frame.push(match row.role {
            Role::Player => 0,
            Role::Moderator => 1,
            Role::Host => 2,
        });
        frame.extend_from_slice(&row.color);
        put_name(&mut frame, &row.name);
        let mut end = row.after.len().min(AFTER_MOST);
        while !row.after.is_char_boundary(end) {
            end -= 1;
        }
        put_name(&mut frame, row.after.get(..end).unwrap_or_default());
    }
    frame
}

const _: () = assert!(
    2 + b3313_protocol::SESSION_SIZE * (5 + 2 + b3313_protocol::MAX_NAME_LENGTH + AFTER_MOST)
        <= FRAME_MOST
);

impl ModLink {
    #[must_use]
    pub fn new(listener: ModListener, now: Instant) -> Self {
        Self {
            listener,
            game: None,
            pending: Vec::new(),
            told: None,
            list: None,
            next_list: None,
            numbers: 0,
            list_sent: None,
            lanes: BTreeMap::new(),
            applied: BTreeMap::new(),
            applied_sent: None,
            casts: VecDeque::new(),
            mario: None,
            mario_sent: None,
            pace: Pace {
                allowed: MESSAGES_AT_ONCE,
                at: now,
            },
            turns: 0,
            chat_owed: false,
            game_version: LINK_VERSION,
            commands: Vec::new(),
            menu_acts: Vec::new(),
        }
    }

    /// Whether a game holds the link and has been told its number, so that it may be given the
    /// chat, which it then draws itself.
    #[must_use]
    pub fn draws_chat(&self) -> bool {
        self.game.is_some() && self.told.is_some()
    }

    /// Whether the game linked now is yet to be given the whole chat: true once for each.
    pub fn take_chat_owed(&mut self) -> bool {
        std::mem::take(&mut self.chat_owed)
    }

    /// Whether the game linked speaks a version with the chat's cursor and commands.
    #[must_use]
    pub const fn knows_commands(&self) -> bool {
        self.game_version >= COMMANDS_VERSION
    }

    /// Whether the game linked speaks a version whose menu has the session.
    #[must_use]
    pub const fn knows_menu(&self) -> bool {
        self.game_version >= MENU_VERSION
    }

    /// What the player did in the game's menu since the last call, in order.
    pub fn take_from_menu(&mut self) -> Vec<FromGame> {
        std::mem::take(&mut self.menu_acts)
    }

    /// The chat commands the game's mods gave, as it last said them.
    #[must_use]
    pub fn commands(&self) -> &[ModCommand] {
        &self.commands
    }

    /// Gives the game a mod's command typed in the chat, the line without its slash: kind 8,
    /// then the line. A game of an older version is given nothing, as it has no such frame.
    pub fn send_chat_command(&mut self, line: &str) {
        if !self.draws_chat() || !self.knows_commands() {
            return;
        }
        let mut frame = vec![KIND_CHAT_COMMAND];
        put_text(&mut frame, line);
        self.tell_chat(&[frame]);
    }

    /// Gives the game frames of the chat (`crate::game_chat`), if it may be given them.
    pub fn tell_chat(&mut self, frames: &[Vec<u8>]) {
        if !self.draws_chat() {
            return;
        }
        let Some(game) = self.game.as_mut() else {
            return;
        };
        let told = frames
            .iter()
            .try_for_each(|frame| game.queue(frame))
            .and_then(|()| game.write());
        if told.is_err() {
            self.lose_game();
        }
    }

    /// The bridge joined the session again, as another player perhaps, whom the server knows
    /// in no mod: the game begins anew, and its list is said again. A server joined again has
    /// no game of this bridge's in any mod, so no empty list is said for one gone.
    #[must_use]
    pub fn joined_again(mut self) -> Self {
        self.told = None;
        self.lanes.clear();
        self.applied.clear();
        self.casts.clear();
        self.mario = None;
        let list = self.list.take();
        let games_list = self
            .next_list
            .take()
            .or_else(|| list.and_then(|list| Some((list.mods, list.games?))));
        if let Some((mods, games)) = games_list {
            self.say(mods, Some(games));
        }
        self
    }

    /// One turn: takes in a game that connects and what it sent, passes on what the server sent
    /// (`from_server`), and sends what is due.
    pub fn turn(&mut self, server: &mut impl ToServer, from_server: Vec<ModMessage>, now: Instant) {
        self.accept(now);
        self.hear_pending();
        self.tell_number(server.player());
        if let Err(_lost) = self.hear_game() {
            self.lose_game();
        }
        self.hear_server(from_server, now);
        self.send_due(server, now);
        let written = self.game.as_mut().map_or(Ok(()), GameLink::write);
        if written.is_err() {
            self.lose_game();
        }
    }

    /// Takes connections to prove themselves while no game holds the link, a few at once, and
    /// lets go of those that have not said their `Hello` in time.
    fn accept(&mut self, now: Instant) {
        loop {
            match self.listener.listener.accept() {
                Ok((stream, _)) => {
                    // Dropped, and so closed, while a game holds the link or enough wait.
                    if self.game.is_none()
                        && self.pending.len() < PENDING_MOST
                        && let Ok(link) = GameLink::new(stream, now)
                    {
                        self.pending.push(link);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        self.pending
            .retain(|link| now.saturating_duration_since(link.opened) < HELLO_WITHIN);
    }

    /// Reads the connections yet to prove themselves: the first that proves itself is the
    /// game's, and the others are let go, as is any that says anything else first, and a game
    /// that speaks another version of the link, told this one's.
    fn hear_pending(&mut self) {
        let mut index = 0;
        while let Some(link) = self.pending.get_mut(index) {
            match link.proves(&self.listener) {
                Ok(None) => index += 1,
                Ok(Some(Proof::Game(version))) => {
                    let game = self.pending.swap_remove(index);
                    self.pending.clear();
                    self.game = Some(game);
                    self.game_proven(version);
                    return;
                }
                Ok(Some(Proof::OtherVersion)) => {
                    self.pending.swap_remove(index).refuse();
                }
                Ok(Some(Proof::Stranger)) | Err(_) => {
                    self.pending.swap_remove(index);
                }
            }
        }
    }

    /// Takes in what the game sent.
    ///
    /// # Errors
    /// Fails if the game broke the link's rules, or its connection failed: it is then lost.
    fn hear_game(&mut self) -> io::Result<()> {
        let Some(game) = &mut self.game else {
            return Ok(());
        };
        game.read()?;
        while let Some(game) = &mut self.game
            && let Some(frame) = game.next_frame()?
        {
            if let [KIND_CHAT_COMMANDS, body @ ..] = frame.as_slice()
                && self.game_version >= COMMANDS_VERSION
            {
                self.commands = commands::parse(body)?;
                continue;
            }
            if self.game_version >= MENU_VERSION
                && let Some(act) = menu_act(&frame)?
            {
                self.keep_menu_act(act);
                continue;
            }
            let message = ModMessage::from_bytes(&frame).map_err(io::Error::other)?;
            self.take_from_game(message)?;
        }
        Ok(())
    }

    /// Keeps what the player did in the menu, within bounds a person never reaches: lines up to
    /// `MENU_SAYS_MOST` and all of it up to `MENU_ACTS_MOST`, until the session asks. Whether
    /// the menu is open is always kept, the newest in place of one before it, as one lost would
    /// leave the keys away from the chat.
    fn keep_menu_act(&mut self, act: FromGame) {
        if matches!(act, FromGame::Open(_)) {
            self.menu_acts
                .retain(|kept| !matches!(kept, FromGame::Open(_)));
            self.menu_acts.push(act);
            return;
        }
        let says = (self.menu_acts.iter())
            .filter(|kept| matches!(kept, FromGame::Say(_)))
            .count();
        let room = self.menu_acts.len() < MENU_ACTS_MOST;
        if room && (says < MENU_SAYS_MOST || !matches!(act, FromGame::Say(_))) {
            self.menu_acts.push(act);
        }
    }

    /// A game proved itself: it is told its number, and whatever an earlier one ran is left
    /// first, so that this one begins in new rounds.
    fn game_proven(&mut self, version: u8) {
        self.game_version = version;
        self.commands.clear();
        self.menu_acts.clear();
        self.chat_owed = true;
        self.told = None;
        self.lanes.clear();
        self.applied.clear();
        self.casts.clear();
        self.mario = None;
        self.next_list = None;
        if self.list.as_ref().is_some_and(|list| list.games.is_some()) {
            self.say(Vec::new(), None);
        }
    }

    /// The game is gone: the server is told it runs no mod.
    fn lose_game(&mut self) {
        self.game = None;
        self.commands.clear();
        self.menu_acts.clear();
        self.told = None;
        self.lanes.clear();
        self.applied.clear();
        self.casts.clear();
        self.mario = None;
        self.next_list = None;
        if self.list.as_ref().is_some_and(|list| list.games.is_some()) {
            self.say(Vec::new(), None);
        }
    }

    /// Says `mods` to the server, as the game's list numbered `games`, under the next number.
    fn say(&mut self, mods: Vec<ModId>, games: Option<u16>) {
        self.numbers = self.numbers.wrapping_add(1);
        self.list = Some(RunList {
            number: self.numbers,
            games,
            mods,
            shares: None,
        });
        self.list_sent = None;
    }

    /// Takes the game's whole list, numbered `games`. The same list given again keeps its
    /// number, and the answer it had is passed on under the game's new one. Another is said at
    /// once, or once the server has answered the empty list said for a game gone, which must
    /// be out of every mod first: this game would be taken for it, and kept in its rounds.
    fn game_list(&mut self, mods: Vec<ModId>, games: u16) {
        if let Some(next) = self
            .next_list
            .as_mut()
            .filter(|(waiting, _)| *waiting == mods)
        {
            next.1 = games;
            return;
        }
        let same = self
            .list
            .as_mut()
            .filter(|list| list.games.is_some() && list.mods == mods);
        if let Some(list) = same {
            list.games = Some(games);
            if let Some(shares) = list.shares.clone() {
                self.pass_to_game(&ModMessage::ModsShared {
                    list: games,
                    shares,
                });
            }
            return;
        }
        let gone_unanswered = self
            .list
            .as_ref()
            .is_some_and(|list| list.games.is_none() && list.shares.is_none());
        if gone_unanswered {
            self.next_list = Some((mods, games));
        } else {
            self.say(mods, Some(games));
        }
    }

    /// Takes one message of the game's.
    ///
    /// # Errors
    /// Fails if the game kept more of a lane than it may, or left an item of one out.
    fn take_from_game(&mut self, message: ModMessage) -> io::Result<()> {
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
                // A lane only of a share the server gave: one of a share gone is of a round
                // over, which the server would pass over too.
                if !self
                    .list
                    .as_ref()
                    .is_some_and(|list| list.has_share((number, round)))
                {
                    return Ok(());
                }
                let lane = self.lanes.entry((number, round)).or_default();
                for (id, item) in items {
                    // The first of a lane is numbered 1, and each after the one before.
                    let expected = lane.next.max(1);
                    if id < expected {
                        continue;
                    }
                    if id > expected {
                        return Err(io::Error::other("a mod's lane with an item left out"));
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
                if self
                    .list
                    .as_ref()
                    .is_some_and(|list| list.has_share((number, round)))
                {
                    self.applied.insert((number, round), applied);
                }
            }
            ModMessage::ModCast { .. } => {
                if self.casts.len() >= CASTS_HELD {
                    self.casts.pop_front();
                }
                self.casts.push_back(message);
            }
            ModMessage::MarioOut(mario) => self.mario = Some(mario),
            // What the server alone sends.
            ModMessage::ModsShared { .. }
            | ModMessage::ModTaken { .. }
            | ModMessage::ModIn { .. }
            | ModMessage::Marios(_) => {}
        }
        Ok(())
    }

    /// Takes a part of the game's list, which is taken whole once all its parts came.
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
            self.game_list(mods, number);
        }
    }

    /// Tells the game its number in the session, if it was not told it.
    fn tell_number(&mut self, player: PlayerId) {
        let Some(game) = self.game.as_mut() else {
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
                    let Some(ours) = self.list.as_mut().filter(|ours| ours.number == list) else {
                        continue;
                    };
                    ours.shares = Some(shares.clone());
                    let games = ours.games;
                    self.lanes.retain(|&share, _| holds(&shares, share));
                    self.applied.retain(|&share, _| holds(&shares, share));
                    let Some(games) = games else {
                        // The game gone is out of every mod: the list of the one after it is
                        // said now.
                        if let Some((mods, games)) = self.next_list.take() {
                            self.say(mods, Some(games));
                        }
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
                ModMessage::ModIn { .. } | ModMessage::ModCast { .. } | ModMessage::Marios(_) => {
                    message
                }
                // What games alone send.
                ModMessage::ModsRun { .. }
                | ModMessage::ModOut { .. }
                | ModMessage::ModApplied { .. }
                | ModMessage::MarioOut(_) => continue,
            };
            self.pass_to_game(&forward);
        }
    }

    /// Passes `message` on to the game, if one holds the link and has been told its number.
    fn pass_to_game(&mut self, message: &ModMessage) {
        let Some(game) = self.game.as_mut() else {
            return;
        };
        if self.told.is_some() && game.queue(&message.to_bytes()).is_err() {
            self.lose_game();
        }
    }

    /// Sends the server what is due: the list until answered, the messages sent once, how far
    /// the game applied each mod, and the lanes' items, within the allowance.
    fn send_due(&mut self, server: &mut impl ToServer, now: Instant) {
        let list_due = self
            .list_sent
            .is_none_or(|sent| now.saturating_duration_since(sent) >= RUN_AGAIN_AFTER);
        if let Some(list) = self
            .list
            .as_ref()
            .filter(|list| list.shares.is_none() && list_due)
        {
            // Not paced: a few parts a second at most.
            send_list(server, list);
            self.list_sent = Some(now);
        }
        // First of the paced: a lane's items wait and go again, and a message sent once only
        // waits here, or is lost, as a lane kept full would otherwise have it lost every time.
        while !self.casts.is_empty() && self.pace.take(now) {
            if let Some(cast) = self.casts.pop_front() {
                server.send_mod(cast);
            }
        }
        // The Mario only while the game is in a shared mod, as the server takes it of no other.
        let mario_due = self
            .mario_sent
            .is_none_or(|sent| now.saturating_duration_since(sent) >= MARIO_EVERY);
        let in_a_mod = self
            .list
            .as_ref()
            .and_then(|list| list.shares.as_ref())
            .is_some_and(|shares| shares.iter().any(Option::is_some));
        if mario_due
            && in_a_mod
            && self.mario.is_some()
            && self.pace.take(now)
            && let Some(mario) = self.mario.take()
        {
            server.send_mod(ModMessage::MarioOut(mario));
            self.mario_sent = Some(now);
        }
        // Before the lanes, which a lane sent again and again would otherwise hold up: the
        // server sends the game again what it has until told otherwise.
        let applied_due = self
            .applied_sent
            .is_none_or(|sent| now.saturating_duration_since(sent) >= APPLIED_EVERY);
        if applied_due && !self.applied.is_empty() {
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
            // Only once all went: what the pace held back goes at the next turn.
            if self.applied.is_empty() {
                self.applied_sent = Some(now);
            }
        }
        self.send_lanes(server, now);
    }

    /// Sends the lanes' items, a message of each lane in turn, a different lane first each
    /// turn, as long as the pace allows.
    fn send_lanes(&mut self, server: &mut impl ToServer, now: Instant) {
        self.turns = self.turns.wrapping_add(1);
        let round_trip = server.round_trip().unwrap_or_default();
        let again_after = OUT_AGAIN_AFTER.max(round_trip.saturating_mul(2));
        let keys: Vec<(u8, u8)> = self.lanes.keys().copied().collect();
        let first = self.turns % keys.len().max(1);
        loop {
            let mut sent = false;
            for share in keys.iter().cycle().skip(first).take(keys.len()) {
                if let Some(lane) = self.lanes.get_mut(share) {
                    let timing = (again_after, now);
                    sent |= send_lane(server, *share, lane, &mut self.pace, timing);
                }
            }
            if !sent {
                break;
            }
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

/// Sends one message of a lane's items not yet sent, or of all again from its oldest if that
/// has waited `again_after`, if the pace allows; whether it sent one.
fn send_lane(
    server: &mut impl ToServer,
    (number, round): (u8, u8),
    lane: &mut Lane,
    pace: &mut Pace,
    (again_after, now): (Duration, Instant),
) -> bool {
    let Some(first) = lane.first() else {
        return false;
    };
    if lane
        .waiting_since
        .is_some_and(|since| now.saturating_duration_since(since) >= again_after)
    {
        lane.sent_to = first.wrapping_sub(1);
        lane.waiting_since = None;
    }
    let mut unsent: Vec<(u32, Out)> = lane
        .items
        .iter()
        .filter(|&&(id, _, _)| id > lane.sent_to)
        .take(ITEMS_LOOKED_AT)
        .map(|(id, item, _)| (*id, item.clone()))
        .collect();
    if unsent.is_empty() || !pace.take(now) {
        return false;
    }
    let count = outs_that_fit(&unsent).clamp(1, unsent.len());
    unsent.truncate(count);
    if let Some(&(last, _)) = unsent.last() {
        lane.sent_to = last;
    }
    lane.waiting_since.get_or_insert(now);
    server.send_mod(ModMessage::ModOut {
        number,
        round,
        items: unsent,
    });
    true
}
