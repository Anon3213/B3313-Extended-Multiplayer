//! A server's sessions: one for each game, so players of every version of B3313 play on one
//! server at once, each with those of their own.
//!
//! A bridge states its game as it joins, and is admitted to that game's session, which is
//! made when its first player comes; a packet from a player goes to the session that has
//! them. The games this program does not know share one more session, which still refuses a
//! second of them while a first is being played, as a server's one session used to. Each
//! session is a `Session` as ever, with its own players, numbers, host and chat.
//!
//! A session's progress can be kept in a file (`Config::progress`), read when the session is
//! made and written as it grows. A server may go further and own the save its players play:
//! the file is then all there is of it, players' games are started with a save apart from
//! their own, and a session takes only games started with its save as it now is, by the
//! save's number (`terms`).
//!
//! Beside each game's save is the record of the stars its players' bridges reported, which a
//! race may be for, and of the places their warps reached, which "Where am I?" may go to
//! (`crate::stars`): read and written with the save, emptied with it,
//! and, under `progress = forget`, kept from one session of a game to the next only while the
//! server runs.

use crate::config::Keeping;
use crate::console::{Command, Order};
use crate::event::{Event, Report, Trouble};
use crate::gate::Door;
use crate::limits::holder_of;
use crate::progress::{KeptSave, kept_file_name, read_kept, write_kept};
use crate::stars::{StarRecord, read_record, record_file_name, write_record};
use crate::{Config, Session};
use b3313_protocol::{Features, Packet, PlayerId, Rule, Terms, game};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A kept save is written at most this often: progress comes a star at a time, and each write
/// waits for the disk between two ticks.
const SAVE_INTERVAL: Duration = Duration::from_secs(5);

/// A file that goes on failing to be written is said again at most this often, so a log is
/// not filled with it every `SAVE_INTERVAL`.
const FAILURE_REMINDER: Duration = Duration::from_mins(1);

/// The game of the session for games this program does not know.
const OTHER: u8 = 0;

/// Where a session's progress is kept, and how much of it is there.
#[derive(Debug)]
struct Kept {
    path: PathBuf,
    /// The save's number, which the file has too.
    number: u64,
    /// The session's progress number as the file has it.
    written: u64,
    /// When the file was last written, or tried.
    at: Option<Instant>,
    /// When a failure to write it was last said, while writing it fails.
    failing: Option<Instant>,
}

/// Where a session's record of stars is kept, and how much of it is there.
#[derive(Debug)]
struct KeptStars {
    path: PathBuf,
    /// The record's version as the file has it.
    written: u64,
    /// When the file was last written, or tried.
    at: Option<Instant>,
    /// When a failure to write it was last said, while writing it fails.
    failing: Option<Instant>,
}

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

#[derive(Debug)]
struct Running {
    /// The game its players play, or `OTHER`.
    game: u8,
    session: Session,
    kept: Option<Kept>,
    stars_kept: Option<KeptStars>,
}

/// The stars a game's session knew of when it ended, and where they are kept, for its next
/// session while the server runs: under `progress = forget` they are kept nowhere else.
#[derive(Debug)]
struct StarsLeft {
    game: u8,
    record: StarRecord,
    kept: Option<KeptStars>,
}

#[derive(Debug)]
pub struct Sessions {
    config: Config,
    /// The sessions made so far, in the order their first players came.
    running: Vec<Running>,
    /// What the sessions' keeper has to say itself: of saves, and of sessions ended.
    reports: Vec<Report>,
    stars_left: Vec<StarsLeft>,
}

/// The games a command of the server's owner is for: `game`, or every one with none named,
/// the games not known among them.
fn games_named(game: Option<u8>) -> Vec<u8> {
    match game {
        Some(game) => vec![game],
        None => (game::GAMES.iter().map(|(number, _)| *number))
            .chain([OTHER])
            .collect(),
    }
}

/// The session a player of `game` is admitted to: their game's, if this program knows it.
fn session_of(game: u8) -> u8 {
    if game::name(game).is_some() {
        game
    } else {
        OTHER
    }
}

impl Sessions {
    #[must_use]
    pub const fn new(config: Config) -> Self {
        Self {
            config,
            running: Vec::new(),
            reports: Vec::new(),
            stars_left: Vec::new(),
        }
    }

    /// Whether anyone is in any session.
    #[must_use]
    pub fn has_players(&self) -> bool {
        self.running.iter().any(|run| run.session.has_players())
    }

    /// The games whose sessions have players, in the order the sessions were made.
    #[must_use]
    pub fn games_with_players(&self) -> Vec<u8> {
        let playing = self.running.iter().filter(|run| run.session.has_players());
        playing.map(|run| run.game).collect()
    }

    /// The session of `game`, if it has been made.
    pub fn session_mut(&mut self, game: u8) -> Option<&mut Session> {
        let run = self.running.iter_mut().find(|run| run.game == game)?;
        Some(&mut run.session)
    }

    /// Keeps nothing more in any session for the players lost from `ip`, which is banned.
    pub fn give_up_seats_at(&mut self, ip: IpAddr) {
        for run in &mut self.running {
            run.session.give_up_seats_at(ip);
        }
    }

    /// Everyone in every session: their game, their number in its session, and their address.
    #[must_use]
    pub fn players(&self) -> Vec<(u8, PlayerId, SocketAddr)> {
        let seats = |run: &Running| {
            let game = run.game;
            let players = run.session.players().into_iter();
            players.map(move |(player, address)| (game, player, address))
        };
        self.running.iter().flat_map(seats).collect()
    }

    fn index_of(&self, address: SocketAddr) -> Option<usize> {
        self.running
            .iter()
            .position(|run| run.session.is_player(address))
    }

