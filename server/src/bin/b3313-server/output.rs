//! Where the server's log goes: the console, each line marked with its time and kind, and the
//! log file, if the settings name one.
//!
//! Under systemd the console is the journal, which keeps each line's time itself and reads a
//! priority from a `<N>` at its start: flags are warnings there, and problems errors, so
//! `journalctl -p warning` finds them.

use crate::clock;
use b3313_server::config::Standalone;
use b3313_server::{Kind, Report};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;

/// The widest kind's mark, `[moderation]`: every line's text starts after as many columns, so a
/// table's rows stay in line under their heading.
const MARK_WIDTH: usize = 12;

pub struct Output {
    /// Where the log is shown: the program's own output, unless a test gives another.
    console: Box<dyn Write + Send>,
    /// Whether the console is systemd's journal (it says so in `JOURNAL_STREAM`).
    journal: bool,
    file: Option<(PathBuf, File)>,
    /// Whether the ten-second reports are logged.
    reports: bool,
}

impl Output {
    pub fn new() -> Self {
        Self::to(
            Box::new(io::stdout()),
            std::env::var_os("JOURNAL_STREAM").is_some(),
        )
    }

    fn to(console: Box<dyn Write + Send>, journal: bool) -> Self {
        Self {
            console,
            journal,
            file: None,
            reports: false,
        }
    }

    /// Takes the log file and the reports setting from `settings`, keeping the file open if it
    /// is the one already open.
    ///
    /// Fails, naming the file, if it cannot be opened to add to.
    pub fn configure(&mut self, settings: &Standalone) -> Result<(), String> {
        self.reports = settings.reports;
        let same = self.file.as_ref().map(|(path, _)| path) == settings.log_file.as_ref();
        if !same {
            self.file = match &settings.log_file {
                Some(path) => {
                    let file = OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(path)
                        .map_err(|error| {
                            format!("cannot add to the log file {}: {error}", path.display())
                        })?;
                    Some((path.clone(), file))
                }
                None => None,
            };
        }
        Ok(())
    }

    /// Logs what a session reported, after its game's word, unless it is a routine report and
    /// those are not wanted.
    pub fn report(&mut self, report: &Report) {
        if report.event.is_routine() && !self.reports {
            return;
        }
        self.line(Kind::of(&report.event), &report.to_string());
    }

    /// Logs something the program itself has to say, a line or several.
    pub fn note(&mut self, kind: Kind, text: &str) {
        self.line(kind, text);
    }

    fn line(&mut self, kind: Kind, text: &str) {
        let time = clock::now();
        let mark = format!("[{}]", kind.key());
        let mut failed = None;
        for line in text.lines() {
            let marked = format!("{mark:<MARK_WIDTH$} {line}");
            // A console gone, as a terminal closed or a pipe whose reader ended, must not stop
            // the server: the players would be left with nothing, and the log file may still
            // be written.
            let _ = if self.journal {
                writeln!(self.console, "<{}>{marked}", priority(kind))
            } else {
                writeln!(self.console, "{time} {marked}")
            };
            if let Some((path, file)) = &mut self.file
                && let Err(error) = writeln!(file, "{time} {marked}")
            {
                failed = Some(format!(
                    "Stopped adding to the log file {}: {error}",
                    path.display()
                ));
            }
        }
        // Said once, to the console, and the file is let go rather than failing every line.
        if let Some(why) = failed {
            self.file = None;
            self.line(Kind::Problem, &why);
        }
    }
}

/// The journal's priority for a line of `kind`: warning, error or information.
fn priority(kind: Kind) -> u8 {
    match kind {
        Kind::Flag => 4,
        Kind::Problem => 3,
        Kind::Session | Kind::Moderation | Kind::Gameplay | Kind::Chat | Kind::Report => 6,
    }
}

#[cfg(test)]
mod tests {
    use super::Output;
    use b3313_server::Kind;
    use b3313_server::config::Standalone;
    use std::io::{self, Write};

    /// A console that can no longer be written to, as a terminal closed.
    struct Gone;

    impl Write for Gone {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }

    #[test]
    fn a_console_gone_stops_nothing_and_the_log_file_goes_on() -> Result<(), String> {
        let name = format!("b3313-console-gone-{}.log", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_file(&path);
        let mut out = Output::to(Box::new(Gone), false);
        let settings = Standalone {
            log_file: Some(path.clone()),
            ..Standalone::default()
        };
        out.configure(&settings)?;
        out.note(Kind::Session, "first");
        out.note(Kind::Problem, "second");
        drop(out);
        let written = std::fs::read_to_string(&path).map_err(|error| error.to_string());
        let _ = std::fs::remove_file(&path);
        let written = written?;
        assert!(
            written.contains("first") && written.contains("second"),
            "{written}"
        );
        Ok(())
    }
}
