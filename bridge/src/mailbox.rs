//! The RAM mailbox shared with the game; the layout is `TrollEngine/Multiplayer/mailbox.h`.
//!
//! Every address here is fixed. Data from other players (their states, names, chat, objects,
//! coins, progress and the world) only ever fills fields of a fixed size at fixed places, so it
//! can never choose where a write lands.

mod objects;
mod people;
mod players;
#[cfg(test)]
mod tests;
mod world;

pub use objects::{COIN_ENTRIES, OBJECTS_IN_ENTRIES, ObjectsOut, RingCoin, RingInteraction};
pub use people::{CHAT_SHOWN_MOST, NAME_ORDER_BYTES, NameOrder, PING_BYTES, Person, PingText};
pub use players::{HeldPad, NameTag, NameTags};

use crate::layout::{self, byte, len};
use crate::minimap::Picture;
use crate::ram::{N64Ram, ProcessMemory};
use crate::text::{ChatSize, ROW_BYTES, TEXT_END};
use b3313_protocol::objects::OBJECT_SET_SIZE;
use b3313_protocol::{HitKind, PLAYER_STATE_SIZE, Role, Whereabouts};
use people::{PEOPLE_ADDRESS, PEOPLE_SEQUENCE_OFFSET};
use std::io;
use world::{PROGRESS_IN_ADDRESS, PROGRESS_SEQUENCE_OFFSET};

