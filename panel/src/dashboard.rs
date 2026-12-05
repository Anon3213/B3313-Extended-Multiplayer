//! What the panel knows of a running session, built from the events its server reports.

use crate::sort::{Column, Sort, SortOrder};
use b3313_protocol::metrics::{LinkReport, REPORT_INTERVAL};
use b3313_protocol::{PlayerId, Role};
use b3313_server::movement::MovementReport;
use b3313_server::{Event, Report, TickReport};
use std::cmp::Ordering;
use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

/// Entries the log keeps; older ones are dropped. The routine reports, two a player and one for
/// the server every ten seconds, would fill it in about 25 minutes of a full session, so they
/// are kept to `REPORTS_MOST` of it, and the joins, flags and problems among them stay longer.
pub const LOG_CAPACITY: usize = 5000;
/// The most routine reports a full log keeps before it drops the oldest of them rather than the
/// oldest entry. Dropped `REPORTS_DROPPED` at a time, they stay at least ten minutes of a full
/// session's.
const REPORTS_MOST: usize = LOG_CAPACITY / 2;
/// Reports dropped together once they are over that: one pass over the log for many of them, as
/// one for each would go over all of it at every report.
const REPORTS_DROPPED: usize = LOG_CAPACITY / 10;

/// What kind of thing a log entry tells, for filtering and color: the server's own, which
/// `b3313-server` tags its lines with too.
pub use b3313_server::Kind;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    /// Since the panel opened.
    pub at: Duration,
    pub kind: Kind,
    pub text: String,
    /// `text` in lower case, made once, as the log's search and sort compare it on every frame.
    pub folded: String,
    /// The players it is about: none for the panel's own entries, two for a hit.
    pub players: Vec<Seat>,
}

/// One player of a server, which has a session for each version of the game: the game, as
/// `b3313_protocol::game` numbers them, and their number in its session. Two players of two
/// sessions may have the same number, so a number alone names nobody here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Seat {
    pub game: u8,
    pub player: PlayerId,
}

impl Seat {
    /// The word of the game's session, as the server's log and its commands have it.
    #[must_use]
    pub const fn game_word(self) -> &'static str {
        b3313_protocol::game::word(self.game)
    }

    /// A name for an element of the page that is this player's alone.
    #[must_use]
    pub fn element(self, what: &str) -> String {
        format!("{what}-{}-{}", self.game, self.player.get())
    }
}

/// Points kept for each chart: half an hour of the server's reports, which come every
/// `REPORT_INTERVAL`.
pub const HISTORY_POINTS: usize = 180;

/// What the charts tell the user of themselves: how far back they go, and how often a point.
#[must_use]
pub fn charts_hint() -> String {
    let span = REPORT_INTERVAL.saturating_mul(u32::try_from(HISTORY_POINTS).unwrap_or(u32::MAX));
    format!(
        "Charts show up to the last {} minutes, a point every {} seconds; each runs from zero \
         to the value at its top right.",
        span.as_secs() / 60,
        REPORT_INTERVAL.as_secs()
    )
}

/// One measurement's recent values, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Series(VecDeque<f64>);

impl Series {
    pub fn push(&mut self, value: f64) {
        if self.0.len() == HISTORY_POINTS {
            self.0.pop_front();
        }
        self.0.push_back(value);
    }

    #[must_use]
    pub fn values(&self) -> &VecDeque<f64> {
        &self.0
    }
}

/// The session's measurements over time, one point per tick report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionTrends {
    pub players: Series,
    /// Mean tick time, in milliseconds.
    pub tick_ms: Series,
    /// Bytes per second to all players.
    pub traffic_out: Series,
    /// Bytes per second from all players.
    pub traffic_in: Series,
    pub rate_limited: Series,
}

/// One player's link over time, one point per link report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerTrends {
    pub loss_percent: Series,
    /// The longest wait between updates, in milliseconds.
    pub gap_ms: Series,
    /// Bytes per second from the player.
    pub traffic_in: Series,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerRow {
    /// The game of the session they are in.
    pub game: u8,
    /// Their number in that session.
    pub id: PlayerId,
    /// The name they are listed under, once their bridge has said or the server has made one up.
    pub name: Option<String>,
    pub role: Role,
    pub address: SocketAddr,
    pub joined: Instant,
    /// When they joined, counted as log times are, to find their entries.
    pub joined_at: Duration,
    /// The latest of the reports the server makes every few seconds.
    pub link: Option<LinkReport>,
    pub movement: Option<MovementReport>,
    /// Times the server flagged this player since they joined.
    pub flags: u32,
    pub trends: PlayerTrends,
}

impl PlayerRow {
    /// Someone who joined just now from `address`, with nothing reported of them yet.
    fn joined(seat: Seat, address: SocketAddr, now: Instant, joined_at: Duration) -> Self {
        Self {
            game: seat.game,
            id: seat.player,
            name: None,
            role: Role::Player,
            address,
            joined: now,
            joined_at,
            link: None,
            movement: None,
            flags: 0,
            trends: PlayerTrends::default(),
        }
    }

    #[must_use]
    pub const fn seat(&self) -> Seat {
        Seat {
            game: self.game,
            player: self.id,
        }
    }
}

