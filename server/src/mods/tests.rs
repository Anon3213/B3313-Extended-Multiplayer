//! The shared mods driven as games would drive them, each game holding its own copy of the
//! tables, applied from what it is sent by the protocol's rules: every copy must end as the
//! server's, whatever was lost on the way.

use super::shared::SharedMod;
use super::{Mods, SHARED_MOST};
use b3313_protocol::PlayerId;
use b3313_protocol::mods::{Field, In, Key, ModId, ModMessage, Out, Share, Table, Value};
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
            ..Self::default()
        };
        if let (Some(_), Some(me)) = (round, self.me) {
            self.send(Out::Seed {
                table: Table::Player(me),
                fields: Vec::new(),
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
                if Some(round) != self.round || from > self.applied || self.applied >= to {
                    return None;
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
}

impl World {
    fn new() -> Self {
        Self {
            mods: Mods::default(),
            games: BTreeMap::new(),
            now: Instant::now(),
            strict: false,
            lists: 0,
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
            if lose(who) {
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
        3,
        "two tables emptied, and one field"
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
    // Game three hears nothing while game one sends it more than may be kept waiting.
    let round = world.game(three).round;
    for _ in 0..40 {
        world.game_mut(one).send(Out::Message {
            to: Some(three),
            payload: vec![0; 1000],
        });
    }
    for _ in 0..30 {
        world.tick(&mut |who| who == three);
    }
    world.settle();
    assert_ne!(world.game(three).round, round, "joined again");
    assert!(world.game(one).lane.is_empty(), "every message was taken");
    assert!(world.agrees());
}

#[test]
fn a_message_sent_once_goes_to_the_games_in_the_mod_alone() {
    let (one, two, three) = (player(1), player(2), player(3));
    let mut world = World::new();
    world.run(one, &["tag"]);
    world.run(two, &["tag"]);
    world.run(three, &["other"]);
    world.settle();
    world.mods.cast(one, 0, None, b"boo");
    world.mods.cast(three, 0, None, b"not in it");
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
    // Three games, each running 32 mods of its own: more than a session shares.
    for game in 1..=3_u8 {
        let names: Vec<String> = (0..32).map(|n| format!("mod {game}.{n}")).collect();
        for (part, chunk) in names.chunks(8).enumerate() {
            let first = u8::try_from(part * 8).unwrap_or(0);
            let ids = chunk.iter().map(|name| named(name)).collect();
            mods.run(player(game), 1, (first, 32), ids, now);
        }
    }
    assert_eq!(mods.shared.iter().flatten().count(), SHARED_MOST);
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
    assert_eq!(unshared, 3 * 32 - SHARED_MOST);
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
    let kept = world.mods.shared_mod(0).map_or(0, SharedMod::kept);
    assert_eq!(kept, 2, "the two tables emptied, and no nil");
    assert!(world.agrees());
}
