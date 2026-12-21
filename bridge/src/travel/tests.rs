use super::warping::node_into;
use super::{
    A_BUTTON, BRIDGE_COMMANDS, COMMANDS_HELP, ENTER_LIMIT, ENTER_PRESS_EVERY, EXIT_PATIENCE,
    GIVE_UP_AFTER, Moves, Order, Origin, Other, Report, START_BUTTON, Seen, Travel,
    WARP_AGAIN_AFTER, WARP_LIMIT, command, find_again, stick_toward,
};
use crate::game::{Area, GamePosition, Mario, PAINTING_ENTRY_NODE, WarpNode};
use crate::mailbox::HeldPad;
use b3313_protocol::PlayerId;
use std::io;
use std::time::{Duration, Instant};

/// What travel did to a game, and the areas that game's level has.
#[derive(Default)]
struct Record {
    areas: Vec<Area>,
    done: Vec<String>,
    held: Vec<HeldPad>,
}

impl Moves for Record {
    fn areas(&mut self) -> io::Result<Vec<Area>> {
        Ok(self.areas.clone())
    }

    fn start_level(&mut self, level: i16) -> io::Result<()> {
        self.done.push(format!("start {level}"));
        Ok(())
    }

    fn warp(&mut self, level: u8, area: u8, node: u8) -> io::Result<()> {
        self.done
            .push(format!("warp {level}-{area} node {node:#x}"));
        Ok(())
    }

    fn teleport(&mut self, to: GamePosition) -> io::Result<()> {
        let to = to.get();
        self.done
            .push(format!("teleport {:.0} {:.0} {:.0}", to[0], to[1], to[2]));
        Ok(())
    }

    fn hold(&mut self, pad: HeldPad) -> io::Result<()> {
        self.held.push(pad);
        Ok(())
    }
}

/// Gives `travel` an order it must take.
fn send(
    travel: &mut Travel,
    order: Order,
    origin: Origin,
    seen: &Seen<'_>,
    record: &mut Record,
) -> io::Result<()> {
    let (started, _) = travel.order(order, origin, seen, record)?;
    assert!(started.is_ok(), "{started:?}");
    Ok(())
}

fn mario_at(position: [f32; 3]) -> Mario {
    Mario {
        position,
        velocity: [0.0; 3],
        forward_speed: 0.0,
        yaw: 0,
        action: 0,
        health: 0x880,
        coins: 0,
        stars: 0,
        lives: 4,
        camera_yaw: Some(0),
        floor: None,
    }
}

fn seen(now: Instant, place: (i16, u8), loads: u32, at: [f32; 3], others: &[Other]) -> Seen<'_> {
    Seen {
        now,
        playing: true,
        in_level: true,
        paused: false,
        place,
        area_loads: loads,
        mario: mario_at(at),
        others,
        game: 1,
    }
}

/// Another player, facing +Z, so that behind them is toward -Z.
fn other(name: &str, place: (i16, u8), position: [f32; 3]) -> Other {
    Other {
        player: PlayerId::new(2).unwrap_or_else(|| unreachable!()),
        name: name.to_owned(),
        place,
        position,
        yaw: 0,
    }
}

fn numbered(number: u8, name: &str) -> Other {
    Other {
        player: PlayerId::new(number).unwrap_or_else(|| unreachable!()),
        ..other(name, (9, 1), [0.0; 3])
    }
}

/// Paused, pressing A would choose in the pause menu for the player, as to leave the course.
#[test]
fn the_help_names_every_command_the_bridge_reads() {
    for (name, about) in BRIDGE_COMMANDS {
        assert!(COMMANDS_HELP.contains(&format!("/{name}")), "/{name}");
        assert!(!about.is_empty(), "/{name}");
    }
}

#[test]
fn an_order_in_a_paused_game_is_refused_and_stop_is_not() -> io::Result<()> {
    let now = Instant::now();
    let paused = Seen {
        playing: false,
        paused: true,
        ..seen(now, (9, 1), 3, [0.0; 3], &[])
    };
    let mut record = Record::default();
    let mut travel = Travel::default();
    let warp = Order::Warp {
        level: 6,
        area: None,
    };
    let (result, _) = travel.order(warp, Origin::Chat, &paused, &mut record)?;
    assert!(result.is_err_and(|why| why.contains("paused")));
    assert_eq!(travel.doing(), None);
    let (stopped, _) = travel.order(Order::Stop, Origin::Chat, &paused, &mut record)?;
    assert!(stopped.is_ok());
    Ok(())
}

/// The bridge carries these out itself and never sends them on, so a command the server
/// came to have by one of these names would never reach it from any game.
#[test]
fn the_bridges_own_commands_are_none_of_the_servers() {
    for line in [
        "/warp 9 1",
        "/goto Luigi",
        "/follow Luigi",
        "/stop",
        "/map",
        "/track Luigi",
        "/track",
    ] {
        let answer = b3313_server::commands::read(line);
        assert!(
            answer.is_err_and(|why| why.contains("is not a command")),
            "{line}"
        );
    }
    assert!(command("/stop").is_some());
}

