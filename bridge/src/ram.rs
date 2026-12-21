//! N64 RAM addressing and byte order, and finding RAM inside an emulator's memory.

use std::io;
use std::thread;
use std::time::Duration;

/// Size of the N64 RAM map with the Expansion Pak, which B3313 requires.
pub const RAM_SIZE: u32 = 0x0080_0000;

/// Start of the N64's cached RAM segment, where game code addresses its memory.
const KSEG0_BASE: u32 = 0x8000_0000;

/// The game's own code: ROM offset `0x1000` is loaded here at boot.
const CODE_SIGNATURE_ADDRESS: u32 = 0x8024_6000;
const CODE_SIGNATURE_ROM_RANGE: std::ops::Range<usize> = 0x1000..0x1040;
/// The game's count of the frames it has run, in every version: it stands still only while
/// the game does not run at all.
pub(crate) const GLOBAL_TIMER_ADDRESS: u32 = 0x8032_D5D4;
const WORD_SIZE: usize = 4;
const LIVE_CHECK_DELAY: Duration = Duration::from_millis(500);
/// How much of a region is read at a time while looking for the game's code: whole words, and
/// far more than the signature.
const SCAN_CHUNK: usize = 4 << 20;
const _: () = assert!(
    SCAN_CHUNK.is_multiple_of(WORD_SIZE)
        && (CODE_SIGNATURE_ROM_RANGE.end - CODE_SIGNATURE_ROM_RANGE.start) < SCAN_CHUNK
);

/// Reads and writes another process's memory.
pub trait ProcessMemory {
    /// Fills `buffer` from `address`.
    ///
    /// # Errors
    /// Fails if the whole range cannot be read, as when the process has exited.
    fn read(&self, address: usize, buffer: &mut [u8]) -> io::Result<()>;

    /// Writes `data` to `address`.
    ///
    /// # Errors
    /// Fails if the whole range cannot be written.
    fn write(&self, address: usize, data: &[u8]) -> io::Result<()>;

    /// Returns each readable region the process has mapped (on Windows, committed).
    fn readable_regions(&self) -> Vec<Region>;

    /// Returns the parts of those regions the process has in use: the memory it has touched
    /// and still holds. All of them, for a process that cannot tell.
    fn regions_in_use(&self) -> Vec<Region> {
        self.readable_regions()
    }

    /// Whether the process has ended. Its memory then reads as holding nothing at all, which
    /// alone looks like a game that has not started yet, or one the emulator has moved.
    fn has_exited(&self) -> bool;
}

/// A readable range of another process's memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub address: usize,
    pub size: usize,
}

/// How much of an emulator's memory is searched for the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Search {
    /// Only the memory the emulator has in use, which a running game's RAM is. An emulator
    /// sets aside far more than it uses, and Windows gives it real memory for none of that
    /// until it is touched; reading it counts. Searching all of the emulator took 5 seconds
    /// and left it holding 1.5 GB more, for as long as it ran. Linux makes no such charge,
    /// and the search is only quicker for it.
    InUse,
    /// All of it, at that price: for a game whose code Windows has taken out of memory, as
    /// it may from a program long idle or a PC short of memory. Linux counts a page it has
    /// swapped out as in use, so there this finds nothing `InUse` did not.
    Everything,
}

/// Converts a game address such as `0x8033_B170` into an offset from the start of RAM.
///
/// Returns `None` for addresses outside cached RAM, or when `length` bytes would run past its end.
#[must_use]
pub const fn ram_offset(address: u32, length: u32) -> Option<u32> {
    let Some(offset) = address.checked_sub(KSEG0_BASE) else {
        return None;
    };
    let Some(end) = offset.checked_add(length) else {
        return None;
    };
    if end <= RAM_SIZE { Some(offset) } else { None }
}

/// Swaps each 32-bit word between big-endian N64 order and the host order the core stores it in.
///
/// The core keeps RAM as host-endian words, so byte `n` of a big-endian word lives at `n ^ 3`.
/// Applying this twice restores the input. Trailing bytes that do not fill a word are left as is.
pub fn swap_words_in_place(bytes: &mut [u8]) {
    for word in bytes.as_chunks_mut::<4>().0 {
        word.reverse();
    }
}

fn invalid_input(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Big-endian view of N64 RAM, stored as host-endian words at `base` in another process.
#[derive(Debug)]
pub struct N64Ram<'a, M> {
    memory: &'a M,
    base: usize,
}

impl<'a, M: ProcessMemory> N64Ram<'a, M> {
    #[must_use]
    pub const fn new(memory: &'a M, base: usize) -> Self {
        Self { memory, base }
    }

    /// Where in the other process the RAM begins.
    #[must_use]
    pub const fn base(&self) -> usize {
        self.base
    }

