use super::{
    Ack, ChatLine, Coin, DecodeError, GameSettings, HideAndSeek, Hit, HitKind, Hunt, HuntPhase,
    Hurt, Interaction, MAX_COIN_VALUE, MAX_HOST_PASSWORD_LENGTH, MAX_OBJECTS_PER_PACKET,
    MAX_PACKET_SIZE, MAX_PHASE_SECONDS, Message, Mode, Name, OBJECT_STATE_SIZE, ObjectSet,
    ObjectState, ObjectUpdate, Outfit, PLAYER_STATE_SIZE, PROGRESS_SIZE, Packet, Phase, Ping,
    PlayerId, PlayerSet, PlayerState, PlayerUpdate, Position, Progress, Race, RejectReason,
    RemoveReason, Role, RosterEntry, RoundPhase, Rule, Rules, Sighting, Star, StarNews, Stream,
    Tag, TagPhase, Terms, Timer, UNCOUNTED_COIN, WORLD_INPUTS_SIZE, WhereAmI, Whereabouts,
    WorldInputs, is_newer_id, is_newer_sequence,
};
use super::{Features, MAX_BUNDLE_SIZE, bundle, unbundle};

fn message(text: &str) -> Message {
    Message::new(text).unwrap_or_else(|| unreachable!("the test's message is not empty"))
}

fn token(byte: u8) -> super::secure::Token {
    super::secure::Token::from_bytes([byte; super::secure::TOKEN_SIZE])
}

#[test]
fn a_slot_names_a_player_only_within_the_session_s_slots() {
    let last = usize::from(super::MAX_PLAYERS) - 1;
    assert_eq!(PlayerId::from_index(0), PlayerId::new(0));
    assert_eq!(
        PlayerId::from_index(last).map(PlayerId::get),
        u8::try_from(last).ok()
    );
    assert_eq!(PlayerId::from_index(last + 1), None);
    // Past a byte's range, not cut down into it: slot 256 is not player 0.
    assert_eq!(PlayerId::from_index(256), None);
}

#[test]
fn a_token_shown_on_returning_is_whole_or_not_there() {
    let returning = Packet::Introduce {
        name: None,
        outfit: None,
        host_password: String::new(),
        returning: Some(token(3)),
    }
    .encode();
    // The token's length is its last but sixteen byte: any other length is no token.
    let at = returning.len() - super::secure::TOKEN_SIZE - 1;
    for length in [1, 15, 17, 255] {
        let mut damaged = returning.clone();
        if let Some(byte) = damaged.get_mut(at) {
            *byte = length;
        }
        damaged.resize(at + 1 + usize::from(length), 3);
        assert_eq!(Packet::decode(&damaged), Err(DecodeError::Malformed));
    }
}

fn roster_entry(player: u8, role: Role, name: &str) -> RosterEntry {
    RosterEntry {
        player: id(player),
        role,
        outfit: Outfit::of_player(id(player)),
        name: Name::new(name).unwrap_or_else(|| unreachable!("the test's name is not empty")),
    }
}

#[test]
fn chat_text_that_is_not_clean_is_refused_on_the_way_in() {
    let say = Packet::Say {
        id: 1,
        text: message("hi"),
    };
    let mut bytes = say.encode();
    assert_eq!(Packet::decode(&bytes), Ok(say));
    // A control character where the "i" was.
    if let Some(last) = bytes.last_mut() {
        *last = 0x07;
    }
    assert_eq!(Packet::decode(&bytes), Err(DecodeError::Malformed));
}

#[test]
fn hit_ids_count_as_newer_across_the_wrap_but_not_backwards() {
    assert!(is_newer_id(0, None));
    assert!(is_newer_id(6, Some(5)));
    assert!(is_newer_id(0, Some(u16::MAX)));
    assert!(!is_newer_id(5, Some(5)));
    assert!(!is_newer_id(4, Some(5)));
}

#[test]
fn sequence_numbers_count_as_newer_up_to_half_the_range_ahead() {
    assert!(is_newer_sequence(0, None));
    assert!(is_newer_sequence(6, Some(5)));
    assert!(is_newer_sequence(0, Some(u32::MAX)));
    assert!(!is_newer_sequence(5, Some(5)));
    assert!(!is_newer_sequence(4, Some(5)));
    // The furthest ahead still taken as newer, and the first taken as a late one instead.
    assert!(is_newer_sequence(u32::MAX / 2 - 1, Some(0)));
    assert!(!is_newer_sequence(u32::MAX / 2, Some(0)));
}

#[test]
fn kinds_match_the_games_codes() {
    for kind in [HitKind::Punch, HitKind::Kick, HitKind::Trip] {
        assert_eq!(HitKind::from_code(kind.code()), Some(kind));
    }
    assert_eq!(HitKind::from_code(0), None);
    assert_eq!(HitKind::from_code(4), None);
}

#[test]
fn whereabouts_come_from_the_slot_layout_and_compare_only_within_an_area() {
    let mut state = [0; PLAYER_STATE_SIZE];
    // active, areaIndex 2, levelNum 0x0110, then pos = (3, 4, 0).
    state[..4].copy_from_slice(&[1, 2, 1, 0x10]);
    state[4..8].copy_from_slice(&3.0_f32.to_be_bytes());
    state[8..12].copy_from_slice(&4.0_f32.to_be_bytes());
    let here = Whereabouts::of(&state);
    assert_eq!((here.level, here.area), (0x0110, 2));
    assert_eq!(here.position, [3.0, 4.0, 0.0]);
    // Written back, a state says the same, and nothing more.
    assert_eq!(here.state(), state);

    let origin = Whereabouts {
        position: [0.0; 3],
        ..here
    };
    assert_eq!(here.distance_to(&origin), Some(5.0));
    let elsewhere = Whereabouts { area: 3, ..origin };
    assert_eq!(here.distance_to(&elsewhere), None);
}

fn id(value: u8) -> PlayerId {
    PlayerId::new(value).unwrap_or(PlayerId(0))
}

fn state(marker: u8) -> PlayerState {
    [marker; PLAYER_STATE_SIZE]
}

