//! Hunts through a session's own interface, at the games' test table (`crate::mode::table`):
//! packets in, ticks, and what goes out and is said.

use super::{HEAD_START, SPARED_FOR, Start};
use crate::mode::seekers_outfit;
use crate::mode::table::{HOME, Table, at, contains, home, id, outfit, star};
use crate::people::Target;
use crate::{Event, HitRejection};
use b3313_protocol::{Hunt as Told, HuntPhase, Mode, PlayerState, Rule, Rules, Sighting};
use std::time::Duration;

/// The hunt the player at `port` was last sent, if one.
fn hunt(table: &Table, port: u16) -> Option<Told> {
    match table.mode(port)? {
        Mode::Hunt(hunt) => Some(hunt),
        Mode::HideAndSeek(_) | Mode::Race(_) | Mode::WhereAmI(_) | Mode::Tag(_) => None,
    }
}

/// Where the player at `port` stands to hit or be hit by the others: a little apart, near
/// enough for a punch the server allows.
fn near(port: u16) -> PlayerState {
    at(HOME, [100.0 * f32::from(port), 0.0, 0.0])
}

/// Starts a hunt with the host's `line`, puts everyone near each other, and lets the head
/// start run out.
fn start_and_hunt(table: &mut Table, line: &str, players: u16) {
    table.say(0, line);
    for port in 0..players {
        table.put(port, Some(near(port)));
    }
    table.pass(HEAD_START);
    assert_eq!(
        hunt(table, 0).map(|hunt| hunt.phase),
        Some(HuntPhase::Hunting)
    );
    table.heard_by_all();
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

/// `/hunt` takes runners by name with commas between, numbers of runners, stars and lives
/// before their words, and a length, in any order; a setting out of its range, or given twice,
/// is refused with why.
#[test]
fn hunt_takes_its_settings_in_any_order_and_refuses_what_is_out_of_range() {
    let parsed = Start::parse("");
    assert_eq!(
        parsed,
        Ok(Start {
            runners: Vec::new(),
            count: None,
            stars: 3,
            lives: 1,
            length: Duration::from_mins(20),
        })
    );
    let parsed = Start::parse("Big Luigi, 3 5 STARS 0 lives 2 runners 30m");
    assert_eq!(
        parsed,
        Ok(Start {
            runners: vec![Target::Name("Big Luigi".to_owned()), Target::Number(3)],
            count: Some(2),
            stars: 5,
            lives: 0,
            length: Duration::from_mins(30),
        })
    );
    let one = Start::parse("1 runner 1 star 1 life");
    assert!(one.is_ok_and(|start| (start.count, start.stars, start.lives) == (Some(1), 1, 1)));
    for (words, why) in [
        ("4m", "5 to 60 minutes"),
        ("61m", "5 to 60 minutes"),
        ("0 stars", "1 to 50 stars"),
        ("51 stars", "1 to 50 stars"),
        ("10 lives", "0 to 9 lives"),
        ("0 runners", "1 to 15 runners"),
        ("99999999999999999999 stars", "1 to 50 stars"),
        ("2 stars 3 stars", "one number of stars"),
        ("10m 20m", "one length"),
    ] {
        let said = Start::parse(words).err().unwrap_or_default();
        assert!(said.contains(why), "{words}: {said}");
    }
}

/// A hunt begins with the runners named, the hunters held for the head start in orange and
/// warps off; then the hunt is on, and once it ends, all is as it was.
#[test]
fn a_hunt_begins_with_a_head_start_for_the_runners_named_and_hunters_in_orange() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.say(1, "/hunt");
    assert!(contains(
        &table.heard(1),
        "Only the host can start or end a game"
    ));
    table.say(0, "/hunt Luigi 2 lives 5m");
    let said = table.heard(2);
    assert!(
        contains(&said, "Hunt! Luigi runs; everyone else hunts, in orange."),
        "{said:?}"
    );
    assert!(
        contains(
            &said,
            "Runners: collect 3 stars in 5 min. 2 lives to spare."
        ),
        "{said:?}"
    );
    assert!(contains(&said, "You hunt: your Mario is held still"));
    assert!(contains(&table.heard(1), "You run!"));
    let told = hunt(&table, 0);
    assert!(told.is_some_and(|hunt| {
        hunt.phase == HuntPhase::HeadStart
            && hunt.seconds_left <= 10
            && hunt.runners == [id(1)].into_iter().collect()
            && hunt.hunters == [id(0), id(2)].into_iter().collect()
    }));
    assert_eq!(table.worn(0), Some(seekers_outfit()));
    assert_ne!(table.worn(1), Some(seekers_outfit()));
    assert_eq!(
        table.rules.get(&1),
        Some(&Rules::ALLOWED.with(Rule::Warps, false))
    );
    table.say(1, "/color orange");
    assert!(contains(&table.heard(1), "Hunters wear orange"));

    table.pass(HEAD_START);
    assert!(contains(&table.heard(1), "The hunters are loose!"));
    assert_eq!(
        hunt(&table, 0).map(|hunt| hunt.phase),
        Some(HuntPhase::Hunting)
    );
    table.say(0, "/endgame");
    let said = table.heard(1);
    assert!(contains(&said, "Mario ended the hunt."), "{said:?}");
    assert!(contains(&said, "Everyone wears their own colors again."));
    assert_eq!(hunt(&table, 0), None);
    assert_eq!(table.rules.get(&1), Some(&Rules::ALLOWED));
}

