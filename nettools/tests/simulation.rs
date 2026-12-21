//! Whole sessions simulated in virtual time: the server's own `Session`, players who come, go,
//! warp and collect, and a network that loses, repeats, delays and reorders what they send.
//!
//! The players' bridges are models here, which do with what they are sent what the bridge does
//! (`b3313_bridge::client`), and nothing of their own can fail. What is checked is what players
//! would see go wrong: a coin counted twice or never, an object two games run or none does, two
//! hosts, a name or role not given back, games that make their levels from unlike worlds.
//!
//! Everything random comes from a session's seed, so a failure names the seed that has it again:
//!
//! ```text
//! B3313_SIM_SEED=1234 cargo nextest run -p b3313-nettools --test simulation
//! ```
//!
//! `B3313_SIM_SESSIONS` is how many to run, from that seed on or from 0: one with a seed given,
//! and `SESSIONS` without.

use b3313_nettools::netsim::{Impairment, Random};
use b3313_protocol::secure::Token;
use b3313_protocol::world::{WORLD_VALID_AT, is_usable_world};
use b3313_protocol::{
    Coin, Inbox, MAX_COINS_PER_PACKET, MAX_OBJECT_ID, MAX_OBJECTS_PER_PACKET, Name,
    OBJECT_STATE_SIZE, ObjectSet, ObjectState, Outbox, Packet, PlayerId, Role, RosterEntry, Stream,
    WORLD_INPUTS_SIZE, Whereabouts, WorldInputs,
};
use b3313_server::{Config, Session, TICK_INTERVAL};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::net::SocketAddr;
use std::num::NonZeroUsize;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

/// How many sessions every test run simulates.
const SESSIONS: u64 = 24;
/// Steps of a session, each a tick of the server and a send slot of every bridge: 30 seconds of
/// play on a bad network, then ten on a perfect one with nobody doing anything, after which all
/// must agree.
const PLAY_STEPS: u32 = 900;
const SETTLE_STEPS: u32 = 300;
/// Steps after which something sent in every one of them has surely arrived.
const SURELY_HEARD: u32 = 90;
/// Steps after which a coin the server took has surely gone to everyone there.
const SURELY_DELIVERED: u32 = 150;
/// The least steps a player stays anywhere, as a warp takes a game seconds.
const LEAST_STAY: u32 = 60;

const HOST_PASSWORD: &str = "open sesame";
type Place = (i16, u8);
/// Two areas of one level, whose coins count across both, and another level.
const PLACES: [Place; 3] = [(16, 1), (16, 2), (9, 1)];
/// Of `PLACES`, those of the level the first player never leaves, so its coins are never
/// forgotten.
const KEPT_PLACES: usize = 2;
const NAMES: [&str; 8] = ["Ann", "Bob", "Cleo", "Dan", "Eve", "Finn", "Gus", "Hana"];

fn chance(random: &mut Random, of: f64) -> bool {
    random.unit() < of
}

/// A number from `least` up to, but not including, `end`.
fn between(random: &mut Random, least: u32, end: u32) -> u32 {
    let span = u64::from(end - least);
    least + u32::try_from(random.next_u64() % span).unwrap_or_default()
}

fn one_of(random: &mut Random, count: usize) -> usize {
    let end = u32::try_from(count).unwrap_or(1);
    usize::try_from(between(random, 0, end)).unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Way {
    ToServer,
    ToBridge,
}

/// Something on its way, in order of when it arrives. `order` is that of sending, as a sealed
/// datagram's nonce is.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Flight {
    at: Instant,
    order: u64,
    way: Way,
    /// The bridge's address, whichever way it goes.
    bridge: SocketAddr,
    data: Vec<u8>,
}

struct Network {
    impairment: Impairment,
    /// The chance that something sent arrives twice.
    repeats: f64,
    flights: BinaryHeap<Reverse<Flight>>,
    sent: u64,
}