#[derive(Debug)]
pub struct Dashboard {
    opened: Instant,
    /// The local time of day when the panel opened; entries' times of day count from it.
    /// A clock change while the panel is open, as for daylight saving, is not followed.
    opened_time_of_day: Duration,
    players: BTreeMap<Seat, PlayerRow>,
    /// The sessions that have a world, by their game, each with whoever's game it came from:
    /// a session keeps its world after that player has left, and their number is then
    /// nobody's.
    worlds: BTreeMap<u8, Option<PlayerId>>,
    ticks: Option<TickReport>,
    trends: SessionTrends,
    log: VecDeque<LogEntry>,
    /// How many entries of each kind the log holds, in `Kind::ALL`'s order.
    kind_counts: [usize; Kind::ALL.len()],
    /// Another number whenever the log changes, so that what was worked out of it, as which
    /// entries a page shows, can be kept until it does.
    log_generation: u64,
}

/// The Players table's columns, by which it can be sorted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerColumn {
    Player,
    Address,
    Connected,
    Gap,
    Loss,
    Traffic,
    Flags,
}

impl Column for PlayerColumn {
    const ALL: &'static [Self] = &[
        Self::Player,
        Self::Address,
        Self::Connected,
        Self::Gap,
        Self::Loss,
        Self::Traffic,
        Self::Flags,
    ];

    /// Names and addresses in order; measures with the most first, so the longest connected,
    /// the worst links, the busiest and the most flagged come to the top.
    fn first_order(self) -> SortOrder {
        match self {
            Self::Player | Self::Address => SortOrder::Ascending,
            Self::Connected | Self::Gap | Self::Loss | Self::Traffic | Self::Flags => {
                SortOrder::Descending
            }
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Player => "player",
            Self::Address => "address",
            Self::Connected => "connected",
            Self::Gap => "gap",
            Self::Loss => "loss",
            Self::Traffic => "traffic",
            Self::Flags => "flags",
        }
    }
}

/// The log's columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogColumn {
    Time,
    Kind,
    Entry,
}

impl Column for LogColumn {
    const ALL: &'static [Self] = &[Self::Time, Self::Kind, Self::Entry];

    /// Oldest first, as a log reads, newest at the bottom; kinds in their order; text A to Z.
    fn first_order(self) -> SortOrder {
        SortOrder::Ascending
    }

    fn key(self) -> &'static str {
        match self {
            Self::Time => "time",
            Self::Kind => "kind",
            Self::Entry => "entry",
        }
    }
}

/// How two rows compare in `column`, before the sort's order is applied. Measurements a
/// player has not reported yet come below any value.
fn compare_players(column: PlayerColumn, a: &PlayerRow, b: &PlayerRow) -> Ordering {
    let link = |row: &PlayerRow| row.link;
    match column {
        PlayerColumn::Player => a.seat().cmp(&b.seat()),
        PlayerColumn::Address => a.address.cmp(&b.address),
        // How long they have been connected: the earlier joined, the longer.
        PlayerColumn::Connected => b.joined.cmp(&a.joined),
        PlayerColumn::Gap => {
            let gap = |row: &PlayerRow| {
                link(row)
                    .filter(|link| link.gaps.count > 0)
                    .map(|link| link.gaps.max)
            };
            gap(a).cmp(&gap(b))
        }
        PlayerColumn::Loss => {
            let loss = |row: &PlayerRow| link(row).map(|link| link.losses.rate());
            compare_measures(loss(a), loss(b))
        }
        // By what comes in, the first of the column's two numbers.
        PlayerColumn::Traffic => {
            let received = |row: &PlayerRow| link(row).map(|link| link.byte_rates().1);
            compare_measures(received(a), received(b))
        }
        PlayerColumn::Flags => a.flags.cmp(&b.flags),
    }
}

/// Measured values in order, with an unmeasured one below them all.
fn compare_measures(a: Option<f64>, b: Option<f64>) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => a.total_cmp(&b),
        (a, b) => a.is_some().cmp(&b.is_some()),
    }
}

/// An event as a crash report's activity keeps it: as the log words it, but without a player's
/// name or what was said in the chat, which a report meant for sharing leaves out.
fn for_crash_report(event: &Event) -> String {
    match event {
        Event::Named(player, _) => format!("Player {} took a name", player.get()),
        Event::Chat { text, .. } => crate::crash::chat_note(text.as_str()),
        // Why a command failed often names the player it was about.
        Event::CommandFailed(why) => format!("A command failed ({} characters)", why.len()),
        other => other.to_string(),
    }
}

