//! The shared mods driven as games would drive them, each game holding its own copy of the
//! tables, applied from what it is sent by the protocol's rules: every copy must end as the
//! server's, whatever was lost on the way.

use super::shared::{SEED_WITHIN, STUCK_AFTER, SharedMod};
use super::{ALONE_MOST, Mods, PLAYER_SENT_PER_TICK, SHARED_MOST};
use b3313_protocol::PlayerId;
use b3313_protocol::mods::{Field, In, Key, ModId, ModMessage, Out, Share, Table, Value};
use proptest::prelude::{Just, Strategy, prop_assert, prop_assert_eq, prop_oneof, proptest};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

type Tables = BTreeMap<(Table, Vec<Key>), Value>;

fn player(number: u8) -> PlayerId {
    PlayerId::new(number).unwrap_or_else(|| unreachable!("a player's number"))
}

fn named(name: &str) -> ModId {
    ModId {
        name: name.to_owned(),
        hash: [7; 32],
    }
}

fn field(table: Table, path: &[&str], value: Value) -> Field {
    Field {
        table,
        path: path
            .iter()
            .map(|key| Key::Text(key.as_bytes().to_vec()))
            .collect(),
        value,
    }
}

/// A game's copy of one mod, number 0, as the protocol says to apply it.
#[derive(Debug, Default)]
struct Game {
    me: Option<PlayerId>,
    round: Option<u8>,
    applied: u32,
    tables: Tables,
    members: BTreeSet<PlayerId>,
    authority: Option<PlayerId>,
    asked_for_seed: bool,
    heard: Vec<(PlayerId, Vec<u8>)>,
    cast: Vec<(PlayerId, Vec<u8>)>,
    /// The lane: the items not yet taken, and the next number.
    lane: Vec<(u32, Out)>,
    next_out: u32,
    /// What it seeds its own table with, as each round begins.
    seed: Vec<Field>,
}

impl Game {
    fn share(&mut self, share: Option<Share>) {
        let round = share.map(|share| share.round);
        if round != self.round {
            self.start(round);
        }
    }

    /// Another round: the game starts the mod afresh, and seeds its own table.
    fn start(&mut self, round: Option<u8>) {
        *self = Self {
            me: self.me,
            round,
            next_out: 1,
            seed: std::mem::take(&mut self.seed),
            ..Self::default()
        };
        if let (Some(_), Some(me)) = (round, self.me) {
            self.send(Out::Seed {
                table: Table::Player(me),
                fields: self.seed.clone(),
            });
        }
    }

    fn send(&mut self, item: Out) {
        self.lane.push((self.next_out, item));
        self.next_out += 1;
    }

    fn take(&mut self, message: ModMessage) -> Option<u32> {
        match message {
            ModMessage::ModIn {
                round,
                from,
                to,
                items,
                ..
            } => {
                // A newer round, from its start, is a game joined anew whose news was lost.
                let newer = self
                    .round
                    .is_some_and(|ours| (1..128).contains(&round.wrapping_sub(ours)));
                if newer && from == 0 {
                    self.start(Some(round));
                }
                if Some(round) != self.round {
                    return None;
                }
                // One it passes over is answered all the same, as the answer that would have
                // stopped it coming may have been lost.
                if from > self.applied || self.applied >= to {
                    return Some(self.applied);
                }
                for (number, item) in items {
                    if number > self.applied {
                        self.apply(item);
                    }
                }
                self.applied = to;
                Some(to)
            }
            ModMessage::ModTaken { out, .. } => {
                self.lane.retain(|&(id, _)| id > out);
                None
            }
            ModMessage::ModCast { peer, payload, .. } => {
                if let Some(peer) = peer {
                    self.cast.push((peer, payload));
                }
                None
            }
            _ => None,
        }
    }

    fn apply(&mut self, item: In) {
        match item {
            In::Field(Field { table, path, value }) => {
                remove_under(&mut self.tables, table, &path);
                if value != Value::Nil {
                    self.tables.insert((table, path), value);
                }
            }
            In::Joined(who) => {
                self.members.insert(who);
            }
            In::Left(who) => {
                self.members.remove(&who);
                remove_under(&mut self.tables, Table::Player(who), &[]);
            }
            In::Authority(who) => self.authority = Some(who),
            In::Seed => self.asked_for_seed = true,
            In::Message { from, payload } => self.heard.push((from, payload)),
        }
    }
}

