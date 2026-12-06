//! Hide-and-seek through a session's own interface, at the games' test table
//! (`crate::mode::table`): packets in, ticks, and what goes out and is said.

use super::Start;
use crate::mode::table::{HOME, Table, at as at_place, contains, home, id, outfit};
use crate::mode::{AWAY_ALLOWED, TAG_HEIGHT, TAG_REACH, seekers_outfit};
use crate::{Event, HitRejection};
use b3313_protocol::{
    HideAndSeek as Told, Mode, Outfit, PLAYER_STATE_SIZE, Phase, PlayerState, Rule, Rules,
};
use std::time::Duration;

/// The level the tests play in.
const LEVEL: i16 = HOME.0;

/// A Mario at `position` in `area` of `level`.
fn at(level: i16, area: u8, position: [f32; 3]) -> PlayerState {
    at_place((level, area), position)
}

/// Where the player at `port` stands until a test moves them: a thousand units from each
/// other, far from touching.
fn apart(port: u16) -> PlayerState {
    home(port)
}

/// The game of hide-and-seek the player at `port` was last sent, if one.
fn game(table: &Table, port: u16) -> Option<Told> {
    match table.mode(port)? {
        Mode::HideAndSeek(game) => Some(game),
        Mode::Race(_) | Mode::Hunt(_) | Mode::WhereAmI(_) | Mode::Tag(_) => None,
    }
}

/// Starts a game with the host's `/hide` and lets the hiding time run out.
fn start_and_seek(table: &mut Table, line: &str, hiding: Duration) {
    table.say(0, line);
    table.pass(hiding);
    assert_eq!(game(table, 0).map(|game| game.phase), Some(Phase::Seeking));
    table.heard_by_all();
}

#[test]
fn only_the_host_starts_a_game_and_only_with_two_players_in_a_level() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.put(1, None);
    table.put(2, None);
    table.settle();
    table.say(1, "/hide");
    assert!(contains(
        &table.heard(1),
        "Only the host can start or end a game"
    ));
    table.say(0, "/hide");
    let said = table.heard(0);
    assert!(contains(&said, "needs two players in a level"), "{said:?}");
    assert_eq!(game(&table, 0), None);
    assert_eq!(
        table.modes.get(&0),
        Some(&None),
        "told that nothing is played"
    );

    // With two in a level, the seeker is one of them, never Peach at her menu.
    table.put(1, Some(apart(1)));
    table.settle();
    for _ in 0..8 {
        table.say(0, "/hide");
        let told = game(&table, 2).unwrap_or_else(|| unreachable!("a game began"));
        assert!(!told.seekers.contains(id(2)) && told.hiders.contains(id(2)));
        let seekers = [0, 1]
            .iter()
            .filter(|&&n| told.seekers.contains(id(n)))
            .count();
        assert_eq!(seekers, 1, "{told:?}");
        assert!(contains(&table.heard(2), "Hide-and-seek!"));
        table.say(1, "/endgame");
        assert!(game(&table, 0).is_some(), "only the host ends it");
        table.say(0, "/endgame");
        assert_eq!(game(&table, 0), None);
        assert!(contains(&table.heard(1), "Mario ended the game."));
    }
    table.say(0, "/endgame");
    assert!(contains(&table.heard(0), "No game is being played."));
}

