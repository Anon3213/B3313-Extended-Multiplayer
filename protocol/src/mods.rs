//! What the recompiled game's mods share (`Feature::Mods`): which mods each game runs, what a
//! mod writes to its sync tables and the messages it sends, and what the server sends back, in
//! the one order every game applies it in. The server keeps each shared mod's tables and never
//! runs a mod: a value is only kept and passed on, and a message's payload is never read.
//!
//! A game's own items go in its mod's lane, numbered and sent again until the server says it has
//! taken them (`ModTaken`), so none accepted is lost. The server's go as what changed since the
//! number a game says it has applied (`ModApplied`): a game that missed some is sent the newest
//! value of each field once, and a joiner, which has applied nothing, the tables whole.

use crate::{DecodeError, PlayerId, Reader};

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
pub const MARIOS_MOST: usize = 15;

/// In place of a player number: the global table, or no player.
const NOBODY: u8 = u8::MAX;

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

impl ModMessage {
    /// The message as a link between a bridge and its game carries it: its kind and fields, as
    /// a bundle does.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.encode(&mut out);
        out
    }

    /// Reads a message as `to_bytes` wrote it, accepting it only if every byte is accounted
    /// for.
    ///
    /// # Errors
    /// Fails for anything else, a message of another kind than the mods' among it.
    pub fn from_bytes(data: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader(data);
        let kind = reader.byte()?;
        if !KINDS.contains(&kind) {
            return Err(DecodeError::Malformed);
        }
        let message = Self::decode(kind, &mut reader)?;
        if reader.rest().is_empty() {
            Ok(message)
        } else {
            Err(DecodeError::Malformed)
        }
    }

    /// Writes the message, its kind first. Of a list of items, those past `ITEMS_BYTES_MOST`
    /// are left out: a sender sends only what `items_that_fit` says fits.
    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::ModsRun {
                list,
                first,
                total,
                mods,
            } => {
                let mods = mods.get(..MODS_PER_MESSAGE).unwrap_or(mods);
                out.push(KIND_MODS_RUN);
                out.extend_from_slice(&list.to_be_bytes());
                out.extend_from_slice(&[*first, *total, count_byte(mods.len())]);
                for id in mods {
                    put_text(out, cut(id.name.as_bytes(), MOD_NAME_MOST));
                    out.extend_from_slice(&id.hash);
                }
            }
            Self::ModsShared { list, shares } => {
                let shares = shares.get(..MODS_MOST).unwrap_or(shares);
                out.push(KIND_MODS_SHARED);
                out.extend_from_slice(&list.to_be_bytes());
                out.push(count_byte(shares.len()));
                for share in shares {
                    match share {
                        Some(Share { number, round }) => out.extend_from_slice(&[*number, *round]),
                        None => out.extend_from_slice(&[NOBODY, 0]),
                    }
                }
            }
            Self::ModOut {
                number,
                round,
                items,
            } => {
                out.extend_from_slice(&[KIND_MOD_OUT, *number, *round]);
                put_items(out, items, put_out);
            }
            Self::ModTaken {
                number,
                round,
                out: taken,
                at,
            } => {
                out.extend_from_slice(&[KIND_MOD_TAKEN, *number, *round]);
                out.extend_from_slice(&taken.to_be_bytes());
                out.extend_from_slice(&at.to_be_bytes());
            }
            Self::ModIn {
                number,
                round,
                from,
                to,
                items,
            } => {
                out.extend_from_slice(&[KIND_MOD_IN, *number, *round]);
                out.extend_from_slice(&from.to_be_bytes());
                out.extend_from_slice(&to.to_be_bytes());
                put_items(out, items, put_in);
            }
            Self::ModApplied {
                number,
                round,
                applied,
            } => {
                out.extend_from_slice(&[KIND_MOD_APPLIED, *number, *round]);
                out.extend_from_slice(&applied.to_be_bytes());
            }
            Self::ModCast {
                number,
                peer,
                payload,
            } => {
                out.extend_from_slice(&[KIND_MOD_CAST, *number, player_byte(*peer)]);
                put_payload(out, payload);
            }
            Self::MarioOut(mario) => {
                out.push(KIND_MARIO_OUT);
                out.extend_from_slice(mario);
            }
            Self::Marios(marios) => {
                let marios = marios.get(..MARIOS_MOST).unwrap_or(marios);
                out.extend_from_slice(&[KIND_MARIOS, count_byte(marios.len())]);
                for (player, mario) in marios {
                    out.push(player.get());
                    out.extend_from_slice(mario);
                }
            }
        }
    }

    /// Reads a message of kind `kind`, one of `KINDS`, from what follows it.
    pub(crate) fn decode(kind: u8, reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match kind {
            KIND_MODS_RUN => {
                let list = u16::from_be_bytes(reader.array()?);
                let first = reader.byte()?;
                let total = reader.byte()?;
                let count = usize::from(reader.byte()?);
                let fits = usize::from(first) + count <= usize::from(total);
                if count > MODS_PER_MESSAGE || usize::from(total) > MODS_MOST || !fits {
                    return Err(DecodeError::Malformed);
                }
                let mods = (0..count)
                    .map(|_| read_mod_id(reader))
                    .collect::<Result<_, _>>()?;
                Self::ModsRun {
                    list,
                    first,
                    total,
                    mods,
                }
            }
            KIND_MODS_SHARED => {
                let list = u16::from_be_bytes(reader.array()?);
                let count = usize::from(reader.byte()?);
                if count > MODS_MOST {
                    return Err(DecodeError::Malformed);
                }
                let shares = (0..count)
                    .map(|_| {
                        let [number, round] = reader.array()?;
                        Ok((number != NOBODY).then_some(Share { number, round }))
                    })
                    .collect::<Result<_, _>>()?;
                Self::ModsShared { list, shares }
            }
            KIND_MOD_OUT => Self::ModOut {
                number: reader.byte()?,
                round: reader.byte()?,
                items: read_items(reader, 1, read_out)?,
            },
            KIND_MOD_TAKEN => Self::ModTaken {
                number: reader.byte()?,
                round: reader.byte()?,
                out: u32::from_be_bytes(reader.array()?),
                at: u32::from_be_bytes(reader.array()?),
            },
            KIND_MOD_IN => {
                let number = reader.byte()?;
                let round = reader.byte()?;
                let from = u32::from_be_bytes(reader.array()?);
                let to = u32::from_be_bytes(reader.array()?);
                // A message that moves no game on, or with items outside what it covers, is
                // never sent. One may have no items: what changed was for other games alone.
                if from >= to {
                    return Err(DecodeError::Malformed);
                }
                let items = read_items(reader, 0, read_in)?;
                if !items.iter().all(|(id, _)| (from + 1..=to).contains(id)) {
                    return Err(DecodeError::Malformed);
                }
                Self::ModIn {
                    number,
                    round,
                    from,
                    to,
                    items,
                }
            }
            KIND_MOD_APPLIED => Self::ModApplied {
                number: reader.byte()?,
                round: reader.byte()?,
                applied: u32::from_be_bytes(reader.array()?),
            },
            KIND_MOD_CAST => Self::ModCast {
                number: reader.byte()?,
                peer: read_peer(reader)?,
                payload: read_payload(reader)?,
            },
            KIND_MARIO_OUT => Self::MarioOut(reader.array()?),
            KIND_MARIOS => {
                let count = usize::from(reader.byte()?);
                if count > MARIOS_MOST {
                    return Err(DecodeError::Malformed);
                }
                let mut marios = Vec::with_capacity(count);
                for _ in 0..count {
                    let player = read_peer(reader)?.ok_or(DecodeError::Malformed)?;
                    marios.push((player, reader.array()?));
                }
                Self::Marios(marios)
            }
            _ => return Err(DecodeError::Malformed),
        })
    }
}

