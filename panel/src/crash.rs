//! Crash reports. A release build has no console, so a crash would otherwise leave nothing
//! behind. When the panel panics, or the system stops it, a report of what failed, where, and
//! what the panel was doing goes in the `crashes` folder of the panel's own (`files::folder`),
//! with a minidump for what Windows stopped; the panel offers it on its next start.
//!
//! The panel tells this module what it is doing as it goes (`note`, `update_state`), as a crash
//! leaves no way to ask it then.

// Crashes Rust cannot catch: Windows' exceptions, Linux's signals. One name for both, so the
// code here calls them alike.
#[cfg(target_os = "linux")]
#[path = "crash/linux.rs"]
mod native;
#[cfg(windows)]
#[path = "crash/windows.rs"]
mod native;
mod report;

pub use report::{DUMP_WARNING, Noted, State, chat_note, stem_time};

use crate::{preferences, privacy, system};
use report::{Report, What};
use std::backtrace::Backtrace;
use std::cell::Cell;
use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::panic::{self, PanicHookInfo};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};
use std::time::Instant;

/// Lines of activity a report gives.
const ACTIVITY_LINES: usize = 300;
/// Reports kept; older ones are removed as the panel opens.
const REPORTS_KEPT: usize = 20;
/// Reports the player asked for that are kept; older ones go as a new one is saved.
const SESSION_REPORTS_KEPT: usize = 20;
/// Set to `panic`, `thread`, `native` or `overflow` to crash the panel on purpose two seconds
/// after it opens, to check that reports are written.
const TEST_VARIABLE: &str = "B3313_PANEL_CRASH_TEST";

/// Put beside the reports, saying which files are safe to share.
#[cfg(windows)]
const README: &str = "Crash reports from the B3313 Extended Multiplayer control panel.\r\n\r\n\
    crash-*.txt  A report of what failed, where, and what the panel was doing. IP addresses,\r\n\
    \x20            server names and your user folder are hidden, settings that name a file\r\n\
    \x20            give only its name, and passwords, players' names, what was said in the\r\n\
    \x20            chat and the words of the panel's messages are left out, so it can be\r\n\
    \x20            shared, as in a bug report.\r\n\r\n\
    crash-*.dmp  A minidump, for a crash only Windows could catch. It is NOT redacted: it holds\r\n\
    \x20            the panel's memory as it was, which may include IP addresses, server names\r\n\
    \x20            and passwords. Share it only with someone you trust. Open it in WinDbg or\r\n\
    \x20            Visual Studio with b3313_panel.pdb beside the panel's program.\r\n\r\n\
    The panel keeps the newest 20 reports. Any of these files can be deleted.\r\n";
/// Put beside the reports, saying which files are safe to share. Linux keeps no minidump; a
/// core dump, where the system is set to keep one, is the system's own.
#[cfg(not(windows))]
const README: &str = "Crash reports from the B3313 Extended Multiplayer control panel.\n\n\
    crash-*.txt  A report of what failed, where, and what the panel was doing. IP addresses,\n\
    \x20            server names and your user folder are hidden, settings that name a file\n\
    \x20            give only its name, and passwords, players' names, what was said in the\n\
    \x20            chat and the words of the panel's messages are left out, so it can be\n\
    \x20            shared, as in a bug report.\n\n\
    The panel keeps the newest 20 reports. Any of these files can be deleted.\n";

static OPENED: OnceLock<Instant> = OnceLock::new();
static FOLDER: OnceLock<PathBuf> = OnceLock::new();
static ACTIVITY: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
static STATE: Mutex<State> = Mutex::new(State {
    page: "",
    server: String::new(),
    play: String::new(),
    link: None,
    settings_file: None,
    running_settings: None,
    servers: Vec::new(),
});
/// This run's report, once written, so a later failure adds to it rather than starting another.
static WRITTEN: Mutex<Option<PathBuf>> = Mutex::new(None);
/// A report was written while the panel kept running, as when a background thread panics.
static NEW_REPORT: AtomicBool = AtomicBool::new(false);

/// Starts reporting crashes; called first thing, so that a crash while opening is caught too.
pub fn install() {
    OPENED.get_or_init(Instant::now);
    let Some(folder) = folder() else {
        return;
    };
    remove_old_reports(&folder);
    let _ = FOLDER.set(folder);
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        on_panic(info);
        // The default hook prints it too, to the console a debug build has.
        previous(info);
    }));
    #[cfg(any(windows, target_os = "linux"))]
    native::install();
}

/// Where reports go: beside the panel's preferences.
fn folder() -> Option<PathBuf> {
    Some(preferences::path()?.with_file_name("crashes"))
}

