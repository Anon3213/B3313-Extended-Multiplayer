//! A crash report's text, apart from gathering what goes in it, so that its form can be tested.

use crate::system::{LocalTime, Memory};
use b3313_server::{Event, Trouble};
use std::fmt::Write as _;
use std::time::Duration;

/// Settings whose values a report leaves out: the session's and the host's passwords in server
/// settings, and in the panel's preferences remembered servers' passwords, the player's name,
/// and the name invites give for the server, which leads to its owner's home.
const LEFT_OUT_KEYS: [&str; 6] = [
    "password",
    "host_password",
    "server_password",
    "server_host_password",
    "player_name",
    "invite_name",
];
/// Settings that hold a path, of which a report gives only the file name: folders can name
/// the user, as on another drive than their user folder.
const PATH_KEYS: [&str; 8] = [
    "ban_file",
    "key_file",
    "log_file",
    "rom",
    "sm64_rom",
    "b3313_patch",
    "recomp",
    "recent_file",
];
/// What a report keeps back, said at its end. Paths are cut to file names in the settings
/// alone: elsewhere, as in what a failure says, only the user's folder is hidden.
const SHARING: &str = "IP addresses, server names and your user folder are hidden in this \
                       report, settings that name a file give only its name, and passwords, \
                       players' names, what was said in the chat and the words of the panel's \
                       messages are left out, so it can be shared.";
/// Why a minidump, unlike a report, must not be shared with just anyone.
pub const DUMP_WARNING: &str = "A minidump is not redacted: it holds the panel's memory as it \
                                was, which may include IP addresses, server names and \
                                passwords, so share it only with someone you trust.";

/// What stopped the panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    /// Rust code found something it could not go on from.
    Panic {
        thread: String,
        message: String,
        location: Option<String>,
    },
    /// The system stopped the panel, as for an access violation in a driver, which Rust cannot
    /// catch: Windows, for an exception, or Linux, for a signal.
    Native { thread: String, exception: String },
    /// Nothing did: the player asked for a report, to send with a problem seen in a session.
    Asked,
}

/// What the panel was doing, as it last said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub page: &'static str,
    /// The hosted server: stopped, or where it runs and who is on it.
    pub server: String,
    /// The Play page's session.
    pub play: String,
    /// The session's link as last measured, if it has been.
    pub link: Option<String>,
    /// The settings file being edited, if it has one, by its file name.
    pub settings_file: Option<String>,
    /// The settings the running server started with, as a settings file writes them.
    pub running_settings: Option<String>,
    /// The servers the player joined, as typed, which a report hides wherever they appear.
    pub servers: Vec<String>,
}

/// Everything a report says, gathered at the crash.
#[derive(Debug)]
pub struct Report<'a> {
    pub what: &'a What,
    pub when: LocalTime,
    /// Since the panel opened.
    pub opened_for: Duration,
    /// The program's version and commit.
    pub build: &'a str,
    /// The system and its version.
    pub system: Option<&'a str>,
    pub memory: Option<Memory>,
    /// None if the panel was changing it as it crashed.
    pub state: Option<&'a State>,
    pub backtrace: Option<&'a str>,
    /// The minidump's file name, or why it could not be written; for native crashes.
    pub dump: Option<Result<&'a str, &'a str>>,
    /// Oldest first; None if the panel was adding to it as it crashed.
    pub activity: Option<&'a [String]>,
    /// The panel's preferences file, if it could be read.
    pub preferences: Option<&'a str>,
}

impl Report<'_> {
    /// The report, passwords left out. Addresses are hidden afterwards, over all of it.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = String::new();
        let asked = matches!(self.what, What::Asked);
        let kind = if asked { "session" } else { "crash" };
        let title = format!("{} control panel: {kind} report", crate::APP_NAME);
        let _ = writeln!(text, "{title}\n{}\n", "=".repeat(title.len()));
        heading(&mut text, "What happened");
        describe(&mut text, self.what);
        let _ = writeln!(
            text,
            "\nWhen:      {}, {} after the panel opened",
            date_time(self.when),
            elapsed(self.opened_for)
        );
        let _ = writeln!(text, "Build:     {}", self.build);
        let _ = writeln!(
            text,
            "System:    {} ({})",
            self.system.unwrap_or("version unknown"),
            std::env::consts::ARCH
        );
        if let Some(memory) = self.memory {
            let _ = writeln!(
                text,
                "Memory:    the panel used {}; {} of {} free",
                bytes(memory.panel),
                bytes(memory.available),
                bytes(memory.total)
            );
        }
        describe_dump(&mut text, self.dump);
        self.panel_state(&mut text);
        if !asked {
            heading(&mut text, "Stack trace of the failing thread");
            let _ = writeln!(text, "{}", self.backtrace.unwrap_or(NO_TRACE).trim_end());
        }
        heading(&mut text, "Recent activity, oldest first");
        match self.activity {
            Some([]) => text.push_str("(nothing yet)\n"),
            Some(lines) => {
                for line in lines {
                    let _ = writeln!(text, "{line}");
                }
            }
            None => text.push_str("(unavailable: the panel was adding to it as it crashed)\n"),
        }
        self.settings(&mut text);
        let _ = writeln!(text, "\n{SHARING}");
        if self.dump.is_some_and(|dump| dump.is_ok()) {
            let _ = writeln!(text, "{DUMP_WARNING}");
        }
        text
    }

    fn panel_state(&self, text: &mut String) {
        heading(text, "The panel at the time");
        let Some(state) = self.state else {
            text.push_str("(unavailable: the panel was changing it as it crashed)\n");
            return;
        };
        let _ = writeln!(text, "Page:      {}", state.page);
        let _ = writeln!(text, "Server:    {}", state.server);
        let _ = writeln!(text, "Play:      {}", state.play);
        if let Some(link) = &state.link {
            let _ = writeln!(text, "Link:      {link}");
        }
        let _ = writeln!(
            text,
            "Settings:  {}",
            state
                .settings_file
                .as_deref()
                .unwrap_or("not saved to a file")
        );
    }

    fn settings(&self, text: &mut String) {
        heading(text, "Settings of the running server");
        match self
            .state
            .and_then(|state| state.running_settings.as_deref())
        {
            Some(settings) => {
                let _ = writeln!(text, "{}", for_sharing(settings).trim_end());
            }
            None => text.push_str("(the server was not running)\n"),
        }
        heading(text, "The panel's preferences");
        match self.preferences {
            Some(preferences) => {
                let _ = writeln!(text, "{}", for_sharing(preferences).trim_end());
            }
            None => text.push_str("(none saved)\n"),
        }
    }
}

