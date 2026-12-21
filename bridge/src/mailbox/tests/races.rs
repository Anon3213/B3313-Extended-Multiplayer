//! The mailbox read and written while the game runs: whatever the game does between two of the
//! bridge's reads or writes, each record is taken whole or not at all, and each entry of a ring
//! once. Every order the game's stores can fall in is tried, so nothing here is by chance.

use super::super::players::{LOCAL_PLAYER_ADDRESS, SEQUENCE_OFFSET};
use super::{game, publish};
use crate::layout;
use crate::mailbox::{Mailbox, RemoteSlot};
use crate::ram::N64Ram;
use crate::ram::testing::{FakeProcess, Interleaved, interleavings};
use b3313_protocol::PLAYER_STATE_SIZE;
use std::cell::{Cell, RefCell};
use std::io;

/// Reads the ring's entries after the first `seen`: the index each says it is, or none for one
/// that is not whole; and the new count.
type ReadRing = fn(&Mailbox<'_, Interleaved<'_>>, u32) -> io::Result<(Vec<Option<u32>>, u32)>;

/// Makes the game's steps that fall before the bridge's call numbered `call`, as `way` has them.
fn run_due(way: &[usize], call: usize, step: impl Fn(usize) -> io::Result<()>) -> io::Result<()> {
    let mut due = way.iter().enumerate().filter(|&(_, &at)| at == call);
    due.try_for_each(|(number, _)| step(number))
}

/// A ring the game writes, as these tests have it written and read.
struct Ring {
    address: u32,
    capacity: u32,
    /// Makes one of the game's stores of the entry with this index, at this address: an entry
    /// takes `stores` of them.
    store: fn(&N64Ram<'_, FakeProcess>, u32, u32, usize) -> io::Result<()>,
    stores: usize,
    read: ReadRing,
}

/// The kind the hit with this index has, so that one made of two is known.
fn kind_of(index: u32) -> u8 {
    100 + u8::try_from(index).unwrap_or_default()
}

const HITS: Ring = Ring {
    address: layout::MAILBOX_ADDR + layout::MAILBOX_HITS_OUT_OFFSET,
    capacity: layout::HIT_ENTRIES,
    store: |ram, index, entry, store| match store {
        0 => ram.write_in_word(entry, &[u8::try_from(index).unwrap_or_default()]),
        _ => ram.write_in_word(entry + 1, &[kind_of(index)]),
    },
    stores: 2,
    read: |mailbox, seen| {
        let (hits, count) = mailbox.read_hits_out(seen)?;
        let index = |(slot, kind): (u8, u8)| {
            let index = u32::from(slot);
            (kind == kind_of(index)).then_some(index)
        };
        Ok((hits.into_iter().map(index).collect(), count))
    },
};

const CHILDREN_GONE: Ring = Ring {
    address: layout::MAILBOX_ADDR + layout::MAILBOX_CHILDREN_GONE_OUT_OFFSET,
    capacity: layout::NAME_ENTRIES,
    store: |ram, index, _, _| {
        // Names are half words, unlike the other rings' entries.
        let names = CHILDREN_GONE.address + layout::NAME_RING_NAMES_OFFSET;
        let name = u16::try_from(index).unwrap_or_default();
        ram.write_in_word(
            names + index % CHILDREN_GONE.capacity * 2,
            &name.to_be_bytes(),
        )
    },
    stores: 1,
    read: |mailbox, seen| {
        let (names, count) = mailbox.read_children_gone_out(seen)?;
        let indices = names.into_iter().map(|name| Some(u32::from(name)));
        Ok((indices.collect(), count))
    },
};

impl Ring {
    fn store(&self, process: &FakeProcess, index: u32, store: usize) -> io::Result<()> {
        let entry = self.address + 4 + index % self.capacity * 4;
        (self.store)(&N64Ram::new(process, 0), index, entry, store)
    }

    fn count(&self, process: &FakeProcess, count: u32) -> io::Result<()> {
        N64Ram::new(process, 0).write(self.address, &count.to_be_bytes())
    }

    /// Has the game write `added` more entries while the bridge reads the ring twice, in every
    /// order there is, after `before` of them, of which the bridge has had all but `unread`.
    fn try_every_order(&self, before: u32, unread: u32, added: u32) -> io::Result<()> {
        /// More than two reads of a ring make.
        const CALLS: usize = 8;
        let process = game();
        let steps_each = self.stores + 1;
        let step = |at: usize| {
            let index = before + u32::try_from(at / steps_each).map_err(io::Error::other)?;
            match at % steps_each {
                // Last of an entry's, as in the game: the count.
                store if store == self.stores => self.count(&process, index + 1),
                store => self.store(&process, index, store),
            }
        };
        let steps = steps_each * usize::try_from(added).map_err(io::Error::other)?;
        for way in interleavings(steps, CALLS) {
            for index in before.saturating_sub(self.capacity)..before {
                for store in 0..self.stores {
                    self.store(&process, index, store)?;
                }
            }
            self.count(&process, before)?;
            let racing = Interleaved::new(&process, |call| run_due(&way, call, step));
            let mailbox = Mailbox::new(N64Ram::new(&racing, 0));
            let seen = before - unread;
            let (mut taken, count) = (self.read)(&mailbox, seen)?;
            let (more, _) = (self.read)(&mailbox, count)?;
            taken.extend(more);
            self.check(&taken, seen, before, before + added, &way);
        }
        Ok(())
    }