impl Network {
    fn post(
        &mut self,
        random: &mut Random,
        now: Instant,
        (way, bridge): (Way, SocketAddr),
        packet: &Packet,
    ) {
        self.sent += 1;
        let copies = if chance(random, self.repeats) { 2 } else { 1 };
        for _ in 0..copies {
            if let Some(at) = self.impairment.deliver_at(random, now) {
                self.flights.push(Reverse(Flight {
                    at,
                    order: self.sent,
                    way,
                    bridge,
                    data: packet.encode(),
                }));
            }
        }
    }

    /// The next thing to have arrived by `now`.
    fn arrived(&mut self, now: Instant) -> Option<Flight> {
        self.flights.peek().filter(|Reverse(next)| next.at <= now)?;
        self.flights.pop().map(|Reverse(flight)| flight)
    }
}

/// The last word the server sent of something it sends whole, whatever arrives after it.
struct Latest<T> {
    order: u64,
    word: Option<T>,
}

impl<T> Default for Latest<T> {
    fn default() -> Self {
        Self {
            order: 0,
            word: None,
        }
    }
}

impl<T> Latest<T> {
    fn take(&mut self, order: u64, word: T) {
        if order >= self.order {
            *self = Self {
                order,
                word: Some(word),
            };
        }
    }
}

/// A bridge's connection to the server, as `Connection` is.
struct Link {
    address: SocketAddr,
    player: PlayerId,
    token: Token,
    /// The token it shows, joining again.
    returning: Option<Token>,
    listed: bool,
    since: u32,
    sequence: u32,
    coins: Outbox<Coin>,
    coins_taken: Inbox,
    owned: Latest<(Place, ObjectSet)>,
    roster: Latest<Vec<RosterEntry>>,
    world: Option<Box<WorldInputs>>,
}

impl Link {
    /// The token to show if this connection is lost (`Connection::come_back_from`).
    fn token_to_show(&self) -> Token {
        self.returning
            .filter(|_| !self.listed)
            .unwrap_or(self.token)
    }
}

/// One player, over all their connections.
struct Person {
    number: u8,
    name: Name,
    link: Option<Link>,
    /// Their connections so far, each from another port.
    connections: u16,
    /// When they next try to join, with no connection.
    joins_at: u32,
    shows: Option<Token>,
    /// Coins of theirs a lost connection had no word on.
    carried: Vec<Coin>,
    place: Place,
    place_since: u32,
    level_since: u32,
    /// How often each coin another collected counted in their game.
    counted: BTreeMap<u16, u32>,
    /// The coins gone from the area they are in, as their game loaded it.
    gone: BTreeSet<u16>,
    /// What the server last called them, and whether they were the host, for as long as they
    /// may come back to that.
    known_as: Option<String>,
    was_host: bool,
}

impl Person {
    fn new(number: u8, name: &str) -> Option<Self> {
        Some(Self {
            number,
            name: Name::new(name)?,
            link: None,
            connections: 0,
            joins_at: u32::from(number) * 5,
            shows: None,
            carried: Vec::new(),
            place: PLACES[0],
            place_since: 0,
            level_since: 0,
            counted: BTreeMap::new(),
            gone: BTreeSet::new(),
            known_as: None,
            was_host: false,
        })
    }

    /// Whether they are there all along, in one level: the first, whose game also gives a
    /// world no game can use.
    const fn stays(&self) -> bool {
        self.number == 0
    }

    /// Whether they give the host password: two who come and go.
    const fn knows_password(&self) -> bool {
        self.number == 2 || self.number == 3
    }

    fn address(&self) -> SocketAddr {
        SocketAddr::from(([10, 0, 0, self.number + 1], 4000 + self.connections))
    }

    fn state(&self, step: u32) -> Packet {
        // Each walks to and fro over the area, at their own pace.
        let stride = 40 + 10 * u32::from(self.number);
        let along = u16::try_from((step * stride) % 6000).unwrap_or_default();
        let x = (f32::from(along) - 3000.0).abs() * 2.0 - 3000.0;
        let (level, area) = self.place;
        let here = Whereabouts {
            level,
            area,
            position: [x, 0.0, 0.0],
        };
        Packet::State {
            sequence: self.link.as_ref().map_or(0, |link| link.sequence),
            state: here.state(),
        }
    }