fn remove_under(tables: &mut Tables, table: Table, path: &[Key]) {
    tables.retain(|(other, keys), _| *other != table || !keys.starts_with(path));
}

/// A session's mods and its games, with a clock and a way to lose what is sent.
struct World {
    mods: Mods,
    games: BTreeMap<PlayerId, Game>,
    now: Instant,
    strict: bool,
    lists: u16,
    /// Games whose answers of how far they applied are lost, and only those.
    answers_lost: BTreeSet<PlayerId>,
}

impl World {
    fn new() -> Self {
        Self {
            mods: Mods::default(),
            games: BTreeMap::new(),
            now: Instant::now(),
            strict: false,
            lists: 0,
            answers_lost: BTreeSet::new(),
        }
    }

    /// `who`'s game says it runs `mods`, the mod at number 0 first.
    fn run(&mut self, who: PlayerId, mods: &[&str]) {
        self.lists += 1;
        let ids: Vec<ModId> = mods.iter().map(|name| named(name)).collect();
        let total = u8::try_from(ids.len()).unwrap_or(u8::MAX);
        self.mods.run(who, self.lists, (0, total), ids, self.now);
        self.games.entry(who).or_default().me = Some(who);
    }

    /// `who`'s game writes `fields` in a frame.
    fn write(&mut self, who: PlayerId, fields: Vec<Field>) {
        self.game_mut(who).send(Out::Writes(fields));
    }

    /// `who`'s game gives the global table, as asked.
    fn seed_global(&mut self, who: PlayerId, fields: Vec<Field>) {
        self.game_mut(who).send(Out::Seed {
            table: Table::Global,
            fields,
        });
    }

    /// One tick: everything queued goes, each datagram to or from a game lost if `lose` says so
    /// of that game, and each game answers with how far it applied and what its lane holds.
    fn tick(&mut self, lose: &mut impl FnMut(PlayerId) -> bool) {
        self.now += Duration::from_millis(33);
        let mut answers = Vec::new();
        for (to, message) in self.mods.tick(self.now) {
            if lose(to) {
                continue;
            }
            let Some(game) = self.games.get_mut(&to) else {
                continue;
            };
            if let ModMessage::ModsShared { shares, .. } = &message {
                game.share(shares.first().copied().flatten());
            } else if let Some(applied) = game.take(message) {
                answers.push((to, applied));
            }
        }
        for (who, applied) in answers {
            if lose(who) || self.answers_lost.contains(&who) {
                continue;
            }
            if let Some(round) = self.games.get(&who).and_then(|game| game.round) {
                self.mods.applied(who, (0, round), applied, self.now);
            }
        }
        let lanes: Vec<_> = self
            .games
            .iter()
            .filter_map(|(&who, game)| Some((who, game.round?, game.lane.clone())))
            .filter(|(_, _, lane)| !lane.is_empty())
            .collect();
        for (who, round, lane) in lanes {
            if lose(who) {
                continue;
            }
            let answer = self.mods.take(who, (0, round), lane, self.strict, self.now);
            if let (Some(answer), Some(game)) = (answer, self.games.get_mut(&who))
                && !lose(who)
            {
                game.take(answer);
            }
        }
    }

    fn settle(&mut self) {
        for _ in 0..30 {
            self.tick(&mut |_| false);
        }
    }

    fn game(&self, who: PlayerId) -> &Game {
        self.games
            .get(&who)
            .unwrap_or_else(|| unreachable!("a game of the test's"))
    }

    fn game_mut(&mut self, who: PlayerId) -> &mut Game {
        self.games
            .get_mut(&who)
            .unwrap_or_else(|| unreachable!("a game of the test's"))
    }

    fn server_view(&self) -> Tables {
        self.mods
            .shared_mod(0)
            .map_or_else(Tables::new, SharedMod::view)
    }

    /// Every game's copy is the server's.
    fn agrees(&self) -> bool {
        let view = self.server_view();
        self.games
            .values()
            .filter(|game| game.round.is_some())
            .all(|game| game.tables == view)
    }
}

