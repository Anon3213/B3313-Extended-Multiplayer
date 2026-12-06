//! Tag through a session's own interface, at the games' test table (`crate::mode::table`):
//! packets in, ticks, and what goes out and is said.

use super::{HEAD_START, IT_AWAY_LIMIT, NO_TAG_BACK, Start};
use crate::mode::table::{HOME, Table, at, contains, home, id, outfit};
use crate::mode::{AWAY_ALLOWED, TAG_REACH, seekers_outfit};
use crate::people::Target;
use crate::{Event, HitRejection};
use b3313_protocol::{Mode, Outfit, PlayerId, Rule, Rules, Tag as Told, TagPhase};
use std::time::Duration;

/// The game of tag the player at `port` was last sent, if one.
fn game(table: &Table, port: u16) -> Option<Told> {
    match table.mode(port)? {
        Mode::Tag(tag) => Some(tag),
        Mode::HideAndSeek(_) | Mode::Race(_) | Mode::Hunt(_) | Mode::WhereAmI(_) => None,
    }
}

/// Who the player at `port` was last told is it.
fn it(table: &Table, port: u16) -> Option<PlayerId> {
    game(table, port)?.it
}

/// The player at `port` has their Mario stand at `x` along the castle grounds.
fn stand(table: &mut Table, port: u16, x: f32) {
    table.put(port, Some(at(HOME, [x, 0.0, 0.0])));
}

/// Starts a game with the host's `line` and lets the head start run out, everyone apart.
fn start_and_tag(table: &mut Table, line: &str) {
    table.say(0, line);
    table.pass(HEAD_START);
    assert_eq!(
        game(table, 0).map(|game| game.phase),
        Some(TagPhase::Tagging)
    );
    table.heard_by_all();
}

/// The last of the times a line of the result lists, the longest.
fn last_of(times: &str) -> &str {
    times.rsplit(", ").next().unwrap_or_default()
}

fn was_refused(table: &Table) -> bool {
    let refused = |event: &Event| {
        matches!(
            event,
            Event::HitRejected {
                reason: HitRejection::Game,
                ..
            }
        )
    };
    table.events.iter().any(refused)
}

/// `/tag` takes who is it by name or number and a length in minutes, in any order; a length
/// out of its range, or given twice, is refused with why.
#[test]
fn tag_takes_a_player_and_a_length_in_any_order_and_refuses_what_is_out_of_range() {
    let start = |it: Option<Target>, minutes: u64| Start {
        it,
        length: Duration::from_mins(minutes),
    };
    assert_eq!(Start::parse(""), Ok(start(None, 3)));
    let luigi = Some(Target::Name("Big Luigi".to_owned()));
    assert_eq!(Start::parse("10M Big Luigi"), Ok(start(luigi, 10)));
    assert_eq!(Start::parse("2 1m"), Ok(start(Some(Target::Number(2)), 1)));
    for (words, why) in [
        ("0m", "1 to 30 minutes"),
        ("31m", "1 to 30 minutes"),
        ("99999999999999999999m", "1 to 30 minutes"),
        ("2m 3m", "one length"),
    ] {
        let said = Start::parse(words).err().unwrap_or_default();
        assert!(said.contains(why), "{words}: {said}");
    }
}

