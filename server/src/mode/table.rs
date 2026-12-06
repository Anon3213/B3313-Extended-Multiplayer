//! A table to play the session's games at in tests, through the session's own interface, as
//! its players' bridges and its host drive it: packets in, ticks, and what goes out and is
//! said. Time is the tests' own, so a game of minutes takes none.

use crate::{Config, Event, Session, TICK_INTERVAL};
use b3313_protocol::secure::Token;
use b3313_protocol::{
    Ack, Hit, HitKind, Message, Mode, Name, Outfit, PLAYER_STATE_SIZE, Packet, PlayerId,
    PlayerState, Position, Rules, Sighting, Star, StarNews, Stream, Timer, Vitals,
};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

pub(crate) const HOST_PASSWORD: &str = "crown";
/// Where the players stand unless a test moves them: level 9, the castle's grounds in A2AE.
pub(crate) const HOME: (i16, u8) = (9, 1);
/// Where every bridge of a test is, by its port.
const FIRST_PORT: u16 = 40_000;

pub(crate) fn client(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, FIRST_PORT + port))
}

pub(crate) fn id(number: u8) -> PlayerId {
    PlayerId::new(number).unwrap_or_else(|| unreachable!("{number} is a player's number"))
}

pub(crate) fn outfit(name: &str) -> Outfit {
    Outfit::named(name).unwrap_or_else(|| unreachable!("{name} is an outfit"))
}

/// A Mario at `position` in `place`, as the game's slot lays it out.
pub(crate) fn at((level, area): (i16, u8), position: [f32; 3]) -> PlayerState {
    let mut state = [0; PLAYER_STATE_SIZE];
    let [high, low] = level.to_be_bytes();
    let mut bytes = vec![1, area, high, low];
    bytes.extend(position.iter().flat_map(|along| along.to_be_bytes()));
    for (slot, byte) in state.iter_mut().zip(bytes) {
        *slot = byte;
    }
    state
}

/// Where the player at `port` stands until a test moves them: at home, a thousand units from
/// each other, far from touching.
pub(crate) fn home(port: u16) -> PlayerState {
    at(HOME, [1000.0 * f32::from(port), 0.0, 0.0])
}

pub(crate) fn star((level, area): (i16, u8), parameters: u32, position: [f32; 3]) -> Star {
    Star {
        level,
        area,
        parameters,
        position: Position::new(position).unwrap_or_else(|| unreachable!("a place")),
    }
}

pub(crate) fn contains(lines: &[String], words: &str) -> bool {
    lines.iter().any(|line| line.contains(words))
}

/// A session and its players' bridges, by port, each sending its game's state every step.
pub(crate) struct Table {
    pub session: Session,
    pub now: Instant,
    sequence: u32,
    /// Each port in the session, with its Mario, or none for a game at a menu.
    games: BTreeMap<u16, Option<PlayerState>>,
    /// How many times each port's Mario died, as its bridge counts.
    deaths: BTreeMap<u16, u8>,
    pub tokens: BTreeMap<u16, Token>,
    said: u16,
    /// The number of the next star, and hit, each port's bridge reports.
    stars_sent: BTreeMap<u16, u16>,
    hits_sent: BTreeMap<u16, u16>,
    /// What each port was told in the chat, not yet looked at.
    chat: BTreeMap<u16, Vec<String>>,
    /// The game, the rules, and each other player's state, as each port was last sent them.
    pub modes: BTreeMap<u16, Option<Mode>>,
    pub rules: BTreeMap<u16, Rules>,
    pub timers: BTreeMap<u16, Timer>,
    pub states: BTreeMap<(u16, PlayerId), Vec<PlayerState>>,
    pub events: Vec<Event>,
}

impl Table {
    /// `names` in a session, the first its host, each at home apart from the others.
    pub(crate) fn new(names: &[&str]) -> Self {
        let mut table = Self {
            session: Session::with_config(Config {
                host_password: HOST_PASSWORD.to_owned(),
                ..Config::default()
            }),
            now: Instant::now(),
            sequence: 1,
            games: BTreeMap::new(),
            deaths: BTreeMap::new(),
            tokens: BTreeMap::new(),
            said: 0,
            stars_sent: BTreeMap::new(),
            hits_sent: BTreeMap::new(),
            chat: BTreeMap::new(),
            modes: BTreeMap::new(),
            rules: BTreeMap::new(),
            timers: BTreeMap::new(),
            states: BTreeMap::new(),
            events: Vec::new(),
        };
        for (port, name) in (0..).zip(names) {
            table.join(port, name);
        }
        table.settle();
        table.heard_by_all();
        table
    }

    /// A bridge joins from `port` for `name`, its game at home.
    pub(crate) fn join(&mut self, port: u16, name: &str) {
        self.join_as(port, name, (None, None));
    }

    /// A bridge joins from `port` for `name`, with the outfit it brings, and showing a token
    /// if it joins again; its game at home.
    pub(crate) fn join_as(
        &mut self,
        port: u16,
        name: &str,
        (outfit, returning): (Option<Outfit>, Option<Token>),
    ) {
        self.hello(port);
        self.introduce(port, name, (outfit, returning));
    }