fn world(marker: u8) -> WorldInputs {
    [marker; WORLD_INPUTS_SIZE]
}

fn object(id: u16) -> ObjectState {
    let mut state = [u8::try_from(id % 256).unwrap_or(0); OBJECT_STATE_SIZE];
    state[..2].copy_from_slice(&id.to_be_bytes());
    state
}

fn set_of(ids: &[u16]) -> ObjectSet {
    let mut set = ObjectSet::default();
    for &id in ids {
        set.insert(id);
    }
    set
}

fn full_object_updates() -> Packet {
    Packet::ObjectUpdates {
        level: -1,
        area: 2,
        owned: set_of(&[1, 240]),
        gone: set_of(&[3]),
        // Spawner 240's children, the highest names there are.
        children: Some((0..48).map(|key| 0x8000 | (240 << 7) | key).collect()),
        states: (1..=8)
            .map(|number| ObjectUpdate {
                owner: id(15),
                sequence: u32::MAX,
                state: object(number),
            })
            .collect(),
    }
}

fn full_snapshot() -> Packet {
    Packet::Snapshot {
        tick: 7,
        present: 0xFFFE,
        players: (1..16)
            .map(|player| PlayerUpdate {
                player: id(player),
                sequence: u32::from(player) << 24,
                state: state(player),
            })
            .collect(),
    }
}

/// One of each kind of packet of joining.
fn joining_packets() -> Vec<Packet> {
    vec![
        Packet::Hello {
            cookie: 0,
            game: 0,
            handshake: vec![],
        },
        Packet::Hello {
            cookie: u64::MAX,
            game: u8::MAX,
            handshake: vec![9; 48],
        },
        Packet::Challenge {
            cookie: 7,
            salt: [3; 16],
        },
        Packet::Accept {
            handshake: vec![4; 60],
        },
        Packet::Sealed {
            nonce: 5,
            sealed: vec![6; 40],
        },
        Packet::Welcome {
            player: id(15),
            token: token(9),
            features: Features::from_bytes([0x80, 0, 0, 1]),
        },
        Packet::Rejected(RejectReason::Full),
        Packet::Rejected(RejectReason::WrongVersion),
        Packet::Rejected(RejectReason::WrongPassword),
        Packet::Rejected(RejectReason::WrongGame(3)),
        Packet::Rejected(RejectReason::OtherSave),
    ]
}

/// One of each kind of packet, some at their largest.
fn every_packet() -> Vec<Packet> {
    let mut packets = joining_packets();
    packets.extend([
        Packet::Removed(RemoveReason::Kicked),
        Packet::Removed(RemoveReason::Banned),
        Packet::Removed(RemoveReason::Ended),
        Packet::Removed(RemoveReason::Restarting),
        Packet::State {
            sequence: 0xDEAD_BEEF,
            state: state(3),
        },
        full_snapshot(),
        Packet::Snapshot {
            tick: 0,
            present: 0b1010,
            players: vec![],
        },
        Packet::Bye { returning: false },
        Packet::Bye { returning: true },
        Packet::Alive {
            sequence: 9,
            away: false,
        },
        Packet::Alive {
            sequence: u32::MAX,
            away: true,
        },
        Packet::OfferWorld(Box::new(world(4))),
        Packet::World(Box::new(world(5))),
        Packet::Ping { id: 0x0102_0304 },
        Packet::Pong { id: u32::MAX },
        Packet::Hits(vec![]),
        Packet::Hits(vec![
            Hit {
                target: id(3),
                kind: HitKind::Punch,
                id: 1,
            },
            Hit {
                target: id(15),
                kind: HitKind::Trip,
                id: u16::MAX,
            },
        ]),
        Packet::Hurts(vec![Hurt {
            attacker: id(0),
            kind: HitKind::Kick,
            id: 7,
        }]),
        Packet::Objects {
            level: 16,
            area: 4,
            sequence: 0x0102_0304,
            gone: set_of(&[2, 200]),
            gone_children: vec![0x8000 | (2 << 7) | 5],
            states: vec![object(1), object(240), object(0x8000 | (3 << 7))],
        },
        full_object_updates(),
        Packet::Progress(Box::new(Progress::from_bytes([1; PROGRESS_SIZE]))),
        Packet::SessionProgress(Box::default()),
        Packet::Coins(vec![coin(0, 1), coin(240, 5)]),
        Packet::CoinsCollected(vec![coin(0x8000 | (3 << 7) | 9, 2), coin(5, 0)]),
        Packet::Acks(vec![]),
        Packet::Acks(
            Stream::ALL
                .into_iter()
                .map(|stream| Ack {
                    stream,
                    id: u16::MAX,
                })
                .collect(),
        ),
        Packet::Rules(Rules::ALLOWED),
        Packet::Rules(
            Rules::ALLOWED
                .with(Rule::Warps, false)
                .with(Rule::Bots, false)
                .with(Rule::Hits, false),
        ),
        Packet::Settings(GameSettings::DEFAULT),
        // Every choice not the default, and the strongest knockback.
        Packet::Settings(GameSettings::decode([23, 2])),
        pinged(),
        Packet::Stars(Vec::new()),
        Packet::Stars(vec![
            star_news(0, Sighting::Collected),
            star_news(u16::MAX, Sighting::Seen),
        ]),
        Packet::Reached { level: 9, area: 2 },
        Packet::Reached {
            level: i16::MIN,
            area: u8::MAX,
        },
        Packet::Timer(Timer::default()),
        timer(),
    ]);
    packets.extend(mode_packets());
    let mods = crate::mods::tests::every_mod_message();
    packets.extend(mods.into_iter().map(Packet::Mods));
    let offers = crate::offers::tests::every_offer_message();
    packets.extend(offers.into_iter().map(Packet::Offers));
    packets
}