/// Only the host starts a game, and only with two players in a level; whoever is it is one
/// of those, in orange, held through a head start, with warps off; once it ends, all is as it
/// was.
#[test]
fn a_game_begins_with_whoever_is_it_in_orange_held_through_a_head_start() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.put(1, None);
    table.put(2, None);
    table.settle();
    table.say(1, "/tag");
    assert!(contains(
        &table.heard(1),
        "Only the host can start or end a game"
    ));
    table.say(0, "/tag");
    let said = table.heard(0);
    assert!(
        contains(&said, "Tag needs two players in a level"),
        "{said:?}"
    );
    assert_eq!(game(&table, 0), None);

    // With two in a level, whoever is it is one of them, never Peach at her menu.
    table.put(1, Some(home(1)));
    table.settle();
    for _ in 0..8 {
        table.say(0, "/tag");
        let it = it(&table, 2);
        assert!(it == Some(id(0)) || it == Some(id(1)), "{it:?}");
        assert!(contains(&table.heard(2), "Tag! "));
        table.say(0, "/endgame");
        assert_eq!(game(&table, 0), None);
    }

    table.heard_by_all();
    table.say(0, "/tag Luigi 2m");
    let said = table.heard(2);
    assert!(
        contains(
            &said,
            "Tag! Luigi is it, in orange: touch or hit someone to pass it on."
        ),
        "{said:?}"
    );
    assert!(
        contains(
            &said,
            "2 min; whoever is it longest loses. Tagging starts in 10 s."
        ),
        "{said:?}"
    );
    assert!(contains(&table.heard(1), "You are it"));
    let told = game(&table, 0);
    assert_eq!(told.map(|game| game.phase), Some(TagPhase::HeadStart));
    assert_eq!(told.and_then(|game| game.it), Some(id(1)));
    assert_eq!(table.worn(1), Some(seekers_outfit()));
    assert_eq!(
        table.rules.get(&0),
        Some(&Rules::ALLOWED.with(Rule::Warps, false))
    );

    // Nothing tags during the head start, a touch or a hit.
    stand(&mut table, 1, 0.0);
    stand(&mut table, 0, 50.0);
    table.pass(Duration::from_secs(5));
    table.hit(1, 0);
    assert!(was_refused(&table), "{:?}", table.events);
    assert_eq!(it(&table, 0), Some(id(1)));

    table.say(0, "/endgame");
    let said = table.heard(2);
    assert!(contains(&said, "Mario ended the game."), "{said:?}");
    assert!(
        contains(&said, "Everyone wears their own colors again."),
        "{said:?}"
    );
    assert_eq!(table.worn(1), Some(Outfit::of_player(id(1))));
    assert_eq!(table.rules.get(&0), Some(&Rules::ALLOWED), "warps back");
}

/// Whoever is it tags by touching, as the server's own latest states of the two say: not from
/// a little too far, and the one tagged may not tag back for a moment, after which they can.
#[test]
fn a_touch_passes_it_on_and_it_is_not_passed_straight_back() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    start_and_tag(&mut table, "/tag Mario");
    stand(&mut table, 0, 0.0);
    stand(&mut table, 1, TAG_REACH + 10.0);
    table.pass(Duration::from_secs(1));
    assert_eq!(it(&table, 0), Some(id(0)), "a little too far");

    stand(&mut table, 1, TAG_REACH - 10.0);
    table.settle();
    let said = table.heard(2);
    assert!(
        contains(&said, "Mario tagged Luigi: Luigi is it!"),
        "{said:?}"
    );
    assert!(contains(
        &table.heard(1),
        "You may not tag Mario back for 3 s."
    ));
    assert_eq!(it(&table, 2), Some(id(1)));
    assert_eq!(table.worn(1), Some(seekers_outfit()));
    assert_eq!(table.worn(0), Some(outfit("red")));

    // Still touching, Luigi's hit on Mario is refused, and his touch does nothing yet.
    table.heard_by_all();
    table.hit(1, 0);
    assert!(was_refused(&table), "{:?}", table.events);
    // About two seconds after the tag, then past `NO_TAG_BACK`.
    table.pass(Duration::from_secs(1));
    assert_eq!(it(&table, 0), Some(id(1)), "no tag back yet");
    table.pass(NO_TAG_BACK.saturating_sub(Duration::from_secs(1)));
    let said = table.heard(2);
    assert!(
        contains(&said, "Luigi tagged Mario: Mario is it!"),
        "{said:?}"
    );
}

/// A hit of whoever is it that lands tags from farther than a touch reaches; a hit on whoever
/// is it passes nothing.
#[test]
fn a_hit_of_whoever_is_it_tags_and_a_hit_on_them_does_not() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    start_and_tag(&mut table, "/tag Mario");
    stand(&mut table, 0, 0.0);
    stand(&mut table, 1, TAG_REACH + 60.0);
    table.settle();
    table.hit(1, 0);
    assert!(!was_refused(&table));
    assert_eq!(it(&table, 0), Some(id(0)));
    table.hit(0, 1);
    assert!(contains(
        &table.heard(2),
        "Mario tagged Luigi: Luigi is it!"
    ));
}

/// With the session's hits turned off, the hit of whoever is it still tags, and no other hit
/// lands: none on whoever is it, and none between the others.
#[test]
fn with_hits_off_only_a_hit_of_whoever_is_it_lands() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/forbid hits");
    start_and_tag(&mut table, "/tag Mario");
    stand(&mut table, 0, 0.0);
    stand(&mut table, 1, TAG_REACH + 60.0);
    stand(&mut table, 2, TAG_REACH + 120.0);
    table.settle();
    for (attacker, target) in [(1, 0), (1, 2)] {
        table.hit(attacker, target);
        assert!(!table.a_hit_landed(), "{attacker} on {target}");
    }
    table.hit(0, 1);
    assert!(table.a_hit_landed());
    assert!(contains(
        &table.heard(2),
        "Mario tagged Luigi: Luigi is it!"
    ));
}

