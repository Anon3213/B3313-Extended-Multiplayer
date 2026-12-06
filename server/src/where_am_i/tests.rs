//! "Where am I?" through a session's own interface, at the games' test table
//! (`crate::mode::table`): packets in, ticks, and what goes out and is said.

use super::{BACK_TIME, REST_TIME, Start};
use crate::mode::table::{HOME, Table, at, contains, home};
use b3313_protocol::{Mode, RoundPhase, Rule, Rules, WhereAmI as Told};
use std::time::Duration;

/// The game the player at `port` was last sent, if one.
fn told(table: &Table, port: u16) -> Option<Told> {
    match table.mode(port)? {
        Mode::WhereAmI(game) => Some(game),
        Mode::HideAndSeek(_) | Mode::Race(_) | Mode::Hunt(_) | Mode::Tag(_) => None,
    }
}

/// Another area of the level the tests play in, which a player's warp reached before the game.
const ELSEWHERE: (i16, u8) = (HOME.0, 2);

/// The host's warp took them home, where a game starts: everyone is taken back there by one.
fn host_warped_home(table: &mut Table) {
    table.warp(0, HOME);
    table.put(0, Some(home(0)));
    table.settle();
}

/// A table whose host was taken home by a warp, and whose second player was taken to
/// `ELSEWHERE` by one a moment, and is home again.
fn table_with_a_place(names: &[&str]) -> Table {
    let mut table = Table::new(names);
    host_warped_home(&mut table);
    table.warp(1, ELSEWHERE);
    table.put(1, Some(home(1)));
    table.settle();
    table.heard_by_all();
    table
}

#[test]
fn whereami_takes_its_settings_in_any_order_and_refuses_what_is_out_of_range() {
    assert_eq!(
        Start::parse(""),
        Ok(Start {
            rounds: 3,
            look: Duration::from_secs(15),
            seek: Duration::from_mins(4),
        })
    );
    assert_eq!(
        Start::parse("2m 1 ROUND 30s"),
        Ok(Start {
            rounds: 1,
            look: Duration::from_secs(30),
            seek: Duration::from_mins(2),
        })
    );
    for (words, why) in [
        ("0 rounds", "1 to 10 rounds"),
        ("11 rounds", "1 to 10 rounds"),
        ("4s", "5 to 60 seconds"),
        ("61s", "5 to 60 seconds"),
        ("16m", "1 to 15 minutes"),
        ("0m", "1 to 15 minutes"),
        ("5s 6s", "one time to look"),
        ("3", "Usage: /whereami"),
        ("Luigi", "Usage: /whereami"),
    ] {
        let said = Start::parse(words).err().unwrap_or_default();
        assert!(said.contains(why), "{words}: {said}");
    }
}

/// Everyone is taken back to where a game starts by a warp, so for the server's owner it starts
/// where the first player listed stands whom a warp took there; with nobody so, it does not.
#[test]
fn the_servers_owner_starts_a_game_only_where_a_warp_has_reached() {
    let mut table = Table::new(&["Mario", "Luigi"]);
    let start = Start::parse("").unwrap_or_else(|_| unreachable!("the defaults"));
    let third = (HOME.0, 3);
    table.warp(1, ELSEWHERE);
    table.warp(1, third);
    table.put(1, Some(home(1)));
    table.settle();
    let refused = table.session.start_where_am_i(&start, None, table.now);
    assert!(
        refused
            .as_ref()
            .is_err_and(|why| why.contains("none is where a warp has reached")),
        "{refused:?}"
    );
    // Luigi stands where his warp took him; Mario, listed first, where none did.
    table.put(1, Some(at(third, [0.0, 0.0, 0.0])));
    table.settle();
    let started = table.session.start_where_am_i(&start, None, table.now);
    assert_eq!(started, Ok(()));
    table.settle();
    assert_eq!(told(&table, 0).and_then(|game| game.place), Some(ELSEWHERE));
    table.pass(Duration::from_secs(15));
    let back = told(&table, 0);
    assert!(back.is_some_and(|game| game.phase == RoundPhase::Back));
    assert_eq!(
        back.and_then(|game| game.place),
        Some(third),
        "back where Luigi was"
    );
}

