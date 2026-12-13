//! The files a game's sessions are kept in: the shared progress, or the save the server owns,
//! and beside it the record of stars and places. Read as a session begins, written as they
//! grow, said when a write fails, and emptied by `reset`.

use super::{KeptStars, OTHER, Sessions, games_named};
use crate::config::Keeping;
use crate::event::{Event, Report, Trouble};
use crate::progress::{KeptSave, kept_file_name, read_kept, write_kept};
use crate::stars::{StarRecord, read_record, record_file_name, write_record};
use b3313_protocol::game;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A file that goes on failing to be written is said again at most this often, so a log is
/// not filled with it every `SAVE_INTERVAL`.
pub(super) const FAILURE_REMINDER: Duration = Duration::from_mins(1);

/// What to say of a try at writing a kept file, if anything: a failure when it begins and
/// once a minute while it lasts, and its end. `failing` is when it was last said, while it
/// lasts. The file is kept whatever happened, to be tried again at the next save: a failure
/// may pass, as when a virus scanner held the file, and a save the server owns must keep its
/// number for the players who play it.
///
/// The last try, as the session ends or the server stops, is not tried again: its failure is
/// always said, as what it was to keep is lost.
fn judge_write(
    failing: &mut Option<Instant>,
    written: Result<(), String>,
    (now, last): (Instant, bool),
) -> Option<Trouble> {
    match written {
        Ok(()) => failing.take().map(|_| Trouble::WrittenAgain),
        Err(why) if last => Some(Trouble::NotOpened(format!(
            "the latest was lost as the session ended, {why}"
        ))),
        Err(why) => {
            let due =
                failing.is_none_or(|said| now.saturating_duration_since(said) >= FAILURE_REMINDER);
            due.then(|| {
                *failing = Some(now);
                Trouble::NotWritten(why)
            })
        }
    }
}

impl Sessions {
    /// Where the save of `game`'s session is kept, if saves are kept and it has one: the
    /// games not known are no one game, whose stars would be another's.
    pub(super) fn kept_path(&self, game: u8) -> Option<PathBuf> {
        self.kept_beside(game, &kept_file_name(game))
    }

    /// Where the record of the stars of `game` is kept: beside its save, wherever that is.
    fn stars_path(&self, game: u8) -> Option<PathBuf> {
        self.kept_beside(game, &record_file_name(game))
    }

    /// The file named `name` in the folder saves are kept in, if `game`'s are kept.
    fn kept_beside(&self, game: u8, name: &str) -> Option<PathBuf> {
        let folder = self.config.progress_folder.as_ref()?;
        let is_kept = self.config.progress != Keeping::Forget && game != OTHER;
        is_kept.then(|| folder.join(name))
    }

    /// The stars of `game` as a session is to begin with them: those the last session of the
    /// game knew, while the server runs, or else what the file holds, and where they are kept.
    /// A file that cannot be read is said, left as it is, and the record kept only until the
    /// server stops.
    pub(super) fn open_stars(&mut self, game: u8) -> (StarRecord, Option<KeptStars>) {
        if let Some(at) = self.stars_left.iter().position(|left| left.game == game) {
            let left = self.stars_left.remove(at);
            return (left.record, left.kept);
        }
        let Some(path) = self.stars_path(game) else {
            return (StarRecord::default(), None);
        };
        match read_record(&path) {
            Ok(found) => {
                let record = found.unwrap_or_default();
                let kept = KeptStars {
                    path,
                    written: record.version(),
                    at: None,
                    failing: None,
                };
                (record, Some(kept))
            }
            Err(why) => {
                let trouble = Trouble::NotOpened(why);
                self.reports
                    .push(Report::of_game(game, Event::StarsNotKept(trouble)));
                (StarRecord::default(), None)
            }
        }
    }

    fn not_kept(&mut self, game: u8, why: String) {
        let trouble = Trouble::NotOpened(why);
        self.reports
            .push(Report::of_game(game, Event::ProgressNotKept(trouble)));
    }

