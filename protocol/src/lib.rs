//! Wire format between bridges and the session server.
//!
//! Every datagram starts with `MAGIC`, the protocol version and a kind byte. Those of joining
//! (`Hello`, `Challenge`, `Accept`, `Rejected`) are one packet each; every other is `Sealed`,
//! and holds a bundle of messages (`bundle`): each a length, a kind byte and its fields.
//! Decoding checks every length exactly, because packets come from the network.

use std::fmt;
use std::time::Duration;

pub mod chat;
pub mod features;
pub mod game;
pub mod invite;
pub mod joining;
pub mod metrics;
pub mod mode;
pub mod mods;
pub mod objects;
pub mod offers;
pub mod ping;
pub mod progress;
pub mod reliable;
pub mod rules;
pub mod secure;
pub mod stars;
pub mod timer;

pub use chat::{
    ChatLine, MAX_HOST_PASSWORD_LENGTH, MAX_LINES_PER_PACKET, MAX_MESSAGE_LENGTH, MAX_NAME_LENGTH,
    Message, Name, Outfit, Role, RosterEntry,
};
pub use features::{Feature, Features};
pub use joining::{Claim, Opening, Standing, Terms};
pub use mode::{
    HideAndSeek, Hunt, HuntPhase, MAX_PHASE_SECONDS, Mode, Phase, PlayerSet, Race, RoundPhase, Tag,
    TagPhase, WhereAmI,
};
pub use mods::ModMessage;
pub use offers::OfferMessage;
pub use ping::{PING_SHOWN, Ping, Position};
pub use progress::{PROGRESS_SIZE, Progress};
pub use rules::{Rule, Rules};
pub use stars::{MAX_STARS_PER_PACKET, Sighting, Star, StarNews};
pub use timer::{Timer, clock};

pub use objects::{MAX_OBJECT_ID, OBJECT_STATE_SIZE, ObjectSet, ObjectState};
use objects::{OBJECT_SET_SIZE, is_child_name, is_object_id, object_id};
pub use reliable::{Ack, Inbox, OUTBOX_MOST, Outbox, Stream};

/// How often the server sends every player a snapshot, each with the next tick number. Bridges place
/// snapshots in time by their tick, so both ends must agree on this.
pub const TICK_INTERVAL: Duration = Duration::from_millis(33);

/// How long a bridge that lost its server goes on trying to join it again, and so how long the
/// server keeps the name and role of a player it lost for their `secure::Token` to claim.
pub const REJOIN_WINDOW: Duration = Duration::from_secs(120);

/// Programs play together only at the same version: any other's packets do not decode, and a
/// `Hello` of any other version is answered with a rejection in this version's packets, which
/// is how a program learns that the other is newer or older. Raised by one for every change to
/// what goes over the wire.
pub const PROTOCOL_VERSION: u8 = 31;
const MAGIC: [u8; 4] = *b"B3NP";
const HEADER_SIZE: usize = MAGIC.len() + 2;

/// Players in one session, the size of the game's mailbox table.
pub const MAX_PLAYERS: u8 = 16;
/// `MAX_PLAYERS` as a length; constants cannot convert types without `as`.
pub const SESSION_SIZE: usize = 16;

/// The used part of the game's `struct MpPlayerSlot`, through `platformOffset`, rounded to a whole
/// word.
pub const PLAYER_STATE_SIZE: usize = 0x24;

/// One player's visible state, in the game's byte layout. The game validates it, not the network.
pub type PlayerState = [u8; PLAYER_STATE_SIZE];

/// The used part of the game's `struct MpWorld`, through its trackers.
pub const WORLD_INPUTS_SIZE: usize = 0x124;

/// Everything the game reads to generate a level, in its byte layout. The game validates it.
pub type WorldInputs = [u8; WORLD_INPUTS_SIZE];

/// The most object states one packet carries; more wait for the next.
pub const MAX_OBJECTS_PER_PACKET: usize = 8;
/// The most spawned enemies one object packet reports gone; more wait for the next.
pub const MAX_GONE_CHILDREN: usize = 8;
/// The most spawned enemies an area's list of those alive holds, as the game's
/// `MP_LIVE_CHILDREN`; with more, the server sends no list, and games remove none.
pub const MAX_LIVE_CHILDREN: usize = 48;
/// In place of a list's count, on the wire and in the game's mailbox: there is no list.
const NO_LIVE_CHILDREN: u8 = u8::MAX;

/// A snapshot holding every other player.
const FULL_SNAPSHOT_SIZE: usize =
    HEADER_SIZE + 4 + 2 + 1 + (SESSION_SIZE - 1) * (1 + 4 + PLAYER_STATE_SIZE);
/// An `ObjectUpdates` with every name and state it can carry.
const FULL_OBJECT_UPDATES_SIZE: usize = HEADER_SIZE
    + 3
    + 2 * OBJECT_SET_SIZE
    + 1
    + MAX_LIVE_CHILDREN * 2
    + 1
    + MAX_OBJECTS_PER_PACKET * (1 + 4 + OBJECT_STATE_SIZE);
/// The largest packet: the larger of those two.
pub const MAX_PACKET_SIZE: usize = if FULL_SNAPSHOT_SIZE > FULL_OBJECT_UPDATES_SIZE {
    FULL_SNAPSHOT_SIZE
} else {
    FULL_OBJECT_UPDATES_SIZE
};
/// The largest datagram. Receive buffers are this size. 1200 bytes, as QUIC chose: under the
/// least MTU IPv6 promises, less its headers, so no datagram is ever fragmented on the way.
pub const MAX_DATAGRAM_SIZE: usize = 1200;
/// The most a sealed datagram's bundle of messages holds, before its tag.
pub const MAX_BUNDLE_SIZE: usize = MAX_DATAGRAM_SIZE - HEADER_SIZE - 8 - secure::TAG_SIZE;
/// A message in a bundle is its length, then the packet less its `MAGIC` and version.
const MESSAGE_LENGTH_SIZE: usize = 2;
const PACKET_HEADER_LESS_KIND: usize = HEADER_SIZE - 1;
// The largest message fits a bundle by itself, so every message can be sent.
const _: () =
    assert!(MESSAGE_LENGTH_SIZE + MAX_PACKET_SIZE - PACKET_HEADER_LESS_KIND <= MAX_BUNDLE_SIZE);

/// Whether a receive failed only because the datagram was longer than the buffer. Windows
/// says so and throws the datagram away, where other systems hand over its beginning. No
/// packet is that long, so whoever receives drops it and goes on.
#[must_use]
pub fn is_oversized_datagram(error: &std::io::Error) -> bool {
    /// `WSAEMSGSIZE`.
    const MESSAGE_TOO_LONG: i32 = 10040;
    cfg!(windows) && error.raw_os_error() == Some(MESSAGE_TOO_LONG)
}

// Each kind of packet's byte. A new message takes an unused number (52 and on, or 21), a
// `Packet` variant, an arm in `encode` (or the group it
// belongs to), in `decode` and in `feature`, and a place in the tests' `every_packet`; a message a
// player's bridge sends travels sealed, so `is_unsealed_kind` stays as it is. A message of a
// feature (`Packet::feature`) reaches only the programs that listed it, and needs no new protocol
// version; any other changes what every program must read, so `PROTOCOL_VERSION` goes up by one,
// once for a release.
const KIND_HELLO: u8 = 1;
const KIND_WELCOME: u8 = 2;
const KIND_REJECTED: u8 = 3;
const KIND_STATE: u8 = 4;
const KIND_SNAPSHOT: u8 = 5;
const KIND_BYE: u8 = 6;
const KIND_ALIVE: u8 = 7;
const KIND_OFFER_WORLD: u8 = 8;
const KIND_WORLD: u8 = 9;
const KIND_PING: u8 = 10;
const KIND_PONG: u8 = 11;
const KIND_HITS: u8 = 12;
const KIND_HURTS: u8 = 13;
const KIND_CHALLENGE: u8 = 14;
const KIND_ACCEPT: u8 = 15;
const KIND_SEALED: u8 = 16;
const KIND_REMOVED: u8 = 17;
const KIND_OBJECTS: u8 = 18;
const KIND_OBJECT_UPDATES: u8 = 19;
const KIND_INTERACTIONS: u8 = 20;
const KIND_PROGRESS: u8 = 22;
const KIND_SESSION_PROGRESS: u8 = 23;
const KIND_COINS: u8 = 24;
const KIND_COINS_COLLECTED: u8 = 25;
const KIND_INTRODUCE: u8 = 26;
const KIND_ROSTER: u8 = 27;
const KIND_SAY: u8 = 28;
const KIND_SAID: u8 = 29;
const KIND_ACKS: u8 = 30;
const KIND_WEAR: u8 = 31;
const KIND_TERMS: u8 = 32;
const KIND_RULES: u8 = 33;
const KIND_PINGED: u8 = 34;
const KIND_MODE: u8 = 35;
const KIND_STARS: u8 = 36;
const KIND_REACHED: u8 = 37;
const KIND_TIMER: u8 = 38;
/// In an `Introduce`, the outfit number that stands for none chosen.
const NO_OUTFIT: u8 = u8::MAX;
/// In a `Said` line, the player number that stands for the server itself.
const FROM_SERVER: u8 = u8::MAX;
// The largest chat packets must fit the receive buffers: a full `Said` and a full `Roster`.
const _: () = assert!(
    HEADER_SIZE + 1 + MAX_LINES_PER_PACKET * (4 + MAX_MESSAGE_LENGTH) <= MAX_PACKET_SIZE
        && HEADER_SIZE + 1 + SESSION_SIZE * (4 + MAX_NAME_LENGTH) <= MAX_PACKET_SIZE
);

/// A `Hello` is padded to this size, that of a `Challenge`, so the server's answer to a stranger
/// is never larger than what the stranger sent.
const HELLO_MIN_SIZE: usize = HEADER_SIZE + 8 + secure::SALT_SIZE;

/// The most hits or hurts one packet carries; more wait for the next.
pub const MAX_HITS_PER_PACKET: usize = 8;
/// A spawned enemy's going is sent in this many consecutive packets, so one lost packet does not
/// lose it. Hits, touches, coins and chat are sent until acknowledged instead; see `reliable`.
pub const GONE_CHILD_SENDS: u8 = 3;

/// The kind of attack that landed. The victim's game decides what each does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitKind {
    Punch,
    Kick,
    /// A sweep or slide that trips.
    Trip,
}

impl HitKind {
    /// The game's code for this kind, as in `TrollEngine/Multiplayer/mailbox.h`.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Punch => 1,
            Self::Kick => 2,
            Self::Trip => 3,
        }
    }

    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Punch),
            2 => Some(Self::Kick),
            3 => Some(Self::Trip),
            _ => None,
        }
    }
}

/// An attack by the sender on `target`, as the sender's game saw it land.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub target: PlayerId,
    pub kind: HitKind,
    /// Raised by one per hit, so the server can drop repeats.
    pub id: u16,
}

/// An attack on the receiver by `attacker`, accepted by the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hurt {
    pub attacker: PlayerId,
    pub kind: HitKind,
    /// Raised by one per hurt sent to this receiver, so it can drop repeats.
    pub id: u16,
}

/// What a player's Mario did to a copy of an object another player's game runs, as the game's
/// `oInteractStatus` for it: an attack, or nothing more when he picked it up. His game runs the
/// object itself from then on, and the server makes it the owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interaction {
    pub level: i16,
    pub area: u8,
    /// The object, by its number in that area.
    pub object: u16,
    pub status: u32,
    /// Raised by one per interaction by each sender, and by the server for each receiver, so
    /// repeats are dropped.
    pub id: u16,
}

/// The most interactions one packet carries; more wait for the next.
pub const MAX_INTERACTIONS_PER_PACKET: usize = 8;

/// A coin a player's Mario collected, which every player in the level shares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Coin {
    pub level: i16,
    pub area: u8,
    /// The coin's name, as objects are named, or 0 if it has none; its value counts either way.
    pub name: u16,
    /// What it is worth to everyone in the level. From the server it may be nothing: a named
    /// coin collected before the receiver came to the area, which its game only takes away.
    /// `UNCOUNTED_COIN` is a named coin collected now that counts for nobody else.
    pub value: u8,
    /// Raised by one per coin by each sender, and by the server for each receiver, so repeats are
    /// dropped.
    pub id: u16,
}

/// The most a coin is worth: a blue coin's 5, with room to spare. The game's
/// `MP_MAX_COIN_VALUE`, which the bridge checks.
pub const MAX_COIN_VALUE: u8 = 10;
/// The value of a coin whose effect was its collector's alone, as B3313's green, orange, purple
/// and white coins heal, hurt or do something odd: it counts for nobody else, and only goes from
/// their games. Unlike a coin worth nothing, it was collected while the receiver was there, so a
/// game that lacks it does not wait for it to appear. Above `MAX_COIN_VALUE`, as the game's
/// `coinsIn` ring takes it.
pub const UNCOUNTED_COIN: u8 = 0xFF;
/// The most coins one packet carries; more wait for the next.
pub const MAX_COINS_PER_PACKET: usize = 8;

/// Reports whether id `id` comes after `last`, allowing for wrapping.
#[must_use]
pub fn is_newer_id(id: u16, last: Option<u16>) -> bool {
    last.is_none_or(|last| (1..u16::MAX / 2).contains(&id.wrapping_sub(last)))
}

/// A player's number in the session, always below `MAX_PLAYERS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlayerId(u8);

impl PlayerId {
    #[must_use]
    pub const fn new(id: u8) -> Option<Self> {
        if id < MAX_PLAYERS {
            Some(Self(id))
        } else {
            None
        }
    }

    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// This player's bit in a `Snapshot`'s `present` mask.
    #[must_use]
    pub const fn bit(self) -> u16 {
        1 << self.0
    }
}

/// One player's state in a snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerUpdate {
    pub player: PlayerId,
    /// The sequence number the player's bridge sent it under. Bridges number every send slot, one
    /// per `TICK_INTERVAL`, so this places the state in time as the sender saw it.
    pub sequence: u32,
    pub state: PlayerState,
}

/// One object's state as the server passes it on: with whose game runs the object, and the
/// send slot that game read it in, which places it in time as a player's state is placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectUpdate {
    pub owner: PlayerId,
    pub sequence: u32,
    pub state: ObjectState,
}

/// Where a player is, as their state says: the only part of a state the server reads, for its hit
/// checks. Everything else passes through to the games, which validate it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Whereabouts {
    pub level: i16,
    pub area: u8,
    pub position: [f32; 3],
}

