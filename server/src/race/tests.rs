//! A race to one star through a session's own interface, as its players' bridges and its host
//! drive it: packets in, ticks, and what goes out and is said. Time is the tests' own, so a
//! ten-minute race takes none.

use super::{NO_STAR_COLLECTED, NO_STAR_UNCOLLECTED, STAR_HEIGHT, STAR_REACH, Start};
use crate::stars::Pool;
use crate::{Config, Event, Session, TICK_INTERVAL};
use b3313_protocol::{
    Ack, Message, Mode, Name, PLAYER_STATE_SIZE, Packet, PlayerState, Position, Race as Told, Rule,
    Rules, Sighting, Star, StarNews, Stream,
};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

const HOST_PASSWORD: &str = "crown";
/// Where every bridge of a test is, by its port.
const FIRST_PORT: u16 = 41_000;
/// Where the players stand unless a test moves them: level 9, the castle's grounds in A2AE.
const HOME: (i16, u8) = (9, 1);
/// The star the probe of a running A2AE game found, and one beside it in another area.
const PARAMETERS: u32 = 0x7800_012A;
const STAR_AT: [f32; 3] = [-1200.0, 300.0, 4500.0];
const TEN_ONE: (i16, u8) = (10, 1);
const TEN_TWO: (i16, u8) = (10, 2);

fn client(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, FIRST_PORT + port))
}

/// A Mario at `position` in `place`, as the game's slot lays it out.
fn at((level, area): (i16, u8), position: [f32; 3]) -> PlayerState {
    let mut state = [0; PLAYER_STATE_SIZE];
    let [high, low] = level.to_be_bytes();
    let mut bytes = vec![1, area, high, low];
    bytes.extend(position.iter().flat_map(|along| along.to_be_bytes()));
    for (slot, byte) in state.iter_mut().zip(bytes) {
        *slot = byte;
    }
    state
}

fn home(port: u16) -> PlayerState {
    at(HOME, [1000.0 * f32::from(port), 0.0, 0.0])
}

fn star((level, area): (i16, u8), parameters: u32, position: [f32; 3]) -> Star {
    Star {
        level,
        area,
        parameters,
        position: Position::new(position).unwrap_or_else(|| unreachable!("a place")),
    }
}

/// A session and its players' bridges, by port, each sending its game's state every step.
struct Table {
    session: Session,
    now: Instant,
    sequence: u32,
    games: BTreeMap<u16, Option<PlayerState>>,
    /// The number of the next star each port's bridge reports.
    stars_sent: BTreeMap<u16, u16>,
    said: u16,
    chat: BTreeMap<u16, Vec<String>>,
    modes: BTreeMap<u16, Option<Mode>>,
    rules: BTreeMap<u16, Rules>,
    events: Vec<Event>,
}

impl Table {
    /// `names` in a session, the first its host, each at home apart from the others.
    fn new(names: &[&str]) -> Self {
        let mut table = Self {
            session: Session::with_config(Config {
                host_password: HOST_PASSWORD.to_owned(),
                ..Config::default()
            }),
            now: Instant::now(),
            sequence: 1,
            games: BTreeMap::new(),
            stars_sent: BTreeMap::new(),
            said: 0,
            chat: BTreeMap::new(),
            modes: BTreeMap::new(),
            rules: BTreeMap::new(),
            events: Vec::new(),
        };
        for (port, name) in (0..).zip(names) {
            table.join(port, name);
        }
        table.settle();
        table.forget_heard();
        table
    }

    fn join(&mut self, port: u16, name: &str) {
        let hello = Packet::Hello {
            cookie: 0,
            game: 1,
            handshake: Vec::new(),
        };
        self.session.receive(client(port), hello, self.now);
        let introduce = Packet::Introduce {
            name: Name::new(name),
            outfit: None,
            host_password: if port == 0 { HOST_PASSWORD } else { "" }.to_owned(),
            returning: None,
        };
        self.session.receive(client(port), introduce, self.now);
        self.games.insert(port, Some(home(port)));
    }