    /// Where the save of `game`'s session is kept, if saves are kept and it has one: the
    /// games not known are no one game, whose stars would be another's.
    fn kept_path(&self, game: u8) -> Option<PathBuf> {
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
    fn open_stars(&mut self, game: u8) -> (StarRecord, Option<KeptStars>) {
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
    fn open_save(&mut self, game: u8, path: &Path) -> Option<KeptSave> {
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

    /// The place of `game`'s session among those running, made now if it was not there.
    fn ensure(&mut self, game: u8) -> usize {
        if let Some(index) = self.running.iter().position(|run| run.game == game) {
            return index;
        }
        let config = self.config.clone();
        let path = self.kept_path(game);
        let save = path.as_deref().and_then(|path| self.open_save(game, path));
        let (session, kept) = match (save, path) {
            (Some(save), Some(path)) => {
                let session = Session::with_progress(config, save.progress);
                let kept = Kept {
                    path,
                    number: save.number,
                    written: session.progress().1,
                    at: None,
                    failing: None,
                };
                (session, Some(kept))
            }
            _ => (Session::with_config(config), None),
        };
        let (stars, stars_kept) = self.open_stars(game);
        self.running.push(Running {
            game,
            session: session.knowing_stars(stars),
            kept,
            stars_kept,
        });
        self.running.len() - 1
    }

    /// What `game`'s session asks of whoever joins it: that their game was started with the
    /// session's save as it now is, where the server owns the save, and nothing where
    /// players play their own. The session is made to say so, as its save is.
    pub fn terms(&mut self, game: u8) -> Terms {
        if self.config.progress != Keeping::Own {
            return Terms::default();
        }
        let index = self.ensure(session_of(game));
        let kept = self.running.get(index).and_then(|run| run.kept.as_ref());
        // No save that could be kept is no save to ask for: players then play their own, as
        // the server's owner has been told.
        Terms {
            save: kept.map(|kept| kept.number),
            ..Terms::default()
        }
    }

    /// Writes the record of stars of the session at `index`, if it is kept and has changed. A
    /// record that cannot be written is tried again at the next save (`judge_write`), unless
    /// this is the `last`.
    fn save_stars(&mut self, index: usize, (now, last): (Instant, bool)) {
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
    fn save_progress(&mut self, index: usize, (now, last): (Instant, bool)) {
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

    /// Runs one tick of every session, and returns each one's packets to send. Kept saves
    /// that have grown are written, each at most every `SAVE_INTERVAL`.
    pub fn tick(&mut self, now: Instant) -> Vec<(SocketAddr, Packet)> {
        let mut packets = Vec::new();
        for index in 0..self.running.len() {
            let Some(run) = self.running.get_mut(index) else {
                continue;
            };
            packets.extend(run.session.tick(now));
            let is_due = |at: Option<Instant>| {
                at.is_none_or(|at| now.saturating_duration_since(at) >= SAVE_INTERVAL)
            };
            let progress_due = run.kept.as_ref().is_some_and(|kept| is_due(kept.at));
            let stars_due = run.stars_kept.as_ref().is_some_and(|kept| is_due(kept.at));
            if progress_due {
                self.save_progress(index, (now, false));
            }
            if stars_due {
                self.save_stars(index, (now, false));
            }
        }
        packets
    }

    /// Counts a datagram sent to `to`, as it went over the wire, for its player's report.
    pub fn record_sent(&mut self, to: SocketAddr, bytes: usize) {
        if let Some(run) = self.index_of(to).and_then(|at| self.running.get_mut(at)) {
            run.session.record_sent(to, bytes);
        }
    }

    /// Counts packets the gate dropped by its rate limits, and how long a tick of all the
    /// sessions took and how late it began. These are the server's, not one session's, so
    /// every session is told the same, and `take_reports` passes on one tick report of them.
    pub fn record_tick(&mut self, rate_limited: u64, late: Duration, took: Duration) {
        for run in &mut self.running {
            run.session.record_rate_limited(rate_limited);
            run.session.record_tick_time(late, took);
        }
    }

    /// What happened since the last call, each with the game of its session.
    pub fn take_reports(&mut self) -> Vec<Report> {
        let mut reports = std::mem::take(&mut self.reports);
        for (index, run) in self.running.iter_mut().enumerate() {
            let game = run.game;
            let events = run.session.take_events().into_iter();
            reports.extend(events.filter_map(|event| match event {
                // The server's ticks, which every session counted alike: once, from the
                // first.
                Event::Ticks(_) if index == 0 => Some(Report::of_server(event)),
                Event::Ticks(_) => None,
                event => Some(Report::of_game(game, event)),
            }));
        }
        reports
    }

    /// What the hosts and moderators asked for in the chat since the last call, each for the
    /// session it was asked in.
    ///
    /// A ban asked in the chat is refused, and its asker told, if anyone in another session
    /// plays from that address, or may come back to a seat kept for them there: a ban is the
    /// whole server's, and a host or moderator of one game's session has no say over another's
    /// players. The server's owner may still ban it.
    pub fn take_orders(&mut self) -> Vec<Order> {
        let mut orders = Vec::new();
        for index in 0..self.running.len() {
            let Some(run) = self.running.get_mut(index) else {
                continue;
            };
            let game = run.game;
            for (command, asker) in run.session.take_orders_asked() {
                if let (Command::Ban(target), Some(asker)) = (&command, asker)
                    && self.address_shared_elsewhere(index, *target)
                    && let Some(run) = self.running.get_mut(index)
                {
                    run.session.refuse_ban_of_shared_address(asker, *target);
                    continue;
                }
                orders.push(Order::of_game(game, command));
            }
        }
        orders
    }

    /// Whether someone in a session other than the one at `index` plays from the address of
    /// its player `target`, or holds a seat there from it, as a ban would take it: by who holds
    /// it (`holder_of`). A ban gives up those seats too (`give_up_seats_at`).
    fn address_shared_elsewhere(&self, index: usize, target: PlayerId) -> bool {
        let players = self.running.get(index).map(|run| run.session.players());
        let found = players.and_then(|players| {
            let found = players.into_iter().find(|&(player, _)| player == target);
            found.map(|(_, address)| holder_of(address.ip()))
        });
        let Some(holder) = found else {
            return false;
        };
        let mut others = (self.running.iter().enumerate())
            .filter(|&(at, _)| at != index)
            .map(|(_, other)| &other.session);
        others.any(|other| {
            let mut playing = other.players().into_iter();
            other.has_seat_at(holder) || playing.any(|(_, at)| holder_of(at.ip()) == holder)
        })
    }

    /// Ends the session of `game`: its save is written and the session forgotten, so the next
    /// player of that game begins one afresh. Returns the addresses of those who were in it,
    /// for whoever sends them word; nothing if there was no such session.
    pub fn end(&mut self, game: u8, now: Instant) -> Vec<SocketAddr> {
        let Some(index) = self.running.iter().position(|run| run.game == game) else {
            return Vec::new();
        };
        // The progress a last time, as the next session reads it from the file; the stars
        // stay with the record the next session takes up while the server runs.
        self.save_progress(index, (now, true));
        self.save_stars(index, (now, false));
        self.forget(index)
    }

    /// Forgets the session at `index`, saying that it ended, and returns the addresses of
    /// those who were in it. Nobody is reported as leaving one by one: `Event::Ended` of a
    /// game's session says all of them are out.
    fn forget(&mut self, index: usize) -> Vec<SocketAddr> {
        if index >= self.running.len() {
            return Vec::new();
        }
        let mut run = self.running.remove(index);
        let game = run.game;
        self.stars_left.retain(|left| left.game != game);
        self.stars_left.push(StarsLeft {
            game,
            record: run.session.take_stars(),
            kept: run.stars_kept.take(),
        });
        let last = run.session.take_events().into_iter();
        self.reports
            .extend(last.map(|event| Report::of_game(game, event)));
        self.reports.push(Report::of_game(game, Event::Ended));
        let players = run.session.players().into_iter();
        players.map(|(_, address)| address).collect()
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

    /// `status`'s answer: each session summed up, or the server alone while it has none.
    #[must_use]
    pub fn status(&self, running_for: Duration, banned: usize) -> Vec<Report> {
        if self.running.is_empty() {
            let empty = Session::with_config(self.config.clone());
            let status = empty.status(running_for, banned);
            return vec![Report::of_server(Event::Status(Box::new(status)))];
        }
        let summed = |run: &Running| {
            let status = run.session.status(running_for, banned);
            Report::of_game(run.game, Event::Status(Box::new(status)))
        };
        self.running.iter().map(summed).collect()
    }

    /// `list`'s answer: the players of each session that has any, or that nobody is playing.
    #[must_use]
    pub fn listing(&self, now: Instant) -> Vec<Report> {
        let listed = |run: &Running| {
            let players = run.session.listing(now);
            (!players.is_empty()).then(|| Report::of_game(run.game, Event::Players(players)))
        };
        let lists: Vec<Report> = self.running.iter().filter_map(listed).collect();
        if lists.is_empty() {
            return vec![Report::of_server(Event::Players(Vec::new()))];
        }
        lists
    }

    /// Says `text` as the server in the chat of `game`'s session, which reports it, or, with
    /// none named, of every session, reported once as said to the whole server.
    pub fn say_as_server(&mut self, game: Option<u8>, text: &b3313_protocol::Message) {
        let Some(game) = game else {
            for run in &mut self.running {
                run.session.hear_server(text);
            }
            let said = Session::said_by_server(text);
            self.reports.push(Report::of_server(said));
            return;
        };
        if let Some(session) = self.session_mut(game) {
            session.say_as_server(text);
        } else {
            let why = format!("Nobody is playing {}.", game::describe(game));
            self.reports
                .push(Report::of_server(Event::CommandFailed(why)));
        }
    }

    /// Allows `rule` or turns it off, as the server's owner asked: in `game`'s session, or
    /// with none named in every session, and in those begun from now on until the server
    /// stops. Each session changed says so to its players and reports it.
    pub fn set_rule(&mut self, game: Option<u8>, rule: Rule, allowed: bool) {
        let Some(game) = game else {
            let before = self.config.rules;
            self.config.rules = before.with(rule, allowed);
            // Every session, not only up to the first that changed.
            let mut changed = false;
            for run in &mut self.running {
                changed |= run.session.set_rule(rule, allowed, None).is_ok();
            }
            if before != self.config.rules || changed {
                let event = Event::RulesChanged {
                    rule,
                    allowed,
                    by: None,
                };
                self.reports.push(Report::of_server(event));
            } else {
                let already = format!(
                    "Every session has {} {} already.",
                    rule.word(),
                    if allowed { "allowed" } else { "turned off" }
                );
                self.reports
                    .push(Report::of_server(Event::CommandFailed(already)));
            }
            return;
        };
        let outcome = match self.session_mut(game) {
            Some(session) => session.set_rule(rule, allowed, None),
            None => Err(format!("Nobody is playing {}.", game::describe(game))),
        };
        if let Err(why) = outcome {
            self.reports
                .push(Report::of_server(Event::CommandFailed(why)));
        }
    }

    /// The session a command that names a player is for: the one named, or with none named
    /// the one session that has players.
    ///
    /// # Errors
    /// Fails, with a line for the server's owner, if that session has not been made, or none
    /// was named while several have players, or none has.
    pub fn session_for(&mut self, game: Option<u8>, command: &Command) -> Result<u8, String> {
        let playing = self.games_with_players();
        match (game, playing.as_slice()) {
            (Some(game), _) if self.running.iter().any(|run| run.game == game) => Ok(game),
            (Some(game), _) => Err(format!("Nobody is playing {}.", game::describe(game))),
            (None, [only]) => Ok(*only),
            (None, []) => Err("Nobody is playing.".to_owned()),
            (None, [first, ..]) => {
                let words: Vec<&str> = playing.iter().map(|game| game::word(*game)).collect();
                Err(format!(
                    "Players of {} versions are here ({}): begin the command with the \
                     version, as `{} {}`.",
                    playing.len(),
                    words.join(", "),
                    game::word(*first),
                    command.as_typed()
                ))
            }
        }
    }
}

impl Door for Sessions {
    fn receive(&mut self, from: SocketAddr, packet: Packet, now: Instant) -> Option<Packet> {
        let index = match (self.index_of(from), &packet) {
            (Some(index), _) => index,
            // A stranger the gate let through: admitted to their game's session.
            (None, Packet::Hello { game, .. }) => self.ensure(session_of(*game)),
            (None, _) => return None,
        };
        self.running
            .get_mut(index)?
            .session
            .receive(from, packet, now)
    }

    fn record_received(&mut self, from: SocketAddr, bytes: usize) {
        if let Some(run) = self.index_of(from).and_then(|at| self.running.get_mut(at)) {
            run.session.record_received(from, bytes);
        }
    }

    fn is_player(&self, address: SocketAddr) -> bool {
        self.index_of(address).is_some()
    }

    fn terms(&mut self, game: u8) -> Terms {
        Self::terms(self, game)
    }

    fn turned_away(&mut self, from: SocketAddr, game: u8) {
        let refused = Event::SaveNotPlayed { address: from };
        self.reports
            .push(Report::of_game(session_of(game), refused));
    }

    fn announced(&mut self, from: SocketAddr, features: Features) {
        if let Some(run) = self.index_of(from).and_then(|at| self.running.get_mut(at)) {
            run.session.announced(from, features);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FAILURE_REMINDER, SAVE_INTERVAL, Sessions};
    use crate::Config;
    use crate::config::Keeping;
    use crate::console::Command;
    use crate::event::{Event, Report, Trouble};
    use crate::gate::Door as _;
    use crate::progress::{kept_file_name, read_kept};
    use crate::stars::{Pool, record_file_name};
    use b3313_protocol::{
        PROGRESS_SIZE, Packet, PlayerId, Position, Progress, RejectReason, Rule, Rules, Sighting,
        Star, StarNews,
    };
    use std::net::{Ipv4Addr, SocketAddr};
    use std::path::PathBuf;
    use std::time::Instant;

    fn client(port: u16) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, port))
    }

    /// Sends what the gate passes on once the handshake of a bridge playing `game` checks out.
    fn join(sessions: &mut Sessions, port: u16, game: u8, now: Instant) -> Option<Packet> {
        let hello = Packet::Hello {
            cookie: 0,
            game,
            handshake: Vec::new(),
        };
        sessions.receive(client(port), hello, now)
    }

    fn is_welcome(reply: Option<&Packet>) -> bool {
        matches!(reply, Some(Packet::Welcome { .. }))
    }

    /// The server's owner, naming no session, changes the rule in every one and in those
    /// begun after; naming one, in that one alone.
    #[test]
    fn the_owners_rule_is_of_every_session_and_those_to_come_or_of_the_one_named() {
        let now = Instant::now();
        let mut sessions = Sessions::new(Config::default());
        join(&mut sessions, 1, 1, now);
        sessions.take_reports();
        sessions.set_rule(None, Rule::Warps, false);
        let reports = sessions.take_reports();
        let changed = Event::RulesChanged {
            rule: Rule::Warps,
            allowed: false,
            by: None,
        };
        assert!(reports.contains(&Report::of_game(1, changed.clone())));
        assert!(reports.contains(&Report::of_server(changed)));
        join(&mut sessions, 2, 2, now);
        for game in [1, 2] {
            let rules = sessions.session_mut(game).map(|session| session.rules());
            assert_eq!(
                rules,
                Some(Rules::ALLOWED.with(Rule::Warps, false)),
                "{game}"
            );
        }
        sessions.take_reports();
        // So already, everywhere.
        sessions.set_rule(None, Rule::Warps, false);
        let reports = sessions.take_reports();
        assert!(
            matches!(reports.as_slice(), [Report { game: None, event: Event::CommandFailed(why) }] if why.contains("already")),
            "{reports:?}"
        );
        // One session named, and one nobody plays.
        sessions.set_rule(Some(2), Rule::Bots, false);
        let bots = |sessions: &mut Sessions, game| {
            let session = sessions.session_mut(game);
            session.is_some_and(|session| session.rules().allows(Rule::Bots))
        };
        assert!(bots(&mut sessions, 1) && !bots(&mut sessions, 2));
        sessions.take_reports();
        sessions.set_rule(Some(3), Rule::Bots, false);
        let reports = sessions.take_reports();
        assert!(
            matches!(reports.as_slice(), [Report { game: None, event: Event::CommandFailed(why) }] if why.contains("Nobody is playing")),
            "{reports:?}"
        );
    }

    /// A report of the first `stars` stars.
    fn stars(stars: usize) -> Progress {
        let mut bytes = [0; PROGRESS_SIZE];
        for star in 0..stars {
            if let Some(byte) = bytes.get_mut(4 + star / 8) {
                *byte |= 1 << (star % 8);
            }
        }
        Progress::from_bytes(bytes)
    }

    /// A folder of one test's own, removed when dropped.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = format!("b3313-sessions-{}-{name}", std::process::id());
            let path = std::env::temp_dir().join(folder);
            let _ = std::fs::remove_dir_all(&path);
            Self(path)
        }

        /// Settings that keep saves here.
        fn keeping(&self) -> Config {
            Config {
                progress: Keeping::Keep,
                progress_folder: Some(self.0.clone()),
                ..Config::default()
            }
        }

        /// Settings of a server whose saves, kept here, are the ones its players play.
        fn owning(&self) -> Config {
            Config {
                progress: Keeping::Own,
                ..self.keeping()
            }
        }

        fn save_of(&self, game: u8) -> PathBuf {
            self.0.join(kept_file_name(game))
        }
    }

    #[test]
    fn a_server_that_owns_the_save_asks_for_it_by_a_number_that_lasts_until_it_is_emptied()
    -> Result<(), String> {
        let folder = Folder::new("own");
        let now = Instant::now();
        let mut sessions = Sessions::new(folder.owning());
        // Asked before anyone has joined or got anything: the save is begun, and kept at
        // once, to be the same save after the server stops and starts.
        let save = sessions
            .terms(2)
            .save
            .ok_or("the save is not the server's")?;
        assert_eq!(sessions.terms(2).save, Some(save), "the same each time");
        assert_ne!(sessions.terms(3).save, Some(save), "each game has its own");
        let kept = read_kept(&folder.save_of(2))?.ok_or("not kept")?;
        assert_eq!((kept.number, kept.progress), (save, Progress::default()));
        // The games not known are no one game: no save is asked of them, as none is kept.
        assert_eq!(sessions.terms(0).save, None);
        assert_eq!(sessions.terms(200).save, None);

        join(&mut sessions, 1, 2, now);
        sessions.receive(client(1), Packet::Progress(Box::new(stars(4))), now);
        sessions.tick(now);
        drop(sessions);
        let mut again = Sessions::new(folder.owning());
        assert_eq!(again.terms(2).save, Some(save), "the same after a restart");
        let kept = read_kept(&folder.save_of(2))?.ok_or("not kept")?;
        assert_eq!((kept.number, kept.progress), (save, stars(4)));

        // Emptied, it is another save: a game started with the old one holds what it had.
        join(&mut again, 2, 2, now);
        assert_eq!(again.reset(Some(2)), [client(2)]);
        let emptied = again.terms(2).save.ok_or("no save after the reset")?;
        assert_ne!(emptied, save);
        let kept = read_kept(&folder.save_of(2))?.ok_or("not kept")?;
        assert_eq!((kept.number, kept.progress), (emptied, Progress::default()));
        Ok(())
    }

    /// Where what is to be written over `path` goes first: a folder there makes the writing
    /// fail, as another program holding the file would.
    fn blocker(path: PathBuf) -> PathBuf {
        let mut name = path.into_os_string();
        name.push(".b3313-saving");
        PathBuf::from(name)
    }

    /// A save and a record of stars that cannot be written for a while stay the session's:
    /// tried again at each save, said when it begins, once a minute while it lasts and when it
    /// ends, and the save the server owns is still the one asked of its players.
    #[test]
    fn a_kept_file_that_cannot_be_written_for_a_while_is_tried_again_and_still_asked_for()
    -> Result<(), String> {
        let folder = Folder::new("own-unwritten");
        let start = Instant::now();
        let mut sessions = Sessions::new(folder.owning());
        let save = sessions
            .terms(2)
            .save
            .ok_or("the save is not the server's")?;
        join(&mut sessions, 1, 2, start);
        take_a_star(&mut sessions, 1, start);
        sessions.receive(client(1), Packet::Progress(Box::new(stars(4))), start);
        let blockers = [
            blocker(folder.save_of(2)),
            blocker(folder.0.join(record_file_name(2))),
        ];
        for path in &blockers {
            std::fs::create_dir_all(path).map_err(|error| error.to_string())?;
        }
        sessions.take_reports();
        let troubles = |sessions: &mut Sessions| -> Vec<Trouble> {
            let events = events_of(sessions, Some(2)).into_iter();
            let troubles = events.filter_map(|event| match event {
                Event::ProgressNotKept(trouble) | Event::StarsNotKept(trouble) => Some(trouble),
                _ => None,
            });
            troubles.collect()
        };
        let failed = |troubles: &[Trouble]| {
            troubles.len() == 2
                && troubles
                    .iter()
                    .all(|trouble| matches!(trouble, Trouble::NotWritten(_)))
        };

        sessions.tick(start);
        let said = troubles(&mut sessions);
        assert!(failed(&said), "said as it begins: {said:?}");
        assert_eq!(
            sessions.terms(2).save,
            Some(save),
            "still the server's save"
        );
        sessions.tick(start + SAVE_INTERVAL);
        assert_eq!(troubles(&mut sessions), [], "not said at every try");
        sessions.tick(start + FAILURE_REMINDER);
        let said = troubles(&mut sessions);
        assert!(failed(&said), "said again a minute on: {said:?}");

        for path in &blockers {
            std::fs::remove_dir(path).map_err(|error| error.to_string())?;
        }
        let later = start + FAILURE_REMINDER + SAVE_INTERVAL;
        sessions.tick(later);
        assert_eq!(
            troubles(&mut sessions),
            [Trouble::WrittenAgain, Trouble::WrittenAgain]
        );
        let kept = read_kept(&folder.save_of(2))?.ok_or("not kept")?;
        assert_eq!((kept.number, kept.progress), (save, stars(4)));
        assert!(folder.0.join(record_file_name(2)).exists());
        sessions.tick(later + SAVE_INTERVAL);
        assert_eq!(troubles(&mut sessions), [], "said once");
        Ok(())
    }

    /// The last save, as the server stops, says it failed even a moment after the failure was
    /// last said: nothing tries it again.
    #[test]
    fn the_last_save_always_says_it_failed() -> Result<(), String> {
        let folder = Folder::new("unwritten-last");
        let start = Instant::now();
        let mut sessions = Sessions::new(folder.keeping());
        join(&mut sessions, 1, 2, start);
        sessions.receive(client(1), Packet::Progress(Box::new(stars(4))), start);
        let blocked = blocker(folder.save_of(2));
        std::fs::create_dir_all(&blocked).map_err(|error| error.to_string())?;
        sessions.tick(start);
        sessions.take_reports();
        sessions.save_all(start + SAVE_INTERVAL);
        let events = events_of(&mut sessions, Some(2));
        assert!(
            matches!(
                events.as_slice(),
                [Event::ProgressNotKept(Trouble::NotOpened(why))] if why.contains("lost")
            ),
            "{events:?}"
        );
        Ok(())
    }

    /// A save the server owns that cannot be emptied leaves the session playing and its save
    /// as it was, number and all, and the server's owner told so; once it can be, a reset
    /// goes through.
    #[test]
    fn a_save_that_cannot_be_emptied_is_not_reset_and_its_session_plays_on() -> Result<(), String> {
        let folder = Folder::new("own-unreset");
        let now = Instant::now();
        let mut sessions = Sessions::new(folder.owning());
        let save = sessions
            .terms(2)
            .save
            .ok_or("the save is not the server's")?;
        join(&mut sessions, 1, 2, now);
        sessions.receive(client(1), Packet::Progress(Box::new(stars(4))), now);
        sessions.tick(now);
        let blocked = blocker(folder.save_of(2));
        std::fs::create_dir_all(&blocked).map_err(|error| error.to_string())?;
        sessions.take_reports();

        assert_eq!(sessions.reset(Some(2)), []);
        let events = events_of(&mut sessions, Some(2));
        assert!(
            matches!(
                events.as_slice(),
                [Event::CommandFailed(why)] if why.contains("was not reset")
            ),
            "{events:?}"
        );
        assert_eq!(sessions.games_with_players(), [2]);
        assert_eq!(sessions.terms(2).save, Some(save));
        let kept = read_kept(&folder.save_of(2))?.ok_or("not kept")?;
        assert_eq!((kept.number, kept.progress), (save, stars(4)));

        std::fs::remove_dir(&blocked).map_err(|error| error.to_string())?;
        assert_eq!(sessions.reset(Some(2)), [client(1)]);
        assert_ne!(sessions.terms(2).save, Some(save));
        Ok(())
    }

    #[test]
    fn a_server_asks_for_no_save_unless_it_owns_one_it_can_keep() {
        let folder = Folder::new("asks-none");
        let unplaced = Config {
            progress_folder: None,
            ..folder.owning()
        };
        for config in [Config::default(), folder.keeping(), unplaced] {
            let mut sessions = Sessions::new(config);
            assert_eq!(sessions.terms(2).save, None);
        }
        assert!(!folder.0.exists(), "and nothing is made by the asking");
    }

    #[test]
    fn a_save_the_server_owns_that_cannot_be_read_is_left_and_no_save_is_asked_for()
    -> Result<(), std::io::Error> {
        let folder = Folder::new("own-damaged");
        std::fs::create_dir_all(&folder.0)?;
        std::fs::write(folder.save_of(2), "not a save")?;
        let mut sessions = Sessions::new(folder.owning());
        assert_eq!(sessions.terms(2).save, None);
        let events = events_of(&mut sessions, Some(2));
        assert!(
            matches!(events.as_slice(), [Event::ProgressNotKept(Trouble::NotOpened(why))] if why.contains("not a save")),
            "{events:?}"
        );
        // Nor does emptying it write over what may be something else.
        sessions.reset(Some(2));
        assert_eq!(std::fs::read_to_string(folder.save_of(2))?, "not a save");
        Ok(())
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The events reported since the last look, of `game`'s session.
    fn events_of(sessions: &mut Sessions, game: Option<u8>) -> Vec<Event> {
        let reports = sessions.take_reports().into_iter();
        let of_game = reports.filter(|report| report.game == game);
        of_game.map(|report| report.event).collect()
    }

    /// The bridge at `port` says its Mario took the star of 10-1, from beside it, as the
    /// server is first told by its state.
    fn take_a_star(sessions: &mut Sessions, port: u16, now: Instant) {
        let mut state = [0; b3313_protocol::PLAYER_STATE_SIZE];
        let place: Vec<u8> = [1, 1, 0, 10]
            .into_iter()
            .chain(
                [0.0_f32, 0.0, 0.0]
                    .iter()
                    .flat_map(|along| along.to_be_bytes()),
            )
            .collect();
        for (slot, byte) in state.iter_mut().zip(place) {
            *slot = byte;
        }
        sessions.receive(client(port), Packet::State { sequence: 1, state }, now);
        let news = StarNews {
            id: 0,
            sighting: Sighting::Collected,
            star: Star {
                level: 10,
                area: 1,
                parameters: 0x7800_012A,
                position: Position::new([10.0, 50.0, 0.0]).unwrap_or_else(|| unreachable!()),
            },
        };
        sessions.receive(client(port), Packet::Stars(vec![news]), now);
    }

    fn stars_known(sessions: &mut Sessions, game: u8) -> usize {
        let session = sessions.session_mut(game);
        session.map_or(0, |session| session.stars().pool(Pool::Collected).len())
    }

    fn places_known(sessions: &mut Sessions, game: u8) -> Vec<(i16, u8)> {
        let session = sessions.session_mut(game);
        session.map_or_else(Vec::new, |session| session.stars().places().collect())
    }

    /// The stars a game's players found, and the places their warps reached, are kept beside
    /// its save: written as they come, a session after a restart begins knowing them, and a
    /// reset empties them with the save.
    #[test]
    fn the_stars_found_are_kept_beside_the_save_and_emptied_with_it() {
        let folder = Folder::new("stars");
        let now = Instant::now();
        let mut sessions = Sessions::new(folder.keeping());
        join(&mut sessions, 1, 2, now);
        take_a_star(&mut sessions, 1, now);
        let reached = Packet::Reached { level: 10, area: 1 };
        sessions.receive(client(1), reached, now);
        assert_eq!(stars_known(&mut sessions, 2), 1);
        sessions.tick(now);
        assert_eq!(places_known(&mut sessions, 2), [(10, 1)]);
        assert!(
            folder.0.join(record_file_name(2)).exists(),
            "written at the first tick after"
        );
        drop(sessions);

        let mut again = Sessions::new(folder.keeping());
        join(&mut again, 2, 2, now);
        assert_eq!(stars_known(&mut again, 2), 1, "known after a restart");
        assert_eq!(places_known(&mut again, 2), [(10, 1)]);
        again.reset(Some(2));
        assert!(!folder.0.join(record_file_name(2)).exists());
        join(&mut again, 3, 2, now);
        assert_eq!(stars_known(&mut again, 2), 0, "emptied with the progress");
        assert_eq!(places_known(&mut again, 2), []);
    }

    /// `reset stars` empties a game's record of stars and places alone: its players play on,
    /// and the shared progress is kept.
    #[test]
    fn resetting_the_stars_empties_them_alone() {
        let folder = Folder::new("reset-stars");
        let now = Instant::now();
        let mut sessions = Sessions::new(folder.keeping());
        join(&mut sessions, 1, 2, now);
        take_a_star(&mut sessions, 1, now);
        sessions.receive(client(1), Packet::Reached { level: 10, area: 1 }, now);
        sessions.receive(client(1), Packet::Progress(Box::new(stars(3))), now);
        sessions.tick(now);
        let record = folder.0.join(record_file_name(2));
        assert!(record.exists());
        sessions.take_reports();

        sessions.reset_stars(Some(2));
        assert!(matches!(
            events_of(&mut sessions, Some(2)).as_slice(),
            [Event::Game(_)]
        ));
        assert_eq!(stars_known(&mut sessions, 2), 0);
        assert_eq!(places_known(&mut sessions, 2), []);
        assert!(sessions.is_player(client(1)), "the session goes on");
        let progress = sessions.session_mut(2).map(|session| *session.progress().0);
        assert_eq!(progress, Some(stars(3)), "the progress is kept");
        sessions.tick(now + SAVE_INTERVAL);
        assert_eq!(
            crate::stars::read_record(&record).map(|read| read.is_some_and(|read| read.is_empty())),
            Ok(true),
            "written empty"
        );
        assert!(folder.save_of(2).exists());

        // Nothing left: said so, to the server's owner.
        sessions.take_reports();
        sessions.reset_stars(None);
        let said = events_of(&mut sessions, None);
        assert!(
            matches!(said.as_slice(), [Event::CommandFailed(_)]),
            "{said:?}"
        );
    }

    /// With nothing kept on disk, a game's stars last from one of its sessions to the next
    /// while the server runs, and a reset empties them there too.
    #[test]
    fn under_forget_the_stars_found_last_while_the_server_runs() {
        let now = Instant::now();
        let mut sessions = Sessions::new(Config::default());
        join(&mut sessions, 1, 2, now);
        take_a_star(&mut sessions, 1, now);
        sessions.end(2, now);
        join(&mut sessions, 2, 2, now);
        assert_eq!(stars_known(&mut sessions, 2), 1);
        sessions.end(2, now);
        sessions.take_reports();
        sessions.reset(Some(2));
        assert_eq!(events_of(&mut sessions, Some(2)), [Event::ProgressReset]);
        join(&mut sessions, 3, 2, now);
        assert_eq!(stars_known(&mut sessions, 2), 0);
    }

    /// A record of stars that cannot be read is said and left as it is, the record kept only
    /// while the server runs; the save beside it is kept as ever.
    #[test]
    fn a_record_of_stars_that_cannot_be_read_is_said_and_left_with_the_save_kept()
    -> Result<(), std::io::Error> {
        let folder = Folder::new("stars-damaged");
        std::fs::create_dir_all(&folder.0)?;
        let record = folder.0.join(record_file_name(2));
        std::fs::write(&record, "not a record")?;
        let now = Instant::now();
        let mut sessions = Sessions::new(folder.keeping());
        join(&mut sessions, 1, 2, now);
        let events = events_of(&mut sessions, Some(2));
        let said = events.iter().any(|event| {
            matches!(event, Event::StarsNotKept(Trouble::NotOpened(why)) if why.contains("not a record of stars"))
        });
        assert!(said, "{events:?}");
        take_a_star(&mut sessions, 1, now);
        sessions.receive(client(1), Packet::Progress(Box::new(stars(3))), now);
        sessions.tick(now);
        sessions.save_all(now);
        assert_eq!(
            stars_known(&mut sessions, 2),
            1,
            "known while the server runs"
        );
        assert_eq!(std::fs::read_to_string(&record)?, "not a record");
        assert!(folder.save_of(2).exists(), "the save is kept all the same");
        Ok(())
    }

    #[test]
    fn players_of_each_game_have_a_session_and_a_player_limit_of_their_own() {
        let now = Instant::now();
        let mut sessions = Sessions::new(Config {
            max_players: 1,
            ..Config::default()
        });
        for (port, game) in [(1, 1), (2, 2), (3, 3)] {
            let reply = join(&mut sessions, port, game, now);
            assert!(is_welcome(reply.as_ref()), "game {game}: {reply:?}");
        }
        assert_eq!(sessions.games_with_players(), [1, 2, 3]);
        // Each is the first of their own session, and a second of a game finds it full.
        let numbers: Vec<u8> = sessions.players().iter().map(|seat| seat.1.get()).collect();
        assert!(numbers.iter().all(|number| Some(number) == numbers.first()));
        let full = join(&mut sessions, 4, 2, now);
        assert_eq!(full, Some(Packet::Rejected(RejectReason::Full)));

        // What each session reports says whose it is.
        let reports = sessions.take_reports();
        let joined = |game: u8, port: u16| {
            reports.iter().any(|report| {
                report.game == Some(game)
                    && matches!(report.event, Event::Joined(_, from) if from == client(port))
            })
        };
        assert!(joined(1, 1) && joined(2, 2) && joined(3, 3), "{reports:?}");
    }

    #[test]
    fn games_not_known_share_a_session_that_plays_one_of_them_at_a_time() {
        let now = Instant::now();
        let mut sessions = Sessions::new(Config::default());
        // One that said no game, and one of a game a newer program knows.
        assert!(is_welcome(join(&mut sessions, 1, 0, now).as_ref()));
        assert!(is_welcome(join(&mut sessions, 2, 200, now).as_ref()));
        assert_eq!(sessions.games_with_players(), [0]);
        // Another game not known is another game all the same.
        let refused = join(&mut sessions, 3, 201, now);
        assert_eq!(
            refused,
            Some(Packet::Rejected(RejectReason::WrongGame(200)))
        );
        // And a game that is known has its own session beside them.
        assert!(is_welcome(join(&mut sessions, 4, 1, now).as_ref()));
        assert_eq!(sessions.games_with_players(), [0, 1]);
    }

    #[test]
    fn a_packet_goes_to_the_session_that_has_its_player_and_a_strangers_nowhere() {
        let now = Instant::now();
        let mut sessions = Sessions::new(Config::default());
        join(&mut sessions, 1, 1, now);
        join(&mut sessions, 2, 2, now);
        sessions.take_reports();

        let report = || Packet::Progress(Box::new(stars(2)));
        sessions.receive(client(2), report(), now);
        sessions.receive(client(9), report(), now);
        let added = |events: Vec<Event>| {
            events
                .iter()
                .any(|event| matches!(event, Event::ProgressAdded(_, 2)))
        };
        assert!(added(events_of(&mut sessions, Some(2))));
        sessions.receive(client(1), report(), now);
        // The first session's own: the second's two stars were never its.
        assert!(added(events_of(&mut sessions, Some(1))));
        assert!(!sessions.is_player(client(9)));
    }

    #[test]
    fn a_kept_save_is_written_as_progress_comes_and_given_to_the_next_session() {
        let folder = Folder::new("kept");
        let start = Instant::now();
        let mut sessions = Sessions::new(folder.keeping());
        join(&mut sessions, 1, 2, start);
        join(&mut sessions, 2, 0, start);
        let report = || Packet::Progress(Box::new(stars(3)));
        sessions.receive(client(1), report(), start);
        sessions.receive(client(2), report(), start);
        sessions.tick(start);
        assert!(
            folder.save_of(2).exists(),
            "written at the first tick after"
        );
        assert!(!folder.save_of(0).exists(), "games not known keep none");
        assert!(!folder.save_of(1).exists(), "nobody played that game");

        // More progress soon after waits its turn, and is written as the server stops.
        sessions.receive(client(1), Packet::Progress(Box::new(stars(5))), start);
        sessions.tick(start + SAVE_INTERVAL / 2);
        sessions.save_all(start + SAVE_INTERVAL / 2);
        drop(sessions);

        // The server started again: the session begins with it, and whoever joins is sent it.
        let mut again = Sessions::new(folder.keeping());
        join(&mut again, 7, 2, start);
        let events = events_of(&mut again, Some(2));
        assert!(events.contains(&Event::ProgressKept(5)), "{events:?}");
        let sent = again.tick(start);
        let given = sent.iter().any(|(to, packet)| {
            *to == client(7)
                && matches!(packet, Packet::SessionProgress(kept) if **kept == stars(5))
        });
        assert!(given, "{sent:?}");
    }

    #[test]
    fn nothing_is_kept_unless_asked_and_a_place_is_named() {
        let folder = Folder::new("not-kept");
        let now = Instant::now();
        let unasked = Config {
            progress: Keeping::Forget,
            ..folder.keeping()
        };
        let unplaced = Config {
            progress_folder: None,
            ..folder.keeping()
        };
        for config in [unasked, unplaced] {
            let mut sessions = Sessions::new(config);
            join(&mut sessions, 1, 2, now);
            sessions.receive(client(1), Packet::Progress(Box::new(stars(3))), now);
            sessions.tick(now);
            sessions.save_all(now);
            assert!(!folder.0.exists());
        }
    }

    #[test]
    fn a_save_that_cannot_be_read_is_said_and_left_as_it_is() -> Result<(), std::io::Error> {
        let folder = Folder::new("damaged");
        std::fs::create_dir_all(&folder.0)?;
        std::fs::write(folder.save_of(2), "not a save")?;
        let now = Instant::now();
        let mut sessions = Sessions::new(folder.keeping());
        assert!(is_welcome(join(&mut sessions, 1, 2, now).as_ref()));
        let events = events_of(&mut sessions, Some(2));
        let said = events.iter().any(
            |event| matches!(event, Event::ProgressNotKept(Trouble::NotOpened(why)) if why.contains("not a save")),
        );
        assert!(said, "{events:?}");

        sessions.receive(client(1), Packet::Progress(Box::new(stars(3))), now);
        sessions.tick(now);
        sessions.save_all(now);
        assert_eq!(std::fs::read_to_string(folder.save_of(2))?, "not a save");
        Ok(())
    }

    #[test]
    fn a_reset_empties_a_sessions_progress_and_its_save_and_ends_it_for_its_players() {
        let folder = Folder::new("reset");
        let now = Instant::now();
        let mut sessions = Sessions::new(folder.keeping());
        for (port, game) in [(1, 1), (2, 2)] {
            join(&mut sessions, port, game, now);
            sessions.receive(client(port), Packet::Progress(Box::new(stars(3))), now);
        }
        sessions.tick(now);
        sessions.take_reports();

        let ended = sessions.reset(Some(2));
        assert_eq!(ended, [client(2)]);
        assert!(!folder.save_of(2).exists());
        assert!(folder.save_of(1).exists(), "the other game's is untouched");
        let events = events_of(&mut sessions, Some(2));
        assert_eq!(events, [Event::ProgressReset, Event::Ended]);
        assert_eq!(sessions.games_with_players(), [1]);

        // Whoever comes next begins with nothing.
        join(&mut sessions, 3, 2, now);
        let events = events_of(&mut sessions, Some(2));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, Event::ProgressKept(_))),
            "{events:?}"
        );
        let sent = sessions.tick(now);
        let given = sent
            .iter()
            .any(|(to, packet)| *to == client(3) && matches!(packet, Packet::SessionProgress(_)));
        assert!(!given, "{sent:?}");
    }