    /// The world their game offers: another in each, by the seed's byte.
    fn world(&self) -> Box<WorldInputs> {
        let mut world = Box::new([0; WORLD_INPUTS_SIZE]);
        if let Some(valid) = world.get_mut(WORLD_VALID_AT) {
            *valid = u8::from(!self.stays());
        }
        if let Some(theirs) = world.last_mut() {
            *theirs = self.number + 1;
        }
        world
    }

    fn goes_to(&mut self, place: Place, step: u32) {
        if place.0 != self.place.0 {
            self.level_since = step;
        }
        (self.place, self.place_since) = (place, step);
        self.gone.clear();
    }

    /// Loses the connection, to join again at step `joins_at`: as the player they were, or as
    /// one the server is to take for new.
    fn loses_link(&mut self, joins_at: u32, comes_back: bool) {
        let Some(link) = self.link.take() else {
            return;
        };
        self.joins_at = joins_at;
        if comes_back {
            self.shows = Some(link.token_to_show());
            self.carried = link.coins.waiting().copied().collect();
        } else {
            self.shows = None;
            (self.known_as, self.was_host) = (None, false);
        }
    }
}

/// A coin a player collected.
struct Collected {
    by: u8,
    step: u32,
    place: Place,
    /// How many connections it was carried over to: each may have it count once more, as the
    /// server cannot tell (`Connection::carry_coins_from`).
    carried: u32,
    /// Whether the server surely took it for everyone's.
    taken: bool,
}

/// A coin that must have counted in someone's game by a step, over the connection they had.
struct Expected {
    coin: u16,
    person: usize,
    connections: u16,
    by: u32,
}

struct World {
    random: Random,
    started: Instant,
    step: u32,
    session: Session,
    network: Network,
    people: Vec<Person>,
    coins: BTreeMap<u16, Collected>,
    expected: Vec<Expected>,
}

/// The name of the `number`th coin: one an object spawned, of which there are plenty.
fn coin_name(number: usize) -> Option<u16> {
    let number = u16::try_from(number).ok()?;
    let (spawner, key) = (1 + number / 128, number % 128);
    (spawner <= MAX_OBJECT_ID).then_some(0x8000 | (spawner << 7) | key)
}

/// An object's state, standing at a place of its own.
fn object_state(id: u16) -> ObjectState {
    let mut state = [0; OBJECT_STATE_SIZE];
    state[..2].copy_from_slice(&id.to_be_bytes());
    let x = f32::from(id) * 25.0 - 3000.0;
    state[4..8].copy_from_slice(&x.to_be_bytes());
    state
}

impl World {
    fn new(seed: u64) -> Self {
        let mut random = Random::new(seed);
        // From a good connection to one worse than anyone would play on.
        let impairment = Impairment {
            delay: Duration::from_millis(10),
            jitter: Duration::from_millis(u64::from(between(&mut random, 0, 200))),
            loss: random.unit() * 0.3,
        };
        let config = Config {
            host_password: HOST_PASSWORD.to_owned(),
            // Where players may be is not what is simulated here.
            jumps_per_minute: 10_000,
            ..Config::default()
        };
        let count = 2 + one_of(&mut random, NAMES.len() - 1);
        Self {
            random,
            started: Instant::now(),
            step: 0,
            session: Session::with_config(config),
            network: Network {
                impairment,
                repeats: 0.05,
                flights: BinaryHeap::new(),
                sent: 0,
            },
            people: (0..)
                .zip(NAMES.iter().take(count))
                .filter_map(|(number, name)| Person::new(number, name))
                .collect(),
            coins: BTreeMap::new(),
            expected: Vec::new(),
        }
    }

    fn now(&self) -> Instant {
        self.started + TICK_INTERVAL * self.step
    }

    fn is_playing(&self) -> bool {
        self.step < PLAY_STEPS
    }