#[test]
fn an_order_goes_after_its_player_by_name_once_their_number_is_another_s() {
    let number = |n| PlayerId::new(n).unwrap_or_else(|| unreachable!());
    let mut player = number(2);
    // Back after the server restarted, Wario first: he has 2, and Luigi is not here yet.
    let others = [numbered(2, "Wario")];
    assert!(find_again(&others, &mut player, "Luigi").is_none());

    // Luigi is back, as 5.
    let others = [numbered(2, "Wario"), numbered(5, "Luigi")];
    let found = find_again(&others, &mut player, "Luigi").map(|other| other.player);
    assert_eq!(found, Some(number(5)));
    assert_eq!(player, number(5), "and kept for the turns after");
}

/// An area with these warp nodes, each of which Mario can arrive by unless it is one of
/// the level script's ways out, which have no object.
fn area(index: u8, nodes: &[u8]) -> Area {
    Area {
        index,
        nodes: nodes
            .iter()
            .map(|&id| WarpNode {
                id,
                to_level: 6,
                to_area: 1,
                to_node: 0x0A,
                position: None,
                arrives: id < 0xF0,
            })
            .collect(),
        instant: Vec::new(),
    }
}

/// The paintings' node is in an area's list whether or not the level places anything for
/// it; Mario arriving by one with no object stops the game.
#[test]
fn a_warp_never_arrives_by_a_node_without_an_object() {
    let mut bare = area(6, &[0xF0, 0x05, 0x03, PAINTING_ENTRY_NODE]);
    for node in &mut bare.nodes {
        node.arrives = node.id == 0x03;
    }
    let whole = area(1, &[0xF0, 0x05, PAINTING_ENTRY_NODE]);
    let mut none = area(11, &[0xF0, PAINTING_ENTRY_NODE]);
    for node in &mut none.nodes {
        node.arrives = false;
    }
    let areas = [whole, bare, none];
    assert_eq!(node_into(&areas, 6, 1), Ok(PAINTING_ENTRY_NODE));
    assert_eq!(node_into(&areas, 6, 6), Ok(0x03));
    let refused = node_into(&areas, 6, 11);
    assert!(
        refused.as_ref().is_err_and(|why| why.contains("no way in")),
        "{refused:?}"
    );
}

#[test]
fn the_chat_commands_are_taken_and_others_left_for_the_server() {
    assert_eq!(
        command("/warp 9"),
        Some(Ok(Order::Warp {
            level: 9,
            area: None
        }))
    );
    assert_eq!(
        command("/WARP 9 2"),
        Some(Ok(Order::Warp {
            level: 9,
            area: Some(2)
        }))
    );
    assert_eq!(
        command("/goto Big Luigi"),
        Some(Ok(Order::Goto("Big Luigi".into())))
    );
    assert_eq!(command("/follow lu"), Some(Ok(Order::Follow("lu".into()))));
    assert_eq!(command("/stop"), Some(Ok(Order::Stop)));
    for wrong in [
        "/warp",
        "/warp nine",
        "/warp 9 2 3",
        "/warp 40",
        "/warp 9 16",
        "/goto",
    ] {
        assert!(matches!(command(wrong), Some(Err(_))), "{wrong}");
    }
    // The title screen is a level by its number, and no level to play in.
    assert_eq!(
        command("/warp 1"),
        Some(Err(
            "Level 1 is the title screen, not a level to play in.".into()
        ))
    );
    assert!(!super::warp_levels(1).contains(&1));
    assert!(super::warp_levels(1).contains(&9));
    // A bot is not told of a level its version of the game cannot start.
    assert!(!super::warp_levels(1).contains(&11));
    assert!(super::warp_levels(2).contains(&11));
    assert!(super::warp_levels(1).contains(&14));
    assert!(!super::warp_levels(3).contains(&14));
    assert_eq!(command("/kick Wario"), None);
    assert_eq!(command("hello /warp"), None);
    assert_eq!(command(""), None);
}

#[test]
fn the_stick_turns_with_the_camera() {
    let here = [0.0; 3];
    // The camera south of Mario looks north: away from it is up, and to its right is +X.
    assert_eq!(stick_toward(here, [0.0, 0.0, -500.0], 0), [0, 80]);
    assert_eq!(stick_toward(here, [500.0, 0.0, 0.0], 0), [80, 0]);
    assert_eq!(stick_toward(here, [0.0, 0.0, 500.0], 0), [0, -80]);
    // Turned a quarter, the camera east of Mario looks west: west is up.
    assert_eq!(stick_toward(here, [-500.0, 0.0, 0.0], 0x4000), [0, 80]);
    assert_eq!(stick_toward(here, here, 0x1234), [0, 0]);
}