#[test]
fn the_first_game_seeds_the_tables_and_a_joiner_is_told_them() {
    let (one, two) = (player(1), player(2));
    let mut world = World::new();
    world.run(one, &["tag"]);
    world.settle();
    assert!(world.game(one).asked_for_seed);
    assert_eq!(world.game(one).authority, Some(one));
    world.seed_global(
        one,
        vec![field(Table::Global, &["time"], Value::Integer(90))],
    );
    world.write(
        one,
        vec![field(Table::Player(one), &["it"], Value::Boolean(true))],
    );
    world.settle();
    world.run(two, &["tag"]);
    world.settle();
    let second = world.game(two);
    assert!(!second.asked_for_seed);
    assert_eq!(second.members, BTreeSet::from([one, two]));
    assert_eq!(second.authority, Some(one));
    assert_eq!(
        second
            .tables
            .get(&(Table::Global, vec![Key::Text(b"time".to_vec())])),
        Some(&Value::Integer(90))
    );
    assert!(world.agrees());
}

#[test]
fn every_copy_ends_as_the_servers_however_much_is_lost() {
    let (one, two, three) = (player(1), player(2), player(3));
    let mut world = World::new();
    for who in [one, two, three] {
        world.run(who, &["tag"]);
    }
    world.settle();
    world.seed_global(one, vec![field(Table::Global, &["round"], Value::Table)]);
    world.settle();
    // A third of everything lost, while every game writes, nests, empties and deletes.
    let mut count = 0_u32;
    let mut lose = |_| {
        count += 1;
        count.is_multiple_of(3)
    };
    for (step, who) in (0..60_i64).zip([one, two, three].into_iter().cycle()) {
        let fields = match step % 4 {
            0 => vec![field(Table::Global, &["round", "n"], Value::Integer(step))],
            1 => vec![field(Table::Player(who), &["score"], Value::Integer(step))],
            2 => vec![field(Table::Global, &["round"], Value::Table)],
            _ => vec![field(Table::Global, &["round", "n"], Value::Nil)],
        };
        world.write(who, fields);
        world.tick(&mut lose);
    }
    world.settle();
    assert!(world.agrees());
    assert!(!world.server_view().is_empty());
}

/// Something that happens to a session with a mod in it.
#[derive(Clone, Debug)]
enum Step {
    /// This game writes a field.
    Write(u8, Field),
    /// This game leaves the mod, or comes into it.
    TurnsMod(u8),
    /// A few ticks, with everything to and from some games lost: a bit a game and tick.
    Ticks(Vec<u8>),
}

fn steps() -> impl Strategy<Value = Step> {
    let table = prop_oneof![
        3 => Just(Table::Global),
        2 => (0_u8..3).prop_map(|owner| Table::Player(player(owner))),
    ];
    // Few keys, so that writes meet: at, over and under one another.
    let key = prop_oneof![
        Just(Key::Text(b"a".to_vec())),
        Just(Key::Text(b"longer".to_vec())),
        Just(Key::Integer(7)),
    ];
    let value = prop_oneof![
        2 => Just(Value::Nil),
        3 => Just(Value::Table),
        1 => Just(Value::Boolean(true)),
        1 => Just(Value::Float(f64::NAN)),
        2 => (0_i64..9).prop_map(Value::Integer),
        2 => (0_usize..300).prop_map(|length| Value::Text(vec![b'x'; length])),
    ];
    let path = proptest::collection::vec(key, 1..4);
    let field = (table, path, value).prop_map(|(table, path, value)| Field { table, path, value });
    prop_oneof![
        8 => (0_u8..3, field).prop_map(|(who, field)| Step::Write(who, field)),
        1 => (0_u8..3).prop_map(Step::TurnsMod),
        6 => proptest::collection::vec(0_u8..8, 1..20).prop_map(Step::Ticks),
    ]
}

proptest! {
    /// Whatever games write, over and under one another, whoever comes and goes and whatever is
    /// lost: every copy ends as the server's, and the room its tables take is what they hold,
    /// or a mod's writes would in time be refused with room left, or taken with none.
    #[test]
    fn copies_agree_and_their_room_is_counted_right(
        steps in proptest::collection::vec(steps(), 1..80),
    ) {
        let mut world = World::new();
        let mut runs = [true, true, true];
        for number in 0..3 {
            world.run(player(number), &["tag"]);
        }
        world.settle();
        world.seed_global(player(0), Vec::new());
        for step in steps {
            match step {
                Step::Write(who, field) => {
                    if world.game(player(who)).round.is_some() {
                        world.write(player(who), vec![field]);
                    }
                }
                Step::TurnsMod(who) => {
                    if let Some(runs) = runs.get_mut(usize::from(who)) {
                        *runs = !*runs;
                        let mods: &[&str] = if *runs { &["tag"] } else { &[] };
                        world.run(player(who), mods);
                    }
                }
                Step::Ticks(lost) => {
                    for lost in lost {
                        world.tick(&mut |who| lost >> who.get() & 1 == 1);
                    }
                }
            }
            if let Some(shared) = world.mods.shared_mod(0) {
                let (counted, held) = shared.bytes_held();
                prop_assert_eq!(counted, held);
            }
        }
        world.settle();
        world.settle();
        prop_assert!(world.agrees(), "{:?} is not {:?}", world.games, world.server_view());
        for (number, runs) in (0..).zip(runs) {
            prop_assert_eq!(world.game(player(number)).round.is_some(), runs);
        }
    }
}