/// One seeks among four players in a level, two among five, three among eleven; a seeker the
/// host names is one of them, and the rest are chosen among those in a level.
#[test]
fn more_seek_first_as_more_play_and_one_named_is_among_them() {
    let names = [
        "Mario", "Luigi", "Peach", "Toad", "Yoshi", "Wario", "Daisy", "Boo", "Koopa", "Bob",
        "Lakitu", "Goomba",
    ];
    let seekers = |count: usize, line: &str| -> Option<Told> {
        let playing = names.get(..count).unwrap_or_default();
        let mut table = Table::new(playing);
        table.say(0, line);
        game(&table, 0)
    };
    for (count, wanted) in [(4, 1), (5, 2), (10, 2), (11, 3), (12, 3)] {
        let told = seekers(count, "/hide").unwrap_or_else(|| unreachable!("a game began"));
        let numbers = 0..u8::try_from(count).unwrap_or_default();
        let seeking = numbers.filter(|&n| told.seekers.contains(id(n))).count();
        assert_eq!(seeking, wanted, "{count} players: {told:?}");
    }
    for _ in 0..6 {
        let told = seekers(5, "/hide Peach").unwrap_or_else(|| unreachable!("a game began"));
        assert!(told.seekers.contains(id(2)), "{told:?}");
        let seeking = (0..5).filter(|&n| told.seekers.contains(id(n))).count();
        assert_eq!(seeking, 2, "{told:?}");
    }

    // Toad at his menu is never chosen.
    let mut table = Table::new(names.get(..5).unwrap_or_default());
    table.put(3, None);
    table.put(4, None);
    table.settle();
    table.put(4, Some(apart(4)));
    table.join(5, "Wario");
    table.settle();
    for _ in 0..8 {
        table.say(0, "/hide");
        let told = game(&table, 0).unwrap_or_else(|| unreachable!("a game began"));
        assert!(told.hiders.contains(id(3)), "{told:?}");
        table.say(0, "/endgame");
    }
    let said = table.heard(1);
    assert!(contains(&said, " seek, in orange;"), "{said:?}");
}

#[test]
fn the_seekers_are_held_and_counted_down_while_the_hiders_hide_then_seek() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/hide Mario");
    let told = game(&table, 1).unwrap_or_else(|| unreachable!("a game began"));
    assert_eq!(told.phase, Phase::Hiding);
    // As it was sent at the start, which the resends a second apart bring down after.
    assert!((27..=30).contains(&told.seconds_left), "{told:?}");
    assert!(told.seekers.contains(id(0)) && told.hiders.contains(id(1)));
    assert!(contains(
        &table.heard(0),
        "You seek: your Mario is held still for 30 s"
    ));
    assert!(contains(&table.heard(1), "Hide!"));
    // Warps are off for everyone while the game runs.
    let warps_off = Rules::ALLOWED.with(Rule::Warps, false);
    assert_eq!(table.rules.get(&1), Some(&warps_off));

    table.pass(Duration::from_secs(11));
    let said = table.heard(0);
    assert!(contains(&said, "Seeking begins in 20 s."), "{said:?}");
    assert!(table.heard(1).is_empty(), "the hiders are not counted down");
    // Sent again as it runs down, so a bridge that missed the first still holds its seeker.
    let left = game(&table, 0).map(|game| game.seconds_left);
    assert!(left.is_some_and(|left| left <= 20), "{left:?}");
    table.pass(Duration::from_secs(19));
    assert_eq!(game(&table, 0).map(|game| game.phase), Some(Phase::Seeking));
    let said = table.heard(1);
    assert!(
        contains(&said, "Ready or not: seek! 3 min to find 2 hiders."),
        "{said:?}"
    );
}

/// A seeker finds a hider by touching them, as the server's own latest states of the two
/// say: not from a little too far, not across areas, not a hider with no Mario in a level,
/// and not while the hiders hide.
#[test]
fn a_hider_is_found_by_a_seekers_touch_by_the_servers_own_states_alone() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/hide Mario 10s");
    let mario = at(LEVEL, 1, [0.0, 0.0, 0.0]);
    table.put(0, Some(mario));
    table.put(1, Some(at(LEVEL, 1, [50.0, 0.0, 0.0])));
    table.pass(Duration::from_secs(5));
    assert!(
        game(&table, 0).is_some_and(|game| game.hiders.contains(id(1))),
        "not while hiding"
    );
    table.pass(Duration::from_secs(5));
    // Luigi, touched as seeking begins, is found at once.
    let said = table.heard(2);
    assert!(
        contains(
            &said,
            "Mario found Luigi! Luigi seeks now; 1 player is still hiding."
        ),
        "{said:?}"
    );

    let near = |x: f32, y: f32, area: u8| Some(at(LEVEL, area, [x, y, 0.0]));
    // Luigi, who seeks now, out of the way.
    table.put(1, near(-500.0, 0.0, 1));
    for (place, why) in [
        (near(TAG_REACH + 10.0, 0.0, 1), "a little too far"),
        (near(0.0, TAG_HEIGHT + 10.0, 1), "far above"),
        (near(50.0, 0.0, 2), "in another area"),
    ] {
        table.put(2, place);
        table.pass(Duration::from_secs(1));
        assert!(
            game(&table, 0).is_some_and(|game| game.hiders.contains(id(2))),
            "{why}"
        );
    }
    // At a menu where she stood.
    table.put(2, near(50.0, 0.0, 1));
    table.put(2, None);
    table.pass(Duration::from_secs(1));
    assert!(
        game(&table, 0).is_some_and(|game| game.hiders.contains(id(2))),
        "away"
    );
    // Back, and touched by Luigi.
    table.put(2, near(-560.0, 100.0, 1));
    table.pass(Duration::from_secs(1));
    let said = table.heard(0);
    assert!(contains(&said, "Luigi found Peach!"), "{said:?}");
    assert!(
        contains(&said, "Everyone was found: the seekers win!"),
        "{said:?}"
    );
    let found = said.iter().find(|line| line.starts_with("Found:"));
    let found = found.map_or("", String::as_str);
    let (luigi, peach) = (
        found.find("Luigi by Mario at 0:0"),
        found.find("Peach by Luigi at 0:"),
    );
    assert!(
        luigi.is_some() && peach.is_some() && luigi < peach,
        "in order: {found}"
    );
    assert_eq!(game(&table, 0), None);
    assert_eq!(table.rules.get(&1), Some(&Rules::ALLOWED), "warps back");
}

