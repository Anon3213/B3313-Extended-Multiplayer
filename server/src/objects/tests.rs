use super::{
    CHILD_STATE_LIFETIME, CLAIM_HOLD, HANDOVER_MARGIN, MOST_OVERDUE_STATES, OVERDUE_TICKS, Objects,
    Place, Present, QUIET_REFRESH_EVERY, Report, SETTLING_REFRESHES,
};
use b3313_protocol::objects::object_id;
use b3313_protocol::{
    MAX_OBJECTS_PER_PACKET, OBJECT_STATE_SIZE, ObjectSet, ObjectState, Packet, PlayerId,
    Whereabouts,
};
use std::time::Instant;

const HALL: Place = (16, 1);

fn id(value: u8) -> PlayerId {
    PlayerId::new(value).unwrap_or_else(|| unreachable!())
}

fn assign(objects: &mut Objects, present: &[Present]) {
    objects.assign(present, Instant::now());
}

/// A report on the hall from player `from` of numbered objects gone and states, and no spawned
/// enemy gone.
fn receive(objects: &mut Objects, from: u8, gone: &ObjectSet, states: &[ObjectState]) {
    let report = Report {
        sequence: 0,
        gone,
        gone_children: &[],
        states,
    };
    objects.receive(id(from), HALL, &report, Instant::now());
}

fn none() -> ObjectSet {
    ObjectSet::default()
}

/// Spawner `spawner`'s child with key `key`, named as the game names it.
fn child(spawner: u16, key: u16) -> u16 {
    0x8000 | (spawner << 7) | key
}

/// The spawned enemies `player` is told are alive, and the states it is sent, by name.
fn child_news(objects: &mut Objects, player: u8) -> (Option<Vec<u16>>, Vec<u16>) {
    match objects.updates_for(id(player), HALL, true) {
        Some(Packet::ObjectUpdates {
            children, states, ..
        }) => {
            let names = states.iter().map(|update| object_id(&update.state));
            (children, names.collect())
        }
        _ => (None, vec![]),
    }
}

#[test]
fn a_spawned_enemy_is_run_by_whoever_runs_its_spawner() {
    let mut objects = Objects::default();
    // Player 1 is near spawner 3, at 5000, which player 0 reports, there first.
    let players = [at(0, 0.0, 0), at(1, 5000.0, 1)];
    assign(&mut objects, &players);
    receive(&mut objects, 0, &none(), &[state(3, 5000.0, 0)]);
    assign(&mut objects, &players);
    // Player 0 no longer runs the spawner, so its state for the spawner's child does not count.
    let goomba = child(3, 0x11);
    receive(&mut objects, 0, &none(), &[state(goomba, 5000.0, 1)]);
    assert!(!child_news(&mut objects, 0).1.contains(&goomba));
    receive(&mut objects, 1, &none(), &[state(goomba, 5000.0, 2)]);
    assert!(child_news(&mut objects, 0).1.contains(&goomba));
    // Its owner is not sent its own.
    assert!(!child_news(&mut objects, 1).1.contains(&goomba));
}

#[test]
fn the_spawned_enemies_alive_are_those_their_owner_sends_and_has_not_said_are_gone() {
    let mut objects = Objects::default();
    let players = [at(0, 0.0, 0), at(1, 0.0, 1)];
    assign(&mut objects, &players);
    let (goomba, other) = (child(3, 0x11), child(4, 1));
    assert_eq!(child_news(&mut objects, 1).0, Some(vec![]));
    receive(
        &mut objects,
        0,
        &none(),
        &[state(other, 0.0, 1), state(goomba, 0.0, 1)],
    );
    // Everyone is sent the whole list, in order of name, every time: a lost packet is made
    // good by the next.
    for player in [0, 1, 1] {
        assert_eq!(
            child_news(&mut objects, player).0,
            Some(vec![goomba, other])
        );
    }
    let report = Report {
        sequence: 0,
        gone: &ObjectSet::default(),
        gone_children: &[goomba],
        states: &[],
    };
    // Player 1 runs nothing, so its word that the goomba is gone does not count.
    objects.receive(id(1), HALL, &report, Instant::now());
    assert_eq!(child_news(&mut objects, 1).0, Some(vec![goomba, other]));
    objects.receive(id(0), HALL, &report, Instant::now());
    assert_eq!(child_news(&mut objects, 1).0, Some(vec![other]));
    // A change of the list is news by itself, sent without waiting for a refresh.
    receive(&mut objects, 0, &none(), &[state(goomba, 0.0, 2)]);
    objects.updates_for(id(1), HALL, false);
    let report = Report {
        gone_children: &[other],
        ..report
    };
    objects.receive(id(0), HALL, &report, Instant::now());
    assert!(objects.updates_for(id(1), HALL, false).is_some());
    assert!(objects.updates_for(id(1), HALL, false).is_none());
}