    fn run(mut self) -> Result<(), String> {
        while self.step < PLAY_STEPS + SETTLE_STEPS {
            self.step += 1;
            if !self.is_playing() {
                self.network.impairment = Impairment::default();
                self.network.repeats = 0.0;
            }
            self.turn()
                .map_err(|why| format!("step {}: {why}", self.step))?;
        }
        self.check_agreement()
            .map_err(|why| format!("in the end: {why}"))
    }

    /// One tick of the server and one send slot of every bridge.
    fn turn(&mut self) -> Result<(), String> {
        for index in 0..self.people.len() {
            if self.is_playing() {
                self.live(index);
            }
            self.join_if_due(index);
            self.send(index);
        }
        let now = self.now();
        while let Some(flight) = self.network.arrived(now) {
            self.deliver(&flight)?;
        }
        let sent = self.session.tick(now);
        one_owner_an_object(&sent)?;
        for (bridge, packet) in sent {
            let to = (Way::ToBridge, bridge);
            self.network.post(&mut self.random, now, to, &packet);
        }
        self.check_who_is_who()?;
        self.check_expected()
    }

    /// What the player at `index` does in a step: mostly nothing.
    fn live(&mut self, index: usize) {
        let (step, now) = (self.step, self.now());
        let random = &mut self.random;
        let Some(person) = self.people.get_mut(index) else {
            return;
        };
        let stays = person.stays();
        let Some(link) = &mut person.link else {
            return;
        };
        let address = link.address;
        let here_for = step - person.place_since.max(link.since);
        if here_for > SURELY_HEARD && chance(random, 0.02) {
            let (level, area) = person.place;
            if let Some(name) = coin_name(self.coins.len()) {
                link.coins.push(|id| Coin {
                    level,
                    area,
                    name,
                    value: 1,
                    id,
                });
                person.gone.insert(name);
                let coin = Collected {
                    by: person.number,
                    step,
                    place: person.place,
                    carried: 0,
                    taken: false,
                };
                self.coins.insert(name, coin);
            }
        }
        if step - person.place_since > LEAST_STAY && chance(random, 0.005) {
            let places = if stays { KEPT_PLACES } else { PLACES.len() };
            if let Some(&place) = PLACES.get(one_of(random, places))
                && place != person.place
            {
                person.goes_to(place, step);
            }
        }
        if !stays && chance(random, 0.004) {
            let (bye, comes_back) = match between(random, 0, 5) {
                // Their connection breaks, and their bridge joins again; its word that it
                // will be back may be the first thing the server hears of it.
                0 | 1 => (None, true),
                2 => (Some(Packet::Bye { returning: true }), true),
                // They leave, and think better of it.
                3 => (Some(Packet::Bye { returning: false }), false),
                // Their bridge is closed by force, and started anew.
                _ => (None, false),
            };
            if let Some(bye) = bye {
                let to = (Way::ToServer, address);
                self.network.post(random, now, to, &bye);
            }
            person.loses_link(step + between(random, 10, 250), comes_back);
        }
    }

    /// Has the player at `index` join, if they have no connection and it is time to.
    fn join_if_due(&mut self, index: usize) {
        let (step, now, is_playing) = (self.step, self.now(), self.is_playing());
        let Some(person) = self.people.get_mut(index) else {
            return;
        };
        if person.link.is_some() || (is_playing && step < person.joins_at) {
            return;
        }
        person.connections += 1;
        let address = person.address();
        // As the gate passes it on, once the handshake checks out.
        let hello = Packet::Hello {
            cookie: 0,
            game: 1,
            handshake: Vec::new(),
        };
        let answer = self.session.receive(address, hello, now);
        // An answer lost leaves the server with a player nobody plays.
        let is_lost = is_playing && chance(&mut self.random, self.network.impairment.loss);
        let Some(Packet::Welcome { player, token, .. }) = answer.filter(|_| !is_lost) else {
            person.joins_at = step + 30;
            return;
        };
        let mut coins = Outbox::default();
        for coin in std::mem::take(&mut person.carried) {
            if let Some(collected) = self.coins.get_mut(&coin.name) {
                collected.carried += 1;
            }
            coins.push(|id| Coin { id, ..coin });
        }
        person.level_since = person.level_since.max(step);
        person.link = Some(Link {
            address,
            player,
            token,
            returning: person.shows.take(),
            listed: false,
            since: step,
            sequence: 0,
            coins,
            coins_taken: Inbox::default(),
            owned: Latest::default(),
            roster: Latest::default(),
            world: None,
        });
    }