#[test]
fn a_game_that_leaves_takes_its_table_and_the_authority_passes_on() {
    let (one, two) = (player(1), player(2));
    let mut world = World::new();
    world.run(one, &["tag"]);
    world.run(two, &["tag"]);
    world.settle();
    world.write(
        two,
        vec![field(Table::Player(two), &["x"], Value::Integer(1))],
    );
    world.settle();
    world.run(two, &[]);
    world.settle();
    assert_eq!(world.game(two).round, None);
    let first = world.game(one);
    assert_eq!(first.members, BTreeSet::from([one]));
    assert!(
        first
            .tables
            .keys()
            .all(|(table, _)| *table != Table::Player(two))
    );
    // The authority, who never seeded, leaves: the one left is asked instead.
    world.run(two, &["tag"]);
    world.settle();
    world.run(one, &[]);
    world.settle();
    let second = world.game(two);
    assert_eq!(second.authority, Some(two));
    assert!(second.asked_for_seed);
}

#[test]
fn under_strict_rules_a_game_writes_only_its_own_table_and_the_authority_the_global() {
    let (one, two) = (player(1), player(2));
    let mut world = World::new();
    world.strict = true;
    world.run(one, &["tag"]);
    world.run(two, &["tag"]);
    world.settle();
    world.seed_global(one, Vec::new());
    world.settle();
    world.write(
        two,
        vec![
            field(Table::Global, &["g"], Value::Integer(2)),
            field(Table::Player(one), &["o"], Value::Integer(2)),
            field(Table::Player(two), &["mine"], Value::Integer(2)),
        ],
    );
    world.write(one, vec![field(Table::Global, &["g"], Value::Integer(1))]);
    world.settle();
    let view = world.server_view();
    let key = |path: &str| vec![Key::Text(path.as_bytes().to_vec())];
    assert_eq!(
        view.get(&(Table::Global, key("g"))),
        Some(&Value::Integer(1))
    );
    assert_eq!(view.get(&(Table::Player(one), key("o"))), None);
    assert_eq!(
        view.get(&(Table::Player(two), key("mine"))),
        Some(&Value::Integer(2))
    );
    assert!(world.agrees());
    // Not strict, any game in the mod writes any of its tables.
    world.strict = false;
    world.write(
        two,
        vec![field(Table::Player(one), &["o"], Value::Integer(3))],
    );
    world.settle();
    assert_eq!(
        world.server_view().get(&(Table::Player(one), key("o"))),
        Some(&Value::Integer(3))
    );
}

#[test]
fn a_field_needs_a_table_to_lie_in_and_the_tables_room() {
    let one = player(1);
    let mut world = World::new();
    world.run(one, &["tag"]);
    world.settle();
    world.seed_global(
        one,
        vec![
            field(Table::Global, &["nowhere", "x"], Value::Integer(1)),
            field(Table::Global, &["number"], Value::Integer(1)),
            field(Table::Global, &["number", "x"], Value::Integer(1)),
        ],
    );
    world.settle();
    assert_eq!(
        world.server_view().len(),
        2,
        "the global table emptied, and one field"
    );
    let big = Value::Text(vec![b'a'; 200]);
    let fields: Vec<Field> = (0..1000)
        .map(|n| Field {
            table: Table::Global,
            path: vec![Key::Integer(n)],
            value: big.clone(),
        })
        .collect();
    for chunk in fields.chunks(4) {
        world.write(one, chunk.to_vec());
    }
    for _ in 0..400 {
        world.tick(&mut |_| false);
    }
    let kept = world.server_view().len();
    assert!(kept > 100 && kept < 1000, "kept {kept}");
    assert!(world.agrees());
    // Full, a value replaced by one no larger is still taken, as the game charges a write only
    // what it adds; a larger one is not.
    let at = |n| (Table::Global, vec![Key::Integer(n)]);
    let same = Value::Text(vec![b'b'; 200]);
    let larger = Value::Text(vec![b'c'; 1000]);
    world.write(
        one,
        vec![
            Field {
                table: Table::Global,
                path: vec![Key::Integer(0)],
                value: same.clone(),
            },
            Field {
                table: Table::Global,
                path: vec![Key::Integer(1)],
                value: larger,
            },
        ],
    );
    world.settle();
    let view = world.server_view();
    assert_eq!(view.get(&at(0)), Some(&same));
    assert_eq!(view.get(&at(1)), Some(&big));
    assert!(world.agrees());
}

