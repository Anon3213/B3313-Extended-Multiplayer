//! What the recompiled game's mods share (`Feature::Mods`): which mods each game runs, what a
//! mod writes to its sync tables and the messages it sends, and what the server sends back, in
//! the one order every game applies it in. The server keeps each shared mod's tables and never
//! runs a mod: a value is only kept and passed on, and a message's payload is never read.
//!
//! A game's own items go in its mod's lane, numbered and sent again until the server says it has
//! taken them (`ModTaken`), so none accepted is lost. The server's go as what changed since the
//! number a game says it has applied (`ModApplied`): a game that missed some is sent the newest
//! value of each field once, and a joiner, which has applied nothing, the tables whole.

#[cfg(test)]
pub(crate) mod tests;
mod wire;

use crate::PlayerId;
pub use wire::{fields_that_fit, ins_that_fit, outs_that_fit};

/// The most bytes of a mod's name: its folder's or file's.
pub const MOD_NAME_MOST: usize = 64;
/// The most mods a game says it runs.
pub const MODS_MOST: usize = 32;
/// The most mods one `ModsRun` names: a game running more says them in several.
pub const MODS_PER_MESSAGE: usize = 8;
/// The most keys from a mod's table to a field, the field's own last.
pub const PATH_MOST: usize = 8;
/// The most bytes of a key that is text.
pub const KEY_MOST: usize = 64;
/// The most bytes of a value that is text, as sm64coopdx takes.
pub const TEXT_MOST: usize = 256;
/// The most bytes of a message's payload, which only the mod reads.
pub const PAYLOAD_MOST: usize = 1024;
/// The most bytes of items one message carries past its first, which goes however large it is.
pub const ITEMS_BYTES_MOST: usize = 1024;
/// The most items one message carries: its count is a byte.
const ITEMS_MOST: usize = 255;

const KIND_MODS_RUN: u8 = 39;
const KIND_MODS_SHARED: u8 = 40;
const KIND_MOD_OUT: u8 = 41;
const KIND_MOD_TAKEN: u8 = 42;
const KIND_MOD_IN: u8 = 43;
const KIND_MOD_APPLIED: u8 = 44;
const KIND_MOD_CAST: u8 = 45;
const KIND_MARIO_OUT: u8 = 46;
const KIND_MARIOS: u8 = 47;
/// The kinds of the messages of this module, which `Packet` hands to `ModMessage`.
pub(crate) const KINDS: std::ops::RangeInclusive<u8> = KIND_MODS_RUN..=KIND_MARIOS;

/// The bytes of what a game tells the others of its Mario beyond the state every game sends:
/// his action, velocity and the like, which mods read of other players. Only the games read
/// them; the server passes them on as they came.
pub const MARIO_BYTES: usize = 48;
/// A game's Mario, as `MARIO_BYTES` carry him.
pub type Mario = [u8; MARIO_BYTES];
/// The most other players' Marios one `Marios` carries: every other player of a session.
pub const MARIOS_MOST: usize = crate::SESSION_SIZE - 1;

/// In place of a player number: the global table, or no player.
const NOBODY: u8 = u8::MAX;

