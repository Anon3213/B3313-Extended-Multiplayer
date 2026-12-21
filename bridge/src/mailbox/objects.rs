//! The objects the games run for one another: who runs which, their states, the interactions
//! with them, the spawned enemies alive and gone, and the coins collected.

use super::{Mailbox, Place, READ_ATTEMPTS, RING_COUNT_OFFSET, RING_ENTRIES_OFFSET, first_unread};
use crate::layout::{self, byte, len};
use b3313_protocol::objects::{OBJECT_POSITION_AT, OBJECT_SET_SIZE, is_object_id, object_id};
use b3313_protocol::{MAX_LIVE_CHILDREN, MAX_OBJECT_ID, OBJECT_STATE_SIZE, ObjectSet, ObjectState};
use std::io;

/// `objectsOwned`: level, area, the owned and gone sets; guarded by the sequence after them.
const OBJECTS_OWNED_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_OBJECTS_OWNED_OFFSET;
const OBJECTS_OWNED_SIZE: usize = len::OBJECTS_OWNED_SEQUENCE_OFFSET;
const OBJECTS_OWNED_SEQUENCE_OFFSET: u32 = layout::OBJECTS_OWNED_SEQUENCE_OFFSET;
/// `objectsIn`: a ring of states from other owners, written by the bridge.
const OBJECTS_IN_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_OBJECTS_IN_OFFSET;
pub const OBJECTS_IN_ENTRIES: u32 = layout::OBJECTS_IN_ENTRIES;
/// `objectsOut`: the sequence, level, area, count and gone set, then the game's owned states.
const OBJECTS_OUT_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_OBJECTS_OUT_OFFSET;
const OBJECTS_OUT_HEADER_SIZE: usize = len::OBJECTS_OUT_STATES_OFFSET;
// These records are taken apart by their fields' places, written out where they are read:
// a header that moves one fails here, not in a game.
const _: () = assert!(
    len::OBJECT_STATE_LEVEL_NUM_OFFSET == 0
        && len::OBJECT_STATE_AREA_INDEX_OFFSET == 2
        && len::OBJECT_STATE_ID_OFFSET == 4
        && len::NAME_RING_NAMES_OFFSET == 4
        && len::LIVE_CHILDREN_NAMES_OFFSET == 4
);
// The protocol's own idea of a state, which begins at `id`: its position, and right after it
// the speeds up and forward.
const _: () = assert!(
    len::OBJECT_STATE_POS_OFFSET == len::OBJECT_STATE_ID_OFFSET + OBJECT_POSITION_AT
        && len::OBJECT_STATE_VEL_Y_OFFSET == len::OBJECT_STATE_POS_OFFSET + 3 * 4
        && len::OBJECT_STATE_FORWARD_VEL_OFFSET == len::OBJECT_STATE_VEL_Y_OFFSET + 4
);
const _: () = assert!(
    len::OBJECTS_OUT_SEQUENCE_OFFSET == 0
        && len::OBJECTS_OUT_LEVEL_NUM_OFFSET == 4
        && len::OBJECTS_OUT_AREA_INDEX_OFFSET == 6
        && len::OBJECTS_OUT_COUNT_OFFSET == 8
        && len::OBJECTS_OUT_GONE_OFFSET == 0xC
);
const _: () = assert!(
    len::INTERACTION_LEVEL_NUM_OFFSET == 0
        && len::INTERACTION_AREA_INDEX_OFFSET == 2
        && len::INTERACTION_ID_OFFSET == 4
        && len::INTERACTION_STATUS_OFFSET == 8
        && len::INTERACTION_RING_ENTRIES_OFFSET == 4
);
const _: () = assert!(
    len::COIN_LEVEL_NUM_OFFSET == 0
        && len::COIN_AREA_INDEX_OFFSET == 2
        && len::COIN_VALUE_OFFSET == 3
        && len::COIN_NAME_OFFSET == 4
        && len::COIN_RING_ENTRIES_OFFSET == 4
);
// Records the bridge writes, put together by their fields' places as written out where they
// are filled in.
const _: () = assert!(
    len::LIVE_CHILDREN_LEVEL_NUM_OFFSET == 0
        && len::LIVE_CHILDREN_AREA_INDEX_OFFSET == 2
        && len::LIVE_CHILDREN_COUNT_OFFSET == 3
        && len::OBJECTS_OWNED_LEVEL_NUM_OFFSET == 0
        && len::OBJECTS_OWNED_AREA_INDEX_OFFSET == 2
        && len::OBJECTS_OWNED_OWNED_OFFSET == 4
        && len::OBJECTS_OWNED_GONE_OFFSET == len::OBJECTS_OWNED_OWNED_OFFSET + OBJECT_SET_SIZE
        && len::OBJECTS_OWNED_GONE_OFFSET + OBJECT_SET_SIZE <= OBJECTS_OWNED_SIZE
        && len::PEOPLE_LOCAL_ROLE_OFFSET == 0
        && len::PEOPLE_ROLES_OFFSET == 1
        && len::PEOPLE_ROLES_OFFSET + len::PUPPETS <= len::PEOPLE_LOCAL_NAME_OFFSET
);
const OBJECTS_OUT_STATES_ADDRESS: u32 = OBJECTS_OUT_ADDRESS + layout::OBJECTS_OUT_STATES_OFFSET;
/// The game's `struct MpObjectState`: level, area and a spare byte, then the network part.
const MAILBOX_OBJECT_SIZE: usize = len::OBJECT_STATE_SIZE;
const MAILBOX_OBJECT_STRIDE: u32 = layout::OBJECT_STATE_SIZE;
const _: () = assert!(MAILBOX_OBJECT_SIZE == len::OBJECT_STATE_ID_OFFSET + OBJECT_STATE_SIZE);
/// `interactionsOut`, written by the game: a count, then entries of level, area, a spare byte,
/// object number, two spare bytes and status.
const INTERACTIONS_OUT_ADDRESS: u32 =
    super::MAILBOX_ADDRESS + layout::MAILBOX_INTERACTIONS_OUT_OFFSET;