/// A game starts where the host stands only once a warp has reached it. With no place known
/// but where everyone stands, there is nowhere to take anyone. A place is known only once a
/// bridge says a warp took its player there and the server has them there: not one walked
/// into, nor one a bridge names while its player stands elsewhere.
#[test]
fn a_game_needs_a_place_a_warp_reached_that_nobody_stands_in() {
    let mut table = Table::new(&["Mario", "Luigi"]);
    table.say(1, "/whereami");
    assert!(contains(
        &table.heard(1),
        "Only the host can start or end a game"
    ));
    table.say(0, "/whereami");
    assert!(contains(&table.heard(0), "which no warp has reached yet"));
    host_warped_home(&mut table);
    let no_place = "/warp to a few places first";
    table.say(0, "/whereami");
    assert!(contains(&table.heard(0), no_place));

    table.put(1, Some(at(ELSEWHERE, [0.0, 0.0, 0.0])));
    table.settle();
    table.put(1, Some(home(1)));
    table.reached(1, (HOME.0, 3));
    table.pass(Duration::from_secs(5));
    // Too late: what the bridge said was given up before its player came.
    table.put(1, Some(at((HOME.0, 3), [0.0, 0.0, 0.0])));
    table.settle();
    table.put(1, Some(home(1)));
    table.settle();
    table.say(0, "/whereami");
    assert!(contains(&table.heard(0), no_place), "walked, or only said");
    assert_eq!(told(&table, 0), None);

    table.warp(1, ELSEWHERE);
    table.put(1, Some(home(1)));
    table.settle();
    table.say(0, "/whereami");
    let game = told(&table, 0);
    assert_eq!(game.and_then(|game| game.place), Some(ELSEWHERE));
}

/// A round shows everyone the place with a trip there, takes them home with another, which
/// stays asked while they seek; the first there scores 3 and the second 2, and once everyone
/// is there the last round ends the game with the totals.
#[test]
fn a_round_shows_a_place_takes_everyone_back_and_scores_who_finds_it_first() {
    let mut table = table_with_a_place(&["Mario", "Luigi"]);
    table.say(0, "/whereami 1 round 5s 1m");
    let said = table.heard(1);
    assert!(contains(&said, "Where am I? 1 rounds"), "{said:?}");
    assert!(contains(&said, "Round 1 of 1: look around!"), "{said:?}");
    let look = told(&table, 1);
    assert!(look.is_some_and(|game| game.phase == RoundPhase::Look));
    assert_eq!(look.and_then(|game| game.place), Some(ELSEWHERE));
    assert_eq!(
        table.rules.get(&1),
        Some(&Rules::ALLOWED.with(Rule::Warps, false))
    );
    // Each bridge takes its player there, as the game asks. The line took two seconds to
    // say, so the phases end two seconds before the steps after each.
    table.put(0, Some(at(ELSEWHERE, [0.0, 0.0, 0.0])));
    table.put(1, Some(at(ELSEWHERE, [100.0, 0.0, 0.0])));
    table.pass(Duration::from_secs(5));
    let back = told(&table, 1);
    assert!(back.is_some_and(|game| game.phase == RoundPhase::Back));
    assert_eq!(back.and_then(|game| game.place), Some(HOME));
    let trips = (look.map(|game| game.trip), back.map(|game| game.trip));
    assert!(
        matches!(trips, (Some(one), Some(two)) if one != two),
        "{trips:?}"
    );
    table.put(0, Some(home(0)));
    table.put(1, Some(home(1)));
    table.pass(BACK_TIME);
    let seek = told(&table, 1);
    assert!(seek.is_some_and(|game| game.phase == RoundPhase::Seek));
    assert_eq!(
        seek.map(|game| (game.place, game.trip)),
        back.map(|game| (Some(HOME), game.trip)),
        "the same trip home"
    );
    assert!(contains(&table.heard(0), "Find it! 1 min."));

    table.put(1, Some(at(ELSEWHERE, [0.0, 0.0, 0.0])));
    table.settle();
    let said = table.heard(0);
    assert!(
        contains(&said, "Luigi found the place in 0:02: 3 points!"),
        "{said:?}"
    );
    table.put(0, Some(at(ELSEWHERE, [100.0, 0.0, 0.0])));
    table.settle();
    let said = table.heard(1);
    assert!(
        contains(&said, "Mario found the place in 0:02: 2 points!"),
        "{said:?}"
    );
    assert!(contains(&said, "Everyone found 9-2."), "{said:?}");
    assert!(contains(&said, "That was the last round!"), "{said:?}");
    assert!(contains(&said, "Points: Luigi 3, Mario 2."), "{said:?}");
    assert!(contains(&said, "Luigi wins with 3 points!"), "{said:?}");
    assert_eq!(told(&table, 0), None);
    assert_eq!(table.rules.get(&1), Some(&Rules::ALLOWED), "warps back");
}