    /// Has this view read and write the RAM that begins at `base` from now on: where the
    /// emulator keeps the game after loading it again, which it may do anywhere in its memory.
    pub const fn move_to(&mut self, base: usize) {
        self.base = base;
    }

    /// Only whole, aligned words are allowed, so no access has to merge with its neighbours.
    fn host_address(&self, address: u32, length: usize) -> io::Result<usize> {
        let outside = || invalid_input(format!("{address:#x} + {length:#x} is outside N64 RAM"));
        let length_u32 = u32::try_from(length).map_err(|_| outside())?;
        let offset = ram_offset(address, length_u32).ok_or_else(outside)?;
        if !offset.is_multiple_of(4) || !length.is_multiple_of(WORD_SIZE) {
            return Err(invalid_input(format!(
                "{address:#x} + {length:#x} is not whole words"
            )));
        }
        let offset = usize::try_from(offset).map_err(|_| outside())?;
        self.base.checked_add(offset).ok_or_else(outside)
    }

    /// Fills `buffer` with the big-endian bytes at game address `address`.
    ///
    /// # Errors
    /// Fails if the range is not whole words inside RAM, or cannot be read.
    pub fn read(&self, address: u32, buffer: &mut [u8]) -> io::Result<()> {
        let host = self.host_address(address, buffer.len())?;
        self.memory.read(host, buffer)?;
        swap_words_in_place(buffer);
        Ok(())
    }

    /// Reads a big-endian word.
    ///
    /// # Errors
    /// Fails if the address is not an aligned word inside RAM, or cannot be read.
    pub fn read_u32(&self, address: u32) -> io::Result<u32> {
        let mut word = [0; WORD_SIZE];
        self.read(address, &mut word)?;
        Ok(u32::from_be_bytes(word))
    }

    /// Writes big-endian `data` to game address `address`.
    ///
    /// # Errors
    /// Fails if the range is not whole words inside RAM, or cannot be written.
    pub fn write(&self, address: u32, data: &[u8]) -> io::Result<()> {
        let host = self.host_address(address, data.len())?;
        // Swapped on the stack: the session writes many times a frame, nearly all of them a
        // word or a record of a few dozen bytes.
        let mut small = [0; SMALL_WRITE];
        let mut large = Vec::new();
        let swapped = if let Some(swapped) = small.get_mut(..data.len()) {
            swapped
        } else {
            large.resize(data.len(), 0);
            large.as_mut_slice()
        };
        swapped.copy_from_slice(data);
        swap_words_in_place(swapped);
        self.memory.write(host, swapped)
    }

    /// The other process, whose memory this view reads and writes.
    #[must_use]
    pub const fn memory(&self) -> &'a M {
        self.memory
    }

    /// Writes big-endian `data` to game address `address`, all of it within one word, and
    /// nothing else of that word: where the game may change the rest of it meanwhile, as a
    /// whole word read, changed and written back would undo.
    ///
    /// # Errors
    /// Fails if `data` is empty or reaches past the word's end, the word is outside RAM, or it
    /// cannot be written.
    pub fn write_in_word(&self, address: u32, data: &[u8]) -> io::Result<()> {
        let within = usize::try_from(address % 4).unwrap_or(WORD_SIZE);
        if data.is_empty() || within + data.len() > WORD_SIZE {
            return Err(invalid_input(format!(
                "{address:#x} + {:#x} is not within one word",
                data.len()
            )));
        }
        let host = self.host_address(address - address % 4, WORD_SIZE)?;
        // Byte n of a big-endian word is at n ^ 3: the span is the same bytes backwards, as
        // far from the word's end as it is from its start in the game's order.
        let mut swapped = data.to_vec();
        swapped.reverse();
        self.memory
            .write(host + (WORD_SIZE - within - data.len()), &swapped)
    }
}

/// The most bytes a write swaps on the stack; longer ones take a buffer of their own.
const SMALL_WRITE: usize = 512;

