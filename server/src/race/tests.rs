//! A race to one star through a session's own interface, at the games' test table
//! (`crate::mode::table`): packets in, ticks, and what goes out and is said.

use super::{NO_STAR_COLLECTED, NO_STAR_UNCOLLECTED, STAR_HEIGHT, STAR_REACH, Start};
use crate::Event;
use crate::mode::table::{Table, at, contains, home, star};
use crate::stars::Pool;
use b3313_protocol::{
    Mode, Packet, PlayerState, Race as Told, Rule, Rules, Sighting, Star, Stream,
};
use std::time::Duration;

/// The star the probe of a running A2AE game found, and one beside it in another area.
const PARAMETERS: u32 = 0x7800_012A;
const STAR_AT: [f32; 3] = [-1200.0, 300.0, 4500.0];
const TEN_ONE: (i16, u8) = (10, 1);
const TEN_TWO: (i16, u8) = (10, 2);

/// The race the player at `port` was last sent, if one.
fn race(table: &Table, port: u16) -> Option<Told> {
    match table.mode(port)? {
        Mode::Race(race) => Some(race),
        Mode::HideAndSeek(_) | Mode::Hunt(_) | Mode::WhereAmI(_) | Mode::Tag(_) => None,
    }
}

/// The stars known, as `/race` and `/race new` choose among them.
fn known(table: &Table, pool: Pool) -> usize {
    table.session.stars().pool(pool).len()
}

/// The stars known collected, and those known seen and never collected.
fn known_of_each(table: &Table) -> (usize, usize) {
    (
        known(table, Pool::Collected),
        known(table, Pool::Uncollected),
    )
}

/// Mario, standing on the star of 10-1 as he takes it.
fn on_the_star() -> PlayerState {
    at(TEN_ONE, [STAR_AT[0] + 40.0, STAR_AT[1] - 100.0, STAR_AT[2]])
}

/// A table whose players collected the star of 10-1 before, and are all back home.
fn table_knowing_a_star(names: &[&str]) -> Table {
    let mut table = Table::new(names);
    table.collect(1, on_the_star(), star(TEN_ONE, PARAMETERS, STAR_AT));
    table.put(1, Some(home(1)));
    table.settle();
    table.heard_by_all();
    table
}

/// `/race` reads a length in minutes and `new`, in either order, at the console too; a
/// length out of its range, given twice, or any other word is refused with why.
#[test]
fn race_takes_a_length_and_new_in_any_order_and_refuses_what_it_does_not_know() {
    let start = |minutes: u64, pool| Start {
        length: Duration::from_secs(minutes * 60),
        pool,
        series: false,
    };
    assert_eq!(Start::parse(""), Ok(start(10, Pool::Collected)));
    assert_eq!(Start::parse("NEW 15M"), Ok(start(15, Pool::Uncollected)));
    assert_eq!(Start::parse("3m new"), Ok(start(3, Pool::Uncollected)));
    let many = Start {
        series: true,
        ..start(5, Pool::Uncollected)
    };
    assert_eq!(Start::parse("many 5m NEW"), Ok(many));
    let console = crate::Command::parse("race 20m");
    assert_eq!(
        console,
        Ok(crate::Command::Race(start(20, Pool::Collected)))
    );
    for (words, why) in [
        ("1m", "2 to 30 minutes"),
        ("31m", "2 to 30 minutes"),
        ("99999999999999999999m", "2 to 30 minutes"),
        ("5m 6m", "one length"),
        ("soon", "not soon"),
        ("30s", "not 30s"),
    ] {
        let said = Start::parse(words).err().unwrap_or_default();
        assert!(said.contains(why), "{words}: {said}");
    }
    // A word as long as a chat line leaves room for the rest of the answer.
    let long = "w".repeat(b3313_protocol::MAX_MESSAGE_LENGTH - "/race ".len());
    let said = Start::parse(&long).err().unwrap_or_default();
    assert!(said.contains("new or many"), "{said}");
    assert!(said.len() <= b3313_protocol::MAX_MESSAGE_LENGTH, "{said}");
}

