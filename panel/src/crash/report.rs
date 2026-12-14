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
mod tests;