impl Whereabouts {
    /// Where the game's `struct MpPlayerSlot` keeps `areaIndex`, `levelNum` and `pos`, as its
    /// header lays them out: the bridge checks these against it as it is compiled.
    pub const AREA_AT: usize = 1;
    pub const LEVEL_AT: usize = 2;
    pub const POSITION_AT: usize = 4;

    /// Reads a player's state as the game's `struct MpPlayerSlot` lays it out.
    #[must_use]
    pub fn of(state: &PlayerState) -> Self {
        let float = |at: usize| {
            let bytes = state.get(at..at + 4).and_then(|b| b.try_into().ok());
            bytes.map_or(f32::NAN, f32::from_be_bytes)
        };
        let byte = |at: usize| state.get(at).copied().unwrap_or(0);
        let at = Self::POSITION_AT;
        Self {
            level: i16::from_be_bytes([byte(Self::LEVEL_AT), byte(Self::LEVEL_AT + 1)]),
            area: byte(Self::AREA_AT),
            position: [float(at), float(at + 4), float(at + 8)],
        }
    }

    /// The distance to `other`, if both are in the same level and area.
    #[must_use]
    pub fn distance_to(&self, other: &Self) -> Option<f32> {
        if (self.level, self.area) != (other.level, other.area) {
            return None;
        }
        let squares: f32 = self
            .position
            .iter()
            .zip(other.position)
            .map(|(a, b)| (a - b) * (a - b))
            .sum();
        Some(squares.sqrt())
    }
}

/// A player's health and deaths, as their own bridge put them in the states it sends: two bytes
/// of the game's `struct MpPlayerSlot` that the game never writes or reads, kept for bridges. A
/// bridge of before leaves both 0, which tells no health and no death.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Vitals {
    /// The wedges of the player's power meter, 0 to `MAX_WEDGES`, if told.
    pub health: Option<u8>,
    /// How many times the player's Mario died since their bridge began, wrapping.
    pub deaths: u8,
}

impl Vitals {
    /// Where `struct MpPlayerSlot` keeps `health` and `deaths`: the bridge checks these against
    /// its header as it is compiled.
    pub const HEALTH_AT: usize = 0x22;
    pub const DEATHS_AT: usize = 0x23;
    /// The wedges of a full power meter.
    pub const MAX_WEDGES: u8 = 8;
    /// The most deaths two states of a player a moment apart can tell of: more is a bridge that
    /// began again and counts from 0 anew, not deaths.
    const MOST_DEATHS_BETWEEN: u8 = 3;

    /// Reads them from a player's state; a health byte past a full meter tells none.
    #[must_use]
    pub fn of(state: &PlayerState) -> Self {
        let byte = |at: usize| state.get(at).copied().unwrap_or(0);
        let health = byte(Self::HEALTH_AT).checked_sub(1);
        Self {
            health: health.filter(|&wedges| wedges <= Self::MAX_WEDGES),
            deaths: byte(Self::DEATHS_AT),
        }
    }

    /// Puts them into a player's state, as `of` reads them.
    pub fn write(self, state: &mut PlayerState) {
        let health = self
            .health
            .map_or(0, |wedges| wedges.min(Self::MAX_WEDGES) + 1);
        for (at, value) in [(Self::HEALTH_AT, health), (Self::DEATHS_AT, self.deaths)] {
            if let Some(byte) = state.get_mut(at) {
                *byte = value;
            }
        }
    }

    /// The whole wedges of a power meter whose health is `health`, as the game keeps it, in
    /// 256ths of a wedge: 0x880 is full, and below 0x100 Mario is dying.
    #[must_use]
    pub fn wedges(health: i16) -> u8 {
        let wedges = u8::try_from(health.max(0) >> 8).unwrap_or(Self::MAX_WEDGES);
        wedges.min(Self::MAX_WEDGES)
    }

    /// How many times the player died between `before` and these, a moment later: a count that
    /// moved back, or on by more than a few, is a bridge counting anew, which tells none.
    #[must_use]
    pub const fn deaths_since(self, before: Self) -> u8 {
        let died = self.deaths.wrapping_sub(before.deaths);
        if died <= Self::MOST_DEATHS_BETWEEN {
            died
        } else {
            0
        }
    }
}

#[cfg(test)]
mod vitals_tests {
    use super::{PLAYER_STATE_SIZE, Vitals};

    /// What a bridge writes reads back the same, and a state from a bridge of before, with both
    /// bytes 0, tells no health and no death.
    #[test]
    fn vitals_read_back_as_written_and_a_bridge_of_before_tells_none() {
        let mut state = [0; PLAYER_STATE_SIZE];
        assert_eq!(Vitals::of(&state), Vitals::default());
        for health in [Some(0), Some(5), Some(8), None] {
            let vitals = Vitals {
                health,
                deaths: 251,
            };
            vitals.write(&mut state);
            assert_eq!(Vitals::of(&state), vitals);
        }
        state[Vitals::HEALTH_AT] = 200;
        let nonsense = Vitals::of(&state).health;
        assert_eq!(nonsense, None, "past a full meter is nonsense");
        assert_eq!(Vitals::wedges(0x880), 8);
        assert_eq!(Vitals::wedges(0x7FF), 7);
        assert_eq!(Vitals::wedges(0xFF), 0);
        assert_eq!(Vitals::wedges(-5), 0);
    }

    /// Deaths are counted across the count's wrap; a count that went back or leapt is a bridge
    /// that began again, which tells no death.
    #[test]
    fn deaths_are_counted_across_the_wrap_and_a_count_begun_anew_is_none() {
        let at = |deaths| Vitals {
            health: None,
            deaths,
        };
        assert_eq!(at(7).deaths_since(at(6)), 1);
        assert_eq!(at(7).deaths_since(at(7)), 0);
        assert_eq!(at(1).deaths_since(at(254)), 3, "across the wrap");
        assert_eq!(at(0).deaths_since(at(9)), 0, "begun anew");
        assert_eq!(at(40).deaths_since(at(2)), 0, "a leap is no deaths");
    }
}

/// Why the server removed a player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoveReason {
    Kicked,
    /// Kicked, and kept out from now on.
    Banned,
    /// Nobody in particular: the session was ended, and everyone in it is told so.
    Ended,
    /// Nobody in particular, and not for long: the server is being started again, and a
    /// bridge that is told so joins it again by itself.
    Restarting,
}

impl RemoveReason {
    /// The reason's code on the wire; `Packet::decode` reads it back.
    const fn code(self) -> u8 {
        match self {
            Self::Kicked => 1,
            Self::Banned => 2,
            Self::Ended => 3,
            Self::Restarting => 4,
        }
    }

    /// The reason a code on the wire stands for, if it is one.
    const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Kicked),
            2 => Some(Self::Banned),
            3 => Some(Self::Ended),
            4 => Some(Self::Restarting),
            _ => None,
        }
    }
}

/// Why the server refused to let a client join.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectReason {
    Full,
    WrongVersion,
    /// The client's handshake was made with another password.
    WrongPassword,
    /// The client's game is another version of B3313 than the session plays, which is the one
    /// numbered here; see `game`.
    WrongGame(u8),
    /// The client's game plays another save than the session wants played (`joining`): its
    /// player's own where the server keeps the save, or a save of the server's since emptied.
    /// Only ever sent to a program that says which save its game plays, so none of before
    /// meets it.
    OtherSave,
}

/// On the wire, the code of `RejectReason::WrongGame`, which alone has a byte after it.
const REJECT_WRONG_GAME: u8 = 4;

impl RejectReason {
    /// Writes the reason as it is on the wire: its code, and the session's game after the one
    /// reason that has it. `Reader::reject_reason` reads it back.
    fn encode(self, out: &mut Vec<u8>) {
        match self {
            Self::Full => out.push(1),
            Self::WrongVersion => out.push(2),
            Self::WrongPassword => out.push(3),
            Self::WrongGame(game) => out.extend_from_slice(&[REJECT_WRONG_GAME, game]),
            Self::OtherSave => out.push(5),
        }
    }
}

/// Writes a `Hello` after the packet's header.
fn encode_hello(out: &mut Vec<u8>, cookie: u64, game: u8, handshake: &[u8]) {
    out.push(KIND_HELLO);
    out.extend_from_slice(&cookie.to_be_bytes());
    out.push(game);
    // A handshake message is far under 255 bytes; a longer one is cut, and fails.
    let handshake = handshake.get(..usize::from(u8::MAX)).unwrap_or(handshake);
    out.push(u8::try_from(handshake.len()).unwrap_or(u8::MAX));
    out.extend_from_slice(handshake);
    out.resize(out.len().max(HELLO_MIN_SIZE), 0);
}

/// A packet's kind, as the outer layer sees it: only these travel unencrypted.
#[must_use]
pub const fn is_unsealed_kind(packet: &Packet) -> bool {
    matches!(
        packet,
        Packet::Hello { .. }
            | Packet::Challenge { .. }
            | Packet::Accept { .. }
            | Packet::Rejected(_)
            | Packet::Sealed { .. }
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Packet {
    /// Client asks to join; sent again until answered. The first carries cookie 0 and no
    /// handshake, and the server answers with a `Challenge`; the next carries that cookie, proving
    /// the client receives at its address, and the first handshake message. Padded to the size of
    /// a `Challenge`, so the server never answers a stranger with more than it got.
    Hello {
        cookie: u64,
        /// The version of B3313 the client's game is, as `game` numbers them, or 0 if it is
        /// not known. In the clear, as the cookie is: it is no secret.
        game: u8,
        handshake: Vec<u8>,
    },
    /// The cookie for the client's address, to send back, and the salt for the password's key.
    Challenge {
        cookie: u64,
        salt: secure::Salt,
    },
    /// The server's handshake reply, whose payload is the encoded `Welcome` or `Rejected`, or
    /// the `Terms` for a client that asked them.
    Accept {
        handshake: Vec<u8>,
    },
    /// Inside an `Accept`, to a client that asked (`Claim::Ask`) and is not let in by it:
    /// what the session of its game asks of whoever joins.
    Terms(Terms),
    /// Every datagram after the handshake: a bundle of messages (`bundle`), encrypted and
    /// authenticated under `nonce`.
    Sealed {
        nonce: u64,
        sealed: Vec<u8>,
    },
    /// Inside an `Accept`: the client's number in the session, the token that its bridge
    /// shows (`Introduce`'s `returning`) when it joins again after losing the server, which
    /// the handshake's encryption keeps from anyone else, and what the server can do.
    Welcome {
        player: PlayerId,
        token: secure::Token,
        features: Features,
    },
    Rejected(RejectReason),
    /// Client's latest state. A higher `sequence` replaces a lower one, so late packets are ignored.
    State {
        sequence: u32,
        state: PlayerState,
    },
    /// Who else is in the session, and the latest state of those the receiver needs now: players
    /// in its level and area every tick, others now and then. A player not in `present` is not
    /// to be shown: gone, or away, as at a menu.
    Snapshot {
        tick: u32,
        /// One bit per player, `1 << id`.
        present: u16,
        players: Vec<PlayerUpdate>,
    },
    /// Client is leaving the session. `returning` if only this connection is, as before a
    /// bridge joins again, so that the server keeps the player's name and role for their
    /// token; otherwise the player leaves for good, and both are free at once.
    Bye {
        returning: bool,
    },
    /// Client has no state to send in this send slot, but is still in the session. It uses up
    /// a `sequence` number like a `State`, so the numbers keep counting send slots.
    Alive {
        sequence: u32,
        /// Whether the game has no Mario to show at all: it is at a menu or the title
        /// screen, or has stopped running, as one that crashed has. The others then stop
        /// showing this player. Not so for a game that is only paused, whose Mario stands
        /// where he was.
        away: bool,
    },
    /// Client's world, offered until the session has one; only the world owner's, the player
    /// longest in the session, is taken.
    OfferWorld(Box<WorldInputs>),
    /// The session's world, which every player generates levels from. Resent while players stay.
    World(Box<WorldInputs>),
    /// Client asks for a `Pong` with the same `id`, to time the round trip.
    Ping {
        id: u32,
    },
    Pong {
        id: u32,
    },
    /// Client's attacks that landed, oldest first; each is sent until acknowledged.
    Hits(Vec<Hit>),
    /// Attacks on the client accepted by the server, oldest first; each is sent until
    /// acknowledged.
    Hurts(Vec<Hurt>),
    /// The receiver is out of the session, and why. Sent sealed, so only the server can send it.
    Removed(RemoveReason),
    /// Client's synced objects in its level and area: states of those the server gave it to run,
    /// at most `MAX_OBJECTS_PER_PACKET`, which of the area's numbered objects are gone in its game,
    /// and the spawned enemies it ran that have just gone, at most `MAX_GONE_CHILDREN`.
    /// `sequence` is the send slot the states were read in, the one its `State` went under, so
    /// other bridges can place them in time beside its player.
    Objects {
        level: i16,
        area: u8,
        sequence: u32,
        gone: ObjectSet,
        gone_children: Vec<u16>,
        states: Vec<ObjectState>,
    },
    /// For the receiver's level and area: the numbered objects it runs for everyone, those their
    /// owners report gone, and the newest states from other owners that it has not been sent yet.
    ///
    /// `children` is every spawned enemy alive there, as the games that run them last said: the
    /// whole list, so a lost packet is made good by the next. The receiver's game removes its
    /// copy of another game's enemy that is not in it. It is sent when it changes and with each
    /// refresh, and not at all while there are more than `MAX_LIVE_CHILDREN`.
    ObjectUpdates {
        level: i16,
        area: u8,
        owned: ObjectSet,
        gone: ObjectSet,
        children: Option<Vec<u16>>,
        states: Vec<ObjectUpdate>,
    },
    /// Objects other players' games run that the client's Mario attacked or picked up, oldest
    /// first: its game runs each itself from then on, and asks to be its owner.
    Interactions(Vec<Interaction>),
    /// Everything client's game got during the session: stars, keys, cap switches and doors. Sent
    /// whenever it grows, and now and then in case one was lost.
    Progress(Box<Progress>),
    /// Everything every player got during the session, for the receiver's game to add to its save.
    /// Sent whenever it grows, and now and then.
    SessionProgress(Box<Progress>),
    /// Coins client's Mario collected, oldest first.
    Coins(Vec<Coin>),
    /// Coins other players in the receiver's level collected, accepted by the server.
    CoinsCollected(Vec<Coin>),
    /// Client's name and outfit, if its player chose them, and the host password, if it has
    /// one; sent until a `Roster` lists the client. `returning` is the token its bridge was
    /// given by the server last joined, if it is joining again: with it, the client is the
    /// player who had that token, and has their name and role back.
    Introduce {
        name: Option<Name>,
        outfit: Option<Outfit>,
        host_password: String,
        returning: Option<secure::Token>,
    },
    /// Everyone in the session, with their roles, outfits and names.
    Roster(Vec<RosterEntry>),
    /// The outfit the client's player now chooses to wear; sent until a `Roster` shows it.
    Wear(Outfit),
    /// Something the client's player typed; sent under one `id` until acknowledged.
    Say {
        id: u16,
        text: Message,
    },
    /// Chat lines for the receiver, oldest first; each is sent until acknowledged.
    Said(Vec<ChatLine>),
    /// How far the sender has taken the events of each stream named, so the receiver stops
    /// sending those again. Sent in answer to every packet of a stream.
    Acks(Vec<Ack>),
    /// The session's rules, whole: sent as a player joins and whenever they change, and again
    /// now and then, as the roster is. The receiver's bridge obeys them.
    Rules(Rules),
    /// A player in the receiver's level marked their place (`/ping`), where the server last had
    /// them. Sent in a few packets running, each with the same id.
    Pinged(Ping),
    /// The game played within the session, whole, or that none is: sent as a player joins,
    /// whenever it changes, and again now and then, as the rules are. The receiver's bridge
    /// obeys it.
    Mode(Option<Mode>),
    /// Stars the client's game came to know of, oldest first: each its Mario collected, and
    /// those its game placed in an area it loaded. Each is sent until acknowledged, at most
    /// `MAX_STARS_PER_PACKET` in a packet.
    Stars(Vec<StarNews>),
    /// The client's game arrived in this level and area by a warp of its bridge's that found
    /// its own way in, as a game's trip there would: so a warp can take players there. Sent
    /// once, as it arrives; one lost is made good by the next warp there.
    Reached {
        level: i16,
        area: u8,
    },
    /// The session's timer and each player's stars since it was last reset, whole: sent as a
    /// player joins, whenever either changes, and again now and then, as the rules are.
    Timer(Timer),
    /// What the recompiled game's mods share, between a player's program and the server only if
    /// both listed `Feature::Mods` (`mods`).
    Mods(ModMessage),
    /// Of the mods a server offers, only between it and a player's program that asked its
    /// terms, over the channel of that asking (`offers`).
    Offers(OfferMessage),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    NotOurs,
    WrongVersion(u8),
    Malformed,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotOurs => f.write_str("not a B3313 packet"),
            Self::WrongVersion(version) => write!(f, "protocol version {version}"),
            Self::Malformed => f.write_str("malformed packet"),
        }
    }
}