/// Returns every RAM base whose code matches `rom`, searching `regions`.
fn find_signature_bases<M: ProcessMemory>(
    memory: &M,
    rom: &[u8],
    regions: &[Region],
) -> io::Result<Vec<usize>> {
    let mut needle = rom
        .get(CODE_SIGNATURE_ROM_RANGE)
        .ok_or_else(|| invalid_input("the ROM is too small".to_owned()))?
        .to_vec();
    swap_words_in_place(&mut needle);
    let first_word = *needle
        .first_chunk::<WORD_SIZE>()
        .ok_or_else(|| invalid_input("the code signature is empty".to_owned()))?;

    let code_offset = ram_offset(CODE_SIGNATURE_ADDRESS, 0)
        .and_then(|offset| usize::try_from(offset).ok())
        .ok_or_else(|| invalid_input("the code signature is outside RAM".to_owned()))?;
    let mut bases = Vec::new();
    let mut data = Vec::new();
    // Each chunk begins this far after the last: one word less than would leave a signature
    // that ends a chunk to be found again at the start of the next.
    let step = SCAN_CHUNK - needle.len() + WORD_SIZE;
    for region in regions {
        // A chunk at a time: a region may be gigabytes, and reading it whole took as much
        // memory again here.
        for offset in (0..region.size).step_by(step) {
            data.resize(SCAN_CHUNK.min(region.size - offset), 0);
            // Regions can vanish between listing and reading, which only means nothing to find
            // there.
            if memory.read(region.address + offset, &mut data).is_err() {
                continue;
            }
            // RAM is an array of words, so only word offsets need checking, and a cheap
            // comparison of the first word rules out almost all of them.
            for (index, word) in data.as_chunks::<WORD_SIZE>().0.iter().enumerate() {
                let start = index * WORD_SIZE;
                if *word == first_word && data.get(start..start + needle.len()) == Some(&needle) {
                    bases.extend((region.address + offset + start).checked_sub(code_offset));
                }
            }
        }
    }
    Ok(bases)
}

/// Picks the candidate whose game timer advances: stale copies of the code never tick.
fn choose_live_base<M: ProcessMemory>(
    memory: &M,
    bases: &[usize],
    delay: Duration,
) -> io::Result<usize> {
    let timer = |base| N64Ram::new(memory, base).read_u32(GLOBAL_TIMER_ADDRESS);
    let before: Vec<_> = bases
        .iter()
        .filter_map(|&base| timer(base).ok().map(|value| (base, value)))
        .collect();
    // With no candidate there is no timer to wait on.
    if !before.is_empty() {
        thread::sleep(delay);
    }
    before
        .into_iter()
        .find(|&(base, value)| timer(base).is_ok_and(|now| now != value))
        .map(|(base, _)| base)
        .ok_or_else(|| {
            // The emulator's copy of the ROM holds the code too, and never runs: only a copy the
            // game has marked as its own at boot is its RAM, standing still.
            let marked = bases.iter().any(|&base| is_marked(memory, base));
            // Said to the player as why they could not join, so in words of what they see.
            let error: Box<dyn std::error::Error + Send + Sync> = if marked {
                Box::new(NotRunning)
            } else if bases.is_empty() {
                "the emulator is not running this game's ROM".into()
            } else {
                // Only the emulator's copy of the ROM holds the code: the game has not booted.
                "the game has not started in the emulator".into()
            };
            io::Error::new(io::ErrorKind::NotFound, error)
        })
}

/// Whether the RAM at `base` holds the mailbox's mark, which the game writes at boot: no copy
/// of the ROM, in which the code is found too, has it there.
fn is_marked<M: ProcessMemory>(memory: &M, base: usize) -> bool {
    N64Ram::new(memory, base)
        .read_u32(crate::layout::MAILBOX_ADDR)
        .is_ok_and(|mark| mark == crate::layout::MAILBOX_MAGIC)
}

/// What one look for a moved game read of the timer of each copy the game marked, for the next
/// look to tell by whether it runs.
#[derive(Debug, Default)]
pub struct TimersSeen {
    copies: Vec<(usize, u32)>,
    /// Whether the last look saw a marked copy the look before it did not, which may be the
    /// game loaded again, found once the next look sees it run.
    new_copy: bool,
}

impl TimersSeen {
    /// Whether the last look saw a marked copy elsewhere that the look before it did not.
    #[must_use]
    pub const fn saw_a_new_copy(&self) -> bool {
        self.new_copy
    }
}

/// Looks for the game's RAM somewhere other than at `left`, where it no longer runs: the
/// emulator may load the game again while it runs, and keep it elsewhere in its memory. The
/// place where a copy the game marked runs, if there is one.
///
/// A copy runs if its timer moved on since the look before, as `seen` holds it: a look never
/// waits for a timer to move, as it holds the session up, and an emulator that keeps a marked
/// copy that never runs, as a save state, would have each look wait. So a copy is found at
/// the second look that sees it, which `TimersSeen::saw_a_new_copy` tells a caller to make
/// soon.
///
/// Only the memory the emulator has in use is searched, never all of it (`Search`): a game
/// just started again is in use, and a whole search would leave the emulator holding memory
/// for good and keep a session from its server for seconds.
///
/// # Errors
/// Fails if the ROM is too small.
pub fn find_moved<M: ProcessMemory>(
    memory: &M,
    rom: &[u8],
    left: usize,
    seen: &mut TimersSeen,
) -> io::Result<Option<usize>> {
    let bases = find_signature_bases(memory, rom, &memory.regions_in_use())?;
    // Only copies the game marked can be its RAM: the emulator's copy of the ROM holds the
    // code too, and never runs.
    let timers: Vec<(usize, u32)> = bases
        .into_iter()
        .filter(|&base| base != left && is_marked(memory, base))
        .filter_map(|base| {
            let timer = N64Ram::new(memory, base).read_u32(GLOBAL_TIMER_ADDRESS);
            timer.ok().map(|timer| (base, timer))
        })
        .collect();
    let before = |base| seen.copies.iter().find(|&&(was, _)| was == base);
    let running = timers
        .iter()
        .find(|&&(base, timer)| before(base).is_some_and(|&(_, before)| before != timer));
    let found = running.map(|&(base, _)| base);
    let new_copy = timers.iter().any(|&(base, _)| before(base).is_none());
    *seen = TimersSeen {
        copies: timers,
        new_copy,
    };
    Ok(found)
}