    /// The bridge at `port`, let in, says who its player is.
    pub(crate) fn introduce(
        &mut self,
        port: u16,
        name: &str,
        (outfit, returning): (Option<Outfit>, Option<Token>),
    ) {
        let introduce = Packet::Introduce {
            name: Name::new(name),
            outfit,
            host_password: if port == 0 { HOST_PASSWORD } else { "" }.to_owned(),
            returning,
        };
        self.session.receive(client(port), introduce, self.now);
    }

    /// A bridge from `port` is let in, its game at home, and has not yet said who it is.
    pub(crate) fn hello(&mut self, port: u16) {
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
        self.games.insert(port, Some(home(port)));
        // A new bridge counts deaths from none.
        self.deaths.insert(port, 0);
    }

    /// The player at `port` goes: for good, or only this connection, as before joining again.
    pub(crate) fn leave(&mut self, port: u16, returning: bool) {
        self.session
            .receive(client(port), Packet::Bye { returning }, self.now);
        self.games.remove(&port);
    }

    pub(crate) fn put(&mut self, port: u16, state: Option<PlayerState>) {
        self.games.insert(port, state);
    }

    /// The bridge at `port` says a warp took its player to `place`, and the session settles.
    pub(crate) fn reached(&mut self, port: u16, (level, area): (i16, u8)) {
        let reached = Packet::Reached { level, area };
        self.session.receive(client(port), reached, self.now);
        self.settle();
    }

    /// A warp takes the player at `port` to `place`, and the session settles: they are there,
    /// and their bridge says so.
    pub(crate) fn warp(&mut self, port: u16, place: (i16, u8)) {
        self.put(port, Some(at(place, [0.0, 0.0, 0.0])));
        self.reached(port, place);
    }

    /// The Mario at `port` dies, as his bridge counts it in the states it sends.
    pub(crate) fn die(&mut self, port: u16) {
        let deaths = self.deaths.entry(port).or_default();
        *deaths = deaths.wrapping_add(1);
    }

    /// `by` passes, after which every bridge sends its game's state, or that it is away, and
    /// the session ticks; what it sends each port is taken in, and its chat acknowledged.
    pub(crate) fn step(&mut self, by: Duration) {
        self.now += by;
        let slots = by.as_millis() / TICK_INTERVAL.as_millis();
        self.sequence += u32::try_from(slots).unwrap_or(1).max(1);
        for (&port, game) in &self.games {
            let packet = match game {
                Some(state) => {
                    let mut state = *state;
                    let vitals = Vitals {
                        health: Some(Vitals::MAX_WEDGES),
                        deaths: self.deaths.get(&port).copied().unwrap_or_default(),
                    };
                    vitals.write(&mut state);
                    Packet::State {
                        sequence: self.sequence,
                        state,
                    }
                }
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
                Packet::Timer(timer) => {
                    self.timers.insert(port, timer);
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
    pub(crate) fn settle(&mut self) {
        for _ in 0..10 {
            self.step(TICK_INTERVAL);
        }
    }

    /// `time` passes, a second at a step, and then the session settles.
    pub(crate) fn pass(&mut self, time: Duration) {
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
    pub(crate) fn say(&mut self, port: u16, text: &str) {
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
    pub(crate) fn report(&mut self, port: u16, sighting: Sighting, star: Star) -> Option<Packet> {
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
    pub(crate) fn collect(&mut self, port: u16, state: PlayerState, star: Star) {
        self.put(port, Some(state));
        self.settle();
        self.report(port, Sighting::Collected, star);
    }

    /// The bridge at `port` reports its Mario's punch landing on player `target`, and the
    /// session settles.
    pub(crate) fn hit(&mut self, port: u16, target: u8) {
        let number = self.hits_sent.entry(port).or_default();
        *number += 1;
        let hits = Packet::Hits(vec![Hit {
            target: id(target),
            kind: HitKind::Punch,
            id: *number,
        }]);
        self.session.receive(client(port), hits, self.now);
        self.settle();
    }

    /// Whether a hit landed since what happened was last forgotten.
    pub(crate) fn a_hit_landed(&self) -> bool {
        (self.events.iter()).any(|event| matches!(event, Event::Hit { .. }))
    }

    /// What the player at `port` was told since last asked.
    pub(crate) fn heard(&mut self, port: u16) -> Vec<String> {
        self.chat.remove(&port).unwrap_or_default()
    }

    /// Forgets what everyone was told so far, and what happened.
    pub(crate) fn heard_by_all(&mut self) {
        self.chat.clear();
        self.events.clear();
    }

    /// The game the player at `port` was last sent, if one.
    pub(crate) fn mode(&self, port: u16) -> Option<Mode> {
        self.modes.get(&port).copied().flatten()
    }

    pub(crate) fn worn(&self, player: u8) -> Option<Outfit> {
        let roster = self.session.roster();
        let entry = roster.iter().find(|entry| entry.player == id(player));
        entry.map(|entry| entry.outfit)
    }

    /// The number the player called `name` has now.
    pub(crate) fn number_of(&self, name: &str) -> Option<PlayerId> {
        let roster = self.session.roster();
        let entry = roster.iter().find(|entry| entry.name.as_str() == name);
        entry.map(|entry| entry.player)
    }

    /// What the player at `port` was sent of player `other` since last asked.
    pub(crate) fn states_of(&mut self, port: u16, other: u8) -> Vec<PlayerState> {
        self.states.remove(&(port, id(other))).unwrap_or_default()
    }
}