/// The players an event is about.
fn players_in(event: &Event) -> Vec<PlayerId> {
    match event {
        Event::Joined(id, _)
        | Event::Left(id)
        | Event::TimedOut(id)
        | Event::WorldSet(id)
        | Event::Link(id, _)
        | Event::Kicked(id)
        | Event::Banned(id, _)
        | Event::Movement(id, _)
        | Event::Flagged(id, _)
        | Event::ProgressAdded(id, _)
        | Event::ProgressRefused(id, _)
        | Event::CoinsRefused(id)
        | Event::Named(id, _)
        | Event::RoleChanged(id, _)
        | Event::HostPasswordWrong(id)
        | Event::HostRefused(id, _)
        | Event::StarRefused(id) => vec![*id],
        // The server owner's own lines are about nobody.
        Event::Chat { from, .. } => from.iter().copied().collect(),
        Event::Hit {
            attacker, target, ..
        }
        | Event::HitRejected {
            attacker, target, ..
        } => vec![*attacker, *target],
        // The host who changed a rule; the server's owner is nobody's number.
        Event::RulesChanged { by, .. } => by.iter().copied().collect(),
        Event::Ticks(_)
        | Event::AddressBanned(_)
        | Event::Unbanned(_)
        | Event::Players(_)
        | Event::Status(_)
        | Event::Bans(_)
        | Event::CommandFailed(_)
        // A game's lines, and the timer's, name players by name, as the chat does.
        | Event::Game(_)
        | Event::Timer(_)
        // Whoever was refused for their game, or the save it plays, never became a player.
        | Event::WrongGame { .. }
        | Event::SaveNotPlayed { .. }
        | Event::Ended
        | Event::ProgressKept(_)
        | Event::ProgressNotKept(_)
        | Event::StarsNotKept(_)
        | Event::ProgressReset => Vec::new(),
    }
}

impl Dashboard {
    #[must_use]
    pub fn new(now: Instant) -> Self {
        Self {
            opened: now,
            opened_time_of_day: Duration::ZERO,
            players: BTreeMap::new(),
            worlds: BTreeMap::new(),
            ticks: None,
            trends: SessionTrends::default(),
            log: VecDeque::new(),
            kind_counts: [0; Kind::ALL.len()],
            log_generation: 0,
        }
    }

    /// Counts entries' times of day from `opened`, the local time of day at `new`'s `now`.
    #[must_use]
    pub fn with_time_of_day(mut self, opened: Duration) -> Self {
        self.opened_time_of_day = opened;
        self
    }

    /// When an entry happened, as time since midnight.
    #[must_use]
    pub fn time_of_day(&self, entry: &LogEntry) -> Duration {
        crate::system::wrap_to_day(self.opened_time_of_day + entry.at)
    }

    /// Takes in an event of the one session a test is about.
    #[cfg(test)]
    pub fn apply(&mut self, event: &Event, now: Instant) {
        self.report(&Report::of_game(0, event.clone()), now);
    }

    /// Takes in something the server reported: of one of its sessions, or of itself.
    pub fn report(&mut self, report: &Report, now: Instant) {
        let event = &report.event;
        // What names a player is always of a session; the game of none is never looked at.
        let game = report.game.unwrap_or_default();
        let seat = |player: &PlayerId| Seat {
            game,
            player: *player,
        };
        match event {
            Event::Joined(id, address) => {
                let row = PlayerRow::joined(seat(id), *address, now, self.since_opened(now));
                self.players.insert(seat(id), row);
            }
            Event::Left(id) | Event::TimedOut(id) | Event::Kicked(id) => {
                self.players.remove(&seat(id));
                // Whoever has the number next is not the one the world came from.
                if let Some(from) = self.worlds.get_mut(&game)
                    && *from == Some(*id)
                {
                    *from = None;
                }
            }
            Event::WorldSet(id) => {
                self.worlds.insert(game, Some(*id));
            }
            // Of one game's session: everyone in it is out, and it begins afresh. Of the
            // whole server, `server_stopped` follows.
            Event::Ended => {
                if report.game.is_some() {
                    self.players.retain(|seat, _| seat.game != game);
                    self.worlds.remove(&game);
                }
            }
            Event::Link(id, report) => {
                if let Some(row) = self.players.get_mut(&seat(id)) {
                    row.link = Some(**report);
                    let trends = &mut row.trends;
                    trends.loss_percent.push(report.losses.rate() * 100.0);
                    trends.gap_ms.push(report.gaps.max.as_secs_f64() * 1000.0);
                    trends.traffic_in.push(report.byte_rates().1);
                }
            }
            Event::Movement(id, report) => {
                if let Some(row) = self.players.get_mut(&seat(id)) {
                    row.movement = Some(*report);
                }
            }
            Event::Flagged(id, _)
            | Event::CoinsRefused(id)
            | Event::ProgressRefused(id, _)
            | Event::HostPasswordWrong(id)
            | Event::HostRefused(id, _)
            | Event::StarRefused(id) => {
                if let Some(row) = self.players.get_mut(&seat(id)) {
                    row.flags += 1;
                }
            }
            Event::Named(id, name) => {
                if let Some(row) = self.players.get_mut(&seat(id)) {
                    row.name = Some(name.as_str().to_owned());
                }
            }
            Event::RoleChanged(id, role) => {
                if let Some(row) = self.players.get_mut(&seat(id)) {
                    row.role = *role;
                }
            }
            Event::Ticks(report) => {
                self.ticks = Some(*report);
                self.sample_trends(report);
            }
            // `list`'s answer, which is the truth of who is in: of one session's players, or,
            // said of the whole server, that nobody is playing at all.
            Event::Players(present) => {
                let listed = |row: &PlayerRow| present.iter().any(|one| one.player == row.id);
                self.players.retain(|seat, row| match report.game {
                    Some(game) => seat.game != game || listed(row),
                    None => false,
                });
            }
            Event::Hit { .. }
            | Event::HitRejected { .. }
            | Event::Banned(..)
            | Event::AddressBanned(_)
            | Event::Unbanned(_)
            | Event::CommandFailed(_)
            | Event::ProgressAdded(..)
            | Event::Chat { .. }
            | Event::Status(_)
            | Event::Bans(_)
            | Event::WrongGame { .. }
            | Event::SaveNotPlayed { .. }
            | Event::ProgressKept(_)
            | Event::ProgressNotKept(_)
            | Event::StarsNotKept(_)
            | Event::ProgressReset
            | Event::RulesChanged { .. }
            | Event::Game(_)
            | Event::Timer(_) => {}
        }
        let kind = Kind::of(event);
        // What led to a crash, but not the routine reports, which would push it out.
        if kind != Kind::Report {
            crate::crash::note(kind.key(), &for_crash_report(event));
        }
        let players = players_in(event).iter().map(seat).collect();
        self.record(kind, report.to_string(), players, now);
    }