/// One runs among up to four in a level, a quarter of them among more; the host may ask for
/// more, but someone in a level must hunt, and a hunt needs two players in one.
#[test]
fn as_many_run_as_the_head_count_asks_and_someone_always_hunts() {
    let names = ["A", "B", "C", "D", "E", "F", "G", "H"];
    let mut table = Table::new(&names);
    table.say(0, "/hunt");
    let runners = |table: &Table| {
        let hunt = hunt(table, 0);
        (0..8)
            .filter(|&number| hunt.is_some_and(|hunt| hunt.runners.contains(id(number))))
            .count()
    };
    assert_eq!(runners(&table), 2, "a quarter of eight");
    table.say(0, "/endgame");
    table.say(0, "/hunt 8 runners");
    assert!(contains(
        &table.heard(0),
        "8 players in a level could hunt, and someone must: at most 7 can run."
    ));
    table.say(0, "/hunt A, B, C 1 runner");
    assert_eq!(runners(&table), 3, "everyone named runs");
    table.say(0, "/endgame");

    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/hunt");
    assert_eq!(runners(&table), 1);
    table.say(0, "/endgame");
    table.put(1, None);
    table.put(2, None);
    table.settle();
    table.say(0, "/hunt");
    assert!(contains(
        &table.heard(0),
        "A hunt needs two players in a level"
    ));
}

/// No hit lands between two of a side, nor across them during the head start; a hunter's hit
/// on a runner costs a life, the next only once a moment has passed, and one with none left
/// catches them; with no runner left, the hunters win.
#[test]
fn a_hunters_hit_costs_a_runner_a_life_and_with_none_left_catches_them() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/hunt Luigi 1 life");
    for port in 0..3 {
        table.put(port, Some(near(port)));
    }
    table.settle();
    table.heard_by_all();
    table.hit(0, 1);
    assert!(was_refused(&table), "not during the head start");
    table.pass(HEAD_START);
    table.heard_by_all();
    table.hit(0, 2);
    assert!(was_refused(&table), "not between hunters");

    table.heard_by_all();
    table.hit(0, 1);
    assert!(!was_refused(&table));
    assert!(contains(
        &table.heard(2),
        "Mario hit Luigi, who lost a life: none left."
    ));
    // Spared a moment, though the hit lands.
    table.hit(2, 1);
    assert_eq!(table.heard(2), Vec::<String>::new());
    table.pass(SPARED_FOR);
    table.hit(2, 1);
    let said = table.heard(0);
    assert!(
        contains(&said, "Peach caught Luigi, who hunts now; no runner left."),
        "{said:?}"
    );
    assert!(
        contains(&said, "Every runner was caught: the hunters win!"),
        "{said:?}"
    );
    assert!(contains(&said, "Caught: Luigi by Peach at 0:"), "{said:?}");
    assert_eq!(hunt(&table, 0), None);
}

