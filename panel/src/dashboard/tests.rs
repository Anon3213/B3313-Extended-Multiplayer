use super::{
    Dashboard, HISTORY_POINTS, Kind, LOG_CAPACITY, LogColumn, PlayerColumn, PlayerRow, Seat,
    charts_hint,
};
use crate::sort::Sort;
use b3313_protocol::metrics::{LinkReport, Losses, Timings, Traffic};
use b3313_protocol::{HitKind, PlayerId, Role};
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

/// Time since the panel opened is not the clock's: it stops while the PC sleeps, and the
/// clock moves for daylight saving. An entry shows the clock's time when it was logged.
#[test]
fn times_of_day_are_the_clock_s_when_logged() {
    let opened = Instant::now();
    let mut dashboard = Dashboard::new(opened);
    let before = crate::system::local_time_of_day();
    // Ten hours on by the panel's own count, as after a long sleep.
    let later = opened + Duration::from_hours(10);
    dashboard.note(Kind::Session, "after waking".to_owned(), later);
    let after = crate::system::local_time_of_day();
    let time = dashboard.log().back().map(|entry| entry.of_day);
    // Between the clock's readings, unless midnight came between them.
    let within = time.is_some_and(|time| {
        if before <= after {
            (before..=after).contains(&time)
        } else {
            time >= before || time <= after
        }
    });
    assert!(within, "{time:?} is not between {before:?} and {after:?}");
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