#[test]
fn more_spawned_enemies_than_a_packet_lists_are_sent_as_no_list() {
    let mut objects = Objects::default();
    assign(&mut objects, &[at(0, 0.0, 0), at(1, 0.0, 1)]);
    let most = u16::try_from(b3313_protocol::MAX_LIVE_CHILDREN).unwrap_or(u16::MAX);
    let states: Vec<ObjectState> = (0..=most).map(|key| state(child(3, key), 0.0, 0)).collect();
    for chunk in states.chunks(8) {
        receive(&mut objects, 0, &none(), chunk);
    }
    assert_eq!(child_news(&mut objects, 1).0, None);
}

#[test]
fn a_spawned_enemys_state_lapses_when_not_refreshed() {
    let mut objects = Objects::default();
    let players = [at(0, 0.0, 0), at(1, 0.0, 1)];
    let start = Instant::now();
    objects.assign(&players, start);
    let goomba = child(3, 0x11);
    let report = Report {
        sequence: 0,
        gone: &ObjectSet::default(),
        gone_children: &[],
        states: &[state(goomba, 0.0, 1), state(3, 0.0, 1)],
    };
    objects.receive(id(0), HALL, &report, start);
    objects.assign(&players, start + CHILD_STATE_LIFETIME);
    // A newcomer to the hall gets the spawner's state, but not the lapsed child's, which is
    // no longer listed as alive either.
    assert_eq!(child_news(&mut objects, 1), (Some(vec![]), vec![3]));
}

fn at(player: u8, x: f32, joined: u64) -> Present {
    Present {
        player: id(player),
        whereabouts: Whereabouts {
            level: HALL.0,
            area: HALL.1,
            position: [x, 0.0, 0.0],
        },
        joined,
        running: true,
    }
}

/// Object `object` at `x`, with `marker` in its last byte to tell states apart.
fn state(object: u16, x: f32, marker: u8) -> ObjectState {
    let mut state = [0; OBJECT_STATE_SIZE];
    state[..2].copy_from_slice(&object.to_be_bytes());
    state[4..8].copy_from_slice(&x.to_be_bytes());
    state[OBJECT_STATE_SIZE - 1] = marker;
    state
}

/// Returns what `player` owns and the states it is sent, as (object, marker).
fn updates(objects: &mut Objects, player: u8) -> (Vec<u16>, Vec<(u16, u8)>, Vec<u16>) {
    match objects.updates_for(id(player), HALL, true) {
        Some(Packet::ObjectUpdates {
            owned,
            gone,
            states,
            ..
        }) => (
            owned.ids().filter(|&object| object <= 3).collect(),
            states
                .iter()
                .map(|update| update.state)
                .map(|s| (object_id(&s), s[OBJECT_STATE_SIZE - 1]))
                .collect(),
            gone.ids().collect(),
        ),
        _ => (vec![], vec![], vec![]),
    }
}

#[test]
fn unreported_objects_go_to_the_longest_present_then_to_the_nearest() {
    let mut objects = Objects::default();
    let players = [at(0, 0.0, 5), at(1, 5000.0, 2)];
    assign(&mut objects, &players);
    // Player 1 joined first, so it reports everything until positions are known.
    assert_eq!(updates(&mut objects, 1).0, [1, 2, 3]);
    assert_eq!(updates(&mut objects, 0).0, [0_u16; 0]);

    // Object 2 is next to player 0.
    receive(&mut objects, 1, &none(), &[state(2, 100.0, 1)]);
    assign(&mut objects, &players);
    assert_eq!(updates(&mut objects, 0).0, [2]);
    assert_eq!(updates(&mut objects, 1).0, [1, 3]);
}

