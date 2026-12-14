//! The mods' messages as bytes: each kind's fields, and how many items or fields one message
//! carries.

use super::{
    Field, ITEMS_BYTES_MOST, ITEMS_MOST, In, KEY_MOST, KIND_MARIO_OUT, KIND_MARIOS,
    KIND_MOD_APPLIED, KIND_MOD_CAST, KIND_MOD_IN, KIND_MOD_OUT, KIND_MOD_TAKEN, KIND_MODS_RUN,
    KIND_MODS_SHARED, KINDS, Key, MARIOS_MOST, MOD_NAME_MOST, MODS_MOST, MODS_PER_MESSAGE, ModId,
    ModMessage, NOBODY, Out, PATH_MOST, PAYLOAD_MOST, Share, TEXT_MOST, Table, Value,
};
use crate::{DecodeError, PlayerId, Reader};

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

/// The tags of values and of a lane's items, as the link's contract has them
/// (`crate::contract`).
pub(super) fn contract() -> crate::contract::Part {
    use crate::contract::Number::Byte;
    vec![
        ("TABLE_KEY_INTEGER", Byte(TABLE_KEY_INTEGER)),
        ("TABLE_KEY_TEXT", Byte(TABLE_KEY_TEXT)),
        ("VALUE_NIL", Byte(VALUE_NIL)),
        ("VALUE_FALSE", Byte(VALUE_FALSE)),
        ("VALUE_TRUE", Byte(VALUE_TRUE)),
        ("VALUE_INTEGER", Byte(VALUE_INTEGER)),
        ("VALUE_FLOAT", Byte(VALUE_FLOAT)),
        ("VALUE_TEXT", Byte(VALUE_TEXT)),
        ("VALUE_TABLE", Byte(VALUE_TABLE)),
        ("OUT_WRITES", Byte(OUT_WRITES)),
        ("OUT_SEED", Byte(OUT_SEED)),
        ("OUT_MESSAGE", Byte(OUT_MESSAGE)),
        ("IN_FIELD", Byte(IN_FIELD)),
        ("IN_JOINED", Byte(IN_JOINED)),
        ("IN_LEFT", Byte(IN_LEFT)),
        ("IN_AUTHORITY", Byte(IN_AUTHORITY)),
        ("IN_SEED", Byte(IN_SEED)),
        ("IN_MESSAGE", Byte(IN_MESSAGE)),
    ]
}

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