/// How many of `items`, from the first, one message carries: the first however large, and then
/// those that keep the message's items within `ITEMS_BYTES_MOST` and `ITEMS_MOST`.
#[must_use]
pub fn outs_that_fit(items: &[(u32, Out)]) -> usize {
    that_fit(items, put_out)
}

/// As `outs_that_fit`, for the server's items.
#[must_use]
pub fn ins_that_fit(items: &[(u32, In)]) -> usize {
    that_fit(items, put_in)
}

fn that_fit<T>(items: &[(u32, T)], put: fn(&mut Vec<u8>, &T)) -> usize {
    let mut scratch = Vec::new();
    let mut fitting = 0;
    for (id, item) in items.iter().take(ITEMS_MOST) {
        scratch.extend_from_slice(&id.to_be_bytes());
        put(&mut scratch, item);
        if fitting > 0 && scratch.len() > ITEMS_BYTES_MOST {
            break;
        }
        fitting += 1;
    }
    fitting
}

/// A count that fits its byte, as every caller's does.
fn count_byte(count: usize) -> u8 {
    u8::try_from(count).unwrap_or(u8::MAX)
}

fn player_byte(player: Option<PlayerId>) -> u8 {
    player.map_or(NOBODY, PlayerId::get)
}

/// The first `most` bytes of `bytes`.
fn cut(bytes: &[u8], most: usize) -> &[u8] {
    bytes.get(..most).unwrap_or(bytes)
}

