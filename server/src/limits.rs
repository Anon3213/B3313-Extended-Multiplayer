//! Rate limits, so a flood costs the server little and cannot crowd out players.
//!
//! A player's packets spend a token bucket of the player's own, and only packets that prove they
//! are the player's do. An address that has returned the cookie it was given, and so is known to
//! receive there, gets a smaller bucket of its own for its Hellos. Everything else, whatever
//! address it claims, spends one bucket all such senders share: nothing is kept per address for
//! it, so packets from forged addresses cannot fill a table and keep newcomers out. Join attempts
//! share one more.
//!
//! Each table of addresses is bounded: when it is full, packets from addresses not in it are
//! dropped until idle entries expire. One IP address may have only a small part of a table, so
//! that one machine sending from a thousand ports cannot fill it and keep every newcomer out.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::time::{Duration, Instant};

/// Addresses tracked at once. Sixteen players need sixteen; the rest is room for strangers.
const MAX_TRACKED: usize = 1024;
/// And at once from one IP address: a full session behind one router, each player's bridge
/// having joined again from a new port, with the old ports not yet forgotten.
const MAX_TRACKED_PER_IP: usize = 48;
/// An address unheard for this long is forgotten.
const IDLE_EXPIRY: Duration = Duration::from_secs(10);

/// An allowance that is spent and comes back with time: `rate` a second on average, and up to
/// `burst` at once. Every limit the server keeps on what a player or an address may do is one.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bucket {
    tokens: f64,
    last: Instant,
}

impl Bucket {
    pub(crate) const fn full(burst: f64, now: Instant) -> Self {
        Self {
            tokens: burst,
            last: now,
        }
    }

    /// Takes `cost` from the allowance, if it has that much.
    pub(crate) fn take(&mut self, cost: f64, rate: f64, burst: f64, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * rate).min(burst);
        self.last = now;
        if self.tokens < cost {
            return false;
        }
        self.tokens -= cost;
        true
    }

    /// Takes as many of `most` whole ones as the allowance has, and says how many.
    pub(crate) fn take_up_to(&mut self, most: u32, rate: f64, burst: f64, now: Instant) -> u32 {
        let mut taken = 0;
        while taken < most && self.take(1.0, rate, burst, now) {
            taken += 1;
        }
        taken
    }

    /// When the allowance was last asked for.
    const fn last(&self) -> Instant {
        self.last
    }
}

/// One kind of event about one player is logged at most this often, so a cheat cannot flood
/// the console, whose every line is written between two ticks.
pub(crate) const LOG_INTERVAL: Duration = Duration::from_secs(2);

/// Lets one kind of event about one player into the log once every `LOG_INTERVAL`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct LogLimit(Option<Instant>);

impl LogLimit {
    /// Whether the event may be logged now, which counts as logging it.
    pub(crate) fn allow(&mut self, now: Instant) -> bool {
        let due = self
            .0
            .is_none_or(|last| now.saturating_duration_since(last) >= LOG_INTERVAL);
        if due {
            self.0 = Some(now);
        }
        due
    }
}

/// The Hellos a second from an address that returned its cookie: a join's few, sent again a few
/// times over. Kept apart from a player's allowance, which only packets sealed under the
/// player's own channel spend: an address is easy to forge, and a flood sent under a player's
/// would otherwise use up what the player may send, and so cut them off.
const COOKIE_HELLOS_PER_SECOND: u32 = 20;

/// The packets a second that every sender that has proved nothing may send together, half of
/// them at once: Hellos without a valid cookie, and packets of another protocol version. Each
/// is answered with one no larger than itself, so this also caps what a forger can have the
/// server send to the address it forges. Sixteen bridges that join at once send one each, and
/// four a second until answered.
///
/// Far more than joiners need, on purpose: answering one costs a hash and keeps nothing, and
/// what is shared can be used up by one sender, with no forging at all. A flood above this has
/// joiners' first Hellos dropped at random with its own; at ten times this, a bridge that asks
/// four times a second for ten seconds is still answered all but surely.
pub(crate) const STRANGERS_PER_SECOND: u32 = 4000;

/// The one who holds address `ip`, as far as an address tells: the address itself, or for
/// IPv6 its network of 64 bits, all of which one machine is commonly given and can send from.
/// Counted by the single address, one such machine would be as many senders as it liked.
#[must_use]
pub fn holder_of(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(address) => {
            let [a, b, c, d, ..] = address.segments();
            IpAddr::V6(Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
        }
        v4 @ IpAddr::V4(_) => v4,
    }
}

/// The allowances of one kind of sender, each address with a bucket of its own.
#[derive(Debug)]
struct Allowances {
    rate: f64,
    burst: f64,
    addresses: HashMap<SocketAddr, Bucket>,
    /// How many of `addresses` each holder of addresses has (`holder_of`).
    per_ip: HashMap<IpAddr, usize>,
}