    #[test]
    fn a_reset_of_every_session_reaches_saves_nobody_is_playing() {
        let folder = Folder::new("reset-all");
        let now = Instant::now();
        let mut sessions = Sessions::new(folder.keeping());
        join(&mut sessions, 1, 3, now);
        sessions.receive(client(1), Packet::Progress(Box::new(stars(2))), now);
        sessions.tick(now);
        sessions.save_all(now);
        drop(sessions);

        // A server started since, with nobody in it yet.
        let mut again = Sessions::new(folder.keeping());
        assert_eq!(again.reset(None), Vec::<SocketAddr>::new());
        assert!(!folder.save_of(3).exists());
        assert_eq!(
            again.take_reports(),
            [Report::of_game(3, Event::ProgressReset)]
        );
        // And with nothing left to empty, it says so.
        again.reset(None);
        let said = again.take_reports();
        assert!(
            matches!(
                said.as_slice(),
                [Report {
                    game: None,
                    event: Event::CommandFailed(_)
                }]
            ),
            "{said:?}"
        );
    }

    #[test]
    fn ending_a_session_leaves_the_others_playing_and_keeps_its_save() {
        let folder = Folder::new("end");
        let now = Instant::now();
        let mut sessions = Sessions::new(folder.keeping());
        join(&mut sessions, 1, 1, now);
        join(&mut sessions, 2, 2, now);
        sessions.receive(client(2), Packet::Progress(Box::new(stars(4))), now);
        sessions.take_reports();

        assert_eq!(sessions.end(2, now), [client(2)]);
        assert_eq!(sessions.end(2, now), Vec::<SocketAddr>::new(), "it is gone");
        assert_eq!(sessions.games_with_players(), [1]);
        assert!(sessions.is_player(client(1)) && !sessions.is_player(client(2)));
        let events = events_of(&mut sessions, Some(2));
        assert!(events.contains(&Event::Ended), "{events:?}");

        // Written as it ended, though the save's turn had not come: the next begins with it.
        join(&mut sessions, 3, 2, now);
        let events = events_of(&mut sessions, Some(2));
        assert!(events.contains(&Event::ProgressKept(4)), "{events:?}");
    }