#[test]
fn a_warp_to_another_level_starts_it_and_then_takes_the_area_by_a_node() -> io::Result<()> {
    let start = Instant::now();
    let mut record = Record {
        areas: vec![area(1, &[0x0A]), area(2, &[0xF0, 0x0B])],
        ..Record::default()
    };
    let mut travel = Travel::default();
    let order = Order::Warp {
        level: 9,
        area: Some(2),
    };
    let here = [0.0; 3];
    let (started, _) = travel.order(
        order,
        Origin::Chat,
        &seen(start, (6, 1), 3, here, &[]),
        &mut record,
    )?;
    assert_eq!(started.as_deref(), Ok("Warping to 9-2."));
    travel.step(&seen(start, (6, 1), 3, here, &[]), &mut record)?;
    assert_eq!(record.done, ["start 9"]);
    // The game is in level 9, area 1, where it starts: area 2 has no painting's way in, so
    // its first node with an object to arrive at; 0xF0, the level's way out after a star,
    // has none, and arriving by it stops the game.
    let then = start + Duration::from_secs(2);
    assert_eq!(
        travel.step(&seen(then, (9, 1), 4, here, &[]), &mut record)?,
        []
    );
    assert_eq!(record.done, ["start 9", "warp 9-2 node 0xb"]);
    assert_eq!(travel.take_reached(), None, "not there yet");
    let reports = travel.step(&seen(then, (9, 2), 5, here, &[]), &mut record)?;
    assert_eq!(
        reports,
        [Report {
            origin: Origin::Chat,
            done: true,
            words: "At 9-2.".into()
        }]
    );
    assert!(travel.doing().is_none());
    // A place a warp can take anyone to, said once.
    assert_eq!(travel.take_reached(), Some((9, 2)));
    assert_eq!(travel.take_reached(), None);
    Ok(())
}

/// One version's level 11 has Mario begin in an area it lacks, and starting it stops the
/// game; the others start it well.
#[test]
fn a_level_a_version_cannot_start_is_refused_in_it_and_gone_to_in_the_others() -> io::Result<()> {
    let start = Instant::now();
    let here = [0.0; 3];
    let order = || Order::Warp {
        level: 11,
        area: None,
    };
    let in_game = |game: u8, place: (i16, u8)| Seen {
        game,
        ..seen(start, place, 3, here, &[])
    };
    let mut record = Record::default();
    let mut travel = Travel::default();
    let (refused, _) = travel.order(order(), Origin::Chat, &in_game(1, (6, 1)), &mut record)?;
    assert!(
        refused.as_ref().is_err_and(|why| why.contains("painting")),
        "{refused:?}"
    );
    assert_eq!(record.done, [""; 0]);

    // An area that stops one version is refused in it, from inside its level too.
    let area_7 = || Order::Warp {
        level: 15,
        area: Some(7),
    };
    let (refused, _) = travel.order(area_7(), Origin::Chat, &in_game(2, (15, 1)), &mut record)?;
    assert!(
        refused.as_ref().is_err_and(|why| why.contains("Area 7")),
        "{refused:?}"
    );
    let (taken, _) = travel.order(area_7(), Origin::Chat, &in_game(3, (15, 1)), &mut record)?;
    assert_eq!(taken.as_deref(), Ok("Warping to 15-7."));
    let (stopped, _) =
        travel.order(Order::Stop, Origin::Chat, &in_game(3, (15, 1)), &mut record)?;
    assert!(stopped.is_ok(), "{stopped:?}");
    assert_eq!(record.done, [""; 0]);

    // Another version of the game starts it.
    let elsewhere = in_game(2, (6, 1));
    send(&mut travel, order(), Origin::Chat, &elsewhere, &mut record)?;
    travel.step(&elsewhere, &mut record)?;
    assert_eq!(record.done, ["start 11"]);

    // Following a player who walked into it would start it too: given up, with the reason.
    let mut record = Record::default();
    let mut travel = Travel::default();
    let there = [other("Luigi", (11, 1), here)];
    let follower = Seen {
        game: 1,
        ..seen(start, (6, 1), 3, here, &there)
    };
    let goto = Order::Goto("Luigi".to_owned());
    send(&mut travel, goto, Origin::Chat, &follower, &mut record)?;
    // A turn to see where Luigi is, and one to set out after him.
    let mut reports = travel.step(&follower, &mut record)?;
    reports.extend(travel.step(&follower, &mut record)?);
    assert_eq!(record.done, [""; 0], "{reports:?}");
    assert!(
        reports
            .iter()
            .any(|report| !report.done && report.words.contains("Level 11")),
        "{reports:?}"
    );
    Ok(())
}

