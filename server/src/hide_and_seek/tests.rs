//! Hide-and-seek through a session's own interface, as its players' bridges and its host drive
//! it: packets in, ticks, and what goes out and is said. Time is the tests' own, so a game's
//! half minute of hiding takes none.

use super::{AWAY_ALLOWED, Start, TAG_HEIGHT, TAG_REACH, seekers_outfit};
use crate::{Config, Event, HitRejection, Session, TICK_INTERVAL};
use b3313_protocol::secure::Token;
use b3313_protocol::{
    Ack, HideAndSeek as Told, Hit, HitKind, Message, Mode, Name, Outfit, PLAYER_STATE_SIZE, Packet,
    Phase, PlayerId, PlayerState, Rule, Rules, Stream,
};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

const HOST_PASSWORD: &str = "crown";
/// The level the tests play in.
const LEVEL: i16 = 9;
/// Where every bridge of a test is, by its port.
const FIRST_PORT: u16 = 40_000;

fn client(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, FIRST_PORT + port))
}

fn id(number: u8) -> PlayerId {
    PlayerId::new(number).unwrap_or_else(|| unreachable!("{number} is a player's number"))
}

fn outfit(name: &str) -> Outfit {
    Outfit::named(name).unwrap_or_else(|| unreachable!("{name} is an outfit"))
}

/// A Mario at `position` in `area` of `level`, as the game's slot lays it out.
fn at(level: i16, area: u8, position: [f32; 3]) -> PlayerState {
    let mut state = [0; PLAYER_STATE_SIZE];
    let [high, low] = level.to_be_bytes();
    let mut bytes = vec![1, area, high, low];
    bytes.extend(position.iter().flat_map(|along| along.to_be_bytes()));
    for (slot, byte) in state.iter_mut().zip(bytes) {
        *slot = byte;
    }
    state
}

/// Where the player at `port` stands until a test moves them: in area 1, a thousand units
/// from each other, far from touching.
fn apart(port: u16) -> PlayerState {
    at(LEVEL, 1, [1000.0 * f32::from(port), 0.0, 0.0])
}

/// A session and its players' bridges, by port, each sending its game's state every step.
struct Table {
    session: Session,
    now: Instant,
    sequence: u32,
    /// Each port in the session, with its Mario, or none for a game at a menu.
    games: BTreeMap<u16, Option<PlayerState>>,
    tokens: BTreeMap<u16, Token>,
    said: u16,
    /// What each port was told in the chat, not yet looked at.
    chat: BTreeMap<u16, Vec<String>>,
    /// The game, the rules, and each other player's state, as each port was last sent them.
    modes: BTreeMap<u16, Option<Mode>>,
    rules: BTreeMap<u16, Rules>,
    states: BTreeMap<(u16, PlayerId), Vec<PlayerState>>,
    events: Vec<Event>,
}

impl Table {
    /// `names` in a session, the first its host, each in the level apart from the others.
    fn new(names: &[&str]) -> Self {
        let mut table = Self {
            session: Session::with_config(Config {
                host_password: HOST_PASSWORD.to_owned(),
                ..Config::default()
            }),
            now: Instant::now(),
            sequence: 1,
            games: BTreeMap::new(),
            tokens: BTreeMap::new(),
            said: 0,
            chat: BTreeMap::new(),
            modes: BTreeMap::new(),
            rules: BTreeMap::new(),
            states: BTreeMap::new(),
            events: Vec::new(),
        };
        for (port, name) in (0..).zip(names) {
            table.join(port, name, (None, None));
            table.put(port, Some(apart(port)));
        }
        table.settle();
        table.heard_by_all();
        table
    }

    /// A bridge joins from `port` for `name`, with the outfit it brings, and showing a token
    /// if it joins again.
    fn join(
        &mut self,
        port: u16,
        name: &str,
        (outfit, returning): (Option<Outfit>, Option<Token>),
    ) {
        let hello = Packet::Hello {
            cookie: 0,
            game: 1,
            handshake: Vec::new(),
        };
        if let Some(Packet::Welcome { token, .. }) =
            self.session.receive(client(port), hello, self.now)
        {
            self.tokens.insert(port, token);
        }
        let introduce = Packet::Introduce {
            name: Name::new(name),
            outfit,
            host_password: if port == 0 { HOST_PASSWORD } else { "" }.to_owned(),
            returning,
        };
        self.session.receive(client(port), introduce, self.now);
        self.games.insert(port, None);
    }

    /// The player at `port` goes: for good, or only this connection, as before joining again.
    fn leave(&mut self, port: u16, returning: bool) {
        self.session
            .receive(client(port), Packet::Bye { returning }, self.now);
        self.games.remove(&port);
    }

    fn put(&mut self, port: u16, state: Option<PlayerState>) {
        self.games.insert(port, state);
    }