/// A paused game runs no objects: the enemy beside its player would stand still for
/// everyone else in the area for as long as the pause lasts.
#[test]
fn a_game_that_is_not_running_is_given_no_objects_to_run() {
    let mut objects = Objects::default();
    let both = [at(0, 0.0, 0), at(1, 1000.0, 1)];
    assign(&mut objects, &both);
    receive(&mut objects, 0, &none(), &[state(1, 0.0, 1)]);
    assign(&mut objects, &both);
    assert!(updates(&mut objects, 0).0.contains(&1), "beside player 0");

    let paused = Present {
        running: false,
        ..at(0, 0.0, 0)
    };
    assign(&mut objects, &[paused, at(1, 1000.0, 1)]);
    assert!(updates(&mut objects, 1).0.contains(&1), "far, but running");
    assert!(!updates(&mut objects, 0).0.contains(&1));

    // On again, and still the nearest: its own to run once more.
    assign(&mut objects, &both);
    assert!(updates(&mut objects, 0).0.contains(&1));
}

#[test]
fn ownership_moves_only_to_a_clearly_nearer_player() {
    let mut objects = Objects::default();
    assign(&mut objects, &[at(0, 0.0, 0), at(1, 1000.0, 1)]);
    receive(&mut objects, 0, &none(), &[state(1, 0.0, 1)]);
    assign(&mut objects, &[at(0, 0.0, 0), at(1, 1000.0, 1)]);
    assert!(updates(&mut objects, 0).0.contains(&1));

    // Player 1 comes nearer than player 0, but not by the margin.
    let close = HANDOVER_MARGIN / 2.0;
    assign(&mut objects, &[at(0, close, 0), at(1, -close / 2.0, 1)]);
    assert!(updates(&mut objects, 0).0.contains(&1));

    let apart = [at(0, 2.0 * HANDOVER_MARGIN, 0), at(1, 0.0, 1)];
    assign(&mut objects, &apart);
    assert!(updates(&mut objects, 1).0.contains(&1));
    assert!(!updates(&mut objects, 0).0.contains(&1));
}

#[test]
fn a_claimed_object_is_the_claimers_until_the_claim_lapses_or_another_claims_it() {
    let mut objects = Objects::default();
    // Object 1 is beside player 0; player 1 is far from it.
    let players = [at(0, 0.0, 0), at(1, 5000.0, 1)];
    let start = Instant::now();
    objects.assign(&players, start);
    receive(&mut objects, 0, &none(), &[state(1, 0.0, 1)]);
    objects.assign(&players, start);
    assert!(updates(&mut objects, 0).0.contains(&1));

    // Player 1 attacks it: theirs at once, and their states are the ones that count.
    objects.claim(HALL, 1, id(1), start);
    assert!(updates(&mut objects, 1).0.contains(&1));
    let (owned, states, _) = updates(&mut objects, 0);
    assert!(!owned.contains(&1));
    // Player 0 is not sent back the state it sent, which its game would follow until
    // player 1's first.
    assert_eq!(states, []);
    receive(&mut objects, 0, &none(), &[state(1, 0.0, 2)]);
    receive(&mut objects, 1, &none(), &[state(1, 0.0, 3)]);
    assert_eq!(updates(&mut objects, 0).1, [(1, 3)]);

    // It stays theirs though player 0 is far nearer, while the claim holds.
    objects.assign(&players, start + CLAIM_HOLD / 2);
    assert!(updates(&mut objects, 1).0.contains(&1));
    // Player 0 hitting back takes it over.
    objects.claim(HALL, 1, id(0), start + CLAIM_HOLD / 2);
    assert!(updates(&mut objects, 0).0.contains(&1));

    // A claim that has lapsed leaves the object to the nearest player again.
    objects.claim(HALL, 1, id(1), start);
    objects.assign(&players, start + CLAIM_HOLD);
    assert!(updates(&mut objects, 0).0.contains(&1));
}

/// A player who takes the number of one who left is a newcomer: sent the objects' states as
/// their new owner sends them, not kept from them as their own.
#[test]
fn a_newcomer_with_a_departed_players_number_is_sent_the_objects_states() {
    let mut objects = Objects::default();
    let both = [at(0, 0.0, 0), at(1, 5000.0, 1)];
    assign(&mut objects, &both);
    receive(&mut objects, 0, &none(), &[state(1, 0.0, 1)]);
    // Player 0 leaves; player 1 runs the object now.
    objects.forget(id(0));
    assign(&mut objects, &both[1..]);
    receive(&mut objects, 1, &none(), &[state(1, 0.0, 2)]);
    // Another joins as player 0, further from the object than player 1.
    assign(&mut objects, &[at(0, 9000.0, 2), at(1, 5000.0, 1)]);
    assert_eq!(updates(&mut objects, 0).1, [(1, 2)]);
}