/// A level started afresh may show its act's choice, where the game waits on the player:
/// a bot game sent after its player has nobody at its controller to choose.
#[test]
fn a_warp_that_lands_on_an_acts_choice_presses_through_it() -> io::Result<()> {
    let start = Instant::now();
    let mut record = Record {
        areas: vec![area(1, &[0x0A])],
        ..Record::default()
    };
    let mut travel = Travel::default();
    let here = [0.0; 3];
    let order = Order::Warp {
        level: 9,
        area: None,
    };
    let playing = seen(start, (6, 1), 3, here, &[]);
    send(&mut travel, order, Origin::Chat, &playing, &mut record)?;
    travel.step(&playing, &mut record)?;
    assert_eq!(record.done, ["start 9"]);

    // The level loads, which takes no button: nothing is pressed while it may still be.
    let waiting = |after: Duration| Seen {
        playing: false,
        ..seen(start + after, (9, 1), 3, here, &[])
    };
    travel.step(&waiting(Duration::from_secs(1)), &mut record)?;
    assert_eq!(record.held, []);
    // Still no Mario running: A, and A again a second later, not at every turn.
    for after in [3000, 3100, 4100] {
        travel.step(&waiting(Duration::from_millis(after)), &mut record)?;
    }
    let pressed: Vec<u16> = record.held.iter().map(|pad| pad.buttons).collect();
    assert_eq!(pressed, [A_BUTTON, A_BUTTON]);

    // Chosen: the level loads and Mario runs, and nothing more is pressed.
    let arrived = seen(start + Duration::from_secs(6), (9, 1), 4, here, &[]);
    let reports = travel.step(&arrived, &mut record)?;
    assert!(reports.iter().any(|report| report.done), "{reports:?}");
    assert_eq!(record.held.len(), 2);
    Ok(())
}

#[test]
fn a_warp_the_game_did_not_take_is_written_again_and_an_area_it_lacks_is_refused() -> io::Result<()>
{
    let start = Instant::now();
    let mut record = Record {
        areas: vec![area(1, &[0x0A]), area(3, &[0x0A])],
        ..Record::default()
    };
    let mut travel = Travel::default();
    let here = [0.0; 3];
    let order = Order::Warp {
        level: 9,
        area: None,
    };
    send(
        &mut travel,
        order,
        Origin::Bot(7),
        &seen(start, (9, 1), 3, here, &[]),
        &mut record,
    )?;
    travel.step(&seen(start, (9, 1), 3, here, &[]), &mut record)?;
    let later = start + WARP_AGAIN_AFTER;
    travel.step(&seen(later, (9, 1), 3, here, &[]), &mut record)?;
    assert_eq!(record.done, ["start 9", "start 9"]);

    // Within the level loaded, an area it lacks is said, with those it has.
    let order = Order::Warp {
        level: 9,
        area: Some(2),
    };
    let (started, ended) = travel.order(
        order,
        Origin::Chat,
        &seen(later, (9, 1), 3, here, &[]),
        &mut record,
    )?;
    assert!(started.is_ok());
    assert_eq!(
        ended.first().map(|report| report.origin),
        Some(Origin::Bot(7))
    );
    let reports = travel.step(&seen(later, (9, 1), 3, here, &[]), &mut record)?;
    assert_eq!(
        reports.first().map(|report| report.words.as_str()),
        Some("Level 9 has no area 2; it has 1, 3.")
    );
    Ok(())
}

/// Another player's place is their own bridge's word: one the game could not hold is written
/// into this game's Mario by neither order that puts him beside them.
#[test]
fn mario_is_never_put_beside_a_player_beyond_any_level() -> io::Result<()> {
    let start = Instant::now();
    let here = [0.0; 3];
    // The second is as far as the game can hold, but Mario is put above it, and so beyond.
    let goto = || Order::Goto("Luigi".into());
    let follow = || Order::Follow("Luigi".into());
    for (order, position) in [
        (goto(), [1.0e30, 0.0, 0.0]),
        (goto(), [0.0, 1.0e6, 0.0]),
        (follow(), [1.0e30, 0.0, 0.0]),
    ] {
        let (mut record, mut travel) = (Record::default(), Travel::default());
        let far = [other("Luigi", (9, 1), position)];
        let first = seen(start, (9, 1), 3, here, &far);
        send(&mut travel, order, Origin::Chat, &first, &mut record)?;
        // Long enough for a follower who gets no nearer to be put beside them.
        for second in 0..60 {
            let now = start + Duration::from_secs(second);
            travel.step(&seen(now, (9, 1), 3, here, &far), &mut record)?;
        }
        assert_eq!(record.done, [""; 0]);
    }
    Ok(())
}