    /// `by` passes, after which every bridge sends its game's state, or that it is away, and
    /// the session ticks; what it sends each port is taken in, and its chat acknowledged.
    fn step(&mut self, by: Duration) {
        self.now += by;
        let slots = by.as_millis() / TICK_INTERVAL.as_millis();
        self.sequence += u32::try_from(slots).unwrap_or(1).max(1);
        for (&port, game) in &self.games {
            let packet = match game {
                Some(state) => Packet::State {
                    sequence: self.sequence,
                    state: *state,
                },
                None => Packet::Alive {
                    sequence: self.sequence,
                    away: true,
                },
            };
            self.session.receive(client(port), packet, self.now);
        }
        for (address, packet) in self.session.tick(self.now) {
            let port = address.port() - FIRST_PORT;
            match packet {
                Packet::Said(lines) => {
                    let texts = lines.iter().map(|line| line.text.as_str().to_owned());
                    self.chat.entry(port).or_default().extend(texts);
                    if let Some(last) = lines.last() {
                        let ack = Packet::Acks(vec![Ack {
                            stream: Stream::Chat,
                            id: last.id,
                        }]);
                        self.session.receive(address, ack, self.now);
                    }
                }
                Packet::Mode(mode) => {
                    self.modes.insert(port, mode);
                }
                Packet::Rules(rules) => {
                    self.rules.insert(port, rules);
                }
                Packet::Snapshot { players, .. } => {
                    for update in players {
                        let seen = self.states.entry((port, update.player)).or_default();
                        seen.push(update.state);
                    }
                }
                _ => {}
            }
        }
        self.events.extend(self.session.take_events());
    }

    /// A third of a second of ticks, for what was asked to be sent and said.
    fn settle(&mut self) {
        for _ in 0..10 {
            self.step(TICK_INTERVAL);
        }
    }

    /// `time` passes, a second at a step, and then the session settles.
    fn pass(&mut self, time: Duration) {
        let mut left = time;
        while !left.is_zero() {
            let by = left.min(Duration::from_secs(1));
            self.step(by);
            left -= by;
        }
        self.settle();
    }

    /// The player at `port` types `text`, and two seconds pass: a player may say no oftener
    /// than that for long.
    fn say(&mut self, port: u16, text: &str) {
        let text = Message::new(text).unwrap_or_else(|| unreachable!("{text} is a line"));
        self.said += 1;
        let say = Packet::Say {
            id: self.said,
            text,
        };
        self.session.receive(client(port), say, self.now);
        self.pass(Duration::from_secs(2));
    }

    /// What the player at `port` was told since last asked.
    fn heard(&mut self, port: u16) -> Vec<String> {
        self.chat.remove(&port).unwrap_or_default()
    }

    /// Forgets what everyone was told so far.
    fn heard_by_all(&mut self) {
        self.chat.clear();
        self.events.clear();
    }

    /// The game of hide-and-seek the player at `port` was last sent, if one.
    fn game(&self, port: u16) -> Option<Told> {
        match self.modes.get(&port).copied().flatten()? {
            Mode::HideAndSeek(game) => Some(game),
            Mode::Race(_) => None,
        }
    }

    fn worn(&self, player: u8) -> Option<Outfit> {
        let roster = self.session.roster();
        let entry = roster.iter().find(|entry| entry.player == id(player));
        entry.map(|entry| entry.outfit)
    }

    /// Starts a game with the host's `/hide` and lets the hiding time run out.
    fn start_and_seek(&mut self, line: &str, hiding: Duration) {
        self.say(0, line);
        self.pass(hiding);
        assert_eq!(self.game(0).map(|game| game.phase), Some(Phase::Seeking));
        self.heard_by_all();
    }

    /// What the player at `port` was sent of player `other` since last asked.
    fn states_of(&mut self, port: u16, other: u8) -> Vec<PlayerState> {
        self.states.remove(&(port, id(other))).unwrap_or_default()
    }
}

fn contains(lines: &[String], words: &str) -> bool {
    lines.iter().any(|line| line.contains(words))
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
    assert_eq!(table.game(0), None);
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
        let game = table
            .game(2)
            .unwrap_or_else(|| unreachable!("a game began"));
        assert!(!game.seekers.contains(id(2)) && game.hiders.contains(id(2)));
        let seekers = [0, 1]
            .iter()
            .filter(|&&n| game.seekers.contains(id(n)))
            .count();
        assert_eq!(seekers, 1, "{game:?}");
        assert!(contains(&table.heard(2), "Hide-and-seek!"));
        table.say(1, "/endgame");
        assert!(table.game(0).is_some(), "only the host ends it");
        table.say(0, "/endgame");
        assert_eq!(table.game(0), None);
        assert!(contains(&table.heard(1), "Mario ended the game."));
    }
    table.say(0, "/endgame");
    assert!(contains(&table.heard(0), "No game is being played."));
}

