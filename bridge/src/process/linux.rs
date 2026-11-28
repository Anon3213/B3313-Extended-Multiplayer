//! Another process's memory on Linux. `/proc` says what the process has mapped and which pages
//! of it are in memory, and `process_vm_readv` and `process_vm_writev` move the bytes, each in
//! one call. The kernel allows them only to a process allowed to trace the other: under Yama's
//! usual `ptrace_scope` of 1, its parent or a process it named, which the emulators the panel
//! and `b3313-bridge` start name any of the player's own (`emulator::Install::start`).

use super::add_run;
use crate::ram::{ProcessMemory, Region};
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt as _;
use std::path::Path;
use std::ptr;
use std::thread;
use std::time::{Duration, Instant};

/// The emulator's program, as Linux names its process.
pub const EMULATOR: &str = "retroarch";

/// RDRAM is 8 MB, so regions this large only waste time and memory to scan.
const MAX_SCANNED_REGION: usize = 1 << 31;
/// The size of a page of memory on x86-64, the one processor Parallel Launcher runs on under
/// Linux.
const PAGE_SIZE: usize = 4096;
/// How many pages `/proc/<pid>/pagemap` is asked about at once: 64 MiB of them, in 128 KiB.
const PAGES_PER_QUERY: usize = 1 << 14;
/// The size of each page's entry in `pagemap`.
const PAGEMAP_ENTRY: usize = 8;
/// The bits of a page's entry that say the process holds it: in memory, or swapped out.
const PAGE_HELD: u64 = 1 << 63 | 1 << 62;

/// Another process, for reading and writing its memory.
#[derive(Debug)]
pub struct LinuxProcess {
    pid: libc::pid_t,
    /// `/proc/<pid>/stat`, kept open: once the process has ended and been waited for, reading
    /// it fails, though another process may have taken the number since.
    stat: File,
}

impl LinuxProcess {
    /// Opens process `pid` for reading and writing its memory.
    ///
    /// # Errors
    /// Fails if the process does not exist, or this one may not read its memory, saying why.
    pub fn open(pid: u32) -> io::Result<Self> {
        let number =
            libc::pid_t::try_from(pid).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        let process = Self {
            pid: number,
            stat: File::open(format!("/proc/{pid}/stat"))?,
        };
        // Tried now, so that a process this one may not read is said at once, and why.
        if let Some(first) = process.readable_regions().first() {
            let mut byte = [0_u8; 1];
            process
                .read(first.address, &mut byte)
                .map_err(not_allowed)?;
        }
        Ok(process)
    }

    /// Whether the process has ended. Its memory then reads as holding nothing at all, which
    /// alone looks like a game that has not started yet.
    #[must_use]
    pub fn has_exited(&self) -> bool {
        let mut text = [0_u8; 512];
        match self.stat.read_at(&mut text, 0) {
            Ok(length) => text
                .get(..length)
                .and_then(state)
                .is_none_or(|state| matches!(state, b'Z' | b'X')),
            Err(_) => true,
        }
    }
}

/// A process's state, from its `/proc/<pid>/stat`: `Z` for one that has ended and not been
/// waited for, `X` for one being taken away. It follows the program's name in parentheses,
/// which may itself hold any character.
fn state(stat: &[u8]) -> Option<u8> {
    let name_end = stat.iter().rposition(|&byte| byte == b')')?;
    stat.get(name_end + 2).copied()
}

/// The process that started process `pid`, from its `/proc/<pid>/stat`, where it follows the
/// state.
fn parent(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, after_name) = stat.rsplit_once(')')?;
    after_name.split_ascii_whitespace().nth(1)?.parse().ok()
}

/// Whether process `pid` was started by `ancestor`, or by one it started, and so on.
fn descends_from(pid: u32, ancestor: u32) -> bool {
    let mut at = pid;
    // A chain this long is no launcher's: `flatpak`'s sandbox is a few processes deep.
    for _ in 0..32 {
        match parent(at) {
            Some(up) if up == ancestor => return true,
            Some(up) if up > 1 => at = up,
            _ => return false,
        }
    }
    false
}

/// How long a program started to run the emulator may take to become it, or start it: an
/// `AppImage` first mounts itself.
const STARTING: Duration = Duration::from_secs(10);