/// A seeker's hit that lands on a hider while seeking finds them as a touch does, from
/// farther than a touch reaches; a hider's hit on a seeker finds nobody.
#[test]
fn a_seekers_hit_that_lands_on_a_hider_finds_them() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    start_and_seek(&mut table, "/hide Mario 10s", Duration::from_secs(10));
    // Beyond a touch, within a punch's reach as the server allows it.
    table.put(0, Some(at(LEVEL, 1, [0.0, 0.0, 0.0])));
    table.put(1, Some(at(LEVEL, 1, [TAG_REACH + 60.0, 0.0, 0.0])));
    table.settle();
    table.hit(1, 0);
    assert!(game(&table, 0).is_some_and(|game| game.hiders.contains(id(1))));
    assert!(
        table
            .events
            .iter()
            .any(|event| matches!(event, Event::Hit { .. })),
        "the hit landed: {:?}",
        table.events
    );
    table.hit(0, 1);
    let said = table.heard(2);
    assert!(
        contains(&said, "Mario found Luigi! Luigi seeks now;"),
        "{said:?}"
    );
    assert!(game(&table, 0).is_some_and(|game| game.seekers.contains(id(1))));
}

/// With the session's hits turned off, a seeker's hit on a hider still finds them, and no
/// other hit lands: not a hider's on a seeker, nor one between two hiders.
#[test]
fn with_hits_off_only_a_seekers_hit_on_a_hider_lands() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/forbid hits");
    start_and_seek(&mut table, "/hide Mario 10s", Duration::from_secs(10));
    // Beyond a touch of one another, within a punch's reach as the server allows it.
    let beyond = TAG_REACH + 60.0;
    for (port, x) in [(0, 0.0), (1, beyond), (2, -beyond)] {
        table.put(port, Some(at(LEVEL, 1, [x, 0.0, 0.0])));
    }
    table.settle();
    for (attacker, target) in [(1, 0), (1, 2)] {
        table.hit(attacker, target);
        assert!(!table.a_hit_landed(), "{attacker} on {target}");
    }
    table.hit(0, 1);
    assert!(table.a_hit_landed());
    assert!(game(&table, 0).is_some_and(|game| game.seekers.contains(id(1))));
}

/// A hider who dies is forgiven once, and told so; dying again, they seek. A seeker's deaths
/// change nothing, and the last hider's ends the game.
#[test]
fn a_hiders_first_death_is_forgiven_and_the_second_makes_them_seek() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    start_and_seek(&mut table, "/hide Mario 10s", Duration::from_secs(10));
    table.die(1);
    table.settle();
    assert!(contains(
        &table.heard(1),
        "Your first death is forgiven: die again and you seek."
    ));
    assert!(table.heard(2).is_empty(), "nobody else is told");
    assert!(game(&table, 0).is_some_and(|game| game.hiders.contains(id(1))));
    table.die(0);
    table.settle();
    assert!(game(&table, 0).is_some_and(|game| game.seekers.contains(id(0))));
    table.die(1);
    table.settle();
    let said = table.heard(2);
    assert!(
        contains(&said, "Luigi died and seeks now; 1 player is still hiding."),
        "{said:?}"
    );
    assert_eq!(table.worn(1), Some(seekers_outfit()));
    // Peach's first is forgiven too, her own; the second ends the game.
    table.die(2);
    table.settle();
    table.die(2);
    table.settle();
    let said = table.heard(0);
    assert!(contains(&said, "Peach died, the last hider."), "{said:?}");
    assert!(
        contains(&said, "The last hider died: the seekers win!"),
        "{said:?}"
    );
    assert!(!contains(&said, "Everyone was found"), "{said:?}");
}