const INTERACTION_ENTRIES: u32 = layout::INTERACTION_ENTRIES;
/// `childrenGoneOut`, written by the game: a count, then spawned enemies' names, two bytes each.
const CHILDREN_GONE_OUT_ADDRESS: u32 =
    super::MAILBOX_ADDRESS + layout::MAILBOX_CHILDREN_GONE_OUT_OFFSET;
const NAME_ENTRIES: u32 = layout::NAME_ENTRIES;
const NAME_RING_SIZE: usize = len::NAME_RING_SIZE;
/// `liveChildren`, written by the bridge: level, area and a count, then that many spawned
/// enemies' names in room for `MAX_LIVE_CHILDREN`; guarded by the sequence after them.
const LIVE_CHILDREN_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_LIVE_CHILDREN_OFFSET;
const LIVE_CHILDREN_SIZE: usize = len::LIVE_CHILDREN_SEQUENCE_OFFSET;
const LIVE_CHILDREN_SEQUENCE_OFFSET: u32 = layout::LIVE_CHILDREN_SEQUENCE_OFFSET;
const _: () = assert!(LIVE_CHILDREN_SIZE == 4 + 2 * MAX_LIVE_CHILDREN);
const _: () = assert!(len::LIVE_CHILDREN == MAX_LIVE_CHILDREN);
/// In `liveChildren`'s count: there is no list, so the game removes no spawned enemy.
const LIVE_CHILDREN_UNKNOWN: u8 = byte::LIVE_UNKNOWN;
/// `coinsOut`, written by the game, and `coinsIn`, by the bridge: each a count, then entries of
/// level, area, value, name and two spare bytes.
const COINS_OUT_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_COINS_OUT_OFFSET;
const COINS_IN_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_COINS_IN_OFFSET;
/// How many coins `coinsIn` holds; the bridge writes no more than that beyond what the game
/// has taken.
pub const COIN_ENTRIES: u32 = layout::COIN_ENTRIES;
const COIN_ENTRY_SIZE: u32 = layout::COIN_SIZE;
/// Where a coin ring's entries begin, after its count.
const COIN_RING_ENTRIES: u32 = layout::COIN_RING_ENTRIES_OFFSET;
/// `coinsInTaken`, written by the game: how many entries of `coinsIn` it has taken.
const COINS_IN_TAKEN_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_COINS_IN_TAKEN_OFFSET;
const AREA_LOADS_ADDRESS: u32 = super::MAILBOX_ADDRESS + layout::MAILBOX_AREA_LOADS_OFFSET;
const OBJECTS_IN_TAKEN_ADDRESS: u32 =
    super::MAILBOX_ADDRESS + layout::MAILBOX_OBJECTS_IN_TAKEN_OFFSET;
const EARLIER_COINS_TOLD_ADDRESS: u32 =
    super::MAILBOX_ADDRESS + layout::MAILBOX_EARLIER_COINS_TOLD_OFFSET;

/// A level no game is in: the game takes a record about a place only while it is there, so one
/// about this level tells it nothing.
const NO_LEVEL: i16 = layout::NO_LEVEL;