    /// The kept save of `game` at `path` as a session is to begin with it: what the file
    /// holds, or a new save where there is no file yet. None, and said, if the file cannot
    /// be read, which is then left as it is, nothing written over it.
    ///
    /// A new save of a server that owns the save its players play is written at once: its
    /// number is asked of every player's game before anyone has got anything, and must be
    /// the same after the server stops and starts.
    pub(super) fn open_save(&mut self, game: u8, path: &Path) -> Option<KeptSave> {
        let found = match read_kept(path) {
            Ok(found) => found,
            Err(why) => {
                self.not_kept(game, why);
                return None;
            }
        };
        if let Some(save) = found {
            if !save.progress.is_empty() {
                let kept = Event::ProgressKept(save.progress.count());
                self.reports.push(Report::of_game(game, kept));
            }
            return Some(save);
        }
        let save = KeptSave::empty();
        if self.config.progress == Keeping::Own
            && let Err(error) = write_kept(path, game, &save)
        {
            self.not_kept(game, format!("cannot write {}: {error}", path.display()));
            return None;
        }
        Some(save)
    }

    /// Writes the record of stars of the session at `index`, if it is kept and has changed. A
    /// record that cannot be written is tried again at the next save (`judge_write`), unless
    /// this is the `last`.
    pub(super) fn save_stars(&mut self, index: usize, (now, last): (Instant, bool)) {
        let Some(run) = self.running.get_mut(index) else {
            return;
        };
        let record = run.session.stars();
        let version = record.version();
        let Some(kept) = run
            .stars_kept
            .as_mut()
            .filter(|kept| kept.written != version)
        else {
            return;
        };
        kept.at = Some(now);
        let written = write_record(&kept.path, run.game, record)
            .map(|()| kept.written = version)
            .map_err(|error| format!("cannot write {}: {error}", kept.path.display()));
        if let Some(trouble) = judge_write(&mut kept.failing, written, (now, last)) {
            self.reports
                .push(Report::of_game(run.game, Event::StarsNotKept(trouble)));
        }
    }

    /// Writes the save of the session at `index`, if it is kept and has grown. A save that
    /// cannot be written is tried again at the next save (`judge_write`), unless this is the
    /// `last`.
    pub(super) fn save_progress(&mut self, index: usize, (now, last): (Instant, bool)) {
        let Some(run) = self.running.get_mut(index) else {
            return;
        };
        let (progress, version) = run.session.progress();
        let Some(kept) = run.kept.as_mut().filter(|kept| kept.written != version) else {
            return;
        };
        kept.at = Some(now);
        let save = KeptSave {
            number: kept.number,
            progress: *progress,
        };
        let written = write_kept(&kept.path, run.game, &save)
            .map(|()| kept.written = version)
            .map_err(|error| format!("cannot write {}: {error}", kept.path.display()));
        if let Some(trouble) = judge_write(&mut kept.failing, written, (now, last)) {
            self.reports
                .push(Report::of_game(run.game, Event::ProgressNotKept(trouble)));
        }
    }

    /// Writes every kept save and record of stars that has changed, now: as the server stops,
    /// a last time, so that a failure is said even if it was said a moment ago.
    pub fn save_all(&mut self, now: Instant) {
        for index in 0..self.running.len() {
            self.save_progress(index, (now, true));
            self.save_stars(index, (now, true));
        }
    }

    /// Empties the kept save of `game` at `path`, and says whether there was one. A save
    /// the server owns is begun anew under another number, so that no game started with
    /// the old one is let back in with what it holds; any other is removed. A file that is no
    /// save is said and left as it is, as when a session begins, which reads none from it.
    ///
    /// # Errors
    /// Fails, with why, if the save could not be written or removed. It is then as it was,
    /// and would be read back by the next session.
    fn empty_save(&mut self, game: u8, path: &Path) -> Result<bool, String> {
        match (self.config.progress, read_kept(path)) {
            (_, Ok(None)) => Ok(false),
            (_, Err(why)) => {
                self.not_kept(game, why);
                Ok(true)
            }
            (Keeping::Own, Ok(Some(_))) => write_kept(path, game, &KeptSave::empty())
                .map(|()| true)
                .map_err(|error| format!("cannot write {}: {error}", path.display())),
            (Keeping::Keep | Keeping::Forget, Ok(Some(_))) => std::fs::remove_file(path)
                .map(|()| true)
                .map_err(|error| format!("cannot remove {}: {error}", path.display())),
        }
    }