/// When time is up whoever was it longest loses, and everyone's time it is told, least first.
#[test]
fn whoever_was_it_longest_loses_when_time_is_up() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    start_and_tag(&mut table, "/tag Mario 1m");
    table.pass(Duration::from_secs(15));
    stand(&mut table, 0, 0.0);
    stand(&mut table, 1, 50.0);
    table.settle();
    assert_eq!(it(&table, 0), Some(id(1)));
    // Apart again, Luigi is it for the rest.
    table.put(1, Some(home(1)));
    table.put(0, Some(home(0)));
    table.pass(Duration::from_secs(50));
    let said = table.heard(2);
    assert!(contains(&said, "Time is up!"), "{said:?}");
    assert!(contains(&said, "Luigi was it longest, 0:4"), "{said:?}");
    let times = said.iter().find(|line| line.starts_with("Time it:"));
    let times = times.map_or("", String::as_str);
    assert!(
        times.starts_with("Time it: Peach 0:00, Mario 0:1"),
        "{times}"
    );
    assert_eq!(game(&table, 0), None);
    assert!(
        table
            .events
            .iter()
            .any(|event| matches!(event, Event::Game(line) if line == "Time is up!"))
    );
}

/// Whoever is it and stays away from a level too long has it passed on, the time counted as
/// theirs until then; anyone else's time away beyond what is allowed counts as time it.
#[test]
fn time_away_counts_and_whoever_is_it_away_too_long_passes_it_on() {
    let mut table = Table::new(&["Mario", "Luigi"]);
    start_and_tag(&mut table, "/tag Mario 2m");
    table.put(0, None);
    table.pass(IT_AWAY_LIMIT.saturating_sub(Duration::from_secs(2)));
    assert_eq!(it(&table, 1), Some(id(0)), "not yet");
    table.pass(Duration::from_secs(2));
    let said = table.heard(1);
    assert!(
        contains(&said, "Mario was away too long: Luigi is it now."),
        "{said:?}"
    );
    assert_eq!(it(&table, 1), Some(id(1)));
    // Mario, not it, stays away past the allowance: the time beyond it counts against him.
    table.pass(AWAY_ALLOWED + Duration::from_secs(40));
    table.say(0, "/endgame");
    let times = table.heard(1);
    let times = times.iter().find(|line| line.starts_with("Time it:"));
    let times = times.map_or("", String::as_str);
    // Luigi was it about 70 s; Mario about 10 s it and 40 s away beyond the allowance.
    assert!(times.starts_with("Time it: Mario 0:5"), "{times}");
    assert!(times.contains("Luigi 1:1"), "{times}");
}

/// A player back keeps being it; whoever is it leaving for good passes it on at once; a
/// newcomer starts with the least time it anyone has; fewer than two ends the game.
#[test]
fn a_player_back_keeps_being_it_and_one_gone_for_good_passes_it_on() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    start_and_tag(&mut table, "/tag Luigi");
    let token = table.tokens.get(&1).copied();
    table.leave(1, true);
    table.pass(Duration::from_secs(3));
    table.join_as(11, "Luigi", (None, token));
    table.settle();
    let luigi = table.number_of("Luigi");
    assert!(luigi.is_some());
    assert_eq!(it(&table, 0), luigi, "still it");
    assert!(!contains(&table.heard(0), "Luigi joins"));

    table.join(12, "Toad");
    table.settle();
    let said = table.heard(0);
    assert!(contains(&said, "Toad joins the game of tag."), "{said:?}");

    table.leave(11, false);
    table.settle();
    let said = table.heard(0);
    assert!(
        contains(&said, "Luigi is out of the game: they left;"),
        "{said:?}"
    );
    let now_it = it(&table, 0);
    assert!(now_it.is_some() && now_it != luigi, "{now_it:?}");
    assert!(contains(&said, "is it now."), "{said:?}");

    table.leave(12, false);
    table.leave(2, false);
    table.settle();
    let said = table.heard(0);
    assert!(
        contains(&said, "Nobody is left to tag: the game is over."),
        "{said:?}"
    );
    // Toad joined with Peach's and Mario's time it, none, as nobody but Luigi had any; those
    // who left are still counted, and Luigi's few seconds it put him last.
    let times = said.iter().find(|line| line.starts_with("Time it:"));
    let times = times.map_or("", String::as_str);
    for (name, time) in [
        ("Mario", "0:00"),
        ("Peach (left)", "0:00"),
        ("Toad (left)", "0:00"),
    ] {
        assert!(times.contains(&format!("{name} {time}")), "{times}");
    }
    assert!(last_of(times).starts_with("Luigi (left) 0:0"), "{times}");
}