/// The game's RAM was found, in a place the game marked, but none of it runs: it is paused, or
/// its emulator's menu is open. Searching more memory finds no more.
#[derive(Debug)]
pub struct NotRunning;

impl std::fmt::Display for NotRunning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "the game is paused, or the emulator's menu is open: go on with the game and join \
             again",
        )
    }
}

impl std::error::Error for NotRunning {}

/// Whether `error`, from `attach`, says the game's code was found but does not run.
#[must_use]
pub fn found_not_running(error: &io::Error) -> bool {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<NotRunning>())
        .is_some()
}

/// Locates the live N64 RAM inside an emulator running `rom`, looking through as much of its
/// memory as `search` says.
///
/// # Errors
/// Fails if the ROM is too small, or no copy of its code belongs to a running game.
pub fn attach<'a, M: ProcessMemory>(
    memory: &'a M,
    rom: &[u8],
    search: Search,
) -> io::Result<N64Ram<'a, M>> {
    let regions = match search {
        Search::InUse => memory.regions_in_use(),
        Search::Everything => memory.readable_regions(),
    };
    let bases = find_signature_bases(memory, rom, &regions)?;
    let base = choose_live_base(memory, &bases, LIVE_CHECK_DELAY)?;
    Ok(N64Ram::new(memory, base))
}

#[cfg(test)]
pub mod testing {
    use super::{ProcessMemory, Region};
    use std::cell::{Cell, RefCell};
    use std::io;

    /// A process with one region of memory, starting at `start`.
    #[derive(Debug)]
    pub struct FakeProcess {
        pub start: usize,
        pub bytes: RefCell<Vec<u8>>,
        /// Where each write went, in the order they were made: the game reads the same
        /// memory at any moment, so the order of a record's writes is part of what is right.
        pub written: RefCell<Vec<usize>>,
        /// Where each read began and how long it was, in the order they were made: as for the
        /// writes, the order of a record's reads is part of what is right.
        pub reads: RefCell<Vec<(usize, usize)>>,
        /// The parts of the region the process has in use, if it is not all of it.
        pub in_use: RefCell<Option<Vec<Region>>>,
        /// A part of the region the process has given back: no longer mapped, so neither
        /// read nor written, nor listed.
        pub freed: Cell<Option<Region>>,
        /// Words, by their address, that a running game counts up: each is one more every
        /// time it is read, as a game's timer is whenever it is looked at twice.
        pub ticking: RefCell<Vec<usize>>,
        /// Whether the process has ended.
        pub exited: Cell<bool>,
    }

    impl FakeProcess {
        #[must_use]
        pub fn new(start: usize, size: usize) -> Self {
            Self {
                start,
                bytes: RefCell::new(vec![0; size]),
                written: RefCell::new(Vec::new()),
                reads: RefCell::new(Vec::new()),
                in_use: RefCell::new(None),
                freed: Cell::new(None),
                ticking: RefCell::new(Vec::new()),
                exited: Cell::new(false),
            }
        }

        /// Fails for a range that touches memory given back.
        fn mapped(&self, address: usize, length: usize) -> io::Result<()> {
            let freed = self.freed.get().is_some_and(|freed| {
                address < freed.address + freed.size && freed.address < address + length
            });
            if freed {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(())
        }

        /// Counts up each ticking word in the `length` bytes at `address`.
        fn tick(&self, address: usize, length: usize) {
            let ticking = self.ticking.borrow();
            let mut bytes = self.bytes.borrow_mut();
            for &word in ticking.iter() {
                if !(address..address + length).contains(&word) {
                    continue;
                }
                let offset = word.wrapping_sub(self.start);
                if let Some(word) = bytes.get_mut(offset..offset.wrapping_add(4)) {
                    // RAM is kept as host-endian words, little-endian on these builds' PCs.
                    let mut value = [0; 4];
                    value.copy_from_slice(word);
                    let next = u32::from_le_bytes(value).wrapping_add(1);
                    word.copy_from_slice(&next.to_le_bytes());
                }
            }
        }
    }