/// What a later failure in the same run adds to its report, as when a panic on the panel's
/// thread is followed by Rust's own "panic in a function that cannot unwind", or a panic on
/// another thread by a crash only the system catches, with its minidump.
#[must_use]
pub fn another(
    what: &What,
    opened_for: Duration,
    backtrace: Option<&str>,
    dump: Option<Result<&str, &str>>,
) -> String {
    let mut text = String::new();
    heading(
        &mut text,
        &format!("Then, {} after the panel opened", elapsed(opened_for)),
    );
    describe(&mut text, what);
    describe_dump(&mut text, dump);
    match (backtrace, what) {
        (Some(backtrace), _) => {
            let _ = writeln!(text, "\n{}", backtrace.trim_end());
        }
        (None, What::Native { .. }) => {
            let _ = writeln!(text, "\n{NO_TRACE}");
        }
        // Rust's second panic, whose trace is the first one's again; and a report asked for
        // has none to give.
        (None, What::Panic { .. } | What::Asked) => {}
    }
    text
}

/// The minidump's line: where it is and that it is not redacted, or why there is none.
fn describe_dump(text: &mut String, dump: Option<Result<&str, &str>>) {
    match dump {
        Some(Ok(name)) => {
            let _ = writeln!(
                text,
                "Minidump:  {name}, beside this report. Open it in WinDbg or Visual Studio \
                 with b3313_panel.pdb beside the panel's program.\n           {DUMP_WARNING}"
            );
        }
        Some(Err(problem)) => {
            let _ = writeln!(text, "Minidump:  could not be written: {problem}");
        }
        None => {}
    }
}

fn heading(text: &mut String, title: &str) {
    let _ = writeln!(text, "\n{title}\n{}", "-".repeat(title.chars().count()));
}

fn describe(text: &mut String, what: &What) {
    match what {
        What::Panic {
            thread,
            message,
            location,
        } => {
            let place = location
                .as_deref()
                .map_or_else(String::new, |location| format!(" at {location}"));
            let _ = writeln!(text, "The panel panicked on thread '{thread}'{place}:");
            for line in message.lines() {
                let _ = writeln!(text, "    {line}");
            }
        }
        What::Native { thread, exception } => {
            let _ = writeln!(text, "{STOPPED_BY} stopped the panel on thread '{thread}':");
            let _ = writeln!(text, "    {exception}");
        }
        What::Asked => {
            let _ = writeln!(
                text,
                "Nothing crashed. This report was saved from the panel because it was asked \
                 for, to go with a problem seen in a session."
            );
        }
    }
}

/// A panic's stack trace without the frames that are the same for every panic: Rust's own
/// panic handling at the top, before the code that panicked, and the program's start at the
/// bottom. Rust marks both ends with frames of its own; a trace without them is kept whole.
#[must_use]
pub fn trim_backtrace(trace: &str) -> String {
    // Each frame is a numbered line, followed by the lines saying where its code is.
    let mut frames: Vec<(&str, Vec<&str>)> = Vec::new();
    for line in trace.lines() {
        let numbered = line
            .trim_start()
            .split_once(": ")
            .filter(|(number, _)| number.parse::<u32>().is_ok());
        match (numbered, frames.last_mut()) {
            (Some((_, name)), _) => frames.push((name, vec![line])),
            (None, Some((_, lines))) => lines.push(line),
            (None, None) => {}
        }
    }
    let marked = |marker: &str| frames.iter().rposition(|(name, _)| name.contains(marker));
    let (Some(end_of_panicking), Some(start_of_program)) = (
        marked("__rust_end_short_backtrace"),
        marked("__rust_begin_short_backtrace"),
    ) else {
        return trace.to_owned();
    };
    let first = frames
        .iter()
        .enumerate()
        .skip(end_of_panicking + 1)
        .find(|(_, (name, _))| {
            !name.starts_with("std::panicking") && !name.starts_with("core::panicking")
        })
        .map_or(end_of_panicking + 1, |(index, _)| index);
    let mut trimmed =
        String::from("(Rust's panic handling above and the program's start below left out)\n");
    for (_, lines) in frames.get(first..start_of_program).unwrap_or_default() {
        for line in lines {
            let _ = writeln!(trimmed, "{line}");
        }
    }
    trimmed
}

/// What a report says in place of the failing thread's stack trace, where it has none.
#[cfg(windows)]
const NO_TRACE: &str = "(none: the thread had no stack left to take one; see the minidump)";
/// What a report says in place of the failing thread's stack trace, where it has none: a
/// signal's handler may not take one, as it may have stopped the thread inside the allocator.
#[cfg(not(windows))]
const NO_TRACE: &str = "(none: Linux stopped the thread where taking one is not safe)";