#[test]
fn messages_reach_every_other_game_or_one_and_a_game_far_behind_joins_anew() {
    let (one, two, three) = (player(1), player(2), player(3));
    let mut world = World::new();
    for who in [one, two, three] {
        world.run(who, &["tag"]);
    }
    world.settle();
    world.game_mut(one).send(Out::Message {
        to: None,
        payload: b"all".to_vec(),
    });
    world.game_mut(one).send(Out::Message {
        to: Some(three),
        payload: b"you".to_vec(),
    });
    world.settle();
    assert_eq!(world.game(one).heard, []);
    assert_eq!(world.game(two).heard, [(one, b"all".to_vec())]);
    assert_eq!(
        world.game(three).heard,
        [(one, b"all".to_vec()), (one, b"you".to_vec())]
    );
    // Game three hears nothing while the others send it more than may be kept waiting, more
    // than any one of them may.
    let senders = [one, two, player(4), player(5), player(6)];
    for &who in &senders[2..] {
        world.run(who, &["tag"]);
    }
    world.settle();
    let round = world.game(three).round;
    for who in senders {
        for _ in 0..10 {
            world.game_mut(who).send(Out::Message {
                to: Some(three),
                payload: vec![0; 1000],
            });
        }
    }
    for _ in 0..30 {
        world.tick(&mut |who| who == three);
    }
    world.settle();
    assert_ne!(world.game(three).round, round, "joined again");
    for who in senders {
        assert_eq!(world.game(who).lane, [], "every message was taken");
    }
    assert!(world.agrees());
}

/// One game sending another more than may wait for it has its messages wait in its lane, and
/// the other is not put behind for it: each arrives once it hears again.
#[test]
fn one_game_alone_cannot_put_another_behind() {
    let (one, two) = (player(1), player(2));
    let mut world = World::new();
    for who in [one, two] {
        world.run(who, &["tag"]);
    }
    world.settle();
    let round = world.game(two).round;
    let sent: Vec<Vec<u8>> = (0..40_u8).map(|n| vec![n; 1000]).collect();
    for payload in &sent {
        world.game_mut(one).send(Out::Message {
            to: Some(two),
            payload: payload.clone(),
        });
    }
    for _ in 0..30 {
        world.tick(&mut |who| who == two);
    }
    assert!(world.game(one).lane.len() > 30, "held in the lane");
    for _ in 0..4 {
        world.settle();
    }
    assert_eq!(world.game(two).round, round, "not joined again");
    let heard: Vec<Vec<u8>> = world
        .game(two)
        .heard
        .iter()
        .map(|(_, payload)| payload.clone())
        .collect();
    assert_eq!(heard, sent);
    assert_eq!(world.game(one).lane, []);
}

/// A mod long quiet has no game stuck at its next change, and a message nobody is to have
/// sends nobody news.
#[test]
fn a_quiet_mod_has_no_game_stuck_and_a_message_to_nobody_is_no_news() {
    let (one, two) = (player(1), player(2));
    let mut world = World::new();
    world.run(one, &["tag"]);
    world.settle();
    world.seed_global(one, Vec::new());
    world.run(two, &["tag"]);
    world.settle();
    let rounds = [world.game(one).round, world.game(two).round];
    for _ in 0..ticks_in(STUCK_AFTER * 2) {
        world.tick(&mut |_| false);
    }
    world.write(one, vec![field(Table::Global, &["x"], Value::Integer(1))]);
    world.settle();
    assert_eq!([world.game(one).round, world.game(two).round], rounds);
    assert!(world.agrees());

    let applied = world.game(two).applied;
    world.game_mut(one).send(Out::Message {
        to: Some(player(9)),
        payload: b"nobody".to_vec(),
    });
    world.settle();
    assert_eq!(world.game(one).lane, [], "taken");
    assert_eq!(world.game(two).applied, applied, "no news");
}

