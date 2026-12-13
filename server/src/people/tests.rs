use super::seats::SEATS_KEPT;
use super::{ChatCommand, INTRODUCTION_GRACE, People, SAY_INTERVAL, Spoken, Target, WEAR_INTERVAL};
use b3313_protocol::secure::Token;
use b3313_protocol::{Message, Name, Outfit, Packet, PlayerId, Role};
use std::time::{Duration, Instant};

fn id(value: u8) -> PlayerId {
    PlayerId::new(value).unwrap_or_else(|| unreachable!())
}

fn name(text: &str) -> Name {
    Name::new(text).unwrap_or_else(|| unreachable!("the test's name is not empty"))
}

fn token() -> Token {
    Token::generate().unwrap_or_else(|_| unreachable!("the system gives random numbers"))
}

/// Where every player of these tests plays from.
fn home() -> std::net::IpAddr {
    std::net::Ipv4Addr::LOCALHOST.into()
}

fn message(text: &str) -> Message {
    Message::new(text).unwrap_or_else(|| unreachable!("the test's message is not empty"))
}

/// Everyone named in `names`, in order from player 0; the first is the host.
fn people(names: &[&str], now: Instant) -> People {
    let mut people = People::default();
    for (index, text) in names.iter().enumerate() {
        let player = id(u8::try_from(index).unwrap_or(0));
        people.join(player, token(), home(), now);
        people.introduce(player, Some(&name(text)), (index == 0, index == 0));
    }
    people
}

/// The chat lines waiting for `player`, each once, as "name: text" or, from the server, text.
fn heard(people: &mut People, player: PlayerId) -> Vec<String> {
    let mut lines = Vec::new();
    // Each packet's lines are acknowledged, as a bridge does, so the next brings the rest.
    loop {
        let packets = people.packets_for(player, false, false);
        let said = packets.into_iter().find_map(|packet| match packet {
            Packet::Said(batch) => Some(batch),
            _ => None,
        });
        let Some(batch) = said else {
            return lines;
        };
        for line in &batch {
            let from = line.from.map(|from| format!("{}: ", people.name_of(from)));
            lines.push(format!(
                "{}{}",
                from.unwrap_or_default(),
                line.text.as_str()
            ));
        }
        if let Some(last) = batch.last() {
            people.acknowledged(player, last.id);
        }
    }
}

#[test]
fn a_chat_line_is_sent_until_its_player_has_it() {
    let mut people = People::default();
    let now = Instant::now();
    people.join(id(0), token(), home(), now);
    people.tell(id(0), "hello");
    let said = |people: &mut People| -> Vec<u16> {
        let packets = people.packets_for(id(0), false, false);
        let lines = packets.into_iter().find_map(|packet| match packet {
            Packet::Said(batch) => Some(batch),
            _ => None,
        });
        lines
            .unwrap_or_default()
            .iter()
            .map(|line| line.id)
            .collect()
    };
    assert_eq!(said(&mut people), [0]);
    assert_eq!(said(&mut people), [0]);
    people.acknowledged(id(0), 0);
    assert_eq!(said(&mut people), [0_u16; 0]);
}

#[test]
fn chat_commands_are_read_with_their_players() {
    let kick = ChatCommand::parse("/kick Luigi the Second");
    let named = Target::Name("Luigi the Second".to_owned());
    assert_eq!(kick, Ok(ChatCommand::Kick(named)));
    assert_eq!(
        ChatCommand::parse("/ban 3"),
        Ok(ChatCommand::Ban(Target::Number(3)))
    );
    assert_eq!(
        ChatCommand::parse("/mod  7 "),
        Ok(ChatCommand::Mod(Target::Number(7)))
    );
    assert_eq!(
        ChatCommand::parse("/host Luigi"),
        Ok(ChatCommand::Host(Target::Name("Luigi".to_owned())))
    );
    assert_eq!(ChatCommand::parse("/list"), Ok(ChatCommand::List));
    assert_eq!(ChatCommand::parse("/end"), Ok(ChatCommand::End));
    assert!(ChatCommand::parse("/kick").is_err_and(|why| why.contains("needs a player")));
    assert!(ChatCommand::parse("/dance").is_err_and(|why| why.contains("not a command")));
}

#[test]
fn a_name_already_taken_gets_a_number_and_a_silent_bridge_gets_one_made_up() {
    let now = Instant::now();
    let mut people = people(&["Mario", "mario"], now);
    people.join(id(2), token(), home(), now);
    assert_eq!(people.name_the_silent(now), []);
    let late = now + INTRODUCTION_GRACE;
    assert_eq!(people.name_the_silent(late), [(id(2), name("Player 2"))]);

    let names: Vec<String> = people
        .roster()
        .iter()
        .map(|entry| entry.name.as_str().to_owned())
        .collect();
    assert_eq!(names, ["Mario", "mario 2", "Player 2"]);
    assert_eq!(people.role_of(id(0)), Role::Host);
    assert_eq!(people.role_of(id(1)), Role::Player);
}