// Every number below that the game's header states is taken from it, through `layout`, which
// `scripts/make_layout.py` writes from the header: none is kept here by hand.
const MAILBOX_ADDRESS: u32 = layout::MAILBOX_ADDR;
const MAGIC: u32 = layout::MAILBOX_MAGIC; // "B3MP"
/// The mailbox version this bridge speaks; a game marked with another is left alone.
pub const VERSION: u32 = layout::MAILBOX_VERSION;
const VERSION_ADDRESS: u32 = MAILBOX_ADDRESS + layout::MAILBOX_VERSION_OFFSET;
/// `game`: which version of B3313 the game is, written by it at boot.
const GAME_ADDRESS: u32 = MAILBOX_ADDRESS + layout::MAILBOX_GAME_OFFSET;
/// `bridgeLease`: the frames the game still takes its bridge to be here for, which it counts
/// down as it runs. At 0 it takes the session out of itself, as `end_session` does: both leave
/// it the session's world, which it goes on generating levels from.
const BRIDGE_LEASE_ADDRESS: u32 = MAILBOX_ADDRESS + layout::MAILBOX_BRIDGE_LEASE_OFFSET;
/// What the bridge sets the lease to each time it draws: about five seconds of the game.
const BRIDGE_LEASE: u32 = layout::BRIDGE_LEASE;
const REMOTE_PLAYERS_ADDRESS: u32 = MAILBOX_ADDRESS + layout::MAILBOX_PLAYERS_OFFSET;
const PLAYER_SLOT_STRIDE: u32 = layout::PLAYER_SLOT_SIZE;
/// Where every ring the game writes, of hits, interactions and coins, keeps its count and its
/// entries (`Mailbox::read_ring`).
const RING_COUNT_OFFSET: u32 = layout::HIT_RING_COUNT_OFFSET;
const RING_ENTRIES_OFFSET: u32 = layout::HIT_RING_ENTRIES_OFFSET;
const _: () = assert!(
    layout::INTERACTION_RING_COUNT_OFFSET == RING_COUNT_OFFSET
        && layout::INTERACTION_RING_ENTRIES_OFFSET == RING_ENTRIES_OFFSET
        && layout::COIN_RING_COUNT_OFFSET == RING_COUNT_OFFSET
        && layout::COIN_RING_ENTRIES_OFFSET == RING_ENTRIES_OFFSET
        && layout::NAME_RING_COUNT_OFFSET == RING_COUNT_OFFSET
        && layout::NAME_RING_NAMES_OFFSET == RING_ENTRIES_OFFSET
);
/// Slots for everyone in a session except the local player.
pub const REMOTE_SLOTS: u8 = byte::PUPPETS;
/// `REMOTE_SLOTS` as a length.
pub const REMOTE_SLOT_COUNT: usize = len::PUPPETS;
// What the game is given must be what the protocol says it is: the protocol keeps these by
// hand, as it knows nothing of the game's header, so here they are held to it.
const _: () = assert!(len::OBJECT_MASK_BYTES == OBJECT_SET_SIZE);
const _: () = assert!(
    HitKind::Punch.code() == byte::HIT_PUNCH
        && HitKind::Kick.code() == byte::HIT_KICK
        && HitKind::Trip.code() == byte::HIT_TRIP
);
const _: () = assert!(
    Role::Player.code() == byte::ROLE_PLAYER
        && Role::Moderator.code() == byte::ROLE_MODERATOR
        && Role::Host.code() == byte::ROLE_HOST
);
const _: () = assert!(b3313_protocol::MAX_PLAYERS == byte::PLAYER_SLOTS);
const _: () = assert!(b3313_protocol::MAX_COIN_VALUE == byte::MAX_COIN_VALUE);
// The game takes a coin above the most one is worth as one that only goes.
const _: () = assert!(b3313_protocol::UNCOUNTED_COIN > byte::MAX_COIN_VALUE);
const _: () = assert!(b3313_protocol::progress::SHARED_SAVE_FLAGS == layout::SHARED_SAVE_FLAGS);
const _: () = assert!(
    b3313_protocol::WORLD_INPUTS_SIZE == len::WORLD_TRACKERS_OFFSET + 4 * len::TRACKER_FLOATS
        && b3313_protocol::world::WORLD_VALID_AT == len::WORLD_VALID_OFFSET
        && b3313_protocol::world::WORLD_HOUR_AT == len::WORLD_RTC_HOUR_OFFSET
        && b3313_protocol::world::WORLD_MINUTE_AT == len::WORLD_RTC_MINUTE_OFFSET
        && b3313_protocol::world::WORLD_SECOND_AT == len::WORLD_RTC_SECOND_OFFSET
        && b3313_protocol::world::WORLD_TRACKERS_AT == len::WORLD_TRACKERS_OFFSET
);
// A state is the slot's fields through `platformOffset`, its last, and ends before the
// sequence that guards the slot, which a state written whole must never overwrite.
const _: () = assert!(
    PLAYER_STATE_SIZE >= len::PLAYER_SLOT_PLATFORM_OFFSET_OFFSET + 3 * 2
        && PLAYER_STATE_SIZE <= len::PLAYER_SLOT_SEQUENCE_OFFSET
);
const _: () = assert!(
    Whereabouts::ACTIVE_AT == len::PLAYER_SLOT_ACTIVE_OFFSET
        && Whereabouts::AREA_AT == len::PLAYER_SLOT_AREA_INDEX_OFFSET
        && Whereabouts::LEVEL_AT == len::PLAYER_SLOT_LEVEL_NUM_OFFSET
        && Whereabouts::POSITION_AT == len::PLAYER_SLOT_POS_OFFSET
);
const _: () = assert!(
    b3313_protocol::Vitals::HEALTH_AT == len::PLAYER_SLOT_HEALTH_OFFSET
        && b3313_protocol::Vitals::DEATHS_AT == len::PLAYER_SLOT_DEATHS_OFFSET
        && len::PLAYER_SLOT_DEATHS_OFFSET < PLAYER_STATE_SIZE
);
/// A torn read retries this many times before giving up until the next update.
const READ_ATTEMPTS: usize = 4;

/// A level and area, as the game numbers them.
pub type Place = (i16, u8);

/// The first ring entry to read, given the `seen` entries already read and the writer's `count`,
/// in a ring of `capacity`. If more than the ring holds were written since, the oldest are lost.
fn first_unread(seen: u32, count: u32, capacity: u32) -> u32 {
    let behind = count.wrapping_sub(seen);
    if behind <= capacity {
        seen
    } else if behind < u32::MAX / 2 {
        // Older entries have been overwritten.
        count.wrapping_sub(capacity)
    } else {
        // The count went backwards, as when the game restarts: start again from here.
        count
    }
}

/// An index into the mailbox's remote player slots, always in range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RemoteSlot(u8);

impl RemoteSlot {
    #[must_use]
    pub const fn new(index: u8) -> Option<Self> {
        if index < REMOTE_SLOTS {
            Some(Self(index))
        } else {
            None
        }
    }

    #[must_use]
    pub const fn index(self) -> u8 {
        self.0
    }

    fn address(self) -> u32 {
        REMOTE_PLAYERS_ADDRESS + u32::from(self.0) * PLAYER_SLOT_STRIDE
    }
}