/// The games a session may play, each in each of its phases, some at their largest.
fn mode_packets() -> Vec<Packet> {
    vec![
        Packet::Mode(None),
        hide_and_seek(Phase::Hiding, 30, 0b1, 0b1110),
        hide_and_seek(Phase::Seeking, MAX_PHASE_SECONDS, 0x8001, 0x7FFE),
        Packet::Mode(Some(Mode::Race(Race { seconds_left: 0 }))),
        Packet::Mode(Some(Mode::Race(Race {
            seconds_left: MAX_PHASE_SECONDS,
        }))),
        hunt(HuntPhase::HeadStart, 10, 0b1, 0b1110),
        hunt(HuntPhase::Hunting, MAX_PHASE_SECONDS, 0x8001, 0x7FFE),
        where_am_i(RoundPhase::Look, 15, 0, Some((i16::MAX, u8::MAX))),
        where_am_i(RoundPhase::Back, 5, u8::MAX, Some((1, 0))),
        where_am_i(RoundPhase::Seek, MAX_PHASE_SECONDS, 7, Some((9, 1))),
        where_am_i(RoundPhase::Rest, 0, 8, None),
        tag(TagPhase::HeadStart, 10, Some(id(0))),
        tag(TagPhase::Tagging, MAX_PHASE_SECONDS, Some(id(15))),
        tag(TagPhase::Tagging, 0, None),
    ]
}

fn tag(phase: TagPhase, seconds_left: u16, it: Option<PlayerId>) -> Packet {
    Packet::Mode(Some(Mode::Tag(Tag {
        phase,
        seconds_left,
        it,
    })))
}

/// A game of tag reads back only with a phase there is, its seconds in bounds, and as who
/// is it a player's number or nobody's.
#[test]
fn tag_reads_back_only_as_a_game_there_can_be() {
    let kind_at = super::HEADER_SIZE - 1;
    let good = tag(TagPhase::Tagging, 90, Some(id(3))).encode();
    let changed = |at: usize, bytes: &[u8]| {
        let mut packet = good.clone();
        if let Some(field) = packet.get_mut(at..at + bytes.len()) {
            field.copy_from_slice(bytes);
        }
        Packet::decode(&packet)
    };
    let bad = Err(DecodeError::Malformed);
    let (phase_at, seconds_at, it_at) = (kind_at + 2, kind_at + 3, kind_at + 5);
    assert_eq!(changed(phase_at, &[0]), bad);
    assert_eq!(changed(phase_at, &[3]), bad);
    assert_eq!(
        changed(seconds_at, &(MAX_PHASE_SECONDS + 1).to_be_bytes()),
        bad
    );
    // Player 16 is nobody's number, and only 0xFF says nobody.
    assert_eq!(changed(it_at, &[16]), bad);
    assert_eq!(changed(it_at, &[0xFE]), bad);
    let nobody = changed(it_at, &[0xFF]);
    assert_eq!(nobody, Ok(tag(TagPhase::Tagging, 90, None)));
    for length in 5..good.len() {
        let cut = good.get(..length).unwrap_or_default();
        assert!(Packet::decode(cut).is_err(), "length {length}");
    }
    let mut longer = good.clone();
    longer.push(0);
    assert_eq!(Packet::decode(&longer), bad);
}

/// A star of level 10's first area, as a probe of a running game found one.
fn star_news(id: u16, sighting: Sighting) -> StarNews {
    StarNews {
        id,
        sighting,
        star: Star {
            level: 10,
            area: 1,
            parameters: 0x7800_012A,
            position: Position::new([-1200.5, 300.0, 4500.25])
                .unwrap_or_else(|| unreachable!("the test's place is one")),
        },
    }
}

/// Only stars there can be read back: a sighting there is, at a place, no more of them
/// than a packet carries, and nothing cut short or added to. A race has no more seconds
/// than a phase may.
#[test]
fn stars_and_races_read_back_only_as_they_can_be() {
    let good = Packet::Stars(vec![star_news(7, Sighting::Collected)]).encode();
    let first = super::HEADER_SIZE + 1;
    let changed = |at: usize, bytes: &[u8]| {
        let mut packet = good.clone();
        if let Some(field) = packet.get_mut(at..at + bytes.len()) {
            field.copy_from_slice(bytes);
        }
        Packet::decode(&packet)
    };
    // The sighting, after the number; and the place's height, after the parameters.
    assert_eq!(changed(first + 2, &[0]), Err(DecodeError::Malformed));
    assert_eq!(changed(first + 2, &[3]), Err(DecodeError::Malformed));
    let nan = f32::NAN.to_be_bytes();
    assert_eq!(changed(first + 14, &nan), Err(DecodeError::Malformed));
    assert_eq!(changed(first - 1, &[9]), Err(DecodeError::Malformed));
    for length in super::HEADER_SIZE..good.len() {
        let cut = good.get(..length).unwrap_or_default();
        assert!(Packet::decode(cut).is_err(), "length {length}");
    }
    let mut longer = good.clone();
    longer.push(0);
    assert_eq!(Packet::decode(&longer), Err(DecodeError::Malformed));
    // The encoder keeps a packet decodable by sending eight.
    let many = Packet::Stars(vec![star_news(1, Sighting::Seen); 9]).encode();
    let read = Packet::decode(&many);
    assert!(matches!(read, Ok(Packet::Stars(list)) if list.len() == 8));

    let race = Packet::Mode(Some(Mode::Race(Race { seconds_left: 5 }))).encode();
    let mut too_long = race.clone();
    let seconds_at = too_long.len() - 2;
    if let Some(field) = too_long.get_mut(seconds_at..) {
        field.copy_from_slice(&(MAX_PHASE_SECONDS + 1).to_be_bytes());
    }
    assert_eq!(Packet::decode(&too_long), Err(DecodeError::Malformed));
    let cut = race.get(..race.len() - 1).unwrap_or_default();
    assert_eq!(Packet::decode(cut), Err(DecodeError::Malformed));
    assert_eq!(Stream::from_code(Stream::Stars.code()), Some(Stream::Stars));
}

/// A game of hide-and-seek as the wire carries it, its sides as bits by player number.
fn hide_and_seek(phase: Phase, seconds_left: u16, seekers: u16, hiders: u16) -> Packet {
    let set = |bits: u16| {
        (0..16)
            .filter(|number| bits & (1 << number) != 0)
            .map(id)
            .collect::<PlayerSet>()
    };
    Packet::Mode(Some(Mode::HideAndSeek(HideAndSeek {
        phase,
        seconds_left,
        seekers: set(seekers),
        hiders: set(hiders),
    })))
}