    /// Sends what the bridge of the player at `index` does in a send slot.
    fn send(&mut self, index: usize) {
        let (step, now) = (self.step, self.now());
        let Some(person) = self.people.get_mut(index) else {
            return;
        };
        let world = person.world();
        let password = if person.knows_password() {
            HOST_PASSWORD
        } else {
            ""
        };
        let Some(link) = &mut person.link else {
            return;
        };
        link.sequence += 1;
        let mut packets = Vec::new();
        if !link.listed {
            packets.push(Packet::Introduce {
                name: Some(person.name.clone()),
                outfit: None,
                host_password: password.to_owned(),
                returning: link.returning,
            });
        }
        if link.world.is_none() && step.is_multiple_of(30) {
            packets.push(Packet::OfferWorld(world));
        }
        if !link.coins.is_empty() {
            packets.push(Packet::Coins(link.coins.batch(MAX_COINS_PER_PACKET)));
        }
        if let Some(ack) = link.coins_taken.ack(Stream::Coins) {
            packets.push(Packet::Acks(vec![ack]));
        }
        if let Some((place, owned)) = &link.owned.word
            && *place == person.place
        {
            // The game reports the objects it runs in turn.
            let owned: Vec<u16> = owned.ids().collect();
            let turn = usize::try_from(step).unwrap_or_default() * MAX_OBJECTS_PER_PACKET;
            let from = owned.iter().cycle().skip(turn % owned.len().max(1));
            let states = from.take(owned.len().min(MAX_OBJECTS_PER_PACKET));
            packets.push(Packet::Objects {
                level: place.0,
                area: place.1,
                sequence: link.sequence,
                gone: ObjectSet::default(),
                gone_children: Vec::new(),
                states: states.map(|&id| object_state(id)).collect(),
            });
        }
        let to = (Way::ToServer, link.address);
        packets.insert(0, person.state(step));
        for packet in packets {
            self.network.post(&mut self.random, now, to, &packet);
        }
    }

    fn deliver(&mut self, flight: &Flight) -> Result<(), String> {
        let packet = Packet::decode(&flight.data).map_err(|error| error.to_string())?;
        let now = self.now();
        if flight.way == Way::ToServer {
            if let Some(answer) = self.session.receive(flight.bridge, packet, now) {
                let to = (Way::ToBridge, flight.bridge);
                self.network.post(&mut self.random, now, to, &answer);
            }
            return Ok(());
        }
        let is_theirs = |person: &Person| {
            let link = person.link.as_ref();
            link.is_some_and(|link| link.address == flight.bridge)
        };
        // A connection given up hears nothing more.
        if let Some(index) = self.people.iter().position(is_theirs) {
            self.hear(index, flight.order, packet);
        }
        Ok(())
    }

    /// Takes what the bridge of the player at `index` was sent, as `Connection::take` does.
    fn hear(&mut self, index: usize, order: u64, packet: Packet) {
        let Some(person) = self.people.get_mut(index) else {
            return;
        };
        let Some(link) = &mut person.link else {
            return;
        };
        match packet {
            Packet::CoinsCollected(coins) => {
                for coin in coins {
                    if !link.coins_taken.take(coin.id) {
                        continue;
                    }
                    if coin.value > 0 {
                        *person.counted.entry(coin.name).or_default() += 1;
                    }
                    if (coin.level, coin.area) == person.place {
                        person.gone.insert(coin.name);
                    }
                }
            }
            Packet::Acks(acks) => {
                let waiting = |link: &Link| -> Vec<u16> {
                    link.coins.waiting().map(|coin| coin.name).collect()
                };
                let before = waiting(link);
                for ack in acks.iter().filter(|ack| ack.stream == Stream::Coins) {
                    link.coins.acknowledge(ack.id);
                }
                let after = waiting(link);
                for name in before.iter().filter(|name| !after.contains(name)) {
                    self.was_taken(index, *name);
                }
            }
            Packet::ObjectUpdates {
                level, area, owned, ..
            } => link.owned.take(order, ((level, area), owned)),
            Packet::Roster(roster) => {
                link.listed |= roster.iter().any(|entry| entry.player == link.player);
                link.roster.take(order, roster);
            }
            Packet::World(world) => link.world = Some(world),
            _ => {}
        }
    }

