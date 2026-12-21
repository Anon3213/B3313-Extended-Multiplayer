//! Wire format between bridges and the session server.
//!
//! Every datagram starts with `MAGIC`, the protocol version and a kind byte. Those of joining
//! (`Hello`, `Challenge`, `Accept`, `Rejected`) are one packet each; every other is `Sealed`,
//! and holds a bundle of messages (`bundle`): each a length, a kind byte and its fields.
//! Decoding checks every length exactly, because packets come from the network.

use std::time::Duration;

pub mod chat;
pub mod commands;
pub mod contract;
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
pub mod settings;
pub mod stars;
pub mod timer;
pub mod world;

mod bundle;
mod packet;
mod reader;
#[cfg(test)]
mod tests;

pub use bundle::{bundle, seal_all, unbundle};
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
pub use packet::{DecodeError, Packet, is_unsealed_kind};
pub use ping::{PING_SHOWN, Ping, Position};
pub use progress::{PROGRESS_SIZE, Progress};
pub use rules::{Rule, Rules};
pub use settings::{GameSettings, Knockback, Setting};
pub use stars::{MAX_STARS_PER_PACKET, Sighting, Star, StarNews};
pub use timer::{Timer, clock};
pub use world::{WORLD_INPUTS_SIZE, WorldInputs};

pub use objects::{MAX_OBJECT_ID, OBJECT_STATE_SIZE, ObjectSet, ObjectState};
use objects::{OBJECT_SET_SIZE, is_child_name, is_object_id, object_id};
use reader::Reader;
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

/// The farthest from the origin a game is given anything, along each axis. Super Mario 64's
/// levels end at 8192 units, and B3313's scaled ones not many times farther, so this is far
/// beyond any level; and it is well within what the game can make a whole number of: on its
/// processor, a float too large for that conversion stops the game.
pub const FARTHEST: f32 = 1.0e6;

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
const KIND_SETTINGS: u8 = 52;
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

/// Reports whether sequence number `sequence` comes after `last`, allowing for wrapping: it is
/// newer if less than half the range ahead. Every sender numbers its sends this way.
#[must_use]
pub fn is_newer_sequence(sequence: u32, last: Option<u32>) -> bool {
    last.is_none_or(|last| (1..u32::MAX / 2).contains(&sequence.wrapping_sub(last)))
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

    /// The player in slot `index` of a list of `MAX_PLAYERS` slots, as the server keeps them.
    #[must_use]
    pub fn from_index(index: usize) -> Option<Self> {
        Self::new(u8::try_from(index).ok()?)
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
    /// Where the game's `struct MpPlayerSlot` keeps `active`, `areaIndex`, `levelNum` and
    /// `pos`, as its header lays them out: the bridge checks these against it as it is compiled.
    pub const ACTIVE_AT: usize = 0;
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

    /// The state of a player playing here, all else in it 0: what a tool or a test that stands
    /// in for a game sends, and `of` reads back.
    #[must_use]
    pub fn state(&self) -> PlayerState {
        // The fields follow one another, as `fields` writes them.
        const _: () = assert!(
            Whereabouts::AREA_AT == Whereabouts::ACTIVE_AT + 1
                && Whereabouts::LEVEL_AT == Whereabouts::AREA_AT + 1
                && Whereabouts::POSITION_AT == Whereabouts::LEVEL_AT + 2
        );
        let fields = [1, self.area]
            .into_iter()
            .chain(self.level.to_be_bytes())
            .chain(self.position.iter().flat_map(|along| along.to_be_bytes()));
        let mut state = [0; PLAYER_STATE_SIZE];
        for (slot, byte) in state.iter_mut().skip(Self::ACTIVE_AT).zip(fields) {
            *slot = byte;
        }
        state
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