impl std::error::Error for DecodeError {}

impl Packet {
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(MAX_PACKET_SIZE);
        out.extend_from_slice(&MAGIC);
        out.push(PROTOCOL_VERSION);
        self.encode_message(&mut out);
        out
    }

    /// Writes the packet's kind and fields: the packet less its `MAGIC` and version, as a
    /// bundle carries it.
    fn encode_message(&self, out: &mut Vec<u8>) {
        match self {
            Self::Hello { .. }
            | Self::Challenge { .. }
            | Self::Accept { .. }
            | Self::Sealed { .. }
            | Self::Welcome { .. }
            | Self::Terms(_)
            | Self::Rejected(_) => self.encode_joining(out),
            Self::State { sequence, state } => {
                out.push(KIND_STATE);
                out.extend_from_slice(&sequence.to_be_bytes());
                out.extend_from_slice(state);
            }
            Self::Snapshot {
                tick,
                present,
                players,
            } => encode_snapshot(out, *tick, *present, players),
            Self::Bye { returning } => out.extend_from_slice(&[KIND_BYE, u8::from(*returning)]),
            Self::Alive { sequence, away } => {
                out.push(KIND_ALIVE);
                out.extend_from_slice(&sequence.to_be_bytes());
                out.push(u8::from(*away));
            }
            Self::OfferWorld(world) => {
                out.push(KIND_OFFER_WORLD);
                out.extend_from_slice(world.as_slice());
            }
            Self::World(world) => {
                out.push(KIND_WORLD);
                out.extend_from_slice(world.as_slice());
            }
            Self::Ping { id } => {
                out.push(KIND_PING);
                out.extend_from_slice(&id.to_be_bytes());
            }
            Self::Pong { id } => {
                out.push(KIND_PONG);
                out.extend_from_slice(&id.to_be_bytes());
            }
            Self::Hits(hits) => {
                out.push(KIND_HITS);
                let records = hits.iter().map(|hit| (hit.target, hit.kind, hit.id));
                encode_attacks(out, records);
            }
            Self::Hurts(hurts) => {
                out.push(KIND_HURTS);
                let records = hurts.iter().map(|hurt| (hurt.attacker, hurt.kind, hurt.id));
                encode_attacks(out, records);
            }
            Self::Removed(reason) => out.extend_from_slice(&[KIND_REMOVED, reason.code()]),
            Self::Objects { .. } | Self::ObjectUpdates { .. } => self.encode_objects(out),
            Self::Interactions(list) => encode_interactions(out, list),
            Self::Progress(progress) => {
                out.push(KIND_PROGRESS);
                out.extend_from_slice(progress.bytes());
            }
            Self::SessionProgress(progress) => {
                out.push(KIND_SESSION_PROGRESS);
                out.extend_from_slice(progress.bytes());
            }
            Self::Coins(coins) => encode_coins(out, KIND_COINS, coins),
            Self::CoinsCollected(coins) => encode_coins(out, KIND_COINS_COLLECTED, coins),
            Self::Introduce { .. } | Self::Roster(_) | Self::Say { .. } | Self::Said(_) => {
                self.encode_people(out);
            }
            Self::Wear(outfit) => out.extend_from_slice(&[KIND_WEAR, outfit.code()]),
            Self::Acks(acks) => encode_acks(out, acks),
            Self::Rules(rules) => out.extend_from_slice(&[KIND_RULES, rules.bits()]),
            Self::Pinged(ping) => encode_ping(out, ping),
            Self::Mode(mode) => {
                out.push(KIND_MODE);
                mode::encode(out, mode.as_ref());
            }
            Self::Stars(list) => {
                // The rest wait for the next packet, so that every packet decodes.
                let list = list.get(..MAX_STARS_PER_PACKET).unwrap_or(list);
                out.push(KIND_STARS);
                out.push(u8::try_from(list.len()).unwrap_or(0));
                for news in list {
                    stars::encode(out, news);
                }
            }
            Self::Reached { level, area } => {
                out.push(KIND_REACHED);
                out.extend_from_slice(&level.to_be_bytes());
                out.push(*area);
            }
            Self::Timer(timer) => {
                out.push(KIND_TIMER);
                timer::encode(out, timer);
            }
            Self::Mods(message) => message.encode(out),
            Self::Offers(message) => message.encode(out),
        }
    }

    /// The feature this message belongs to, which only a peer that listed it is sent, or none
    /// for a message every program of this protocol version reads.
    #[must_use]
    pub const fn feature(&self) -> Option<Feature> {
        match self {
            Self::Hello { .. }
            | Self::Challenge { .. }
            | Self::Accept { .. }
            | Self::Terms(_)
            | Self::Sealed { .. }
            | Self::Welcome { .. }
            | Self::Rejected(_)
            | Self::State { .. }
            | Self::Snapshot { .. }
            | Self::Bye { .. }
            | Self::Alive { .. }
            | Self::OfferWorld(_)
            | Self::World(_)
            | Self::Ping { .. }
            | Self::Pong { .. }
            | Self::Hits(_)
            | Self::Hurts(_)
            | Self::Removed(_)
            | Self::Objects { .. }
            | Self::ObjectUpdates { .. }
            | Self::Interactions(_)
            | Self::Progress(_)
            | Self::SessionProgress(_)
            | Self::Coins(_)
            | Self::CoinsCollected(_)
            | Self::Introduce { .. }
            | Self::Roster(_)
            | Self::Wear(_)
            | Self::Say { .. }
            | Self::Said(_)
            | Self::Acks(_)
            | Self::Rules(_)
            | Self::Pinged(_)
            | Self::Mode(_)
            | Self::Stars(_)
            | Self::Reached { .. }
            | Self::Timer(_)
            | Self::Offers(_) => None,
            Self::Mods(_) => Some(Feature::Mods),
        }
    }

    /// Whether this travels in a sealed bundle: everything but what joining and the outer layer
    /// send, which travel alone.
    const fn is_bundled(&self) -> bool {
        !is_unsealed_kind(self) && !matches!(self, Self::Welcome { .. } | Self::Terms(_))
    }

    /// Writes a packet of joining or of the outer layer: a `Hello`, `Challenge`, `Accept`,
    /// `Sealed`, or what an `Accept` carries.
    fn encode_joining(&self, out: &mut Vec<u8>) {
        match self {
            Self::Hello {
                cookie,
                game,
                handshake,
            } => encode_hello(out, *cookie, *game, handshake),
            Self::Challenge { cookie, salt } => {
                out.push(KIND_CHALLENGE);
                out.extend_from_slice(&cookie.to_be_bytes());
                out.extend_from_slice(salt);
            }
            Self::Accept { handshake } => {
                out.push(KIND_ACCEPT);
                out.extend_from_slice(handshake);
            }
            Self::Sealed { nonce, sealed } => {
                out.push(KIND_SEALED);
                out.extend_from_slice(&nonce.to_be_bytes());
                out.extend_from_slice(sealed);
            }
            Self::Welcome {
                player,
                token,
                features,
            } => {
                out.extend_from_slice(&[KIND_WELCOME, player.0]);
                out.extend_from_slice(token.bytes());
                out.extend_from_slice(&features.to_bytes());
            }
            Self::Terms(terms) => out.extend_from_slice(&terms.encode(KIND_TERMS)),
            Self::Rejected(reason) => {
                out.push(KIND_REJECTED);
                reason.encode(out);
            }
            _ => {}
        }
    }

    /// Writes an `Introduce`, `Roster`, `Say` or `Said`: each text as a length byte and its
    /// characters, and a `Roster`'s entries and a `Said`'s lines after a count.
    fn encode_people(&self, out: &mut Vec<u8>) {
        match self {
            Self::Introduce {
                name,
                outfit,
                host_password,
                returning,
            } => {
                out.push(KIND_INTRODUCE);
                encode_text(out, name.as_ref().map_or("", Name::as_str));
                out.push(outfit.map_or(NO_OUTFIT, Outfit::code));
                // None unless one the decoder takes: any other would have the whole packet
                // refused, name and token too, and a password cut short is a wrong one.
                let is_sendable = chat::is_sendable_host_password(host_password.as_bytes());
                encode_text(out, if is_sendable { host_password } else { "" });
                // A length, as a text's, of none or one whole token.
                let token = returning.as_ref().map_or(&[][..], |token| token.bytes());
                out.push(u8::try_from(token.len()).unwrap_or(0));
                out.extend_from_slice(token);
            }
            Self::Roster(entries) => {
                let entries = entries.get(..SESSION_SIZE).unwrap_or(entries);
                out.push(KIND_ROSTER);
                out.push(u8::try_from(entries.len()).unwrap_or(0));
                for entry in entries {
                    out.extend_from_slice(&[
                        entry.player.0,
                        entry.role.code(),
                        entry.outfit.code(),
                    ]);
                    encode_text(out, entry.name.as_str());
                }
            }
            Self::Say { id, text } => {
                out.push(KIND_SAY);
                out.extend_from_slice(&id.to_be_bytes());
                encode_text(out, text.as_str());
            }
            Self::Said(lines) => {
                let lines = lines.get(..MAX_LINES_PER_PACKET).unwrap_or(lines);
                out.push(KIND_SAID);
                out.push(u8::try_from(lines.len()).unwrap_or(0));
                for line in lines {
                    out.extend_from_slice(&line.id.to_be_bytes());
                    out.push(line.from.map_or(FROM_SERVER, |player| player.0));
                    encode_text(out, line.text.as_str());
                }
            }
            _ => {}
        }
    }

    /// Parses a packet, accepting it only if every byte is accounted for.
    ///
    /// # Errors
    /// Fails for another program's data, another protocol version, or any malformed packet.
    pub fn decode(data: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader(data);
        if reader.array::<4>().ok() != Some(MAGIC) {
            return Err(DecodeError::NotOurs);
        }
        let version = reader.byte()?;
        if version != PROTOCOL_VERSION {
            return Err(DecodeError::WrongVersion(version));
        }
        // Unpadded, a stranger's Hello would draw a larger answer than itself.
        if reader.0.first() == Some(&KIND_HELLO) && data.len() < HELLO_MIN_SIZE {
            return Err(DecodeError::Malformed);
        }
        Self::decode_message(reader.0)
    }

    /// Parses a message as `encode_message` wrote it, accepting it only if every byte is
    /// accounted for.
    fn decode_message(data: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader(data);
        let packet = match reader.byte()? {
            KIND_HELLO => reader.hello()?,
            KIND_CHALLENGE => Self::Challenge {
                cookie: u64::from_be_bytes(reader.array()?),
                salt: reader.array()?,
            },
            KIND_ACCEPT => Self::Accept {
                handshake: reader.rest().to_vec(),
            },
            KIND_SEALED => reader.sealed()?,
            KIND_WELCOME => Self::Welcome {
                player: reader.player()?,
                token: secure::Token::from_bytes(reader.array()?),
                features: Features::from_bytes(reader.array()?),
            },
            KIND_REJECTED => Self::Rejected(reader.reject_reason()?),
            KIND_TERMS => Self::Terms(Terms::decode(reader.array()?, reader.byte()?)),
            KIND_STATE => Self::State {
                sequence: u32::from_be_bytes(reader.array()?),
                state: reader.array()?,
            },
            KIND_SNAPSHOT => reader.snapshot()?,
            KIND_BYE => Self::Bye {
                returning: reader.flag()?,
            },
            KIND_ALIVE => Self::Alive {
                sequence: u32::from_be_bytes(reader.array()?),
                away: reader.flag()?,
            },
            KIND_OFFER_WORLD => Self::OfferWorld(Box::new(reader.array()?)),
            KIND_WORLD => Self::World(Box::new(reader.array()?)),
            KIND_PING => Self::Ping {
                id: u32::from_be_bytes(reader.array()?),
            },
            KIND_PONG => Self::Pong {
                id: u32::from_be_bytes(reader.array()?),
            },
            KIND_HITS => Self::Hits(reader.attacks(|target, kind, id| Hit { target, kind, id })?),
            KIND_HURTS => {
                Self::Hurts(reader.attacks(|attacker, kind, id| Hurt { attacker, kind, id })?)
            }
            KIND_REMOVED => Self::Removed(
                RemoveReason::from_code(reader.byte()?).ok_or(DecodeError::Malformed)?,
            ),
            KIND_OBJECTS => reader.objects()?,
            KIND_OBJECT_UPDATES => Self::ObjectUpdates {
                level: i16::from_be_bytes(reader.array()?),
                area: reader.byte()?,
                owned: ObjectSet::from_bytes(reader.array()?),
                gone: ObjectSet::from_bytes(reader.array()?),
                children: reader.live_children()?,
                states: reader.object_states(|reader| {
                    Ok(ObjectUpdate {
                        owner: reader.player()?,
                        sequence: u32::from_be_bytes(reader.array()?),
                        state: reader.object_state()?,
                    })
                })?,
            },
            KIND_INTERACTIONS => Self::Interactions(reader.interactions()?),
            KIND_PROGRESS => Self::Progress(Box::new(Progress::from_bytes(reader.array()?))),
            KIND_SESSION_PROGRESS => {
                Self::SessionProgress(Box::new(Progress::from_bytes(reader.array()?)))
            }
            KIND_COINS => Self::Coins(reader.coins(1)?),
            KIND_COINS_COLLECTED => Self::CoinsCollected(reader.coins(0)?),
            KIND_INTRODUCE => reader.introduce()?,
            KIND_ROSTER => Self::Roster(reader.roster()?),
            KIND_WEAR => {
                Self::Wear(Outfit::from_code(reader.byte()?).ok_or(DecodeError::Malformed)?)
            }
            KIND_SAY => Self::Say {
                id: u16::from_be_bytes(reader.array()?),
                text: reader.message()?,
            },
            KIND_SAID => Self::Said(reader.said()?),
            KIND_ACKS => Self::Acks(reader.acks()?),
            KIND_RULES => Self::Rules(reader.rules()?),
            KIND_PINGED => Self::Pinged(reader.ping()?),
            KIND_MODE => Self::Mode(reader.mode()?),
            KIND_STARS => Self::Stars(reader.stars()?),
            KIND_REACHED => reader.reached()?,
            KIND_TIMER => Self::Timer(reader.timer()?),
            kind if mods::KINDS.contains(&kind) => {
                Self::Mods(ModMessage::decode(kind, &mut reader)?)
            }
            kind if offers::KINDS.contains(&kind) => {
                Self::Offers(OfferMessage::decode(kind, &mut reader)?)
            }
            _ => return Err(DecodeError::Malformed),
        };
        if reader.0.is_empty() {
            Ok(packet)
        } else {
            Err(DecodeError::Malformed)
        }
    }
}