/// Keeps something the panel did, for a report to show what led to a crash. `area` says what
/// it is about, such as `play` or a log entry's kind.
pub fn record(area: &str, noted: &Noted) {
    let line = report::activity_line(system::local_time_of_day(), area, noted.as_str());
    let mut activity = lock(&ACTIVITY);
    if activity.len() == ACTIVITY_LINES {
        activity.pop_front();
    }
    activity.push_back(line);
}

/// Keeps that the panel showed `text`, by its length alone, as `Noted::message` does: text
/// from anywhere may name a player or a folder. Whoever can say more without that gives
/// `record` a `Noted` of its own.
pub fn note(area: &str, text: &str) {
    record(area, &Noted::message(text));
}

/// Changes what the panel says it is doing, for a report to give.
pub fn update_state(change: impl FnOnce(&mut State)) {
    change(&mut lock(&STATE));
}

/// Whether a report was written since last asked, while the panel kept running.
pub fn take_new_report() -> bool {
    NEW_REPORT.swap(false, Ordering::Relaxed)
}

/// This run's own report, if a part of the panel has failed during it: every failure of one
/// run goes into the one file.
#[must_use]
pub fn this_runs_report() -> Option<PathBuf> {
    try_lock(&WRITTEN).and_then(|written| written.clone())
}

/// Reports written after `seen`, by file name without extension, the newest first.
#[must_use]
pub fn unread_reports(seen: Option<&str>) -> Vec<PathBuf> {
    let Some(folder) = FOLDER.get() else {
        return Vec::new();
    };
    report::unread(report_stems(folder, &["txt"]), seen)
        .into_iter()
        .map(|stem| folder.join(stem).with_extension("txt"))
        .collect()
}

/// The names, without extension, of the files in `folder` with one of `extensions` that are
/// named as reports are, each once.
fn report_stems(folder: &Path, extensions: &[&str]) -> Vec<String> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut stems: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extensions.contains(&extension))
        })
        .filter_map(|path| path.file_stem()?.to_str().map(str::to_owned))
        .filter(|stem| stem_time(stem).is_some())
        .collect();
    stems.sort_unstable();
    stems.dedup();
    stems
}

/// Removes all but the newest reports, with their minidumps, which are several megabytes each.
/// A minidump is written before its report, so one whose report never followed, as when the
/// process ended between the two, counts as a report of its own and goes in its turn.
fn remove_old_reports(folder: &Path) {
    for stem in report::unread(report_stems(folder, &["txt", "dmp"]), None)
        .iter()
        .skip(REPORTS_KEPT)
    {
        for extension in ["txt", "dmp"] {
            let _ = fs::remove_file(folder.join(stem).with_extension(extension));
        }
    }
}

fn on_panic(info: &PanicHookInfo<'_>) {
    let message = info.payload_as_str().unwrap_or("(no message)");
    // Rust's own second panic when the first reaches the system's code, as a window's callback
    // runs in, which it cannot pass through: its trace is the first one's again.
    let backtrace = (message != "panic in a function that cannot unwind").then(|| {
        let trace = while_capturing(|| Backtrace::force_capture().to_string());
        report::trim_backtrace(&trace)
    });
    let what = What::Panic {
        thread: thread_name(),
        message: message.to_owned(),
        location: info.location().map(ToString::to_string),
    };
    save(&what, backtrace.as_deref(), None, None);
}

thread_local! {
    /// Whether this thread is taking a stack trace, and so holds the standard library's lock
    /// on taking and reading them: a crash only the system catches, coming meanwhile, must not
    /// take another on this thread.
    static CAPTURING: Cell<bool> = const { Cell::new(false) };
}

/// Runs `take`, which takes a stack trace, with the thread marked as taking one.
fn while_capturing<T>(take: impl FnOnce() -> T) -> T {
    CAPTURING.set(true);
    let taken = take();
    CAPTURING.set(false);
    taken
}

/// Whether this thread is taking a stack trace (`while_capturing`).
#[cfg(windows)]
fn capturing() -> bool {
    CAPTURING.get()
}

fn thread_name() -> String {
    let current = std::thread::current();
    current.name().map_or_else(
        || format!("{:?}", current.id()),
        std::borrow::ToOwned::to_owned,
    )
}

/// This run's report file: the one already written, or a new one's name, unused so far.
fn report_path(written: Option<&MutexGuard<'_, Option<PathBuf>>>) -> Option<PathBuf> {
    if let Some(path) = written.and_then(|written| written.as_ref()) {
        return Some(path.clone());
    }
    unused_path(FOLDER.get()?, &report::file_stem(system::local_now()))
}