    /// Adds the panel's own entry to the log.
    pub fn note(&mut self, kind: Kind, text: String, now: Instant) {
        crate::crash::note(kind.key(), &text);
        self.record(kind, text, Vec::new(), now);
    }

    fn record(&mut self, kind: Kind, text: String, players: Vec<Seat>, now: Instant) {
        if self.log.len() >= LOG_CAPACITY {
            self.make_room();
        }
        let at = self.since_opened(now);
        self.count_kind(kind, true);
        self.log_changed();
        self.log.push_back(LogEntry {
            at,
            kind,
            folded: text.to_lowercase(),
            text,
            players,
        });
    }

    /// Drops from the full log the oldest reports, if they are over their share of it, or else
    /// its oldest entry. The caller notes that the log changed.
    fn make_room(&mut self) {
        if self.kind_count(Kind::Report) <= REPORTS_MOST {
            if let Some(dropped) = self.log.pop_front() {
                self.count_kind(dropped.kind, false);
            }
            return;
        }
        let mut left_to_drop = REPORTS_DROPPED;
        self.log.retain(|entry| {
            let dropped = left_to_drop > 0 && entry.kind == Kind::Report;
            left_to_drop -= usize::from(dropped);
            !dropped
        });
        if let Some(count) = self.kind_counts.get_mut(Kind::Report.index()) {
            *count = count.saturating_sub(REPORTS_DROPPED - left_to_drop);
        }
    }

    /// Notes that the log is no longer what it was: every change to it comes through here.
    const fn log_changed(&mut self) {
        self.log_generation = self.log_generation.wrapping_add(1);
    }

    /// A number that is another one after every change to the log: an entry added, which at
    /// the log's capacity also moves every entry one place, or the log cleared or put back.
    #[must_use]
    pub const fn log_generation(&self) -> u64 {
        self.log_generation
    }

    /// Keeps the count of each kind in step with the log, so the filters need not count it.
    fn count_kind(&mut self, kind: Kind, added: bool) {
        if let Some(count) = self.kind_counts.get_mut(kind.index()) {
            *count = if added {
                count.saturating_add(1)
            } else {
                count.saturating_sub(1)
            };
        }
    }

    /// Counts each kind afresh, after the log changed wholesale.
    fn recount_kinds(&mut self) {
        let mut counts = [0; Kind::ALL.len()];
        for entry in &self.log {
            if let Some(count) = counts.get_mut(entry.kind.index()) {
                *count += 1;
            }
        }
        self.kind_counts = counts;
    }

    /// Entries of `kind` in the log.
    #[must_use]
    pub fn kind_count(&self, kind: Kind) -> usize {
        self.kind_counts.get(kind.index()).copied().unwrap_or(0)
    }