/// Only a game there is reads as one: no mode or phase not known, no more seconds than a
/// phase may have, nobody on both sides, and nothing cut short or added to.
#[test]
fn a_mode_reads_back_only_as_a_game_there_can_be() {
    let good = hide_and_seek(Phase::Seeking, 90, 0b1, 0b110).encode();
    let kind_at = super::HEADER_SIZE - 1;
    let changed = |at: usize, bytes: &[u8]| {
        let mut packet = good.clone();
        if let Some(field) = packet.get_mut(at..at + bytes.len()) {
            field.copy_from_slice(bytes);
        }
        Packet::decode(&packet)
    };
    // The mode's code, the phase, the seconds left, and the seekers, in turn.
    let (mode_at, phase_at) = (kind_at + 1, kind_at + 2);
    let (seconds_at, seekers_at) = (kind_at + 3, kind_at + 5);
    assert_eq!(changed(mode_at, &[6]), Err(DecodeError::Malformed));
    assert_eq!(changed(phase_at, &[0]), Err(DecodeError::Malformed));
    assert_eq!(changed(phase_at, &[3]), Err(DecodeError::Malformed));
    let too_long = (MAX_PHASE_SECONDS + 1).to_be_bytes();
    assert_eq!(changed(seconds_at, &too_long), Err(DecodeError::Malformed));
    // Player 1 a seeker and a hider at once.
    assert_eq!(changed(seekers_at, &[0, 0b11]), Err(DecodeError::Malformed));
    for length in 5..good.len() {
        let cut = good.get(..length).unwrap_or_default();
        assert!(Packet::decode(cut).is_err(), "length {length}");
    }
    let mut longer = good.clone();
    longer.push(0);
    assert_eq!(Packet::decode(&longer), Err(DecodeError::Malformed));
    // No game is the code alone.
    let mut none = Packet::Mode(None).encode();
    assert_eq!(Packet::decode(&none), Ok(Packet::Mode(None)));
    none.push(1);
    assert_eq!(Packet::decode(&none), Err(DecodeError::Malformed));
}

/// A hunt as the wire carries it, its sides as bits by player number.
fn hunt(phase: HuntPhase, seconds_left: u16, runners: u16, hunters: u16) -> Packet {
    let Packet::Mode(Some(Mode::HideAndSeek(game))) =
        hide_and_seek(Phase::Hiding, seconds_left, runners, hunters)
    else {
        unreachable!("hide_and_seek gives a game of hide-and-seek")
    };
    Packet::Mode(Some(Mode::Hunt(Hunt {
        phase,
        seconds_left,
        runners: game.seekers,
        hunters: game.hiders,
    })))
}

fn where_am_i(phase: RoundPhase, seconds_left: u16, trip: u8, place: Option<(i16, u8)>) -> Packet {
    Packet::Mode(Some(Mode::WhereAmI(WhereAmI {
        phase,
        seconds_left,
        trip,
        place,
    })))
}

/// A hunt reads back only with a phase there is, its seconds in bounds and nobody on both
/// sides; "Where am I?" only with a place, a level past 0, while everyone is taken
/// somewhere and none otherwise.
#[test]
fn hunts_and_rounds_read_back_only_as_games_there_can_be() {
    let kind_at = super::HEADER_SIZE - 1;
    let changed = |good: &[u8], at: usize, bytes: &[u8]| {
        let mut packet = good.to_vec();
        if let Some(field) = packet.get_mut(at..at + bytes.len()) {
            field.copy_from_slice(bytes);
        }
        Packet::decode(&packet)
    };
    let bad = Err(DecodeError::Malformed);
    let (phase_at, seconds_at) = (kind_at + 2, kind_at + 3);
    let too_long = (MAX_PHASE_SECONDS + 1).to_be_bytes();

    let good = hunt(HuntPhase::Hunting, 90, 0b1, 0b110).encode();
    assert_eq!(changed(&good, phase_at, &[0]), bad);
    assert_eq!(changed(&good, phase_at, &[3]), bad);
    assert_eq!(changed(&good, seconds_at, &too_long), bad);
    // Player 1 a runner and a hunter at once.
    let runners_at = kind_at + 5;
    assert_eq!(changed(&good, runners_at, &[0, 0b11]), bad);

    let good = where_am_i(RoundPhase::Look, 15, 3, Some((9, 1))).encode();
    let (level_at, area_at) = (kind_at + 6, kind_at + 8);
    assert_eq!(changed(&good, phase_at, &[0]), bad);
    assert_eq!(changed(&good, phase_at, &[5]), bad);
    assert_eq!(changed(&good, seconds_at, &too_long), bad);
    // No level, or one below the first, while everyone is to be taken there.
    assert_eq!(changed(&good, level_at, &[0, 0]), bad);
    assert_eq!(changed(&good, level_at, &[0xFF, 0xFF]), bad);
    // A place while everyone rests, which must have none, and none while they seek, who
    // are still to be taken back if they were not.
    assert_eq!(changed(&good, phase_at, &[4]), bad);
    let resting = where_am_i(RoundPhase::Rest, 5, 3, None).encode();
    assert_eq!(changed(&resting, area_at, &[1]), bad);
    let seeking = where_am_i(RoundPhase::Seek, 60, 3, Some((9, 1))).encode();
    assert_eq!(changed(&seeking, level_at, &[0, 0]), bad);
    for good in [good, resting, seeking] {
        for length in 5..good.len() {
            let cut = good.get(..length).unwrap_or_default();
            assert!(Packet::decode(cut).is_err(), "length {length}");
        }
        let mut longer = good.clone();
        longer.push(0);
        assert_eq!(Packet::decode(&longer), Err(DecodeError::Malformed));
    }
}