/// A player who was not taken back, as one paused while the others went, scores nothing for
/// standing at the place, nor for stepping out of it and in again; once back at the start and
/// there again, they do. At half time the chat hints at the level, and when time is up it
/// names the place; the next round follows a rest.
#[test]
fn only_an_arrival_after_leaving_counts_and_time_up_names_the_place() {
    let mut table = table_with_a_place(&["Mario", "Luigi", "Peach"]);
    // Peach's warp reached a third place before, for a second round to be at.
    table.warp(2, (HOME.0, 3));
    table.put(2, Some(home(2)));
    table.settle();
    table.heard_by_all();
    table.say(0, "/whereami 2 rounds 5s 2m");
    let target = told(&table, 0).and_then(|game| game.place);
    let Some(target) = target else {
        unreachable!("a place to look at");
    };
    table.put(1, Some(at(target, [0.0, 0.0, 0.0])));
    table.pass(Duration::from_secs(5) + BACK_TIME);
    assert!(told(&table, 0).is_some_and(|game| game.phase == RoundPhase::Seek));
    table.pass(Duration::from_secs(5));
    assert!(!contains(&table.heard(0), "found the place"), "never left");
    let beside = if target == ELSEWHERE {
        (HOME.0, 3)
    } else {
        ELSEWHERE
    };
    table.put(1, Some(at(beside, [0.0, 0.0, 0.0])));
    table.settle();
    table.put(1, Some(at(target, [0.0, 0.0, 0.0])));
    table.settle();
    assert!(
        !contains(&table.heard(0), "found the place"),
        "stepped out and in"
    );
    table.put(1, Some(home(1)));
    table.settle();
    table.put(1, Some(at(target, [0.0, 0.0, 0.0])));
    table.settle();
    assert!(contains(&table.heard(0), "Luigi found the place"));
    table.put(1, Some(home(1)));

    table.pass(Duration::from_secs(55));
    let (level, area) = target;
    assert!(contains(
        &table.heard(2),
        &format!("Hint: the place is in level {level}.")
    ));
    table.pass(Duration::from_mins(1));
    let said = table.heard(2);
    assert!(
        contains(&said, &format!("Time is up: the place was {level}-{area}.")),
        "{said:?}"
    );
    assert!(contains(&said, "Points: Luigi 3"), "{said:?}");
    assert!(told(&table, 0).is_some_and(|game| game.phase == RoundPhase::Rest));
    table.pass(REST_TIME);
    let next = told(&table, 0);
    assert!(next.is_some_and(|game| game.phase == RoundPhase::Look));
    let other = next.and_then(|game| game.place);
    assert!(
        other.is_some_and(|place| place != target && place != HOME),
        "{other:?}"
    );
    table.say(0, "/endgame");
    let said = table.heard(2);
    assert!(contains(&said, "Mario ended \"Where am I?\"."), "{said:?}");
    assert!(contains(&said, "Luigi wins with 3 points!"), "{said:?}");
}