    fn put(&mut self, port: u16, state: Option<PlayerState>) {
        self.games.insert(port, state);
    }

    /// `by` passes, after which every bridge sends its game's state, or that it is away, and
    /// the session ticks; what it sends each port is taken in, and its chat acknowledged.
    fn step(&mut self, by: Duration) {
        self.now += by;
        self.sequence += 1;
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
                _ => {}
            }
        }
        self.events.extend(self.session.take_events());
    }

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

    /// The player at `port` types `text`, and two seconds pass.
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

    /// The bridge at `port` reports a star, as its game showed it, and the session settles;
    /// it is answered with how far its stars were taken.
    fn report(&mut self, port: u16, sighting: Sighting, star: Star) -> Option<Packet> {
        let id = self.stars_sent.entry(port).or_default();
        let news = StarNews {
            id: *id,
            sighting,
            star,
        };
        *id += 1;
        let answer = self
            .session
            .receive(client(port), Packet::Stars(vec![news]), self.now);
        self.settle();
        answer
    }

    /// The player at `port` goes to `state` and their bridge, once the server has them there,
    /// reports collecting `star`.
    fn collect(&mut self, port: u16, state: PlayerState, star: Star) {
        self.put(port, Some(state));
        self.settle();
        self.report(port, Sighting::Collected, star);
    }

    fn heard(&mut self, port: u16) -> Vec<String> {
        self.chat.remove(&port).unwrap_or_default()
    }

    fn forget_heard(&mut self) {
        self.chat.clear();
        self.events.clear();
    }

    /// The race the player at `port` was last sent, if one.
    fn race(&self, port: u16) -> Option<Told> {
        match self.modes.get(&port).copied().flatten()? {
            Mode::Race(race) => Some(race),
            Mode::HideAndSeek(_) => None,
        }
    }

    /// The stars known, as `/race` and `/race new` choose among them.
    fn known(&self, pool: Pool) -> usize {
        self.session.stars().pool(pool).len()
    }
}

fn contains(lines: &[String], words: &str) -> bool {
    lines.iter().any(|line| line.contains(words))
}

/// Mario, standing on the star of 10-1 as he takes it.
fn on_the_star() -> PlayerState {
    at(TEN_ONE, [STAR_AT[0] + 40.0, STAR_AT[1] - 100.0, STAR_AT[2]])
}

/// A table whose players collected the star of 10-1 before, and are all back home.
fn table_knowing_a_star(names: &[&str]) -> Table {
    let mut table = Table::new(names);
    table.collect(1, on_the_star(), star(TEN_ONE, PARAMETERS, STAR_AT));
    table.put(1, Some(home(1)));
    table.settle();
    table.forget_heard();
    table
}

/// `/race` reads a length in minutes and `new`, in either order, at the console too; a
/// length out of its range, given twice, or any other word is refused with why.
#[test]
fn race_takes_a_length_and_new_in_any_order_and_refuses_what_it_does_not_know() {
    let start = |minutes: u64, pool| Start {
        length: Duration::from_secs(minutes * 60),
        pool,
    };
    assert_eq!(Start::parse(""), Ok(start(10, Pool::Collected)));
    assert_eq!(Start::parse("NEW 15M"), Ok(start(15, Pool::Uncollected)));
    assert_eq!(Start::parse("3m new"), Ok(start(3, Pool::Uncollected)));
    let console = crate::Command::parse("race 20m");
    assert_eq!(
        console,
        Ok(crate::Command::Race(start(20, Pool::Collected)))
    );
    for (words, why) in [
        ("1m", "2 to 30 minutes"),
        ("31m", "2 to 30 minutes"),
        ("99999999999999999999m", "2 to 30 minutes"),
        ("5m 6m", "one length"),
        ("soon", "not soon"),
        ("30s", "not 30s"),
    ] {
        let said = Start::parse(words).err().unwrap_or_default();
        assert!(said.contains(why), "{words}: {said}");
    }
}