#[test]
fn a_found_hider_seeks_in_the_seekers_outfit_and_everyone_wears_their_own_after() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    let orange = seekers_outfit();
    // Peach chose orange herself; Luigi wears what his number gives.
    table.say(2, "/color orange");
    table.heard_by_all();
    table.say(0, "/hide Mario 10s");
    assert_eq!(table.worn(0), Some(orange));
    let (luigi, peach) = (table.worn(1), table.worn(2));
    assert_eq!(luigi, Some(Outfit::of_player(id(1))));
    assert!(
        peach.is_some_and(|worn| worn != orange && Some(worn) != luigi),
        "{peach:?}"
    );
    // Nobody else may choose it meanwhile; a seeker's choice is theirs after.
    table.say(1, "/color orange");
    assert!(contains(
        &table.heard(1),
        "Seekers wear orange while the game runs"
    ));
    table.say(0, "/color blue");
    assert!(contains(
        &table.heard(0),
        "You wear blue once the game ends"
    ));
    assert_eq!(table.worn(0), Some(orange));

    table.pass(Duration::from_secs(10));
    table.put(0, Some(at(LEVEL, 1, [0.0, 0.0, 0.0])));
    table.put(1, Some(at(LEVEL, 1, [70.0, 0.0, 0.0])));
    table.pass(Duration::from_secs(1));
    assert_eq!(table.worn(1), Some(orange), "Luigi seeks now");
    table.say(0, "/endgame");
    assert_eq!(table.worn(0), Some(outfit("blue")));
    assert_eq!(table.worn(1), luigi);
    assert_eq!(table.worn(2), Some(orange));
}

/// Players lost and back within the window keep their side and, after, their own outfit;
/// one who joins while the game is played seeks.
#[test]
fn a_player_back_keeps_their_side_and_a_newcomer_seeks() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/hide Mario 10s");
    for (port, back_at) in [(0, 10), (1, 11)] {
        let token = table.tokens.get(&port).copied();
        table.leave(port, true);
        table.pass(Duration::from_secs(3));
        let name = ["Mario", "Luigi"]
            .get(usize::from(port))
            .copied()
            .unwrap_or_default();
        table.join_as(back_at, name, (None, token));
        table.put(back_at, Some(apart(back_at)));
        table.settle();
    }
    table.join(12, "Toad");
    table.put(12, Some(apart(12)));
    table.settle();
    let said = table.heard(2);
    assert!(
        contains(&said, "Toad joins the game as a seeker."),
        "{said:?}"
    );
    assert!(
        !contains(&said, "Mario joins") && !contains(&said, "Luigi joins"),
        "{said:?}"
    );
    let sides = game(&table, 2).unwrap_or_else(|| unreachable!("a game is played"));
    let (Some(mario), Some(luigi), Some(toad)) = (
        table.number_of("Mario"),
        table.number_of("Luigi"),
        table.number_of("Toad"),
    ) else {
        unreachable!("all three are listed");
    };
    assert!(
        sides.seekers.contains(mario) && sides.seekers.contains(toad),
        "{sides:?}"
    );
    assert!(sides.hiders.contains(luigi), "{sides:?}");
    assert_eq!(table.worn(mario.get()), Some(seekers_outfit()));
    // Mario, the host, plays from port 10 now.
    table.say(10, "/endgame");
    // A player of the session keeps it in its own: Mario is red again.
    assert_eq!(table.worn(mario.get()), Some(outfit("red")));
}