/// A game's mailbox, reached through its RAM.
#[derive(Debug)]
pub struct Mailbox<'a, M> {
    ram: N64Ram<'a, M>,
}

impl<'a, M: ProcessMemory> Mailbox<'a, M> {
    #[must_use]
    pub const fn new(ram: N64Ram<'a, M>) -> Self {
        Self { ram }
    }

    /// The game's RAM, for what is read and written outside the mailbox (`crate::game`).
    #[must_use]
    pub const fn ram(&self) -> &N64Ram<'a, M> {
        &self.ram
    }

    /// Reaches the game through the RAM at `base` from now on, where the emulator keeps it
    /// after loading it again (`crate::ram::find_moved`). The addresses inside it are the
    /// same fixed ones.
    pub const fn move_to(&mut self, base: usize) {
        self.ram.move_to(base);
    }

    /// Reports whether a multiplayer build of the expected version is running; it marks itself at boot.
    ///
    /// Without this check, a ROM built without multiplayer would get writes into RAM it may use.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read, as when it has exited.
    pub fn is_ready(&self) -> io::Result<bool> {
        // The mark and the version after it, in one read: this is asked on every turn.
        const { assert!(VERSION_ADDRESS == MAILBOX_ADDRESS + 4) };
        let mut marked = [0; 8];
        self.ram.read(MAILBOX_ADDRESS, &mut marked)?;
        let (mark, version) = marked.split_at(4);
        Ok(mark == MAGIC.to_be_bytes() && version == VERSION.to_be_bytes())
    }

    /// The mailbox version the game marked itself with, or `None` for a game that has marked
    /// none: another ROM, or this one before it has started. For saying why a game is not
    /// ready, which `is_ready` only answers yes or no to.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read, as when it has exited.
    pub fn mailbox_version(&self) -> io::Result<Option<u32>> {
        if self.ram.read_u32(MAILBOX_ADDRESS)? != MAGIC {
            return Ok(None);
        }
        self.ram.read_u32(VERSION_ADDRESS).map(Some)
    }

    /// The version of B3313 the game is, as it marked itself at boot and `b3313_protocol::game`
    /// numbers them; 0, for not known, if no game is ready or it wrote no such number.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read, as when it has exited.
    pub fn game(&self) -> io::Result<u8> {
        // Only a ready game's mailbox has the field: an older layout has something else there.
        if !self.is_ready()? {
            return Ok(0);
        }
        Ok(u8::try_from(self.ram.read_u32(GAME_ADDRESS)?).unwrap_or(0))
    }

    /// Reads a record the game writes, guarded by the sequence number at `sequence_address`.
    ///
    /// Returns `None` if the game was writing it on every attempt; the next update will succeed.
    fn read_guarded<const N: usize>(
        &self,
        address: u32,
        sequence_address: u32,
    ) -> io::Result<Option<[u8; N]>> {
        let read = self.read_guarded_at(address, sequence_address)?;
        Ok(read.map(|(record, _)| record))
    }

    /// Reads a record as `read_guarded` does, with the sequence number it was read at.
    fn read_guarded_at<const N: usize>(
        &self,
        address: u32,
        sequence_address: u32,
    ) -> io::Result<Option<([u8; N], u32)>> {
        for _ in 0..READ_ATTEMPTS {
            let before = self.ram.read_u32(sequence_address)?;
            let mut record = [0; N];
            self.ram.read(address, &mut record)?;
            if before % 2 == 0 && self.ram.read_u32(sequence_address)? == before {
                return Ok(Some((record, before)));
            }
        }
        Ok(None)
    }

    /// Writes a record the game reads, making its sequence number odd for the duration.
    fn write_guarded(&self, address: u32, sequence_address: u32, record: &[u8]) -> io::Result<()> {
        // Only the bridge writes these records, so the stored sequence is always even here.
        let writing = self.ram.read_u32(sequence_address)? | 1;
        self.ram.write(sequence_address, &writing.to_be_bytes())?;
        self.ram.write(address, record)?;
        self.ram
            .write(sequence_address, &writing.wrapping_add(1).to_be_bytes())
    }

    /// Reads the entries of `N` bytes that the game wrote to the ring at `ring`, of
    /// `capacity` entries, after the first `seen`, oldest first, with the new count.
    ///
    /// The count is read first and alone: the game writes an entry before it raises the count,
    /// so every entry below a count already read is whole. The entries are then read in at
    /// most two runs, to the ring's end and on from its start, as each read is a system call.
    /// Then those the game wrote over meanwhile are left out (`overwritten`). If more than the
    /// ring holds were written since, the oldest are lost.
    fn read_ring<const N: usize>(
        &self,
        ring: u32,
        capacity: u32,
        seen: u32,
    ) -> io::Result<(Vec<[u8; N]>, u32)> {
        const { assert!(N.is_multiple_of(4)) };
        let stride = u32::try_from(N).map_err(io::Error::other)?;
        let count = self.ram.read_u32(ring + RING_COUNT_OFFSET)?;
        let first = first_unread(seen, count, capacity);
        let unread = count.wrapping_sub(first);
        let start = first % capacity;
        let to_end = unread.min(capacity - start);
        let as_index = |entries: u32| usize::try_from(entries).map_err(io::Error::other);
        let mut bytes = vec![0; as_index(unread)? * N];
        let (head, tail) = bytes.split_at_mut(as_index(to_end)? * N);
        let entries = ring + RING_ENTRIES_OFFSET;
        if !head.is_empty() {
            self.ram.read(entries + start * stride, head)?;
        }
        if !tail.is_empty() {
            self.ram.read(entries, tail)?;
        }
        let gone = as_index(self.overwritten(ring, capacity, first, unread)?)?;
        let whole = bytes.as_chunks::<N>().0.iter().skip(gone);
        Ok((whole.copied().collect(), count))
    }

    /// How many of the `unread` entries from `first` on, just read from the ring at `ring`, the
    /// game may have written over before they were read: the oldest of them. The game may be
    /// writing one entry past its count, over the oldest a full ring holds, so that one is
    /// among them too: another's entry in its place would be taken twice, or half of each.
    fn overwritten(&self, ring: u32, capacity: u32, first: u32, unread: u32) -> io::Result<u32> {
        if unread == 0 {
            return Ok(0);
        }
        let count = self.ram.read_u32(ring + RING_COUNT_OFFSET)?;
        // A count gone backwards, as when the game restarts, leaves none of them.
        let sound = first_unread(first, count, capacity - 1);
        Ok(sound.wrapping_sub(first).min(unread))
    }

    /// Tells the game its bridge is still here. Call it in every send slot, far more often
    /// than needed: a game left without it for `BRIDGE_LEASE` of its frames, seconds, takes the
    /// bridge for gone, as one that was killed is, and removes the session from itself.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn renew_lease(&self) -> io::Result<()> {
        self.ram
            .write(BRIDGE_LEASE_ADDRESS, &BRIDGE_LEASE.to_be_bytes())
    }

    /// Takes back what a session gave the game to act on by itself, for a game that plays on
    /// without one: the chat goes from the screen, nobody has a name, a role or an outfit, and
    /// no object is another game's to run. With the last word on that left in place, the game
    /// would go on removing the enemies it took for other games', in the area it was about.
    ///
    /// `parting` is rows of chat to leave on the screen, which say why the session ended to a
    /// player who is looking at the game and not at the bridge. With no bridge left to take
    /// them off, the game is left to: it does when the bridge's lease runs out.
    ///
    /// `keys_held` says the player was typing a line as the session ended, or had just sent
    /// one, as the host who types `/end` has: a key may still be down that the game would
    /// take for a button, so the keys are kept from it for one lease more, which the game
    /// counts down by itself. `size` is the chat text's, which the parting rows were cut for.
    ///
    /// A controller held for a bot or the bridge's travel is let go, and the minimap goes.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read or written.
    pub fn end_session(
        &self,
        parting: &[[u8; ROW_BYTES]],
        keys_held: bool,
        size: ChatSize,
    ) -> io::Result<()> {
        self.write_chat_draft(&[TEXT_END; ROW_BYTES])?;
        self.hold_pad(&HeldPad::default())?;
        self.hide_map()?;
        if parting.is_empty() {
            // No bridge is here now, so the game has nothing to wait out.
            self.ram.write(BRIDGE_LEASE_ADDRESS, &0_u32.to_be_bytes())?;
            self.show_chat(0, keys_held, size)?;
        } else {
            let mut count = self.chat_count()?;
            for row in parting {
                count = self.write_chat_row(count, row)?;
            }
            let rows = u8::try_from(parting.len()).unwrap_or(u8::MAX);
            self.show_chat(rows, keys_held, size)?;
            self.renew_lease()?;
        }
        // Who is here, the order of their names and the player's round trip, all of it.
        self.write_guarded(
            PEOPLE_ADDRESS,
            PEOPLE_ADDRESS + PEOPLE_SEQUENCE_OFFSET,
            &[TEXT_END; len::PEOPLE_SEQUENCE_OFFSET],
        )?;
        // The session's progress goes with it: the save played has it already, and another
        // file opened later must not be given a finished session's stars. The game takes a
        // sequence of nothing for no record at all.
        self.ram.write(
            PROGRESS_IN_ADDRESS + PROGRESS_SEQUENCE_OFFSET,
            &0_u32.to_be_bytes(),
        )?;
        self.run_every_object()
    }

    /// Gives the game the minimap to show (`struct MpMap`, outside the mailbox): its pixels and
    /// palette, and its word to show it, in one write. The game reads the picture as it draws
    /// a frame, so one written meanwhile may show half new for that frame, which nobody sees.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn show_map(&self, picture: &Picture) -> io::Result<()> {
        let mut bytes = picture.bytes();
        bytes.extend(1_u32.to_be_bytes());
        debug_assert_eq!(bytes.len(), len::MAP_SHOWN_OFFSET + 4);
        self.ram.write(layout::MAP_ADDR, &bytes)
    }

    /// Has the game show no minimap.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    pub fn hide_map(&self) -> io::Result<()> {
        self.ram.write(
            layout::MAP_ADDR + layout::MAP_SHOWN_OFFSET,
            &0_u32.to_be_bytes(),
        )
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::players::{LOCAL_PLAYER_ADDRESS, SEQUENCE_OFFSET};
    use super::{MAGIC, VERSION};
    use crate::layout::{self, len};
    use crate::ram::N64Ram;
    use crate::ram::testing::FakeProcess;
    use b3313_protocol::PlayerState;
    use std::io;

    /// Where the N64's RAM begins, as the game addresses it.
    const RAM_START: usize = 0x8000_0000;
    pub const MAILBOX_OFFSET: usize = len::MAILBOX_ADDR - RAM_START;
    /// Where the mailbox's room ends and the game's code begins.
    pub const MAILBOX_END: usize = len::CODE_ADDR - RAM_START;

    pub fn game() -> FakeProcess {
        FakeProcess::new(0, 0x0080_0000)
    }

    pub fn make_ready(process: &FakeProcess) -> io::Result<()> {
        make_ready_at(process, 0)
    }

    /// Marks the game whose RAM begins at `base` in `process` as one with this mailbox.
    pub fn make_ready_at(process: &FakeProcess, base: usize) -> io::Result<()> {
        let ram = N64Ram::new(process, base);
        ram.write(layout::MAILBOX_ADDR, &MAGIC.to_be_bytes())?;
        let version = layout::MAILBOX_ADDR + layout::MAILBOX_VERSION_OFFSET;
        ram.write(version, &VERSION.to_be_bytes())
    }

    pub fn publish(process: &FakeProcess, state: &PlayerState, sequence: u32) -> io::Result<()> {
        let ram = N64Ram::new(process, 0);
        ram.write(LOCAL_PLAYER_ADDRESS, state)?;
        ram.write(
            LOCAL_PLAYER_ADDRESS + SEQUENCE_OFFSET,
            &sequence.to_be_bytes(),
        )
    }

    /// Where the writes made since the last call went, as offsets from the mailbox, in the
    /// order they were made.
    pub fn written(process: &FakeProcess) -> Vec<usize> {
        let offsets = process.written.take();
        offsets
            .into_iter()
            .map(|offset| offset.wrapping_sub(MAILBOX_OFFSET))
            .collect()
    }

    /// Reads big-endian bytes at an offset from the mailbox, independently of the code under test.
    pub fn raw(process: &FakeProcess, offset: usize, length: usize) -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; length];
        let start = u32::try_from(MAILBOX_OFFSET + offset).map_err(io::Error::other)?;
        N64Ram::new(process, 0).read(0x8000_0000 + start, &mut bytes)?;
        Ok(bytes)
    }
}