    impl ProcessMemory for FakeProcess {
        fn read(&self, address: usize, buffer: &mut [u8]) -> io::Result<()> {
            self.mapped(address, buffer.len())?;
            let offset = address.wrapping_sub(self.start);
            {
                let bytes = self.bytes.borrow();
                let source = bytes
                    .get(offset..offset.wrapping_add(buffer.len()))
                    .ok_or(io::ErrorKind::PermissionDenied)?;
                buffer.copy_from_slice(source);
            }
            self.reads.borrow_mut().push((offset, buffer.len()));
            self.tick(address, buffer.len());
            Ok(())
        }

        fn write(&self, address: usize, data: &[u8]) -> io::Result<()> {
            self.mapped(address, data.len())?;
            let offset = address.wrapping_sub(self.start);
            let mut bytes = self.bytes.borrow_mut();
            let target = bytes
                .get_mut(offset..offset.wrapping_add(data.len()))
                .ok_or(io::ErrorKind::PermissionDenied)?;
            target.copy_from_slice(data);
            self.written.borrow_mut().push(offset);
            Ok(())
        }

        fn readable_regions(&self) -> Vec<Region> {
            let (start, end) = (self.start, self.start + self.bytes.borrow().len());
            let Some(freed) = self.freed.get() else {
                return vec![Region {
                    address: start,
                    size: end - start,
                }];
            };
            // What is left on either side of the memory given back.
            let freed_end = freed.address + freed.size;
            [(start, freed.address.min(end)), (freed_end.max(start), end)]
                .into_iter()
                .filter(|(from, to)| from < to)
                .map(|(from, to)| Region {
                    address: from,
                    size: to - from,
                })
                .collect()
        }

        fn regions_in_use(&self) -> Vec<Region> {
            let in_use = self.in_use.borrow().clone();
            in_use.unwrap_or_else(|| self.readable_regions())
        }

        fn has_exited(&self) -> bool {
            self.exited.get()
        }
    }

    /// A process whose program runs between the reads and writes made of it, as an emulator
    /// does: before each of them, `before` is told its number, from 0 on, to do then what the
    /// program would.
    pub struct Interleaved<'a> {
        process: &'a FakeProcess,
        calls: Cell<usize>,
        before: Box<dyn Fn(usize) -> io::Result<()> + 'a>,
    }