#[test]
fn the_seekers_are_held_and_counted_down_while_the_hiders_hide_then_seek() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/hide Mario");
    let game = table
        .game(1)
        .unwrap_or_else(|| unreachable!("a game began"));
    assert_eq!(game.phase, Phase::Hiding);
    // As it was sent at the start, which the resends a second apart bring down after.
    assert!((27..=30).contains(&game.seconds_left), "{game:?}");
    assert!(game.seekers.contains(id(0)) && game.hiders.contains(id(1)));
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
    let left = table.game(0).map(|game| game.seconds_left);
    assert!(left.is_some_and(|left| left <= 20), "{left:?}");
    table.pass(Duration::from_secs(19));
    assert_eq!(table.game(0).map(|game| game.phase), Some(Phase::Seeking));
    let said = table.heard(1);
    assert!(
        contains(&said, "Ready or not: seek! 5 min to find 2 hiders."),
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
        table
            .game(0)
            .is_some_and(|game| game.hiders.contains(id(1))),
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
            table
                .game(0)
                .is_some_and(|game| game.hiders.contains(id(2))),
            "{why}"
        );
    }
    // At a menu where she stood.
    table.put(2, near(50.0, 0.0, 1));
    table.put(2, None);
    table.pass(Duration::from_secs(1));
    assert!(
        table
            .game(0)
            .is_some_and(|game| game.hiders.contains(id(2))),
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
    assert_eq!(table.game(0), None);
    assert_eq!(table.rules.get(&1), Some(&Rules::ALLOWED), "warps back");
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
        table.join(back_at, name, (None, token));
        table.put(back_at, Some(apart(back_at)));
        table.settle();
    }
    table.join(12, "Toad", (None, None));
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
    let game = table
        .game(2)
        .unwrap_or_else(|| unreachable!("a game is played"));
    let numbers = |name: &str| {
        let roster = table.session.roster();
        let entry = roster.iter().find(|entry| entry.name.as_str() == name);
        entry.map(|entry| entry.player)
    };
    let (Some(mario), Some(luigi), Some(toad)) =
        (numbers("Mario"), numbers("Luigi"), numbers("Toad"))
    else {
        unreachable!("all three are listed");
    };
    assert!(
        game.seekers.contains(mario) && game.seekers.contains(toad),
        "{game:?}"
    );
    assert!(game.hiders.contains(luigi), "{game:?}");
    assert_eq!(table.worn(mario.get()), Some(seekers_outfit()));
    // Mario, the host, plays from port 10 now.
    table.say(10, "/endgame");
    // A player of the session keeps it in its own: Mario is red again.
    assert_eq!(table.worn(mario.get()), Some(outfit("red")));
}

#[test]
fn a_game_ends_when_its_last_hider_or_last_seeker_leaves_for_good() {
    let mut table = Table::new(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/hide Mario 10s");
    table.leave(2, false);
    table.settle();
    assert!(table.game(0).is_some(), "Luigi still hides");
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
    assert_eq!(table.game(0), None);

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
    table.start_and_seek("/hide Mario 10s 1m", Duration::from_secs(10));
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
    // A second's ticks, so that each far update has come.
    let second = |table: &mut Table| {
        table.states.clear();
        for _ in 0..30 {
            table.step(TICK_INTERVAL);
        }
    };
    second(&mut table);
    let of_luigi = table.states_of(0, 1);
    assert!(!of_luigi.is_empty() && of_luigi.iter().all(|state| *state == nowhere));
    assert!(
        of_luigi.len() <= 2,
        "as seldom as one elsewhere: {}",
        of_luigi.len()
    );
    assert!(table.states_of(0, 2).iter().all(|state| *state == nowhere));
    assert!(
        table.states_of(1, 0).iter().all(|state| *state == mario),
        "hiders see seekers"
    );
    assert!(
        table.states_of(2, 1).iter().all(|state| *state == luigi),
        "and each other"
    );

    table.pass(Duration::from_secs(10));
    second(&mut table);
    let of_luigi = table.states_of(0, 1);
    assert!(of_luigi.len() >= 25 && of_luigi.iter().all(|state| *state == luigi));
    let of_peach = table.states_of(0, 2);
    assert!(!of_peach.is_empty() && of_peach.iter().all(|state| *state == nowhere));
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

    let punch = |table: &mut Table, hit: u16| {
        let hits = Packet::Hits(vec![Hit {
            target: id(0),
            kind: HitKind::Punch,
            id: hit,
        }]);
        table.session.receive(client(1), hits, table.now);
        table.settle();
    };
    punch(&mut table, 1);
    let refused = HitRejection::Game;
    let is_refused =
        |event: &Event| matches!(event, Event::HitRejected { reason, .. } if *reason == refused);
    assert!(table.events.iter().any(is_refused), "{:?}", table.events);
    table.pass(Duration::from_secs(10));
    table.events.clear();
    punch(&mut table, 2);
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
    assert!(
        table
            .game(0)
            .is_some_and(|game| game.seekers.contains(id(1)))
    );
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