/// A report's path in `folder` that no file has yet, named `stem`: two reports in one second,
/// as from two runs crashing at once, each keep their own.
fn unused_path(folder: &Path, stem: &str) -> Option<PathBuf> {
    (1..100).find_map(|count| {
        let name = if count == 1 {
            stem.to_owned()
        } else {
            format!("{stem}-{count}")
        };
        let path = folder.join(name).with_extension("txt");
        (!path.exists()).then_some(path)
    })
}

/// `text` with what a report keeps back hidden wherever it appears: the servers joined, and
/// the user's folder. The servers are those the panel last said and those its `preferences`
/// keep: during a crash another thread may hold the panel's state, and the preferences are
/// read from their file.
fn hidden(text: &str, preferences: Option<&str>) -> String {
    let mut servers = try_lock(&STATE).map_or_default(|state| state.servers.clone());
    servers.extend(preferences.map_or_default(saved_servers));
    let text = privacy::hide_servers(text, servers.iter().map(String::as_str));
    privacy::hide_in_text(&text, system::home_folder().as_deref())
}

/// The servers `preferences` keep, each as joined and by its address alone.
fn saved_servers(preferences: &str) -> Vec<String> {
    preferences::Preferences::parse(preferences)
        .servers
        .into_iter()
        .flat_map(|server| {
            let place = preferences::server_parts(&server.address).0.to_owned();
            [server.address, place]
        })
        .collect()
}

/// The panel's preferences file as it is, if it can be read.
fn preferences_text() -> Option<String> {
    preferences::path().and_then(|path| b3313_bridge::files::read_settings(&path).ok())
}

/// Saves a report of what the panel is doing and did lately, as a crash's report gives it and
/// with the same things kept back, because the player asked for one to send with a problem
/// they saw. It goes in the `reports` folder of the panel's own, where the newest
/// `SESSION_REPORTS_KEPT` stay, and nowhere else: sending it is the player's to do.
///
/// # Errors
///
/// If the panel's folder is not known, or the file could not be written.
pub fn save_session_report() -> io::Result<PathBuf> {
    let folder = preferences::path()
        .map(|path| path.with_file_name("reports"))
        .ok_or_else(|| io::Error::other("the panel's folder was not found"))?;
    fs::create_dir_all(&folder)?;
    let path = unused_path(&folder, &report::session_stem(system::local_now()))
        .ok_or_else(|| io::Error::other("too many reports were saved this second"))?;
    let preferences = preferences_text();
    let text = gather(&What::Asked, None, None, preferences.as_deref());
    fs::write(&path, hidden(&text, preferences.as_deref()))?;
    remove_old_session_reports(&folder);
    Ok(path)
}

/// Removes all but the newest reports the player asked for; their names sort by time.
fn remove_old_session_reports(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let mut reports: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(report::SESSION_PREFIX))
        })
        .collect();
    reports.sort_unstable_by(|a, b| b.cmp(a));
    for old in reports.iter().skip(SESSION_REPORTS_KEPT) {
        let _ = fs::remove_file(old);
    }
}

/// Writes the report of a crash, or adds it to this run's report. `dump` is the minidump
/// written for it, or why it could not be, and `chosen` the report's path, picked beside it.
fn save(
    what: &What,
    backtrace: Option<&str>,
    dump: Option<Result<&str, &str>>,
    chosen: Option<PathBuf>,
) {
    // A crash while the lock is held, as during this very function, must not wait on it.
    let mut written = try_lock(&WRITTEN);
    let Some(path) = chosen.or_else(|| report_path(written.as_ref())) else {
        return;
    };
    let opened_for = OPENED.get().map_or_default(Instant::elapsed);
    let adding = written.as_ref().is_some_and(|written| written.is_some());
    let preferences = preferences_text();
    let text = if adding {
        report::another(what, opened_for, backtrace, dump)
    } else {
        gather(what, backtrace, dump, preferences.as_deref())
    };
    let text = hidden(&text, preferences.as_deref());
    if let Some(folder) = path.parent() {
        let _ = fs::create_dir_all(folder);
        let readme = folder.join("README.txt");
        if !readme.exists() {
            let _ = fs::write(readme, README);
        }
    }
    let file = OpenOptions::new().create(true).append(true).open(&path);
    if file
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .is_ok()
    {
        if let Some(written) = written.as_mut() {
            **written = Some(path);
        }
        NEW_REPORT.store(true, Ordering::Relaxed);
    }
}