    #[test]
    fn a_command_of_a_player_is_for_the_one_session_playing_or_the_one_named() {
        let now = Instant::now();
        let mut sessions = Sessions::new(Config::default());
        let kick = PlayerId::new(1).map(Command::Kick);
        let Some(kick) = kick else {
            unreachable!("1 is a player's number");
        };
        assert!(sessions.session_for(None, &kick).is_err());
        assert!(sessions.session_for(Some(2), &kick).is_err());

        join(&mut sessions, 1, 2, now);
        assert_eq!(sessions.session_for(None, &kick), Ok(2));
        assert_eq!(sessions.session_for(Some(2), &kick), Ok(2));

        join(&mut sessions, 2, 3, now);
        let unclear = sessions.session_for(None, &kick);
        assert!(
            unclear
                .as_ref()
                .is_err_and(|why| why.contains("v102h3 kick 1") && why.contains("v102h3ua")),
            "{unclear:?}"
        );
        assert_eq!(sessions.session_for(Some(3), &kick), Ok(3));
    }

    #[test]
    fn what_the_owner_says_to_everyone_is_reported_once_and_to_one_session_as_its_own() {
        let now = Instant::now();
        let mut sessions = Sessions::new(Config::default());
        // Each says who they are, as a bridge does on joining: the chat is for those listed.
        for (port, game, name) in [(1, 1, "Mario"), (2, 2, "Luigi")] {
            join(&mut sessions, port, game, now);
            let introduce = Packet::Introduce {
                name: b3313_protocol::Name::new(name),
                outfit: None,
                host_password: String::new(),
                returning: None,
            };
            sessions.receive(client(port), introduce, now);
        }
        sessions.take_reports();
        let said = |reports: &[Report]| -> Vec<Option<u8>> {
            let chat = reports
                .iter()
                .filter(|report| matches!(report.event, Event::Chat { from: None, .. }));
            chat.map(|report| report.game).collect()
        };
        let Some(text) = b3313_protocol::Message::new("back soon") else {
            unreachable!("plain letters");
        };

        sessions.say_as_server(None, &text);
        assert_eq!(said(&sessions.take_reports()), [None]);
        sessions.say_as_server(Some(2), &text);
        assert_eq!(said(&sessions.take_reports()), [Some(2)]);
        // A game nobody plays is said so, as nothing would hear the line.
        sessions.say_as_server(Some(3), &text);
        let reports = sessions.take_reports();
        assert!(
            matches!(reports.as_slice(), [Report { game: None, event: Event::CommandFailed(why) }] if why.contains("Nobody is playing")),
            "{reports:?}"
        );
        // The players are sent the line: both the one said to all, one of them the other.
        let sent = sessions.tick(now);
        let lines_to = |port: u16| -> usize {
            let theirs = sent.iter().filter(|(to, _)| *to == client(port));
            let lines = theirs.filter_map(|(_, packet)| match packet {
                Packet::Said(lines) => Some(lines.iter()),
                _ => None,
            });
            let said = lines.flatten();
            said.filter(|line| line.text.as_str().contains("back soon"))
                .count()
        };
        assert_eq!((lines_to(1), lines_to(2)), (1, 2), "{sent:?}");
    }