fn pinged() -> Packet {
    Packet::Pinged(Ping {
        from: id(15),
        id: u16::MAX,
        level: -1,
        area: 7,
        position: Position::new([-6558.5, 0.0, 6464.25])
            .unwrap_or_else(|| unreachable!("the test's place is one")),
    })
}

#[test]
fn settings_from_a_later_version_read_back_as_far_as_they_are_known() {
    // A bit and a knockback no setting of this version has: passed over, the bundle kept.
    let bytes = Packet::Settings(GameSettings::DEFAULT).encode();
    for (at, value) in [(bytes.len() - 2, 0x80), (bytes.len() - 1, 3)] {
        let mut later = bytes.clone();
        if let Some(byte) = later.get_mut(at) {
            *byte = value;
        }
        assert_eq!(
            Packet::decode(&later),
            Ok(Packet::Settings(GameSettings::DEFAULT))
        );
    }
    assert_eq!(
        Packet::Settings(GameSettings::DEFAULT).feature(),
        Some(super::Feature::Settings)
    );
}

#[test]
fn rules_and_pings_read_back_only_as_they_can_be() {
    // A bit that is no rule's, and a place that is none.
    let rules = Packet::Rules(Rules::ALLOWED).encode();
    let mut unknown = rules.clone();
    if let Some(bits) = unknown.last_mut() {
        *bits = 0x80;
    }
    assert_eq!(Packet::decode(&unknown), Err(DecodeError::Malformed));
    let mut nowhere = pinged().encode();
    let at = nowhere.len() - 8;
    if let Some(along) = nowhere.get_mut(at..at + 4) {
        along.copy_from_slice(&f32::NAN.to_be_bytes());
    }
    assert_eq!(Packet::decode(&nowhere), Err(DecodeError::Malformed));
    // A ping from outside the session is no ping.
    let mut stranger = pinged().encode();
    if let Some(from) = stranger.get_mut(super::HEADER_SIZE) {
        *from = 16;
    }
    assert_eq!(Packet::decode(&stranger), Err(DecodeError::Malformed));
    for packet in [Packet::decode(&rules), Ok(pinged())] {
        let Ok(packet) = packet else {
            unreachable!("both read");
        };
        let encoded = packet.encode();
        for length in 5..encoded.len() {
            let cut = encoded.get(..length).unwrap_or_default();
            assert!(Packet::decode(cut).is_err(), "length {length}");
        }
    }
}

/// A timer that runs, at its longest, with stars for the first and last players.
fn timer() -> Packet {
    let mut stars = [0; super::SESSION_SIZE];
    stars[0] = 3;
    stars[15] = u16::MAX;
    Packet::Timer(Timer {
        running: true,
        counted: std::time::Duration::from_millis(u64::from(u32::MAX)),
        stars,
    })
}

/// A timer is read back only with a running flag that is one, and whole: a time past what
/// the wire holds is sent as the most it does.
#[test]
fn a_timer_reads_back_only_as_it_can_be() {
    let good = timer().encode();
    let mut flagged = good.clone();
    if let Some(running) = flagged.get_mut(super::HEADER_SIZE) {
        *running = 2;
    }
    assert_eq!(Packet::decode(&flagged), Err(DecodeError::Malformed));
    for length in super::HEADER_SIZE..good.len() {
        let cut = good.get(..length).unwrap_or_default();
        assert!(Packet::decode(cut).is_err(), "length {length}");
    }
    let mut longer = good.clone();
    longer.push(0);
    assert_eq!(Packet::decode(&longer), Err(DecodeError::Malformed));
    let too_long = Packet::Timer(Timer {
        counted: std::time::Duration::from_hours(60 * 24),
        ..Timer::default()
    });
    let read = Packet::decode(&too_long.encode());
    let most = std::time::Duration::from_millis(u64::from(u32::MAX));
    assert!(matches!(read, Ok(Packet::Timer(timer)) if timer.counted == most));
}

#[test]
fn every_packet_survives_a_round_trip() {
    for packet in every_packet() {
        assert_eq!(Packet::decode(&packet.encode()), Ok(packet));
    }
}

/// The messages of a session, as a bundle carries them: all but what joining sends.
fn every_message() -> Vec<Packet> {
    let joining = joining_packets();
    let mut messages = every_packet();
    messages.retain(|packet| !joining.contains(packet));
    messages
}

#[test]
fn bundles_carry_every_message_in_order_and_fit_a_datagram() {
    let messages = every_message();
    let bundles = bundle(&messages);
    assert!(bundles.len() > 1, "the test's messages fill more than one");
    let mut read = Vec::new();
    for body in &bundles {
        assert!(body.len() <= MAX_BUNDLE_SIZE);
        read.extend(unbundle(body).unwrap_or_default());
    }
    assert_eq!(read, messages);
    // What joining sends travels alone, never in a bundle.
    assert_eq!(bundle(&joining_packets()), Vec::<Vec<u8>>::new());
}

#[test]
fn a_bundle_is_taken_whole_or_not_at_all() {
    let pong = bundle(&[Packet::Pong { id: 7 }]).concat();
    assert_eq!(pong, [0, 5, 11, 0, 0, 0, 7]);
    assert_eq!(unbundle(&[]), Err(DecodeError::Malformed));
    // A message cut short, one with a byte to spare, and a length running past the end.
    assert_eq!(unbundle(&[0, 5, 11, 0, 0, 7]), Err(DecodeError::Malformed));
    assert_eq!(
        unbundle(&[0, 6, 11, 0, 0, 0, 7, 0]),
        Err(DecodeError::Malformed)
    );
    assert_eq!(
        unbundle(&[pong.as_slice(), &[0, 9, 11]].concat()),
        Err(DecodeError::Malformed)
    );
    // A message of joining in a bundle spoils the bundle, as does an empty one.
    let welcome = Packet::Welcome {
        player: id(1),
        token: token(1),
        features: Features::NONE,
    };
    let mut message = Vec::new();
    welcome.encode_message(&mut message);
    let length = u16::try_from(message.len())
        .unwrap_or_default()
        .to_be_bytes();
    let spoiled = [pong.as_slice(), &length, &message].concat();
    assert_eq!(unbundle(&spoiled), Err(DecodeError::Malformed));
    assert_eq!(
        unbundle(&[pong.as_slice(), &[0, 0]].concat()),
        Err(DecodeError::Malformed)
    );
}