/// A number, or Player and a number, would be taken for another player's number by every
/// command that names a player.
#[test]
fn a_name_that_reads_as_a_players_number_is_not_given() {
    let now = Instant::now();
    let mut people = people(&["Mario", "5", "player 7", "Player", "Player"], now);
    assert_eq!(people.name_of(id(1)), "Player 1");
    assert_eq!(people.name_of(id(2)), "Player 2");
    // The second Player is not made Player 2, another's name: they are Player 4.
    assert_eq!(people.name_of(id(3)), "Player");
    assert_eq!(people.name_of(id(4)), "Player 4");
    for wanted in ["5", "+5", "Player 7", "player12", "10.0.0.1"] {
        assert!(people.rename(id(0), wanted, now).is_err(), "{wanted}");
    }
    assert_eq!(
        people.rename(id(0), "Player One", now),
        Ok(Some(name("Player One")))
    );
}

/// A player who joins and goes silent over and over keeps a seat each time; the seats kept
/// are few, and the host's is not the one to go.
#[test]
fn seats_kept_are_bounded_and_a_hosts_outlasts_the_others() {
    let now = Instant::now();
    let mut people = people(&["Mario"], now);
    let until = now + Duration::from_secs(60);
    people.hold_seat(id(0), until);
    people.leave(id(0), "lost their connection");
    for round in 0..3 * SEATS_KEPT {
        people.join(id(1), token(), home(), now);
        people.introduce(id(1), Some(&name(&format!("Toad {round}"))), (false, false));
        people.hold_seat(id(1), until);
        people.leave(id(1), "lost their connection");
    }
    assert!(people.seats.len() <= SEATS_KEPT);
    assert!(people.host_seat_held());
    assert_eq!(people.host_seat_name().map(Name::as_str), Some("Mario"));
}

/// A seat keeps what a player chose. A connection that never said who its player is (as
/// one a first handshake message replayed from the player's own address makes), or said
/// nothing but that, chose nothing: it must not hold a seat, and so not push out one that
/// did, however often it joins and is lost.
#[test]
fn a_player_who_chose_no_name_keeps_no_seat_to_push_out_one_who_did() {
    let now = Instant::now();
    let mut people = people(&["Peach", "Mario"], now);
    let until = now + Duration::from_secs(60);
    people.hold_seat(id(1), until);
    people.leave(id(1), "lost their connection");
    let late = now + INTRODUCTION_GRACE;
    for _ in 0..3 * SEATS_KEPT {
        // Never said: named by the server once the grace is over.
        people.join(id(2), token(), home(), now);
        people.name_the_silent(late);
        // Said, but gave no name, and has no role.
        people.join(id(3), token(), home(), now);
        people.introduce(id(3), None, (false, false));
        for player in [id(2), id(3)] {
            people.hold_seat(player, until);
            people.leave(player, "lost their connection");
        }
    }

    people.join(id(4), token(), home(), late);
    let named = people.introduce(id(4), Some(&name("mario")), (false, false));
    assert_eq!(named, Some(name("mario 2")), "Mario's seat was pushed out");
    // Nor is the name the server gave held from whoever has that number next.
    people.join(id(3), token(), home(), late);
    assert_eq!(
        people.introduce(id(3), None, (false, false)),
        Some(name("Player 3"))
    );
}

/// Moderators lost over and over fill every seat with a role: the host's is still not the
/// one to go.
#[test]
fn a_hosts_seat_outlasts_seats_that_all_have_roles() {
    let now = Instant::now();
    let mut people = people(&["Mario"], now);
    let until = now + Duration::from_secs(60);
    people.hold_seat(id(0), until);
    people.leave(id(0), "lost their connection");
    for round in 0..2 * SEATS_KEPT {
        people.join(id(1), token(), home(), now);
        people.introduce(id(1), Some(&name(&format!("Toad {round}"))), (false, false));
        assert_eq!(people.set_moderator(id(1), true), Ok(()));
        people.hold_seat(id(1), until);
        people.leave(id(1), "lost their connection");
    }
    assert!(people.seats.len() <= SEATS_KEPT);
    assert_eq!(people.host_seat_name().map(Name::as_str), Some("Mario"));
}

#[test]
fn a_bridge_introduces_itself_once() {
    let now = Instant::now();
    let mut people = people(&["Mario", "Luigi"], now);
    // Not the host by saying so later, and not renamed.
    let as_host = (true, true);
    assert_eq!(people.introduce(id(1), Some(&name("Wario")), as_host), None);
    assert_eq!(people.name_of(id(1)), "Luigi");
    assert_eq!(people.role_of(id(1)), Role::Player);
}