#[test]
fn a_player_in_the_same_area_is_gone_to_at_once_and_one_elsewhere_by_a_warp() -> io::Result<()> {
    let start = Instant::now();
    let mut record = Record {
        areas: vec![area(1, &[0x0A]), area(4, &[0x0A])],
        ..Record::default()
    };
    let here = [0.0; 3];
    let mut travel = Travel::default();
    let luigi = [other("Luigi", (9, 1), [500.0, 20.0, 0.0])];
    send(
        &mut travel,
        Order::Goto("lu".into()),
        Origin::Chat,
        &seen(start, (9, 1), 3, here, &luigi),
        &mut record,
    )?;
    let reports = travel.step(&seen(start, (9, 1), 3, here, &luigi), &mut record)?;
    assert_eq!(record.done, ["teleport 500 70 -100"]);
    assert_eq!(
        reports.first().map(|r| r.words.as_str()),
        Some("Beside Luigi.")
    );

    record.done.clear();
    let luigi = [other("Luigi", (9, 4), [-300.0, 0.0, 10.0])];
    send(
        &mut travel,
        Order::Goto("Luigi".into()),
        Origin::Chat,
        &seen(start, (9, 1), 3, here, &luigi),
        &mut record,
    )?;
    travel.step(&seen(start, (9, 1), 3, here, &luigi), &mut record)?;
    travel.step(&seen(start, (9, 1), 3, here, &luigi), &mut record)?;
    assert_eq!(record.done, ["warp 9-4 node 0xa"]);
    // Arrived, Mario is left to come out of the warp before he is put beside Luigi.
    let landed = start + Duration::from_secs(1);
    assert_eq!(
        travel.step(&seen(landed, (9, 4), 4, here, &luigi), &mut record)?,
        []
    );
    let settled = landed + Duration::from_secs(2);
    travel.step(&seen(settled, (9, 4), 4, here, &luigi), &mut record)?;
    assert_eq!(
        record.done.last().map(String::as_str),
        Some("teleport -300 50 -90")
    );
    Ok(())
}

#[test]
fn a_follower_walks_to_the_player_and_leaves_by_the_way_they_left() -> io::Result<()> {
    let start = Instant::now();
    let mut record = Record {
        areas: vec![area(1, &[0x0A]), area(2, &[0x0A])],
        ..Record::default()
    };
    let mut travel = Travel::default();
    let far = [other("Luigi", (9, 1), [0.0, 0.0, -2000.0])];
    let here = [0.0; 3];
    send(
        &mut travel,
        Order::Follow("Luigi".into()),
        Origin::Chat,
        &seen(start, (9, 1), 3, here, &far),
        &mut record,
    )?;
    travel.step(&seen(start, (9, 1), 3, here, &far), &mut record)?;
    // North, away from the camera: up.
    assert_eq!(record.held.last().map(|pad| pad.stick), Some([0, 80]));

    // Near: let go.
    let near = [other("Luigi", (9, 1), [0.0, 0.0, -200.0])];
    travel.step(&seen(start, (9, 1), 3, here, &near), &mut record)?;
    assert_eq!(record.held.last(), Some(&HeldPad::default()));

    // Luigi goes through a painting to the east: Mario goes there, jumping once he is near.
    let east = [other("Luigi", (9, 1), [1000.0, 0.0, 0.0])];
    travel.step(&seen(start, (9, 1), 3, here, &east), &mut record)?;
    let gone = [other("Luigi", (9, 2), [0.0, 0.0, 0.0])];
    travel.step(&seen(start, (9, 1), 3, here, &gone), &mut record)?;
    assert_eq!(record.held.last().map(|pad| pad.stick), Some([80, 0]));
    let at_painting = [950.0, 0.0, 0.0];
    let soon = start + Duration::from_secs(1);
    travel.step(&seen(soon, (9, 1), 3, at_painting, &gone), &mut record)?;
    assert_eq!(record.held.last().map(|pad| pad.buttons), Some(A_BUTTON));
    assert_eq!(record.done, Vec::<String>::new());

    // That does not take him there in time: he warps after Luigi.
    let late = start + EXIT_PATIENCE + Duration::from_secs(1);
    travel.step(&seen(late, (9, 1), 3, at_painting, &gone), &mut record)?;
    travel.step(&seen(late, (9, 1), 3, at_painting, &gone), &mut record)?;
    assert_eq!(record.done, ["warp 9-2 node 0xa"]);
    assert_eq!(travel.doing().as_deref(), Some("following Luigi"));
    Ok(())
}