/// With no star known, `/race` says so and what to do, for either kind; only the host
/// starts one, and not while a game is played.
#[test]
fn a_race_needs_the_host_and_a_star_known_of_the_kind_asked() {
    let mut table = Table::new(&["Mario", "Luigi"]);
    table.say(0, "/race");
    assert!(contains(&table.heard(0), NO_STAR_COLLECTED));
    table.say(0, "/race new");
    assert!(contains(&table.heard(0), NO_STAR_UNCOLLECTED));
    assert_eq!(table.race(0), None);

    // A star seen as an area loaded is one nobody has collected.
    table.put(1, Some(at(TEN_TWO, [0.0, 0.0, 0.0])));
    table.settle();
    table.report(1, Sighting::Seen, star(TEN_TWO, 7, [10.0, 0.0, 10.0]));
    assert_eq!(
        (table.known(Pool::Collected), table.known(Pool::Uncollected)),
        (0, 1)
    );
    table.say(0, "/race");
    assert!(
        contains(&table.heard(0), NO_STAR_COLLECTED),
        "seen is not collected"
    );
    table.say(1, "/race new");
    assert!(contains(
        &table.heard(1),
        "Only the host can start or end a game"
    ));
    table.say(0, "/race new");
    assert!(table.race(1).is_some());
    assert!(contains(&table.heard(1), "Race!"));
    table.say(0, "/race new");
    assert!(contains(&table.heard(0), "/endgame ends it first"));
    table.say(0, "/hide");
    assert!(contains(&table.heard(0), "/endgame ends it first"));
}

/// A star is taken only from a player whose game the server has in its area, and one
/// collected only from beside where the bridge says it was: a bridge's word on a star
/// elsewhere counts for nothing, and one collected elsewhere is flagged.
#[test]
fn a_star_is_known_only_from_a_player_the_server_has_there() {
    let mut table = Table::new(&["Mario", "Luigi"]);
    let ten_one = star(TEN_ONE, PARAMETERS, STAR_AT);
    // Luigi is at home: neither sighting of a star of 10-1 is his to report.
    table.report(1, Sighting::Seen, ten_one);
    table.report(1, Sighting::Collected, ten_one);
    assert_eq!(
        table.known(Pool::Uncollected) + table.known(Pool::Collected),
        0
    );
    let luigi = b3313_protocol::PlayerId::new(1);
    assert!(luigi.is_some_and(|luigi| table.events.contains(&Event::StarRefused(luigi))));
    // A game at a menu reports nothing that counts either.
    table.put(1, None);
    table.settle();
    table.report(1, Sighting::Collected, ten_one);
    assert_eq!(table.known(Pool::Collected), 0);
    // In its area but far from it: seen, and not collected.
    table.put(1, Some(at(TEN_ONE, [3000.0, 300.0, 4500.0])));
    table.settle();
    table.report(1, Sighting::Seen, ten_one);
    table.report(1, Sighting::Collected, ten_one);
    assert_eq!(
        (table.known(Pool::Collected), table.known(Pool::Uncollected)),
        (0, 1)
    );
    // Mario beside it, his game running: collected, a star already had counted alike.
    table.collect(0, on_the_star(), ten_one);
    assert_eq!(
        (table.known(Pool::Collected), table.known(Pool::Uncollected)),
        (1, 0)
    );
    let answer = table.report(0, Sighting::Collected, ten_one);
    assert!(
        matches!(answer, Some(Packet::Acks(acks)) if acks.iter().any(|ack| ack.stream == Stream::Stars)),
        "every report is acknowledged, taken or not"
    );
}