/// What the game published about its synced objects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectsOut {
    pub place: Place,
    /// Synced objects of the area that are gone in this game.
    pub gone: ObjectSet,
    /// The states of the objects this game owns.
    pub states: Vec<ObjectState>,
}

/// An interaction as the game's rings hold it: the place, the object's number and its status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingInteraction {
    pub place: Place,
    pub object: u16,
    pub status: u32,
}

/// A coin as the game's rings hold it: where it was collected, its name or 0, and its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingCoin {
    pub place: Place,
    pub name: u16,
    pub value: u8,
}

/// The game's `struct MpObjectState` for `state`, in `place`.
fn mailbox_object(place: Place, state: &ObjectState) -> [u8; MAILBOX_OBJECT_SIZE] {
    let mut entry = [0; MAILBOX_OBJECT_SIZE];
    let (level, area) = place;
    entry[..2].copy_from_slice(&level.to_be_bytes());
    entry[2] = area;
    entry[4..].copy_from_slice(state);
    entry
}

impl<M: crate::ram::ProcessMemory> Mailbox<'_, M> {
    /// How many interactions the game has written to `interactionsOut` since it booted.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn interactions_out_count(&self) -> io::Result<u32> {
        self.ram.read_u32(INTERACTIONS_OUT_ADDRESS)
    }

    /// Reads the interactions the game wrote after the first `seen`, with the new count, as for
    /// hits. Unchecked: the server checks them, and the owner's game validates them again.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn read_interactions_out(&self, seen: u32) -> io::Result<(Vec<RingInteraction>, u32)> {
        let (entries, count) = self.read_ring::<{ len::INTERACTION_SIZE }>(
            INTERACTIONS_OUT_ADDRESS,
            INTERACTION_ENTRIES,
            seen,
        )?;
        let interactions = entries
            .iter()
            .map(
                |&[l0, l1, area, _, o0, o1, _, _, s0, s1, s2, s3]| RingInteraction {
                    place: (i16::from_be_bytes([l0, l1]), area),
                    object: u16::from_be_bytes([o0, o1]),
                    status: u32::from_be_bytes([s0, s1, s2, s3]),
                },
            )
            .collect();
        Ok((interactions, count))
    }

    /// How many coins the game has reported collected in `coinsOut` since it booted.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn coins_out_count(&self) -> io::Result<u32> {
        self.ram.read_u32(COINS_OUT_ADDRESS)
    }

    /// Reads the coins the game wrote after the first `seen`, with the new count, as for hits.
    /// Unchecked: the protocol, the server and the other games check them.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn read_coins_out(&self, seen: u32) -> io::Result<(Vec<RingCoin>, u32)> {
        let (entries, count) =
            self.read_ring::<{ len::COIN_SIZE }>(COINS_OUT_ADDRESS, COIN_ENTRIES, seen)?;
        let coins = entries
            .iter()
            .map(|&[l0, l1, area, value, n0, n1, _, _]| RingCoin {
                place: (i16::from_be_bytes([l0, l1]), area),
                name: u16::from_be_bytes([n0, n1]),
                value,
            })
            .collect();
        Ok((coins, count))
    }

    /// How many coins the bridges have written to `coinsIn` since the game booted.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn coins_in_count(&self) -> io::Result<u32> {
        self.ram.read_u32(COINS_IN_ADDRESS)
    }

    /// How many entries of `coinsIn` the game has taken, as of the last frame it ran.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn coins_in_taken(&self) -> io::Result<u32> {
        self.ram.read_u32(COINS_IN_TAKEN_ADDRESS)
    }

    /// How many times the game has loaded an area, each of which puts the area's coins back.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn area_loads(&self) -> io::Result<u32> {
        self.ram.read_u32(AREA_LOADS_ADDRESS)
    }

    /// How many entries of `objectsIn` the game has taken so far.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn objects_in_taken(&self) -> io::Result<u32> {
        self.ram.read_u32(OBJECTS_IN_TAKEN_ADDRESS)
    }

    /// The game's count of area loads at which a bridge last passed on the server's word on
    /// the area's earlier coins, if one has: this bridge or one before it.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn earlier_coins_told(&self) -> io::Result<Option<u32>> {
        // Kept as one more than the count, so that the nothing a game starts with is none.
        Ok(self
            .ram
            .read_u32(EARLIER_COINS_TOLD_ADDRESS)?
            .checked_sub(1))
    }

    /// Notes in the game that the server's word on earlier coins was passed on at its
    /// `area_loads`th area load, for a bridge started later to read.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn write_earlier_coins_told(&self, area_loads: u32) -> io::Result<()> {
        let told = area_loads.wrapping_add(1);
        self.ram
            .write(EARLIER_COINS_TOLD_ADDRESS, &told.to_be_bytes())
    }

    /// Adds a coin another player collected, after the `count` written so far, and returns the
    /// new count; the entry goes in before the count rises.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn write_coin_in(&self, count: u32, coin: &RingCoin) -> io::Result<u32> {
        let address =
            COINS_IN_ADDRESS + COIN_RING_ENTRIES + (count % COIN_ENTRIES) * COIN_ENTRY_SIZE;
        let (level, area) = coin.place;
        let [l0, l1] = level.to_be_bytes();
        let [n0, n1] = coin.name.to_be_bytes();
        self.ram
            .write(address, &[l0, l1, area, coin.value, n0, n1, 0, 0])?;
        let count = count.wrapping_add(1);
        self.ram.write(COINS_IN_ADDRESS, &count.to_be_bytes())?;
        Ok(count)
    }

    /// Has the game run every object itself, as it does with no session: no object is
    /// another game's, wherever the game is.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn run_every_object(&self) -> io::Result<()> {
        let nothing = ObjectSet::default();
        self.write_objects_owned((NO_LEVEL, 0), &nothing, &nothing)
    }

    /// How many spawned enemies the game has reported gone in `childrenGoneOut` since it booted.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn children_gone_out_count(&self) -> io::Result<u32> {
        self.ram.read_u32(CHILDREN_GONE_OUT_ADDRESS)
    }

    /// Reads the names the game wrote to `childrenGoneOut` after the first `seen`, with the new
    /// count, as for hits. Unchecked: the protocol and the other games check them.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn read_children_gone_out(&self, seen: u32) -> io::Result<(Vec<u16>, u32)> {
        // The count first and alone, as for the other rings (`read_ring`); then every name at
        // once, as names are half words and RAM is read in whole ones.
        let count = self
            .ram
            .read_u32(CHILDREN_GONE_OUT_ADDRESS + RING_COUNT_OFFSET)?;
        let mut names = [0; NAME_RING_SIZE - len::NAME_RING_NAMES_OFFSET];
        self.ram
            .read(CHILDREN_GONE_OUT_ADDRESS + RING_ENTRIES_OFFSET, &mut names)?;
        let first = first_unread(seen, count, NAME_ENTRIES);
        let unread = count.wrapping_sub(first);
        let overwritten =
            self.overwritten(CHILDREN_GONE_OUT_ADDRESS, NAME_ENTRIES, first, unread)?;
        let mut index = first.wrapping_add(overwritten);
        let mut gone = Vec::new();
        while index != count {
            let at = usize::try_from(index % NAME_ENTRIES).unwrap_or(0) * 2;
            if let Some(&[high, low]) = names.get(at..at + 2) {
                gone.push(u16::from_be_bytes([high, low]));
            }
            index = index.wrapping_add(1);
        }
        Ok((gone, count))
    }

    /// Tells the game which spawned enemies are alive in `place`, as the games that run them
    /// last said, so it removes its copies of any others; or, with no list, that it is not
    /// known, so it removes none.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn write_live_children(&self, place: Place, children: Option<&[u16]>) -> io::Result<()> {
        let mut record = [0; LIVE_CHILDREN_SIZE];
        let (level, area) = place;
        let [l0, l1] = level.to_be_bytes();
        // A list longer than the game has room for is no list.
        let listed = children.and_then(|names| Some((u8::try_from(names.len()).ok()?, names)));
        let (count, names) = match listed.filter(|(_, names)| names.len() <= MAX_LIVE_CHILDREN) {
            Some((count, names)) => (count, names),
            None => (LIVE_CHILDREN_UNKNOWN, &[][..]),
        };
        let (head, list) = record.split_at_mut(len::LIVE_CHILDREN_NAMES_OFFSET);
        head.copy_from_slice(&[l0, l1, area, count]);
        for (field, name) in list.as_chunks_mut::<2>().0.iter_mut().zip(names) {
            *field = name.to_be_bytes();
        }
        self.write_guarded(
            LIVE_CHILDREN_ADDRESS,
            LIVE_CHILDREN_ADDRESS + LIVE_CHILDREN_SEQUENCE_OFFSET,
            &record,
        )
    }

    /// Tells the game which objects of `place` it runs for everyone, and which are gone.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn write_objects_owned(
        &self,
        place: Place,
        owned: &ObjectSet,
        gone: &ObjectSet,
    ) -> io::Result<()> {
        let mut record = [0; OBJECTS_OWNED_SIZE];
        let (level, area) = place;
        let [l0, l1] = level.to_be_bytes();
        let (head, sets) = record.split_at_mut(len::OBJECTS_OWNED_OWNED_OFFSET);
        head.copy_from_slice(&[l0, l1, area, 0]);
        // The gone set follows the owned one.
        let both = owned.bytes().iter().chain(gone.bytes());
        for (byte, &set_byte) in sets.iter_mut().zip(both) {
            *byte = set_byte;
        }
        self.write_guarded(
            OBJECTS_OWNED_ADDRESS,
            OBJECTS_OWNED_ADDRESS + OBJECTS_OWNED_SEQUENCE_OFFSET,
            &record,
        )
    }

    /// Reads what the game published about its synced objects.
    ///
    /// Returns `None` if the game was writing it on every attempt; the next update will succeed.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn read_objects_out(&self) -> io::Result<Option<ObjectsOut>> {
        for _ in 0..READ_ATTEMPTS {
            // The sequence first and alone, as `read_guarded_at` reads it: a read of it with
            // the record may take the record's start before the game's write and its end after.
            let before = self.ram.read_u32(OBJECTS_OUT_ADDRESS)?;
            if before % 2 != 0 {
                continue;
            }
            let mut header = [0; OBJECTS_OUT_HEADER_SIZE];
            self.ram.read(OBJECTS_OUT_ADDRESS, &mut header)?;
            let place = (i16::from_be_bytes([header[4], header[5]]), header[6]);
            // The game never publishes more than one state per object number.
            let count = u16::from_be_bytes([header[8], header[9]]).min(MAX_OBJECT_ID);
            let mut entries = vec![0; usize::from(count) * MAILBOX_OBJECT_SIZE];
            if count > 0 {
                self.ram.read(OBJECTS_OUT_STATES_ADDRESS, &mut entries)?;
            }
            if self.ram.read_u32(OBJECTS_OUT_ADDRESS)? != before {
                continue;
            }
            let mut gone = [0; OBJECT_SET_SIZE];
            gone.copy_from_slice(&header[0xC..0xC + OBJECT_SET_SIZE]);
            // Each entry ends with the network part, after the level, area and spare byte.
            let states = entries
                .as_chunks::<MAILBOX_OBJECT_SIZE>()
                .0
                .iter()
                .filter_map(|entry| entry.last_chunk::<OBJECT_STATE_SIZE>().copied())
                .filter(|state| is_object_id(object_id(state)))
                .collect();
            return Ok(Some(ObjectsOut {
                place,
                gone: ObjectSet::from_bytes(gone),
                states,
            }));
        }
        Ok(None)
    }

    /// How many states the bridges have written to `objectsIn` since the game booted.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub fn objects_in_count(&self) -> io::Result<u32> {
        self.ram.read_u32(OBJECTS_IN_ADDRESS)
    }

    /// Adds other owners' states for objects in `place`, after the `count` written so far, and
    /// returns the new count. The entries go in before the count rises, as for hits, and the
    /// count rises once for them all: writing it after each cost a system call a state, sixty
    /// times a second.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn write_objects_in(
        &self,
        mut count: u32,
        place: Place,
        states: &[ObjectState],
    ) -> io::Result<u32> {
        if states.is_empty() {
            return Ok(count);
        }
        // A write for each run of entries, up to the ring's end and on from its start, as each
        // is a system call: the entries follow one another with no room between them.
        let mut rest = states;
        let mut bytes = Vec::with_capacity(states.len() * MAILBOX_OBJECT_SIZE);
        while !rest.is_empty() {
            let index = count % OBJECTS_IN_ENTRIES;
            let room = usize::try_from(OBJECTS_IN_ENTRIES - index).unwrap_or(usize::MAX);
            let (run, later) = rest.split_at(rest.len().min(room));
            bytes.clear();
            for state in run {
                bytes.extend_from_slice(&mailbox_object(place, state));
            }
            let entry = OBJECTS_IN_ADDRESS
                + layout::OBJECTS_IN_ENTRIES_OFFSET
                + index * MAILBOX_OBJECT_STRIDE;
            self.ram.write(entry, &bytes)?;
            count = count.wrapping_add(u32::try_from(run.len()).unwrap_or(OBJECTS_IN_ENTRIES));
            rest = later;
        }
        // The count last: the game takes every entry it covers.
        self.ram.write(OBJECTS_IN_ADDRESS, &count.to_be_bytes())?;
        Ok(count)
    }
}