    /// Checks the entries `taken` of those from `seen` on, `before` of them there at first and
    /// `after` in the end.
    fn check(&self, taken: &[Option<u32>], seen: u32, before: u32, after: u32, way: &[usize]) {
        let what = format!("{taken:?} of {seen}..{before}..{after}, the game's stores at {way:?}");
        let whole: Vec<u32> = taken.iter().copied().flatten().collect();
        assert_eq!(whole.len(), taken.len(), "not whole: {what}");
        assert!(whole.is_sorted_by(|a, b| a < b), "out of order: {what}");
        assert!(
            whole.iter().all(|index| (seen..after).contains(index)),
            "none of these: {what}"
        );
        // Only what the game wrote over, or was about to, is ever lost.
        let kept = seen.max((after + 1).saturating_sub(self.capacity));
        assert!(
            (kept..before).all(|index| whole.contains(&index)),
            "lost: {what}"
        );
    }
}

#[test]
fn an_entry_written_as_a_ring_is_read_is_taken_once_and_whole() -> io::Result<()> {
    for ring in [HITS, CHILDREN_GONE] {
        let full = ring.capacity;
        // The ring full of news, from its start on and from its middle on, then one short of
        // it, then nearly none; and with more missed than it holds.
        for (before, unread) in [
            (full, full),
            (full + 5, full),
            (full + 5, full - 1),
            (full + 5, 2),
            (full + 5, full + 3),
        ] {
            ring.try_every_order(before, unread, 1)?;
        }
    }
    // The game two entries further on, as when Windows gives the bridge no time.
    HITS.try_every_order(HITS.capacity + 5, HITS.capacity, 2)
}

#[test]
fn a_mario_published_as_he_is_read_is_of_one_moment() -> io::Result<()> {
    const OLD: [u8; PLAYER_STATE_SIZE] = [1; PLAYER_STATE_SIZE];
    const NEW: [u8; PLAYER_STATE_SIZE] = [2; PLAYER_STATE_SIZE];
    let process = game();
    let ram = N64Ram::new(&process, 0);
    let sequence = LOCAL_PLAYER_ADDRESS + SEQUENCE_OFFSET;
    let step = |at: usize| match at {
        0 => ram.write(sequence, &3_u32.to_be_bytes()),
        1 => ram.write(LOCAL_PLAYER_ADDRESS, &NEW[..16]),
        2 => ram.write(LOCAL_PLAYER_ADDRESS + 16, &NEW[16..]),
        _ => ram.write(sequence, &4_u32.to_be_bytes()),
    };
    let mut seen = [0; 3];
    // Two tries at three reads each, and the start of a third.
    for way in interleavings(4, 7) {
        publish(&process, &OLD, 2)?;
        let racing = Interleaved::new(&process, |call| run_due(&way, call, step));
        let read = Mailbox::new(N64Ram::new(&racing, 0)).read_local_published()?;
        let which = match read {
            Some((OLD, 2)) => 0,
            Some((NEW, 4)) => 1,
            None => 2,
            torn => unreachable!("{torn:?}, the game's stores at {way:?}"),
        };
        if let Some(times) = seen.get_mut(which) {
            *times += 1;
        }
    }
    // Both were read, or the orders tried say nothing.
    assert!(seen[0] > 0 && seen[1] > 0, "{seen:?}");
    Ok(())
}

#[test]
fn a_player_written_as_the_game_reads_them_is_of_one_moment() -> io::Result<()> {
    const OLD: [u8; PLAYER_STATE_SIZE] = [1; PLAYER_STATE_SIZE];
    const NEW: [u8; PLAYER_STATE_SIZE] = [2; PLAYER_STATE_SIZE];
    let process = game();
    let ram = N64Ram::new(&process, 0);
    let slot = RemoteSlot::new(3).unwrap_or_else(|| unreachable!("a slot"));
    let address = slot.address();
    let mut seen = [0; 3];
    // The game's own reads, each before any of the four calls a write is made with, or after.
    for way in interleavings(4, 4) {
        Mailbox::new(N64Ram::new(&process, 0)).write_remote_player(slot, &OLD)?;
        // The sequence before and after, and the state in halves between.
        let (before, after) = (Cell::new(0), Cell::new(0));
        let state = RefCell::new([0; PLAYER_STATE_SIZE]);
        let step = |at: usize| {
            let mut state = state.borrow_mut();
            let (first, second) = state.split_at_mut(16);
            match at {
                0 => before.set(ram.read_u32(address + SEQUENCE_OFFSET)?),
                1 => ram.read(address, first)?,
                2 => ram.read(address + 16, second)?,
                _ => after.set(ram.read_u32(address + SEQUENCE_OFFSET)?),
            }
            Ok(())
        };
        let racing = Interleaved::new(&process, |call| run_due(&way, call, step));
        Mailbox::new(N64Ram::new(&racing, 0)).write_remote_player(slot, &NEW)?;
        run_due(&way, 4, step)?;
        let (before, after) = (before.get(), after.get());
        let which = if before != after || before % 2 != 0 {
            2
        } else if *state.borrow() == OLD {
            0
        } else {
            assert_eq!(*state.borrow(), NEW, "the game's reads at {way:?}");
            1
        };
        if let Some(times) = seen.get_mut(which) {
            *times += 1;
        }
    }
    assert!(seen.iter().all(|&times| times > 0), "{seen:?}");
    Ok(())
}