/// A follower that comes to another area than the one Luigi left by an exit does not steer
/// for that exit where it is not: it warps after him.
#[test]
fn a_follower_in_another_area_than_the_exit_warps_after_the_player() -> io::Result<()> {
    let start = Instant::now();
    let mut record = Record {
        areas: vec![area(1, &[0x0A]), area(2, &[0x0A]), area(3, &[0x0A])],
        ..Record::default()
    };
    let mut travel = Travel::default();
    let here = [0.0; 3];
    let east = [other("Luigi", (9, 1), [1000.0, 0.0, 0.0])];
    send(
        &mut travel,
        Order::Follow("Luigi".into()),
        Origin::Chat,
        &seen(start, (9, 1), 3, here, &east),
        &mut record,
    )?;
    travel.step(&seen(start, (9, 1), 3, here, &east), &mut record)?;
    let gone = [other("Luigi", (9, 2), [0.0; 3])];
    travel.step(&seen(start, (9, 1), 3, here, &gone), &mut record)?;
    assert_eq!(record.held.last().map(|pad| pad.stick), Some([80, 0]));

    // Mario falls into area 3 on his way, long before his patience with the exit is over.
    let soon = start + Duration::from_secs(1);
    travel.step(&seen(soon, (9, 3), 4, here, &gone), &mut record)?;
    travel.step(&seen(soon, (9, 3), 4, here, &gone), &mut record)?;
    assert_eq!(record.done, ["warp 9-2 node 0xa"]);
    Ok(())
}

/// A player gone from every level before the follower first looks for them is given up
/// on in time, as one gone later is.
#[test]
fn a_player_gone_before_the_first_look_is_given_up_on() -> io::Result<()> {
    let start = Instant::now();
    let mut record = Record::default();
    let mut travel = Travel::default();
    let here = [0.0; 3];
    let near = [other("Luigi", (9, 1), [0.0, 0.0, -200.0])];
    send(
        &mut travel,
        Order::Follow("Luigi".into()),
        Origin::Chat,
        &seen(start, (9, 1), 3, here, &near),
        &mut record,
    )?;
    let late = start + super::LOST_AFTER + Duration::from_secs(1);
    let reports = travel.step(&seen(late, (9, 1), 3, here, &[]), &mut record)?;
    assert!(
        reports
            .iter()
            .any(|report| !report.done && report.words.contains("Lost Luigi")),
        "{reports:?}"
    );
    assert_eq!(travel.doing(), None);
    Ok(())
}

#[test]
fn going_to_a_point_ends_there_or_gives_up_when_it_gets_no_nearer() -> io::Result<()> {
    let start = Instant::now();
    let mut record = Record::default();
    let mut travel = Travel::default();
    let here = [0.0; 3];
    let to = [0.0, 0.0, -1000.0];
    send(
        &mut travel,
        Order::Go(to),
        Origin::Bot(1),
        &seen(start, (9, 1), 3, here, &[]),
        &mut record,
    )?;
    travel.step(&seen(start, (9, 1), 3, here, &[]), &mut record)?;
    let reports = travel.step(
        &seen(start, (9, 1), 3, [0.0, 0.0, -950.0], &[]),
        &mut record,
    )?;
    assert_eq!(
        reports.first().map(|r| (r.done, r.origin)),
        Some((true, Origin::Bot(1)))
    );
    assert_eq!(record.held.last(), Some(&HeldPad::default()));

    send(
        &mut travel,
        Order::Go(to),
        Origin::Bot(2),
        &seen(start, (9, 1), 3, here, &[]),
        &mut record,
    )?;
    travel.step(&seen(start, (9, 1), 3, here, &[]), &mut record)?;
    // Stuck against a wall a second: he jumps.
    let second = start + Duration::from_secs(1);
    travel.step(&seen(second, (9, 1), 3, here, &[]), &mut record)?;
    assert_eq!(record.held.last().map(|pad| pad.buttons), Some(A_BUTTON));
    let stuck = start + GIVE_UP_AFTER;
    let reports = travel.step(&seen(stuck, (9, 1), 3, here, &[]), &mut record)?;
    assert_eq!(reports.first().map(|r| r.done), Some(false));
    Ok(())
}

#[test]
fn a_walk_or_a_warp_is_not_given_up_for_the_time_the_game_was_paused() -> io::Result<()> {
    let start = Instant::now();
    let mut record = Record::default();
    let here = [0.0; 3];
    let paused_at = |now: Instant| Seen {
        playing: false,
        paused: true,
        ..seen(now, (9, 1), 3, here, &[])
    };
    let back = start + WARP_LIMIT + GIVE_UP_AFTER;
    let orders = [
        Order::Go([0.0, 0.0, -1000.0]),
        Order::Warp {
            level: 6,
            area: None,
        },
    ];
    for order in orders {
        let mut travel = Travel::default();
        send(
            &mut travel,
            order.clone(),
            Origin::Chat,
            &seen(start, (9, 1), 3, here, &[]),
            &mut record,
        )?;
        travel.step(&seen(start, (9, 1), 3, here, &[]), &mut record)?;
        // Paused for longer than either is given, then going on.
        let reports = travel.step(&paused_at(start + Duration::from_secs(1)), &mut record)?;
        assert_eq!(reports, [], "{order:?}");
        travel.step(&paused_at(back), &mut record)?;
        let reports = travel.step(&seen(back, (9, 1), 3, here, &[]), &mut record)?;
        assert_eq!(reports, [], "{order:?}");
        assert!(travel.doing().is_some(), "{order:?}");
    }
    Ok(())
}