    /// A ban is the whole server's: a host may ban in the chat only an address nobody in
    /// another game's session plays from or holds a seat from, and is told why not. A kick is
    /// theirs as ever.
    #[test]
    fn a_ban_in_the_chat_is_refused_for_an_address_another_session_plays_from() {
        let now = Instant::now();
        let mut sessions = Sessions::new(Config {
            host_password: "crown".to_owned(),
            ..Config::default()
        });
        let mario = SocketAddr::from((Ipv4Addr::new(127, 0, 0, 3), 1));
        let shared = |port| SocketAddr::from((Ipv4Addr::new(127, 0, 0, 2), port));
        let enter = |sessions: &mut Sessions, at, game, name: &str, host_password: &str| {
            let hello = Packet::Hello {
                cookie: 0,
                game,
                handshake: Vec::new(),
            };
            sessions.receive(at, hello, now);
            let introduce = Packet::Introduce {
                name: b3313_protocol::Name::new(name),
                outfit: None,
                host_password: host_password.to_owned(),
                returning: None,
            };
            sessions.receive(at, introduce, now);
        };
        enter(&mut sessions, mario, 1, "Mario", "crown");
        enter(&mut sessions, shared(1), 1, "Luigi", "");
        enter(&mut sessions, shared(2), 2, "Peach", "");
        let say = |sessions: &mut Sessions, id, text: &str| {
            let text = b3313_protocol::Message::new(text).unwrap_or_else(|| unreachable!());
            sessions.receive(mario, Packet::Say { id, text }, now);
        };
        let told_mario = |sessions: &mut Sessions| -> Vec<String> {
            let sent = sessions.tick(now).into_iter();
            let to_mario = sent.filter(|(to, _)| *to == mario);
            let lines = to_mario.filter_map(|(_, packet)| match packet {
                Packet::Said(lines) => Some(lines),
                _ => None,
            });
            let lines = lines.flatten();
            lines.map(|line| line.text.as_str().to_owned()).collect()
        };
        told_mario(&mut sessions);

        say(&mut sessions, 1, "/ban Luigi");
        assert_eq!(sessions.take_orders(), []);
        let told = told_mario(&mut sessions);
        assert!(
            told.iter()
                .any(|line| line.contains("another version's player")),
            "{told:?}"
        );
        assert!(sessions.is_player(shared(1)) && sessions.is_player(shared(2)));

        say(&mut sessions, 2, "/kick Luigi");
        let luigi = PlayerId::new(1).unwrap_or_else(|| unreachable!());
        assert_eq!(
            sessions.take_orders(),
            [crate::Order::of_game(1, Command::Kick(luigi))]
        );
        // Peach's connection is lost, and her seat kept: she is that session's still.
        sessions.receive(shared(2), Packet::Bye { returning: true }, now);
        assert!(!sessions.is_player(shared(2)));
        say(&mut sessions, 3, "/ban Luigi");
        assert_eq!(sessions.take_orders(), []);
        // With nobody else there, the ban goes on to be carried out.
        sessions.end(2, now);
        say(&mut sessions, 4, "/ban Luigi");
        assert_eq!(
            sessions.take_orders(),
            [crate::Order::of_game(1, Command::Ban(luigi))]
        );
    }