#[test]
fn damaged_bundles_are_refused_or_read_as_sound_ones() {
    let mut noise = Noise(0x2545_F491_4F6C_DD1D);
    for body in bundle(&every_message()) {
        for _ in 0..3000 {
            let mut damaged = body.clone();
            for _ in 0..=noise.next() % 4 {
                let at = noise.next() % damaged.len();
                if let Some(byte) = damaged.get_mut(at) {
                    *byte = u8::try_from(noise.next() % 256).unwrap_or_default();
                }
            }
            if noise.next().is_multiple_of(8) {
                damaged.truncate(noise.next() % damaged.len());
            }
            if let Ok(read) = unbundle(&damaged) {
                assert_eq!(unbundle(&bundle(&read).concat()), Ok(read));
            }
        }
    }
}

/// Bytes that differ from run to run of the generator, never from run to run of the test.
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> usize {
        // xorshift64: enough to scatter changes over a packet.
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 16).unwrap_or_default()
    }
}

/// What a server or a bridge may be sent by anyone: packets changed at random. Each must
/// be refused or read as a packet that is itself sound, and none may stop the program.
#[test]
fn damaged_packets_are_refused_or_read_as_sound_ones() {
    let mut noise = Noise(0x9E37_79B9_7F4A_7C15);
    for packet in every_packet() {
        let encoded = packet.encode();
        for _ in 0..3000 {
            let mut damaged = encoded.clone();
            for _ in 0..=noise.next() % 4 {
                let at = noise.next() % damaged.len();
                if let Some(byte) = damaged.get_mut(at) {
                    *byte = u8::try_from(noise.next() % 256).unwrap_or_default();
                }
            }
            // Now and then shorter or longer, as well as changed.
            match noise.next() % 8 {
                0 => damaged.truncate(noise.next() % damaged.len()),
                1 => damaged.extend(std::iter::repeat_n(0xA5, noise.next() % 64)),
                _ => {}
            }
            if let Ok(read) = Packet::decode(&damaged) {
                assert_eq!(Packet::decode(&read.encode()), Ok(read));
            }
        }
    }
}

/// A host password the decoder would refuse goes as none, so the name and token with it
/// still arrive.
#[test]
fn an_introduction_with_a_host_password_that_cannot_be_sent_goes_without_it() {
    for password in ["é", "tab\there", &"x".repeat(MAX_HOST_PASSWORD_LENGTH + 1)] {
        let introduce = |host_password: &str| Packet::Introduce {
            name: Name::new("Luigi"),
            outfit: None,
            host_password: host_password.to_owned(),
            returning: Some(token(8)),
        };
        let decoded = Packet::decode(&introduce(password).encode());
        assert_eq!(decoded, Ok(introduce("")), "{password:?}");
    }
    let longest = "x".repeat(MAX_HOST_PASSWORD_LENGTH);
    let introduce = Packet::Introduce {
        name: None,
        outfit: None,
        host_password: longest,
        returning: None,
    };
    assert_eq!(Packet::decode(&introduce.encode()), Ok(introduce));
}

#[test]
fn names_rosters_and_chat_survive_a_round_trip() {
    let packets = [
        Packet::Introduce {
            name: Name::new("Luigi"),
            outfit: Outfit::named("green"),
            host_password: "open sesame".to_owned(),
            returning: Some(token(8)),
        },
        Packet::Introduce {
            name: None,
            outfit: None,
            host_password: String::new(),
            returning: None,
        },
        Packet::Roster(vec![
            roster_entry(0, Role::Host, "Mario"),
            roster_entry(15, Role::Player, "Player 15"),
        ]),
        Packet::Wear(Outfit::of_player(id(9))),
        Packet::Say {
            id: 7,
            text: message("/kick Luigi"),
        },
        Packet::Said(vec![
            ChatLine {
                id: 1,
                from: Some(id(3)),
                text: message("hello there"),
            },
            ChatLine {
                id: 2,
                from: None,
                text: message("Luigi joined"),
            },
        ]),
    ];
    for packet in packets {
        assert_eq!(Packet::decode(&packet.encode()), Ok(packet));
    }
}

#[test]
fn session_size_matches_the_player_limit() {
    assert_eq!(usize::from(super::MAX_PLAYERS), super::SESSION_SIZE);
}

#[test]
fn the_largest_packets_fit_one_datagram() {
    // MAX_PACKET_SIZE sizes receive buffers: the larger of the two packets that can be
    // full, and no other packet may be larger.
    let snapshot = full_snapshot().encode().len();
    let objects = full_object_updates().encode().len();
    assert_eq!(snapshot.max(objects), MAX_PACKET_SIZE);
    assert_eq!(snapshot, super::FULL_SNAPSHOT_SIZE);
    assert_eq!(objects, super::FULL_OBJECT_UPDATES_SIZE);
    assert!(Packet::World(Box::new(world(0))).encode().len() <= MAX_PACKET_SIZE);
    // Under the typical internet MTU minus IP and UDP headers, so it is never fragmented.
    assert!(snapshot.max(objects) <= 1500 - 48);
}

#[test]
fn a_challenge_is_no_larger_than_the_hello_it_answers() {
    let empty = Packet::Hello {
        cookie: 0,
        game: 0,
        handshake: vec![],
    };
    let hello = empty.encode().len();
    let challenge = Packet::Challenge {
        cookie: 1,
        salt: [0; 16],
    };
    assert!(challenge.encode().len() <= hello);
    // The server's other answers to a stranger are no larger either.
    let rejected = Packet::Rejected(RejectReason::WrongPassword);
    assert!(rejected.encode().len() <= hello);
}