/// This module's part of the link's contract (`crate::contract`).
pub(crate) fn contract() -> crate::contract::Part {
    use crate::contract::Number::{Byte, Size};
    let mut part = vec![
        ("MOD_NAME_MOST", Size(MOD_NAME_MOST)),
        ("MODS_MOST", Size(MODS_MOST)),
        ("MODS_PER_MESSAGE", Size(MODS_PER_MESSAGE)),
        ("PATH_MOST", Size(PATH_MOST)),
        ("KEY_MOST", Size(KEY_MOST)),
        ("TEXT_MOST", Size(TEXT_MOST)),
        ("ITEMS_BYTES_MOST", Size(ITEMS_BYTES_MOST)),
        ("ITEMS_MOST", Size(ITEMS_MOST)),
        ("PAYLOAD_MOST", Size(PAYLOAD_MOST)),
        ("KIND_MODS_RUN", Byte(KIND_MODS_RUN)),
        ("KIND_MODS_SHARED", Byte(KIND_MODS_SHARED)),
        ("KIND_MOD_OUT", Byte(KIND_MOD_OUT)),
        ("KIND_MOD_TAKEN", Byte(KIND_MOD_TAKEN)),
        ("KIND_MOD_IN", Byte(KIND_MOD_IN)),
        ("KIND_MOD_APPLIED", Byte(KIND_MOD_APPLIED)),
        ("KIND_MOD_CAST", Byte(KIND_MOD_CAST)),
        ("KIND_MARIO_OUT", Byte(KIND_MARIO_OUT)),
        ("KIND_MARIOS", Byte(KIND_MARIOS)),
        ("MARIO_BYTES", Size(MARIO_BYTES)),
        ("MARIOS_MOST", Size(MARIOS_MOST)),
        ("NOBODY", Byte(NOBODY)),
    ];
    part.extend(wire::contract());
    part
}

/// A mod as a game runs it: its name, and the SHA-256 of its files in the order they load. Games
/// share a mod's data only if they run it by the same hash.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ModId {
    pub name: String,
    pub hash: [u8; 32],
}

/// One of a mod's sync tables: the global one, or the one it keeps for a player, by their
/// number in the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Table {
    Global,
    Player(PlayerId),
}

/// A key of a sync table, as Lua holds it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Key {
    Integer(i64),
    /// Bytes, as a Lua string is, up to `KEY_MOST`.
    Text(Vec<u8>),
}

/// A field's value, as Lua holds it: nil, a boolean, an integer, a float, a string of up to
/// `TEXT_MOST` bytes, or a new empty table, which is a sync table in turn.
#[derive(Clone, Debug)]
pub enum Value {
    Nil,
    Boolean(bool),
    Integer(i64),
    Float(f64),
    Text(Vec<u8>),
    Table,
}

/// Values are the same when they travel as the same bytes: a float by its bits, so a NaN is
/// itself and 0.0 is not -0.0, as a game that sent either must be shown it back.
impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Nil, Self::Nil) | (Self::Table, Self::Table) => true,
            (Self::Boolean(a), Self::Boolean(b)) => a == b,
            (Self::Integer(a), Self::Integer(b)) => a == b,
            (Self::Float(a), Self::Float(b)) => a.to_bits() == b.to_bits(),
            (Self::Text(a), Self::Text(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for Value {}

/// A field of a mod's tables and its value: in `table`, through the nested tables `path` names,
/// the last key being the field's own. A value written replaces whatever was under the field.
/// With no keys it is the table itself, and only ever `Value::Table`: the table emptied, as the
/// server writes it before a seed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub table: Table,
    pub path: Vec<Key>,
    pub value: Value,
}

/// What a game's mod sends in its lane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    /// Fields the mod wrote in a frame, each once with its newest value.
    Writes(Vec<Field>),
    /// A table whole, in place of what it held: the game's own player's, as the game joins the
    /// mod, or the global table, once the server asked for it (`In::Seed`). The fields are all
    /// of that table.
    Seed { table: Table, fields: Vec<Field> },
    /// A message to every other game running the mod, or to one player's.
    Message {
        to: Option<PlayerId>,
        payload: Vec<u8>,
    },
}

/// What the server sends a game of a mod, each numbered in the mod's one order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum In {
    Field(Field),
    /// A player's game now shares the mod: their table came before this.
    Joined(PlayerId),
    /// A player's game no longer does, and their table is gone.
    Left(PlayerId),
    /// The game that is `network_is_server()` for the mod is this player's.
    Authority(PlayerId),
    /// This game is the mod's authority and its global table has never been given: it is
    /// asked for, as it stands, with the game's own player's table.
    Seed,
    /// A message from a player's game.
    Message {
        from: PlayerId,
        payload: Vec<u8>,
    },
}

/// A game's share in a mod: the session's number for the mod, and the round of the game's
/// membership, which is another each time the game joins it, so that what was sent in an
/// earlier one is never taken in this.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Share {
    pub number: u8,
    pub round: u8,
}