/// Mario, it for most of the game, starts his game anew and joins again under his name with
/// no token, as a restarted game does: he takes up his time, and is still it, and loses.
#[test]
fn a_player_back_by_name_alone_takes_up_their_time_again() {
    let mut table = Table::new(&["Host", "Mario", "Peach"]);
    start_and_tag(&mut table, "/tag Mario 1m");
    table.pass(Duration::from_secs(40));
    // His bridge knows no token now, and his seat is let go as he takes his name back: the
    // game knows him by the token it kept, as one back by his own.
    table.leave(1, true);
    table.join_as(11, "Mario", (None, None));
    table.settle();
    let said = table.heard(0);
    assert!(!contains(&said, "Mario joins"), "{said:?}");
    assert!(!contains(&said, "Mario is out of the game"), "{said:?}");
    let mario = table.number_of("Mario");
    assert!(mario.is_some());
    assert_eq!(it(&table, 0), mario, "still it");
    table.pass(Duration::from_secs(20));
    let said = table.heard(0);
    assert!(contains(&said, "Mario was it longest, 1:0"), "{said:?}");
}

/// A player who leaves for good is still counted: the one it longest loses though gone, and
/// is named as having left.
#[test]
fn a_leaver_with_the_most_time_still_loses() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    start_and_tag(&mut table, "/tag Luigi 1m");
    table.pass(Duration::from_secs(45));
    table.leave(1, false);
    table.settle();
    let said = table.heard(0);
    assert!(
        contains(
            &said,
            "Luigi is out of the game: they left; their time still counts."
        ),
        "{said:?}"
    );
    table.pass(Duration::from_secs(15));
    let said = table.heard(0);
    assert!(contains(&said, "Time is up!"), "{said:?}");
    assert!(
        contains(&said, "Luigi (left) was it longest, 0:4"),
        "{said:?}"
    );
    let times = said.iter().find(|line| line.starts_with("Time it:"));
    let times = times.map_or("", String::as_str);
    assert!(last_of(times).starts_with("Luigi (left) 0:4"), "{times}");
}

/// The minutes left as tagging begins are the game's length, though the tick that begins it
/// comes a little after the head start's end.
#[test]
fn tagging_begins_with_the_whole_length_left() {
    let mut table = Table::new(&["Mario", "Luigi"]);
    table.say(0, "/tag Mario 3m");
    table.heard_by_all();
    table.pass(HEAD_START);
    let said = table.heard(1);
    assert!(contains(&said, "Tag! Mario is it; 3 min left."), "{said:?}");
}

/// Nobody but whoever is it wears orange, nor may choose it; whoever is it is told they wear
/// their choice once they are not.
#[test]
fn only_whoever_is_it_wears_orange() {
    let mut table = Table::new(&["Mario", "Luigi"]);
    table.say(1, "/color orange");
    table.heard_by_all();
    table.say(0, "/tag Mario");
    assert_eq!(table.worn(0), Some(seekers_outfit()));
    assert!(table.worn(1).is_some_and(|worn| worn != seekers_outfit()));
    table.say(1, "/color orange");
    assert!(contains(&table.heard(1), "Whoever is it wears orange"));
    table.say(0, "/color blue");
    assert!(contains(
        &table.heard(0),
        "You wear blue once you are not it"
    ));
    table.say(0, "/endgame");
    assert_eq!(table.worn(0), Some(outfit("blue")));
    assert_eq!(table.worn(1), Some(seekers_outfit()));
}

#[test]
fn the_servers_owner_starts_and_ends_a_game_as_the_host_does() {
    let mut table = Table::new(&["Mario", "Luigi"]);
    let start = Start::parse("Luigi 2m").unwrap_or_else(|why| unreachable!("{why}"));
    assert_eq!(table.session.start_tag(&start, None, table.now), Ok(()));
    let again = table.session.start_tag(&start, None, table.now);
    assert!(again.is_err_and(|why| why.contains("A game is being played")));
    table.settle();
    assert_eq!(it(&table, 0), Some(id(1)));
    let started = Event::Game("The server's owner started a game of tag.".to_owned());
    assert!(table.events.contains(&started), "{:?}", table.events);
    assert_eq!(table.session.end_game(None, table.now), Ok(()));
    table.settle();
    assert!(contains(
        &table.heard(0),
        "The server's owner ended the game."
    ));
}