#[test]
fn a_claim_on_a_spawned_enemy_takes_its_spawner_and_a_claimer_who_leaves_loses_it() {
    let mut objects = Objects::default();
    let players = [at(0, 0.0, 0), at(1, 0.0, 1)];
    let start = Instant::now();
    objects.assign(&players, start);
    objects.claim(HALL, child(3, 0x11), id(1), start);
    assert!(updates(&mut objects, 1).0.contains(&3));

    // Player 1 goes; the claim does not keep the spawner from player 0.
    objects.assign(&players[..1], start);
    assert!(updates(&mut objects, 0).0.contains(&3));
}

#[test]
fn only_the_owners_states_and_gone_reports_count() {
    let mut objects = Objects::default();
    let players = [at(0, 0.0, 0), at(1, 0.0, 1)];
    assign(&mut objects, &players);
    let mut gone = ObjectSet::default();
    gone.insert(2);
    // Player 1 owns nothing yet, so neither its state nor its report counts.
    receive(&mut objects, 1, &gone, &[state(1, 0.0, 7)]);
    assert_eq!(updates(&mut objects, 0).1, []);
    assert_eq!(updates(&mut objects, 0).2, [0_u16; 0]);

    receive(&mut objects, 0, &gone, &[state(1, 0.0, 8)]);
    let (_, states, gone) = updates(&mut objects, 1);
    assert_eq!(states, [(1, 8)]);
    assert_eq!(gone, [2]);
    // The owner is not sent its own objects' states.
    assert_eq!(updates(&mut objects, 0).1, []);
}

/// A changed program's word on where its objects are, or how fast they move, which could stop
/// the others' games.
#[test]
fn a_state_with_a_number_no_game_can_hold_is_not_passed_on() {
    let mut objects = Objects::default();
    assign(&mut objects, &[at(0, 0.0, 0), at(1, 0.0, 1)]);
    // The position, then the speeds up and forward, at 4 to 24 of a state.
    for float in 0..5 {
        for value in [1.0e30, -1.1e6, f32::INFINITY, f32::NAN] {
            let mut far = state(1, 0.0, 7);
            let bytes = value.to_be_bytes();
            for (byte, &of_value) in far.iter_mut().skip(4 + 4 * float).zip(&bytes) {
                *byte = of_value;
            }
            // The sound state beside it still counts.
            receive(&mut objects, 0, &none(), &[far, state(2, 9.0e5, 8)]);
            assert_eq!(updates(&mut objects, 1).1, [(2, 8)], "{value} at {float}");
        }
    }
}

#[test]
fn each_state_is_sent_once_and_again_after_a_change_of_place() {
    let mut objects = Objects::default();
    let players = [at(0, 0.0, 0), at(1, 0.0, 1)];
    assign(&mut objects, &players);
    receive(&mut objects, 0, &none(), &[state(1, 0.0, 1)]);
    assert_eq!(updates(&mut objects, 1).1, [(1, 1)]);
    assert_eq!(updates(&mut objects, 1).1, []);
    receive(&mut objects, 0, &none(), &[state(1, 0.0, 2)]);
    assert_eq!(updates(&mut objects, 1).1, [(1, 2)]);

    // Player 1 goes to another area and comes back: the hall is new to it again.
    let mut elsewhere = at(1, 0.0, 1);
    elsewhere.whereabouts.area = 2;
    assign(&mut objects, &[players[0], elsewhere]);
    assert!(objects.updates_for(id(1), (16, 2), true).is_some());
    assign(&mut objects, &players);
    assert_eq!(updates(&mut objects, 1).1, [(1, 2)]);
}