/// With the session's hits turned off, a hunter's hit on a runner still costs a life, and no
/// other hit lands: not a runner's on a hunter, nor one between two hunters.
#[test]
fn with_hits_off_only_a_hunters_hit_on_a_runner_lands() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/forbid hits");
    start_and_hunt(&mut table, "/hunt Luigi 2 lives", 3);
    for (attacker, target) in [(1, 0), (0, 2)] {
        table.hit(attacker, target);
        assert!(!table.a_hit_landed(), "{attacker} on {target}");
    }
    table.hit(0, 1);
    assert!(table.a_hit_landed());
    assert!(contains(
        &table.heard(2),
        "Mario hit Luigi, who lost a life"
    ));
}

/// A runner's death costs a life as a hit does, and with none left catches them; a hunter's
/// deaths cost nothing.
#[test]
fn a_runners_death_costs_a_life() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    start_and_hunt(&mut table, "/hunt Luigi, Peach 0 lives", 3);
    table.die(0);
    table.settle();
    assert!(table.heard(1).is_empty(), "a hunter's death costs nothing");
    table.die(1);
    table.settle();
    let said = table.heard(0);
    assert!(
        contains(
            &said,
            "Luigi died with no lives left and hunts now; 1 runner left."
        ),
        "{said:?}"
    );
    assert!(hunt(&table, 0).is_some_and(|hunt| hunt.hunters.contains(id(1))));
}

/// Stars count toward the runners' goal once each, by whichever runner, and only where the
/// server has them beside the star; a hunter's count for nothing. The goal reached, the
/// runners win.
#[test]
fn the_runners_win_with_the_stars_asked_for_each_counted_once() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    let place = (HOME.0, 2);
    let first = star(place, 7, [500.0, 0.0, 500.0]);
    let second = star(place, 8, [-500.0, 0.0, -500.0]);
    let beside = |position: [f32; 3]| at(place, position);
    // Seen where it is as the area loaded, before the hunt.
    table.put(2, Some(beside([0.0; 3])));
    table.settle();
    table.report(2, Sighting::Seen, second);
    start_and_hunt(&mut table, "/hunt Luigi, Peach 2 stars", 3);

    table.collect(0, beside([500.0, 0.0, 500.0]), first);
    assert!(!contains(&table.heard(1), "collected a star"), "a hunter's");
    table.collect(1, beside([500.0, 0.0, 500.0]), first);
    assert!(contains(&table.heard(0), "Luigi collected a star: 1 of 2."));
    table.collect(2, beside([500.0, 0.0, 500.0]), first);
    assert!(
        !contains(&table.heard(0), "collected a star"),
        "counted once"
    );

    // Known where it is: claimed from elsewhere, it does not count.
    let elsewhere = star(place, 8, [0.0, 0.0, 0.0]);
    table.collect(2, beside([0.0, 0.0, 0.0]), elsewhere);
    assert!(!contains(&table.heard(0), "collected a star"));
    let refused = |event: &Event| matches!(event, Event::StarRefused(_));
    assert!(table.events.iter().any(refused));
    table.collect(2, beside([-500.0, 0.0, -500.0]), second);
    let said = table.heard(0);
    assert!(
        contains(&said, "Peach collected a star: 2 of 2."),
        "{said:?}"
    );
    assert!(
        contains(&said, "The runners collected 2 stars: the runners win!"),
        "{said:?}"
    );
    assert!(
        contains(&said, "Stars, 2 of 2: Luigi 1, Peach 1."),
        "{said:?}"
    );
    assert_eq!(hunt(&table, 0), None);
}