/// A hider whose bridge says who they are only after the session listed them under a name of
/// its own, and the game took them for a newcomer, hides as before, and seeks no more.
#[test]
fn a_hider_back_who_introduces_themselves_late_hides_and_does_not_also_seek() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/hide Mario 10s");
    let token = table.tokens.get(&1).copied();
    table.leave(1, true);
    table.hello(11);
    table.put(11, Some(apart(11)));
    table.pass(Duration::from_secs(5));
    table.introduce(11, "Luigi", (None, token));
    table.settle();
    let Some(luigi) = table.number_of("Luigi") else {
        unreachable!("Luigi is listed");
    };
    let sides = game(&table, 0).unwrap_or_else(|| unreachable!("a game is played"));
    assert!(
        sides.hiders.contains(luigi) && !sides.seekers.contains(luigi),
        "{sides:?}"
    );
    // Gone for good, they are left on neither side: the number is nobody's in the game.
    table.leave(11, false);
    table.settle();
    let sides = game(&table, 0).unwrap_or_else(|| unreachable!("a game is played"));
    assert!(!sides.seekers.contains(luigi), "{sides:?}");
}

/// The number the session gave whoever is listed under none of `names`, if one.
fn number_of_another(table: &Table, names: &[&str]) -> Option<b3313_protocol::PlayerId> {
    let roster = table.session.roster();
    let other = roster
        .iter()
        .find(|entry| !names.contains(&entry.name.as_str()));
    other.map(|entry| entry.player)
}

/// Players back keep their side as well when they come back with no seat kept for them: one
/// with no name of their own by the token they show, and one with their own name by that name,
/// from where they played, with no token.
#[test]
fn a_player_back_by_their_token_alone_or_their_name_alone_keeps_their_side() {
    let mut table = Table::new(&["Mario", "", "Peach"]);
    table.say(0, "/hide Mario 10s");
    let token = table.tokens.get(&1).copied();
    table.leave(1, true);
    table.pass(Duration::from_secs(3));
    table.join_as(11, "", (None, token));
    table.put(11, Some(apart(11)));
    table.settle();
    table.leave(2, true);
    table.pass(Duration::from_secs(3));
    table.join_as(12, "Peach", (None, None));
    table.put(12, Some(apart(12)));
    table.settle();
    let said = table.heard(0);
    assert!(
        !contains(&said, "joins the game") && !contains(&said, "out of the game"),
        "{said:?}"
    );
    let sides = game(&table, 0).unwrap_or_else(|| unreachable!("a game is played"));
    let (Some(back), Some(peach)) = (
        number_of_another(&table, &["Mario", "Peach"]),
        table.number_of("Peach"),
    ) else {
        unreachable!("both are listed");
    };
    assert!(
        sides.hiders.contains(back) && sides.hiders.contains(peach),
        "{sides:?}"
    );
}

/// A hider whose side the game does not know yet, as one let in who has not said who they
/// are, is kept from a seeker as a hider is.
#[test]
fn a_player_of_no_side_yet_is_kept_from_a_seeker_as_a_hider_is() {
    let mut table = Table::new(&["Mario", "Luigi"]);
    start_and_seek(&mut table, "/hide Mario 10s", Duration::from_secs(10));
    table.hello(5);
    table.put(5, Some(at(LEVEL, 2, [0.0, 0.0, 0.0])));
    table.states.clear();
    for _ in 0..30 {
        table.step(crate::TICK_INTERVAL);
    }
    let newcomer = (table.states.keys())
        .find(|&&(port, player)| port == 0 && player != id(1))
        .map(|&(_, player)| player);
    let newcomer = newcomer.unwrap_or_else(|| unreachable!("Mario was sent the newcomer"));
    let sent = table.states_of(0, newcomer.get());
    let nowhere = [0; PLAYER_STATE_SIZE];
    let vitals = b3313_protocol::Vitals::HEALTH_AT;
    assert!(
        (sent.iter()).all(|state| state.get(..vitals) == nowhere.get(..vitals)),
        "{sent:?}"
    );
}