/// Puts `messages` into bundles, each to be sealed into one datagram, in their order: as many
/// in each as it holds (`MAX_BUNDLE_SIZE`), so that what one side sends the other at once costs
/// the datagram's headers and the seal's tag once. Each message is its length, two bytes, then
/// its kind and fields. What joining sends (`is_bundled`) travels only alone, and is left out.
#[must_use]
pub fn bundle(messages: &[Packet]) -> Vec<Vec<u8>> {
    let mut bundles = Vec::new();
    let mut current: Vec<u8> = Vec::with_capacity(MAX_BUNDLE_SIZE);
    let mut message = Vec::with_capacity(MAX_PACKET_SIZE);
    for packet in messages.iter().filter(|packet| packet.is_bundled()) {
        message.clear();
        packet.encode_message(&mut message);
        // No message is longer than a bundle (the assertion by `MAX_BUNDLE_SIZE`).
        let Ok(length) = u16::try_from(message.len()) else {
            continue;
        };
        if !current.is_empty()
            && current.len() + MESSAGE_LENGTH_SIZE + message.len() > MAX_BUNDLE_SIZE
        {
            bundles.push(std::mem::take(&mut current));
        }
        current.extend_from_slice(&length.to_be_bytes());
        current.extend_from_slice(&message);
    }
    if !current.is_empty() {
        bundles.push(current);
    }
    bundles
}

/// Seals `messages` under `channel`, bundled, into the datagrams to send, in their order.
///
/// # Errors
/// Fails only once the channel's nonces are used up.
pub fn seal_all(
    channel: &mut secure::Channel,
    messages: &[Packet],
) -> Result<Vec<Vec<u8>>, secure::SecureError> {
    bundle(messages)
        .iter()
        .map(|body| {
            let (nonce, sealed) = channel.seal(body)?;
            Ok(Packet::Sealed { nonce, sealed }.encode())
        })
        .collect()
}

/// Reads a bundle as `bundle` wrote it: one message or more, in their order.
///
/// # Errors
/// Fails if any message is malformed, or is one that travels only alone: a bundle is taken whole
/// or not at all, as its datagram would be.
pub fn unbundle(data: &[u8]) -> Result<Vec<Packet>, DecodeError> {
    let mut reader = Reader(data);
    let mut messages = Vec::new();
    while !reader.0.is_empty() {
        let length = usize::from(u16::from_be_bytes(reader.array()?));
        let message = Packet::decode_message(reader.bytes(length)?)?;
        if !message.is_bundled() {
            return Err(DecodeError::Malformed);
        }
        messages.push(message);
    }
    if messages.is_empty() {
        return Err(DecodeError::Malformed);
    }
    Ok(messages)
}

/// Writes a count and up to one acknowledgement a stream.
fn encode_acks(out: &mut Vec<u8>, acks: &[Ack]) {
    let acks = acks.get(..Stream::ALL.len()).unwrap_or(acks);
    out.push(KIND_ACKS);
    out.push(u8::try_from(acks.len()).unwrap_or(0));
    for ack in acks {
        out.push(ack.stream.code());
        out.extend_from_slice(&ack.id.to_be_bytes());
    }
}

/// Writes a `Pinged`: whose, its id, the level and area, and the place.
fn encode_ping(out: &mut Vec<u8>, ping: &Ping) {
    out.extend_from_slice(&[KIND_PINGED, ping.from.0]);
    out.extend_from_slice(&ping.id.to_be_bytes());
    out.extend_from_slice(&ping.level.to_be_bytes());
    out.push(ping.area);
    out.extend_from_slice(&ping.position.bytes());
}

/// Writes a count and up to `MAX_HITS_PER_PACKET` (player, kind, id) records. Callers send any
/// more in a later packet; dropping them here keeps every packet decodable.
fn encode_attacks(out: &mut Vec<u8>, records: impl Iterator<Item = (PlayerId, HitKind, u16)>) {
    let records: Vec<_> = records.take(MAX_HITS_PER_PACKET).collect();
    out.push(u8::try_from(records.len()).unwrap_or(0));
    for (player, kind, id) in records {
        out.extend_from_slice(&[player.0, kind.code()]);
        out.extend_from_slice(&id.to_be_bytes());
    }
}

fn encode_snapshot(out: &mut Vec<u8>, tick: u32, present: u16, players: &[PlayerUpdate]) {
    out.push(KIND_SNAPSHOT);
    out.extend_from_slice(&tick.to_be_bytes());
    out.extend_from_slice(&present.to_be_bytes());
    // A snapshot never holds more players than a session can.
    out.push(u8::try_from(players.len()).unwrap_or(u8::MAX));
    for update in players {
        out.push(update.player.0);
        out.extend_from_slice(&update.sequence.to_be_bytes());
        out.extend_from_slice(&update.state);
    }
}

impl Packet {
    /// Writes an `Objects` or `ObjectUpdates`: its kind, level and area, an `Objects`' sequence,
    /// its sets, a count and up to `MAX_GONE_CHILDREN` names, then a count and up to
    /// `MAX_OBJECTS_PER_PACKET` states, each of an `ObjectUpdates` after its owner and sequence.
    /// Callers send any more later.
    fn encode_objects(&self, out: &mut Vec<u8>) {
        match self {
            Self::Objects {
                level,
                area,
                sequence,
                gone,
                gone_children,
                states,
            } => {
                out.push(KIND_OBJECTS);
                out.extend_from_slice(&level.to_be_bytes());
                out.push(*area);
                out.extend_from_slice(&sequence.to_be_bytes());
                out.extend_from_slice(gone.bytes());
                encode_child_names(out, gone_children);
                let states = states.get(..MAX_OBJECTS_PER_PACKET).unwrap_or(states);
                out.push(u8::try_from(states.len()).unwrap_or(0));
                for state in states {
                    out.extend_from_slice(state);
                }
            }
            Self::ObjectUpdates {
                level,
                area,
                owned,
                gone,
                children,
                states,
            } => {
                out.push(KIND_OBJECT_UPDATES);
                out.extend_from_slice(&level.to_be_bytes());
                out.push(*area);
                out.extend_from_slice(owned.bytes());
                out.extend_from_slice(gone.bytes());
                // A list too long to send is sent as none, which removes nothing.
                match children
                    .as_deref()
                    .filter(|names| names.len() <= MAX_LIVE_CHILDREN)
                {
                    Some(names) => {
                        out.push(u8::try_from(names.len()).unwrap_or(0));
                        for name in names {
                            out.extend_from_slice(&name.to_be_bytes());
                        }
                    }
                    None => out.push(NO_LIVE_CHILDREN),
                }
                let states = states.get(..MAX_OBJECTS_PER_PACKET).unwrap_or(states);
                out.push(u8::try_from(states.len()).unwrap_or(0));
                for update in states {
                    out.push(update.owner.0);
                    out.extend_from_slice(&update.sequence.to_be_bytes());
                    out.extend_from_slice(&update.state);
                }
            }
            _ => {}
        }
    }
}

/// Writes a count and up to `MAX_GONE_CHILDREN` spawned enemies' names.
fn encode_child_names(out: &mut Vec<u8>, names: &[u16]) {
    let names = names.get(..MAX_GONE_CHILDREN).unwrap_or(names);
    out.push(u8::try_from(names.len()).unwrap_or(0));
    for name in names {
        out.extend_from_slice(&name.to_be_bytes());
    }
}

/// Writes a count and up to `MAX_INTERACTIONS_PER_PACKET` interactions; callers send any more
/// later.
fn encode_interactions(out: &mut Vec<u8>, list: &[Interaction]) {
    let list = list.get(..MAX_INTERACTIONS_PER_PACKET).unwrap_or(list);
    out.push(KIND_INTERACTIONS);
    out.push(u8::try_from(list.len()).unwrap_or(0));
    for interaction in list {
        out.extend_from_slice(&interaction.level.to_be_bytes());
        out.push(interaction.area);
        out.extend_from_slice(&interaction.object.to_be_bytes());
        out.extend_from_slice(&interaction.status.to_be_bytes());
        out.extend_from_slice(&interaction.id.to_be_bytes());
    }
}

/// Writes a count and up to `MAX_COINS_PER_PACKET` coins; callers send any more later.
fn encode_coins(out: &mut Vec<u8>, kind: u8, coins: &[Coin]) {
    let coins = coins.get(..MAX_COINS_PER_PACKET).unwrap_or(coins);
    out.push(kind);
    out.push(u8::try_from(coins.len()).unwrap_or(0));
    for coin in coins {
        out.extend_from_slice(&coin.level.to_be_bytes());
        out.push(coin.area);
        out.extend_from_slice(&coin.name.to_be_bytes());
        out.push(coin.value);
        out.extend_from_slice(&coin.id.to_be_bytes());
    }
}