/// With no star known, `/race` says so and what to do, for either kind; only the host
/// starts one, and not while a game is played.
#[test]
fn a_race_needs_the_host_and_a_star_known_of_the_kind_asked() {
    let mut table = Table::new(&["Mario", "Luigi"]);
    table.say(0, "/race");
    assert!(contains(&table.heard(0), NO_STAR_COLLECTED));
    table.say(0, "/race new");
    assert!(contains(&table.heard(0), NO_STAR_UNCOLLECTED));
    assert_eq!(race(&table, 0), None);

    // A star seen as an area loaded is one nobody has collected.
    table.put(1, Some(at(TEN_TWO, [0.0, 0.0, 0.0])));
    table.settle();
    table.report(1, Sighting::Seen, star(TEN_TWO, 7, [10.0, 0.0, 10.0]));
    assert_eq!(known_of_each(&table), (0, 1));
    table.say(0, "/race");
    assert!(
        contains(&table.heard(0), NO_STAR_COLLECTED),
        "seen is not collected"
    );
    table.say(1, "/race new");
    assert!(contains(
        &table.heard(1),
        "Only the host can start or end a game"
    ));
    table.say(0, "/race new");
    assert!(race(&table, 1).is_some());
    assert!(contains(&table.heard(1), "Race!"));
    table.say(0, "/race new");
    assert!(contains(&table.heard(0), "/endgame ends it first"));
    table.say(0, "/hide");
    assert!(contains(&table.heard(0), "/endgame ends it first"));
}

/// A star is taken only from a player whose game the server has in its area, and one
/// collected only from beside where the bridge says it was: a bridge's word on a star
/// elsewhere counts for nothing, and one collected elsewhere is flagged.
#[test]
fn a_star_is_known_only_from_a_player_the_server_has_there() {
    let mut table = Table::new(&["Mario", "Luigi"]);
    let ten_one = star(TEN_ONE, PARAMETERS, STAR_AT);
    // Luigi is at home: neither sighting of a star of 10-1 is his to report.
    table.report(1, Sighting::Seen, ten_one);
    table.report(1, Sighting::Collected, ten_one);
    assert_eq!(
        known(&table, Pool::Uncollected) + known(&table, Pool::Collected),
        0
    );
    let luigi = b3313_protocol::PlayerId::new(1);
    assert!(luigi.is_some_and(|luigi| table.events.contains(&Event::StarRefused(luigi))));
    // A game at a menu reports nothing that counts either.
    table.put(1, None);
    table.settle();
    table.report(1, Sighting::Collected, ten_one);
    assert_eq!(known(&table, Pool::Collected), 0);
    // In its area but far from it: seen, and not collected.
    table.put(1, Some(at(TEN_ONE, [3000.0, 300.0, 4500.0])));
    table.settle();
    table.report(1, Sighting::Seen, ten_one);
    table.report(1, Sighting::Collected, ten_one);
    assert_eq!(known_of_each(&table), (0, 1));
    // Mario beside it, his game running: collected, a star already had counted alike.
    table.collect(0, on_the_star(), ten_one);
    assert_eq!(known_of_each(&table), (1, 0));
    let answer = table.report(0, Sighting::Collected, ten_one);
    assert!(
        matches!(answer, Some(Packet::Acks(acks)) if acks.iter().any(|ack| ack.stream == Stream::Stars)),
        "every report is acknowledged, taken or not"
    );
}