/// The emulator that the program started as process `started` comes to run: that process once
/// it has become the emulator, as an `AppImage` does, or one it started, as `flatpak` does.
/// `started` itself if neither comes in time, which joining then says.
#[must_use]
pub fn emulator_started_by(started: u32) -> u32 {
    let deadline = Instant::now() + STARTING;
    loop {
        if runs(started, EMULATOR) {
            return started;
        }
        let started_by_it = find_processes(EMULATOR)
            .unwrap_or_default()
            .into_iter()
            .find(|&pid| descends_from(pid, started));
        if let Some(pid) = started_by_it {
            return pid;
        }
        if Instant::now() >= deadline {
            return started;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// The error for a process whose memory may not be read, saying why where that is Linux's
/// guard against one program reading another's.
fn not_allowed(error: io::Error) -> io::Error {
    if error.kind() != io::ErrorKind::PermissionDenied {
        return error;
    }
    let scope = std::fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope").unwrap_or_default();
    let why = match scope.trim() {
        "1" => {
            "Linux lets a program read the memory only of programs it started (Yama's \
             ptrace_scope is 1). Start the game from the panel or with `b3313-bridge play`, \
             which let the bridge read it, rather than from Parallel Launcher."
        }
        "2" | "3" => {
            "Linux lets only an administrator's programs read another program's memory \
             (Yama's ptrace_scope is 2 or more), so the bridge cannot read the game's."
        }
        _ => "Linux does not let the bridge read the emulator's memory.",
    };
    io::Error::new(io::ErrorKind::PermissionDenied, why)
}

/// The process IDs of every running program named `exe`, as `retroarch`: by the file its
/// program was started from, or else by the name it runs under.
///
/// # Errors
/// Fails if Linux cannot list the running processes.
pub fn find_processes(exe: &str) -> io::Result<Vec<u32>> {
    let mut found: Vec<u32> = std::fs::read_dir("/proc")?
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .filter(|&pid| runs(pid, exe))
        .collect();
    found.sort_unstable();
    Ok(found)
}

/// Whether process `pid` runs the program `exe`. Its file is asked first: it is what a symbolic
/// link started it through leads to, and the name a process runs under is cut to 15 bytes.
fn runs(pid: u32, exe: &str) -> bool {
    let program = std::fs::read_link(format!("/proc/{pid}/exe"));
    match program {
        Ok(program) => program.file_name().is_some_and(|name| name == exe),
        // Another user's: its name is all that can be read.
        Err(_) => std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .is_ok_and(|name| name.trim_end() == exe),
    }
}

/// Whether `moved` bytes, as `process_vm_readv` or `process_vm_writev` returned, are all of the
/// `expected`.
fn whole_transfer(moved: isize, expected: usize) -> io::Result<()> {
    let Ok(moved) = usize::try_from(moved) else {
        return Err(io::Error::last_os_error());
    };
    if moved == expected {
        Ok(())
    } else {
        Err(io::Error::from(io::ErrorKind::UnexpectedEof))
    }
}

/// The region a line of `/proc/<pid>/maps` describes, if it can be read and is worth searching:
/// `start-end permissions offset device inode [path]`.
fn readable_region(line: &str) -> Option<Region> {
    let mut fields = line.split_ascii_whitespace();
    let (start, end) = fields.next()?.split_once('-')?;
    let permissions = fields.next()?;
    let path = fields.nth(3).unwrap_or_default();
    let address = usize::from_str_radix(start, 16).ok()?;
    let size = usize::from_str_radix(end, 16).ok()?.checked_sub(address)?;
    // The kernel's own pages, the same in every process; reading some of them fails.
    let is_kernels = matches!(path, "[vvar]" | "[vvar_vclock]" | "[vsyscall]");
    (permissions.starts_with('r') && !is_kernels && size < MAX_SCANNED_REGION)
        .then_some(Region { address, size })
}

impl ProcessMemory for LinuxProcess {
    fn read(&self, address: usize, buffer: &mut [u8]) -> io::Result<()> {
        let local = libc::iovec {
            iov_base: buffer.as_mut_ptr().cast(),
            iov_len: buffer.len(),
        };
        let remote = libc::iovec {
            iov_base: ptr::with_exposed_provenance_mut(address),
            iov_len: buffer.len(),
        };
        // SAFETY: `local` is `buffer`, valid for `buffer.len()` writes for the call, and both
        // lists are one entry long, as passed. The remote range is in the other process, which
        // the kernel checks.
        let moved = unsafe {
            libc::process_vm_readv(self.pid, &raw const local, 1, &raw const remote, 1, 0)
        };
        whole_transfer(moved, buffer.len())
    }

    fn write(&self, address: usize, data: &[u8]) -> io::Result<()> {
        let local = libc::iovec {
            iov_base: data.as_ptr().cast_mut().cast(),
            iov_len: data.len(),
        };
        let remote = libc::iovec {
            iov_base: ptr::with_exposed_provenance_mut(address),
            iov_len: data.len(),
        };
        // SAFETY: `local` is `data`, valid for `data.len()` reads for the call, which writes
        // nothing through it; both lists are one entry long, as passed. The remote range is in
        // the other process, which the kernel checks.
        let moved = unsafe {
            libc::process_vm_writev(self.pid, &raw const local, 1, &raw const remote, 1, 0)
        };
        whole_transfer(moved, data.len())
    }

    fn readable_regions(&self) -> Vec<Region> {
        std::fs::read_to_string(format!("/proc/{}/maps", self.pid))
            .map_or_default(|maps| maps.lines().filter_map(readable_region).collect())
    }

    fn regions_in_use(&self) -> Vec<Region> {
        let regions = self.readable_regions();
        // Linux would not say, as under WSL 1, which has no pagemap: all of it is then taken
        // to be in use, and searched, which misses nothing.
        let Ok(pagemap) = File::open(
            Path::new("/proc")
                .join(self.pid.to_string())
                .join("pagemap"),
        ) else {
            return regions;
        };
        let mut in_use = Vec::new();
        let mut entries = vec![0_u8; PAGES_PER_QUERY * PAGEMAP_ENTRY];
        for region in regions {
            for offset in (0..region.size).step_by(PAGES_PER_QUERY * PAGE_SIZE) {
                let start = region.address + offset;
                let length = (region.size - offset).min(PAGES_PER_QUERY * PAGE_SIZE);
                let read = entries
                    .get_mut(..length.div_ceil(PAGE_SIZE) * PAGEMAP_ENTRY)
                    .zip(u64::try_from(start / PAGE_SIZE * PAGEMAP_ENTRY).ok())
                    .and_then(|(pages, at)| {
                        pagemap.read_exact_at(pages, at).ok().map(|()| &*pages)
                    });
                match read {
                    Some(pages) => {
                        let (pages, _) = pages.as_chunks::<PAGEMAP_ENTRY>();
                        for (index, page) in pages.iter().enumerate() {
                            if u64::from_le_bytes(*page) & PAGE_HELD != 0 {
                                add_run(&mut in_use, start + index * PAGE_SIZE, PAGE_SIZE);
                            }
                        }
                    }
                    None => add_run(&mut in_use, start, length),
                }
            }
        }
        in_use
    }
}

#[cfg(test)]
mod tests {
    use super::{
        LinuxProcess, PAGE_SIZE, descends_from, find_processes, parent, readable_region, state,
    };
    use crate::ram::{ProcessMemory, Region};
    use std::path::Path;

    #[test]
    fn readable_regions_are_read_from_the_map_and_the_kernels_own_left_out() {
        let region = |line| readable_region(line);
        assert_eq!(
            region("7f34157c0000-7f34157c3000 rw-p 00000000 00:00 0"),
            Some(Region {
                address: 0x7f34_157c_0000,
                size: 0x3000
            })
        );
        assert_eq!(
            region("5600a000-5600b000 r--p 00000000 08:01 6334755  /usr/lib/a b.so")
                .map(|r| r.size),
            Some(0x1000)
        );
        assert_eq!(region("5600a000-5600b000 ---p 00000000 00:00 0"), None);
        assert_eq!(
            region("7ffd1000-7ffd5000 r--p 00000000 00:00 0  [vvar]"),
            None
        );
        assert_eq!(region("garbage"), None);
    }

    #[test]
    fn a_process_state_follows_its_name_whatever_the_name_holds() {
        assert_eq!(state(b"42 (retroarch) S 1 42"), Some(b'S'));
        assert_eq!(state(b"42 (a) b) Z 1 42"), Some(b'Z'));
        assert_eq!(state(b"42 (cut"), None);
    }

    #[test]
    fn this_processes_memory_is_read_and_written() -> std::io::Result<()> {
        let mut here = vec![1_u8, 2, 3, 4];
        let address = here.as_ptr().addr();
        let this_process = LinuxProcess::open(std::process::id())?;
        let mut read = [0_u8; 4];
        this_process.read(address, &mut read)?;
        assert_eq!(read, [1, 2, 3, 4]);
        this_process.write(address, &[9, 8])?;
        // Read through the pointer, so the compiler cannot assume the bytes it last wrote.
        assert_eq!(std::hint::black_box(&mut here).as_slice(), [9, 8, 3, 4]);
        assert!(
            this_process.read(0, &mut read).is_err(),
            "nothing is at address 0"
        );
        Ok(())
    }

    #[test]
    fn a_running_process_has_not_exited_and_one_that_ended_has() -> std::io::Result<()> {
        assert!(!LinuxProcess::open(std::process::id())?.has_exited());

        let mut child = std::process::Command::new("sleep").arg("30").spawn()?;
        let opened = LinuxProcess::open(child.id())?;
        assert!(!opened.has_exited());
        child.kill()?;
        // Ended but not yet waited for, then waited for and gone.
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(opened.has_exited());
        child.wait()?;
        assert!(opened.has_exited());
        Ok(())
    }

    #[test]
    fn memory_never_touched_is_not_in_use_where_linux_says_and_all_of_it_is_where_not()
    -> std::io::Result<()> {
        // Linux gives this no real memory until it is written to.
        let size = 64 << 20;
        let mut set_aside = vec![0_u8; size];
        let touched = size / 2;
        if let Some(byte) = set_aside.get_mut(touched) {
            *byte = 1;
        }
        let start = set_aside.as_ptr().addr();
        let this_process = LinuxProcess::open(std::process::id())?;
        let overlap = |regions: &[Region]| -> usize {
            regions
                .iter()
                .map(|r| {
                    let end = (r.address + r.size).min(start + size);
                    end.saturating_sub(r.address.max(start))
                })
                .sum()
        };
        let in_use = this_process.regions_in_use();
        let page = start + touched;
        assert!(
            in_use
                .iter()
                .any(|r| (r.address..r.address + r.size).contains(&page))
        );
        if Path::new("/proc/self/pagemap").exists() {
            // The page written to, and little else of the 64 MiB.
            let held = overlap(&in_use);
            assert!(held < 16 * PAGE_SIZE, "{held} bytes of {size} are in use");
        } else {
            // WSL 1 cannot say, so all of it is searched.
            assert_eq!(overlap(&in_use), size);
        }
        assert_eq!(overlap(&this_process.readable_regions()), size);
        assert_eq!(set_aside.get(touched), Some(&1));
        Ok(())
    }

    #[test]
    fn a_program_started_by_another_is_found_by_its_ancestry() -> std::io::Result<()> {
        use std::time::{Duration, Instant};
        // The shell stays, to run what follows, so `sleep` is its child and this test's
        // grandchild, as `RetroArch` is in a Flatpak.
        let mut shell = std::process::Command::new("sh")
            .args(["-c", "sleep 30; true"])
            .spawn()?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let sleeper = loop {
            let found = find_processes("sleep")?
                .into_iter()
                .find(|&pid| descends_from(pid, std::process::id()));
            if found.is_some() || Instant::now() > deadline {
                break found;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let shell_pid = shell.id();
        let ended = sleeper.map(|pid| {
            std::process::Command::new("kill")
                .arg(pid.to_string())
                .status()
        });
        shell.kill()?;
        shell.wait()?;
        assert!(sleeper.is_some(), "the shell's `sleep` was not found");
        assert!(ended.is_some_and(|status| status.is_ok()));
        assert_eq!(parent(std::process::id()).map(|pid| pid > 0), Some(true));
        assert!(!descends_from(std::process::id(), shell_pid));
        Ok(())
    }

    #[test]
    fn running_programs_are_found_by_name() -> std::io::Result<()> {
        let me = std::env::current_exe()?;
        let name = me
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        assert!(find_processes(name)?.contains(&std::process::id()));
        assert_eq!(find_processes("no such program")?, Vec::<u32>::new());
        Ok(())
    }
}