/// A game alone in a mod that gives no seed is waited on until another game is in, and then
/// has `SEED_WITHIN` from then to give it.
#[test]
fn the_seeds_wait_begins_once_another_game_is_in() {
    let (one, two) = (player(1), player(2));
    let mut world = World::new();
    world.run(one, &["tag"]);
    for _ in 0..ticks_in(SEED_WITHIN * 2) {
        world.tick(&mut |_| false);
    }
    world.run(two, &["tag"]);
    world.settle();
    assert!(world.game(one).asked_for_seed, "one has its time yet");
    assert_eq!(kept(&world), 0, "no global table yet");
    for _ in 0..ticks_in(SEED_WITHIN) {
        world.tick(&mut |_| false);
    }
    world.settle();
    assert_eq!(kept(&world), 1, "the global table, given empty");
}

#[test]
fn a_message_sent_once_goes_to_the_games_in_the_mod_alone() {
    let (one, two, three) = (player(1), player(2), player(3));
    let mut world = World::new();
    world.run(one, &["tag"]);
    world.run(two, &["tag"]);
    world.run(three, &["other"]);
    world.settle();
    world.mods.cast(one, 0, None, b"boo", world.now);
    world.mods.cast(three, 0, None, b"not in it", world.now);
    world.settle();
    assert_eq!(world.game(two).cast, [(one, b"boo".to_vec())]);
    assert_eq!(world.game(three).cast, []);
}

#[test]
fn a_list_said_in_parts_is_taken_whole_and_only_newer_lists_after() {
    let one = player(1);
    let mut mods = Mods::default();
    let now = Instant::now();
    mods.run(one, 5, (1, 2), vec![named("b")], now);
    assert!(mods.tick(now).is_empty(), "half a list");
    mods.run(one, 5, (0, 2), vec![named("a")], now);
    let told = mods.tick(now);
    assert!(matches!(
        told.as_slice(),
        [(_, ModMessage::ModsShared { list: 5, shares }), ..] if shares.iter().all(Option::is_some)
    ));
    mods.run(one, 4, (0, 0), Vec::new(), now);
    assert!(
        mods.tick(now)
            .iter()
            .all(|(_, m)| !matches!(m, ModMessage::ModsShared { .. }))
    );
    mods.run(one, 5, (0, 0), Vec::new(), now);
    assert!(matches!(
        mods.tick(now).first(),
        Some((_, ModMessage::ModsShared { list: 5, .. }))
    ));
}

#[test]
fn forbidden_no_mod_is_shared_and_allowed_again_each_is() {
    let one = player(1);
    let mut world = World::new();
    world.run(one, &["tag"]);
    world.settle();
    let first = world.game(one).round;
    assert!(first.is_some());
    world.mods.forbid(true, world.now);
    world.settle();
    assert_eq!(world.game(one).round, None);
    world.mods.forbid(false, world.now);
    world.settle();
    assert!(world.game(one).round.is_some());
    assert_ne!(world.game(one).round, first);
}

#[test]
fn a_session_shares_so_many_mods_and_no_more() {
    let mut mods = Mods::default();
    let now = Instant::now();
    // Five games, each running 32 mods of its own: each is alone in as many as it may be,
    // and the last finds every number taken.
    for game in 1..=5_u8 {
        let names: Vec<String> = (0..32).map(|n| format!("mod {game}.{n}")).collect();
        for (part, chunk) in names.chunks(8).enumerate() {
            let first = u8::try_from(part * 8).unwrap_or(0);
            let ids = chunk.iter().map(|name| named(name)).collect();
            mods.run(player(game), 1, (first, 32), ids, now);
        }
    }
    assert_eq!(mods.shared.iter().flatten().count(), SHARED_MOST);
    for game in 1..=5_u8 {
        let alone_in = mods
            .shared
            .iter()
            .flatten()
            .filter(|shared| shared.players() == [player(game)])
            .count();
        assert_eq!(alone_in, if game < 5 { ALONE_MOST } else { 0 });
    }
    // A game alone in all it may be still joins a mod another runs.
    mods.run(player(6), 1, (0, 1), vec![named("mod 1.0")], now);
    assert_eq!(mods.number_of(&named("mod 1.0")), Some(0));
    let in_it = mods.shared_mod(0).map(SharedMod::players);
    assert_eq!(in_it, Some(vec![player(1), player(6)]));
    let unshared: usize = mods
        .tick(now)
        .iter()
        .filter_map(|(_, message)| match message {
            ModMessage::ModsShared { shares, .. } => {
                Some(shares.iter().filter(|share| share.is_none()).count())
            }
            _ => None,
        })
        .sum();
    assert_eq!(unshared, 5 * 32 - SHARED_MOST);
}

