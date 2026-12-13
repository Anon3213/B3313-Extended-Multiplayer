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
    let Ok(ModMessage::ModOut { items, .. }) = round_trip(out(Out::Writes(fields.clone()))) else {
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