/// A length byte and the bytes, which every caller keeps under 256.
fn put_text(out: &mut Vec<u8>, text: &[u8]) {
    let text = cut(text, u8::MAX.into());
    out.push(count_byte(text.len()));
    out.extend_from_slice(text);
}

/// Two bytes of length and the payload, up to `PAYLOAD_MOST`.
fn put_payload(out: &mut Vec<u8>, payload: &[u8]) {
    let payload = cut(payload, PAYLOAD_MOST);
    let length = u16::try_from(payload.len()).unwrap_or(0);
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(payload);
}

/// A count of the items that fit, then each, its number first.
fn put_items<T>(out: &mut Vec<u8>, items: &[(u32, T)], put: fn(&mut Vec<u8>, &T)) {
    let items = items.get(..that_fit(items, put)).unwrap_or(items);
    out.push(count_byte(items.len()));
    for (id, item) in items {
        out.extend_from_slice(&id.to_be_bytes());
        put(out, item);
    }
}

const TABLE_KEY_INTEGER: u8 = 0;
const TABLE_KEY_TEXT: u8 = 1;

const VALUE_NIL: u8 = 0;
const VALUE_FALSE: u8 = 1;
const VALUE_TRUE: u8 = 2;
const VALUE_INTEGER: u8 = 3;
const VALUE_FLOAT: u8 = 4;
const VALUE_TEXT: u8 = 5;
const VALUE_TABLE: u8 = 6;

const fn table_byte(table: Table) -> u8 {
    match table {
        Table::Global => NOBODY,
        Table::Player(player) => player.get(),
    }
}

fn read_table(reader: &mut Reader<'_>) -> Result<Table, DecodeError> {
    Ok(match read_peer(reader)? {
        None => Table::Global,
        Some(player) => Table::Player(player),
    })
}

fn put_field(out: &mut Vec<u8>, field: &Field) {
    out.push(table_byte(field.table));
    let path = field.path.get(..PATH_MOST).unwrap_or(&field.path);
    out.push(count_byte(path.len()));
    for key in path {
        match key {
            Key::Integer(integer) => {
                out.push(TABLE_KEY_INTEGER);
                out.extend_from_slice(&integer.to_be_bytes());
            }
            Key::Text(text) => {
                out.push(TABLE_KEY_TEXT);
                put_text(out, cut(text, KEY_MOST));
            }
        }
    }
    match &field.value {
        Value::Nil => out.push(VALUE_NIL),
        Value::Boolean(false) => out.push(VALUE_FALSE),
        Value::Boolean(true) => out.push(VALUE_TRUE),
        Value::Integer(integer) => {
            out.push(VALUE_INTEGER);
            out.extend_from_slice(&integer.to_be_bytes());
        }
        Value::Float(float) => {
            out.push(VALUE_FLOAT);
            out.extend_from_slice(&float.to_bits().to_be_bytes());
        }
        Value::Text(text) => {
            out.push(VALUE_TEXT);
            let text = cut(text, TEXT_MOST);
            let length = u16::try_from(text.len()).unwrap_or(0);
            out.extend_from_slice(&length.to_be_bytes());
            out.extend_from_slice(text);
        }
        Value::Table => out.push(VALUE_TABLE),
    }
}

const OUT_WRITES: u8 = 0;
const OUT_SEED: u8 = 1;
const OUT_MESSAGE: u8 = 2;