#[test]
fn nils_are_forgotten_once_every_game_applied_past_them() {
    let one = player(1);
    let mut world = World::new();
    world.run(one, &["tag"]);
    world.settle();
    world.seed_global(one, vec![field(Table::Global, &["x"], Value::Integer(1))]);
    world.settle();
    world.write(one, vec![field(Table::Global, &["x"], Value::Nil)]);
    world.settle();
    assert_eq!(kept(&world), 1, "the global table emptied, and no nil");
    assert!(world.agrees());
}

fn kept(world: &World) -> usize {
    world.mods.shared_mod(0).map_or(0, SharedMod::kept)
}

fn ticks_in(time: Duration) -> u128 {
    time.as_millis() / 33 + 2
}

/// A nil where nothing is changes nothing and is not kept. A game that never says how far it
/// applied joins the mod anew after `STUCK_AFTER`, so the nils it holds up are forgotten.
#[test]
fn a_nil_of_nothing_is_not_kept_and_a_game_that_never_answers_holds_up_none() {
    let (one, two) = (player(1), player(2));
    let mut world = World::new();
    world.run(one, &["tag"]);
    world.settle();
    world.seed_global(one, Vec::new());
    world.run(two, &["tag"]);
    world.settle();
    let before = kept(&world);
    let nils = (0..200)
        .map(|n| field(Table::Global, &[&format!("never {n}")], Value::Nil))
        .collect();
    world.write(one, nils);
    world.settle();
    assert_eq!(kept(&world), before);
    // Two hears nothing and says nothing while one sets fields and clears them.
    let first_round = world.mods.shared_mod(0).and_then(|m| m.round_of(two));
    let mut deaf = |who: PlayerId| who == two;
    for n in 0..20 {
        let key = format!("brief {n}");
        world.write(one, vec![field(Table::Global, &[&key], Value::Integer(1))]);
        world.tick(&mut deaf);
        world.write(one, vec![field(Table::Global, &[&key], Value::Nil)]);
        world.tick(&mut deaf);
    }
    assert!(kept(&world) > before, "the nils are kept for two");
    for _ in 0..ticks_in(STUCK_AFTER) {
        world.tick(&mut deaf);
    }
    let round = world.mods.shared_mod(0).and_then(|m| m.round_of(two));
    assert_ne!(round, first_round, "two joined anew");
    assert_eq!(kept(&world), before, "and holds up no nil");
    world.settle();
    assert!(world.agrees());
}

/// The answer to the last change is lost, and nothing changes after it: the game answers the
/// news sent again, which it has, and the nil is forgotten.
#[test]
fn an_answer_lost_after_the_last_change_is_given_again() {
    let (one, two) = (player(1), player(2));
    let mut world = World::new();
    world.run(one, &["tag"]);
    world.settle();
    world.seed_global(one, vec![field(Table::Global, &["x"], Value::Integer(1))]);
    world.run(two, &["tag"]);
    world.settle();
    world.write(one, vec![field(Table::Global, &["x"], Value::Nil)]);
    world.answers_lost.insert(two);
    for _ in 0..3 {
        world.tick(&mut |_| false);
    }
    assert!(world.agrees(), "two has the nil");
    assert_eq!(kept(&world), 2, "kept until two says so");
    world.answers_lost.clear();
    world.settle();
    assert_eq!(kept(&world), 1, "the global table emptied, and no nil");
}