#[test]
fn nothing_is_sent_without_news_unless_a_refresh_is_due() {
    let mut objects = Objects::default();
    assign(&mut objects, &[at(0, 0.0, 0)]);
    // The first packet tells player 0 what it owns.
    assert!(objects.updates_for(id(0), HALL, false).is_some());
    assert!(objects.updates_for(id(0), HALL, false).is_none());
    assert!(objects.updates_for(id(0), HALL, true).is_some());

    // An object gone is news.
    let mut gone = ObjectSet::default();
    gone.insert(2);
    receive(&mut objects, 0, &gone, &[]);
    assert!(objects.updates_for(id(0), HALL, false).is_some());
    assert!(objects.updates_for(id(0), HALL, false).is_none());
}

#[test]
fn refreshes_thin_out_once_who_runs_what_has_settled_and_return_when_it_changes() {
    let mut objects = Objects::default();
    assign(&mut objects, &[at(0, 0.0, 0)]);
    assert!(objects.updates_for(id(0), HALL, false).is_some());
    let refreshed = |objects: &mut Objects, times: u32| -> u32 {
        (0..times)
            .map(|_| u32::from(objects.updates_for(id(0), HALL, true).is_some()))
            .sum()
    };
    // Every refresh while it settles, then one in three.
    assert_eq!(
        refreshed(&mut objects, SETTLING_REFRESHES),
        SETTLING_REFRESHES
    );
    assert_eq!(refreshed(&mut objects, 6 * QUIET_REFRESH_EVERY), 6);

    // A change is sent at once, and every refresh after it again.
    let mut gone = ObjectSet::default();
    gone.insert(2);
    receive(&mut objects, 0, &gone, &[]);
    assert!(objects.updates_for(id(0), HALL, false).is_some());
    assert_eq!(
        refreshed(&mut objects, SETTLING_REFRESHES),
        SETTLING_REFRESHES
    );
}

#[test]
fn a_place_nobody_is_in_is_forgotten() {
    let mut objects = Objects::default();
    assign(&mut objects, &[at(0, 0.0, 0)]);
    receive(&mut objects, 0, &none(), &[state(1, 0.0, 1)]);
    assign(&mut objects, &[]);
    assign(&mut objects, &[at(0, 0.0, 0), at(1, 0.0, 1)]);
    assert_eq!(updates(&mut objects, 1).1, []);
}

#[test]
fn a_packets_worth_goes_at_a_time_oldest_first() {
    let mut objects = Objects::default();
    let players = [at(0, 0.0, 0), at(1, 0.0, 1)];
    assign(&mut objects, &players);
    let states: Vec<ObjectState> = (1..=15).map(|object| state(object, 0.0, 0)).collect();
    for chunk in states.chunks(5) {
        receive(&mut objects, 0, &none(), chunk);
    }
    let full = u16::try_from(MAX_OBJECTS_PER_PACKET).unwrap_or(u16::MAX);
    let first: Vec<u16> = updates(&mut objects, 1).1.iter().map(|&(o, _)| o).collect();
    assert_eq!(first, (1..=full).collect::<Vec<_>>());
    let rest: Vec<u16> = updates(&mut objects, 1).1.iter().map(|&(o, _)| o).collect();
    assert_eq!(rest, (full + 1..=15).collect::<Vec<_>>());
}

/// Ten objects that all move in every tick are more than a packet holds. Each must still
/// reach the other player in turn, not the same eight every time.
#[test]
fn with_more_news_than_a_packet_holds_every_object_still_has_its_turn() {
    let mut objects = Objects::default();
    let players = [at(0, 0.0, 0), at(1, 0.0, 1)];
    assign(&mut objects, &players);
    let mut told = std::collections::HashSet::new();
    for round in 1..=3 {
        let moved: Vec<ObjectState> = (1..=10).map(|object| state(object, 0.0, round)).collect();
        receive(&mut objects, 0, &none(), &moved);
        told.extend(updates(&mut objects, 1).1.iter().map(|&(object, _)| object));
    }
    assert_eq!(told.len(), 10, "told of {told:?}");
}