#[test]
fn stop_ends_what_mario_was_doing_and_a_walk_needs_a_level() -> io::Result<()> {
    let start = Instant::now();
    let mut record = Record::default();
    let mut travel = Travel::default();
    let here = [0.0; 3];
    send(
        &mut travel,
        Order::Go([0.0, 0.0, 900.0]),
        Origin::Bot(3),
        &seen(start, (9, 1), 3, here, &[]),
        &mut record,
    )?;
    travel.step(&seen(start, (9, 1), 3, here, &[]), &mut record)?;
    let (stopped, ended) = travel.order(
        Order::Stop,
        Origin::Chat,
        &seen(start, (9, 1), 3, here, &[]),
        &mut record,
    )?;
    assert_eq!(stopped.as_deref(), Ok("Stopped."));
    assert_eq!(
        ended.first().map(|report| report.origin),
        Some(Origin::Bot(3))
    );
    assert_eq!(record.held.last(), Some(&HeldPad::default()));

    let mut menu = seen(start, (9, 1), 3, here, &[]);
    menu.playing = false;
    let (refused, _) = travel.order(
        Order::Go([0.0, 0.0, 900.0]),
        Origin::Chat,
        &menu,
        &mut record,
    )?;
    assert!(refused.is_err());
    let (refused, _) = travel.order(
        Order::Goto("Nobody".into()),
        Origin::Chat,
        &seen(start, (9, 1), 3, here, &[]),
        &mut record,
    )?;
    assert_eq!(
        refused,
        Err("Nobody in a level is called Nobody.".to_owned())
    );
    Ok(())
}

#[test]
fn an_order_at_the_title_screen_presses_into_a_level_and_is_then_carried_out() -> io::Result<()> {
    let start = Instant::now();
    let mut record = Record::default();
    let mut travel = Travel::default();
    let here = [0.0; 3];
    let at_menu = |now: Instant| {
        let mut menu = seen(now, (1, 0), 0, here, &[]);
        menu.playing = false;
        menu.in_level = false;
        menu
    };
    let order = Order::Warp {
        level: 9,
        area: None,
    };
    let (taken, _) = travel.order(order, Origin::Bot(4), &at_menu(start), &mut record)?;
    assert_eq!(
        taken.as_deref(),
        Ok("Getting into the game to warp to level 9.")
    );

    // At a menu, Start and A in turn, a press a second.
    let pressed = |record: &Record| record.held.last().map(|pad| pad.buttons);
    travel.step(&at_menu(start), &mut record)?;
    assert_eq!(pressed(&record), Some(START_BUTTON));
    let held_before = record.held.len();
    travel.step(&at_menu(start + Duration::from_millis(500)), &mut record)?;
    assert_eq!(record.held.len(), held_before);
    travel.step(&at_menu(start + ENTER_PRESS_EVERY), &mut record)?;
    assert_eq!(pressed(&record), Some(A_BUTTON));
    // In a level but not running, as at an act's choice: A alone.
    let mut choosing = at_menu(start + ENTER_PRESS_EVERY * 2);
    choosing.in_level = true;
    travel.step(&choosing, &mut record)?;
    travel.step(
        &{
            let mut again = choosing;
            again.now += ENTER_PRESS_EVERY;
            again
        },
        &mut record,
    )?;
    assert_eq!(pressed(&record), Some(A_BUTTON));

    // Running in a level: the controller is let go and the warp begins.
    let later = start + ENTER_PRESS_EVERY * 5;
    let reports = travel.step(&seen(later, (6, 1), 1, here, &[]), &mut record)?;
    assert_eq!(reports.len(), 0);
    assert_eq!(record.held.last(), Some(&HeldPad::default()));
    assert_eq!(travel.doing().as_deref(), Some("warping to level 9"));

    // One the player pauses on the way in lets go and is given up, pressing nothing more.
    let mut paused_on_way = Travel::default();
    let (_, _) = paused_on_way.order(
        Order::Follow("Luigi".into()),
        Origin::Chat,
        &at_menu(start),
        &mut record,
    )?;
    paused_on_way.step(&at_menu(start), &mut record)?;
    let mut paused = choosing;
    paused.paused = true;
    paused.now = start + ENTER_PRESS_EVERY * 3;
    let reports = paused_on_way.step(&paused, &mut record)?;
    assert!(reports.iter().any(|report| report.words.contains("paused")));
    assert_eq!(record.held.last(), Some(&HeldPad::default()));
    assert_eq!(paused_on_way.doing(), None);

    // One that never gets past the menus is given up.
    let mut stuck = Travel::default();
    let follow = Order::Follow("Luigi".into());
    let (_, _) = stuck.order(follow, Origin::Chat, &at_menu(start), &mut record)?;
    let reports = stuck.step(&at_menu(start + ENTER_LIMIT), &mut record)?;
    assert_eq!(reports.first().map(|report| report.done), Some(false));
    Ok(())
}