/// How many of `fields`, from the first, one item of a lane carries: the first however large,
/// and then those that keep its fields within `ITEMS_BYTES_MOST`. A game sends the rest in the
/// items after it.
#[must_use]
pub fn fields_that_fit(fields: &[Field]) -> usize {
    let mut scratch = Vec::new();
    let mut fitting = 0;
    for field in fields.iter().take(ITEMS_MOST) {
        put_field(&mut scratch, field);
        if fitting > 0 && scratch.len() > ITEMS_BYTES_MOST {
            break;
        }
        fitting += 1;
    }
    fitting
}

fn put_fields(out: &mut Vec<u8>, fields: &[Field]) {
    let fields = fields.get(..fields_that_fit(fields)).unwrap_or(fields);
    out.push(count_byte(fields.len()));
    for field in fields {
        put_field(out, field);
    }
}

fn put_out(out: &mut Vec<u8>, item: &Out) {
    match item {
        Out::Writes(fields) => {
            out.push(OUT_WRITES);
            put_fields(out, fields);
        }
        Out::Seed { table, fields } => {
            out.extend_from_slice(&[OUT_SEED, table_byte(*table)]);
            put_fields(out, fields);
        }
        Out::Message { to, payload } => {
            out.extend_from_slice(&[OUT_MESSAGE, player_byte(*to)]);
            put_payload(out, payload);
        }
    }
}

const IN_FIELD: u8 = 0;
const IN_JOINED: u8 = 1;
const IN_LEFT: u8 = 2;
const IN_AUTHORITY: u8 = 3;
const IN_SEED: u8 = 4;
const IN_MESSAGE: u8 = 5;

fn put_in(out: &mut Vec<u8>, item: &In) {
    match item {
        In::Field(field) => {
            out.push(IN_FIELD);
            put_field(out, field);
        }
        In::Joined(player) => out.extend_from_slice(&[IN_JOINED, player.get()]),
        In::Left(player) => out.extend_from_slice(&[IN_LEFT, player.get()]),
        In::Authority(player) => out.extend_from_slice(&[IN_AUTHORITY, player.get()]),
        In::Seed => out.push(IN_SEED),
        In::Message { from, payload } => {
            out.extend_from_slice(&[IN_MESSAGE, from.get()]);
            put_payload(out, payload);
        }
    }
}

fn read_mod_id(reader: &mut Reader<'_>) -> Result<ModId, DecodeError> {
    let name = reader.text()?;
    if name.is_empty() || name.len() > MOD_NAME_MOST {
        return Err(DecodeError::Malformed);
    }
    let name = std::str::from_utf8(name).map_err(|_| DecodeError::Malformed)?;
    Ok(ModId {
        name: name.to_owned(),
        hash: reader.array()?,
    })
}

/// A player's number, or `NOBODY` for none.
fn read_peer(reader: &mut Reader<'_>) -> Result<Option<PlayerId>, DecodeError> {
    match reader.byte()? {
        NOBODY => Ok(None),
        number => PlayerId::new(number)
            .map(Some)
            .ok_or(DecodeError::Malformed),
    }
}

fn read_payload(reader: &mut Reader<'_>) -> Result<Vec<u8>, DecodeError> {
    let length = usize::from(u16::from_be_bytes(reader.array()?));
    if length > PAYLOAD_MOST {
        return Err(DecodeError::Malformed);
    }
    Ok(reader.bytes(length)?.to_vec())
}