/// The race's star is told only as hints, at their times, the same to everyone: the level at
/// once, the area at a third, how near the racers are at two thirds and five sixths; where it
/// is exactly, only once the race is over. Warps are off meanwhile and back after.
#[test]
fn hints_come_at_their_times_and_name_no_more_than_they_should() {
    let mut table = table_knowing_a_star(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/race 6m");
    let told = table
        .race(2)
        .unwrap_or_else(|| unreachable!("a race began"));
    assert!((355..=360).contains(&told.seconds_left), "{told:?}");
    let warps_off = Rules::ALLOWED.with(Rule::Warps, false);
    assert_eq!(table.rules.get(&2), Some(&warps_off));
    let first = table.heard(2);
    assert!(
        contains(&first, "Race!") && contains(&first, "level 10"),
        "{first:?}"
    );
    assert!(!contains(&first, "area"), "{first:?}");
    assert_eq!(first, table.heard(1), "everyone is told alike");

    // Just before a third of six minutes, nothing more; at it, the area.
    table.pass(Duration::from_secs(115));
    assert_eq!(table.heard(2), Vec::<String>::new());
    table.pass(Duration::from_secs(5));
    let second = table.heard(2);
    assert!(
        contains(&second, "area 1 of that level (10-1)"),
        "{second:?}"
    );

    // At two thirds, nobody is in its area; at five sixths, Peach is, 1000 units off.
    table.pass(Duration::from_secs(120));
    assert!(contains(&table.heard(2), "nobody is in its area yet"));
    table.put(
        2,
        Some(at(TEN_ONE, [STAR_AT[0] + 1000.0, STAR_AT[1], STAR_AT[2]])),
    );
    table.pass(Duration::from_secs(60));
    let fourth = table.heard(1);
    assert!(
        contains(
            &fourth,
            "1 racer is in its area; the nearest is about 1000 units"
        ),
        "{fourth:?}"
    );

    // No hint named the star's place, nor its parameters; the end does.
    let hints = [first, second, fourth].concat();
    assert!(
        !contains(&hints, "-1200") && !contains(&hints, "7800012"),
        "{hints:?}"
    );
    for line in &hints {
        assert!(line.len() <= b3313_protocol::MAX_MESSAGE_LENGTH, "{line}");
    }
    table.pass(Duration::from_secs(60));
    let end = table.heard(0);
    assert!(
        contains(&end, "Time is up: nobody collected the star."),
        "{end:?}"
    );
    assert!(
        contains(&end, "The star was in 10-1, at -1200, 300, 4500."),
        "{end:?}"
    );
    assert_eq!(table.race(0), None);
    assert_eq!(table.rules.get(&0), Some(&Rules::ALLOWED), "warps back");
}

/// A win needs the claimant where the server has them: a claim from too far is refused and
/// the race goes on; the one beside the star wins, and everyone is told who and how long it
/// took. The star still counts as anyone's star collected.
#[test]
fn a_win_needs_the_claimant_beside_the_star_and_ends_the_race() {
    let mut table = table_knowing_a_star(&["Mario", "Luigi", "Peach"]);
    table.say(0, "/race");
    table.pass(Duration::from_secs(60));
    table.forget_heard();
    let ten_one = star(TEN_ONE, PARAMETERS, STAR_AT);
    // Peach and Mario say they took it, the server having them in the area but out of reach:
    // to the side, and above.
    let too_far = [STAR_AT[0] + STAR_REACH + 50.0, STAR_AT[1], STAR_AT[2]];
    table.collect(2, at(TEN_ONE, too_far), ten_one);
    let above = [STAR_AT[0], STAR_AT[1] + STAR_HEIGHT + 50.0, STAR_AT[2]];
    table.collect(0, at(TEN_ONE, above), ten_one);
    // And from another area, where the claim's own place is no help.
    table.collect(2, at(TEN_TWO, STAR_AT), ten_one);
    assert!(table.race(0).is_some(), "the race goes on");
    assert!(!contains(&table.heard(0), "wins"));
    assert!(
        table
            .events
            .iter()
            .any(|event| matches!(event, Event::StarRefused(_)))
    );
    // Another star of the same area is no win.
    table.collect(1, on_the_star(), star(TEN_ONE, PARAMETERS + 1, STAR_AT));
    assert!(table.race(0).is_some());
    // Luigi takes it, from where he is.
    table.collect(1, on_the_star(), ten_one);
    let said = table.heard(2);
    assert!(
        contains(&said, "Luigi collected the star in 1:0"),
        "{said:?}"
    );
    assert!(
        contains(&said, "wins the race!") && contains(&said, "10-1"),
        "{said:?}"
    );
    assert_eq!(table.race(2), None);
    assert_eq!(table.rules.get(&2), Some(&Rules::ALLOWED));
    assert!(
        table
            .events
            .iter()
            .any(|event| matches!(event, Event::Game(line) if line.contains("wins")))
    );
}

/// The race's star is in an area nobody stands in as it begins, where there is one; with
/// every star's area held, one of them all the same.
#[test]
fn the_star_is_one_whose_area_nobody_stands_in_as_the_race_begins() {
    let mut table = table_knowing_a_star(&["Mario", "Luigi", "Peach"]);
    table.collect(
        1,
        at(TEN_TWO, [40.0, -100.0, 0.0]),
        star(TEN_TWO, 9, [0.0, 0.0, 0.0]),
    );
    // Mario stands in 10-2 as each race begins.
    table.put(0, Some(at(TEN_TWO, [500.0, 0.0, 0.0])));
    table.put(1, Some(home(1)));
    table.settle();
    for _ in 0..8 {
        table.say(0, "/race");
        table.say(0, "/endgame");
        let said = table.heard(1);
        assert!(contains(&said, "Mario ended the race."), "{said:?}");
        assert!(contains(&said, "The star was in 10-1"), "{said:?}");
    }
    // Both areas held, as Peach comes to 10-1: the race still begins, for either.
    table.put(2, Some(at(TEN_ONE, [0.0, 0.0, 0.0])));
    table.settle();
    let mut places = Vec::new();
    // Chosen at random: the same area every time of 24 would be one chance in eight million.
    for _ in 0..24 {
        table.say(0, "/race");
        table.say(0, "/endgame");
        let said = table.heard(1);
        places.push(contains(&said, "The star was in 10-1"));
    }
    assert!(
        places.contains(&true) && places.contains(&false),
        "{places:?}"
    );
}

/// Whoever joins while a race runs races too: told it is on, how long is left, and every
/// hint so far.
#[test]
fn a_joiner_is_told_the_race_and_its_hints_so_far() {
    let mut table = table_knowing_a_star(&["Mario", "Luigi"]);
    table.say(0, "/race 3m");
    table.pass(Duration::from_secs(65));
    table.join(2, "Peach");
    table.settle();
    let told = table.heard(2);
    assert!(
        contains(
            &told,
            "A race is on: the first to collect one star wins, 1:5"
        ),
        "{told:?}"
    );
    assert!(
        contains(&told, "level 10") && contains(&told, "(10-1)"),
        "{told:?}"
    );
    assert!(
        table
            .race(2)
            .is_some_and(|race| (100..=115).contains(&race.seconds_left))
    );
    // Told once.
    table.pass(Duration::from_secs(5));
    assert!(!contains(&table.heard(2), "A race is on"));
    // And may win.
    table.collect(2, on_the_star(), star(TEN_ONE, PARAMETERS, STAR_AT));
    assert!(contains(&table.heard(0), "Peach collected the star"));
}

/// The server's owner starts and ends a race as the host does.
#[test]
fn the_servers_owner_starts_and_ends_a_race() {
    let mut table = table_knowing_a_star(&["Mario", "Luigi"]);
    let start = Start::parse("").unwrap_or_else(|why| unreachable!("{why}"));
    assert_eq!(table.session.start_race(&start, None, table.now), Ok(()));
    table.settle();
    assert!(table.race(0).is_some());
    assert!(table.events.contains(&Event::Game(
        "The server's owner started a race to one star.".to_owned()
    )));
    assert_eq!(table.session.end_game(None, table.now), Ok(()));
    table.settle();
    assert!(contains(
        &table.heard(0),
        "The server's owner ended the race."
    ));
    assert_eq!(table.race(0), None);
}