/// A hit that kills a runner costs one life: the death that follows as the game takes him
/// out is the hit's. A death of his own after that costs one.
#[test]
fn a_death_soon_after_a_hit_costs_no_second_life() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    start_and_hunt(&mut table, "/hunt Luigi 3 lives", 3);
    table.hit(0, 1);
    assert!(contains(
        &table.heard(2),
        "Mario hit Luigi, who lost a life: 2 left."
    ));
    table.pass(Duration::from_secs(5));
    table.die(1);
    table.settle();
    let said = table.heard(2);
    assert!(!contains(&said, "lost a life"), "{said:?}");
    table.pass(Duration::from_secs(5));
    table.die(1);
    table.settle();
    let said = table.heard(2);
    assert!(
        contains(&said, "Luigi died and lost a life: 1 left."),
        "{said:?}"
    );
}

/// A runner named may be at a menu: the hunt begins as long as someone in a level hunts, and
/// a refusal counts those who could hunt, not those named.
#[test]
fn a_runner_named_at_a_menu_leaves_the_others_in_a_level_to_hunt() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.put(2, None);
    table.settle();
    table.say(0, "/hunt Luigi, Peach 3 runners");
    let said = table.heard(0);
    assert!(
        contains(
            &said,
            "Only 1 player in a level could hunt, and someone must: at most 2 can run."
        ),
        "{said:?}"
    );
    table.say(0, "/hunt Luigi, Peach");
    let told = hunt(&table, 0);
    assert!(
        told.is_some_and(|hunt| hunt.runners == [id(1), id(2)].into_iter().collect()
            && hunt.hunters == [id(0)].into_iter().collect()),
        "{told:?}"
    );
}

/// Of stars the server never saw before they were collected, one counts in each area during
/// a hunt: a bridge could claim any number there.
#[test]
fn one_star_the_server_never_saw_counts_in_each_area() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    start_and_hunt(&mut table, "/hunt Luigi, Peach 3 stars", 3);
    let place = (HOME.0, 2);
    table.collect(1, at(place, [0.0; 3]), star(place, 7, [0.0; 3]));
    assert!(contains(&table.heard(0), "Luigi collected a star: 1 of 3."));
    table.collect(2, at(place, [0.0; 3]), star(place, 8, [0.0; 3]));
    assert!(contains(
        &table.heard(2),
        "one counts in each area: not this one."
    ));
    assert!(!contains(&table.heard(0), "collected a star"));
    let other = (HOME.0, 3);
    table.collect(2, at(other, [0.0; 3]), star(other, 8, [0.0; 3]));
    assert!(contains(&table.heard(0), "Peach collected a star: 2 of 3."));
}

/// A star first reported during the hunt is the reporting bridge's word alone, seen first or
/// not: a bridge could report one seen where its Mario stands and then collect it. So of those,
/// one counts in each area, and a star known as the hunt began still counts after a flood of
/// such reports pushed it out of the session's record.
#[test]
fn stars_reported_during_the_hunt_count_as_ones_the_server_never_saw() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    let place = (HOME.0, 2);
    let real = star(place, 1, [-500.0, 0.0, -500.0]);
    table.put(2, Some(at(place, [0.0; 3])));
    table.settle();
    table.report(2, Sighting::Seen, real);
    start_and_hunt(&mut table, "/hunt Luigi, Peach 3 stars", 3);

    let here = [700.0, 0.0, 700.0];
    table.put(1, Some(at(place, here)));
    table.settle();
    for parameters in 100..140 {
        table.report(1, Sighting::Seen, star(place, parameters, here));
    }
    assert!(table.session.stars().known(&real).is_none(), "pushed out");
    table.collect(1, at(place, here), star(place, 100, here));
    assert!(contains(&table.heard(0), "Luigi collected a star: 1 of 3."));
    table.collect(1, at(place, here), star(place, 101, here));
    assert!(contains(
        &table.heard(1),
        "one counts in each area: not this one."
    ));
    assert!(!contains(&table.heard(0), "collected a star"));

    table.collect(2, at(place, [-500.0, 0.0, -500.0]), real);
    assert!(contains(&table.heard(0), "Peach collected a star: 2 of 3."));
}