/// An area whose exits are these: each node's id, and the level, area and node it names.
/// Mario can arrive by every one of them.
fn exits(index: u8, to: &[(u8, (u8, u8, u8))]) -> Area {
    Area {
        index,
        nodes: to
            .iter()
            .map(|&(id, (to_level, to_area, to_node))| WarpNode {
                id,
                to_level,
                to_area,
                to_node,
                position: None,
                arrives: true,
            })
            .collect(),
        instant: Vec::new(),
    }
}

/// Level 6: in area 1, a painting to 9-2, a door to area 2 by its node 3, a door to a
/// node area 2 lacks, a painting to an area that stops the game, and one to the title
/// screen.
fn level_six() -> Vec<Area> {
    vec![
        exits(
            1,
            &[
                (25, (9, 2, 10)),
                (17, (6, 2, 3)),
                (18, (6, 2, 99)),
                (19, (8, 7, 10)),
                (20, (1, 1, 10)),
            ],
        ),
        exits(2, &[(3, (6, 1, 17))]),
    ]
}

#[test]
fn an_exit_is_taken_to_the_node_it_names_wherever_that_comes_out() -> io::Result<()> {
    let start = Instant::now();
    let here = [0.0; 3];
    let mut record = Record {
        areas: level_six(),
        ..Record::default()
    };
    let mut travel = Travel::default();
    let at = seen(start, (6, 1), 5, here, &[]);
    let (taken, _) = travel.order(Order::Exit(25), Origin::Bot(7), &at, &mut record)?;
    assert_eq!(taken.as_deref(), Ok("Leaving by an exit to 9-2."));
    travel.step(&at, &mut record)?;
    // Straight to the node the exit names, in a level that is not loaded to be asked.
    assert_eq!(record.done, ["warp 9-2 node 0xa"]);
    let later = start + Duration::from_secs(2);
    let reports = travel.step(&seen(later, (9, 2), 6, here, &[]), &mut record)?;
    assert_eq!(
        reports,
        [Report {
            origin: Origin::Bot(7),
            done: true,
            words: "At 9-2.".into()
        }]
    );
    // By the exit's node, which a warp of the bridge's own might find no way to.
    assert_eq!(travel.take_reached(), None);

    // Some of B3313's areas send Mario on at once: where he came out is where the exit
    // leads, and no failure of the warp.
    send(
        &mut travel,
        Order::Exit(25),
        Origin::Bot(8),
        &at,
        &mut record,
    )?;
    travel.step(&at, &mut record)?;
    let reports = travel.step(&seen(later, (14, 3), 6, here, &[]), &mut record)?;
    let said = reports
        .first()
        .map(|report| (report.done, report.words.as_str()));
    let sent_on = "At 14-3: the exit names 9-2, and the game took Mario on from there.";
    assert_eq!(said, Some((true, sent_on)));

    // Within the level: by the node the door names, not one the bridge would pick.
    send(
        &mut travel,
        Order::Exit(17),
        Origin::Bot(9),
        &at,
        &mut record,
    )?;
    travel.step(&at, &mut record)?;
    assert_eq!(
        record.done.last().map(String::as_str),
        Some("warp 6-2 node 0x3")
    );
    Ok(())
}

#[test]
fn an_exit_that_would_stop_the_game_or_is_none_is_refused() -> io::Result<()> {
    let start = Instant::now();
    let mut record = Record {
        areas: level_six(),
        ..Record::default()
    };
    let mut travel = Travel::default();
    let at = seen(start, (6, 1), 5, [0.0; 3], &[]);
    for (node, why) in [
        // Area 2 has no node 99 for Mario to arrive by.
        (18, "where Mario cannot arrive"),
        (19, "stops the game"),
        (20, "the title screen"),
        (99, "has no exit 99; it has 25, 17, 18, 19, 20."),
    ] {
        let (taken, _) = travel.order(Order::Exit(node), Origin::Chat, &at, &mut record)?;
        assert!(
            taken.as_ref().is_err_and(|said| said.contains(why)),
            "{node}: {taken:?}"
        );
    }
    // At a menu there is no area to leave.
    let menu = Seen {
        playing: false,
        in_level: false,
        ..at
    };
    let (taken, _) = travel.order(Order::Exit(25), Origin::Chat, &menu, &mut record)?;
    assert_eq!(taken, Err("Mario is not in a level now.".to_owned()));
    assert_eq!(travel.doing(), None);
    assert!(record.done.is_empty(), "nothing was written to the game");
    Ok(())
}