/// The race's star is told only as hints, at their times, the same to everyone: the level at
/// once, the area at a third, how near the racers are at two thirds and five sixths; where it
/// is exactly, only once the race is over. Warps are off meanwhile and back after.
#[test]
fn hints_come_at_their_times_and_name_no_more_than_they_should() {
    let mut table = table_knowing_a_star(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/race 6m");
    let told = race(&table, 2).unwrap_or_else(|| unreachable!("a race began"));
    assert!((355..=360).contains(&told.seconds_left), "{told:?}");
    let warps_off = Rules::ALLOWED.with(Rule::Warps, false);
    assert_eq!(table.rules.get(&2), Some(&warps_off));
    let first = table.heard(2);
    assert!(
        contains(&first, "Race!") && contains(&first, "level 10"),
        "{first:?}"
    );
    assert!(!contains(&first, "area"), "{first:?}");
    assert_eq!(first, table.heard(1), "everyone is told alike");

    // Just before a third of six minutes, nothing more; at it, the area.
    table.pass(Duration::from_secs(115));
    assert_eq!(table.heard(2), Vec::<String>::new());
    table.pass(Duration::from_secs(5));
    let second = table.heard(2);
    assert!(
        contains(&second, "area 1 of that level (10-1)"),
        "{second:?}"
    );

    // At two thirds, nobody is in its area; at five sixths, Peach is, 1000 units off.
    table.pass(Duration::from_secs(120));
    assert!(contains(&table.heard(2), "nobody is in its area yet"));
    table.put(
        2,
        Some(at(TEN_ONE, [STAR_AT[0] + 1000.0, STAR_AT[1], STAR_AT[2]])),
    );
    table.pass(Duration::from_secs(60));
    let fourth = table.heard(1);
    assert!(
        contains(
            &fourth,
            "1 racer is in its area; the nearest is about 1000 units"
        ),
        "{fourth:?}"
    );

    // No hint named the star's place, nor its parameters; the end does.
    let hints = [first, second, fourth].concat();
    assert!(
        !contains(&hints, "-1200") && !contains(&hints, "7800012"),
        "{hints:?}"
    );
    for line in &hints {
        assert!(line.len() <= b3313_protocol::MAX_MESSAGE_LENGTH, "{line}");
    }
    table.pass(Duration::from_secs(60));
    let end = table.heard(0);
    assert!(
        contains(&end, "Time is up: nobody collected the star."),
        "{end:?}"
    );
    assert!(
        contains(&end, "The star was in 10-1, at -1200, 300, 4500."),
        "{end:?}"
    );
    assert_eq!(race(&table, 0), None);
    assert_eq!(table.rules.get(&0), Some(&Rules::ALLOWED), "warps back");
}

/// A win needs the claimant where the server has them: a claim from too far is refused and
/// the race goes on; the one beside the star wins, and everyone is told who and how long it
/// took. The star still counts as anyone's star collected.
#[test]
fn a_win_needs_the_claimant_beside_the_star_and_ends_the_race() {
    let mut table = table_knowing_a_star(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/race");
    table.pass(Duration::from_secs(60));
    table.heard_by_all();
    let ten_one = star(TEN_ONE, PARAMETERS, STAR_AT);
    // Peach and Mario say they took it, the server having them in the area but out of reach:
    // to the side, and above.
    let too_far = [STAR_AT[0] + STAR_REACH + 50.0, STAR_AT[1], STAR_AT[2]];
    table.collect(2, at(TEN_ONE, too_far), ten_one);
    let above = [STAR_AT[0], STAR_AT[1] + STAR_HEIGHT + 50.0, STAR_AT[2]];
    table.collect(0, at(TEN_ONE, above), ten_one);
    // And from another area, where the claim's own place is no help.
    table.collect(2, at(TEN_TWO, STAR_AT), ten_one);
    assert!(race(&table, 0).is_some(), "the race goes on");
    assert!(!contains(&table.heard(0), "wins"));
    assert!(
        table
            .events
            .iter()
            .any(|event| matches!(event, Event::StarRefused(_)))
    );
    // Another star of the same area is no win.
    table.collect(1, on_the_star(), star(TEN_ONE, PARAMETERS + 1, STAR_AT));
    assert!(race(&table, 0).is_some());
    // Luigi takes it, from where he is.
    table.collect(1, on_the_star(), ten_one);
    let said = table.heard(2);
    assert!(
        contains(&said, "Luigi collected the star in 1:0"),
        "{said:?}"
    );
    assert!(
        contains(&said, "wins the race!") && contains(&said, "10-1"),
        "{said:?}"
    );
    assert_eq!(race(&table, 2), None);
    assert_eq!(table.rules.get(&2), Some(&Rules::ALLOWED));
    assert!(
        table
            .events
            .iter()
            .any(|event| matches!(event, Event::Game(line) if line.contains("wins")))
    );
}

/// The race's star is in an area nobody stands in as it begins, where there is one; with
/// every star's area held, one of them all the same.
#[test]
fn the_star_is_one_whose_area_nobody_stands_in_as_the_race_begins() {
    let mut table = table_knowing_a_star(&["Mario", "Luigi", "Peach"]);
    table.collect(
        1,
        at(TEN_TWO, [40.0, -100.0, 0.0]),
        star(TEN_TWO, 9, [0.0, 0.0, 0.0]),
    );
    // Mario stands in 10-2 as each race begins.
    table.put(0, Some(at(TEN_TWO, [500.0, 0.0, 0.0])));
    table.put(1, Some(home(1)));
    table.settle();
    for _ in 0..8 {
        table.say(0, "/race");
        table.say(0, "/endgame");
        let said = table.heard(1);
        assert!(contains(&said, "Mario ended the race."), "{said:?}");
        assert!(contains(&said, "The star was in 10-1"), "{said:?}");
    }
    // Both areas held, as Peach comes to 10-1: the race still begins, for either.
    table.put(2, Some(at(TEN_ONE, [0.0, 0.0, 0.0])));
    table.settle();
    let mut places = Vec::new();
    // Chosen at random: the same area every time of 24 would be one chance in eight million.
    for _ in 0..24 {
        table.say(0, "/race");
        table.say(0, "/endgame");
        let said = table.heard(1);
        places.push(contains(&said, "The star was in 10-1"));
    }
    assert!(
        places.contains(&true) && places.contains(&false),
        "{places:?}"
    );
}

/// Whoever joins while a race runs races too: told it is on, how long is left, and every
/// hint so far.
#[test]
fn a_joiner_is_told_the_race_and_its_hints_so_far() {
    let mut table = table_knowing_a_star(&["Mario", "Luigi"]);
    table.say(0, "/race 3m");
    table.pass(Duration::from_secs(65));
    table.join(2, "Peach");
    table.settle();
    let told = table.heard(2);
    assert!(
        contains(
            &told,
            "A race is on: the first to collect one star wins, 1:5"
        ),
        "{told:?}"
    );
    assert!(
        contains(&told, "level 10") && contains(&told, "(10-1)"),
        "{told:?}"
    );
    assert!(race(&table, 2).is_some_and(|race| (100..=115).contains(&race.seconds_left)));
    // Told once.
    table.pass(Duration::from_secs(5));
    assert!(!contains(&table.heard(2), "A race is on"));
    // And may win.
    table.collect(2, on_the_star(), star(TEN_ONE, PARAMETERS, STAR_AT));
    assert!(contains(&table.heard(0), "Peach collected the star"));
}

/// The server's owner starts and ends a race as the host does.
#[test]
fn the_servers_owner_starts_and_ends_a_race() {
    let mut table = table_knowing_a_star(&["Mario", "Luigi"]);
    let start = Start::parse("").unwrap_or_else(|why| unreachable!("{why}"));
    assert_eq!(table.session.start_race(&start, None, table.now), Ok(()));
    table.settle();
    assert!(race(&table, 0).is_some());
    assert!(table.events.contains(&Event::Game(
        "The server's owner started a race to one star.".to_owned()
    )));
    assert_eq!(table.session.end_game(None, table.now), Ok(()));
    table.settle();
    assert!(contains(
        &table.heard(0),
        "The server's owner ended the race."
    ));
    assert_eq!(race(&table, 0), None);
}

/// Three stars of three areas, each with where a Mario stands to take it.
fn three_stars() -> [(Star, PlayerState); 3] {
    [
        (star(TEN_ONE, PARAMETERS, STAR_AT), on_the_star()),
        (
            star(TEN_TWO, 9, [0.0, 0.0, 0.0]),
            at(TEN_TWO, [40.0, -100.0, 0.0]),
        ),
        (
            star((11, 1), 5, [100.0, 0.0, 100.0]),
            at((11, 1), [100.0, 0.0, 100.0]),
        ),
    ]
}

/// A table whose players collected the first `count` of `three_stars` before, and are all
/// back home.
fn table_knowing_stars(names: &[&str], count: usize) -> Table {
    let mut table = Table::new(names);
    for (star, standing) in three_stars().into_iter().take(count) {
        table.collect(1, standing, star);
    }
    table.put(1, Some(home(1)));
    table.settle();
    table.heard_by_all();
    table
}

/// The player at `port` goes to each star in turn and takes it, until one counts for them in
/// a series; then goes home. Whether one did.
fn win_one(table: &mut Table, port: u16) -> bool {
    table.heard_by_all();
    for (star, standing) in three_stars() {
        table.collect(port, standing, star);
        if contains(&table.heard(port), "so far!") {
            table.put(port, Some(home(port)));
            table.settle();
            return true;
        }
    }
    false
}

/// With `many`, a star won scores for its taker and draws another, never one won already in
/// the race; once none is left the race is over, and the most stars wins.
#[test]
fn a_series_draws_a_star_after_each_won_and_never_one_won_already() {
    let mut table = table_knowing_stars(&["Mario", "Luigi"], 2);
    table.say(0, "/race many 10m");
    assert!(contains(&table.heard(1), "Collect the most stars"));
    let [(first, at_first), (second, at_second), _] = three_stars();
    // Luigi takes either star, the other first if it is not the race's, then the first
    // again, which is never drawn twice; the second of the two to count ends it.
    let mut counted = 0;
    for (star, standing) in [(first, at_first), (second, at_second), (first, at_first)] {
        table.collect(1, standing, star);
        let said = table.heard(0);
        if !contains(&said, "so far!") {
            continue;
        }
        counted += 1;
        assert!(
            contains(&said, "Luigi collected the star in 0:"),
            "{said:?}"
        );
        if counted == 1 {
            assert!(contains(&said, "1 star so far!"), "{said:?}");
            assert!(contains(&said, "Next star! Hint:"), "{said:?}");
            assert!(race(&table, 0).is_some(), "the race goes on");
        } else {
            assert!(contains(&said, "2 stars so far!"), "{said:?}");
        }
    }
    assert_eq!(counted, 2);
    let said = table.heard(1);
    assert!(
        contains(&said, "Every star known has been raced to"),
        "{said:?}"
    );
    assert!(contains(&said, "Stars: Luigi 2."), "{said:?}");
    assert!(
        contains(&said, "Luigi wins the race with 2 stars!"),
        "{said:?}"
    );
    assert_eq!(race(&table, 0), None);
    assert_eq!(table.rules.get(&0), Some(&Rules::ALLOWED), "warps back");
}

/// When a series' time is up, the most stars wins, shared on a tie; with none taken, nobody
/// wins.
#[test]
fn a_series_ends_with_the_most_stars_and_a_tie_is_shared() {
    let mut table = table_knowing_stars(&["Mario", "Luigi", "Peach"], 3);
    table.say(0, "/race many 2m");
    assert!(win_one(&mut table, 0) && win_one(&mut table, 1));
    table.heard_by_all();
    table.pass(Duration::from_mins(2));
    let said = table.heard(2);
    assert!(contains(&said, "Time is up!"), "{said:?}");
    assert!(contains(&said, "Stars: Mario 1, Luigi 1."), "{said:?}");
    assert!(
        contains(&said, "Mario and Luigi share the win with 1 star each!"),
        "{said:?}"
    );
    assert_eq!(race(&table, 0), None);

    table.say(0, "/race many 2m");
    table.pass(Duration::from_mins(2));
    let said = table.heard(2);
    assert!(contains(&said, "Nobody collected a star."), "{said:?}");
    assert!(!contains(&said, "wins the race"), "{said:?}");
}

/// A racer's stars in a series are theirs under a name they take during it.
#[test]
fn a_racers_stars_follow_them_under_a_new_name() {
    let mut table = table_knowing_stars(&["Mario", "Luigi", "Peach"], 3);
    table.say(0, "/race many 10m");
    assert!(win_one(&mut table, 0));
    table.say(0, "/name Super");
    table.heard_by_all();
    for (star, standing) in three_stars() {
        table.collect(0, standing, star);
        if contains(&table.heard(1), "so far!") {
            break;
        }
    }
    table.pass(Duration::from_mins(10));
    let said = table.heard(1);
    assert!(contains(&said, "Stars: Super 2."), "{said:?}");
    assert!(
        contains(&said, "Super wins the race with 2 stars!"),
        "{said:?}"
    );
}

/// A star of a series is hinted at on a clock of its own: its level at once, its area two
/// minutes after it was drawn, how near the racers are every two minutes after that; each
/// star drawn begins its hints anew.
#[test]
fn each_star_of_a_series_has_its_own_hints_from_when_it_was_drawn() {
    let mut table = table_knowing_stars(&["Mario", "Luigi"], 3);
    table.say(0, "/race many 20m");
    assert!(contains(
        &table.heard(1),
        "Hint: the star waits somewhere in level"
    ));
    table.pass(Duration::from_secs(115));
    assert_eq!(table.heard(1), Vec::<String>::new());
    table.pass(Duration::from_secs(5));
    assert!(contains(&table.heard(1), "Hint: it is in area"));
    table.pass(Duration::from_mins(2));
    assert!(contains(&table.heard(1), "nobody is in its area yet"));
    table.pass(Duration::from_mins(2));
    assert!(contains(&table.heard(1), "nobody is in its area yet"));

    assert!(win_one(&mut table, 0));
    table.heard_by_all();
    table.pass(Duration::from_secs(110));
    assert_eq!(table.heard(1), Vec::<String>::new(), "begun anew");
    table.pass(Duration::from_secs(10));
    assert!(contains(&table.heard(1), "Hint: it is in area"));
    // A joiner is told the race, and the hints of the star raced to now.
    table.join(2, "Peach");
    table.settle();
    let told = table.heard(2);
    assert!(
        contains(&told, "collect the most stars, one after another"),
        "{told:?}"
    );
    assert!(contains(&told, "Hint: it is in area"), "{told:?}");
    table.say(0, "/endgame");
    let said = table.heard(1);
    assert!(contains(&said, "Mario ended the race."), "{said:?}");
    assert!(
        contains(&said, "Mario wins the race with 1 star!"),
        "{said:?}"
    );
}