/// What stops the panel where Rust cannot catch it, as a report names it.
#[cfg(windows)]
pub const STOPPED_BY: &str = "Windows";
#[cfg(not(windows))]
pub const STOPPED_BY: &str = "Linux";

/// A signal Linux sent the panel for a fault, in words: its kind, and the address it touched.
#[cfg_attr(
    all(not(target_os = "linux"), not(test)),
    expect(dead_code, reason = "only Linux sends these")
)]
#[must_use]
pub fn describe_signal(name: &str, address: Option<usize>) -> String {
    let kind = match name {
        "SIGSEGV" => "a memory access the panel may not make",
        "SIGBUS" => "memory that could not be read in",
        "SIGILL" => "an illegal instruction",
        "SIGFPE" => "an arithmetic fault, such as a division by zero",
        _ => "a fault",
    };
    match address {
        Some(address) => format!("{kind} ({name}), touching address 0x{address:016X}"),
        // Sent by a program, as the crash test sends it: no fault, so nothing was touched.
        None => format!("{kind} ({name}), sent by a program"),
    }
}

/// An exception Windows raised, in words: its kind, what it touched, and where.
#[cfg_attr(
    all(not(windows), not(test)),
    expect(dead_code, reason = "only Windows raises these")
)]
#[must_use]
pub fn describe_exception(code: u32, address: usize, information: &[usize]) -> String {
    let kind = match code {
        0xC000_0005 => "an access violation",
        0xC000_0006 => "a page that could not be read in",
        0xC000_00FD => "a stack overflow",
        0xC000_001D => "an illegal instruction",
        0xC000_0094 => "an integer divided by zero",
        0xC000_0374 => "heap corruption",
        0xC000_0409 => "a stack buffer overrun",
        0x8000_0003 => "a breakpoint",
        0xE06D_7363 => "a C++ exception, thrown by a library or driver",
        _ => "an exception",
    };
    let mut text = format!("{kind} (0x{code:08X}) at 0x{address:016X}");
    // For these two, the first value says what was tried, the second where.
    if matches!(code, 0xC000_0005 | 0xC000_0006)
        && let [access, target, ..] = information
    {
        let access = match access {
            0 => "reading",
            1 => "writing",
            8 => "running code at",
            _ => "touching",
        };
        let _ = write!(text, ", {access} address 0x{target:016X}");
    }
    text
}

/// What the activity keeps of a line of chat: that it was said and how long it was, which can
/// matter to a crash in drawing it, and not its words or who said them, which are the players'.
fn chat_note(text: &str) -> String {
    format!("A line of chat, {} characters", text.chars().count())
}

/// Something the panel did, as a report's activity keeps it. It is made only of the panel's
/// own fixed words, or of what a report may keep of other text: never of text a
/// server, a player or the system gave, which can hold players' names, what they said, or the
/// folders a file is in, and a report is meant to be shared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Noted(String);

impl Noted {
    /// The panel's own words.
    #[must_use]
    pub fn fixed(text: &'static str) -> Self {
        Self(text.to_owned())
    }

    /// These, followed by more of the panel's own words.
    #[must_use]
    pub fn then(mut self, text: &'static str) -> Self {
        self.0.push_str(text);
        self
    }

    /// These, followed by a number, which names nobody: a player's, a level's, a count.
    #[must_use]
    pub fn then_number(mut self, number: i64) -> Self {
        let _ = write!(self.0, "{number}");
        self
    }

    /// These, followed by how long `text` is, of which nothing else is kept.
    #[must_use]
    pub fn then_length_of(mut self, text: &str) -> Self {
        let _ = write!(self.0, " ({} characters)", text.chars().count());
        self
    }

    /// A message the panel showed, or other text that may say anything, by its length alone.
    #[must_use]
    pub fn message(text: &str) -> Self {
        Self(format!("A message, {} characters", text.chars().count()))
    }

    /// A line of chat, by its length alone.
    #[must_use]
    pub fn chat(text: &str) -> Self {
        Self(chat_note(text))
    }