/// A full report, from what the panel last said it was doing and its `preferences` file.
fn gather(
    what: &What,
    backtrace: Option<&str>,
    dump: Option<Result<&str, &str>>,
    preferences: Option<&str>,
) -> String {
    let state = try_lock(&STATE);
    let activity = try_lock(&ACTIVITY).map(|activity| activity.iter().cloned().collect::<Vec<_>>());
    let system = system::system_version();
    let commit = env!("B3313_PANEL_COMMIT");
    let build = format!(
        "b3313-panel {}, commit {}, {} build",
        crate::VERSION,
        if commit.is_empty() { "unknown" } else { commit },
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    Report {
        what,
        when: system::local_now(),
        opened_for: OPENED.get().map_or_default(Instant::elapsed),
        build: &build,
        system: system.as_deref(),
        memory: system::memory(),
        state: state.as_deref(),
        backtrace,
        dump,
        activity: activity.as_deref(),
        preferences,
    }
    .text()
}

/// Waits for a lock, taking over one a panic left behind: what it guards is only ever replaced
/// whole, so it is never half-changed.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Takes a lock if it is free: during a crash, whoever holds it may be the failing thread.
fn try_lock<T>(mutex: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    match mutex.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

/// A crash to make on purpose, if `B3313_PANEL_CRASH_TEST` asks for one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Test {
    /// A panic on the panel's own thread, which closes it.
    Panic,
    /// A panic on another thread, after which the panel keeps running.
    Thread,
    /// A read of memory the panel may not touch, which only the system catches: an access
    /// violation on Windows, a segmentation fault on Linux.
    Native,
    /// A stack overflow, which leaves the failing thread no stack to report with.
    Overflow,
}

impl Test {
    #[must_use]
    pub fn asked() -> Option<Self> {
        match std::env::var(TEST_VARIABLE).ok()?.as_str() {
            "panic" => Some(Self::Panic),
            "thread" => Some(Self::Thread),
            "native" => Some(Self::Native),
            "overflow" => Some(Self::Overflow),
            _ => None,
        }
    }

    #[expect(clippy::panic, reason = "crashing is this test's purpose")]
    pub fn run(self) {
        let which = match self {
            Self::Panic => "panic",
            Self::Thread => "thread",
            Self::Native => "native",
            Self::Overflow => "overflow",
        };
        record("panel", &Noted::fixed("Crashing on purpose: ").then(which));
        match self {
            Self::Panic => panic!("a crash test, on the panel's thread"),
            Self::Thread => {
                let _ = std::thread::Builder::new()
                    .name("crash test".to_owned())
                    .spawn(|| panic!("a crash test, on a thread of its own"));
            }
            #[cfg(any(windows, target_os = "linux"))]
            Self::Native => native::raise_access_violation(),
            #[cfg(any(windows, target_os = "linux"))]
            Self::Overflow => {
                std::hint::black_box(overflow(0));
            }
            #[cfg(not(any(windows, target_os = "linux")))]
            Self::Native | Self::Overflow => {}
        }
    }
}

/// Calls itself until the stack runs out; each call keeps a block of stack for itself.
#[cfg(any(windows, target_os = "linux"))]
#[expect(unconditional_recursion, reason = "running out of stack is the point")]
fn overflow(depth: u64) -> u64 {
    let block = std::hint::black_box([depth; 512]);
    overflow(depth + 1).wrapping_add(block.iter().sum())
}

#[cfg(test)]
mod tests {
    use super::{REPORTS_KEPT, remove_old_reports};
    use std::fs;
    use std::io;

    #[test]
    fn old_reports_go_with_their_minidumps_and_so_does_a_minidump_left_alone() -> io::Result<()> {
        let folder = std::env::temp_dir().join(format!("b3313-crashes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder)?;
        let stem = |day: usize| format!("crash-2026-11-{day:02}-120000");
        let write = |name: String| fs::write(folder.join(name), "");
        // A minidump whose report was never written, older than every report; the reports,
        // the oldest with its minidump; and the newest crash, whose report is yet to come.
        write(format!("{}.dmp", stem(1)))?;
        for day in 2..=REPORTS_KEPT + 2 {
            write(format!("{}.txt", stem(day)))?;
        }
        write(format!("{}.dmp", stem(2)))?;
        write(format!("{}.dmp", stem(28)))?;
        write("README.txt".to_owned())?;
        remove_old_reports(&folder);
        let left = |name: String| folder.join(name).exists();
        assert!(
            !left(format!("{}.dmp", stem(1))),
            "the lone old minidump stays"
        );
        assert!(!left(format!("{}.txt", stem(2))) && !left(format!("{}.dmp", stem(2))));
        assert!(
            left(format!("{}.dmp", stem(28))),
            "the newest crash's minidump goes"
        );
        assert!(left(format!("{}.txt", stem(REPORTS_KEPT + 2))));
        assert!(left("README.txt".to_owned()));
        let kept = fs::read_dir(&folder).map_or(0, Iterator::count);
        // The newest, with README.txt beside them.
        assert_eq!(kept, REPORTS_KEPT + 1);
        fs::remove_dir_all(&folder)
    }
}