    /// The server said it has the coin `name` of the player at `index`. If they were in its
    /// level all the while, it counts for everyone who was too.
    fn was_taken(&mut self, index: usize, name: u16) {
        let (Some(collector), Some(coin)) = (self.people.get(index), self.coins.get_mut(&name))
        else {
            return;
        };
        // One who warped away as they collected it may have had it refused: the server takes a
        // coin only from a player it has in its level.
        if coin.carried > 0 || collector.level_since >= coin.step {
            return;
        }
        coin.taken = true;
        for (index, person) in self.people.iter().enumerate() {
            let were_there = person.link.is_some()
                && person.place.0 == coin.place.0
                && person.level_since + SURELY_HEARD <= coin.step;
            if person.number != coin.by && were_there {
                self.expected.push(Expected {
                    coin: name,
                    person: index,
                    connections: person.connections,
                    by: self.step + SURELY_DELIVERED,
                });
            }
        }
    }

    /// Nobody shares a name, there is one host at most, and whoever came back is who they were.
    fn check_who_is_who(&mut self) -> Result<(), String> {
        let listing = self.session.listing(self.now());
        let names: BTreeSet<String> = listing
            .iter()
            .map(|listed| listed.name.to_lowercase())
            .collect();
        let hosts = listing.iter().filter(|listed| listed.role == Role::Host);
        if names.len() != listing.len() || hosts.count() > 1 {
            return Err(format!("two hosts, or two of one name: {listing:?}"));
        }
        for person in &mut self.people {
            let Some(link) = &person.link else {
                continue;
            };
            let listed = listing.iter().find(|one| one.address == link.address);
            // Called by their number until the server has heard who they are.
            let Some(listed) = listed.filter(|one| !one.name.starts_with("Player ")) else {
                continue;
            };
            let known_as = person.known_as.get_or_insert_with(|| listed.name.clone());
            if *known_as != listed.name {
                return Err(format!("{known_as} came back as {}", listed.name));
            }
            if person.was_host && listed.role != Role::Host {
                return Err(format!("{known_as}, the host, came back as none"));
            }
            person.was_host = listed.role == Role::Host;
        }
        Ok(())
    }

    /// Every coin expected by now counted, and once.
    fn check_expected(&mut self) -> Result<(), String> {
        let step = self.step;
        let (due, later) = std::mem::take(&mut self.expected)
            .into_iter()
            .partition(|expected| expected.by <= step);
        self.expected = later;
        let due: Vec<Expected> = due;
        for expected in due {
            let Some(person) = self.people.get(expected.person) else {
                continue;
            };
            let is_connected = person.link.is_some() && person.connections == expected.connections;
            let counted = person.counted.get(&expected.coin).copied().unwrap_or(0);
            if is_connected && counted != 1 {
                let (name, coin) = (person.name.as_str(), expected.coin);
                return Err(format!("coin {coin:#x} counted {counted} times for {name}"));
            }
        }
        Ok(())
    }