    /// An event a server reported, as the log words it, but without anything a player said or
    /// is called, nor why a file could not be used, which names where it is. Every event is
    /// named here, so that a new one is looked at before a report keeps it.
    #[must_use]
    pub fn event(event: &Event) -> Self {
        let kept = |what: &str, text: &str| format!("{what} ({} characters)", text.chars().count());
        // Why a file could not be used names where it is.
        let not_kept = |what: &str, trouble: &Trouble| match trouble {
            Trouble::NotOpened(why) | Trouble::NotWritten(why) => {
                kept(&format!("{what} could not be kept"), why)
            }
            Trouble::WrittenAgain => format!("{what} could be kept again"),
        };
        Self(match event {
            Event::Named(player, _) => format!("Player {} took a name", player.get()),
            Event::Chat { text, .. } => chat_note(text.as_str()),
            // Why a command failed often names the player it was about.
            Event::CommandFailed(why) => kept("A command failed", why),
            // A game's lines and the timer's name players, as the chat does.
            Event::Game(line) => kept("The game being played said something", line),
            Event::Timer(line) => kept("The timer said something", line),
            Event::Players(listed) => format!("The players were listed: {}", listed.len()),
            // It names the host.
            Event::Status(status) => format!(
                "The session's status was given: {} of {} players",
                status.players, status.max_players
            ),
            // The ids are the server owner's own folder's.
            Event::ModsOffered(news) => {
                format!("Mods were offered to players: {}", news.offered.len())
            }
            Event::ProgressNotKept(trouble) => not_kept("The session's progress", trouble),
            Event::StarsNotKept(trouble) => not_kept("The stars found", trouble),
            Event::Joined(..)
            | Event::Left(_)
            | Event::TimedOut(_)
            | Event::WorldSet(_)
            | Event::Link(..)
            | Event::Ticks(_)
            | Event::Hit { .. }
            | Event::HitRejected { .. }
            | Event::Kicked(_)
            | Event::Banned(..)
            | Event::AddressBanned(_)
            | Event::Unbanned(_)
            | Event::Bans(_)
            | Event::Movement(..)
            | Event::Flagged(..)
            | Event::ProgressAdded(..)
            | Event::ProgressRefused(..)
            | Event::CoinsRefused(_)
            | Event::RoleChanged(..)
            | Event::HostPasswordWrong(_)
            | Event::HostRefused(..)
            | Event::WrongGame { .. }
            | Event::Ended
            | Event::ProgressKept(_)
            | Event::ProgressReset
            | Event::SaveNotPlayed { .. }
            | Event::RulesChanged { .. }
            | Event::StarRefused(_) => event.to_string(),
        })
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Settings `text`, as a settings file writes them, made fit to share: each secret's and name's
/// value left out, each path cut to its file name, and each server joined hidden.
#[must_use]
pub fn for_sharing(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    for line in text.lines() {
        let setting = line
            .split_once('=')
            .map(|(key, value)| (key.trim(), value.trim()))
            .filter(|(key, value)| !key.starts_with('#') && !value.is_empty());
        match setting {
            Some((key, _)) if LEFT_OUT_KEYS.contains(&key) => {
                let _ = writeln!(kept, "{key} = (left out)");
            }
            Some((key, path)) if PATH_KEYS.contains(&key) => {
                let _ = writeln!(kept, "{key} = {}", file_name(path));
            }
            // A server the player joined, or where players reach the server run, by name or IP.
            Some((key @ ("server" | "invite_address"), address)) => {
                let _ = writeln!(kept, "{key} = {}", crate::privacy::hide_server(address));
            }
            _ => {
                let _ = writeln!(kept, "{line}");
            }
        }
    }
    kept
}

/// The last part of a path, which names the file without the folders it is in.
#[must_use]
pub fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// A report's file name, without its extension, from when it was written; names sort in time
/// order.
#[must_use]
pub fn file_stem(when: LocalTime) -> String {
    format!("crash-{}", stamp(when))
}

/// What begins the file name of a report the player asked for.
pub const SESSION_PREFIX: &str = "session-";

/// The file name, without its extension, of a report the player asked for at `when`: named
/// apart from a crash's, so that nothing takes one for a crash.
#[must_use]
pub fn session_stem(when: LocalTime) -> String {
    format!("{SESSION_PREFIX}{}", stamp(when))
}

/// `2026-11-09-140322`, which sorts in time order.
fn stamp(when: LocalTime) -> String {
    format!(
        "{:04}-{:02}-{:02}-{:02}{:02}{:02}",
        when.year, when.month, when.day, when.hour, when.minute, when.second
    )
}

/// When a report was written, from its file name; any suffix telling apart reports from the
/// same second is ignored.
#[must_use]
pub fn stem_time(stem: &str) -> Option<LocalTime> {
    let rest = stem.strip_prefix("crash-")?;
    let number = |range: std::ops::Range<usize>| rest.get(range)?.parse::<u16>().ok();
    let separated = [4..5, 7..8, 10..11]
        .into_iter()
        .all(|range| rest.get(range) == Some("-"));
    if !separated {
        return None;
    }
    Some(LocalTime {
        year: number(0..4)?,
        month: number(5..7)?,
        day: number(8..10)?,
        hour: number(11..13)?,
        minute: number(13..15)?,
        second: number(15..17)?,
    })
}

/// The reports among `stems` written after `seen`, the newest first.
#[must_use]
pub fn unread(stems: impl IntoIterator<Item = String>, seen: Option<&str>) -> Vec<String> {
    let mut unread: Vec<String> = stems
        .into_iter()
        .filter(|stem| stem_time(stem).is_some())
        .filter(|stem| seen.is_none_or(|seen| stem.as_str() > seen))
        .collect();
    unread.sort_unstable_by(|a, b| b.cmp(a));
    unread
}

/// A line of activity: its time of day, to the millisecond, what it is about, and what happened.
#[must_use]
pub fn activity_line(time_of_day: Duration, area: &str, text: &str) -> String {
    let millis = time_of_day.as_millis();
    let (hours, minutes) = (millis / 3_600_000 % 24, millis / 60_000 % 60);
    let (seconds, millis) = (millis / 1000 % 60, millis % 1000);
    format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}  {area:<10} {text}")
}

/// `2026-11-09 14:03:22`.
#[must_use]
pub fn date_time(when: LocalTime) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        when.year, when.month, when.day, when.hour, when.minute, when.second
    )
}

/// `2 h 05 min 09 s`, `5 min 09 s` or `9 s`.
fn elapsed(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match (hours, minutes) {
        (0, 0) => format!("{seconds} s"),
        (0, _) => format!("{minutes} min {seconds:02} s"),
        _ => format!("{hours} h {minutes:02} min {seconds:02} s"),
    }
}