#[test]
fn hello_padding_must_be_zeros_and_seals_must_hold_a_tag() {
    let mut hello = Packet::Hello {
        cookie: 1,
        game: 1,
        handshake: vec![2; 3],
    }
    .encode();
    if let Some(last) = hello.last_mut() {
        *last = 1;
    }
    assert_eq!(Packet::decode(&hello), Err(DecodeError::Malformed));

    // Unpadded, it would draw a larger answer than itself to whatever address it names.
    let short = Packet::Hello {
        cookie: 1,
        game: 1,
        handshake: vec![],
    }
    .encode();
    let unpadded = short.get(..super::HEADER_SIZE + 10).unwrap_or_default();
    assert_eq!(Packet::decode(unpadded), Err(DecodeError::Malformed));

    let tagless = Packet::Sealed {
        nonce: 0,
        sealed: vec![0; 15],
    };
    let decoded = Packet::decode(&tagless.encode());
    assert_eq!(decoded, Err(DecodeError::Malformed));
}

#[test]
fn a_hello_names_its_game_after_the_cookie_and_cut_short_is_rejected() {
    let hello = Packet::Hello {
        cookie: 0x0102_0304_0506_0708,
        game: 3,
        handshake: vec![9; 48],
    };
    let encoded = hello.encode();
    assert_eq!(
        encoded.get(..16),
        Some(&b"B3NP\x1F\x01\x01\x02\x03\x04\x05\x06\x07\x08\x03\x30"[..])
    );
    // Longer than the padding reaches, so every byte of it is needed.
    for length in 5..encoded.len() {
        let truncated = encoded.get(..length).unwrap_or_default();
        assert!(Packet::decode(truncated).is_err(), "length {length}");
    }
    assert_eq!(Packet::decode(&encoded), Ok(hello));
}

#[test]
fn the_largest_bundle_sealed_fits_a_datagram_buffer() {
    let sealed = Packet::Sealed {
        nonce: u64::MAX,
        sealed: vec![0; MAX_BUNDLE_SIZE + super::secure::TAG_SIZE],
    };
    assert_eq!(sealed.encode().len(), super::MAX_DATAGRAM_SIZE);
    // And the largest message, sealed by itself.
    let largest = bundle(&[full_snapshot()]).concat();
    assert!(largest.len() <= MAX_BUNDLE_SIZE);
    assert_eq!(largest.len(), 2 + MAX_PACKET_SIZE - 5);
}

#[test]
fn state_layout_matches_the_documented_format() {
    let encoded = Packet::State {
        sequence: 0x0102_0304,
        state: state(9),
    }
    .encode();
    assert_eq!(
        encoded.get(..10),
        Some(&b"B3NP\x1F\x04\x01\x02\x03\x04"[..])
    );
    assert_eq!(encoded.len(), 10 + PLAYER_STATE_SIZE);
}

#[test]
fn a_servers_terms_read_back_with_a_save_of_its_own_or_none() {
    for save in [None, Some(1), Some(0x0102_0304_0506_0708), Some(u64::MAX)] {
        for mods in [0, 1, u8::MAX] {
            let terms = Packet::Terms(Terms { save, mods });
            assert_eq!(Packet::decode(&terms.encode()), Ok(terms));
        }
    }
    // Cut short, they are no packet.
    let whole = Packet::Terms(Terms {
        save: Some(7),
        mods: 2,
    })
    .encode();
    let short = whole.get(..whole.len() - 1).unwrap_or_default();
    assert_eq!(Packet::decode(short), Err(DecodeError::Malformed));
}

#[test]
fn foreign_and_future_packets_are_told_apart() {
    assert_eq!(Packet::decode(b"GET / HTTP/1.1"), Err(DecodeError::NotOurs));
    assert_eq!(Packet::decode(b""), Err(DecodeError::NotOurs));
    assert_eq!(
        Packet::decode(b"B3NP\x63\x01"),
        Err(DecodeError::WrongVersion(99))
    );
}

#[test]
fn every_truncation_and_extension_is_rejected() {
    for packet in [
        Packet::Welcome {
            player: id(1),
            token: token(1),
            features: Features::NONE,
        },
        Packet::Introduce {
            name: Name::new("Luigi"),
            outfit: None,
            host_password: String::new(),
            returning: Some(token(2)),
        },
        Packet::Bye { returning: true },
        Packet::State {
            sequence: 1,
            state: state(1),
        },
        full_snapshot(),
        Packet::World(Box::new(world(1))),
        Packet::Pong { id: 1 },
        Packet::Alive {
            sequence: 1,
            away: false,
        },
        Packet::Hurts(vec![Hurt {
            attacker: id(2),
            kind: HitKind::Punch,
            id: 1,
        }]),
        full_object_updates(),
        // One reason has a byte after it, and the others none.
        Packet::Rejected(RejectReason::Full),
        Packet::Rejected(RejectReason::WrongGame(2)),
    ] {
        let encoded = packet.encode();
        for length in 5..encoded.len() {
            let truncated = encoded.get(..length).unwrap_or_default();
            assert!(Packet::decode(truncated).is_err(), "length {length}");
        }
        let mut extended = encoded.clone();
        extended.push(0);
        assert_eq!(Packet::decode(&extended), Err(DecodeError::Malformed));
    }
}

#[test]
fn out_of_range_values_are_rejected() {
    assert_eq!(
        Packet::decode(b"B3NP\x1F\x02\x10"),
        Err(DecodeError::Malformed)
    );
    assert_eq!(
        Packet::decode(b"B3NP\x1F\x03\x06"),
        Err(DecodeError::Malformed)
    );
    assert_eq!(Packet::decode(b"B3NP\x1F\x63"), Err(DecodeError::Malformed));
    // Hits beyond the per-packet limit, an unknown kind, and a target outside the session.
    let mut nine_hits = b"B3NP\x1F\x0C\x09".to_vec();
    nine_hits.extend(std::iter::repeat_n([1, 1, 0, 1], 9).flatten());
    assert_eq!(Packet::decode(&nine_hits), Err(DecodeError::Malformed));
    assert_eq!(
        Packet::decode(b"B3NP\x1F\x0C\x01\x01\x04\0\x01"),
        Err(DecodeError::Malformed)
    );
    assert_eq!(
        Packet::decode(b"B3NP\x1F\x0D\x01\x10\x01\0\x01"),
        Err(DecodeError::Malformed)
    );
    // A snapshot can never list sixteen others.
    let mut too_many = b"B3NP\x1F\x05\0\0\0\0\xFF\xFF\x10".to_vec();
    too_many.extend(std::iter::repeat_n(0, 16 * (1 + 4 + PLAYER_STATE_SIZE)));
    assert_eq!(Packet::decode(&too_many), Err(DecodeError::Malformed));
    // A state for player 1, who the present mask says is not there.
    let mut absent = b"B3NP\x1F\x05\0\0\0\0\0\x01\x01\x01".to_vec();
    absent.extend(std::iter::repeat_n(0, 4 + PLAYER_STATE_SIZE));
    assert_eq!(Packet::decode(&absent), Err(DecodeError::Malformed));
}