    impl std::fmt::Debug for Interleaved<'_> {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Interleaved")
                .field("calls", &self.calls)
                .finish_non_exhaustive()
        }
    }

    impl<'a> Interleaved<'a> {
        #[must_use]
        pub fn new(
            process: &'a FakeProcess,
            before: impl Fn(usize) -> io::Result<()> + 'a,
        ) -> Self {
            Self {
                process,
                calls: Cell::new(0),
                before: Box::new(before),
            }
        }

        fn called(&self) -> io::Result<()> {
            (self.before)(self.calls.replace(self.calls.get() + 1))
        }
    }

    impl ProcessMemory for Interleaved<'_> {
        fn read(&self, address: usize, buffer: &mut [u8]) -> io::Result<()> {
            self.called()?;
            self.process.read(address, buffer)
        }

        fn write(&self, address: usize, data: &[u8]) -> io::Result<()> {
            self.called()?;
            self.process.write(address, data)
        }

        fn readable_regions(&self) -> Vec<Region> {
            self.process.readable_regions()
        }

        fn has_exited(&self) -> bool {
            self.process.has_exited()
        }
    }

    /// Every way `steps` steps, in their order, can fall before the calls numbered 0 to
    /// `calls`: for each, the call each step comes before.
    #[must_use]
    pub fn interleavings(steps: usize, calls: usize) -> Vec<Vec<usize>> {
        let mut ways = vec![Vec::new()];
        for _ in 0..steps {
            ways = ways
                .into_iter()
                .flat_map(|way: Vec<usize>| {
                    let earliest = way.last().copied().unwrap_or(0);
                    (earliest..=calls).map(move |call| {
                        let mut way = way.clone();
                        way.push(call);
                        way
                    })
                })
                .collect();
        }
        ways
    }

    /// A ROM with code where the game's is known by, of no two words alike.
    #[must_use]
    pub fn rom() -> Vec<u8> {
        let mut rom = vec![0; super::CODE_SIGNATURE_ROM_RANGE.end];
        for (index, byte) in rom.iter_mut().enumerate() {
            *byte = u8::try_from(index & 0x7F).unwrap_or(0) | 0x80;
        }
        rom
    }

    /// Has a game of `rom` run in `process` with its RAM at `base`: its code where it loads
    /// it, and its count of frames counting.
    ///
    /// # Errors
    /// Fails if the ROM is too small, or the RAM is not in the process.
    pub fn run_game(process: &FakeProcess, base: usize, rom: &[u8]) -> io::Result<()> {
        let ram = super::N64Ram::new(process, base);
        let code = rom
            .get(super::CODE_SIGNATURE_ROM_RANGE)
            .ok_or(io::ErrorKind::InvalidInput)?;
        ram.write(super::CODE_SIGNATURE_ADDRESS, code)?;
        let timer = ram.host_address(super::GLOBAL_TIMER_ADDRESS, 4)?;
        process.ticking.borrow_mut().push(timer);
        Ok(())
    }

    /// Has the game with its RAM at `base` in `process` stand still.
    ///
    /// # Errors
    /// Fails if the RAM is not in the process.
    pub fn stop_game(process: &FakeProcess, base: usize) -> io::Result<()> {
        let timer =
            super::N64Ram::new(process, base).host_address(super::GLOBAL_TIMER_ADDRESS, 4)?;
        process.ticking.borrow_mut().retain(|&word| word != timer);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::testing::FakeProcess;
    use super::{
        CODE_SIGNATURE_ROM_RANGE, N64Ram, ProcessMemory, RAM_SIZE, Region, SCAN_CHUNK, TimersSeen,
        choose_live_base, find_signature_bases, ram_offset, swap_words_in_place,
    };
    use std::io;
    use std::time::Duration;

    #[test]
    fn ram_offset_maps_cached_addresses() {
        assert_eq!(ram_offset(0x8033_B170, 4), Some(0x0033_B170));
        assert_eq!(ram_offset(0x8000_0000, RAM_SIZE), Some(0));
    }

    #[test]
    fn ram_offset_rejects_addresses_outside_ram() {
        assert_eq!(ram_offset(0x7FFF_FFFF, 1), None);
        assert_eq!(ram_offset(0x8080_0000, 1), None);
        assert_eq!(ram_offset(0x807F_FFFF, 2), None);
        assert_eq!(ram_offset(0xFFFF_FFFF, u32::MAX), None);
    }

    #[test]
    fn swap_matches_observed_rom_code_layout() {
        // Bytes at ROM 0x1000, which RetroArch held in this order when read from a live process.
        let mut bytes = [0x3C, 0x08, 0x80, 0x34, 0x3C, 0x09, 0x00, 0x02];
        swap_words_in_place(&mut bytes);
        assert_eq!(bytes, [0x34, 0x80, 0x08, 0x3C, 0x02, 0x00, 0x09, 0x3C]);
    }

    #[test]
    fn swap_leaves_trailing_partial_word_alone() {
        let mut bytes = [1, 2, 3, 4, 5, 6];
        swap_words_in_place(&mut bytes);
        assert_eq!(bytes, [4, 3, 2, 1, 5, 6]);
    }

    #[test]
    fn writes_store_host_order_and_read_back_big_endian() {
        let process = FakeProcess::new(0x1000, 16);
        let ram = N64Ram::new(&process, 0x1000);

        ram.write(0x8000_0004, &[1, 2, 3, 4]).unwrap_or_default();

        assert_eq!(process.bytes.borrow().get(4..8), Some(&[4, 3, 2, 1][..]));
        assert_eq!(ram.read_u32(0x8000_0004).ok(), Some(0x0102_0304));
    }

    /// Short writes are swapped on the stack and long ones apart: both land whole.
    #[test]
    fn writes_of_any_length_land_whole_in_host_order() -> io::Result<()> {
        let process = FakeProcess::new(0, 0x1000);
        let ram = N64Ram::new(&process, 0);
        for length in [4, super::SMALL_WRITE, super::SMALL_WRITE + 4, 0x800] {
            let data: Vec<u8> = (0..length)
                .map(|at| u8::try_from(at % 251).unwrap_or(0))
                .collect();
            ram.write(0x8000_0100, &data)?;
            let mut back = vec![0; length];
            ram.read(0x8000_0100, &mut back)?;
            assert_eq!(back, data, "{length} bytes");
            let stored = process.bytes.borrow().get(0x100..0x104).map(<[u8]>::to_vec);
            assert_eq!(stored, Some(vec![3, 2, 1, 0]), "{length} bytes");
        }
        Ok(())
    }

    #[test]
    fn a_write_within_a_word_changes_only_the_bytes_it_names() -> io::Result<()> {
        let process = FakeProcess::new(0x1000, 16);
        let ram = N64Ram::new(&process, 0x1000);
        ram.write(0x8000_0004, &[1, 2, 3, 4])?;

        ram.write_in_word(0x8000_0005, &[0xAA])?;
        assert_eq!(ram.read_u32(0x8000_0004)?, 0x01AA_0304);
        ram.write_in_word(0x8000_0006, &[0xBB, 0xCC])?;
        assert_eq!(ram.read_u32(0x8000_0004)?, 0x01AA_BBCC);
        ram.write_in_word(0x8000_0004, &[0xDD, 0xEE])?;
        assert_eq!(ram.read_u32(0x8000_0004)?, 0xDDEE_BBCC);
        assert_eq!(
            process.bytes.borrow().get(4..8),
            Some(&[0xCC, 0xBB, 0xEE, 0xDD][..])
        );
        // Nothing reaching into the next word, and nothing at all, is a write within one.
        assert!(ram.write_in_word(0x8000_0007, &[0, 0]).is_err());
        assert!(ram.write_in_word(0x8000_0004, &[]).is_err());
        assert_eq!(ram.read_u32(0x8000_0008)?, 0);
        Ok(())
    }

    #[test]
    fn partial_words_and_addresses_outside_ram_are_rejected() {
        let process = FakeProcess::new(0, 16);
        let ram = N64Ram::new(&process, 0);

        assert!(ram.write(0x8000_0002, &[0; 4]).is_err());
        assert!(ram.write(0x8000_0000, &[0; 3]).is_err());
        assert!(ram.write(0x7FFF_FFFC, &[0; 4]).is_err());
        assert!(ram.write(0x807F_FFFC, &[0; 8]).is_err());
        assert!(process.bytes.borrow().iter().all(|&byte| byte == 0));
    }

    fn rom_with_signature() -> Vec<u8> {
        let mut rom = vec![0; CODE_SIGNATURE_ROM_RANGE.end];
        for (index, byte) in rom.iter_mut().enumerate() {
            *byte = u8::try_from(index & 0x7F).unwrap_or(0) | 0x80;
        }
        rom
    }

    #[test]
    fn signature_scan_finds_host_order_code_and_maps_it_to_a_ram_base() {
        let rom = rom_with_signature();
        let signature = rom.get(CODE_SIGNATURE_ROM_RANGE).unwrap_or_default();
        let mut host_order = signature.to_vec();
        swap_words_in_place(&mut host_order);

        // The code loads 0x246000 bytes into RAM, so its region starts well before it.
        let process = FakeProcess::new(0x1000_0000, 0x0025_0000);
        process
            .write(0x1000_0000 + 0x10 + 0x24_6000, &host_order)
            .unwrap_or_default();

        let everywhere = process.readable_regions();
        let bases = find_signature_bases(&process, &rom, &everywhere).unwrap_or_default();

        assert_eq!(bases, [0x1000_0010]);
    }

    #[test]
    fn signature_scan_finds_code_wherever_it_falls_among_the_chunks_read() {
        let rom = rom_with_signature();
        let mut host_order = rom
            .get(CODE_SIGNATURE_ROM_RANGE)
            .unwrap_or_default()
            .to_vec();
        swap_words_in_place(&mut host_order);
        // The code is 0x246000 into RAM, so a base is that far before where it is found.
        let code = 0x24_6000;
        // Where the signature is in the region, which is read from its start.
        let places = [
            // Ending the first chunk exactly, and so also beginning the second's overlap.
            SCAN_CHUNK - host_order.len(),
            // Across the end of the first chunk.
            SCAN_CHUNK - 8,
            // Well into the second.
            SCAN_CHUNK + 0x1000,
        ];
        for place in places {
            let process = FakeProcess::new(0x1000_0000, 2 * SCAN_CHUNK);
            process
                .write(0x1000_0000 + place, &host_order)
                .unwrap_or_default();
            let everywhere = process.readable_regions();
            let bases = find_signature_bases(&process, &rom, &everywhere).unwrap_or_default();
            assert_eq!(bases, [0x1000_0000 + place - code], "at {place:#x}");
        }
    }

    #[test]
    fn signature_scan_ignores_big_endian_copies() {
        let rom = rom_with_signature();
        let signature = rom.get(CODE_SIGNATURE_ROM_RANGE).unwrap_or_default();
        let process = FakeProcess::new(0x1000_0000, 0x0025_0000);
        process
            .write(0x1000_0000 + 0x24_6000, signature)
            .unwrap_or_default();

        let everywhere = process.readable_regions();
        assert_eq!(
            find_signature_bases(&process, &rom, &everywhere).ok(),
            Some(vec![])
        );
    }

    #[test]
    fn a_search_of_the_memory_in_use_finds_code_there_and_reads_nothing_else() {
        let rom = rom_with_signature();
        let mut host_order = rom
            .get(CODE_SIGNATURE_ROM_RANGE)
            .unwrap_or_default()
            .to_vec();
        swap_words_in_place(&mut host_order);
        let start = 0x1000_0000;
        let process = FakeProcess::new(start, 0x0050_0000);
        // The code twice: in the page the process has in use, and in memory it only set aside.
        let (used, unused) = (0x24_6000, 0x40_0000);
        for place in [used, unused] {
            process
                .write(start + place, &host_order)
                .unwrap_or_default();
        }
        let page = Region {
            address: start + used,
            size: 0x1000,
        };
        *process.in_use.borrow_mut() = Some(vec![page]);

        let found = |regions: Vec<Region>| find_signature_bases(&process, &rom, &regions).ok();
        assert_eq!(found(process.regions_in_use()), Some(vec![start]));
        let everywhere = found(process.readable_regions());
        assert_eq!(everywhere, Some(vec![start, start + unused - used]));
    }

    /// The emulator loaded the game again elsewhere in its memory while it ran.
    #[test]
    fn a_game_loaded_again_elsewhere_is_found_where_it_runs_and_only_there() -> io::Result<()> {
        use super::testing::{rom, run_game, stop_game};
        let rom = rom();
        let (first, again) = (0, 0x0080_0000);
        let process = FakeProcess::new(0, 2 * again);
        let mark = |base| {
            let mark = crate::layout::MAILBOX_MAGIC.to_be_bytes();
            N64Ram::new(&process, base).write(crate::layout::MAILBOX_ADDR, &mark)
        };
        // The game as it was found, marked and now standing still, and the emulator's copy of
        // the ROM, which holds the code too and is never marked.
        run_game(&process, first, &rom)?;
        mark(first)?;
        stop_game(&process, first)?;
        run_game(&process, 0x0010_0000, &rom)?;
        stop_game(&process, 0x0010_0000)?;
        let mut seen = TimersSeen::default();
        assert_eq!(super::find_moved(&process, &rom, first, &mut seen)?, None);

        // The game started again, which marks itself as it boots: running, as the next look
        // sees by its timer, which has moved on since this one.
        run_game(&process, again, &rom)?;
        mark(again)?;
        assert_eq!(super::find_moved(&process, &rom, first, &mut seen)?, None);
        assert_eq!(
            super::find_moved(&process, &rom, first, &mut seen)?,
            Some(again)
        );
        // Where it runs is not where it moved to.
        let mut from_again = TimersSeen::default();
        for _ in 0..2 {
            let found = super::find_moved(&process, &rom, again, &mut from_again)?;
            assert_eq!(found, None);
        }

        // Only memory in use is read: a game in memory the emulator only set aside is none
        // it runs.
        *process.in_use.borrow_mut() = Some(vec![Region {
            address: 0,
            size: again,
        }]);
        assert_eq!(super::find_moved(&process, &rom, first, &mut seen)?, None);
        Ok(())
    }

    /// A copy the game marked that stands still, as a save state the emulator keeps, is never
    /// taken for the game, and no look waits on it.
    #[test]
    fn a_marked_copy_standing_still_is_not_found_and_no_look_waits_on_it() -> io::Result<()> {
        use super::testing::{rom, run_game, stop_game};
        let rom = rom();
        let (first, kept) = (0, 0x0080_0000);
        let process = FakeProcess::new(0, 2 * kept);
        let mark = crate::layout::MAILBOX_MAGIC.to_be_bytes();
        run_game(&process, kept, &rom)?;
        N64Ram::new(&process, kept).write(crate::layout::MAILBOX_ADDR, &mark)?;
        stop_game(&process, kept)?;

        let mut seen = TimersSeen::default();
        let started = std::time::Instant::now();
        let mut new_each_look = Vec::new();
        for _ in 0..3 {
            assert_eq!(super::find_moved(&process, &rom, first, &mut seen)?, None);
            new_each_look.push(seen.saw_a_new_copy());
        }
        assert!(started.elapsed() < super::LIVE_CHECK_DELAY);
        // Told as new at the first look alone, which a caller follows soon with another.
        assert_eq!(new_each_look, [true, false, false]);
        Ok(())
    }

    #[test]
    fn no_running_game_is_an_error() {
        let process = FakeProcess::new(0, 0x0080_0000);

        assert!(choose_live_base(&process, &[0], Duration::ZERO).is_err());
        assert!(choose_live_base(&process, &[], Duration::ZERO).is_err());
        // Code that never ran is no sign of the game's RAM: the ROM's copy holds it too.
        let unmarked = choose_live_base(&process, &[0], Duration::ZERO);
        assert!(unmarked.is_err_and(|error| !super::found_not_running(&error)));
        // The game's RAM, marked but not running, which a search of more memory would not
        // mend, is told apart from not found.
        let mark = crate::layout::MAILBOX_MAGIC.to_be_bytes();
        let marking = N64Ram::new(&process, 0).write(crate::layout::MAILBOX_ADDR, &mark);
        assert!(marking.is_ok());
        let stood_still = choose_live_base(&process, &[0], Duration::ZERO);
        assert!(stood_still.is_err_and(|error| super::found_not_running(&error)));
        let nowhere = choose_live_base(&process, &[], Duration::ZERO);
        assert!(nowhere.is_err_and(|error| !super::found_not_running(&error)));
    }
}