/// A game whose last hider leaves for good after others were found is the seekers' win; one
/// where time is up with no hider lasting is too.
#[test]
fn the_seekers_win_when_the_last_hider_leaves_after_a_find_or_nobody_lasts() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    start_and_seek(&mut table, "/hide Mario 10s", Duration::from_secs(10));
    table.put(0, Some(at(LEVEL, 1, [0.0, 0.0, 0.0])));
    table.put(1, Some(at(LEVEL, 1, [TAG_REACH + 60.0, 0.0, 0.0])));
    table.settle();
    table.hit(0, 1);
    table.leave(2, false);
    table.settle();
    let said = table.heard(0);
    assert!(
        contains(&said, "Nobody is left hiding: the seekers win!"),
        "{said:?}"
    );
    assert!(!contains(&said, "Everyone was found"), "{said:?}");

    let mut table = Table::new(&["Mario", "Luigi"]);
    start_and_seek(&mut table, "/hide Mario 10s 1m", Duration::from_secs(10));
    table.put(1, None);
    table.pass(Duration::from_mins(1));
    let said = table.heard(0);
    assert!(
        contains(&said, "Nobody lasted: the seekers win."),
        "{said:?}"
    );
}

#[test]
fn a_game_ends_when_its_last_hider_or_last_seeker_leaves_for_good() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/hide Mario 10s");
    table.leave(2, false);
    table.settle();
    assert!(game(&table, 0).is_some(), "Luigi still hides");
    table.leave(1, false);
    table.settle();
    let said = table.heard(0);
    assert!(
        contains(&said, "Luigi is out of the game: they left."),
        "{said:?}"
    );
    assert!(
        contains(&said, "Nobody is left hiding: the game is over."),
        "{said:?}"
    );
    assert_eq!(game(&table, 0), None);

    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/hide Luigi 10s");
    table.leave(1, false);
    table.settle();
    let said = table.heard(0);
    assert!(
        contains(&said, "No seeker is left: the game is over."),
        "{said:?}"
    );
    assert!(
        contains(&said, "Lasted, and win: Mario, Peach."),
        "{said:?}"
    );
}

#[test]
fn time_up_names_those_who_lasted_and_not_one_away_too_long() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    start_and_seek(&mut table, "/hide Mario 10s 1m", Duration::from_secs(10));
    table.put(2, None);
    table.pass(AWAY_ALLOWED + Duration::from_secs(2));
    table.put(2, Some(apart(2)));
    table.pass(Duration::from_secs(30));
    let said = table.heard(1);
    assert!(contains(&said, "Time is up!"), "{said:?}");
    assert!(contains(&said, "Lasted, and win: Luigi."), "{said:?}");
    assert!(
        contains(&said, "Away too long to count: Peach."),
        "{said:?}"
    );
    assert!(
        contains(&said, "Everyone wears their own colors again."),
        "{said:?}"
    );
    assert!(
        table
            .events
            .iter()
            .any(|event| matches!(event, Event::Game(line) if line == "Time is up!"))
    );
}

/// A seeker is sent where a hider is only in their own area while seeking, and a place that is
/// nowhere otherwise, no oftener than of a player elsewhere; a hider is sent everyone.
#[test]
fn a_seeker_is_sent_a_hiders_place_only_in_their_own_area_while_seeking() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    let (mario, luigi, peach) = (
        at(LEVEL, 1, [0.0, 0.0, 0.0]),
        at(LEVEL, 1, [600.0, 0.0, 0.0]),
        at(LEVEL, 2, [0.0, 0.0, 0.0]),
    );
    for (port, state) in [(0, mario), (1, luigi), (2, peach)] {
        table.put(port, Some(state));
    }
    table.say(0, "/hide Mario 10s");
    let nowhere = [0; PLAYER_STATE_SIZE];
    // What a player is sent of another, as their bridge wrote it: but for the vitals, which
    // the table's bridges fill in.
    let without_vitals = |mut state: PlayerState| {
        for byte in state
            .get_mut(b3313_protocol::Vitals::HEALTH_AT..)
            .into_iter()
            .flatten()
        {
            *byte = 0;
        }
        state
    };
    let is = |states: &[PlayerState], wanted: PlayerState| {
        states.iter().all(|&state| without_vitals(state) == wanted)
    };
    // A second's ticks, so that each far update has come.
    let second = |table: &mut Table| {
        table.states.clear();
        for _ in 0..30 {
            table.step(crate::TICK_INTERVAL);
        }
    };
    second(&mut table);
    let of_luigi = table.states_of(0, 1);
    assert!(!of_luigi.is_empty() && is(&of_luigi, nowhere));
    assert!(
        of_luigi.len() <= 2,
        "as seldom as one elsewhere: {}",
        of_luigi.len()
    );
    assert!(is(&table.states_of(0, 2), nowhere));
    assert!(is(&table.states_of(1, 0), mario), "hiders see seekers");
    assert!(is(&table.states_of(2, 1), luigi), "and each other");

    table.pass(Duration::from_secs(10));
    second(&mut table);
    let of_luigi = table.states_of(0, 1);
    assert!(of_luigi.len() >= 25 && is(&of_luigi, luigi));
    let of_peach = table.states_of(0, 2);
    assert!(!of_peach.is_empty() && is(&of_peach, nowhere));
}