    /// Once the network has been perfect for a while, everyone is there and agrees.
    fn check_agreement(&self) -> Result<(), String> {
        let mut runs: BTreeMap<Place, Vec<u16>> = BTreeMap::new();
        let mut worlds = BTreeSet::new();
        let roster = self.session.roster();
        for person in &self.people {
            let who = person.name.as_str();
            let link = (person.link.as_ref()).ok_or_else(|| format!("{who} is not there"))?;
            if person.known_as.is_none() {
                return Err(format!("{who} never got a name"));
            }
            if link.roster.word.as_ref() != Some(&roster) {
                return Err(format!("{who} has another list of players"));
            }
            worlds.insert(link.world.clone());
            let (place, owned) = (link.owned.word.as_ref())
                .ok_or_else(|| format!("{who} was told nothing of objects"))?;
            if *place != person.place {
                return Err(format!("{who} was last told of the objects of {place:?}"));
            }
            runs.entry(*place).or_default().extend(owned.ids());
            self.check_coins(person)?;
        }
        for (place, mut run) in runs {
            run.sort_unstable();
            if !run.iter().copied().eq(1..=MAX_OBJECT_ID) {
                return Err(format!(
                    "not every object of {place:?} has one owner: {run:?}"
                ));
            }
        }
        // The first player's own is none a game can use, so theirs is another's.
        let is_usable = |world: &Option<Box<WorldInputs>>| {
            (world.as_ref()).is_some_and(|world| is_usable_world(world))
        };
        if worlds.len() != 1 || !worlds.iter().all(is_usable) {
            return Err(format!("{} worlds, or none to use", worlds.len()));
        }
        let has_host = roster.iter().any(|entry| entry.role == Role::Host);
        let is_password_known = self.people.iter().any(Person::knows_password);
        let is_seat_held =
            (self.people.iter()).any(|person| self.session.has_seat_at(person.address().ip()));
        if is_password_known && !has_host && !is_seat_held {
            return Err("nobody is the host, and nobody may come back to it".to_owned());
        }
        Ok(())
    }

    /// No coin counted too often for `person`, and none is left in their game that is gone.
    fn check_coins(&self, person: &Person) -> Result<(), String> {
        let who = person.name.as_str();
        for (name, coin) in &self.coins {
            let counted = person.counted.get(name).copied().unwrap_or(0);
            let most = coin.carried + u32::from(coin.by != person.number);
            if counted > most {
                return Err(format!("coin {name:#x} counted {counted} times for {who}"));
            }
            let is_kept = coin.place.0 == PLACES[0].0;
            if is_kept && coin.taken && coin.place == person.place && !person.gone.contains(name) {
                return Err(format!("coin {name:#x} is still there for {who}"));
            }
        }
        Ok(())
    }
}

/// Among what a tick sends, no object of an area is said to be two players' to run.
fn one_owner_an_object(sent: &[(SocketAddr, Packet)]) -> Result<(), String> {
    let mut owners = BTreeMap::new();
    for (to, packet) in sent {
        if let Packet::ObjectUpdates {
            level, area, owned, ..
        } = packet
        {
            for id in owned.ids() {
                let other = owners.insert((*level, *area, id), *to);
                if other.is_some_and(|other| other != *to) {
                    return Err(format!("object {id} of {:?} has two owners", (level, area)));
                }
            }
        }
    }
    Ok(())
}

fn setting(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.parse().ok()
}

#[test]
fn sessions_keep_their_word_whatever_the_network_does() {
    let first = setting("B3313_SIM_SEED");
    let usual = if first.is_some() { 1 } else { SESSIONS };
    let first = first.unwrap_or(0);
    let seeds = first..first + setting("B3313_SIM_SESSIONS").unwrap_or(usual);
    // A session takes a second or two without the compiler's optimizations, so each processor
    // takes the next in turn: which one runs a session changes nothing in it.
    let left = Mutex::new(seeds);
    let failures = Mutex::new(BTreeMap::new());
    let next = || left.lock().ok()?.next();
    thread::scope(|scope| {
        for _ in 0..thread::available_parallelism().map_or(1, NonZeroUsize::get) {
            scope.spawn(|| {
                while let Some(seed) = next() {
                    if let Err(why) = World::new(seed).run()
                        && let Ok(mut failures) = failures.lock()
                    {
                        failures.insert(seed, why);
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap_or_default();
    let told: Vec<String> = (failures.iter())
        .map(|(seed, why)| format!("B3313_SIM_SEED={seed}: {why}"))
        .collect();
    assert!(told.is_empty(), "{}", told.join("\n"));
}