#[test]
fn what_a_player_says_reaches_everyone_once_and_commands_reach_nobody() {
    let now = Instant::now();
    let mut people = people(&["Mario", "Luigi"], now);
    heard(&mut people, id(0));
    heard(&mut people, id(1));

    let hello = message("hello");
    assert_eq!(
        people.say(id(1), 0, &hello, now),
        Spoken::Chat(hello.clone())
    );
    // The same message again, as each is sent more than once.
    assert_eq!(people.say(id(1), 0, &hello, now), Spoken::Nothing);
    assert_eq!(heard(&mut people, id(0)), ["Luigi: hello"]);
    assert_eq!(heard(&mut people, id(1)), ["Luigi: hello"]);

    let list = people.say(id(1), 1, &message("/list"), now);
    assert!(matches!(list, Spoken::Command(ChatCommand::List, _)));
    assert_eq!(
        people.say(id(1), 2, &message("/dance"), now),
        Spoken::Nothing
    );
    assert_eq!(heard(&mut people, id(0)), Vec::<String>::new());
    assert_eq!(heard(&mut people, id(1)).len(), 1);
}

#[test]
fn a_flood_of_messages_is_cut_off_until_time_passes() {
    let now = Instant::now();
    let mut people = people(&["Mario", "Luigi"], now);
    let spam = message("spam");
    let sent = |people: &mut People, ids: std::ops::Range<u16>, when: Instant| {
        ids.filter(|&id_| people.say(id(1), id_, &spam, when) != Spoken::Nothing)
            .count()
    };
    assert_eq!(sent(&mut people, 0..20, now), 5);
    assert_eq!(sent(&mut people, 20..40, now + SAY_INTERVAL), 1);
    assert_eq!(sent(&mut people, 40..60, now + Duration::from_secs(60)), 5);
}

#[test]
fn moderators_are_made_and_unmade_but_never_the_host() {
    let now = Instant::now();
    let mut people = people(&["Mario", "Luigi"], now);
    assert_eq!(people.set_moderator(id(1), true), Ok(()));
    assert_eq!(people.role_of(id(1)), Role::Moderator);
    assert!(people.set_moderator(id(1), true).is_err());
    assert!(
        people
            .set_moderator(id(0), false)
            .is_err_and(|why| why.contains("host"))
    );
    assert_eq!(people.set_moderator(id(1), false), Ok(()));
    assert!(people.set_moderator(id(1), false).is_err());
    assert!(people.set_moderator(id(9), true).is_err());
}

#[test]
fn players_are_found_by_number_or_by_name_in_any_case() {
    let now = Instant::now();
    let people = people(&["Mario", "Luigi"], now);
    assert_eq!(people.find(&Target::Number(1)), Ok(id(1)));
    assert_eq!(people.find(&Target::Name("LUIGI".to_owned())), Ok(id(1)));
    assert!(people.find(&Target::Number(5)).is_err());
    assert!(people.find(&Target::Name("Peach".to_owned())).is_err());
}

#[test]
fn the_roster_goes_when_it_changes_and_leaving_is_announced() {
    let now = Instant::now();
    let mut people = people(&["Mario", "Luigi"], now);
    let rosters = |people: &mut People| {
        let packets = people.packets_for(id(0), false, false);
        packets
            .iter()
            .filter(|packet| matches!(packet, Packet::Roster(_)))
            .count()
    };
    assert_eq!(rosters(&mut people), 1);
    assert_eq!(rosters(&mut people), 0);
    heard(&mut people, id(0));

    people.leave(id(1), "left");
    assert_eq!(rosters(&mut people), 1);
    assert_eq!(heard(&mut people, id(0)), ["Luigi left"]);
    assert_eq!(people.listing(), ["0 Mario (host)"]);
}

/// Each change of outfit sends everyone the roster; a bridge that flips between two
/// outfits must not have it sent on every tick.
#[test]
fn a_bridge_changes_outfit_only_so_often_and_a_change_refused_lands_when_asked_again() {
    let now = Instant::now();
    let mut people = people(&["Mario", "Luigi"], now);
    let roster_sent = |people: &mut People| {
        let packets = people.packets_for(id(0), false, false);
        packets
            .iter()
            .any(|packet| matches!(packet, Packet::Roster(_)))
    };
    roster_sent(&mut people);
    let (red, blue) = (Outfit::all().next(), Outfit::all().nth(1));
    let (Some(red), Some(blue)) = (red, blue) else {
        unreachable!("there are outfits");
    };

    // A hundred flips in a second, a roster looked for after each, as at every tick.
    let flips = (0..100_u32)
        .filter(|&flip| {
            let outfit = if flip % 2 == 0 { red } else { blue };
            let at = now + WEAR_INTERVAL * flip / 100;
            people.wear_asked(id(1), outfit, at);
            roster_sent(&mut people)
        })
        .count();
    assert!(flips <= 3, "{flips} rosters sent");

    // A change refused is made when the bridge asks again, as it does each second.
    let worn = |people: &People| people.roster().get(1).map(|entry| entry.outfit);
    let later = now + WEAR_INTERVAL * 5;
    for outfit in [red, blue, red] {
        people.wear_asked(id(1), outfit, later);
    }
    assert_eq!(worn(&people), Some(blue));
    people.wear_asked(id(1), red, later + WEAR_INTERVAL);
    assert_eq!(worn(&people), Some(red));
}