#[test]
fn a_hider_may_not_ping_and_no_hit_lands_across_sides_while_the_hiders_hide() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.put(1, Some(at(LEVEL, 1, [50.0, 0.0, 0.0])));
    table.put(0, Some(at(LEVEL, 1, [0.0, 0.0, 0.0])));
    table.settle();
    table.say(0, "/hide Mario 10s");
    table.heard_by_all();
    table.say(1, "/ping");
    assert!(contains(
        &table.heard(1),
        "You hide: /ping would show the seekers where you are."
    ));
    assert_eq!(
        table.heard(0),
        Vec::<String>::new(),
        "Mario is told nothing of it"
    );
    table.say(0, "/ping");
    assert!(contains(&table.heard(1), "Mario pinged where they are."));

    table.hit(1, 0);
    let refused = HitRejection::Game;
    let is_refused =
        |event: &Event| matches!(event, Event::HitRejected { reason, .. } if *reason == refused);
    assert!(table.events.iter().any(is_refused), "{:?}", table.events);
    table.pass(Duration::from_secs(10));
    table.events.clear();
    table.hit(1, 0);
    assert!(
        table
            .events
            .iter()
            .any(|event| matches!(event, Event::Hit { .. }))
    );
}

/// The host's own choice of rules is theirs throughout: what they change during a game holds
/// after it, while warps stay off until it ends.
#[test]
fn warps_are_off_while_a_game_runs_and_the_hosts_own_rules_come_back_after() {
    let mut table = Table::new(&["Mario", "Luigi"]);
    table.say(0, "/forbid bots");
    table.say(0, "/hide 10s");
    let bots_off = Rules::ALLOWED.with(Rule::Bots, false);
    assert_eq!(
        table.rules.get(&1),
        Some(&bots_off.with(Rule::Warps, false))
    );
    table.heard_by_all();
    table.say(0, "/rules");
    let said = table.heard(0);
    assert!(
        contains(
            &said,
            "A game is being played: warps are off until it ends."
        ),
        "{said:?}"
    );
    table.say(0, "/forbid warps");
    table.say(0, "/allow warps");
    assert!(contains(
        &table.heard(1),
        "Warps stay off until the game being played ends."
    ));
    table.say(0, "/allow bots");
    table.say(0, "/forbid warps");
    table.say(0, "/endgame");
    assert_eq!(
        table.rules.get(&1),
        Some(&Rules::ALLOWED.with(Rule::Warps, false))
    );
    assert_eq!(
        table.session.rules(),
        Rules::ALLOWED.with(Rule::Warps, false)
    );
}

#[test]
fn the_servers_owner_starts_and_ends_a_game_as_the_host_does() {
    let mut table = Table::new(&["Mario", "Luigi"]);
    let start = Start::parse("Luigi 20s 2m").unwrap_or_else(|why| unreachable!("{why}"));
    assert_eq!(
        table.session.start_hide_and_seek(&start, None, table.now),
        Ok(())
    );
    let again = table.session.start_hide_and_seek(&start, None, table.now);
    assert!(again.is_err_and(|why| why.contains("A game is being played")));
    table.settle();
    assert!(game(&table, 0).is_some_and(|game| game.seekers.contains(id(1))));
    let started = Event::Game("The server's owner started hide-and-seek.".to_owned());
    assert!(table.events.contains(&started), "{:?}", table.events);
    assert_eq!(table.session.end_game(None, table.now), Ok(()));
    table.settle();
    let said = table.heard(0);
    assert!(
        contains(&said, "The server's owner ended the game."),
        "{said:?}"
    );
    assert!(contains(&said, "Still hiding: Mario."), "{said:?}");
    let none = table.session.end_game(None, table.now);
    assert_eq!(none, Err("No game is being played.".to_owned()));
}