#[test]
fn object_states_must_name_objects_and_fit_the_limit() {
    let objects = |gone_children: &[u16], states: Vec<ObjectState>| {
        // Objects, level 16, area 1, send slot 5, no numbered object gone.
        let mut encoded = b"B3NP\x1F\x12\0\x10\x01\0\0\0\x05".to_vec();
        encoded.extend([0; 32]);
        encoded.push(u8::try_from(gone_children.len()).unwrap_or(0));
        for name in gone_children {
            encoded.extend(name.to_be_bytes());
        }
        encoded.push(u8::try_from(states.len()).unwrap_or(0));
        for state in &states {
            encoded.extend(state);
        }
        Packet::decode(&encoded)
    };
    assert!(objects(&[], vec![object(240)]).is_ok());
    assert_eq!(objects(&[], vec![object(0)]), Err(DecodeError::Malformed));
    assert_eq!(objects(&[], vec![object(241)]), Err(DecodeError::Malformed));
    let too_many = (1..=9).map(object).collect();
    assert_eq!(objects(&[], too_many), Err(DecodeError::Malformed));
    assert_eq!(MAX_OBJECTS_PER_PACKET, 8);
    // A gone child must name one, for a numbered spawner.
    assert!(objects(&[0x8000 | (7 << 7)], vec![]).is_ok());
    assert_eq!(objects(&[7], vec![]), Err(DecodeError::Malformed));
    assert_eq!(objects(&[0x8000], vec![]), Err(DecodeError::Malformed));
}

fn coin(name: u16, value: u8) -> Coin {
    Coin {
        level: 9,
        area: 1,
        name,
        value,
        id: 4,
    }
}

#[test]
fn coins_must_be_worth_something_and_name_an_object_if_any() {
    let decode = |coin: Coin| Packet::decode(&Packet::Coins(vec![coin]).encode());
    assert!(decode(coin(0, MAX_COIN_VALUE)).is_ok());
    assert_eq!(decode(coin(0, 0)), Err(DecodeError::Malformed));
    let too_much = coin(0, MAX_COIN_VALUE + 1);
    assert_eq!(decode(too_much), Err(DecodeError::Malformed));
    assert_eq!(decode(coin(241, 1)), Err(DecodeError::Malformed));
    // A player's coin is always worth something. The server's may be worth nothing, as one
    // collected before the receiver came is, but then it must say which coin it is.
    assert_eq!(decode(coin(7, 0)), Err(DecodeError::Malformed));
    let told = |coin: Coin| Packet::decode(&Packet::CoinsCollected(vec![coin]).encode());
    assert!(told(coin(7, 0)).is_ok());
    assert_eq!(told(coin(0, 0)), Err(DecodeError::Malformed));
    let too_many = Packet::Coins(vec![coin(1, 1); 9]).encode();
    // The encoder keeps a packet decodable by sending eight.
    assert!(matches!(Packet::decode(&too_many), Ok(Packet::Coins(coins)) if coins.len() == 8));
}

/// A coin whose effect was its collector's alone goes both ways, but only named: it is
/// only there to be taken away. No other value above the most a coin is worth is one.
#[test]
fn an_uncounted_coin_must_name_an_object() {
    let decode = |coin: Coin| Packet::decode(&Packet::Coins(vec![coin]).encode());
    let told = |coin: Coin| Packet::decode(&Packet::CoinsCollected(vec![coin]).encode());
    let uncounted = coin(7, UNCOUNTED_COIN);
    assert_eq!(decode(uncounted), Ok(Packet::Coins(vec![uncounted])));
    assert_eq!(told(uncounted), Ok(Packet::CoinsCollected(vec![uncounted])));
    assert_eq!(decode(coin(0, UNCOUNTED_COIN)), Err(DecodeError::Malformed));
    assert_eq!(told(coin(0, UNCOUNTED_COIN)), Err(DecodeError::Malformed));
    assert_eq!(
        decode(coin(241, UNCOUNTED_COIN)),
        Err(DecodeError::Malformed)
    );
    assert_eq!(
        decode(coin(7, UNCOUNTED_COIN - 1)),
        Err(DecodeError::Malformed)
    );
    assert_eq!(
        told(coin(7, MAX_COIN_VALUE + 1)),
        Err(DecodeError::Malformed)
    );
}

#[test]
fn interactions_must_name_objects_and_fit_the_limit() {
    let one = |object: u16| Interaction {
        level: 9,
        area: 1,
        object,
        status: 0x0000_C001,
        id: 3,
    };
    let packet = Packet::Interactions(vec![one(1), one(240)]);
    assert_eq!(Packet::decode(&packet.encode()), Ok(packet));
    let mut wrong = Packet::Interactions(vec![one(1)]).encode();
    // The object number is after the count, level and area.
    if let Some(object) = wrong.get_mut(10..12) {
        object.copy_from_slice(&241_u16.to_be_bytes());
    }
    assert_eq!(Packet::decode(&wrong), Err(DecodeError::Malformed));
    let mut too_many = b"B3NP\x1F\x14\x09".to_vec();
    too_many.extend(std::iter::repeat_n([0, 9, 1, 0, 1, 0, 0, 0xC0, 1, 0, 0], 9).flatten());
    assert_eq!(Packet::decode(&too_many), Err(DecodeError::Malformed));
}