#[derive(Debug)]
pub struct Limits {
    /// For packets that proved they are a player's.
    players: Allowances,
    /// For Hellos from addresses that returned their cookie.
    cookie_hellos: Allowances,
    /// For everything else, whatever address it claims to come from.
    strangers: Bucket,
    join_rate: f64,
    joins: Bucket,
}

impl Limits {
    /// Allows `per_address` packets a second from each player, in bursts of up to half a second's
    /// worth, and `joins` join attempts a second from new addresses together.
    #[must_use]
    pub fn new(per_address: u32, joins: u32, now: Instant) -> Self {
        let join_rate = f64::from(joins);
        Self {
            players: Allowances::new(per_address),
            cookie_hellos: Allowances::new(COOKIE_HELLOS_PER_SECOND),
            strangers: Bucket::full(strangers_burst(), now),
            join_rate,
            joins: Bucket::full(join_rate, now),
        }
    }

    /// Reports whether a datagram of one message that proved it is the player's at `from` may be
    /// handled.
    #[cfg(test)]
    pub fn allow_packet(&mut self, from: SocketAddr, now: Instant) -> bool {
        self.allow_packets(from, 1, now)
    }

    /// Reports whether a datagram that proved it is the player's at `from`, holding `count`
    /// messages, may be handled: each costs a packet, as each was a datagram of its own before
    /// bundles, so a bundle stuffed with messages costs what so many datagrams would.
    pub fn allow_packets(&mut self, from: SocketAddr, count: u32, now: Instant) -> bool {
        self.players
            .allow(from, f64::from(count), now)
            .unwrap_or(false)
    }

    /// Reports whether a Hello from `from`, which returned the cookie given to that address, may
    /// be handled. With no room left for a bucket of its own, it draws on what strangers share
    /// instead of being dropped: addresses that do receive, a few dozen of them, could
    /// otherwise keep the table full and every newcomer out. The address is known to be the
    /// sender's by then, and the handshake's cost is behind the join allowance all the same.
    pub fn allow_cookie_hello(&mut self, from: SocketAddr, now: Instant) -> bool {
        match self.cookie_hellos.allow(from, 1.0, now) {
            Some(allowed) => allowed,
            None => self.allow_stranger(now),
        }
    }

    /// Reports whether a packet that proved nothing, from wherever it says, may be handled.
    pub fn allow_stranger(&mut self, now: Instant) -> bool {
        let rate = f64::from(STRANGERS_PER_SECOND);
        self.strangers.take(1.0, rate, strangers_burst(), now)
    }

    /// Reports whether a join attempt from a new address may be handled.
    pub fn allow_join(&mut self, now: Instant) -> bool {
        self.joins.take(1.0, self.join_rate, self.join_rate, now)
    }

    /// Forgets addresses unheard for a while.
    pub fn forget_idle(&mut self, now: Instant) {
        self.players.forget_idle(now);
        self.cookie_hellos.forget_idle(now);
    }
}

/// How many packets that proved nothing are taken at once: half a second's worth.
pub(crate) fn strangers_burst() -> f64 {
    f64::from(STRANGERS_PER_SECOND) / 2.0
}

impl Allowances {
    /// `per_second` packets a second from each address, in bursts of up to half a second's
    /// worth.
    fn new(per_second: u32) -> Self {
        let rate = f64::from(per_second);
        Self {
            rate,
            burst: rate / 2.0,
            addresses: HashMap::new(),
            per_ip: HashMap::new(),
        }
    }

    /// Reports whether what costs `cost` from `from` may be handled, or None if there is no room
    /// left to keep a bucket for that address, in the table or in its holder's share of it.
    fn allow(&mut self, from: SocketAddr, cost: f64, now: Instant) -> Option<bool> {
        if !self.addresses.contains_key(&from) {
            // Not swept here, where a flood from made-up addresses would have every one of
            // its packets look through the whole table: the server forgets the idle ones at
            // each tick.
            let holder = holder_of(from.ip());
            let of_ip = self.per_ip.get(&holder).copied().unwrap_or(0);
            if self.addresses.len() >= MAX_TRACKED || of_ip >= MAX_TRACKED_PER_IP {
                return None;
            }
            self.addresses.insert(from, Bucket::full(self.burst, now));
            self.per_ip.insert(holder, of_ip + 1);
        }
        let (rate, burst) = (self.rate, self.burst);
        self.addresses
            .get_mut(&from)
            .map(|bucket| bucket.take(cost, rate, burst, now))
    }

    /// Forgets addresses unheard for a while.
    fn forget_idle(&mut self, now: Instant) {
        let per_ip = &mut self.per_ip;
        self.addresses.retain(|address, bucket| {
            let kept = now.saturating_duration_since(bucket.last()) < IDLE_EXPIRY;
            if !kept && let Some(of_ip) = per_ip.get_mut(&holder_of(address.ip())) {
                *of_ip = of_ip.saturating_sub(1);
            }
            kept
        });
        per_ip.retain(|_, of_ip| *of_ip > 0);
    }
}