/// Writes a length byte and the text. Every caller keeps its text under 256 bytes; a longer one
/// is written as empty, which the receiver refuses, rather than cut into something else.
fn encode_text(out: &mut Vec<u8>, text: &str) {
    let text = if u8::try_from(text.len()).is_ok() {
        text
    } else {
        ""
    };
    out.push(u8::try_from(text.len()).unwrap_or(0));
    out.extend_from_slice(text.as_bytes());
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes(&mut self, count: usize) -> Result<&[u8], DecodeError> {
        if count > self.0.len() {
            return Err(DecodeError::Malformed);
        }
        let (bytes, rest) = self.0.split_at(count);
        self.0 = rest;
        Ok(bytes)
    }

    /// Takes everything left.
    fn rest(&mut self) -> &[u8] {
        std::mem::take(&mut self.0)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let (bytes, rest) = self
            .0
            .split_first_chunk::<N>()
            .ok_or(DecodeError::Malformed)?;
        self.0 = rest;
        Ok(*bytes)
    }

    fn byte(&mut self) -> Result<u8, DecodeError> {
        let [byte] = self.array::<1>()?;
        Ok(byte)
    }

    /// A byte that is 0 for no and 1 for yes, and nothing else.
    fn flag(&mut self) -> Result<bool, DecodeError> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(DecodeError::Malformed),
        }
    }

    fn player(&mut self) -> Result<PlayerId, DecodeError> {
        PlayerId::new(self.byte()?).ok_or(DecodeError::Malformed)
    }

    /// A length byte and that many bytes.
    fn text(&mut self) -> Result<&[u8], DecodeError> {
        let length = usize::from(self.byte()?);
        self.bytes(length)
    }

    fn message(&mut self) -> Result<Message, DecodeError> {
        Message::from_wire(self.text()?).ok_or(DecodeError::Malformed)
    }

    fn introduce(&mut self) -> Result<Packet, DecodeError> {
        let name = match self.text()? {
            [] => None,
            bytes => Some(Name::from_wire(bytes).ok_or(DecodeError::Malformed)?),
        };
        let outfit = match self.byte()? {
            NO_OUTFIT => None,
            code => Some(Outfit::from_code(code).ok_or(DecodeError::Malformed)?),
        };
        let password = self.text()?;
        if !chat::is_sendable_host_password(password) {
            return Err(DecodeError::Malformed);
        }
        let host_password = String::from_utf8_lossy(password).into_owned();
        let returning = match self.text()? {
            [] => None,
            token => Some(secure::Token::from_bytes(
                token.try_into().map_err(|_| DecodeError::Malformed)?,
            )),
        };
        Ok(Packet::Introduce {
            name,
            outfit,
            host_password,
            returning,
        })
    }

    fn roster(&mut self) -> Result<Vec<RosterEntry>, DecodeError> {
        let count = usize::from(self.byte()?);
        if count > SESSION_SIZE {
            return Err(DecodeError::Malformed);
        }
        (0..count)
            .map(|_| {
                Ok(RosterEntry {
                    player: self.player()?,
                    role: Role::from_code(self.byte()?).ok_or(DecodeError::Malformed)?,
                    outfit: Outfit::from_code(self.byte()?).ok_or(DecodeError::Malformed)?,
                    name: Name::from_wire(self.text()?).ok_or(DecodeError::Malformed)?,
                })
            })
            .collect()
    }

    fn said(&mut self) -> Result<Vec<ChatLine>, DecodeError> {
        let count = usize::from(self.byte()?);
        if count > MAX_LINES_PER_PACKET {
            return Err(DecodeError::Malformed);
        }
        (0..count)
            .map(|_| {
                let id = u16::from_be_bytes(self.array()?);
                let from = match self.byte()? {
                    FROM_SERVER => None,
                    player => Some(PlayerId::new(player).ok_or(DecodeError::Malformed)?),
                };
                Ok(ChatLine {
                    id,
                    from,
                    text: self.message()?,
                })
            })
            .collect()
    }

    /// Reads an `Objects` after its kind.
    fn objects(&mut self) -> Result<Packet, DecodeError> {
        Ok(Packet::Objects {
            level: i16::from_be_bytes(self.array()?),
            area: self.byte()?,
            sequence: u32::from_be_bytes(self.array()?),
            gone: ObjectSet::from_bytes(self.array()?),
            gone_children: self.child_names()?,
            states: self.object_states(Self::object_state)?,
        })
    }

    /// Reads rules, every bit of which must be a rule's.
    fn rules(&mut self) -> Result<Rules, DecodeError> {
        Rules::from_bits(self.byte()?).ok_or(DecodeError::Malformed)
    }

    /// Reads what is played in the session: a mode's code and what that mode has, or that
    /// nothing is. A mode not known, or what is no game of it, is malformed.
    fn mode(&mut self) -> Result<Option<Mode>, DecodeError> {
        match self.byte()? {
            mode::NO_MODE => Ok(None),
            mode::HIDE_AND_SEEK => {
                let phase = self.byte()?;
                let seconds_left = u16::from_be_bytes(self.array()?);
                let seekers = u16::from_be_bytes(self.array()?);
                let hiders = u16::from_be_bytes(self.array()?);
                let game = mode::hide_and_seek(phase, seconds_left, seekers, hiders);
                Ok(Some(Mode::HideAndSeek(game.ok_or(DecodeError::Malformed)?)))
            }
            mode::RACE => {
                let race = mode::race(u16::from_be_bytes(self.array()?));
                Ok(Some(Mode::Race(race.ok_or(DecodeError::Malformed)?)))
            }
            mode::HUNT => {
                let phase = self.byte()?;
                let seconds_left = u16::from_be_bytes(self.array()?);
                let runners = u16::from_be_bytes(self.array()?);
                let hunters = u16::from_be_bytes(self.array()?);
                let hunt = mode::hunt(phase, seconds_left, runners, hunters);
                Ok(Some(Mode::Hunt(hunt.ok_or(DecodeError::Malformed)?)))
            }
            mode::WHERE_AM_I => {
                let phase = self.byte()?;
                let seconds_left = u16::from_be_bytes(self.array()?);
                let trip = self.byte()?;
                let place = (i16::from_be_bytes(self.array()?), self.byte()?);
                let game = mode::where_am_i(phase, seconds_left, trip, place);
                Ok(Some(Mode::WhereAmI(game.ok_or(DecodeError::Malformed)?)))
            }
            mode::TAG => {
                let phase = self.byte()?;
                let seconds_left = u16::from_be_bytes(self.array()?);
                let tag = mode::tag(phase, seconds_left, self.byte()?);
                Ok(Some(Mode::Tag(tag.ok_or(DecodeError::Malformed)?)))
            }
            _ => Err(DecodeError::Malformed),
        }
    }

    /// Reads a count and that many stars reported, `MAX_STARS_PER_PACKET` at most, each a
    /// sighting there is at a place.
    fn stars(&mut self) -> Result<Vec<StarNews>, DecodeError> {
        let count = usize::from(self.byte()?);
        if count > MAX_STARS_PER_PACKET {
            return Err(DecodeError::Malformed);
        }
        (0..count)
            .map(|_| stars::decode(self.array()?).ok_or(DecodeError::Malformed))
            .collect()
    }

    /// Reads a `Reached`: the level and the area.
    fn reached(&mut self) -> Result<Packet, DecodeError> {
        Ok(Packet::Reached {
            level: i16::from_be_bytes(self.array()?),
            area: self.byte()?,
        })
    }

    /// Reads a session's timer, whose running flag must be one.
    fn timer(&mut self) -> Result<Timer, DecodeError> {
        timer::decode(self.array()?).ok_or(DecodeError::Malformed)
    }

    /// Reads a ping, whose place must be one.
    fn ping(&mut self) -> Result<Ping, DecodeError> {
        Ok(Ping {
            from: self.player()?,
            id: u16::from_be_bytes(self.array()?),
            level: i16::from_be_bytes(self.array()?),
            area: self.byte()?,
            position: Position::from_bytes(self.array()?).ok_or(DecodeError::Malformed)?,
        })
    }

    fn reject_reason(&mut self) -> Result<RejectReason, DecodeError> {
        match self.byte()? {
            1 => Ok(RejectReason::Full),
            2 => Ok(RejectReason::WrongVersion),
            3 => Ok(RejectReason::WrongPassword),
            REJECT_WRONG_GAME => Ok(RejectReason::WrongGame(self.byte()?)),
            5 => Ok(RejectReason::OtherSave),
            _ => Err(DecodeError::Malformed),
        }
    }

    fn hello(&mut self) -> Result<Packet, DecodeError> {
        let cookie = u64::from_be_bytes(self.array()?);
        let game = self.byte()?;
        let length = usize::from(self.byte()?);
        let handshake = self.bytes(length)?.to_vec();
        // Only zeros may pad it out.
        if self.rest().iter().any(|&byte| byte != 0) {
            return Err(DecodeError::Malformed);
        }
        Ok(Packet::Hello {
            cookie,
            game,
            handshake,
        })
    }

    fn sealed(&mut self) -> Result<Packet, DecodeError> {
        let nonce = u64::from_be_bytes(self.array()?);
        let sealed = self.rest();
        let sizes = secure::TAG_SIZE..=MAX_BUNDLE_SIZE + secure::TAG_SIZE;
        if !sizes.contains(&sealed.len()) {
            return Err(DecodeError::Malformed);
        }
        Ok(Packet::Sealed {
            nonce,
            sealed: sealed.to_vec(),
        })
    }

    fn snapshot(&mut self) -> Result<Packet, DecodeError> {
        let tick = u32::from_be_bytes(self.array()?);
        let present = u16::from_be_bytes(self.array()?);
        let count = self.byte()?;
        if count >= MAX_PLAYERS {
            return Err(DecodeError::Malformed);
        }
        let players: Vec<PlayerUpdate> = (0..count)
            .map(|_| {
                Ok(PlayerUpdate {
                    player: self.player()?,
                    sequence: u32::from_be_bytes(self.array()?),
                    state: self.array()?,
                })
            })
            .collect::<Result<_, DecodeError>>()?;
        // A state for a player not present contradicts the snapshot itself.
        let is_absent = |update: &PlayerUpdate| present & update.player.bit() == 0;
        if players.iter().any(is_absent) {
            return Err(DecodeError::Malformed);
        }
        Ok(Packet::Snapshot {
            tick,
            present,
            players,
        })
    }

    /// Reads a count and that many coins, each worth at least `least` or `UNCOUNTED_COIN`, and
    /// named, if at all, as an object. One that counts for nothing must have a name: it is only
    /// there to be taken away.
    fn coins(&mut self, least: u8) -> Result<Vec<Coin>, DecodeError> {
        let count = usize::from(self.byte()?);
        if count > MAX_COINS_PER_PACKET {
            return Err(DecodeError::Malformed);
        }
        (0..count)
            .map(|_| {
                let coin = Coin {
                    level: i16::from_be_bytes(self.array()?),
                    area: self.byte()?,
                    name: u16::from_be_bytes(self.array()?),
                    value: self.byte()?,
                    id: u16::from_be_bytes(self.array()?),
                };
                let named = is_object_id(coin.name);
                let counts = (least.max(1)..=MAX_COIN_VALUE).contains(&coin.value);
                let only_goes = (least == 0 && coin.value == 0) || coin.value == UNCOUNTED_COIN;
                if (named && only_goes) || ((named || coin.name == 0) && counts) {
                    Ok(coin)
                } else {
                    Err(DecodeError::Malformed)
                }
            })
            .collect()
    }

    /// Reads a count and that many acknowledgements, at most one a stream.
    fn acks(&mut self) -> Result<Vec<Ack>, DecodeError> {
        let count = usize::from(self.byte()?);
        if count > Stream::ALL.len() {
            return Err(DecodeError::Malformed);
        }
        (0..count)
            .map(|_| {
                Ok(Ack {
                    stream: Stream::from_code(self.byte()?).ok_or(DecodeError::Malformed)?,
                    id: u16::from_be_bytes(self.array()?),
                })
            })
            .collect()
    }

    /// Reads a count and that many spawned enemies' names, `most` at most.
    fn names_of_children(&mut self, count: usize, most: usize) -> Result<Vec<u16>, DecodeError> {
        if count > most {
            return Err(DecodeError::Malformed);
        }
        (0..count)
            .map(|_| {
                let name = u16::from_be_bytes(self.array()?);
                if is_child_name(name) {
                    Ok(name)
                } else {
                    Err(DecodeError::Malformed)
                }
            })
            .collect()
    }

    /// Reads the spawned enemies a client reports gone.
    fn child_names(&mut self) -> Result<Vec<u16>, DecodeError> {
        let count = usize::from(self.byte()?);
        self.names_of_children(count, MAX_GONE_CHILDREN)
    }

    /// Reads an area's list of spawned enemies alive, if the packet has one.
    fn live_children(&mut self) -> Result<Option<Vec<u16>>, DecodeError> {
        match self.byte()? {
            NO_LIVE_CHILDREN => Ok(None),
            count => self
                .names_of_children(usize::from(count), MAX_LIVE_CHILDREN)
                .map(Some),
        }
    }

    /// Reads a count and that many interactions, each naming an object.
    fn interactions(&mut self) -> Result<Vec<Interaction>, DecodeError> {
        let count = usize::from(self.byte()?);
        if count > MAX_INTERACTIONS_PER_PACKET {
            return Err(DecodeError::Malformed);
        }
        (0..count)
            .map(|_| {
                let interaction = Interaction {
                    level: i16::from_be_bytes(self.array()?),
                    area: self.byte()?,
                    object: u16::from_be_bytes(self.array()?),
                    status: u32::from_be_bytes(self.array()?),
                    id: u16::from_be_bytes(self.array()?),
                };
                if is_object_id(interaction.object) {
                    Ok(interaction)
                } else {
                    Err(DecodeError::Malformed)
                }
            })
            .collect()
    }

    /// Reads a count and that many object states, each as `read` reads one.
    fn object_states<T>(
        &mut self,
        read: impl Fn(&mut Self) -> Result<T, DecodeError>,
    ) -> Result<Vec<T>, DecodeError> {
        let count = usize::from(self.byte()?);
        if count > MAX_OBJECTS_PER_PACKET {
            return Err(DecodeError::Malformed);
        }
        (0..count).map(|_| read(self)).collect()
    }

    /// Reads an object's state, which must name an object.
    fn object_state(&mut self) -> Result<ObjectState, DecodeError> {
        let state: ObjectState = self.array()?;
        if is_object_id(object_id(&state)) {
            Ok(state)
        } else {
            Err(DecodeError::Malformed)
        }
    }

    /// Reads a count and that many (player, kind, id) records, built by `make`.
    fn attacks<T>(
        &mut self,
        make: impl Fn(PlayerId, HitKind, u16) -> T,
    ) -> Result<Vec<T>, DecodeError> {
        let count = usize::from(self.byte()?);
        if count > MAX_HITS_PER_PACKET {
            return Err(DecodeError::Malformed);
        }
        (0..count)
            .map(|_| {
                let player = self.player()?;
                let kind = HitKind::from_code(self.byte()?).ok_or(DecodeError::Malformed)?;
                Ok(make(player, kind, u16::from_be_bytes(self.array()?)))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Ack, ChatLine, Coin, DecodeError, HideAndSeek, Hit, HitKind, Hunt, HuntPhase, Hurt,
        Interaction, MAX_COIN_VALUE, MAX_HOST_PASSWORD_LENGTH, MAX_OBJECTS_PER_PACKET,
        MAX_PACKET_SIZE, MAX_PHASE_SECONDS, Message, Mode, Name, OBJECT_STATE_SIZE, ObjectSet,
        ObjectState, ObjectUpdate, Outfit, PLAYER_STATE_SIZE, PROGRESS_SIZE, Packet, Phase, Ping,
        PlayerId, PlayerSet, PlayerState, PlayerUpdate, Position, Progress, Race, RejectReason,
        RemoveReason, Role, RosterEntry, RoundPhase, Rule, Rules, Sighting, Star, StarNews, Stream,
        Tag, TagPhase, Terms, Timer, UNCOUNTED_COIN, WORLD_INPUTS_SIZE, WhereAmI, Whereabouts,
        WorldInputs, is_newer_id,
    };
    use super::{Features, MAX_BUNDLE_SIZE, bundle, unbundle};

    fn message(text: &str) -> Message {
        Message::new(text).unwrap_or_else(|| unreachable!("the test's message is not empty"))
    }

    fn token(byte: u8) -> super::secure::Token {
        super::secure::Token::from_bytes([byte; super::secure::TOKEN_SIZE])
    }

    #[test]
    fn a_token_shown_on_returning_is_whole_or_not_there() {
        let returning = Packet::Introduce {
            name: None,
            outfit: None,
            host_password: String::new(),
            returning: Some(token(3)),
        }
        .encode();
        // The token's length is its last but sixteen byte: any other length is no token.
        let at = returning.len() - super::secure::TOKEN_SIZE - 1;
        for length in [1, 15, 17, 255] {
            let mut damaged = returning.clone();
            if let Some(byte) = damaged.get_mut(at) {
                *byte = length;
            }
            damaged.resize(at + 1 + usize::from(length), 3);
            assert_eq!(Packet::decode(&damaged), Err(DecodeError::Malformed));
        }
    }

    fn roster_entry(player: u8, role: Role, name: &str) -> RosterEntry {
        RosterEntry {
            player: id(player),
            role,
            outfit: Outfit::of_player(id(player)),
            name: Name::new(name).unwrap_or_else(|| unreachable!("the test's name is not empty")),
        }
    }

    #[test]
    fn chat_text_that_is_not_clean_is_refused_on_the_way_in() {
        let say = Packet::Say {
            id: 1,
            text: message("hi"),
        };
        let mut bytes = say.encode();
        assert_eq!(Packet::decode(&bytes), Ok(say));
        // A control character where the "i" was.
        if let Some(last) = bytes.last_mut() {
            *last = 0x07;
        }
        assert_eq!(Packet::decode(&bytes), Err(DecodeError::Malformed));
    }

    #[test]
    fn hit_ids_count_as_newer_across_the_wrap_but_not_backwards() {
        assert!(is_newer_id(0, None));
        assert!(is_newer_id(6, Some(5)));
        assert!(is_newer_id(0, Some(u16::MAX)));
        assert!(!is_newer_id(5, Some(5)));
        assert!(!is_newer_id(4, Some(5)));
    }

    #[test]
    fn kinds_match_the_games_codes() {
        for kind in [HitKind::Punch, HitKind::Kick, HitKind::Trip] {
            assert_eq!(HitKind::from_code(kind.code()), Some(kind));
        }
        assert_eq!(HitKind::from_code(0), None);
        assert_eq!(HitKind::from_code(4), None);
    }

    #[test]
    fn whereabouts_come_from_the_slot_layout_and_compare_only_within_an_area() {
        let mut state = [0; PLAYER_STATE_SIZE];
        // active, areaIndex 2, levelNum 0x0110, then pos = (3, 4, 0).
        state[..4].copy_from_slice(&[1, 2, 1, 0x10]);
        state[4..8].copy_from_slice(&3.0_f32.to_be_bytes());
        state[8..12].copy_from_slice(&4.0_f32.to_be_bytes());
        let here = Whereabouts::of(&state);
        assert_eq!((here.level, here.area), (0x0110, 2));
        assert_eq!(here.position, [3.0, 4.0, 0.0]);

        let origin = Whereabouts {
            position: [0.0; 3],
            ..here
        };
        assert_eq!(here.distance_to(&origin), Some(5.0));
        let elsewhere = Whereabouts { area: 3, ..origin };
        assert_eq!(here.distance_to(&elsewhere), None);
    }

    fn id(value: u8) -> PlayerId {
        PlayerId::new(value).unwrap_or(PlayerId(0))
    }

    fn state(marker: u8) -> PlayerState {
        [marker; PLAYER_STATE_SIZE]
    }

    fn world(marker: u8) -> WorldInputs {
        [marker; WORLD_INPUTS_SIZE]
    }

    fn object(id: u16) -> ObjectState {
        let mut state = [u8::try_from(id % 256).unwrap_or(0); OBJECT_STATE_SIZE];
        state[..2].copy_from_slice(&id.to_be_bytes());
        state
    }

    fn set_of(ids: &[u16]) -> ObjectSet {
        let mut set = ObjectSet::default();
        for &id in ids {
            set.insert(id);
        }
        set
    }

    fn full_object_updates() -> Packet {
        Packet::ObjectUpdates {
            level: -1,
            area: 2,
            owned: set_of(&[1, 240]),
            gone: set_of(&[3]),
            // Spawner 240's children, the highest names there are.
            children: Some((0..48).map(|key| 0x8000 | (240 << 7) | key).collect()),
            states: (1..=8)
                .map(|number| ObjectUpdate {
                    owner: id(15),
                    sequence: u32::MAX,
                    state: object(number),
                })
                .collect(),
        }
    }

    fn full_snapshot() -> Packet {
        Packet::Snapshot {
            tick: 7,
            present: 0xFFFE,
            players: (1..16)
                .map(|player| PlayerUpdate {
                    player: id(player),
                    sequence: u32::from(player) << 24,
                    state: state(player),
                })
                .collect(),
        }
    }

    /// One of each kind of packet of joining.
    fn joining_packets() -> Vec<Packet> {
        vec![
            Packet::Hello {
                cookie: 0,
                game: 0,
                handshake: vec![],
            },
            Packet::Hello {
                cookie: u64::MAX,
                game: u8::MAX,
                handshake: vec![9; 48],
            },
            Packet::Challenge {
                cookie: 7,
                salt: [3; 16],
            },
            Packet::Accept {
                handshake: vec![4; 60],
            },
            Packet::Sealed {
                nonce: 5,
                sealed: vec![6; 40],
            },
            Packet::Welcome {
                player: id(15),
                token: token(9),
                features: Features::from_bytes([0x80, 0, 0, 1]),
            },
            Packet::Rejected(RejectReason::Full),
            Packet::Rejected(RejectReason::WrongVersion),
            Packet::Rejected(RejectReason::WrongPassword),
            Packet::Rejected(RejectReason::WrongGame(3)),
            Packet::Rejected(RejectReason::OtherSave),
        ]
    }

    /// One of each kind of packet, some at their largest.
    fn every_packet() -> Vec<Packet> {
        let mut packets = joining_packets();
        packets.extend([
            Packet::Removed(RemoveReason::Kicked),
            Packet::Removed(RemoveReason::Banned),
            Packet::Removed(RemoveReason::Ended),
            Packet::Removed(RemoveReason::Restarting),
            Packet::State {
                sequence: 0xDEAD_BEEF,
                state: state(3),
            },
            full_snapshot(),
            Packet::Snapshot {
                tick: 0,
                present: 0b1010,
                players: vec![],
            },
            Packet::Bye { returning: false },
            Packet::Bye { returning: true },
            Packet::Alive {
                sequence: 9,
                away: false,
            },
            Packet::Alive {
                sequence: u32::MAX,
                away: true,
            },
            Packet::OfferWorld(Box::new(world(4))),
            Packet::World(Box::new(world(5))),
            Packet::Ping { id: 0x0102_0304 },
            Packet::Pong { id: u32::MAX },
            Packet::Hits(vec![]),
            Packet::Hits(vec![
                Hit {
                    target: id(3),
                    kind: HitKind::Punch,
                    id: 1,
                },
                Hit {
                    target: id(15),
                    kind: HitKind::Trip,
                    id: u16::MAX,
                },
            ]),
            Packet::Hurts(vec![Hurt {
                attacker: id(0),
                kind: HitKind::Kick,
                id: 7,
            }]),
            Packet::Objects {
                level: 16,
                area: 4,
                sequence: 0x0102_0304,
                gone: set_of(&[2, 200]),
                gone_children: vec![0x8000 | (2 << 7) | 5],
                states: vec![object(1), object(240), object(0x8000 | (3 << 7))],
            },
            full_object_updates(),
            Packet::Progress(Box::new(Progress::from_bytes([1; PROGRESS_SIZE]))),
            Packet::SessionProgress(Box::default()),
            Packet::Coins(vec![coin(0, 1), coin(240, 5)]),
            Packet::CoinsCollected(vec![coin(0x8000 | (3 << 7) | 9, 2), coin(5, 0)]),
            Packet::Acks(vec![]),
            Packet::Acks(
                Stream::ALL
                    .into_iter()
                    .map(|stream| Ack {
                        stream,
                        id: u16::MAX,
                    })
                    .collect(),
            ),
            Packet::Rules(Rules::ALLOWED),
            Packet::Rules(
                Rules::ALLOWED
                    .with(Rule::Warps, false)
                    .with(Rule::Bots, false)
                    .with(Rule::Hits, false),
            ),
            pinged(),
            Packet::Stars(Vec::new()),
            Packet::Stars(vec![
                star_news(0, Sighting::Collected),
                star_news(u16::MAX, Sighting::Seen),
            ]),
            Packet::Reached { level: 9, area: 2 },
            Packet::Reached {
                level: i16::MIN,
                area: u8::MAX,
            },
            Packet::Timer(Timer::default()),
            timer(),
        ]);
        packets.extend(mode_packets());
        let mods = crate::mods::tests::every_mod_message();
        packets.extend(mods.into_iter().map(Packet::Mods));
        let offers = crate::offers::tests::every_offer_message();
        packets.extend(offers.into_iter().map(Packet::Offers));
        packets
    }

    /// The games a session may play, each in each of its phases, some at their largest.
    fn mode_packets() -> Vec<Packet> {
        vec![
            Packet::Mode(None),
            hide_and_seek(Phase::Hiding, 30, 0b1, 0b1110),
            hide_and_seek(Phase::Seeking, MAX_PHASE_SECONDS, 0x8001, 0x7FFE),
            Packet::Mode(Some(Mode::Race(Race { seconds_left: 0 }))),
            Packet::Mode(Some(Mode::Race(Race {
                seconds_left: MAX_PHASE_SECONDS,
            }))),
            hunt(HuntPhase::HeadStart, 10, 0b1, 0b1110),
            hunt(HuntPhase::Hunting, MAX_PHASE_SECONDS, 0x8001, 0x7FFE),
            where_am_i(RoundPhase::Look, 15, 0, Some((i16::MAX, u8::MAX))),
            where_am_i(RoundPhase::Back, 5, u8::MAX, Some((1, 0))),
            where_am_i(RoundPhase::Seek, MAX_PHASE_SECONDS, 7, Some((9, 1))),
            where_am_i(RoundPhase::Rest, 0, 8, None),
            tag(TagPhase::HeadStart, 10, Some(id(0))),
            tag(TagPhase::Tagging, MAX_PHASE_SECONDS, Some(id(15))),
            tag(TagPhase::Tagging, 0, None),
        ]
    }

    fn tag(phase: TagPhase, seconds_left: u16, it: Option<PlayerId>) -> Packet {
        Packet::Mode(Some(Mode::Tag(Tag {
            phase,
            seconds_left,
            it,
        })))
    }

    /// A game of tag reads back only with a phase there is, its seconds in bounds, and as who
    /// is it a player's number or nobody's.
    #[test]
    fn tag_reads_back_only_as_a_game_there_can_be() {
        let kind_at = super::HEADER_SIZE - 1;
        let good = tag(TagPhase::Tagging, 90, Some(id(3))).encode();
        let changed = |at: usize, bytes: &[u8]| {
            let mut packet = good.clone();
            if let Some(field) = packet.get_mut(at..at + bytes.len()) {
                field.copy_from_slice(bytes);
            }
            Packet::decode(&packet)
        };
        let bad = Err(DecodeError::Malformed);
        let (phase_at, seconds_at, it_at) = (kind_at + 2, kind_at + 3, kind_at + 5);
        assert_eq!(changed(phase_at, &[0]), bad);
        assert_eq!(changed(phase_at, &[3]), bad);
        assert_eq!(
            changed(seconds_at, &(MAX_PHASE_SECONDS + 1).to_be_bytes()),
            bad
        );
        // Player 16 is nobody's number, and only 0xFF says nobody.
        assert_eq!(changed(it_at, &[16]), bad);
        assert_eq!(changed(it_at, &[0xFE]), bad);
        let nobody = changed(it_at, &[0xFF]);
        assert_eq!(nobody, Ok(tag(TagPhase::Tagging, 90, None)));
        for length in 5..good.len() {
            let cut = good.get(..length).unwrap_or_default();
            assert!(Packet::decode(cut).is_err(), "length {length}");
        }
        let mut longer = good.clone();
        longer.push(0);
        assert_eq!(Packet::decode(&longer), bad);
    }

    /// A star of level 10's first area, as a probe of a running game found one.
    fn star_news(id: u16, sighting: Sighting) -> StarNews {
        StarNews {
            id,
            sighting,
            star: Star {
                level: 10,
                area: 1,
                parameters: 0x7800_012A,
                position: Position::new([-1200.5, 300.0, 4500.25])
                    .unwrap_or_else(|| unreachable!("the test's place is one")),
            },
        }
    }

    /// Only stars there can be read back: a sighting there is, at a place, no more of them
    /// than a packet carries, and nothing cut short or added to. A race has no more seconds
    /// than a phase may.
    #[test]
    fn stars_and_races_read_back_only_as_they_can_be() {
        let good = Packet::Stars(vec![star_news(7, Sighting::Collected)]).encode();
        let first = super::HEADER_SIZE + 1;
        let changed = |at: usize, bytes: &[u8]| {
            let mut packet = good.clone();
            if let Some(field) = packet.get_mut(at..at + bytes.len()) {
                field.copy_from_slice(bytes);
            }
            Packet::decode(&packet)
        };
        // The sighting, after the number; and the place's height, after the parameters.
        assert_eq!(changed(first + 2, &[0]), Err(DecodeError::Malformed));
        assert_eq!(changed(first + 2, &[3]), Err(DecodeError::Malformed));
        let nan = f32::NAN.to_be_bytes();
        assert_eq!(changed(first + 14, &nan), Err(DecodeError::Malformed));
        assert_eq!(changed(first - 1, &[9]), Err(DecodeError::Malformed));
        for length in super::HEADER_SIZE..good.len() {
            let cut = good.get(..length).unwrap_or_default();
            assert!(Packet::decode(cut).is_err(), "length {length}");
        }
        let mut longer = good.clone();
        longer.push(0);
        assert_eq!(Packet::decode(&longer), Err(DecodeError::Malformed));
        // The encoder keeps a packet decodable by sending eight.
        let many = Packet::Stars(vec![star_news(1, Sighting::Seen); 9]).encode();
        let read = Packet::decode(&many);
        assert!(matches!(read, Ok(Packet::Stars(list)) if list.len() == 8));

        let race = Packet::Mode(Some(Mode::Race(Race { seconds_left: 5 }))).encode();
        let mut too_long = race.clone();
        let seconds_at = too_long.len() - 2;
        if let Some(field) = too_long.get_mut(seconds_at..) {
            field.copy_from_slice(&(MAX_PHASE_SECONDS + 1).to_be_bytes());
        }
        assert_eq!(Packet::decode(&too_long), Err(DecodeError::Malformed));
        let cut = race.get(..race.len() - 1).unwrap_or_default();
        assert_eq!(Packet::decode(cut), Err(DecodeError::Malformed));
        assert_eq!(Stream::from_code(Stream::Stars.code()), Some(Stream::Stars));
    }

    /// A game of hide-and-seek as the wire carries it, its sides as bits by player number.
    fn hide_and_seek(phase: Phase, seconds_left: u16, seekers: u16, hiders: u16) -> Packet {
        let set = |bits: u16| {
            (0..16)
                .filter(|number| bits & (1 << number) != 0)
                .map(id)
                .collect::<PlayerSet>()
        };
        Packet::Mode(Some(Mode::HideAndSeek(HideAndSeek {
            phase,
            seconds_left,
            seekers: set(seekers),
            hiders: set(hiders),
        })))
    }

    /// Only a game there is reads as one: no mode or phase not known, no more seconds than a
    /// phase may have, nobody on both sides, and nothing cut short or added to.
    #[test]
    fn a_mode_reads_back_only_as_a_game_there_can_be() {
        let good = hide_and_seek(Phase::Seeking, 90, 0b1, 0b110).encode();
        let kind_at = super::HEADER_SIZE - 1;
        let changed = |at: usize, bytes: &[u8]| {
            let mut packet = good.clone();
            if let Some(field) = packet.get_mut(at..at + bytes.len()) {
                field.copy_from_slice(bytes);
            }
            Packet::decode(&packet)
        };
        // The mode's code, the phase, the seconds left, and the seekers, in turn.
        let (mode_at, phase_at) = (kind_at + 1, kind_at + 2);
        let (seconds_at, seekers_at) = (kind_at + 3, kind_at + 5);
        assert_eq!(changed(mode_at, &[6]), Err(DecodeError::Malformed));
        assert_eq!(changed(phase_at, &[0]), Err(DecodeError::Malformed));
        assert_eq!(changed(phase_at, &[3]), Err(DecodeError::Malformed));
        let too_long = (MAX_PHASE_SECONDS + 1).to_be_bytes();
        assert_eq!(changed(seconds_at, &too_long), Err(DecodeError::Malformed));
        // Player 1 a seeker and a hider at once.
        assert_eq!(changed(seekers_at, &[0, 0b11]), Err(DecodeError::Malformed));
        for length in 5..good.len() {
            let cut = good.get(..length).unwrap_or_default();
            assert!(Packet::decode(cut).is_err(), "length {length}");
        }
        let mut longer = good.clone();
        longer.push(0);
        assert_eq!(Packet::decode(&longer), Err(DecodeError::Malformed));
        // No game is the code alone.
        let mut none = Packet::Mode(None).encode();
        assert_eq!(Packet::decode(&none), Ok(Packet::Mode(None)));
        none.push(1);
        assert_eq!(Packet::decode(&none), Err(DecodeError::Malformed));
    }

    /// A hunt as the wire carries it, its sides as bits by player number.
    fn hunt(phase: HuntPhase, seconds_left: u16, runners: u16, hunters: u16) -> Packet {
        let Packet::Mode(Some(Mode::HideAndSeek(game))) =
            hide_and_seek(Phase::Hiding, seconds_left, runners, hunters)
        else {
            unreachable!("hide_and_seek gives a game of hide-and-seek")
        };
        Packet::Mode(Some(Mode::Hunt(Hunt {
            phase,
            seconds_left,
            runners: game.seekers,
            hunters: game.hiders,
        })))
    }

    fn where_am_i(
        phase: RoundPhase,
        seconds_left: u16,
        trip: u8,
        place: Option<(i16, u8)>,
    ) -> Packet {
        Packet::Mode(Some(Mode::WhereAmI(WhereAmI {
            phase,
            seconds_left,
            trip,
            place,
        })))
    }

    /// A hunt reads back only with a phase there is, its seconds in bounds and nobody on both
    /// sides; "Where am I?" only with a place, a level past 0, while everyone is taken
    /// somewhere and none otherwise.
    #[test]
    fn hunts_and_rounds_read_back_only_as_games_there_can_be() {
        let kind_at = super::HEADER_SIZE - 1;
        let changed = |good: &[u8], at: usize, bytes: &[u8]| {
            let mut packet = good.to_vec();
            if let Some(field) = packet.get_mut(at..at + bytes.len()) {
                field.copy_from_slice(bytes);
            }
            Packet::decode(&packet)
        };
        let bad = Err(DecodeError::Malformed);
        let (phase_at, seconds_at) = (kind_at + 2, kind_at + 3);
        let too_long = (MAX_PHASE_SECONDS + 1).to_be_bytes();

        let good = hunt(HuntPhase::Hunting, 90, 0b1, 0b110).encode();
        assert_eq!(changed(&good, phase_at, &[0]), bad);
        assert_eq!(changed(&good, phase_at, &[3]), bad);
        assert_eq!(changed(&good, seconds_at, &too_long), bad);
        // Player 1 a runner and a hunter at once.
        let runners_at = kind_at + 5;
        assert_eq!(changed(&good, runners_at, &[0, 0b11]), bad);

        let good = where_am_i(RoundPhase::Look, 15, 3, Some((9, 1))).encode();
        let (level_at, area_at) = (kind_at + 6, kind_at + 8);
        assert_eq!(changed(&good, phase_at, &[0]), bad);
        assert_eq!(changed(&good, phase_at, &[5]), bad);
        assert_eq!(changed(&good, seconds_at, &too_long), bad);
        // No level, or one below the first, while everyone is to be taken there.
        assert_eq!(changed(&good, level_at, &[0, 0]), bad);
        assert_eq!(changed(&good, level_at, &[0xFF, 0xFF]), bad);
        // A place while everyone rests, which must have none, and none while they seek, who
        // are still to be taken back if they were not.
        assert_eq!(changed(&good, phase_at, &[4]), bad);
        let resting = where_am_i(RoundPhase::Rest, 5, 3, None).encode();
        assert_eq!(changed(&resting, area_at, &[1]), bad);
        let seeking = where_am_i(RoundPhase::Seek, 60, 3, Some((9, 1))).encode();
        assert_eq!(changed(&seeking, level_at, &[0, 0]), bad);
        for good in [good, resting, seeking] {
            for length in 5..good.len() {
                let cut = good.get(..length).unwrap_or_default();
                assert!(Packet::decode(cut).is_err(), "length {length}");
            }
            let mut longer = good.clone();
            longer.push(0);
            assert_eq!(Packet::decode(&longer), Err(DecodeError::Malformed));
        }
    }

    fn pinged() -> Packet {
        Packet::Pinged(Ping {
            from: id(15),
            id: u16::MAX,
            level: -1,
            area: 7,
            position: Position::new([-6558.5, 0.0, 6464.25])
                .unwrap_or_else(|| unreachable!("the test's place is one")),
        })
    }

    #[test]
    fn rules_and_pings_read_back_only_as_they_can_be() {
        // A bit that is no rule's, and a place that is none.
        let rules = Packet::Rules(Rules::ALLOWED).encode();
        let mut unknown = rules.clone();
        if let Some(bits) = unknown.last_mut() {
            *bits = 0x80;
        }
        assert_eq!(Packet::decode(&unknown), Err(DecodeError::Malformed));
        let mut nowhere = pinged().encode();
        let at = nowhere.len() - 8;
        if let Some(along) = nowhere.get_mut(at..at + 4) {
            along.copy_from_slice(&f32::NAN.to_be_bytes());
        }
        assert_eq!(Packet::decode(&nowhere), Err(DecodeError::Malformed));
        // A ping from outside the session is no ping.
        let mut stranger = pinged().encode();
        if let Some(from) = stranger.get_mut(super::HEADER_SIZE) {
            *from = 16;
        }
        assert_eq!(Packet::decode(&stranger), Err(DecodeError::Malformed));
        for packet in [Packet::decode(&rules), Ok(pinged())] {
            let Ok(packet) = packet else {
                unreachable!("both read");
            };
            let encoded = packet.encode();
            for length in 5..encoded.len() {
                let cut = encoded.get(..length).unwrap_or_default();
                assert!(Packet::decode(cut).is_err(), "length {length}");
            }
        }
    }

    /// A timer that runs, at its longest, with stars for the first and last players.
    fn timer() -> Packet {
        let mut stars = [0; super::SESSION_SIZE];
        stars[0] = 3;
        stars[15] = u16::MAX;
        Packet::Timer(Timer {
            running: true,
            counted: std::time::Duration::from_millis(u64::from(u32::MAX)),
            stars,
        })
    }

    /// A timer is read back only with a running flag that is one, and whole: a time past what
    /// the wire holds is sent as the most it does.
    #[test]
    fn a_timer_reads_back_only_as_it_can_be() {
        let good = timer().encode();
        let mut flagged = good.clone();
        if let Some(running) = flagged.get_mut(super::HEADER_SIZE) {
            *running = 2;
        }
        assert_eq!(Packet::decode(&flagged), Err(DecodeError::Malformed));
        for length in super::HEADER_SIZE..good.len() {
            let cut = good.get(..length).unwrap_or_default();
            assert!(Packet::decode(cut).is_err(), "length {length}");
        }
        let mut longer = good.clone();
        longer.push(0);
        assert_eq!(Packet::decode(&longer), Err(DecodeError::Malformed));
        let too_long = Packet::Timer(Timer {
            counted: std::time::Duration::from_hours(60 * 24),
            ..Timer::default()
        });
        let read = Packet::decode(&too_long.encode());
        let most = std::time::Duration::from_millis(u64::from(u32::MAX));
        assert!(matches!(read, Ok(Packet::Timer(timer)) if timer.counted == most));
    }

    #[test]
    fn every_packet_survives_a_round_trip() {
        for packet in every_packet() {
            assert_eq!(Packet::decode(&packet.encode()), Ok(packet));
        }
    }

    /// The messages of a session, as a bundle carries them: all but what joining sends.
    fn every_message() -> Vec<Packet> {
        let joining = joining_packets();
        let mut messages = every_packet();
        messages.retain(|packet| !joining.contains(packet));
        messages
    }

    #[test]
    fn bundles_carry_every_message_in_order_and_fit_a_datagram() {
        let messages = every_message();
        let bundles = bundle(&messages);
        assert!(bundles.len() > 1, "the test's messages fill more than one");
        let mut read = Vec::new();
        for body in &bundles {
            assert!(body.len() <= MAX_BUNDLE_SIZE);
            read.extend(unbundle(body).unwrap_or_default());
        }
        assert_eq!(read, messages);
        // What joining sends travels alone, never in a bundle.
        assert_eq!(bundle(&joining_packets()), Vec::<Vec<u8>>::new());
    }

    #[test]
    fn a_bundle_is_taken_whole_or_not_at_all() {
        let pong = bundle(&[Packet::Pong { id: 7 }]).concat();
        assert_eq!(pong, [0, 5, 11, 0, 0, 0, 7]);
        assert_eq!(unbundle(&[]), Err(DecodeError::Malformed));
        // A message cut short, one with a byte to spare, and a length running past the end.
        assert_eq!(unbundle(&[0, 5, 11, 0, 0, 7]), Err(DecodeError::Malformed));
        assert_eq!(
            unbundle(&[0, 6, 11, 0, 0, 0, 7, 0]),
            Err(DecodeError::Malformed)
        );
        assert_eq!(
            unbundle(&[pong.as_slice(), &[0, 9, 11]].concat()),
            Err(DecodeError::Malformed)
        );
        // A message of joining in a bundle spoils the bundle, as does an empty one.
        let welcome = Packet::Welcome {
            player: id(1),
            token: token(1),
            features: Features::NONE,
        };
        let mut message = Vec::new();
        welcome.encode_message(&mut message);
        let length = u16::try_from(message.len())
            .unwrap_or_default()
            .to_be_bytes();
        let spoiled = [pong.as_slice(), &length, &message].concat();
        assert_eq!(unbundle(&spoiled), Err(DecodeError::Malformed));
        assert_eq!(
            unbundle(&[pong.as_slice(), &[0, 0]].concat()),
            Err(DecodeError::Malformed)
        );
    }

    #[test]
    fn damaged_bundles_are_refused_or_read_as_sound_ones() {
        let mut noise = Noise(0x2545_F491_4F6C_DD1D);
        for body in bundle(&every_message()) {
            for _ in 0..3000 {
                let mut damaged = body.clone();
                for _ in 0..=noise.next() % 4 {
                    let at = noise.next() % damaged.len();
                    if let Some(byte) = damaged.get_mut(at) {
                        *byte = u8::try_from(noise.next() % 256).unwrap_or_default();
                    }
                }
                if noise.next().is_multiple_of(8) {
                    damaged.truncate(noise.next() % damaged.len());
                }
                if let Ok(read) = unbundle(&damaged) {
                    assert_eq!(unbundle(&bundle(&read).concat()), Ok(read));
                }
            }
        }
    }

    /// Bytes that differ from run to run of the generator, never from run to run of the test.
    struct Noise(u64);

    impl Noise {
        fn next(&mut self) -> usize {
            // xorshift64: enough to scatter changes over a packet.
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            usize::try_from(self.0 >> 16).unwrap_or_default()
        }
    }

    /// What a server or a bridge may be sent by anyone: packets changed at random. Each must
    /// be refused or read as a packet that is itself sound, and none may stop the program.
    #[test]
    fn damaged_packets_are_refused_or_read_as_sound_ones() {
        let mut noise = Noise(0x9E37_79B9_7F4A_7C15);
        for packet in every_packet() {
            let encoded = packet.encode();
            for _ in 0..3000 {
                let mut damaged = encoded.clone();
                for _ in 0..=noise.next() % 4 {
                    let at = noise.next() % damaged.len();
                    if let Some(byte) = damaged.get_mut(at) {
                        *byte = u8::try_from(noise.next() % 256).unwrap_or_default();
                    }
                }
                // Now and then shorter or longer, as well as changed.
                match noise.next() % 8 {
                    0 => damaged.truncate(noise.next() % damaged.len()),
                    1 => damaged.extend(std::iter::repeat_n(0xA5, noise.next() % 64)),
                    _ => {}
                }
                if let Ok(read) = Packet::decode(&damaged) {
                    assert_eq!(Packet::decode(&read.encode()), Ok(read));
                }
            }
        }
    }

    /// A host password the decoder would refuse goes as none, so the name and token with it
    /// still arrive.
    #[test]
    fn an_introduction_with_a_host_password_that_cannot_be_sent_goes_without_it() {
        for password in ["é", "tab\there", &"x".repeat(MAX_HOST_PASSWORD_LENGTH + 1)] {
            let introduce = |host_password: &str| Packet::Introduce {
                name: Name::new("Luigi"),
                outfit: None,
                host_password: host_password.to_owned(),
                returning: Some(token(8)),
            };
            let decoded = Packet::decode(&introduce(password).encode());
            assert_eq!(decoded, Ok(introduce("")), "{password:?}");
        }
        let longest = "x".repeat(MAX_HOST_PASSWORD_LENGTH);
        let introduce = Packet::Introduce {
            name: None,
            outfit: None,
            host_password: longest,
            returning: None,
        };
        assert_eq!(Packet::decode(&introduce.encode()), Ok(introduce));
    }

    #[test]
    fn names_rosters_and_chat_survive_a_round_trip() {
        let packets = [
            Packet::Introduce {
                name: Name::new("Luigi"),
                outfit: Outfit::named("green"),
                host_password: "open sesame".to_owned(),
                returning: Some(token(8)),
            },
            Packet::Introduce {
                name: None,
                outfit: None,
                host_password: String::new(),
                returning: None,
            },
            Packet::Roster(vec![
                roster_entry(0, Role::Host, "Mario"),
                roster_entry(15, Role::Player, "Player 15"),
            ]),
            Packet::Wear(Outfit::of_player(id(9))),
            Packet::Say {
                id: 7,
                text: message("/kick Luigi"),
            },
            Packet::Said(vec![
                ChatLine {
                    id: 1,
                    from: Some(id(3)),
                    text: message("hello there"),
                },
                ChatLine {
                    id: 2,
                    from: None,
                    text: message("Luigi joined"),
                },
            ]),
        ];
        for packet in packets {
            assert_eq!(Packet::decode(&packet.encode()), Ok(packet));
        }
    }

    #[test]
    fn session_size_matches_the_player_limit() {
        assert_eq!(usize::from(super::MAX_PLAYERS), super::SESSION_SIZE);
    }

    #[test]
    fn the_largest_packets_fit_one_datagram() {
        // MAX_PACKET_SIZE sizes receive buffers: the larger of the two packets that can be
        // full, and no other packet may be larger.
        let snapshot = full_snapshot().encode().len();
        let objects = full_object_updates().encode().len();
        assert_eq!(snapshot.max(objects), MAX_PACKET_SIZE);
        assert_eq!(snapshot, super::FULL_SNAPSHOT_SIZE);
        assert_eq!(objects, super::FULL_OBJECT_UPDATES_SIZE);
        assert!(Packet::World(Box::new(world(0))).encode().len() <= MAX_PACKET_SIZE);
        // Under the typical internet MTU minus IP and UDP headers, so it is never fragmented.
        assert!(snapshot.max(objects) <= 1500 - 48);
    }

    #[test]
    fn a_challenge_is_no_larger_than_the_hello_it_answers() {
        let empty = Packet::Hello {
            cookie: 0,
            game: 0,
            handshake: vec![],
        };
        let hello = empty.encode().len();
        let challenge = Packet::Challenge {
            cookie: 1,
            salt: [0; 16],
        };
        assert!(challenge.encode().len() <= hello);
        // The server's other answers to a stranger are no larger either.
        let rejected = Packet::Rejected(RejectReason::WrongPassword);
        assert!(rejected.encode().len() <= hello);
    }

    #[test]
    fn hello_padding_must_be_zeros_and_seals_must_hold_a_tag() {
        let mut hello = Packet::Hello {
            cookie: 1,
            game: 1,
            handshake: vec![2; 3],
        }
        .encode();
        if let Some(last) = hello.last_mut() {
            *last = 1;
        }
        assert_eq!(Packet::decode(&hello), Err(DecodeError::Malformed));

        // Unpadded, it would draw a larger answer than itself to whatever address it names.
        let short = Packet::Hello {
            cookie: 1,
            game: 1,
            handshake: vec![],
        }
        .encode();
        let unpadded = short.get(..super::HEADER_SIZE + 10).unwrap_or_default();
        assert_eq!(Packet::decode(unpadded), Err(DecodeError::Malformed));

        let tagless = Packet::Sealed {
            nonce: 0,
            sealed: vec![0; 15],
        };
        let decoded = Packet::decode(&tagless.encode());
        assert_eq!(decoded, Err(DecodeError::Malformed));
    }

    #[test]
    fn a_hello_names_its_game_after_the_cookie_and_cut_short_is_rejected() {
        let hello = Packet::Hello {
            cookie: 0x0102_0304_0506_0708,
            game: 3,
            handshake: vec![9; 48],
        };
        let encoded = hello.encode();
        assert_eq!(
            encoded.get(..16),
            Some(&b"B3NP\x1F\x01\x01\x02\x03\x04\x05\x06\x07\x08\x03\x30"[..])
        );
        // Longer than the padding reaches, so every byte of it is needed.
        for length in 5..encoded.len() {
            let truncated = encoded.get(..length).unwrap_or_default();
            assert!(Packet::decode(truncated).is_err(), "length {length}");
        }
        assert_eq!(Packet::decode(&encoded), Ok(hello));
    }

    #[test]
    fn the_largest_bundle_sealed_fits_a_datagram_buffer() {
        let sealed = Packet::Sealed {
            nonce: u64::MAX,
            sealed: vec![0; MAX_BUNDLE_SIZE + super::secure::TAG_SIZE],
        };
        assert_eq!(sealed.encode().len(), super::MAX_DATAGRAM_SIZE);
        // And the largest message, sealed by itself.
        let largest = bundle(&[full_snapshot()]).concat();
        assert!(largest.len() <= MAX_BUNDLE_SIZE);
        assert_eq!(largest.len(), 2 + MAX_PACKET_SIZE - 5);
    }

    #[test]
    fn state_layout_matches_the_documented_format() {
        let encoded = Packet::State {
            sequence: 0x0102_0304,
            state: state(9),
        }
        .encode();
        assert_eq!(
            encoded.get(..10),
            Some(&b"B3NP\x1F\x04\x01\x02\x03\x04"[..])
        );
        assert_eq!(encoded.len(), 10 + PLAYER_STATE_SIZE);
    }

    #[test]
    fn a_servers_terms_read_back_with_a_save_of_its_own_or_none() {
        for save in [None, Some(1), Some(0x0102_0304_0506_0708), Some(u64::MAX)] {
            for mods in [0, 1, u8::MAX] {
                let terms = Packet::Terms(Terms { save, mods });
                assert_eq!(Packet::decode(&terms.encode()), Ok(terms));
            }
        }
        // Cut short, they are no packet.
        let whole = Packet::Terms(Terms {
            save: Some(7),
            mods: 2,
        })
        .encode();
        let short = whole.get(..whole.len() - 1).unwrap_or_default();
        assert_eq!(Packet::decode(short), Err(DecodeError::Malformed));
    }

    #[test]
    fn foreign_and_future_packets_are_told_apart() {
        assert_eq!(Packet::decode(b"GET / HTTP/1.1"), Err(DecodeError::NotOurs));
        assert_eq!(Packet::decode(b""), Err(DecodeError::NotOurs));
        assert_eq!(
            Packet::decode(b"B3NP\x63\x01"),
            Err(DecodeError::WrongVersion(99))
        );
    }

    #[test]
    fn every_truncation_and_extension_is_rejected() {
        for packet in [
            Packet::Welcome {
                player: id(1),
                token: token(1),
                features: Features::NONE,
            },
            Packet::Introduce {
                name: Name::new("Luigi"),
                outfit: None,
                host_password: String::new(),
                returning: Some(token(2)),
            },
            Packet::Bye { returning: true },
            Packet::State {
                sequence: 1,
                state: state(1),
            },
            full_snapshot(),
            Packet::World(Box::new(world(1))),
            Packet::Pong { id: 1 },
            Packet::Alive {
                sequence: 1,
                away: false,
            },
            Packet::Hurts(vec![Hurt {
                attacker: id(2),
                kind: HitKind::Punch,
                id: 1,
            }]),
            full_object_updates(),
            // One reason has a byte after it, and the others none.
            Packet::Rejected(RejectReason::Full),
            Packet::Rejected(RejectReason::WrongGame(2)),
        ] {
            let encoded = packet.encode();
            for length in 5..encoded.len() {
                let truncated = encoded.get(..length).unwrap_or_default();
                assert!(Packet::decode(truncated).is_err(), "length {length}");
            }
            let mut extended = encoded.clone();
            extended.push(0);
            assert_eq!(Packet::decode(&extended), Err(DecodeError::Malformed));
        }
    }

    #[test]
    fn out_of_range_values_are_rejected() {
        assert_eq!(
            Packet::decode(b"B3NP\x1F\x02\x10"),
            Err(DecodeError::Malformed)
        );
        assert_eq!(
            Packet::decode(b"B3NP\x1F\x03\x06"),
            Err(DecodeError::Malformed)
        );
        assert_eq!(Packet::decode(b"B3NP\x1F\x63"), Err(DecodeError::Malformed));
        // Hits beyond the per-packet limit, an unknown kind, and a target outside the session.
        let mut nine_hits = b"B3NP\x1F\x0C\x09".to_vec();
        nine_hits.extend(std::iter::repeat_n([1, 1, 0, 1], 9).flatten());
        assert_eq!(Packet::decode(&nine_hits), Err(DecodeError::Malformed));
        assert_eq!(
            Packet::decode(b"B3NP\x1F\x0C\x01\x01\x04\0\x01"),
            Err(DecodeError::Malformed)
        );
        assert_eq!(
            Packet::decode(b"B3NP\x1F\x0D\x01\x10\x01\0\x01"),
            Err(DecodeError::Malformed)
        );
        // A snapshot can never list sixteen others.
        let mut too_many = b"B3NP\x1F\x05\0\0\0\0\xFF\xFF\x10".to_vec();
        too_many.extend(std::iter::repeat_n(0, 16 * (1 + 4 + PLAYER_STATE_SIZE)));
        assert_eq!(Packet::decode(&too_many), Err(DecodeError::Malformed));
        // A state for player 1, who the present mask says is not there.
        let mut absent = b"B3NP\x1F\x05\0\0\0\0\0\x01\x01\x01".to_vec();
        absent.extend(std::iter::repeat_n(0, 4 + PLAYER_STATE_SIZE));
        assert_eq!(Packet::decode(&absent), Err(DecodeError::Malformed));
    }

    #[test]
    fn object_states_must_name_objects_and_fit_the_limit() {
        let objects = |gone_children: &[u16], states: Vec<ObjectState>| {
            // Objects, level 16, area 1, send slot 5, no numbered object gone.
            let mut encoded = b"B3NP\x1F\x12\0\x10\x01\0\0\0\x05".to_vec();
            encoded.extend([0; 32]);
            encoded.push(u8::try_from(gone_children.len()).unwrap_or(0));
            for name in gone_children {
                encoded.extend(name.to_be_bytes());
            }
            encoded.push(u8::try_from(states.len()).unwrap_or(0));
            for state in &states {
                encoded.extend(state);
            }
            Packet::decode(&encoded)
        };
        assert!(objects(&[], vec![object(240)]).is_ok());
        assert_eq!(objects(&[], vec![object(0)]), Err(DecodeError::Malformed));
        assert_eq!(objects(&[], vec![object(241)]), Err(DecodeError::Malformed));
        let too_many = (1..=9).map(object).collect();
        assert_eq!(objects(&[], too_many), Err(DecodeError::Malformed));
        assert_eq!(MAX_OBJECTS_PER_PACKET, 8);
        // A gone child must name one, for a numbered spawner.
        assert!(objects(&[0x8000 | (7 << 7)], vec![]).is_ok());
        assert_eq!(objects(&[7], vec![]), Err(DecodeError::Malformed));
        assert_eq!(objects(&[0x8000], vec![]), Err(DecodeError::Malformed));
    }

    fn coin(name: u16, value: u8) -> Coin {
        Coin {
            level: 9,
            area: 1,
            name,
            value,
            id: 4,
        }
    }

    #[test]
    fn coins_must_be_worth_something_and_name_an_object_if_any() {
        let decode = |coin: Coin| Packet::decode(&Packet::Coins(vec![coin]).encode());
        assert!(decode(coin(0, MAX_COIN_VALUE)).is_ok());
        assert_eq!(decode(coin(0, 0)), Err(DecodeError::Malformed));
        let too_much = coin(0, MAX_COIN_VALUE + 1);
        assert_eq!(decode(too_much), Err(DecodeError::Malformed));
        assert_eq!(decode(coin(241, 1)), Err(DecodeError::Malformed));
        // A player's coin is always worth something. The server's may be worth nothing, as one
        // collected before the receiver came is, but then it must say which coin it is.
        assert_eq!(decode(coin(7, 0)), Err(DecodeError::Malformed));
        let told = |coin: Coin| Packet::decode(&Packet::CoinsCollected(vec![coin]).encode());
        assert!(told(coin(7, 0)).is_ok());
        assert_eq!(told(coin(0, 0)), Err(DecodeError::Malformed));
        let too_many = Packet::Coins(vec![coin(1, 1); 9]).encode();
        // The encoder keeps a packet decodable by sending eight.
        assert!(matches!(Packet::decode(&too_many), Ok(Packet::Coins(coins)) if coins.len() == 8));
    }

    /// A coin whose effect was its collector's alone goes both ways, but only named: it is
    /// only there to be taken away. No other value above the most a coin is worth is one.
    #[test]
    fn an_uncounted_coin_must_name_an_object() {
        let decode = |coin: Coin| Packet::decode(&Packet::Coins(vec![coin]).encode());
        let told = |coin: Coin| Packet::decode(&Packet::CoinsCollected(vec![coin]).encode());
        let uncounted = coin(7, UNCOUNTED_COIN);
        assert_eq!(decode(uncounted), Ok(Packet::Coins(vec![uncounted])));
        assert_eq!(told(uncounted), Ok(Packet::CoinsCollected(vec![uncounted])));
        assert_eq!(decode(coin(0, UNCOUNTED_COIN)), Err(DecodeError::Malformed));
        assert_eq!(told(coin(0, UNCOUNTED_COIN)), Err(DecodeError::Malformed));
        assert_eq!(
            decode(coin(241, UNCOUNTED_COIN)),
            Err(DecodeError::Malformed)
        );
        assert_eq!(
            decode(coin(7, UNCOUNTED_COIN - 1)),
            Err(DecodeError::Malformed)
        );
        assert_eq!(
            told(coin(7, MAX_COIN_VALUE + 1)),
            Err(DecodeError::Malformed)
        );
    }

    #[test]
    fn interactions_must_name_objects_and_fit_the_limit() {
        let one = |object: u16| Interaction {
            level: 9,
            area: 1,
            object,
            status: 0x0000_C001,
            id: 3,
        };
        let packet = Packet::Interactions(vec![one(1), one(240)]);
        assert_eq!(Packet::decode(&packet.encode()), Ok(packet));
        let mut wrong = Packet::Interactions(vec![one(1)]).encode();
        // The object number is after the count, level and area.
        if let Some(object) = wrong.get_mut(10..12) {
            object.copy_from_slice(&241_u16.to_be_bytes());
        }
        assert_eq!(Packet::decode(&wrong), Err(DecodeError::Malformed));
        let mut too_many = b"B3NP\x1F\x14\x09".to_vec();
        too_many.extend(std::iter::repeat_n([0, 9, 1, 0, 1, 0, 0, 0xC0, 1, 0, 0], 9).flatten());
        assert_eq!(Packet::decode(&too_many), Err(DecodeError::Malformed));
    }
}
