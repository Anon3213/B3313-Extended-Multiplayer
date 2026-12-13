//! The emulators this program started, kept so that `close` ends one of them and never another
//! process given its number since.

use std::io;
use std::process::Command;

/// Starts the emulator and returns its process ID. Its process is kept (`Started`), so that
/// `close` ends that process and no other that has its number since.
#[cfg(windows)]
pub(super) fn spawn(mut command: Command) -> io::Result<u32> {
    let child = command.spawn()?;
    let pid = child.id();
    Started::keep(pid, child);
    Ok(pid)
}

/// Starts the emulator and returns its process ID: that of the `RetroArch` it comes to run,
/// which is the program started only once an `AppImage` has mounted itself, and another process
/// for one in a Flatpak.
///
/// It runs in a process group of its own, so the Ctrl+C that ends `b3313-bridge` in a terminal
/// leaves the game running, as a game started from Parallel Launcher is left; and it lets any
/// of the player's own programs read its memory, as on Windows, where Linux would let only this
/// one (`allow_reading`).
#[cfg(target_os = "linux")]
pub(super) fn spawn(mut command: Command) -> io::Result<u32> {
    use std::os::unix::process::CommandExt as _;
    if super::wayland_with_x11() {
        // Under XWayland (`XWAYLAND`): `RetroArch` takes a Wayland desktop where it finds
        // one, and finds none by this name.
        command.env("WAYLAND_DISPLAY", "b3313-under-xwayland");
    }
    // What it prints is its own, as on Windows, where it has no console: not the terminal's
    // that `b3313-bridge` runs in.
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    command.process_group(0);
    // SAFETY: the closure runs in the new process between fork and exec, where only calls safe
    // in a signal handler may be made: `allow_reading` makes one system call, and touches no
    // memory.
    unsafe {
        command.pre_exec(|| {
            allow_reading();
            Ok(())
        })
    };
    let mut child = command.spawn()?;
    let started = child.id();
    // Waited for, so that it does not stay in the process list as a zombie once it ends.
    std::thread::spawn(move || child.wait());
    let pid = crate::process::emulator_started_by(started);
    // The process it runs as, kept by when it started, as it may not be this one's child.
    if let Some(since) = started_at(pid) {
        Started::keep(pid, since);
    }
    Ok(pid)
}

/// Lets any program of the same user read and write this process's memory, as Windows lets
/// any: under Yama's usual `ptrace_scope` of 1, Linux lets only its parent, and a panel opened
/// again, or `b3313-bridge` run beside the panel, could not join a game already running. It
/// lasts through `exec`. A system without Yama, or where it is stricter, refuses this, and the
/// game starts all the same.
#[cfg(target_os = "linux")]
fn allow_reading() {
    // SAFETY: takes no pointers: the arguments are plain numbers.
    let _ = unsafe { libc::prctl(libc::PR_SET_PTRACER, libc::PR_SET_PTRACER_ANY, 0, 0, 0) };
}

/// Closes the emulator this program started as process `pid`, as a bot's game is closed when
/// its bot games are stopped. Nothing is done to a process this program did not start, or one
/// that has ended: the player may have closed it, and another program, their own game even,
/// have its number now.
///
/// # Errors
/// Fails if the emulator cannot be closed.
pub fn close(pid: u32) -> io::Result<()> {
    match Started::take(pid) {
        // Ended at once: nobody plays a bot's game, and what it saved is the session's.
        Some(started) => started.end(),
        None => Ok(()),
    }
}

/// An emulator this program started, by its process ID, with what tells it from any process
/// given that number after it ends: on Windows its process, held open, which keeps the number
/// its own; on Linux when it started, as it may be no child of this one (`spawn`).
#[derive(Debug)]
struct Started {
    pid: u32,
    proof: Proof,
}

#[cfg(windows)]
type Proof = std::process::Child;
#[cfg(target_os = "linux")]
type Proof = u64;

/// The emulators started and not closed yet.
static STARTED: std::sync::Mutex<Vec<Started>> = std::sync::Mutex::new(Vec::new());

/// The list of emulators started, which nothing can leave half changed.
fn started_list() -> std::sync::MutexGuard<'static, Vec<Started>> {
    STARTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Started {
    /// Keeps the emulator started as `pid`, forgetting those that have ended since.
    fn keep(pid: u32, proof: Proof) {
        let mut list = started_list();
        list.retain_mut(Self::is_running);
        list.push(Self { pid, proof });
    }

    /// The emulator started as `pid`, taken from the list, if it is there.
    fn take(pid: u32) -> Option<Self> {
        let mut list = started_list();
        let at = list.iter().position(|started| started.pid == pid)?;
        Some(list.swap_remove(at))
    }

    #[cfg(windows)]
    fn is_running(&mut self) -> bool {
        matches!(self.proof.try_wait(), Ok(None))
    }

    /// Ends it, through the process held open, which no other can be.
    #[cfg(windows)]
    fn end(mut self) -> io::Result<()> {
        if !self.is_running() {
            return Ok(());
        }
        self.proof.kill()
    }

    #[cfg(target_os = "linux")]
    fn is_running(&mut self) -> bool {
        started_at(self.pid) == Some(self.proof)
    }

    /// Ends it, if the process of its number is still the one that started when it did.
    #[cfg(target_os = "linux")]
    fn end(mut self) -> io::Result<()> {
        if !self.is_running() {
            return Ok(());
        }
        let pid = libc::pid_t::try_from(self.pid)
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: takes no pointers: the arguments are plain numbers.
        let ended = unsafe { libc::kill(pid, libc::SIGKILL) };
        let error = io::Error::last_os_error();
        // One that ended since the look above is closed already.
        if ended == 0 || error.raw_os_error() == Some(libc::ESRCH) {
            Ok(())
        } else {
            Err(error)
        }
    }
}

/// When process `pid` started, in the system's ticks since it booted, from its
/// `/proc/<pid>/stat`: the field that follows the name in parentheses, and nineteen more.
/// None if there is no such process.
#[cfg(target_os = "linux")]
fn started_at(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, after_name) = stat.rsplit_once(')')?;
    after_name.split_ascii_whitespace().nth(19)?.parse().ok()
}