#[cfg(test)]
mod tests {
    use super::{IDLE_EXPIRY, Limits, MAX_TRACKED, MAX_TRACKED_PER_IP, STRANGERS_PER_SECOND};
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
    use std::time::{Duration, Instant};

    /// The `number`th of many machines, each sending from one port.
    fn machine(number: usize) -> SocketAddr {
        let [high, low] = u16::try_from(number).unwrap_or(u16::MAX).to_be_bytes();
        SocketAddr::from((Ipv4Addr::new(10, 0, high, low), 1000))
    }

    fn address(port: u16) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, port))
    }

    /// How many of `count` packets from one address at `at` are allowed.
    fn allowed_of(limits: &mut Limits, count: usize, at: Instant) -> usize {
        let from = address(1);
        (0..count).filter(|_| limits.allow_packet(from, at)).count()
    }

    #[test]
    fn a_burst_is_allowed_then_the_rate_holds() {
        let now = Instant::now();
        let mut limits = Limits::new(100, 10, now);
        // Half a second's worth at once.
        assert_eq!(allowed_of(&mut limits, 80, now), 50);

        let later = now + Duration::from_millis(100);
        assert_eq!(allowed_of(&mut limits, 80, later), 10);
        // Other addresses have buckets of their own.
        assert!(limits.allow_packet(address(2), later));
    }

    #[test]
    fn joins_share_one_limit() {
        let now = Instant::now();
        let mut limits = Limits::new(100, 5, now);
        assert_eq!((0..20).filter(|_| limits.allow_join(now)).count(), 5);
        assert!(limits.allow_join(now + Duration::from_millis(200)));
    }

    #[test]
    fn packets_that_proved_nothing_share_one_allowance() {
        let now = Instant::now();
        let mut limits = Limits::new(100, 5, now);
        let burst = STRANGERS_PER_SECOND / 2;
        let taken = |limits: &mut Limits, at: Instant| {
            (0..STRANGERS_PER_SECOND * 2)
                .filter(|_| limits.allow_stranger(at))
                .count()
        };
        assert_eq!(taken(&mut limits, now), usize::try_from(burst).unwrap_or(0));
        let tenth = now + Duration::from_millis(100);
        let refilled = STRANGERS_PER_SECOND / 10;
        assert_eq!(
            taken(&mut limits, tenth),
            usize::try_from(refilled).unwrap_or(0)
        );
    }

    #[test]
    fn the_address_table_is_bounded_and_idle_addresses_make_room() {
        let now = Instant::now();
        let mut limits = Limits::new(100, 5, now);
        for number in 0..MAX_TRACKED {
            assert!(limits.allow_packet(machine(number), now));
        }
        let full = !limits.allow_packet(address(1), now);
        assert!(full, "the table should be full");
        // As the server does at each tick.
        limits.forget_idle(now + IDLE_EXPIRY);
        assert!(limits.allow_packet(address(1), now + IDLE_EXPIRY));
    }

    #[test]
    fn one_machine_cannot_fill_the_table_and_its_idle_ports_make_room_for_its_next() {
        let now = Instant::now();
        let mut limits = Limits::new(100, 5, now);
        let allowed = (1000..3000).filter(|&port| limits.allow_packet(address(port), now));
        assert_eq!(allowed.count(), MAX_TRACKED_PER_IP);
        // A newcomer elsewhere is heard all the same.
        assert!(limits.allow_packet(machine(1), now));

        limits.forget_idle(now + IDLE_EXPIRY);
        assert!(limits.allow_packet(address(1), now + IDLE_EXPIRY));
    }

    /// Addresses that do receive, and so have their cookies, can fill the table of them: a
    /// newcomer's Hello with its cookie must still be heard.
    #[test]
    fn a_full_table_of_cookie_hellos_does_not_keep_a_newcomer_out() {
        let now = Instant::now();
        let mut limits = Limits::new(100, 5, now);
        for number in 0..MAX_TRACKED {
            assert!(limits.allow_cookie_hello(machine(number), now));
        }
        assert!(limits.allow_cookie_hello(address(1), now));
        // From what strangers share, which a flood can use up: then, and only then, dropped.
        while limits.allow_stranger(now) {}
        assert!(!limits.allow_cookie_hello(address(2), now));
    }

    /// One machine is commonly given a whole IPv6 network of 64 bits to send from.
    #[test]
    fn the_addresses_of_one_ipv6_network_count_as_one_machines() {
        let now = Instant::now();
        let mut limits = Limits::new(100, 5, now);
        let in_network = |network: u16, host: u16| {
            let ip = Ipv6Addr::new(0x2001, 0xdb8, 0, network, 0, 0, 0, host);
            SocketAddr::from((ip, 1000))
        };
        let allowed = (0..2000).filter(|&host| limits.allow_packet(in_network(1, host), now));
        assert_eq!(allowed.count(), MAX_TRACKED_PER_IP);
        assert!(
            limits.allow_packet(in_network(2, 1), now),
            "another network"
        );
    }
}