    fn since_opened(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.opened)
    }

    /// One point on each session chart, as each tick report comes.
    fn sample_trends(&mut self, report: &TickReport) {
        // Counts past u32::MAX are beyond any session, so a chart may stop at it.
        let count = |count: u64| u32::try_from(count).map_or(f64::from(u32::MAX), f64::from);
        let players = count(u64::try_from(self.players.len()).unwrap_or(u64::MAX));
        let tick_ms = report
            .took
            .mean()
            .map_or(0.0, |mean| mean.as_secs_f64() * 1000.0);
        let (sent, received) = self.traffic();
        self.trends.players.push(players);
        self.trends.tick_ms.push(tick_ms);
        self.trends.traffic_out.push(sent);
        self.trends.traffic_in.push(received);
        self.trends.rate_limited.push(count(report.rate_limited));
    }

    /// Forgets the session, its charts included; the log stays.
    pub fn server_stopped(&mut self) {
        self.players.clear();
        self.worlds.clear();
        self.ticks = None;
        self.trends = SessionTrends::default();
    }

    #[must_use]
    pub fn trends(&self) -> &SessionTrends {
        &self.trends
    }

    #[must_use]
    pub fn player(&self, seat: Seat) -> Option<&PlayerRow> {
        self.players.get(&seat)
    }

    /// Entries about the player at `seat` since `since`, each with its place in the log, so a
    /// player number used again by someone later does not mix them up with whoever had it
    /// before.
    pub fn player_log(
        &self,
        seat: Seat,
        since: Duration,
    ) -> impl DoubleEndedIterator<Item = (usize, &LogEntry)> {
        self.log
            .iter()
            .enumerate()
            .filter(move |(_, entry)| entry.at >= since && entry.players.contains(&seat))
    }

    /// The games whose sessions have players, in the order of their numbers.
    #[must_use]
    pub fn games_playing(&self) -> Vec<u8> {
        let mut games: Vec<u8> = self.players.keys().map(|seat| seat.game).collect();
        games.dedup();
        games
    }

    pub fn players(&self) -> impl Iterator<Item = &PlayerRow> {
        self.players.values()
    }

    /// The players as the table shows them; ties stay in player order.
    #[must_use]
    pub fn sorted_players(&self, sort: Sort<PlayerColumn>) -> Vec<&PlayerRow> {
        let mut rows: Vec<&PlayerRow> = self.players.values().collect();
        rows.sort_by(|a, b| {
            sort.order
                .apply(compare_players(sort.column, a, b))
                .then_with(|| a.seat().cmp(&b.seat()))
        });
        rows
    }

    /// Puts log entries, given by their place in the log, in the order the log shows them;
    /// ties stay in the order they happened.
    pub fn sort_log(&self, entries: &mut [usize], sort: Sort<LogColumn>) {
        let log = &self.log;
        entries.sort_by(|&a, &b| {
            let ordering = match (log.get(a), log.get(b)) {
                (Some(first), Some(second)) => match sort.column {
                    LogColumn::Time => a.cmp(&b),
                    LogColumn::Kind => first.kind.cmp(&second.kind),
                    LogColumn::Entry => first.folded.cmp(&second.folded),
                },
                _ => Ordering::Equal,
            };
            sort.order.apply(ordering).then_with(|| a.cmp(&b))
        });
    }

    /// Takes the whole log away, to give back with `restore_log` if the user undoes clearing it.
    pub fn take_log(&mut self) -> VecDeque<LogEntry> {
        self.kind_counts = [0; Kind::ALL.len()];
        self.log_changed();
        std::mem::take(&mut self.log)
    }

    /// Puts back a log `take_log` took, before anything logged since, keeping the newest
    /// entries if together they are more than the log holds.
    pub fn restore_log(&mut self, mut earlier: VecDeque<LogEntry>) {
        earlier.append(&mut self.log);
        let excess = earlier.len().saturating_sub(LOG_CAPACITY);
        earlier.drain(..excess);
        self.log = earlier;
        self.recount_kinds();
        self.log_changed();
    }

    #[must_use]
    pub fn player_count(&self) -> usize {
        self.players.len()
    }

    /// Whose game the world of `game`'s session came from, if they are still playing.
    #[must_use]
    pub fn world_from(&self, game: u8) -> Option<Seat> {
        let player = (*self.worlds.get(&game)?)?;
        let seat = Seat { game, player };
        self.players.contains_key(&seat).then_some(seat)
    }

    /// Whether `game`'s session has a world, whoever it came from.
    #[must_use]
    pub fn has_world(&self, game: u8) -> bool {
        self.worlds.contains_key(&game)
    }

    #[must_use]
    pub fn ticks(&self) -> Option<&TickReport> {
        self.ticks.as_ref()
    }

    #[must_use]
    pub fn log(&self) -> &VecDeque<LogEntry> {
        &self.log
    }

    /// Bytes per second the server sends to and receives from all players, by their latest
    /// reports.
    #[must_use]
    pub fn traffic(&self) -> (f64, f64) {
        self.players
            .values()
            .filter_map(|row| row.link.as_ref())
            .map(LinkReport::byte_rates)
            .fold((0.0, 0.0), |(sent, received), (s, r)| {
                (sent + s, received + r)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Dashboard, HISTORY_POINTS, Kind, LOG_CAPACITY, LogColumn, PlayerColumn, PlayerRow, Seat,
        charts_hint, for_crash_report,
    };
    use crate::sort::Sort;
    use b3313_protocol::metrics::{LinkReport, Losses, Timings, Traffic};
    use b3313_protocol::{HitKind, Message, Name, PlayerId, Role};
    use b3313_server::movement::Verdict;
    use b3313_server::{Event, Report, TickReport};
    use std::net::{Ipv4Addr, SocketAddr};
    use std::time::{Duration, Instant};

    fn id(value: u8) -> PlayerId {
        PlayerId::new(value).unwrap_or_else(|| unreachable!())
    }

    /// The player numbered `value` of the one session `Dashboard::apply`'s events are of.
    fn seat(value: u8) -> Seat {
        Seat {
            game: 0,
            player: id(value),
        }
    }

    /// The player numbered `player` of the session of `game`, as the table has them.
    fn in_game(game: u8, player: u8) -> Seat {
        Seat {
            game,
            player: id(player),
        }
    }

    #[test]
    fn players_of_two_sessions_with_one_number_are_two_players() {
        let now = Instant::now();
        let mut dashboard = Dashboard::new(now);
        let of = |game: u8, event: Event| Report::of_game(game, event);
        dashboard.report(&of(1, Event::Joined(id(0), address(9001))), now);
        dashboard.report(&of(2, Event::Joined(id(0), address(9002))), now);
        dashboard.report(&of(2, Event::Joined(id(1), address(9003))), now);
        dashboard.report(&of(1, Event::RoleChanged(id(0), Role::Host)), now);
        dashboard.report(&of(2, Event::WorldSet(id(0))), now);

        let seats: Vec<Seat> = dashboard.players().map(PlayerRow::seat).collect();
        assert_eq!(seats, [in_game(1, 0), in_game(2, 0), in_game(2, 1)]);
        assert_eq!(dashboard.games_playing(), [1, 2]);
        // What is said of one's number 0 is not the other's.
        let role = |seat| dashboard.player(seat).map(|row| row.role);
        assert_eq!(role(in_game(1, 0)), Some(Role::Host));
        assert_eq!(role(in_game(2, 0)), Some(Role::Player));
        assert_eq!(dashboard.world_from(2), Some(in_game(2, 0)));
        assert_eq!(dashboard.world_from(1), None);
        // Nor in the log: each line names its session, and is found by its own player.
        let about = |seat| dashboard.player_log(seat, Duration::ZERO).count();
        assert_eq!((about(in_game(1, 0)), about(in_game(2, 0))), (2, 2));
        let first = dashboard.log().front().map(|entry| entry.text.as_str());
        assert!(
            first.is_some_and(|text| text.starts_with("a2ae: ")),
            "{first:?}"
        );
    }

    #[test]
    fn a_session_that_ends_takes_its_players_and_leaves_the_others() {
        let now = Instant::now();
        let mut dashboard = Dashboard::new(now);
        for game in [1, 2] {
            let joined = Event::Joined(id(0), address(9000));
            dashboard.report(&Report::of_game(game, joined), now);
            dashboard.report(&Report::of_game(game, Event::WorldSet(id(0))), now);
        }
        dashboard.report(&Report::of_game(2, Event::Ended), now);
        assert_eq!(dashboard.games_playing(), [1]);
        assert!(dashboard.has_world(1) && !dashboard.has_world(2));

        // `list`'s answer for one session corrects that session's players alone, and that
        // nobody at all is playing empties the table.
        dashboard.report(
            &Report::of_game(2, Event::Joined(id(3), address(9003))),
            now,
        );
        dashboard.report(&Report::of_game(2, Event::Players(Vec::new())), now);
        assert_eq!(dashboard.games_playing(), [1]);
        dashboard.report(&Report::of_server(Event::Players(Vec::new())), now);
        assert_eq!(dashboard.player_count(), 0);
    }

    fn address(port: u16) -> SocketAddr {
        (Ipv4Addr::LOCALHOST, port).into()
    }

    #[test]
    fn the_charts_say_how_far_back_they_go() {
        assert!(
            charts_hint()
                .starts_with("Charts show up to the last 30 minutes, a point every 10 seconds;"),
            "{}",
            charts_hint()
        );
    }

    #[test]
    fn a_crash_report_keeps_events_without_names_or_what_was_said() {
        let (Some(name), Some(text)) = (Name::new("Weegee"), Message::new("meet at the castle"))
        else {
            unreachable!("the test's name and message are clean");
        };
        let named = for_crash_report(&Event::Named(id(3), name));
        assert!(named.contains("Player 3"), "{named}");
        assert!(!named.contains("Weegee"), "{named}");
        let said = for_crash_report(&Event::Chat {
            from: Some(id(3)),
            name: "Weegee".to_owned(),
            text,
        });
        // How long it was stays: a crash in drawing a line can turn on that.
        assert!(said.contains("18 characters"), "{said}");
        assert!(
            !said.contains("Weegee") && !said.contains("castle"),
            "{said}"
        );
        // Everything else is kept as the log words it.
        let left = Event::Left(id(3));
        assert_eq!(for_crash_report(&left), left.to_string());
    }

    fn ids(dashboard: &Dashboard) -> Vec<u8> {
        dashboard.players().map(|row| row.id.get()).collect()
    }

    #[test]
    fn players_are_listed_from_joining_until_they_go() {
        let now = Instant::now();
        let mut dashboard = Dashboard::new(now);
        for player in 0..4 {
            dashboard.apply(&Event::Joined(id(player), address(9000)), now);
        }
        dashboard.apply(&Event::Left(id(0)), now);
        dashboard.apply(&Event::TimedOut(id(1)), now);
        dashboard.apply(&Event::Kicked(id(3)), now);
        assert_eq!(ids(&dashboard), [2]);
        dashboard.server_stopped();
        assert_eq!(dashboard.player_count(), 0);
        assert_eq!(dashboard.log().len(), 7, "the log outlives the session");
    }

    #[test]
    fn reports_and_flags_attach_to_their_player() {
        let now = Instant::now();
        let mut dashboard = Dashboard::new(now);
        dashboard.apply(&Event::Joined(id(5), address(9005)), now);
        let report = LinkReport {
            elapsed: Duration::from_secs(2),
            sent: Traffic::default(),
            received: Traffic::default(),
            losses: Losses::default(),
            round_trips: Timings::default(),
            gaps: Timings::default(),
        };
        dashboard.apply(&Event::Link(id(5), Box::new(report)), now);
        let unusual = Verdict::Unusual { speed: 9999.0 };
        dashboard.apply(&Event::Flagged(id(5), unusual), now);
        dashboard.apply(&Event::CoinsRefused(id(5)), now);
        // Reports on someone who has gone are not kept.
        dashboard.apply(&Event::Flagged(id(6), unusual), now);

        let row = dashboard.players().next();
        assert_eq!(
            row.map(|row| (row.flags, row.link)),
            Some((2, Some(report)))
        );
        let kinds: Vec<Kind> = dashboard.log().iter().map(|entry| entry.kind).collect();
        let expected = [
            Kind::Session,
            Kind::Report,
            Kind::Flag,
            Kind::Flag,
            Kind::Flag,
        ];
        assert_eq!(kinds, expected);
    }

    #[test]
    fn reports_add_points_to_the_charts_until_the_server_stops() {
        let now = Instant::now();
        let mut dashboard = Dashboard::new(now);
        dashboard.apply(&Event::Joined(id(1), address(9001)), now);
        let link = LinkReport {
            elapsed: Duration::from_secs(10),
            sent: Traffic::default(),
            received: Traffic::default(),
            losses: Losses::default(),
            round_trips: Timings::default(),
            gaps: Timings::default(),
        };
        dashboard.apply(&Event::Link(id(1), Box::new(link)), now);
        let ticks = TickReport {
            took: Timings::default(),
            late: Timings::default(),
            rate_limited: 3,
        };
        for _ in 0..=HISTORY_POINTS {
            dashboard.apply(&Event::Ticks(ticks), now);
        }
        let trends = dashboard.trends();
        assert_eq!(trends.players.values().len(), HISTORY_POINTS);
        assert_eq!(trends.players.values().back(), Some(&1.0));
        assert_eq!(trends.rate_limited.values().back(), Some(&3.0));
        let row = dashboard.player(seat(1));
        assert_eq!(
            row.map(|row| row.trends.loss_percent.values().len()),
            Some(1)
        );
        dashboard.server_stopped();
        assert!(dashboard.trends().players.values().is_empty());
    }

    #[test]
    fn a_players_log_is_theirs_alone_since_they_joined() {
        let opened = Instant::now();
        let mut dashboard = Dashboard::new(opened);
        let later = opened + Duration::from_secs(60);
        // Someone else had number 2 first.
        dashboard.apply(&Event::Joined(id(2), address(9002)), opened);
        dashboard.apply(&Event::Left(id(2)), opened);
        dashboard.apply(&Event::Joined(id(2), address(9003)), later);
        dashboard.apply(&Event::Joined(id(4), address(9004)), later);
        let hit = Event::Hit {
            attacker: id(4),
            target: id(2),
            kind: HitKind::Punch,
        };
        dashboard.apply(&hit, later);
        dashboard.note(Kind::Problem, "not about anyone".to_owned(), later);
        let since = dashboard
            .player(seat(2))
            .map_or(Duration::ZERO, |row| row.joined_at);
        // The second joining of number 2 and the hit, by their places in the log.
        let places: Vec<usize> = dashboard
            .player_log(seat(2), since)
            .map(|(place, _)| place)
            .collect();
        assert_eq!(places, [2, 4]);
    }

    #[test]
    fn the_world_owner_counts_only_while_present() {
        let now = Instant::now();
        let mut dashboard = Dashboard::new(now);
        dashboard.apply(&Event::Joined(id(0), address(9000)), now);
        dashboard.apply(&Event::WorldSet(id(0)), now);
        assert_eq!(dashboard.world_from(0), Some(seat(0)));
        dashboard.apply(&Event::Left(id(0)), now);
        assert_eq!(dashboard.world_from(0), None);
        assert!(dashboard.has_world(0), "the session keeps it");
    }

    #[test]
    fn the_log_keeps_the_newest_entries_with_their_time() {
        let opened = Instant::now();
        let mut dashboard = Dashboard::new(opened);
        for count in 0..=LOG_CAPACITY {
            dashboard.note(Kind::Session, count.to_string(), opened);
        }
        assert_eq!(dashboard.log().len(), LOG_CAPACITY);
        assert_eq!(dashboard.log().front().map(|e| e.text.as_str()), Some("1"));
        let later = opened + Duration::from_secs(75);
        dashboard.note(Kind::Problem, "late".to_owned(), later);
        assert_eq!(
            dashboard.log().back().map(|e| e.at),
            Some(Duration::from_secs(75))
        );
        assert_eq!(dashboard.kind_count(Kind::Session), LOG_CAPACITY - 1);
        assert_eq!(dashboard.kind_count(Kind::Problem), 1);
        let taken = dashboard.take_log();
        assert!(dashboard.log().is_empty());
        assert_eq!(dashboard.kind_count(Kind::Session), 0);
        // Undoing a clear puts the old entries back before anything since, newest kept.
        dashboard.note(Kind::Session, "after".to_owned(), later);
        dashboard.restore_log(taken);
        assert_eq!(dashboard.log().len(), LOG_CAPACITY);
        assert_eq!(
            dashboard.log().back().map(|e| e.text.as_str()),
            Some("after")
        );
        // The counts follow the restored log.
        let sessions = dashboard
            .log()
            .iter()
            .filter(|e| e.kind == Kind::Session)
            .count();
        assert_eq!(dashboard.kind_count(Kind::Session), sessions);
    }

    #[test]
    fn routine_reports_never_push_the_rest_out_of_the_log() {
        let now = Instant::now();
        let mut dashboard = Dashboard::new(now);
        dashboard.note(Kind::Session, "an early join".to_owned(), now);
        // Hours of a full session's reports.
        for count in 0..LOG_CAPACITY * 4 {
            dashboard.note(Kind::Report, count.to_string(), now);
        }
        let log = dashboard.log();
        assert!(log.len() <= LOG_CAPACITY);
        assert_eq!(log.front().map(|e| e.text.as_str()), Some("an early join"));
        let newest = (LOG_CAPACITY * 4 - 1).to_string();
        assert_eq!(log.back().map(|e| e.text.as_str()), Some(newest.as_str()));
        // Reports are kept too, the newest of them, and counted as they are.
        let reports = log.iter().filter(|e| e.kind == Kind::Report).count();
        assert!(reports >= LOG_CAPACITY / 3, "only {reports} reports kept");
        assert_eq!(dashboard.kind_count(Kind::Report), reports);
        // Other entries, which are not routine, still give way to newer ones once they fill it.
        for count in 0..LOG_CAPACITY {
            dashboard.note(Kind::Problem, count.to_string(), now);
        }
        assert_eq!(dashboard.log().len(), LOG_CAPACITY);
        assert_eq!(dashboard.kind_count(Kind::Session), 0);
        let problems = dashboard.kind_count(Kind::Problem);
        assert_eq!(problems + dashboard.kind_count(Kind::Report), LOG_CAPACITY);
    }

    #[test]
    fn every_change_to_the_log_gives_it_another_generation() {
        let now = Instant::now();
        let mut dashboard = Dashboard::new(now);
        let mut seen = vec![dashboard.log_generation()];
        let mut changed = |dashboard: &Dashboard, what: &str| {
            let generation = dashboard.log_generation();
            assert!(!seen.contains(&generation), "{what} left it as it was");
            seen.push(generation);
        };
        dashboard.note(Kind::Session, "noted".to_owned(), now);
        changed(&dashboard, "a note");
        dashboard.apply(&Event::Joined(id(1), address(9001)), now);
        changed(&dashboard, "an event");
        let taken = dashboard.take_log();
        changed(&dashboard, "clearing");
        dashboard.restore_log(taken);
        changed(&dashboard, "restoring");
        // Looking at it changes nothing, nor does the session's end, which keeps the log.
        let before = dashboard.log_generation();
        let _ = dashboard.log().len();
        dashboard.server_stopped();
        assert_eq!(dashboard.log_generation(), before);
    }

    #[test]
    fn times_of_day_count_from_when_the_panel_opened() {
        let opened = Instant::now();
        let evening = Duration::from_mins(23 * 60 + 59);
        let mut dashboard = Dashboard::new(opened).with_time_of_day(evening);
        dashboard.note(
            Kind::Session,
            "past midnight".to_owned(),
            opened + Duration::from_secs(120),
        );
        let entry = dashboard.log().back().cloned();
        let time = entry.map(|entry| dashboard.time_of_day(&entry));
        assert_eq!(
            time,
            Some(Duration::from_secs(60)),
            "it wraps to the next day"
        );
    }

    fn link_losing(missing: u64) -> LinkReport {
        LinkReport {
            elapsed: Duration::from_secs(10),
            sent: Traffic::default(),
            received: Traffic::default(),
            losses: Losses {
                received: 100 - missing,
                missing,
                late: 0,
            },
            round_trips: Timings::default(),
            gaps: Timings::default(),
        }
    }

    #[test]
    fn players_sort_by_any_column_with_the_unmeasured_last() {
        let start = Instant::now();
        let mut dashboard = Dashboard::new(start);
        for (player, port) in [(0, 9003), (1, 9001), (2, 9002)] {
            let joined = start + Duration::from_secs(u64::from(player));
            dashboard.apply(&Event::Joined(id(player), address(port)), joined);
        }
        dashboard.apply(&Event::Link(id(0), Box::new(link_losing(1))), start);
        dashboard.apply(&Event::Link(id(2), Box::new(link_losing(9))), start);
        let order = |sort: Sort<PlayerColumn>| -> Vec<u8> {
            dashboard
                .sorted_players(sort)
                .iter()
                .map(|row| row.id.get())
                .collect()
        };
        assert_eq!(order(Sort::by(PlayerColumn::Player)), [0, 1, 2]);
        assert_eq!(order(Sort::by(PlayerColumn::Address)), [1, 2, 0]);
        // Worst first; player 1 has no report yet, so comes last.
        assert_eq!(order(Sort::by(PlayerColumn::Loss)), [2, 0, 1]);
        assert_eq!(
            order(Sort::by(PlayerColumn::Loss).select(PlayerColumn::Loss)),
            [1, 0, 2]
        );
        // The first to join has been connected longest.
        assert_eq!(order(Sort::by(PlayerColumn::Connected)), [0, 1, 2]);
    }

    #[test]
    fn the_log_sorts_by_time_kind_or_text() {
        let now = Instant::now();
        let mut dashboard = Dashboard::new(now);
        dashboard.note(Kind::Problem, "b".to_owned(), now);
        dashboard.note(Kind::Session, "C".to_owned(), now);
        dashboard.note(Kind::Session, "a".to_owned(), now);
        let order = |sort: Sort<LogColumn>| {
            let mut entries = vec![0, 1, 2];
            dashboard.sort_log(&mut entries, sort);
            entries
        };
        assert_eq!(order(Sort::by(LogColumn::Time)), [0, 1, 2]);
        assert_eq!(
            order(Sort::by(LogColumn::Time).select(LogColumn::Time)),
            [2, 1, 0]
        );
        // Kinds in their order, ties as they happened.
        assert_eq!(order(Sort::by(LogColumn::Kind)), [1, 2, 0]);
        // Text without regard to case.
        assert_eq!(order(Sort::by(LogColumn::Entry)), [2, 0, 1]);
    }
}