/// The messages of `Feature::Mods`. A mod is named by the number the session gave it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModMessage {
    /// The mods a game runs, `first` and on of the `total` it says, in its list numbered `list`
    /// (each change of the list takes the next number). Sent until the server's `ModsShared`
    /// answers that list.
    ModsRun {
        list: u16,
        first: u8,
        total: u8,
        mods: Vec<ModId>,
    },
    /// The game's share in each mod of the list numbered `list`, in its order; none for a mod
    /// the session does not share. Sent again whenever a share changes.
    ModsShared {
        list: u16,
        shares: Vec<Option<Share>>,
    },
    /// Items of a game's lane for a mod in its share's `round`, numbered from 1 in each round,
    /// the oldest not taken first.
    ModOut {
        number: u8,
        round: u8,
        items: Vec<(u32, Out)>,
    },
    /// The server took every item of the round's lane up to `out`, and the mod was then at
    /// number `at`: once the game has applied that far, what it wrote is in what it was sent.
    ModTaken {
        number: u8,
        round: u8,
        out: u32,
        at: u32,
    },
    /// What changed in the mod after number `from` and up to `to`, in the mod's order, for a
    /// game in its share's `round`. The server's items are numbered with gaps, as only the
    /// newest value of a field is kept: a game that has applied the mod as far as `from` or
    /// further, and not as far as `to`, applies the items numbered past where it is, and is
    /// then at `to`; any other game passes it over. A round starts from 0.
    ModIn {
        number: u8,
        round: u8,
        from: u32,
        to: u32,
        items: Vec<(u32, In)>,
    },
    /// The game in the round has applied the mod as far as number `applied`. Said after every
    /// `ModIn` of its round, one passed over too: the server sends again from what it was last
    /// told until told more, and a game that answered only what it applied would never be
    /// heard again once its answer to the last change was lost.
    ModApplied { number: u8, round: u8, applied: u32 },
    /// A message sent once, which may be lost: to the server, `peer` is whom it is for (none
    /// for every other game running the mod); from it, whose game sent it.
    ModCast {
        number: u8,
        peer: Option<PlayerId>,
        payload: Vec<u8>,
    },
    /// The game's Mario now, sent about ten times a second while it is in a shared mod, and
    /// lost as it may be: the next one says it again.
    MarioOut(Mario),
    /// The newest Marios of the players the game sees and has not been sent since, each with
    /// whose he is, at most `MARIOS_MOST`.
    Marios(Vec<(PlayerId, Mario)>),
}

// The largest message by itself fits a bundle, so every one can be sent.
const _: () = assert!(LARGEST_MESSAGE + 2 <= crate::MAX_BUNDLE_SIZE);
const fn larger(a: usize, b: usize) -> usize {
    if a > b { a } else { b }
}
/// The largest field's bytes: its table, its count of keys and the keys, and a text value.
const LARGEST_FIELD: usize = 1 + 1 + PATH_MOST * (2 + KEY_MOST) + 3 + TEXT_MOST;
/// The most bytes of fields an item holds: one however large, or more within the room.
const LARGEST_FIELDS: usize = larger(LARGEST_FIELD, ITEMS_BYTES_MOST);
/// The largest item, its number first: a field of the server's; a game's writes or seed, with
/// its table and count; or a message with its peer and length.
const LARGEST_ITEM: usize =
    4 + 1 + larger(larger(LARGEST_FIELD, 2 + LARGEST_FIELDS), 3 + PAYLOAD_MOST);
/// The largest message: a kind, a mod's number and round, a `ModIn`'s two numbers, a count of
/// items and the items, of which the first may be past the room.
const LARGEST_MESSAGE: usize = 12 + larger(LARGEST_ITEM, ITEMS_BYTES_MOST);
const _: () = assert!(4 + MODS_PER_MESSAGE * (2 + MOD_NAME_MOST + 32) <= LARGEST_MESSAGE);
const _: () = assert!(2 + MARIOS_MOST * (1 + MARIO_BYTES) <= LARGEST_MESSAGE);