    #[test]
    fn the_servers_ticks_are_reported_once_however_many_sessions_count_them() {
        use b3313_protocol::metrics::REPORT_INTERVAL;
        use std::time::Duration;
        let start = Instant::now();
        let mut sessions = Sessions::new(Config::default());
        join(&mut sessions, 1, 1, start);
        join(&mut sessions, 2, 2, start);
        sessions.tick(start);
        sessions.record_tick(3, Duration::ZERO, Duration::from_millis(1));
        sessions.take_reports();
        // Kept alive, each says something a second, so neither times out.
        let mut ticks = Vec::new();
        for second in 1..=REPORT_INTERVAL.as_secs() + 1 {
            let now = start + Duration::from_secs(second);
            for port in [1, 2] {
                sessions.receive(client(port), Packet::Ping { id: 0 }, now);
            }
            sessions.tick(now);
            let reports = sessions.take_reports().into_iter();
            ticks.extend(reports.filter(|report| matches!(report.event, Event::Ticks(_))));
        }
        assert_eq!(ticks.len(), 1, "{ticks:?}");
        let rate_limited = ticks.first().and_then(|report| match report {
            Report {
                game: None,
                event: Event::Ticks(ticks),
            } => Some(ticks.rate_limited),
            _ => None,
        });
        assert_eq!(rate_limited, Some(3), "the server's, and of no one game");
    }
}