/// An authority that never gives the global table it was asked for has the server give it
/// empty, which every game may then write, and the late seed is refused.
#[test]
fn an_authority_that_gives_no_seed_has_the_global_table_given_empty() {
    let (one, two) = (player(1), player(2));
    let mut world = World::new();
    world.run(one, &["tag"]);
    world.run(two, &["tag"]);
    world.settle();
    assert_eq!(world.game(two).authority, Some(one));
    for _ in 0..ticks_in(SEED_WITHIN) {
        world.tick(&mut |_| false);
    }
    world.settle();
    assert_eq!(
        world.game(two).authority,
        Some(one),
        "one is the authority still"
    );
    world.seed_global(
        one,
        vec![field(Table::Global, &["from"], Value::Integer(1))],
    );
    world.write(two, vec![field(Table::Global, &["x"], Value::Integer(2))]);
    world.settle();
    let from = (Table::Global, vec![Key::Text(b"from".to_vec())]);
    let x = (Table::Global, vec![Key::Text(b"x".to_vec())]);
    let view = world.server_view();
    assert_eq!(view.get(&from), None, "the late seed refused");
    assert_eq!(view.get(&x), Some(&Value::Integer(2)));
    assert!(world.agrees());
}

/// A mod sets a newcomer's fields as it connects, before the newcomer's seed is taken: what
/// the others wrote stands, and the seed fills in the rest.
#[test]
fn others_writes_into_a_newcomers_table_stand_over_its_seed() {
    let (one, two) = (player(1), player(2));
    let mut world = World::new();
    world.run(one, &["tag"]);
    world.settle();
    world.run(two, &["tag"]);
    world.game_mut(two).seed = vec![
        field(Table::Player(two), &["seeking"], Value::Boolean(false)),
        field(Table::Player(two), &["score"], Value::Integer(0)),
    ];
    world.write(
        one,
        vec![field(
            Table::Player(two),
            &["seeking"],
            Value::Boolean(true),
        )],
    );
    world.settle();
    let view = world.server_view();
    let key = |name: &str| {
        (
            Table::Player(two),
            vec![Key::Text(name.as_bytes().to_vec())],
        )
    };
    assert_eq!(view.get(&key("seeking")), Some(&Value::Boolean(true)));
    assert_eq!(view.get(&key("score")), Some(&Value::Integer(0)));
    assert!(world.agrees());
}

/// A game sending messages past its allowance has them wait in its lane, and every one comes,
/// in its order.
#[test]
fn messages_past_the_allowance_wait_and_none_is_lost() {
    let (one, two, three) = (player(1), player(2), player(3));
    let mut world = World::new();
    for who in [one, two, three] {
        world.run(who, &["tag"]);
    }
    world.settle();
    let sent: Vec<Vec<u8>> = (0..100_u8).map(|n| vec![n; 1000]).collect();
    for payload in &sent {
        world.game_mut(one).send(Out::Message {
            to: None,
            payload: payload.clone(),
        });
    }
    world.tick(&mut |_| false);
    world.tick(&mut |_| false);
    assert!(world.game(two).heard.len() < 40, "held back");
    for _ in 0..8 {
        world.settle();
    }
    let heard: Vec<Vec<u8>> = world
        .game(two)
        .heard
        .iter()
        .map(|(_, payload)| payload.clone())
        .collect();
    assert_eq!(heard, sent);
    assert_eq!(world.game(one).lane, []);
}

/// A game in many mods is sent so many messages a tick of them all, each mod first in turn.
/// The first game is alone in as many as it may be, and joins the rest once the second game
/// opened them.
#[test]
fn a_game_is_sent_so_many_mod_messages_a_tick_and_every_mod_its_turn() {
    let mut mods = Mods::default();
    let mut now = Instant::now();
    let names: Vec<String> = (0..20).map(|n| format!("mod {n}")).collect();
    for game in [1, 2] {
        for (part, chunk) in names.chunks(8).enumerate() {
            let first = u8::try_from(part * 8).unwrap_or(0);
            let ids = chunk.iter().map(|name| named(name)).collect();
            mods.run(player(game), 1, (first, 20), ids, now);
        }
    }
    let mut told = BTreeSet::new();
    for _ in 0..40 {
        now += Duration::from_millis(33);
        let news: Vec<u8> = mods
            .tick(now)
            .into_iter()
            .filter_map(|(to, message)| match message {
                ModMessage::ModIn { number, .. } if to == player(1) => Some(number),
                _ => None,
            })
            .collect();
        assert!(news.len() <= PLAYER_SENT_PER_TICK, "{news:?}");
        told.extend(news);
    }
    assert_eq!(told.len(), 20, "every mod's news went");
    let first_in: Vec<_> = mods
        .shared
        .iter()
        .flatten()
        .filter(|shared| shared.players().contains(&player(1)))
        .collect();
    assert_eq!(first_in.len(), 20);
}
