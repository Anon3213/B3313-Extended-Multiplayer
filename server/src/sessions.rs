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

mod kept;
#[cfg(test)]
mod tests;

use crate::config::Keeping;
use crate::console::{Command, Order};
use crate::event::{Event, Report};
use crate::gate::Door;
use crate::limits::holder_of;
use crate::stars::StarRecord;
use crate::{Config, Session};
use b3313_protocol::game::{self, OTHER};
use b3313_protocol::{Features, Packet, PlayerId, Rule, Setting, Terms};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// A kept save is written at most this often: progress comes a star at a time, and each write
/// waits for the disk between two ticks.
const SAVE_INTERVAL: Duration = Duration::from_secs(5);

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
        None => (game::GAMES.iter().map(|known| known.number))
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

    /// Changes a game setting as the server's owner asked: in `game`'s session, or with none
    /// named in every session, and in those begun from now on until the server stops. Each
    /// session changed says so to its players and reports it.
    pub fn set_game_setting(&mut self, game: Option<u8>, setting: Setting, word: &str) {
        let Some(game) = game else {
            let Some(chosen) = self.config.game_settings.with(setting, word) else {
                return;
            };
            self.config.game_settings = chosen;
            // Every session, not only up to the first that changed.
            let mut changed = false;
            for run in &mut self.running {
                changed |= run.session.set_game_setting(setting, word, None).is_ok();
            }
            if self.running.is_empty() {
                let line = format!("Sessions begun from now on have {} {word}.", setting.word());
                self.reports.push(Report::of_server(Event::Settings(line)));
            } else if !changed {
                let already = format!("Every session has {} {word} already.", setting.word());
                self.reports
                    .push(Report::of_server(Event::CommandFailed(already)));
            }
            return;
        };
        let outcome = match self.session_mut(game) {
            Some(session) => session.set_game_setting(setting, word, None),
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