/// What player 1 hears in `ticks` ticks in each of which player 0, beside it, moves objects
/// 1 to `count`: the most ticks it went between two states of one object, the most packets
/// it was sent in one tick from the fourth on, and how many objects it was told of.
fn moving_in_every_tick(count: u16, ticks: u64) -> (u64, usize, usize) {
    let mut objects = Objects::default();
    let players = [at(0, 0.0, 0), at(1, 0.0, 1)];
    let mut last_told = std::collections::HashMap::new();
    let (mut longest, mut most_packets) = (0, 0);
    for tick in 1..=ticks {
        assign(&mut objects, &players);
        let moved: Vec<ObjectState> = (1..=count).map(|object| state(object, 0.0, 0)).collect();
        receive(&mut objects, 0, &none(), &moved);
        let first = objects.updates_for(id(1), HALL, false);
        let packets: Vec<Packet> = first
            .into_iter()
            .chain(objects.overdue_for(id(1), HALL))
            .collect();
        if tick > OVERDUE_TICKS {
            most_packets = most_packets.max(packets.len());
        }
        for packet in packets {
            let Packet::ObjectUpdates { states, .. } = packet else {
                continue;
            };
            assert!(states.len() <= MAX_OBJECTS_PER_PACKET);
            for update in states {
                if let Some(then) = last_told.insert(object_id(&update.state), tick) {
                    longest = longest.max(tick - then);
                }
            }
        }
    }
    (longest, most_packets, last_told.len())
}

/// Many objects that all move are more than one packet a tick holds. Each must still reach
/// every other player in the area often enough to be drawn smoothly between its states.
#[test]
fn every_moving_copy_is_told_within_a_few_ticks_while_the_packets_allowed_hold_them() {
    // As many as the packets allowed carry in the ticks a copy may wait.
    let ticks = usize::try_from(OVERDUE_TICKS).unwrap_or(0);
    let most = (MAX_OBJECTS_PER_PACKET + MOST_OVERDUE_STATES) * ticks;
    for count in [9, 30, 60, u16::try_from(most).unwrap_or(0)] {
        let (longest, _, told) = moving_in_every_tick(count, 60);
        assert_eq!(told, usize::from(count));
        assert!(longest <= OVERDUE_TICKS, "{count} objects: {longest} ticks");
    }
}

/// With more than even the extra packets hold, every object still has its turn, and no
/// tick sends more than the packets allowed.
#[test]
fn with_more_moving_copies_than_the_packets_allowed_hold_none_starves() {
    let count = 200;
    let (longest, most_packets, told) = moving_in_every_tick(count, 60);
    assert_eq!(told, usize::from(count));
    let per_tick = MAX_OBJECTS_PER_PACKET + MOST_OVERDUE_STATES;
    let turn = u64::try_from(usize::from(count).div_ceil(per_tick)).unwrap_or(u64::MAX);
    assert!(longest <= turn + 1, "{longest} ticks");
    assert!(most_packets <= 1 + MOST_OVERDUE_STATES / MAX_OBJECTS_PER_PACKET);
}

/// Twelve moving objects are half again what a packet holds: each must have its share of
/// the packets, not the first eight of the owner's report go every tick and the rest wait.
#[test]
fn moving_copies_share_the_packets_evenly() {
    let mut objects = Objects::default();
    let players = [at(0, 0.0, 0), at(1, 0.0, 1)];
    let mut told = std::collections::HashMap::<u16, u32>::new();
    for tick in 1..=30 {
        assign(&mut objects, &players);
        let moved: Vec<ObjectState> = (1..=12).map(|object| state(object, 0.0, 0)).collect();
        receive(&mut objects, 0, &none(), &moved);
        let first = objects.updates_for(id(1), HALL, false);
        let packets = first.into_iter().chain(objects.overdue_for(id(1), HALL));
        for packet in packets.filter(|_| tick > OVERDUE_TICKS) {
            if let Packet::ObjectUpdates { states, .. } = packet {
                for update in states {
                    *told.entry(object_id(&update.state)).or_default() += 1;
                }
            }
        }
    }
    let (fewest, most) = (told.values().min(), told.values().max());
    assert_eq!(told.len(), 12);
    assert!(
        most.zip(fewest)
            .is_some_and(|(most, fewest)| most - fewest <= 1),
        "{told:?}"
    );
}

/// Where one packet a tick keeps every copy fresh, nothing more is sent.
#[test]
fn a_packet_a_tick_is_all_that_goes_while_it_keeps_every_copy_fresh() {
    let fitting = u16::try_from(MAX_OBJECTS_PER_PACKET).unwrap_or(0) * 3;
    let (longest, most_packets, _) = moving_in_every_tick(fitting, 60);
    assert!(longest <= OVERDUE_TICKS);
    assert_eq!(most_packets, 1);
}