/// A count of `least` items or more, then each, its number first.
fn read_items<T>(
    reader: &mut Reader<'_>,
    least: usize,
    read: fn(&mut Reader<'_>) -> Result<T, DecodeError>,
) -> Result<Vec<(u32, T)>, DecodeError> {
    let count = usize::from(reader.byte()?);
    if count < least {
        return Err(DecodeError::Malformed);
    }
    (0..count)
        .map(|_| Ok((u32::from_be_bytes(reader.array()?), read(reader)?)))
        .collect()
}

/// A count of `least` fields or more, then each.
fn read_fields(reader: &mut Reader<'_>, least: usize) -> Result<Vec<Field>, DecodeError> {
    let count = usize::from(reader.byte()?);
    if count < least {
        return Err(DecodeError::Malformed);
    }
    (0..count).map(|_| read_field(reader)).collect()
}

fn read_field(reader: &mut Reader<'_>) -> Result<Field, DecodeError> {
    let table = read_table(reader)?;
    let keys = usize::from(reader.byte()?);
    if keys > PATH_MOST {
        return Err(DecodeError::Malformed);
    }
    let path: Vec<Key> = (0..keys)
        .map(|_| match reader.byte()? {
            TABLE_KEY_INTEGER => Ok(Key::Integer(i64::from_be_bytes(reader.array()?))),
            TABLE_KEY_TEXT => {
                let text = reader.text()?;
                if text.len() > KEY_MOST {
                    return Err(DecodeError::Malformed);
                }
                Ok(Key::Text(text.to_vec()))
            }
            _ => Err(DecodeError::Malformed),
        })
        .collect::<Result<_, _>>()?;
    let value = match reader.byte()? {
        VALUE_NIL => Value::Nil,
        VALUE_FALSE => Value::Boolean(false),
        VALUE_TRUE => Value::Boolean(true),
        VALUE_INTEGER => Value::Integer(i64::from_be_bytes(reader.array()?)),
        VALUE_FLOAT => Value::Float(f64::from_bits(u64::from_be_bytes(reader.array()?))),
        VALUE_TEXT => {
            let length = usize::from(u16::from_be_bytes(reader.array()?));
            if length > TEXT_MOST {
                return Err(DecodeError::Malformed);
            }
            Value::Text(reader.bytes(length)?.to_vec())
        }
        VALUE_TABLE => Value::Table,
        _ => return Err(DecodeError::Malformed),
    };
    if path.is_empty() && value != Value::Table {
        return Err(DecodeError::Malformed);
    }
    Ok(Field { table, path, value })
}

fn read_out(reader: &mut Reader<'_>) -> Result<Out, DecodeError> {
    match reader.byte()? {
        // Writes are never empty; a seed may be, as a table may be as the game joins.
        OUT_WRITES => Ok(Out::Writes(read_fields(reader, 1)?)),
        OUT_SEED => {
            let table = read_table(reader)?;
            let fields = read_fields(reader, 0)?;
            if fields.iter().any(|field| field.table != table) {
                return Err(DecodeError::Malformed);
            }
            Ok(Out::Seed { table, fields })
        }
        OUT_MESSAGE => Ok(Out::Message {
            to: read_peer(reader)?,
            payload: read_payload(reader)?,
        }),
        _ => Err(DecodeError::Malformed),
    }
}

fn read_in(reader: &mut Reader<'_>) -> Result<In, DecodeError> {
    Ok(match reader.byte()? {
        IN_FIELD => In::Field(read_field(reader)?),
        IN_JOINED => In::Joined(reader.player()?),
        IN_LEFT => In::Left(reader.player()?),
        IN_AUTHORITY => In::Authority(reader.player()?),
        IN_SEED => In::Seed,
        IN_MESSAGE => In::Message {
            from: reader.player()?,
            payload: read_payload(reader)?,
        },
        _ => return Err(DecodeError::Malformed),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{
        Field, ITEMS_BYTES_MOST, In, Key, MARIO_BYTES, MARIOS_MOST, ModId, ModMessage, NOBODY, Out,
        PATH_MOST, PAYLOAD_MOST, Share, TEXT_MOST, Table, Value, fields_that_fit, ins_that_fit,
        outs_that_fit,
    };
    use crate::{DecodeError, Packet, PlayerId, bundle, unbundle};

    fn player(number: u8) -> Option<PlayerId> {
        PlayerId::new(number)
    }

    /// The server's items to a game, from the start of its round.
    fn mod_in(items: Vec<(u32, In)>) -> ModMessage {
        ModMessage::ModIn {
            number: 0,
            round: 1,
            from: 0,
            to: 100,
            items,
        }
    }

    fn field(table: Table, key: &str, value: Value) -> Field {
        Field {
            table,
            path: vec![Key::Text(key.as_bytes().to_vec())],
            value,
        }
    }

    fn round_trip(message: ModMessage) -> Result<ModMessage, DecodeError> {
        match Packet::decode(&Packet::Mods(message).encode())? {
            Packet::Mods(message) => Ok(message),
            _ => Err(DecodeError::Malformed),
        }
    }

    /// Each kind of item the server sends.
    fn every_in(one: PlayerId, two: PlayerId) -> Vec<(u32, In)> {
        let nested = Field {
            table: Table::Player(two),
            path: vec![Key::Text(b"round".to_vec()), Key::Integer(-3)],
            value: Value::Text(b"\xFFany bytes".to_vec()),
        };
        let emptied = Field {
            table: Table::Global,
            path: Vec::new(),
            value: Value::Table,
        };
        vec![
            (1, In::Field(emptied)),
            (1, In::Field(nested)),
            (
                2,
                In::Field(field(Table::Global, "n", Value::Integer(i64::MIN))),
            ),
            (3, In::Joined(two)),
            (4, In::Left(one)),
            (6, In::Authority(two)),
            (7, In::Seed),
            (
                8,
                In::Message {
                    from: one,
                    payload: vec![0; 5],
                },
            ),
        ]
    }

    /// Each kind of item a game sends.
    fn every_out(one: PlayerId, two: PlayerId) -> Vec<(u32, Out)> {
        vec![
            (
                40,
                Out::Seed {
                    table: Table::Global,
                    fields: vec![
                        field(Table::Global, "time", Value::Float(0.5)),
                        field(Table::Global, "on", Value::Boolean(true)),
                    ],
                },
            ),
            (
                41,
                Out::Writes(vec![
                    field(Table::Player(one), "seeking", Value::Boolean(false)),
                    field(Table::Global, "gone", Value::Nil),
                    field(Table::Global, "round", Value::Table),
                ]),
            ),
            (
                42,
                Out::Message {
                    to: Some(two),
                    payload: b"tag".to_vec(),
                },
            ),
            (
                43,
                Out::Message {
                    to: None,
                    payload: Vec::new(),
                },
            ),
            (
                44,
                Out::Seed {
                    table: Table::Player(two),
                    fields: Vec::new(),
                },
            ),
        ]
    }

    /// Every message of a game's and of the server's, each kind of item and value among them.
    pub(crate) fn every_mod_message() -> Vec<ModMessage> {
        let (Some(one), Some(two)) = (player(1), player(2)) else {
            return Vec::new();
        };
        vec![
            ModMessage::ModsRun {
                list: 7,
                first: 0,
                total: 2,
                mods: vec![ModId {
                    name: "Hide and Seek".to_owned(),
                    hash: [9; 32],
                }],
            },
            ModMessage::ModsShared {
                list: 7,
                shares: vec![
                    Some(Share {
                        number: 0,
                        round: 255,
                    }),
                    None,
                ],
            },
            ModMessage::ModOut {
                number: 3,
                round: 2,
                items: every_out(one, two),
            },
            ModMessage::ModTaken {
                number: 3,
                round: 2,
                out: 42,
                at: 100,
            },
            ModMessage::ModIn {
                number: 3,
                round: 2,
                from: 0,
                to: 9,
                items: every_in(one, two),
            },
            ModMessage::ModIn {
                number: 3,
                round: 2,
                from: 9,
                to: 12,
                items: Vec::new(),
            },
            ModMessage::ModApplied {
                number: 3,
                round: 2,
                applied: 8,
            },
            ModMessage::ModCast {
                number: 3,
                peer: None,
                payload: b"boo".to_vec(),
            },
            ModMessage::ModCast {
                number: 0,
                peer: Some(one),
                payload: vec![1; PAYLOAD_MOST],
            },
            ModMessage::MarioOut([7; MARIO_BYTES]),
            ModMessage::Marios(Vec::new()),
            ModMessage::Marios(
                (1..=u8::try_from(MARIOS_MOST).unwrap_or(u8::MAX))
                    .filter_map(PlayerId::new)
                    .map(|player| (player, [player.get(); MARIO_BYTES]))
                    .collect(),
            ),
        ]
    }

    #[test]
    fn every_message_reads_back_as_written() {
        let messages = every_mod_message();
        assert_eq!(messages.len(), 12);
        for message in messages {
            assert_eq!(round_trip(message.clone()), Ok(message.clone()));
            // As a link to a game carries it, whole and nothing more.
            let bytes = message.to_bytes();
            assert_eq!(ModMessage::from_bytes(&bytes), Ok(message));
            let mut longer = bytes.clone();
            longer.push(0);
            assert_eq!(ModMessage::from_bytes(&longer), Err(DecodeError::Malformed));
            let mut shorter = bytes;
            shorter.pop();
            assert!(ModMessage::from_bytes(&shorter).is_err());
        }
        // A message of another kind than the mods' is none of theirs.
        assert_eq!(ModMessage::from_bytes(&[1, 0]), Err(DecodeError::Malformed));
    }

    #[test]
    fn the_servers_items_lie_within_what_they_cover() -> Result<(), String> {
        let one = player(1).ok_or("no player 1")?;
        let covering = |from: u32, to: u32, id: u32| ModMessage::ModIn {
            number: 0,
            round: 0,
            from,
            to,
            items: vec![(id, In::Joined(one))],
        };
        assert!(round_trip(covering(4, 9, 9)).is_ok());
        assert!(round_trip(covering(4, 9, 5)).is_ok());
        for (from, to, id) in [(4, 9, 4), (4, 9, 10), (9, 9, 9), (9, 4, 5)] {
            assert_eq!(
                round_trip(covering(from, to, id)),
                Err(DecodeError::Malformed),
                "{from}..{to} holding {id}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_field_past_its_limits_is_refused() -> Result<(), String> {
        let one = player(1).ok_or("no player 1")?;
        let deep = Field {
            table: Table::Player(one),
            path: vec![Key::Integer(1); PATH_MOST + 1],
            value: Value::Nil,
        };
        let long_text = field(Table::Global, "t", Value::Text(vec![b'a'; TEXT_MOST + 1]));
        for (too_much, written) in [(deep, PATH_MOST), (long_text, TEXT_MOST)] {
            let message = mod_in(vec![(1, In::Field(too_much))]);
            // The writer cuts it to the limit, so what it sends is sound...
            let Ok(ModMessage::ModIn { items, .. }) = round_trip(message) else {
                return Err("not read back".to_owned());
            };
            let Some((_, In::Field(read))) = items.first() else {
                return Err("no field".to_owned());
            };
            let length = match &read.value {
                Value::Text(text) => text.len(),
                _ => read.path.len(),
            };
            assert_eq!(length, written);
        }
        // A table itself is only ever emptied.
        let mut root = field(Table::Global, "x", Value::Integer(1));
        root.path.clear();
        assert_eq!(
            round_trip(mod_in(vec![(1, In::Field(root))])),
            Err(DecodeError::Malformed)
        );
        // ...and a reader refuses one made past its limits.
        let mut wire = Packet::Mods(mod_in(vec![(
            1,
            In::Field(field(Table::Global, "t", Value::Text(vec![b'a'; 3]))),
        )]))
        .encode();
        // The text's length, two bytes before its three: said to be one more than allowed.
        let at = wire.len() - 5;
        let length = wire.get_mut(at..at + 2).ok_or("too short")?;
        let too_long = u16::try_from(TEXT_MOST + 1).map_err(|e| e.to_string())?;
        length.copy_from_slice(&too_long.to_be_bytes());
        assert_eq!(Packet::decode(&wire), Err(DecodeError::Malformed));
        Ok(())
    }

    #[test]
    fn marios_past_a_session_or_of_nobody_are_refused() {
        let one = PlayerId::new(1).unwrap_or_else(|| unreachable!("a player's number"));
        let marios = ModMessage::Marios(vec![(one, [0; MARIO_BYTES])]).to_bytes();
        // More than a session's others.
        let mut many = marios.clone();
        if let Some(count) = many.get_mut(1) {
            *count = u8::try_from(MARIOS_MOST + 1).unwrap_or(u8::MAX);
        }
        assert_eq!(ModMessage::from_bytes(&many), Err(DecodeError::Malformed));
        // Nobody's.
        let mut nobody = marios;
        if let Some(player) = nobody.get_mut(2) {
            *player = NOBODY;
        }
        assert_eq!(ModMessage::from_bytes(&nobody), Err(DecodeError::Malformed));
        // A Mario cut short.
        let short = ModMessage::MarioOut([0; MARIO_BYTES]).to_bytes();
        let cut = short.get(..short.len() - 1).unwrap_or_default();
        assert_eq!(ModMessage::from_bytes(cut), Err(DecodeError::Malformed));
    }

    #[test]
    fn items_past_the_messages_room_wait_for_the_next() -> Result<(), String> {
        let one = player(1).ok_or("no player 1")?;
        let message = |id: u32| {
            (
                id,
                In::Message {
                    from: one,
                    payload: vec![0; 300],
                },
            )
        };
        let items: Vec<_> = (1..=10).map(message).collect();
        let fitting = ins_that_fit(&items);
        assert!(fitting > 0 && fitting < items.len());
        let sent = mod_in(items.clone());
        let Ok(ModMessage::ModIn { items: read, .. }) = round_trip(sent) else {
            return Err("not read back".to_owned());
        };
        assert_eq!(read.as_slice(), items.get(..fitting).unwrap_or_default());
        // The first goes alone, however large.
        let large = vec![(
            1,
            Out::Message {
                to: None,
                payload: vec![0; PAYLOAD_MOST],
            },
        )];
        // The first is past the room, and goes.
        const { assert!(PAYLOAD_MOST + 8 > ITEMS_BYTES_MOST) };
        assert_eq!(outs_that_fit(&large), 1);
        Ok(())
    }

    #[test]
    fn a_lanes_fields_go_in_as_many_items_as_they_fill() -> Result<(), String> {
        let one = player(1).ok_or("no player 1")?;
        let large = |n| Field {
            table: Table::Global,
            path: vec![Key::Integer(n)],
            value: Value::Text(vec![0; 200]),
        };
        let fields: Vec<Field> = (0..10).map(large).collect();
        let fitting = fields_that_fit(&fields);
        assert!(fitting > 1 && fitting < fields.len(), "{fitting} fit");
        let out = |item| ModMessage::ModOut {
            number: 0,
            round: 0,
            items: vec![(1, item)],
        };
        let Ok(ModMessage::ModOut { items, .. }) = round_trip(out(Out::Writes(fields.clone())))
        else {
            return Err("not read back".to_owned());
        };
        let first = fields.get(..fitting).ok_or("too few")?.to_vec();
        assert_eq!(items, [(1, Out::Writes(first))]);
        // A seed holds fields of its own table alone.
        let mixed = Out::Seed {
            table: Table::Player(one),
            fields: vec![large(0)],
        };
        assert_eq!(round_trip(out(mixed)), Err(DecodeError::Malformed));
        Ok(())
    }

    #[test]
    fn the_largest_messages_go_in_a_bundle_each() -> Result<(), String> {
        let one = player(1).ok_or("no player 1")?;
        let largest = Packet::Mods(mod_in(vec![(
            1,
            In::Message {
                from: one,
                payload: vec![0; PAYLOAD_MOST],
            },
        )]));
        let bundles = bundle(&[largest.clone(), largest.clone()]);
        assert_eq!(bundles.len(), 2);
        for body in &bundles {
            assert!(body.len() <= crate::MAX_BUNDLE_SIZE);
            assert_eq!(unbundle(body), Ok(vec![largest.clone()]));
        }
        Ok(())
    }

    #[test]
    fn a_list_of_mods_says_where_its_part_is() {
        let run = |first: u8, total: u8, count: usize| ModMessage::ModsRun {
            list: 1,
            first,
            total,
            mods: vec![
                ModId {
                    name: "m".to_owned(),
                    hash: [0; 32],
                };
                count
            ],
        };
        assert!(round_trip(run(0, 3, 3)).is_ok());
        assert!(round_trip(run(8, 9, 1)).is_ok());
        assert_eq!(round_trip(run(2, 3, 3)), Err(DecodeError::Malformed));
        assert_eq!(round_trip(run(0, 40, 1)), Err(DecodeError::Malformed));
        let nameless = ModMessage::ModsRun {
            list: 1,
            first: 0,
            total: 1,
            mods: vec![ModId {
                name: String::new(),
                hash: [0; 32],
            }],
        };
        assert_eq!(round_trip(nameless), Err(DecodeError::Malformed));
    }
}