    /// Removes the file of the record of the stars of `game`, and forgets the record kept
    /// while the server runs, and says whether either held anything. A file that is no record
    /// is said and left as it is, as a save is.
    ///
    /// # Errors
    /// Fails, with why, if the file could not be removed. Nothing is forgotten then: the next
    /// session would read the file back.
    fn empty_stars(&mut self, game: u8) -> Result<bool, String> {
        let had_file = match self.stars_path(game) {
            None => false,
            Some(path) => match read_record(&path) {
                Ok(None) => false,
                Err(why) => {
                    let trouble = Trouble::NotOpened(why);
                    self.reports
                        .push(Report::of_game(game, Event::StarsNotKept(trouble)));
                    true
                }
                Ok(Some(record)) => {
                    std::fs::remove_file(&path)
                        .map_err(|error| format!("cannot remove {}: {error}", path.display()))?;
                    !record.is_empty()
                }
            },
        };
        let left = self.stars_left.iter().position(|left| left.game == game);
        let had_left = left.is_some_and(|at| {
            let left = self.stars_left.remove(at);
            !left.record.is_empty()
        });
        Ok(had_left || had_file)
    }

    /// Tells the server's owner that the record of stars and places of `game` could not be
    /// emptied, and `why`.
    fn stars_not_emptied(&mut self, game: u8, why: &str) {
        let line = format!(
            "The record of stars and places of {} was not emptied: {why}. `reset stars` tries \
             again",
            game::describe(game)
        );
        self.reports
            .push(Report::of_game(game, Event::CommandFailed(line)));
    }

    /// Empties the shared progress of `game`'s session, or of every session with none named:
    /// in memory, by forgetting the session, and in its kept save; and the stars it knows of
    /// with it. Returns the addresses of those who were in a session emptied, whose session has
    /// ended with it.
    ///
    /// A save that cannot be emptied leaves its game as it was, its session playing on, and the
    /// server's owner told why, to try again: were the session ended, the next would read the
    /// old save back, and a save the server owns keep its number. A record of stars that cannot
    /// be removed after the save was emptied is told as well, and `reset stars` tries again.
    pub fn reset(&mut self, game: Option<u8>) -> Vec<SocketAddr> {
        let mut told = Vec::new();
        let mut emptied = false;
        let mut failed = false;
        for game in games_named(game) {
            let running = self.running.iter().position(|run| run.game == game);
            let path = self.kept_path(game);
            let had_file = match path.map(|path| self.empty_save(game, &path)) {
                None => false,
                Some(Ok(had)) => had,
                Some(Err(why)) => {
                    failed = true;
                    let line = format!(
                        "The session of {} was not reset, and plays on: {why}. `reset` tries again",
                        game::describe(game)
                    );
                    self.reports
                        .push(Report::of_game(game, Event::CommandFailed(line)));
                    continue;
                }
            };
            let had_stars = self.empty_stars(game).unwrap_or_else(|why| {
                failed = true;
                self.stars_not_emptied(game, &why);
                true
            });
            if running.is_none() && !had_file && !had_stars {
                continue;
            }
            emptied = true;
            self.reports
                .push(Report::of_game(game, Event::ProgressReset));
            if let Some(index) = running {
                told.extend(self.forget(index));
            }
            // What the session knew of stars goes with its progress: the stars collected are
            // no longer the shared progress's.
            self.stars_left.retain(|left| left.game != game);
        }
        if !emptied && !failed {
            let nothing = match game {
                Some(game) => format!(
                    "The session of {} has no progress to empty.",
                    game::describe(game)
                ),
                None => "No session has progress to empty.".to_owned(),
            };
            self.reports
                .push(Report::of_server(Event::CommandFailed(nothing)));
        }
        told
    }

    /// Empties the record of stars and places of `game`, or of every game with none named, in
    /// memory and in its file, and leaves the shared progress and the sessions as they are:
    /// for a record that stars a changed bridge made up have filled. Nobody is told, as no
    /// game shows the record.
    pub fn reset_stars(&mut self, game: Option<u8>) {
        let mut emptied = false;
        let mut failed = false;
        for game in games_named(game) {
            // A running session's file is written empty at its next save; any other's removed.
            let had = match self.running.iter_mut().find(|run| run.game == game) {
                Some(run) => Ok(run.session.forget_stars()),
                None => self.empty_stars(game),
            };
            let had = had.unwrap_or_else(|why| {
                failed = true;
                self.stars_not_emptied(game, &why);
                false
            });
            if had {
                emptied = true;
                let line = "The record of stars and places, which races, hunts and \"Where am \
                            I?\" go by, was emptied";
                self.reports
                    .push(Report::of_game(game, Event::Game(line.to_owned())));
            }
        }
        if !emptied && !failed {
            let nothing = match game {
                Some(game) => format!(
                    "{} has no stars or places recorded to empty.",
                    game::describe(game)
                ),
                None => "No game has stars or places recorded to empty.".to_owned(),
            };
            self.reports
                .push(Report::of_server(Event::CommandFailed(nothing)));
        }
    }
}