/// `512 MB`, or `9.3 GB` from a gigabyte up.
fn bytes(count: u64) -> String {
    const MB: u64 = 1024 * 1024;
    const GB: u64 = 1024 * MB;
    if count >= GB {
        // Tenths of a gigabyte, in whole numbers, which stay exact.
        let tenths = count * 10 / GB;
        format!("{}.{} GB", tenths / 10, tenths % 10)
    } else {
        format!("{} MB", count / MB)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DUMP_WARNING, NO_TRACE, Noted, Report, STOPPED_BY, State, What, activity_line, another,
        describe_exception, describe_signal, file_stem, for_sharing, session_stem, stem_time,
        trim_backtrace, unread,
    };
    use crate::crash;
    use crate::dashboard::{Dashboard, Kind};
    use crate::preferences::{Passwords, Preferences};
    use crate::system::{LocalTime, Memory};
    use b3313_protocol::{Message, Name, PlayerId, Role, Rules};
    use b3313_server::{Event, Listed, Status, Trouble};
    use std::net::{Ipv4Addr, SocketAddr};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    const WHEN: LocalTime = LocalTime {
        year: 2026,
        month: 11,
        day: 9,
        hour: 14,
        minute: 3,
        second: 22,
    };

    fn panic() -> What {
        What::Panic {
            thread: "main".to_owned(),
            message: "attempt to subtract with overflow".to_owned(),
            location: Some("src\\app.rs:599:5".to_owned()),
        }
    }

    fn report<'a>(what: &'a What, state: Option<&'a State>, activity: &'a [String]) -> Report<'a> {
        Report {
            what,
            when: WHEN,
            opened_for: Duration::from_secs(761),
            build: "b3313-panel 0.1.0, commit 97f43fe",
            system: Some("10.0.26100"),
            memory: Some(Memory {
                panel: 142 * 1024 * 1024,
                available: 10 * 1024 * 1024 * 1024,
                total: 32 * 1024 * 1024 * 1024,
            }),
            state,
            backtrace: Some("   0: b3313_panel::app::Panel::poll\n"),
            dump: None,
            activity: Some(activity),
            preferences: Some(
                "theme = dark\nserver = 203.0.113.7:41313\nserver_password = hunter2\n",
            ),
        }
    }

    #[test]
    fn a_report_says_what_failed_where_and_what_led_to_it() {
        let state = State {
            page: "Overview",
            server: "running on 0.0.0.0:41313 for 10:02, 3 players".to_owned(),
            play: "not joined".to_owned(),
            link: None,
            settings_file: Some("C:\\Hosting\\server.conf".to_owned()),
            running_settings: Some("max_players = 16\npassword = open sesame\n".to_owned()),
            servers: Vec::new(),
        };
        let activity = ["14:01:02.123  session    Player 2 joined".to_owned()];
        let text = report(&panic(), Some(&state), &activity).text();
        for expected in [
            "thread 'main' at src\\app.rs:599:5",
            "    attempt to subtract with overflow",
            "2026-11-09 14:03:22, 12 min 41 s after the panel opened",
            "commit 97f43fe",
            "the panel used 142 MB; 10.0 GB of 32.0 GB free",
            "Page:      Overview",
            "b3313_panel::app::Panel::poll",
            "Player 2 joined",
            "max_players = 16",
            "theme = dark",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
        }
        assert!(!text.contains("open sesame"), "{text}");
        assert!(!text.contains("hunter2"), "{text}");
        assert!(
            !text.contains("Minidump"),
            "only native crashes have one: {text}"
        );
        // With one, the report warns, beside it and at the end, that it is not redacted.
        let what = panic();
        let mut with_dump = report(&what, Some(&state), &activity);
        with_dump.dump = Some(Ok("crash-2026-11-09-140322.dmp"));
        let text = with_dump.text();
        assert_eq!(text.matches(DUMP_WARNING).count(), 2, "{text}");
    }

    /// A report the player asked for is read by whoever they send it to, who must not take
    /// it for a crash, and still must not be told what a crash's report keeps back.
    #[test]
    fn a_report_asked_for_says_nothing_crashed_and_gives_the_session() {
        let state = State {
            page: "Play",
            play: "playing as player 2 for 12:41".to_owned(),
            link: Some("round trip 48 ms, 0.3% lost".to_owned()),
            running_settings: Some("password = open sesame\n".to_owned()),
            ..State::default()
        };
        let activity = ["14:01:02.123  play       Joined as player 2".to_owned()];
        let text = report(&What::Asked, Some(&state), &activity).text();
        for expected in [
            "session report",
            "Nothing crashed",
            "Play:      playing as player 2 for 12:41",
            "Link:      round trip 48 ms, 0.3% lost",
            "Joined as player 2",
            "commit 97f43fe",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
        }
        for wrong in ["crash report", "Stack trace", "open sesame", "hunter2"] {
            assert!(!text.contains(wrong), "{wrong:?} in:\n{text}");
        }
        // A crash's report has no line for a link never measured.
        let text = report(&panic(), Some(&State::default()), &[]).text();
        assert!(!text.contains("Link:"), "{text}");
        assert!(text.contains("crash report"), "{text}");
    }

    #[test]
    fn a_report_says_what_it_could_not_gather() {
        let native = What::Native {
            thread: "4812".to_owned(),
            exception: "a stack overflow (0xC00000FD) at 0x00007FF6DEAD0000".to_owned(),
        };
        let mut gathered = report(&native, None, &[]);
        gathered.activity = None;
        gathered.backtrace = None;
        gathered.dump = Some(Err("access is denied"));
        let text = gathered.text();
        let stopped = format!("{STOPPED_BY} stopped the panel on thread '4812'");
        for expected in [
            stopped.as_str(),
            "a stack overflow",
            "could not be written: access is denied",
            "the panel was changing it as it crashed",
            "the panel was adding to it as it crashed",
            NO_TRACE,
            "the server was not running",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
        }
    }

    #[test]
    fn a_later_failure_adds_its_own_section() {
        let text = another(
            &panic(),
            Duration::from_secs(3725),
            Some("   0: frame\n"),
            None,
        );
        assert!(text.contains("Then, 1 h 02 min 05 s after the panel opened"));
        assert!(text.contains("attempt to subtract with overflow"));
        assert!(text.contains("0: frame"));
        assert!(!text.contains("Minidump"), "{text}");
        // A crash only the system caught, after a panic on another thread, says where its
        // minidump is and that it is not redacted, or why it has none, as a first one would.
        let native = What::Native {
            thread: "4812".to_owned(),
            exception: "a stack overflow (0xC00000FD) at 0x00007FF6DEAD0000".to_owned(),
        };
        let opened_for = Duration::from_secs(60);
        let dumped = another(&native, opened_for, None, Some(Ok("crash-2026.dmp")));
        for expected in ["Minidump:  crash-2026.dmp", DUMP_WARNING, NO_TRACE] {
            assert!(
                dumped.contains(expected),
                "missing {expected:?} in:\n{dumped}"
            );
        }
        let failed = another(&native, opened_for, None, Some(Err("the disk is full")));
        assert!(
            failed.contains("could not be written: the disk is full"),
            "{failed}"
        );
    }

    #[test]
    fn panic_traces_keep_only_the_program_s_own_frames() {
        let trace = "   0: std::backtrace::Backtrace::force_capture\n\
                     \x20            at /rustc/library/std/src/backtrace.rs:312\n\
                     \x20  1: b3313_panel::crash::on_panic\n\
                     \x20  2: std::sys::backtrace::__rust_end_short_backtrace<closure>\n\
                     \x20  3: std::panicking::panic_handler\n\
                     \x20  4: core::panicking::panic_fmt\n\
                     \x20  5: b3313_panel::app::Panel::poll\n\
                     \x20            at .\\panel\\src\\app.rs:599\n\
                     \x20  6: b3313_panel::main\n\
                     \x20  7: std::sys::backtrace::__rust_begin_short_backtrace<fn>\n\
                     \x20  8: main\n";
        let trimmed = trim_backtrace(trace);
        assert!(
            trimmed.contains("   5: b3313_panel::app::Panel::poll\n             at .\\panel\\src\\app.rs:599\n   6: b3313_panel::main\n"),
            "{trimmed}"
        );
        for gone in [
            "force_capture",
            "on_panic",
            "panic_fmt",
            "__rust",
            "   8: main",
        ] {
            assert!(!trimmed.contains(gone), "{gone:?} kept in:\n{trimmed}");
        }
        // Without Rust's markers, as in a trace taken for a native crash, nothing is left out.
        let unmarked = "   0: b3313_panel::main\n   1: main\n";
        assert_eq!(trim_backtrace(unmarked), unmarked);
    }

    #[test]
    fn exceptions_name_what_was_touched() {
        assert_eq!(
            describe_exception(0xC000_0005, 0x7FF6_0000_1234, &[1, 0x10]),
            "an access violation (0xC0000005) at 0x00007FF600001234, writing address \
             0x0000000000000010"
        );
        assert_eq!(
            describe_exception(0xC000_00FD, 0x10, &[0, 0x20]),
            "a stack overflow (0xC00000FD) at 0x0000000000000010"
        );
        assert!(describe_exception(0x1234_5678, 0, &[]).starts_with("an exception (0x12345678)"));
        // An access violation without its details still says what it was.
        assert!(describe_exception(0xC000_0005, 0, &[]).ends_with("at 0x0000000000000000"));
    }

    #[test]
    fn a_linux_signal_is_named_with_what_it_touched() {
        assert_eq!(
            describe_signal("SIGSEGV", Some(0x10)),
            "a memory access the panel may not make (SIGSEGV), touching address \
             0x0000000000000010"
        );
        assert!(describe_signal("SIGXCPU", Some(0)).starts_with("a fault (SIGXCPU)"));
        assert!(describe_signal("SIGSEGV", None).ends_with("sent by a program"));
    }

    #[test]
    fn secrets_are_left_out_and_paths_cut_to_file_names() {
        let text = "# password = in a comment stays\npassword = open sesame\npassword =\n\
                    server_password=hunter2\nmax_players = 16\n\
                    rom = D:\\Games\\Someone\\b3313 multiplayer.z64\nban_file = bans.txt\n\
                    recent_file = E:/hosting/server.conf\nlisten_address = 0.0.0.0:41313\n\
                    server = myserver.duckdns.org:41313\n";
        assert_eq!(
            for_sharing(text),
            "# password = in a comment stays\npassword = (left out)\npassword =\n\
             server_password = (left out)\nmax_players = 16\n\
             rom = b3313 multiplayer.z64\nban_file = bans.txt\n\
             recent_file = server.conf\nlisten_address = 0.0.0.0:41313\n\
             server = ••••••••:41313\n"
        );
    }

    /// The files as the server and the panel really write them, so that a setting added to
    /// either with a secret, a folder or a name in it fails here until the report hides it.
    #[test]
    fn the_settings_and_preferences_as_written_share_nothing_private() {
        let settings = b3313_server::Config {
            password: "open sesame".to_owned(),
            host_password: "crown jewels".to_owned(),
            ban_file: Some(PathBuf::from(r"D:\Private\bans.txt")),
            key_file: Some(PathBuf::from(r"D:\Private\server.key")),
            // Read from a file written for `b3313-server`, which the panel keeps as it found it.
            standalone: b3313_server::config::Standalone {
                invite_address: "weegee-home.duckdns.org:41313".to_owned(),
                log_file: Some(PathBuf::from(r"D:\Private\server.log")),
                ..b3313_server::config::Standalone::default()
            },
            ..b3313_server::Config::default()
        };
        let mut preferences = private_preferences();
        let passwords = Passwords {
            session: "hunter2",
            host: "paper crown",
        };
        preferences.remember_server("myserver.duckdns.org:41313", Some(passwords));
        for written in [settings.format(), preferences.format()] {
            let shared = for_sharing(&written);
            for private in [
                "open sesame",
                "crown jewels",
                "hunter2",
                "paper crown",
                "Private",
                "Weegee",
                "duckdns",
            ] {
                assert!(!shared.contains(private), "{private:?} kept in:\n{shared}");
            }
        }
        // What is safe and useful stays: which files, by name.
        let shared = for_sharing(&preferences.format());
        assert!(
            shared.contains("sm64_rom = Super Mario 64 (USA).z64"),
            "{shared}"
        );
        assert!(shared.contains("b3313_patch = b3313 a2ae.bps"), "{shared}");
        assert!(shared.contains("recomp = B3313 Recompiled.exe"), "{shared}");
        let shared = for_sharing(&settings.format());
        assert!(shared.contains("log_file = server.log"), "{shared}");
        assert!(
            shared.contains("invite_address = ••••••••:41313"),
            "{shared}"
        );
    }

    /// Preferences with every field given, so that one added fails here until it is: whatever
    /// holds a path, a name or a secret is given a private one, and the rest their usual values.
    fn private_preferences() -> Preferences {
        let usual = Preferences::default();
        Preferences {
            rom: Some(PathBuf::from(r"D:\Private\multiplayer.z64")),
            sm64_rom: Some(PathBuf::from(r"D:\Private\Super Mario 64 (USA).z64")),
            b3313_patch: Some(PathBuf::from(r"D:\Private\b3313 a2ae.bps")),
            recomp: Some(PathBuf::from(r"D:\Private\recomp\B3313 Recompiled.exe")),
            recent_files: vec![PathBuf::from(r"D:\Private\server.conf")],
            player_name: "Weegee".to_owned(),
            invite_name: Some("weegee-home.example.org".to_owned()),
            listen_address: Some("0.0.0.0:41313".to_owned()),
            seen_crash: Some("crash-2026-11-09-140322".to_owned()),
            servers: Vec::new(),
            zoom: usual.zoom,
            theme: usual.theme,
            mode: usual.mode,
            clock_24h: usual.clock_24h,
            window: usual.window,
            tooltip_seconds: usual.tooltip_seconds,
            sidebar_width: usual.sidebar_width,
            sidebar_collapsed: usual.sidebar_collapsed,
            overview: usual.overview,
            pages: usual.pages,
            alerts: usual.alerts,
            alert_sound: usual.alert_sound,
            alert_kinds: usual.alert_kinds,
            message_seconds: usual.message_seconds,
            confirm_stop: usual.confirm_stop,
            remember_views: usual.remember_views,
            player_sort: usual.player_sort,
            log_sort: usual.log_sort,
            ban_order: usual.ban_order,
            log_kinds: usual.log_kinds,
            player_widths: usual.player_widths,
            log_widths: usual.log_widths,
            rate_unit: usual.rate_unit,
            compact: usual.compact,
            start_page: usual.start_page,
            player_outfit: usual.player_outfit,
            server_mods: usual.server_mods,
            mod_choices: usual.mod_choices,
            chat_key: usual.chat_key,
            chat_seconds: usual.chat_seconds,
            chat_lines: usual.chat_lines,
            chat_on_hover: usual.chat_on_hover,
            chat_size: usual.chat_size,
            minimap: usual.minimap,
            map_key: usual.map_key,
            health: usual.health,
            timer: usual.timer,
            bot_port: usual.bot_port,
            reopen_settings: usual.reopen_settings,
            start_server: usual.start_server,
            streamer_mode: usual.streamer_mode,
            open_port: usual.open_port,
            // A newer panel's settings, which nobody here knows the meaning of.
            unknown: usual.unknown,
        }
    }

    /// Events, as the server words them, that name a player, say what was said, or name the
    /// folders of a file the server could not use.
    fn naming_events() -> Vec<Event> {
        let player = |number| PlayerId::new(number).unwrap_or_else(|| unreachable!());
        let (Some(name), Some(said)) = (Name::new("Rosalina"), Message::new("meet at the castle"))
        else {
            unreachable!("the test's name and message are clean");
        };
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, 50000));
        let listed = Listed {
            player: player(3),
            address,
            name: "Rosalina".to_owned(),
            role: Role::Host,
            connected: Duration::from_secs(90),
            link: None,
        };
        let status = Status {
            players: 1,
            max_players: 16,
            running_for: Duration::from_secs(60),
            host: Some((player(3), "Rosalina".to_owned())),
            game: None,
            has_world: false,
            ticks: None,
            traffic: (0.0, 0.0),
            has_password: true,
            banned: 0,
            rules: Rules::ALLOWED,
        };
        vec![
            Event::Named(player(3), name),
            Event::Chat {
                from: Some(player(3)),
                name: "Rosalina".to_owned(),
                text: said,
            },
            Event::CommandFailed("Nobody is called Rosalina".to_owned()),
            Event::Game("Rosalina found Toad.".to_owned()),
            Event::Timer("Rosalina started the timer.".to_owned()),
            Event::Players(vec![listed]),
            Event::Status(Box::new(status)),
            Event::ProgressNotKept(Trouble::NotWritten(
                r"cannot write D:\Rosalina\progress-a2ae.save".to_owned(),
            )),
            Event::StarsNotKept(Trouble::NotOpened(
                r"cannot read D:\Rosalina\stars-a2ae.txt".to_owned(),
            )),
        ]
    }

    #[test]
    fn a_report_keeps_events_without_names_what_was_said_or_folders() {
        for event in naming_events() {
            let noted = Noted::event(&event);
            assert!(!noted.as_str().contains("Rosalina"), "{event:?}: {noted:?}");
            assert!(!noted.as_str().contains("castle"), "{event:?}: {noted:?}");
        }
        // How long a line of chat was stays: a crash in drawing one can turn on that.
        let said = Message::new("meet at the castle").unwrap_or_else(|| unreachable!());
        let chat = Noted::event(&Event::Chat {
            from: None,
            name: "[Server]".to_owned(),
            text: said,
        });
        assert!(chat.as_str().contains("18 characters"), "{chat:?}");
        // What names nobody is kept as the log words it.
        let left = Event::Left(PlayerId::new(3).unwrap_or_else(|| unreachable!()));
        assert_eq!(Noted::event(&left).as_str(), left.to_string());
        // The panel's own words are kept as they are; other text by its length.
        let fixed = Noted::fixed("Crashing on purpose: ").then("panic");
        assert_eq!(fixed.as_str(), "Crashing on purpose: panic");
        assert_eq!(
            Noted::message("Kicked Rosalina").as_str(),
            "A message, 15 characters"
        );
    }

    /// What the log was told and the panel showed reaches a report through the one way it
    /// has, the activity, and a report as written names nobody, as it says.
    #[test]
    fn what_the_panel_was_told_and_showed_reaches_a_report_without_names() {
        let now = Instant::now();
        let mut dashboard = Dashboard::new(now);
        let events = naming_events();
        for event in &events {
            dashboard.apply(event, now);
        }
        // `list`'s answer, which the panel shows as a message, and messages of its own.
        if let Some(listed) = events
            .iter()
            .find(|event| matches!(event, Event::Players(_)))
        {
            crash::record("message", &Noted::event(listed));
        }
        dashboard.note(
            Kind::Problem,
            r"could not read D:\Rosalina\server.conf".to_owned(),
            now,
        );
        // What a session told the Play page, as it keeps it.
        crash::record("chat", &Noted::chat("Rosalina punched you"));
        let ended = r"could not start D:\Rosalina\B3313LiveRecompiled.exe";
        crash::record(
            "play",
            &Noted::fixed("The session ended: ")
                .then("Game not started")
                .then_length_of(ended),
        );
        crash::record(
            "play",
            &Noted::fixed("In level ")
                .then_number(9)
                .then(", area ")
                .then_number(1),
        );
        let preferences = "theme = red\nserver = rosalina-home.duckdns.org:41313\n";
        let gathered = crash::gather(&What::Asked, None, None, Some(preferences));
        let text = crash::hidden(&gathered, Some(preferences));
        assert!(text.contains("The players were listed: 1"), "{text}");
        assert!(text.contains("Player 3 took a name"), "{text}");
        assert!(text.contains("In level 9, area 1"), "{text}");
        assert!(text.contains("Game not started (51 characters)"), "{text}");
        for private in ["osalina", "castle", "LiveRecompiled"] {
            assert!(!text.contains(private), "{private:?} kept in:\n{text}");
        }
    }

    /// A crash on another thread while the panel's thread holds its state leaves the servers
    /// the preferences keep to hide them by.
    #[test]
    fn servers_are_hidden_while_the_panel_s_state_is_held() {
        let preferences = "server = rosalina-home.duckdns.org:41313\n";
        let _held = crash::lock(&crash::STATE);
        let text = crash::hidden(
            "could not reach rosalina-home.duckdns.org:41313",
            Some(preferences),
        );
        assert!(!text.contains("rosalina-home"), "{text}");
    }

    #[test]
    fn report_names_sort_by_time_and_give_it_back() {
        let stem = file_stem(WHEN);
        assert_eq!(stem_time(&stem), Some(WHEN));
        assert_eq!(stem_time(&format!("{stem}-2")), Some(WHEN));
        let later = file_stem(LocalTime {
            day: 10,
            hour: 1,
            ..WHEN
        });
        assert!(later > stem);
        assert_eq!(stem_time("crash-notes"), None);
        assert_eq!(stem_time("other-2026-11-09-140322"), None);
        // A report asked for is no crash's, and sorts by its time as they do.
        assert_eq!(stem_time(&session_stem(WHEN)), None);
        assert_eq!(session_stem(WHEN), "session-2026-11-09-140322");
    }

    #[test]
    fn unread_reports_are_those_after_the_last_seen_newest_first() {
        let stems = [
            "crash-2026-11-01-090000",
            "crash-2026-11-09-140322",
            "crash-2026-11-09-140322-2",
            "notes",
        ]
        .map(str::to_owned);
        assert_eq!(
            unread(stems.clone(), Some("crash-2026-11-01-090000")),
            ["crash-2026-11-09-140322-2", "crash-2026-11-09-140322"]
        );
        assert_eq!(unread(stems.clone(), None).len(), 3);
        assert_eq!(
            unread(stems, Some("crash-2026-11-09-140322-2")),
            Vec::<String>::new()
        );
    }

    #[test]
    fn activity_lines_give_the_time_to_the_millisecond() {
        let time = Duration::from_millis(14 * 3_600_000 + 3 * 60_000 + 22_512);
        assert_eq!(
            activity_line(time, "play", "Joined as player 2"),
            "14:03:22.512  play       Joined as player 2"
        );
    }
}
