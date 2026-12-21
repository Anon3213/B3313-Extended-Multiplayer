use super::testing::{game, make_ready, publish, raw, written};
use super::{
    HeldPad, Mailbox, NameTag, NameTags, OBJECTS_IN_ENTRIES, ObjectsOut, Person, RemoteSlot,
    RingCoin, VERSION,
};
use crate::layout::len;
use crate::ram::N64Ram;
use crate::ram::testing::FakeProcess;
use crate::text::ChatSize;
use b3313_protocol::{
    GameSettings, Knockback, OBJECT_STATE_SIZE, ObjectSet, ObjectState, Outfit, PLAYER_STATE_SIZE,
    Progress, Role, WORLD_INPUTS_SIZE,
};
use std::io;

mod races;

fn mailbox(process: &FakeProcess) -> Mailbox<'_, FakeProcess> {
    Mailbox::new(N64Ram::new(process, 0))
}

/// Bytes that differ from call to call, never from run to run of the test.
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> u64 {
        // xorshift64.
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn bytes<const N: usize>(&mut self) -> [u8; N] {
        std::array::from_fn(|_| self.next().to_le_bytes()[3])
    }

    fn below(&mut self, limit: u64) -> usize {
        usize::try_from(self.next() % limit).unwrap_or_default()
    }

    fn slot(&mut self) -> RemoteSlot {
        let index = self.bytes::<1>()[0] % super::REMOTE_SLOTS;
        RemoteSlot::new(index).unwrap_or_else(|| unreachable!("below the slot count"))
    }

    fn role(&mut self) -> Role {
        match self.below(3) {
            0 => Role::Player,
            1 => Role::Moderator,
            _ => Role::Host,
        }
    }

    fn person<'a>(&mut self, name: &'a str) -> Person<'a> {
        let outfit = Outfit::from_code(self.bytes::<1>()[0] % 16)
            .unwrap_or_else(|| unreachable!("below the outfit count"));
        Person {
            role: self.role(),
            outfit,
            name,
        }
    }

    fn place(&mut self) -> super::Place {
        (i16::from_le_bytes(self.bytes()), self.bytes::<1>()[0])
    }

    /// Text of any length up to far past a name's, of any bytes that make a string.
    fn text(&mut self) -> String {
        let length = self.below(80);
        let bytes: Vec<u8> = (0..length).map(|_| self.bytes::<1>()[0]).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// The rule the bridge's safety rests on: what the network sends fills mailbox fields and
/// never chooses where a write goes. Whatever is written, with whatever counts, sizes and
/// names, the game's memory outside the mailbox stays as it was.
#[test]
fn nothing_written_lands_outside_the_mailbox() -> io::Result<()> {
    const UNTOUCHED: u8 = 0xA5;
    let process = game();
    process.bytes.borrow_mut().fill(UNTOUCHED);
    let target = mailbox(&process);
    let mut noise = Noise(0x9E37_79B9_7F4A_7C15);
    for _ in 0..4000 {
        let count = u32::from_le_bytes(noise.bytes());
        let place = noise.place();
        match noise.below(18) {
            0 => target.write_remote_player(noise.slot(), &noise.bytes())?,
            1 => target.clear_remote_player(noise.slot())?,
            2 => target.write_session_world(&noise.bytes())?,
            3 => {
                target.write_hit_in(count, noise.slot(), noise.bytes::<1>()[0])?;
            }
            4 => {
                let coin = RingCoin {
                    place,
                    name: u16::from_le_bytes(noise.bytes()),
                    value: noise.bytes::<1>()[0],
                };
                target.write_coin_in(count, &coin)?;
            }
            5 => target.write_session_progress(&Progress::from_bytes(noise.bytes()))?,
            6 => {
                let names: Vec<String> = (0..noise.below(24)).map(|_| noise.text()).collect();
                let others: Vec<_> = names
                    .iter()
                    .map(|name| (noise.slot(), noise.person(name)))
                    .collect();
                let mine = noise.text();
                let flags = u8::try_from(noise.below(32)).unwrap_or_default();
                let knockback = u8::try_from(noise.below(3)).unwrap_or_default();
                let settings = GameSettings::decode([flags, knockback]);
                target.write_people(&noise.person(&mine), &others, settings)?;
            }
            7 => {
                target.write_chat_row(count, &noise.bytes())?;
            }
            8 => target.show_chat(noise.bytes::<1>()[0], noise.below(2) == 1, ChatSize::Normal)?,
            11 => target.write_chat_draft(&noise.bytes())?,
            9 => {
                let children: Vec<u16> = (0..noise.below(300))
                    .map(|_| u16::from_le_bytes(noise.bytes()))
                    .collect();
                let listed = (noise.below(4) > 0).then_some(children.as_slice());
                target.write_live_children(place, listed)?;
            }
            10 => {
                let owned = ObjectSet::from_bytes(noise.bytes());
                let gone = ObjectSet::from_bytes(noise.bytes());
                target.write_objects_owned(place, &owned, &gone)?;
            }
            12 => target.rewrite_chat_row(count, &noise.bytes())?,
            13 => {
                // More than the chat holds, too.
                let rows: Vec<_> = (0..noise.below(40)).map(|_| noise.bytes()).collect();
                target.rewrite_chat_rows(count, &rows)?;
            }
            14 => target.hold_pad(&HeldPad {
                buttons: u16::from_le_bytes(noise.bytes()),
                stick: noise.bytes::<2>().map(u8::cast_signed),
                frames: u16::from_le_bytes(noise.bytes()),
            })?,
            15 => target.write_name_order(&noise.bytes())?,
            16 => target.write_ping(&noise.bytes())?,
            _ => {
                target.write_objects_in(count, place, &[noise.bytes()])?;
            }
        }
    }
    let memory = process.bytes.borrow();
    let (before, rest) = memory.split_at(super::testing::MAILBOX_OFFSET);
    let room = super::testing::MAILBOX_END - super::testing::MAILBOX_OFFSET;
    let (inside, after) = rest.split_at(room);
    assert!(before.iter().all(|&byte| byte == UNTOUCHED));
    assert!(after.iter().all(|&byte| byte == UNTOUCHED));
    // The writes did happen: this is not a test of writers that all failed.
    assert!(inside.iter().any(|&byte| byte != UNTOUCHED));
    Ok(())
}

#[test]
fn slot_count_matches_the_slot_limit() {
    assert_eq!(usize::from(super::REMOTE_SLOTS), super::REMOTE_SLOT_COUNT);
}

#[test]
fn slots_past_the_table_do_not_exist() {
    assert!(RemoteSlot::new(14).is_some());
    assert_eq!(RemoteSlot::new(15), None);
}

#[test]
fn remote_slots_match_the_layout_the_game_reads() -> io::Result<()> {
    let process = game();

    mailbox(&process).write_remote_player(RemoteSlot(1), &[7; PLAYER_STATE_SIZE])?;

    // struct MpMailbox puts players at 0xD8, and each slot is 0x80 bytes.
    assert_eq!(raw(&process, 0x154, 4)?, [0; 4]);
    assert_eq!(
        raw(&process, 0x158, PLAYER_STATE_SIZE)?,
        [7; PLAYER_STATE_SIZE]
    );
    assert_eq!(raw(&process, 0x158 + PLAYER_STATE_SIZE, 4)?, [0; 4]);
    Ok(())
}

#[test]
fn each_remote_write_leaves_the_sequence_even_and_advanced() -> io::Result<()> {
    let process = game();
    let target = mailbox(&process);

    written(&process);
    target.write_remote_player(RemoteSlot(0), &[1; PLAYER_STATE_SIZE])?;
    // The sequence first, made odd, then the record, then the sequence again: the game,
    // which may read at any moment between, takes nothing while the sequence is odd.
    assert_eq!(written(&process), [0x154, 0xD8, 0x154]);
    assert_eq!(raw(&process, 0x154, 4)?, 2_u32.to_be_bytes());
    target.clear_remote_player(RemoteSlot(0))?;
    assert_eq!(raw(&process, 0x154, 4)?, 4_u32.to_be_bytes());
    assert_eq!(
        raw(&process, 0xD8, PLAYER_STATE_SIZE)?,
        [0; PLAYER_STATE_SIZE]
    );
    Ok(())
}

#[test]
fn the_session_world_lands_where_the_game_reads_it() -> io::Result<()> {
    let process = game();

    mailbox(&process).write_session_world(&[3; WORLD_INPUTS_SIZE])?;

    // struct MpMailbox puts sessionWorld at 0xA18, with its sequence 0x13C into it.
    assert_eq!(raw(&process, 0xA14, 4)?, [0; 4]);
    assert_eq!(
        raw(&process, 0xA18, WORLD_INPUTS_SIZE)?,
        [3; WORLD_INPUTS_SIZE]
    );
    assert_eq!(raw(&process, 0xA18 + 0x13C, 4)?, 2_u32.to_be_bytes());
    Ok(())
}

#[test]
fn a_local_world_is_read_only_once_the_game_has_one() -> io::Result<()> {
    let process = game();
    let ram = N64Ram::new(&process, 0);
    assert_eq!(mailbox(&process).read_local_world()?, None);

    // `valid` set, sequence even: struct MpMailbox puts localWorld at 0x8D8.
    ram.write(0x807C_0AD8, &[1; WORLD_INPUTS_SIZE])?;
    assert_eq!(
        mailbox(&process).read_local_world()?,
        Some([1; WORLD_INPUTS_SIZE])
    );

    ram.write(0x807C_0AD8 + 0x13C, &1_u32.to_be_bytes())?;
    assert_eq!(mailbox(&process).read_local_world()?, None);
    Ok(())
}

#[test]
fn a_consistent_local_player_is_read() -> io::Result<()> {
    let process = game();
    publish(&process, &[9; PLAYER_STATE_SIZE], 6)?;

    assert_eq!(
        mailbox(&process).read_local_player()?,
        Some([9; PLAYER_STATE_SIZE])
    );
    Ok(())
}

/// At the title screen: the bridge must not take the game for one in play, where the
/// chat can be typed and a state is worth sending.
#[test]
fn a_game_that_has_published_no_mario_has_no_local_player() -> io::Result<()> {
    let process = game();

    assert_eq!(mailbox(&process).read_local_player()?, None);
    Ok(())
}

#[test]
fn a_local_player_being_written_is_not_read() -> io::Result<()> {
    let process = game();
    publish(&process, &[9; PLAYER_STATE_SIZE], 7)?;

    assert_eq!(mailbox(&process).read_local_player()?, None);
    Ok(())
}

/// Writes hits as the game does: entry `index % 8` of `hitsOut` at 0x14, then the count at 0x10.
fn game_writes_hits(process: &FakeProcess, hits: std::ops::Range<u32>) -> io::Result<()> {
    let ram = N64Ram::new(process, 0);
    for index in hits.clone() {
        let marker = u8::try_from(index).unwrap_or(0);
        ram.write(0x807C_0214 + (index % 8) * 4, &[marker, 1, 0, 0])?;
    }
    ram.write(0x807C_0210, &hits.end.to_be_bytes())
}

fn slots_of(hits: &[(u8, u8)]) -> Vec<u8> {
    hits.iter().map(|&(slot, _)| slot).collect()
}

#[test]
fn new_hits_out_are_read_once_in_order() -> io::Result<()> {
    let process = game();
    game_writes_hits(&process, 0..3)?;
    let (hits, count) = mailbox(&process).read_hits_out(0)?;
    assert_eq!((hits, count), (vec![(0, 1), (1, 1), (2, 1)], 3));
    assert_eq!(mailbox(&process).read_hits_out(3)?, (vec![], 3));
    Ok(())
}

#[test]
fn hits_out_beyond_the_ring_keep_the_newest_and_a_restart_resyncs() -> io::Result<()> {
    let process = game();
    game_writes_hits(&process, 0..11)?;
    let (hits, count) = mailbox(&process).read_hits_out(0)?;
    // Not the oldest there, which the game may be writing its next one over.
    assert_eq!((slots_of(&hits), count), ((4..11).collect(), 11));

    // The game restarted and has written two since; the bridge had seen five before.
    game_writes_hits(&process, 0..2)?;
    assert_eq!(mailbox(&process).read_hits_out(5)?, (vec![], 2));
    Ok(())
}

/// The count is read first and alone, then the entries it covers in at most two runs: an
/// entry below a count already read is whole, and each read is a system call. Then the count
/// once more, for what the game wrote over meanwhile; but for no news, only the first.
#[test]
fn a_ring_is_read_count_first_then_in_at_most_two_runs() -> io::Result<()> {
    let process = game();
    game_writes_hits(&process, 0..13)?;
    process.reads.take();
    let (hits, count) = mailbox(&process).read_hits_out(6)?;
    assert_eq!((slots_of(&hits), count), ((6..13).collect(), 13));
    // `hitsOut` is at 0x7C0210: its count, entries 6 and 7 to the ring's end, then 0 to 4.
    let reads = process.reads.take();
    assert_eq!(
        reads,
        [
            (0x7C_0210, 4),
            (0x7C_0214 + 6 * 4, 8),
            (0x7C_0214, 5 * 4),
            (0x7C_0210, 4)
        ]
    );
    mailbox(&process).read_hits_out(13)?;
    assert_eq!(process.reads.take(), [(0x7C_0210, 4)]);
    Ok(())
}

/// What guards a record the game writes, a ring's count or a record's sequence, is read
/// alone and before the record: read with it, the record's start may be of before the
/// game's write and its end of after.
#[test]
fn what_guards_a_record_is_read_alone_and_first() -> io::Result<()> {
    let process = game();
    let target = mailbox(&process);
    let at = |offset: usize| super::testing::MAILBOX_OFFSET + offset;
    process.reads.take();
    target.read_children_gone_out(0)?;
    let first = process.reads.take().first().copied();
    assert_eq!(first, Some((at(len::MAILBOX_CHILDREN_GONE_OUT_OFFSET), 4)));
    target.read_objects_out()?;
    let first = process.reads.take().first().copied();
    assert_eq!(first, Some((at(len::MAILBOX_OBJECTS_OUT_OFFSET), 4)));
    target.read_coins_out(0)?;
    let first = process.reads.take().first().copied();
    assert_eq!(first, Some((at(len::MAILBOX_COINS_OUT_OFFSET), 4)));
    target.read_interactions_out(0)?;
    let first = process.reads.take().first().copied();
    assert_eq!(first, Some((at(len::MAILBOX_INTERACTIONS_OUT_OFFSET), 4)));
    Ok(())
}

#[test]
fn hits_in_go_into_the_ring_before_the_count() -> io::Result<()> {
    let process = game();
    let target = mailbox(&process);
    let mut count = 0;
    for slot in 0..9 {
        written(&process);
        count = target.write_hit_in(count, RemoteSlot(slot), 2)?;
        // The count last: the game takes every entry the count covers.
        assert_eq!(written(&process).last(), Some(&0x34), "hit {slot}");
    }

    // struct MpMailbox puts hitsIn at 0x34: the count, then 4-byte entries.
    assert_eq!(raw(&process, 0x34, 4)?, 9_u32.to_be_bytes());
    // The ninth wrapped round to the first entry.
    assert_eq!(raw(&process, 0x38, 4)?, [8, 2, 0, 0]);
    assert_eq!(raw(&process, 0x3C, 4)?, [1, 2, 0, 0]);
    assert_eq!(target.hits_in_count()?, 9);
    Ok(())
}

fn object(id: u16, marker: u8) -> ObjectState {
    let mut state = [marker; OBJECT_STATE_SIZE];
    state[..2].copy_from_slice(&id.to_be_bytes());
    state
}

#[test]
fn ownership_lands_where_the_game_reads_it() -> io::Result<()> {
    let process = game();
    let (mut owned, mut gone) = (ObjectSet::default(), ObjectSet::default());
    owned.insert(9);
    gone.insert(16);

    mailbox(&process).write_objects_owned((-2, 3), &owned, &gone)?;

    // struct MpMailbox puts objectsOwned at 0xB58: level, area, pad, owned, gone, and the
    // sequence at 0x4C into it.
    assert_eq!(raw(&process, 0xB58, 4)?, [0xFF, 0xFE, 3, 0]);
    assert_eq!(raw(&process, 0xB5C, 4)?, [0, 0b10, 0, 0]);
    assert_eq!(raw(&process, 0xB7C, 4)?, [0, 0, 1, 0]);
    assert_eq!(raw(&process, 0xBA4, 4)?, 2_u32.to_be_bytes());
    Ok(())
}

/// Writes `objectsOut` as the game does, at 0x1B1C, under `sequence`.
fn game_publishes_objects(
    process: &FakeProcess,
    sequence: u32,
    states: &[ObjectState],
) -> io::Result<()> {
    let ram = N64Ram::new(process, 0);
    let mut header = [0; 0x2C];
    header[..4].copy_from_slice(&sequence.to_be_bytes());
    header[4..8].copy_from_slice(&[0, 16, 1, 0]);
    let count = u16::try_from(states.len()).unwrap_or(0);
    header[8..10].copy_from_slice(&count.to_be_bytes());
    header[0xC] = 0b100; // Object 2 is gone.
    ram.write(0x807C_1D1C, &header)?;
    for (index, state) in (0_u32..).zip(states) {
        let mut entry = vec![0, 16, 1, 0];
        entry.extend(state);
        ram.write(0x807C_1D48 + index * 0x38, &entry)?;
    }
    Ok(())
}

#[test]
fn published_objects_are_read_whole_or_not_at_all() -> io::Result<()> {
    let process = game();
    game_publishes_objects(&process, 4, &[object(1, 7), object(5, 8)])?;
    let out = mailbox(&process).read_objects_out()?;
    let expected = ObjectsOut {
        place: (16, 1),
        gone: ObjectSet::from_bytes({
            let mut bytes = [0; 32];
            bytes[0] = 0b100;
            bytes
        }),
        states: vec![object(1, 7), object(5, 8)],
    };
    assert_eq!(out, Some(expected));

    game_publishes_objects(&process, 5, &[object(1, 7)])?;
    assert_eq!(mailbox(&process).read_objects_out()?, None);
    Ok(())
}

#[test]
fn states_in_go_into_the_ring_before_the_count() -> io::Result<()> {
    let process = game();
    let target = mailbox(&process);
    let mut count = 0;
    for id in 1..=65 {
        written(&process);
        count = target.write_objects_in(count, (16, 1), &[object(id, 3)])?;
        // The count last: the game takes every entry the count covers.
        assert_eq!(written(&process).last(), Some(&0xBA8), "object {id}");
    }

    // struct MpMailbox puts objectsIn at 0xBA8: the count, then 0x38-byte entries, each the
    // level, area and a spare byte before the network part.
    assert_eq!(raw(&process, 0xBA8, 4)?, 65_u32.to_be_bytes());
    // The 65th wrapped round to the first entry.
    assert_eq!(raw(&process, 0xBAC, 8)?, [0, 16, 1, 0, 0, 65, 3, 3]);
    assert_eq!(raw(&process, 0xBAC + 0x38, 8)?, [0, 16, 1, 0, 0, 2, 3, 3]);
    assert_eq!(target.objects_in_count()?, 65);
    Ok(())
}

#[test]
fn states_in_are_written_a_run_at_a_time() -> io::Result<()> {
    let process = game();
    let target = mailbox(&process);
    let states: Vec<_> = (1..=40).map(|id| object(id, 3)).collect();
    let start = OBJECTS_IN_ENTRIES - 10;
    written(&process);
    let count = target.write_objects_in(start, (16, 1), &states)?;
    assert_eq!(count, start + 40);
    // Up to the ring's end, from its start, and the count last: a write each.
    let ring = usize::try_from(OBJECTS_IN_ENTRIES).map_err(io::Error::other)?;
    let entry = |index: usize| 0xBAC + index * 0x38;
    assert_eq!(written(&process), [entry(ring - 10), entry(0), 0xBA8]);
    let first = |index| raw(&process, entry(index), 8);
    assert_eq!(first(ring - 10)?, [0, 16, 1, 0, 0, 1, 3, 3]);
    assert_eq!(first(ring - 1)?, [0, 16, 1, 0, 0, 10, 3, 3]);
    assert_eq!(first(0)?, [0, 16, 1, 0, 0, 11, 3, 3]);
    assert_eq!(first(29)?, [0, 16, 1, 0, 0, 40, 3, 3]);
    Ok(())
}

#[test]
fn where_the_game_drew_names_is_read_from_its_ring_of_frames() -> io::Result<()> {
    let process = game();
    let target = mailbox(&process);
    // A game built before it said where it drew names leaves the record zero.
    assert_eq!(target.name_tags()?, None);

    // struct MpMailbox puts the local slot at 0x58 and its nameTags at 0x24 in it: which
    // frame was written last, plus one, three spare bytes, then three frames of 0x1C
    // bytes, each six tags of slot, width, bottom and half the left, then whether the
    // list was drawn.
    let mut record = [0_u8; 0x58];
    let mut put = |at: usize, bytes: &[u8]| {
        if let Some(part) = record.get_mut(at..at + bytes.len()) {
            part.copy_from_slice(bytes);
        }
    };
    put(0, &[2]);
    put(4, &[3, 30, 150, 50]);
    // The second frame: a tag of no width, which is none, the sixth tag, and the list.
    put(4 + 0x1C, &[0, 0, 90, 90]);
    put(4 + 0x1C + 5 * 4, &[14, 10, 20, 1, 1]);
    // The third: a slot the game has no player in, which is none either.
    put(4 + 2 * 0x1C, &[15, 5, 5, 5]);
    N64Ram::new(&process, 0).write(0x807C_0200 + 0x58 + 0x24, &record)?;
    let slot = |index| RemoteSlot::new(index).ok_or_else(|| io::Error::other("a slot"));
    let expected = NameTags {
        tags: vec![
            NameTag {
                slot: slot(3)?,
                left: 100,
                bottom: 150,
                width: 30,
            },
            NameTag {
                slot: slot(14)?,
                left: 2,
                bottom: 20,
                width: 10,
            },
        ],
        list: true,
    };
    assert_eq!(target.name_tags()?, Some(expected));
    Ok(())
}

#[test]
fn people_and_chat_land_where_the_game_reads_them() -> io::Result<()> {
    let process = game();
    let target = mailbox(&process);
    let third = RemoteSlot::new(2).ok_or_else(|| io::Error::other("slot 2"))?;
    let outfit = |name| Outfit::named(name).ok_or_else(|| io::Error::other("an outfit"));
    let al = Person {
        role: Role::Host,
        outfit: outfit("green")?,
        name: "Al",
    };
    let bo = Person {
        role: Role::Moderator,
        outfit: outfit("gray")?,
        name: "Bo",
    };
    let settings = GameSettings {
        bumping: false,
        knockback: Knockback::Strong,
        nametags: false,
        ..GameSettings::DEFAULT
    };
    target.write_people(&al, &[(third, bo)], settings)?;

    // struct MpMailbox puts people at 0x5170: the local player's byte, sixteen slots'
    // bytes, the three bytes of the game settings (the flags: 1 for no bumping and 16 for
    // no nametags; the knockback, 2 for strong; and 0), the local name at 0x14, the slots'
    // names from 0x28, 20 bytes each, and the sequence at 0x168. A player's byte is their role, 8 to say they
    // are dressed, and their outfit in the high four bits: green is 1 and gray 15. Names
    // are plain characters, and a zero ends each.
    assert_eq!(raw(&process, 0x5170, 4)?, [0x1A, 0, 0, 0xF9]);
    // Read as whole words, from the last slot's role, which nobody is in.
    assert_eq!(raw(&process, 0x5170 + 0x10, 4)?, [0, 17, 2, 0]);
    assert_eq!(raw(&process, 0x5170 + 0x14, 4)?, [b'A', b'l', 0, 0]);
    assert_eq!(raw(&process, 0x5170 + 0x28, 4)?, [0; 4]);
    let third_name = raw(&process, 0x5170 + 0x28 + 2 * 20, 4)?;
    assert_eq!(third_name, [b'B', b'o', 0, 0]);
    assert_eq!(raw(&process, 0x5170 + 0x168, 4)?, 2_u32.to_be_bytes());

    // chat at 0x52DC: the count, how many rows to show, the frames a line is typed for,
    // whether the text is large, a spare byte, then eight 52-byte rows, the ninth written
    // over the first, and after them, at 0x1A8, the line being typed.
    let mut count = target.chat_count()?;
    for row in 0..9_u8 {
        count = target.write_chat_row(count, &[row; 52])?;
    }
    target.show_chat(9, false, ChatSize::Normal)?;
    assert_eq!(raw(&process, 0x52DC, 8)?, [0, 0, 0, 9, 6, 0, 0, 0]);
    assert_eq!(raw(&process, 0x52E4, 4)?, [8; 4]);
    assert_eq!(raw(&process, 0x52E4 + 52, 4)?, [1; 4]);

    target.show_chat(2, true, ChatSize::Large)?;
    target.write_chat_draft(&[b'>'; 52])?;
    assert_eq!(raw(&process, 0x52E0, 4)?, [2, 30, 1, 0]);
    assert_eq!(raw(&process, 0x52DC + 0x1A8, 52)?, [b'>'; 52]);
    // Two rows back from the newest, written over in place: the count stays.
    target.rewrite_chat_rows(count, &[[b'n'; 52], [b'o'; 52]])?;
    assert_eq!(raw(&process, 0x52E4, 4)?, [b'n'; 4]);
    assert_eq!(raw(&process, 0x52E4 + 7 * 52, 4)?, [b'o'; 4]);
    assert_eq!(raw(&process, 0x52DC, 4)?, 9_u32.to_be_bytes());

    // padIn at 0x54B8, after the chat: the buttons, the stick's x and y, and the frames.
    let pad = super::HeldPad {
        buttons: 0x8000,
        stick: [-80, 64],
        frames: 300,
    };
    target.hold_pad(&pad)?;
    assert_eq!(
        raw(&process, 0x54B8, 8)?,
        [0x80, 0, 0xB0, 0x40, 0x01, 0x2C, 0, 0]
    );
    // The mailbox ends with it.
    assert_eq!(0x54B8 + 8, len::MAILBOX_SIZE);
    Ok(())
}

#[test]
fn coins_use_the_rings_the_game_reads_and_writes() -> io::Result<()> {
    let process = game();
    let ram = N64Ram::new(&process, 0);
    let target = mailbox(&process);
    // The game wrote one coin to coinsOut at 0x5058: level 9, area 1, worth 2, named 0x8185.
    ram.write(0x807C_525C, &[0, 9, 1, 2, 0x81, 0x85, 0, 0])?;
    ram.write(0x807C_5258, &1_u32.to_be_bytes())?;
    let coin = super::RingCoin {
        place: (9, 1),
        name: 0x8185,
        value: 2,
    };
    assert_eq!(target.read_coins_out(0)?, (vec![coin], 1));

    // coinsIn at 0x50DC: the count, then the entry.
    let count = target.write_coin_in(0, &coin)?;
    assert_eq!(raw(&process, 0x50DC, 4)?, count.to_be_bytes());
    assert_eq!(raw(&process, 0x50E0, 8)?, [0, 9, 1, 2, 0x81, 0x85, 0, 0]);
    Ok(())
}

#[test]
fn progress_is_read_and_written_where_the_game_keeps_it() -> io::Result<()> {
    let process = game();
    let ram = N64Ram::new(&process, 0);
    let target = mailbox(&process);
    // progressOut at 0x4FC8: no file played yet, so nothing to read.
    assert_eq!(target.read_progress_out()?, None);
    // The wing cap and one star, in file 2, sequence even.
    let mut record = [0; 0x48];
    record[..4].copy_from_slice(&2_u32.to_be_bytes());
    record[4] = 1;
    record[0x42] = 2;
    ram.write(0x807C_51C8, &record)?;
    let (file, progress) = target.read_progress_out()?.unwrap_or_default();
    assert_eq!((file, progress.count()), (2, 2));

    // progressIn at 0x5010, with its sequence at 0x44 into it.
    target.write_session_progress(&progress)?;
    assert_eq!(raw(&process, 0x5010, 8)?, [0, 0, 0, 2, 1, 0, 0, 0]);
    assert_eq!(raw(&process, 0x5054, 4)?, 2_u32.to_be_bytes());
    Ok(())
}

#[test]
fn spawned_enemies_gone_and_alive_are_where_the_game_writes_and_reads_them() -> io::Result<()> {
    let process = game();
    let ram = N64Ram::new(&process, 0);
    // The game wrote three names to childrenGoneOut at 0x1A70: entries 0 to 2.
    ram.write(0x807C_1C74, &[0x81, 0x91, 0x81, 0x92, 0x81, 0x93, 0, 0])?;
    ram.write(0x807C_1C70, &3_u32.to_be_bytes())?;
    let target = mailbox(&process);
    assert_eq!(target.read_children_gone_out(1)?, (vec![0x8192, 0x8193], 3));

    // liveChildren at 0x1AB4: level, area and the count, the names, and the sequence at
    // 0x64 into it.
    target.write_live_children((-2, 3), Some(&[0x8201, 0x8202, 0x8203]))?;
    assert_eq!(raw(&process, 0x1AB4, 4)?, [0xFF, 0xFE, 3, 3]);
    assert_eq!(
        raw(&process, 0x1AB8, 8)?,
        [0x82, 0x01, 0x82, 0x02, 0x82, 0x03, 0, 0]
    );
    assert_eq!(raw(&process, 0x1B18, 4)?, 2_u32.to_be_bytes());
    // No list, and one longer than the game has room for, are both written as not known.
    target.write_live_children((16, 1), None)?;
    assert_eq!(raw(&process, 0x1AB4, 4)?, [0, 16, 1, 0xFF]);
    target.write_live_children((16, 1), Some(&[]))?;
    assert_eq!(raw(&process, 0x1AB4, 4)?, [0, 16, 1, 0]);
    target.write_live_children((16, 1), Some(&[0x8201; 49]))?;
    assert_eq!(raw(&process, 0x1AB4, 4)?, [0, 16, 1, 0xFF]);
    Ok(())
}

#[test]
fn interactions_are_read_from_the_ring_the_game_writes() -> io::Result<()> {
    let process = game();
    let ram = N64Ram::new(&process, 0);
    // The game wrote two to interactionsOut at 0x19AC: object 7 punched, object 9 kicked.
    ram.write(0x807C_1BB0, &[0, 9, 1, 0, 0, 7, 0, 0, 0, 0, 0xC0, 1])?;
    ram.write(0x807C_1BBC, &[0, 9, 1, 0, 0, 9, 0, 0, 0, 0, 0xC0, 2])?;
    ram.write(0x807C_1BAC, &2_u32.to_be_bytes())?;
    let (read, count) = mailbox(&process).read_interactions_out(0)?;
    let objects: Vec<(u16, u32)> = read.iter().map(|i| (i.object, i.status)).collect();
    assert_eq!((objects, count), (vec![(7, 0xC001), (9, 0xC002)], 2));
    assert_eq!(read.first().map(|i| i.place), Some((9, 1)));
    Ok(())
}

#[test]
fn a_different_mailbox_version_is_not_ready() -> io::Result<()> {
    let process = game();
    make_ready(&process)?;
    assert!(mailbox(&process).is_ready()?);

    N64Ram::new(&process, 0).write(0x807C_0204, &(VERSION + 1).to_be_bytes())?;
    assert!(!mailbox(&process).is_ready()?);
    Ok(())
}

#[test]
fn the_game_is_the_number_a_ready_game_wrote_and_otherwise_not_known() -> io::Result<()> {
    let process = game();
    let ram = N64Ram::new(&process, 0);
    // The game's number, at 0xC, before the game has marked the mailbox as its own.
    ram.write(0x807C_020C, &3_u32.to_be_bytes())?;
    assert_eq!(mailbox(&process).game()?, 0, "no game is ready");

    make_ready(&process)?;
    assert_eq!(mailbox(&process).game()?, 3);
    // A number no game has, which no byte of a packet could carry.
    ram.write(0x807C_020C, &0x0000_0103_u32.to_be_bytes())?;
    assert_eq!(mailbox(&process).game()?, 0);

    ram.write(0x807C_020C, &2_u32.to_be_bytes())?;
    ram.write(0x807C_0204, &(VERSION + 1).to_be_bytes())?;
    assert_eq!(mailbox(&process).game()?, 0, "another mailbox version");
    Ok(())
}

/// Where the bridge's numbers and the game's are the same thing kept twice, by the
/// protocol and by the game's header, they must agree. Most such pairs are checked as the
/// bridge is compiled, beside the constants; this one's types do not allow that.
#[test]
fn the_game_numbers_as_many_objects_as_the_protocol_names() {
    assert_eq!(
        crate::layout::OBJECT_IDS,
        u32::from(b3313_protocol::MAX_OBJECT_ID)
    );
}
