//! Another process's memory, and finding the emulator among the running programs: through the
//! Win32 API on Windows, and through `/proc` and `process_vm_readv` on Linux.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::{EMULATOR, LinuxProcess as Process, emulator_started_by, find_processes};
#[cfg(windows)]
pub use windows::{EMULATOR, WindowsProcess as Process, find_processes};

use crate::ram::Region;

/// RDRAM is 8 MB, so regions this large only waste time and memory to scan.
const MAX_SCANNED_REGION: usize = 1 << 31;
/// The size of a page of memory on x86-64, the one processor these builds are for, on either
/// system.
const PAGE_SIZE: usize = 4096;
/// How many pages the system is asked about at once, whether each is in use: 64 MiB of them.
const PAGES_PER_QUERY: usize = 1 << 14;

/// Adds the range to `runs`, as part of the last one if it begins where that ends.
fn add_run(runs: &mut Vec<Region>, address: usize, size: usize) {
    match runs.last_mut() {
        Some(last) if last.address + last.size == address => last.size += size,
        _ => runs.push(Region { address, size }),
    }
}