/// Runners back keep their side and lives when no seat was kept for them: one with no name of
/// their own by the token they show, and one with their own name by that name, from where
/// they played, with no token.
#[test]
fn a_runner_back_by_their_token_alone_or_their_name_alone_still_runs() {
    let mut table = Table::new(&["Mario", "", "Peach"]);
    start_and_hunt(&mut table, "/hunt 1, Peach", 3);
    let token = table.tokens.get(&1).copied();
    table.leave(1, true);
    table.pass(Duration::from_secs(3));
    table.join_as(11, "", (None, token));
    table.put(11, Some(near(11)));
    table.settle();
    table.leave(2, true);
    table.pass(Duration::from_secs(3));
    table.join_as(12, "Peach", (None, None));
    table.put(12, Some(near(12)));
    table.settle();
    let said = table.heard(0);
    assert!(
        !contains(&said, "joins the hunt") && !contains(&said, "out of the game"),
        "{said:?}"
    );
    let roster = table.session.roster();
    let back = (roster.iter())
        .find(|entry| !["Mario", "Peach"].contains(&entry.name.as_str()))
        .map(|entry| entry.player);
    let (Some(back), Some(peach)) = (back, table.number_of("Peach")) else {
        unreachable!("both are listed");
    };
    let told = hunt(&table, 0);
    assert!(
        told.is_some_and(|hunt| hunt.runners.contains(back) && hunt.runners.contains(peach)),
        "{told:?}"
    );
}

/// A runner whose bridge says who they are only after the session listed them under a name of
/// its own, and the hunt took them for a newcomer, runs as before, and hunts no more.
#[test]
fn a_runner_back_who_introduces_themselves_late_runs_and_does_not_also_hunt() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach", "Yoshi"]);
    start_and_hunt(&mut table, "/hunt Luigi, Yoshi", 4);
    let token = table.tokens.get(&1).copied();
    table.leave(1, true);
    table.hello(11);
    table.put(11, Some(near(11)));
    table.pass(Duration::from_secs(5));
    table.introduce(11, "Luigi", (None, token));
    table.settle();
    let Some(luigi) = table.number_of("Luigi") else {
        unreachable!("Luigi is listed");
    };
    let told = hunt(&table, 0);
    assert!(
        told.is_some_and(|hunt| hunt.runners.contains(luigi) && !hunt.hunters.contains(luigi)),
        "{told:?}"
    );
    // Gone for good, nobody keeps the number for whoever is given it next.
    table.leave(11, false);
    table.join(12, "Toad");
    table.put(12, Some(near(12)));
    table.settle();
    let Some(joiner) = table.number_of("Toad") else {
        unreachable!("Toad is listed");
    };
    let told = hunt(&table, 0);
    assert!(
        told.is_some_and(|hunt| !hunt.runners.contains(joiner) && hunt.hunters.contains(joiner)),
        "{told:?}"
    );
}

/// A player who joins while a hunt is on hunts; once time is up, the hunters win.
#[test]
fn a_joiner_hunts_and_time_up_is_the_hunters_win() {
    let mut table = Table::new(&["Mario", "Luigi"]);
    start_and_hunt(&mut table, "/hunt Luigi 5m", 2);
    table.join(2, "Peach");
    table.put(2, Some(home(2)));
    table.settle();
    assert!(contains(
        &table.heard(0),
        "Peach joins the hunt as a hunter."
    ));
    assert!(contains(
        &table.heard(2),
        "A hunt is on: you hunt, in orange."
    ));
    assert!(hunt(&table, 0).is_some_and(|hunt| hunt.hunters.contains(id(2))));
    assert_eq!(table.worn(2), Some(seekers_outfit()));
    table.pass(Duration::from_mins(5));
    let said = table.heard(1);
    assert!(
        contains(
            &said,
            "Time is up, 0 of 3 stars collected: the hunters win!"
        ),
        "{said:?}"
    );
    assert_eq!(hunt(&table, 0), None);
    assert_ne!(table.worn(2), Some(outfit("orange")));
}
