//! The server's front door: rate limits, cookies, the encrypted handshake, and sealing.
//!
//! Everything from the network passes through here before the session sees it. A stranger must
//! return a cookie for its address before anything is kept for it, then prove it holds the session
//! password in the handshake. After that, only packets sealed under its channel reach the session,
//! so a forged source address or a tampered packet gets nowhere.

use crate::Session;
use crate::config::Config;
use crate::limits::{Bucket, Limits, holder_of};
use crate::offered::Offered;
use b3313_protocol::secure::{
    Binding, Channel, Key, MacKey, Responder, Salt, SecureError, ServerKey, derive_key,
    random_bytes,
};
use b3313_protocol::{
    Claim, DecodeError, Features, Opening, Packet, RejectReason, Standing, Terms, seal_all,
    unbundle,
};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

/// How long a cookie stays valid: this, and up to this again.
const COOKIE_PERIOD: Duration = Duration::from_secs(30);
/// Wrong passwords from one IP address before it is refused for `LOCKOUT`. Each guess already costs
/// the guesser an Argon2 derivation; this caps how many a second the server will answer.
const MAX_FAILURES: u32 = 5;
const LOCKOUT: Duration = Duration::from_secs(60);
/// IP addresses with recent failures remembered at once; more are forgotten oldest first.
const MAX_FAILURE_ENTRIES: usize = 1024;

/// What the gate lets packets through to: a session, or a server's sessions for each game.
pub trait Door {
    /// Handles one packet the gate opened and let through, and returns the reply, if any. A
    /// `Hello` admits its sender, by the game it names.
    fn receive(&mut self, from: SocketAddr, packet: Packet, now: Instant) -> Option<Packet>;

    /// Counts a datagram received from `from`, as it came over the wire.
    fn record_received(&mut self, from: SocketAddr, bytes: usize);

    /// Whether the player at `address` is in.
    fn is_player(&self, address: SocketAddr) -> bool;

    /// What the session of `game` asks of whoever joins it, of the save their game plays.
    fn terms(&mut self, game: u8) -> Terms;

    /// Takes note that someone at `from`, playing `game`, was not let in for the save their
    /// game plays.
    fn turned_away(&mut self, from: SocketAddr, game: u8);

    /// Takes note of what the player just let in at `from` said in the handshake that their
    /// program can do, which they are sent messages of.
    fn announced(&mut self, from: SocketAddr, features: Features);
}

/// A session by itself keeps no save of its own, and asks nothing: its players play theirs.
impl Door for Session {
    fn terms(&mut self, _: u8) -> Terms {
        Terms::default()
    }

    fn turned_away(&mut self, _: SocketAddr, _: u8) {}

    fn announced(&mut self, from: SocketAddr, features: Features) {
        Self::announced(self, from, features);
    }

    fn receive(&mut self, from: SocketAddr, packet: Packet, now: Instant) -> Option<Packet> {
        Self::receive(self, from, packet, now)
    }

    fn record_received(&mut self, from: SocketAddr, bytes: usize) {
        Self::record_received(self, from, bytes);
    }

    fn is_player(&self, address: SocketAddr) -> bool {
        Self::is_player(self, address)
    }
}

/// A joined player's channel, and the handshake reply, kept to resend if it was lost.
#[derive(Debug)]
struct Peer {
    channel: Channel,
    accept: Vec<u8>,
}

/// A player's program that asked the terms while mods are offered: the channel of that asking,
/// kept for it to ask for them over (`offers`), the handshake of the Hello it answered and the
/// reply, and when it was last heard.
#[derive(Debug)]
struct Fetcher {
    channel: Channel,
    hello: Vec<u8>,
    accept: Vec<u8>,
    last_heard: Instant,
}

/// The most programs kept fetching mods at once; one more lets go of the one heard longest ago.
const FETCHERS_MOST: usize = 8;
/// A fetcher unheard this long is let go: its program asks again if it wants more.
const FETCHER_IDLE: Duration = Duration::from_secs(60);
/// The bytes of mods sent a second to every fetcher together, and at once: a joiner's download
/// never crowds out the players' states.
const OFFER_BYTES_PER_SECOND: f64 = 2_097_152.0;
const OFFER_BYTES_BURST: f64 = 262_144.0;

#[derive(Clone, Copy, Debug)]
struct Failures {
    count: u32,
    last: Instant,
}

#[derive(Debug)]
pub struct Gate {
    limits: Limits,
    /// A key from the system's random numbers, new for every server run, that cookies are
    /// made with: a keyed cryptographic hash, so that no number of cookies seen tells another.
    cookie_key: MacKey,
    cookie_start: Instant,
    salt: Salt,
    key: Key,
    /// This server's own key, which every handshake proves it holds.
    identity: ServerKey,
    peers: HashMap<SocketAddr, Peer>,
    failures: HashMap<IpAddr, Failures>,
    rate_limited: u64,
    /// Banned IP addresses, as they were banned, which get no answer at all; an IPv6 one with
    /// its network (`is_banned`).
    bans: HashSet<IpAddr>,
    /// The mods offered to players who lack them, and the programs fetching them.
    offered: Offered,
    fetchers: HashMap<SocketAddr, Fetcher>,
    offer_bytes: Bucket,
}

impl Gate {
    /// Sets up the gate, deriving the handshake key from the config's password. A config with
    /// no server key gets one that lasts as long as the gate.
    ///
    /// # Errors
    /// Fails only if Argon2 rejects its own parameters, or the system gives no random numbers
    /// for a key or the salt.
    pub fn new(config: &Config, now: Instant) -> Result<Self, SecureError> {
        // Fresh on every run, so a handshake key derived for one is good for no other.
        let salt: Salt = random_bytes()?;
        let identity = match &config.key {
            Some(key) => key.clone(),
            None => ServerKey::generate()?,
        };
        Ok(Self {
            identity,
            limits: Limits::new(config.packets_per_second, config.joins_per_second, now),
            cookie_key: MacKey::generate()?,
            cookie_start: now,
            salt,
            key: derive_key(&config.password, &salt)?,
            peers: HashMap::new(),
            failures: HashMap::new(),
            rate_limited: 0,
            bans: config.bans.iter().map(IpAddr::to_canonical).collect(),
            offered: Offered::default(),
            fetchers: HashMap::new(),
            offer_bytes: Bucket::full(OFFER_BYTES_BURST, now),
        })
    }

    /// Offers `offered` to players who lack them, from now on.
    pub fn offer(&mut self, offered: Offered) {
        self.offered = offered;
    }

    /// Handles one datagram from `from`, and returns the datagrams to send back, if any.
    pub fn receive(
        &mut self,
        session: &mut impl Door,
        from: SocketAddr,
        data: &[u8],
        now: Instant,
    ) -> Vec<Vec<u8>> {
        match Packet::decode(data) {
            Ok(Packet::Sealed { nonce, sealed }) => {
                self.receive_sealed(session, from, (nonce, &sealed), data.len(), now)
            }
            Ok(Packet::Hello {
                cookie,
                game,
                handshake,
            }) => self
                .hello(session, from, cookie, game, &handshake, now)
                .into_iter()
                .collect(),
            Err(DecodeError::WrongVersion(_)) => {
                self.wrong_version(data.len(), now).into_iter().collect()
            }
            // Game packets must be sealed; the rest are the server's own, or noise or an attack,
            // which an answer would only help. Unanswered and kept nowhere, these cost no more
            // than reading them, so they spend no allowance.
            _ => Vec::new(),
        }
    }

    /// Handles a sealed datagram of `size` bytes from `from`: the messages of its bundle, in
    /// their order, and returns the replies, sealed.
    fn receive_sealed(
        &mut self,
        session: &mut impl Door,
        from: SocketAddr,
        (nonce, sealed): (u64, &[u8]),
        size: usize,
        now: Instant,
    ) -> Vec<Vec<u8>> {
        if self.fetchers.contains_key(&from) {
            return self.receive_fetching(from, (nonce, sealed), now);
        }
        // A datagram sealed under a player's channel proves it is theirs, and spends their
        // allowance, a packet's worth for each message it holds, as each was a datagram of its
        // own before bundles. Nothing else does, even one that claims a player's address: a
        // forged flood must not cut the player off.
        let Some(opened) = self
            .peers
            .get_mut(&from)
            .and_then(|peer| peer.channel.open(nonce, sealed))
        else {
            return Vec::new();
        };
        // Handshake packets travel only unsealed, and admission only through the gate, so a
        // bundle holding one is refused whole (`unbundle`).
        let messages = unbundle(&opened).unwrap_or_default();
        let count = u32::try_from(messages.len()).unwrap_or(u32::MAX).max(1);
        if !self.limits.allow_packets(from, count, now) {
            self.rate_limited += 1;
            return Vec::new();
        }
        session.record_received(from, size);
        let replies: Vec<Packet> = messages
            .into_iter()
            .filter_map(|message| session.receive(from, message, now))
            .collect();
        self.seal_all(from, &replies)
    }

    /// Handles a sealed datagram from a program fetching mods: what it asks of them is answered
    /// here, and never reaches a session, which it is not in.
    fn receive_fetching(
        &mut self,
        from: SocketAddr,
        (nonce, sealed): (u64, &[u8]),
        now: Instant,
    ) -> Vec<Vec<u8>> {
        let Self {
            fetchers,
            offered,
            offer_bytes,
            limits,
            rate_limited,
            ..
        } = self;
        let Some(fetcher) = fetchers.get_mut(&from) else {
            return Vec::new();
        };
        let Some(opened) = fetcher.channel.open(nonce, sealed) else {
            return Vec::new();
        };
        fetcher.last_heard = now;
        let messages = unbundle(&opened).unwrap_or_default();
        let count = u32::try_from(messages.len()).unwrap_or(u32::MAX).max(1);
        if !limits.allow_packets(from, count, now) {
            *rate_limited += 1;
            return Vec::new();
        }
        let mut allow = |bytes: usize| {
            let cost = f64::from(u32::try_from(bytes).unwrap_or(u32::MAX));
            offer_bytes.take(cost, OFFER_BYTES_PER_SECOND, OFFER_BYTES_BURST, now)
        };
        let replies: Vec<Packet> = messages
            .iter()
            .filter_map(|message| match message {
                Packet::Offers(asked) => Some(offered.answer(asked, &mut allow)),
                _ => None,
            })
            .flatten()
            .collect();
        seal_all(&mut fetcher.channel, &replies).unwrap_or_default()
    }

    /// Keeps the channel of a program that asked the terms while mods are offered, to fetch
    /// them over: letting go of those unheard too long, and of the one heard longest ago if
    /// there are still too many.
    fn keep_fetcher(
        &mut self,
        from: SocketAddr,
        channel: Channel,
        (hello, accept): (Vec<u8>, Vec<u8>),
        now: Instant,
    ) {
        self.fetchers
            .retain(|_, fetcher| now.saturating_duration_since(fetcher.last_heard) < FETCHER_IDLE);
        if self.fetchers.len() >= FETCHERS_MOST {
            let oldest = self
                .fetchers
                .iter()
                .min_by_key(|(_, fetcher)| fetcher.last_heard)
                .map(|(address, _)| *address);
            if let Some(oldest) = oldest {
                self.fetchers.remove(&oldest);
            }
        }
        let fetcher = Fetcher {
            channel,
            hello,
            accept,
            last_heard: now,
        };
        self.fetchers.insert(from, fetcher);
    }

    /// Tells a sender of another protocol version so, within what strangers may send, and only
    /// if it sent at least as much as the answer: a stranger is never answered with more.
    fn wrong_version(&mut self, received: usize, now: Instant) -> Option<Vec<u8>> {
        let answer = Packet::Rejected(RejectReason::WrongVersion).encode();
        (answer.len() <= received && self.allow_stranger(now)).then_some(answer)
    }

    /// Takes a packet from what all senders that proved nothing may send together.
    fn allow_stranger(&mut self, now: Instant) -> bool {
        let allowed = self.limits.allow_stranger(now);
        if !allowed {
            self.rate_limited += 1;
        }
        allowed
    }

    /// Answers a `Hello` from `from`, which gave `cookie` and plays `game`.
    fn hello(
        &mut self,
        session: &mut impl Door,
        from: SocketAddr,
        cookie: u64,
        game: u8,
        handshake: &[u8],
        now: Instant,
    ) -> Option<Vec<u8>> {
        if self.is_banned(from.ip()) {
            return None;
        }
        // Nothing is kept for a stranger until it proves it receives at its address, not even
        // an allowance: a Challenge, no larger than the Hello, comes from what all share.
        if !self.is_valid_cookie(from, cookie, now) {
            if !self.allow_stranger(now) {
                return None;
            }
            let cookie = self.cookie(from, self.cookie_period(now));
            let salt = self.salt;
            return Some(Packet::Challenge { cookie, salt }.encode());
        }
        if !self.limits.allow_cookie_hello(from, now) {
            self.rate_limited += 1;
            return None;
        }
        // A repeat means the reply was lost. Only to a Hello with its cookie: the reply is
        // larger than a Hello, which may have been forged under the player's address.
        // A fetcher's reply goes again only to the asking it answered: anything else from its
        // address is a join, which a reply of terms would keep out.
        let other_hello = |fetcher: &Fetcher| fetcher.hello != handshake;
        if self.fetchers.get(&from).is_some_and(other_hello) {
            self.fetchers.remove(&from);
        }
        let kept = self.peers.get(&from).map(|peer| &peer.accept);
        let kept = kept.or_else(|| self.fetchers.get(&from).map(|fetcher| &fetcher.accept));
        if let Some(accept) = kept {
            let handshake = accept.clone();
            return Some(Packet::Accept { handshake }.encode());
        }
        // By who holds the address, which for IPv6 is a network: a guesser with one would
        // otherwise guess from a new address of it each time and never be locked out.
        let guesser = holder_of(from.ip());
        if self.is_locked_out(guesser, now) {
            // Told, as a player who mistyped would otherwise wait out their bridge's tries in
            // silence: costing no Argon2 derivation, from what strangers share, and no larger
            // than any Hello (`a_locked_out_joiner_is_told_no_more_than_it_sent`).
            let refusal = Packet::Rejected(RejectReason::WrongPassword).encode();
            return self.allow_stranger(now).then_some(refusal);
        }
        if !self.limits.allow_join(now) {
            self.rate_limited += 1;
            return None;
        }
        // Made for this cookie, which is this address's: a message seen on the way and sent
        // again from another address does not decrypt beside that address's own.
        let binding = Binding { cookie, game };
        let accepted = Responder::accept(&self.key, &self.identity, binding, handshake);
        let Ok((responder, said)) = accepted else {
            self.record_failure(guesser, now);
            return Some(Packet::Rejected(RejectReason::WrongPassword).encode());
        };
        // Whoever holds the address knows the password: their typos before are no guessing.
        self.failures.remove(&guesser);
        // What the session of their game asks of the save a game plays, and how they stand
        // with it by what they say of theirs.
        let Opening { features, claim } = Opening::decode(&said);
        let terms = Terms {
            mods: u8::try_from(self.offered.mods.len()).unwrap_or(u8::MAX),
            ..session.terms(game)
        };
        let admission = match claim.standing(terms) {
            // Not joining yet: told the terms, to start their game by them, and not let in.
            _ if claim == Claim::Ask => Packet::Terms(terms),
            Standing::Fits => {
                // The game goes on to the session, which admits only those playing the same
                // one, or to a server's sessions, which have one for each game. A Welcome
                // comes back, or why not: the session is full, or plays another game.
                let join = Packet::Hello {
                    cookie: 0,
                    game,
                    handshake: Vec::new(),
                };
                session.receive(from, join, now)?
            }
            Standing::OtherSave => {
                session.turned_away(from, game);
                Packet::Rejected(RejectReason::OtherSave)
            }
        };
        let (channel, accept) = responder.finish(&admission.encode()).ok()?;
        if matches!(admission, Packet::Welcome { .. }) {
            session.announced(from, features);
            let peer = Peer {
                channel,
                accept: accept.clone(),
            };
            self.peers.insert(from, peer);
            self.fetchers.remove(&from);
        } else if matches!(admission, Packet::Terms(told) if told.mods > 0) {
            let replied = (handshake.to_vec(), accept.clone());
            self.keep_fetcher(from, channel, replied, now);
        }
        Some(Packet::Accept { handshake: accept }.encode())
    }

    /// Seals `packet` for the player at `to`, or returns `None` if it has no channel.
    pub fn seal(&mut self, to: SocketAddr, packet: &Packet) -> Option<Vec<u8>> {
        self.seal_all(to, std::slice::from_ref(packet)).pop()
    }

    /// Seals `messages` for the player at `to`, bundled, into the datagrams to send them in, in
    /// their order; none if it has no channel.
    pub fn seal_all(&mut self, to: SocketAddr, messages: &[Packet]) -> Vec<Vec<u8>> {
        let Some(peer) = self.peers.get_mut(&to) else {
            return Vec::new();
        };
        seal_all(&mut peer.channel, messages).unwrap_or_default()
    }

    /// Drops the channel to `address` at once, as when its player is removed.
    pub fn forget(&mut self, address: SocketAddr) {
        self.peers.remove(&address);
    }

    /// Whether `ip` is banned: by a ban of who holds it (`holder_of`), so a ban of an IPv6
    /// address keeps out its whole network of 64 bits, any address of which one machine can
    /// send from. Without that, a banned player would join again from the next address.
    fn is_banned(&self, ip: IpAddr) -> bool {
        let holder = holder_of(ip);
        self.bans.iter().any(|banned| holder_of(*banned) == holder)
    }

    /// Refuses `ip` from now on, and drops the channels of everyone joined from it. A ban of
    /// another address of a network banned already changes nothing.
    ///
    /// Bans are kept in one form: a socket that hears both kinds of address gives an IPv4
    /// sender's as an IPv6 one, which a ban of the IPv4 address must still match.
    pub fn ban(&mut self, ip: IpAddr) {
        let ip = ip.to_canonical();
        if !self.is_banned(ip) {
            self.bans.insert(ip);
        }
        let holder = holder_of(ip);
        self.peers
            .retain(|address, _| holder_of(address.ip()) != holder);
        self.fetchers
            .retain(|address, _| holder_of(address.ip()) != holder);
    }

    /// Lets `ip` join again, returning whether it was banned: any address of a banned IPv6
    /// network lifts the ban of it.
    pub fn unban(&mut self, ip: IpAddr) -> bool {
        let holder = holder_of(ip);
        let before = self.bans.len();
        self.bans.retain(|banned| holder_of(*banned) != holder);
        self.bans.len() != before
    }

    /// The addresses banned, in order.
    pub fn bans(&self) -> Vec<IpAddr> {
        let mut bans: Vec<IpAddr> = self.bans.iter().copied().collect();
        bans.sort_unstable();
        bans
    }

    /// Drops the channels of players the session no longer has, and anything else gone stale.
    pub fn forget_departed(&mut self, session: &impl Door, now: Instant) {
        self.peers.retain(|address, _| session.is_player(*address));
        self.fetchers
            .retain(|_, fetcher| now.saturating_duration_since(fetcher.last_heard) < FETCHER_IDLE);
        self.limits.forget_idle(now);
        self.failures
            .retain(|_, failures| now.saturating_duration_since(failures.last) < LOCKOUT);
    }

    /// Packets dropped by the rate limits since the last call.
    pub fn take_rate_limited(&mut self) -> u64 {
        std::mem::take(&mut self.rate_limited)
    }

    /// The cookie for `address` in cookie period `period`: a keyed hash, so only this server can
    /// make one, and it needs nothing stored per address. Never 0, which means "no cookie".
    fn cookie(&mut self, address: SocketAddr, period: u64) -> u64 {
        // The address as the socket gave it, its family told apart, then the period.
        let (family, ip) = match address.ip() {
            IpAddr::V4(ip) => (4, ip.to_ipv6_mapped().octets()),
            IpAddr::V6(ip) => (6, ip.octets()),
        };
        let mut data = [0; 1 + 16 + 2 + 8];
        let fields = [
            &[family][..],
            &ip,
            &address.port().to_be_bytes(),
            &period.to_be_bytes(),
        ];
        let bytes = fields.into_iter().flatten();
        for (slot, byte) in data.iter_mut().zip(bytes) {
            *slot = *byte;
        }
        self.cookie_key.mac(&data) | 1
    }

    fn cookie_period(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.cookie_start).as_secs() / COOKIE_PERIOD.as_secs()
    }

    /// Whether `cookie` is the one `address` was given in this cookie period or the one before.
    fn is_valid_cookie(&mut self, address: SocketAddr, cookie: u64, now: Instant) -> bool {
        let period = self.cookie_period(now);
        let before = period.checked_sub(1);
        cookie != 0
            && (cookie == self.cookie(address, period)
                || before.is_some_and(|before| cookie == self.cookie(address, before)))
    }

    fn is_locked_out(&self, ip: IpAddr, now: Instant) -> bool {
        self.failures.get(&ip).is_some_and(|failures| {
            failures.count >= MAX_FAILURES && now.saturating_duration_since(failures.last) < LOCKOUT
        })
    }

    fn record_failure(&mut self, ip: IpAddr, now: Instant) {
        if self.failures.len() >= MAX_FAILURE_ENTRIES && !self.failures.contains_key(&ip) {
            let oldest = self
                .failures
                .iter()
                .min_by_key(|(_, failures)| failures.last)
                .map(|(ip, _)| *ip);
            if let Some(oldest) = oldest {
                self.failures.remove(&oldest);
            }
        }
        let failures = self.failures.entry(ip).or_insert(Failures {
            count: 0,
            last: now,
        });
        // Failures a lockout's length apart are each a typo, not guessing: counted afresh, or
        // a few typos over an evening at one address would lock it out.
        if now.saturating_duration_since(failures.last) >= LOCKOUT {
            failures.count = 0;
        }
        failures.count += 1;
        failures.last = now;
    }
}

#[cfg(test)]
mod tests {
    use super::{COOKIE_PERIOD, Door, Gate, LOCKOUT, MAX_FAILURES};
    use crate::config::Keeping;
    use crate::limits::STRANGERS_PER_SECOND;
    use crate::offered::{Offer, Offered};
    use crate::sessions::Sessions;
    use crate::{Config, Event, Session};
    use b3313_protocol::secure::{Binding, Channel, Initiator, PublicKey, ServerKey, derive_key};
    use b3313_protocol::{
        Claim, Features, OfferMessage, Opening, PLAYER_STATE_SIZE, Packet, PlayerId, RejectReason,
        Terms,
    };
    use std::net::{Ipv4Addr, SocketAddr};
    use std::time::{Duration, Instant};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn client(port: u16) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, port))
    }

    fn with_password(password: &str) -> Config {
        Config {
            password: password.to_owned(),
            ..Config::default()
        }
    }

    /// The one datagram the gate answered with, read; none if it answered with none or more.
    fn decode(replies: Vec<Vec<u8>>) -> Option<Packet> {
        let [reply] = <[Vec<u8>; 1]>::try_from(replies).ok()?;
        Packet::decode(&reply).ok()
    }

    /// `message` sealed under `channel` as a bridge sends it: a bundle of it alone.
    fn sealed(channel: &mut Channel, message: &Packet) -> Result<Vec<u8>, super::SecureError> {
        let bundled = b3313_protocol::bundle(std::slice::from_ref(message)).concat();
        let (nonce, sealed) = channel.seal(&bundled)?;
        Ok(Packet::Sealed { nonce, sealed }.encode())
    }

    /// The challenge a stranger at `from` gets, as (cookie, salt).
    fn challenge(
        gate: &mut Gate,
        session: &mut Session,
        from: SocketAddr,
        now: Instant,
    ) -> (u64, [u8; 16]) {
        let hello = Packet::Hello {
            cookie: 0,
            game: 0,
            handshake: vec![],
        };
        match decode(gate.receive(session, from, &hello.encode(), now)) {
            Some(Packet::Challenge { cookie, salt }) => (cookie, salt),
            _ => (0, [0; 16]),
        }
    }

    /// Joins as a client with `password` does, returning the server's answer inside the handshake
    /// and the client's channel, or the server's plain answer.
    fn join(
        gate: &mut Gate,
        session: &mut Session,
        from: SocketAddr,
        password: &str,
        now: Instant,
    ) -> Result<(Packet, Channel), Option<Packet>> {
        join_playing(gate, session, from, (password, 0), now)
    }

    /// As `join`, by a client whose game is the version of B3313 numbered `playing`.
    fn join_playing(
        gate: &mut Gate,
        session: &mut Session,
        from: SocketAddr,
        (password, playing): (&str, u8),
        now: Instant,
    ) -> Result<(Packet, Channel), Option<Packet>> {
        join_meeting(gate, session, from, (password, playing), now)
            .map(|(answer, channel, _)| (answer, channel))
    }

    /// As `join_playing`, returning also the server's key as the client met it.
    fn join_meeting(
        gate: &mut Gate,
        session: &mut Session,
        from: SocketAddr,
        (password, playing): (&str, u8),
        now: Instant,
    ) -> Result<(Packet, Channel, PublicKey), Option<Packet>> {
        // As a player's own game, as most are.
        let saying = (playing, Claim::OwnSave);
        join_saying(gate, session, from, (password, saying), now)
    }

    /// Joins the session of a game at `door`, saying `claim` of the save the game plays, and
    /// returns what the handshake's reply carried, or else what came in its place.
    fn join_saying(
        gate: &mut Gate,
        door: &mut impl Door,
        from: SocketAddr,
        (password, (playing, claim)): (&str, (u8, Claim)),
        now: Instant,
    ) -> Result<(Packet, Channel, PublicKey), Option<Packet>> {
        let asked = Packet::Hello {
            cookie: 0,
            game: playing,
            handshake: vec![],
        };
        let challenged = decode(gate.receive(door, from, &asked.encode(), now));
        let Some(Packet::Challenge { cookie, salt }) = challenged else {
            return Err(challenged);
        };
        let key = derive_key(password, &salt).map_err(|_| None)?;
        let binding = Binding {
            cookie,
            game: playing,
        };
        let opening = Opening {
            features: Features::NONE,
            claim,
        };
        let (initiator, handshake) =
            Initiator::start(&key, binding, &opening.encode()).map_err(|_| None)?;
        let hello = Packet::Hello {
            cookie,
            game: playing,
            handshake,
        };
        let reply = decode(gate.receive(door, from, &hello.encode(), now));
        let Some(Packet::Accept { handshake }) = reply else {
            return Err(reply);
        };
        let (channel, payload, met) = initiator.finish(&handshake).map_err(|_| None)?;
        let answer = Packet::decode(&payload).map_err(|_| None)?;
        Ok((answer, channel, met))
    }

    /// A server's sessions that own the save their players play, kept in a folder of the
    /// test's own, which is removed when this is dropped.
    struct Owning {
        sessions: Sessions,
        folder: std::path::PathBuf,
    }

    impl Owning {
        fn new(name: &str) -> Self {
            let folder = format!("b3313-gate-{}-{name}", std::process::id());
            let folder = std::env::temp_dir().join(folder);
            let _ = std::fs::remove_dir_all(&folder);
            let config = Config {
                progress: Keeping::Own,
                progress_folder: Some(folder.clone()),
                ..Config::default()
            };
            Self {
                sessions: Sessions::new(config),
                folder,
            }
        }
    }

    impl Drop for Owning {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    #[test]
    fn one_who_asks_is_told_the_terms_and_not_let_in() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&Config::default(), now)?;
        let mut owning = Owning::new("ask");
        let asking = ("", (2, Claim::Ask));
        let told = join_saying(&mut gate, &mut owning.sessions, client(1), asking, now);
        let Ok((Packet::Terms(terms), ..)) = told else {
            return Err(format!("not told the terms: {told:?}").into());
        };
        assert!(terms.save.is_some(), "the save is the server's");
        assert!(
            !owning.sessions.is_player(client(1)),
            "asking joins nothing"
        );
        let bye = Packet::Bye { returning: false };
        assert!(
            gate.seal(client(1), &bye).is_none(),
            "nor is a channel kept"
        );
        // The same again, as the save is the same; and another game's is another save.
        let again = join_saying(&mut gate, &mut owning.sessions, client(2), asking, now);
        assert!(matches!(again, Ok((Packet::Terms(same), ..)) if same == terms));
        let other = ("", (3, Claim::Ask));
        let other = join_saying(&mut gate, &mut owning.sessions, client(3), other, now);
        assert!(matches!(other, Ok((Packet::Terms(theirs), ..)) if theirs != terms));

        // Where players play their own saves, nothing is asked of them.
        let mut session = Session::new();
        let told = join_saying(&mut gate, &mut session, client(4), asking, now);
        assert!(matches!(told, Ok((Packet::Terms(none), ..)) if none == Terms::default()));
        assert!(!session.is_player(client(4)));
        Ok(())
    }

    /// What the gate's sealed replies to `channel` hold, in order.
    fn opened(channel: &mut Channel, replies: Vec<Vec<u8>>) -> Result<Vec<Packet>, String> {
        let mut told = Vec::new();
        for reply in replies {
            let Ok(Packet::Sealed { nonce, sealed }) = Packet::decode(&reply) else {
                return Err(format!("not sealed: {reply:?}"));
            };
            let opened = channel.open(nonce, &sealed).ok_or("not sealed for us")?;
            told.extend(b3313_protocol::unbundle(&opened).map_err(|error| format!("{error:?}"))?);
        }
        Ok(told)
    }

    #[test]
    fn one_who_asks_while_mods_are_offered_may_fetch_them_until_unheard_too_long() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&Config::default(), now)?;
        let bundle: Vec<u8> = (0..2500_u32)
            .map(|index| u8::try_from(index % 251).unwrap_or(0))
            .collect();
        let offer = Offer {
            id: "tag".to_owned(),
            hash: [5; 32],
            name: "Tag".to_owned(),
            description: "Catch them.".to_owned(),
            bundle: bundle.clone(),
        };
        let listing = offer.listing();
        gate.offer(Offered {
            mods: vec![offer],
            passed_over: Vec::new(),
        });
        let mut session = Session::new();
        let asking = ("", (2, Claim::Ask));
        let told = join_saying(&mut gate, &mut session, client(1), asking, now);
        let Ok((Packet::Terms(terms), mut channel, _)) = told else {
            return Err(format!("not told the terms: {told:?}").into());
        };
        assert_eq!(terms.mods, 1);

        let wanted = Packet::Offers(OfferMessage::OffersWanted);
        let asked = sealed(&mut channel, &wanted)?;
        let replies = gate.receive(&mut session, client(1), &asked, now);
        let list = opened(&mut channel, replies)?;
        assert_eq!(list, [Packet::Offers(OfferMessage::Offer(listing))]);

        // Sixteen asked for, and the three there are come: 1,024, 1,024 and 452 bytes.
        let pieces = Packet::Offers(OfferMessage::PieceWanted {
            hash: [5; 32],
            offset: 0,
            count: 16,
        });
        let asked = sealed(&mut channel, &pieces)?;
        let replies = gate.receive(&mut session, client(1), &asked, now);
        let mut fetched = Vec::new();
        for told in opened(&mut channel, replies)? {
            let Packet::Offers(OfferMessage::Piece { offset, bytes, .. }) = told else {
                return Err(format!("not a piece: {told:?}").into());
            };
            assert_eq!(usize::try_from(offset)?, fetched.len());
            fetched.extend(bytes);
        }
        assert_eq!(fetched, bundle);
        assert!(!session.is_player(client(1)), "fetching joins nothing");

        // Unheard for a minute, it is let go, and what it asks then goes unanswered.
        gate.forget_departed(&session, now + super::FETCHER_IDLE);
        let later = now + super::FETCHER_IDLE;
        let asked = sealed(&mut channel, &wanted)?;
        let replies = gate.receive(&mut session, client(1), &asked, later);
        assert_eq!(replies, Vec::<Vec<u8>>::new());
        Ok(())
    }

    #[test]
    fn a_join_from_where_mods_are_fetched_is_a_join() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&Config::default(), now)?;
        let offer = Offer {
            id: "tag".to_owned(),
            hash: [5; 32],
            name: String::new(),
            description: String::new(),
            bundle: vec![1],
        };
        gate.offer(Offered {
            mods: vec![offer],
            passed_over: Vec::new(),
        });
        let mut session = Session::new();
        let asking = ("", (2, Claim::Ask));
        let told = join_saying(&mut gate, &mut session, client(1), asking, now);
        assert!(matches!(told, Ok((Packet::Terms(_), ..))), "{told:?}");
        let joining = ("", (2, Claim::of(Terms::default())));
        let joined = join_saying(&mut gate, &mut session, client(1), joining, now);
        assert!(
            matches!(joined, Ok((Packet::Welcome { .. }, ..))),
            "{joined:?}"
        );
        assert!(session.is_player(client(1)));
        Ok(())
    }

    #[test]
    fn only_a_game_started_with_the_servers_save_joins_where_the_save_is_the_servers() -> TestResult
    {
        let now = Instant::now();
        let mut gate = Gate::new(&Config::default(), now)?;
        let mut owning = Owning::new("own");
        let save = owning.sessions.terms(2).save.ok_or("no save")?;
        let mut join = |port: u16, claim: Claim| {
            let saying = ("", (2, claim));
            let joined = join_saying(&mut gate, &mut owning.sessions, client(port), saying, now);
            joined.map(|(answer, ..)| answer)
        };

        let own = join(1, Claim::OwnSave);
        assert_eq!(own, Ok(Packet::Rejected(RejectReason::OtherSave)));
        let stale = join(2, Claim::ServerSave(save ^ 2));
        assert_eq!(stale, Ok(Packet::Rejected(RejectReason::OtherSave)));
        let joined = join(3, Claim::ServerSave(save));
        assert!(matches!(joined, Ok(Packet::Welcome { .. })), "{joined:?}");
        assert!(owning.sessions.is_player(client(3)));
        assert!(!owning.sessions.is_player(client(1)) && !owning.sessions.is_player(client(2)));

        // Each one turned away is said to the server's owner, as nobody else can tell them.
        let reports = owning.sessions.take_reports();
        let turned_away = |port: u16| {
            reports.iter().any(|report| {
                let refused = Event::SaveNotPlayed {
                    address: client(port),
                };
                report.game == Some(2) && report.event == refused
            })
        };
        assert!(
            turned_away(1) && turned_away(2) && !turned_away(3),
            "{reports:?}"
        );
        Ok(())
    }

    /// A program of the protocol before this one plays with none of this one, and knows one
    /// word for it: a rejection in a newer version's packets, at which it tells its player the
    /// server is newer and to update. Its first Hello, the one it sends to any server, gets
    /// exactly that, and nothing else is done for it.
    #[test]
    fn a_program_of_the_protocol_before_is_told_to_update_and_nothing_more() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&Config::default(), now)?;
        let mut owning = Owning::new("before");
        let before = b3313_protocol::PROTOCOL_VERSION - 1;
        let mut first = Packet::Hello {
            cookie: 0,
            game: 2,
            handshake: vec![],
        }
        .encode();
        if let Some(version) = first.get_mut(4) {
            *version = before;
        }
        let answer = gate.receive(&mut owning.sessions, client(1), &first, now);
        let Ok([answer]) = <[Vec<u8>; 1]>::try_from(answer) else {
            return Err("not told one thing".into());
        };
        // The magic, a version newer than its own, a rejection, and why: another version.
        assert_eq!(answer.get(..4), Some(&b"B3NP"[..]));
        assert!(answer.get(4).is_some_and(|&version| version > before));
        assert_eq!(
            Packet::decode(&answer),
            Ok(Packet::Rejected(RejectReason::WrongVersion))
        );
        assert!(answer.len() <= first.len(), "more than it sent");
        assert!(!owning.sessions.is_player(client(1)));
        assert_eq!(owning.sessions.take_reports(), []);
        Ok(())
    }

    #[test]
    fn where_players_play_their_own_saves_a_game_started_with_a_servers_is_refused() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&Config::default(), now)?;
        // Where players play their own saves a game that says so joins; but not a game started
        // with some server's save, whose progress would be lost.
        let mut session = Session::new();
        let mut join = |port: u16, claim: Claim| {
            let saying = ("", (2, claim));
            join_saying(&mut gate, &mut session, client(port), saying, now)
                .map(|(answer, ..)| answer)
        };
        assert!(matches!(
            join(3, Claim::OwnSave),
            Ok(Packet::Welcome { .. })
        ));
        let lost = join(4, Claim::ServerSave(9));
        assert_eq!(lost, Ok(Packet::Rejected(RejectReason::OtherSave)));
        Ok(())
    }

    /// The key a client meets at a server run with `config`.
    fn key_met(config: &Config, port: u16) -> Result<PublicKey, Box<dyn std::error::Error>> {
        let now = Instant::now();
        let mut gate = Gate::new(config, now)?;
        let mut session = Session::new();
        let joined = join_meeting(&mut gate, &mut session, client(port), ("", 0), now);
        let (_, _, met) = joined.map_err(|reply| format!("refused: {reply:?}"))?;
        Ok(met)
    }

    #[test]
    fn players_meet_the_key_the_server_was_given_at_every_start() -> TestResult {
        let key = ServerKey::generate()?;
        let config = Config {
            key: Some(key.clone()),
            ..Config::default()
        };
        // Two starts with one key are one server, whatever else is new: the salt, the cookies.
        assert_eq!(key_met(&config, 1)?, key.public());
        assert_eq!(key_met(&config, 2)?, key.public());
        // A server given no key is some server all the same, and no two of them are one.
        assert_ne!(key_met(&Config::default(), 3)?, key.public());
        assert_ne!(
            key_met(&Config::default(), 4)?,
            key_met(&Config::default(), 5)?
        );
        Ok(())
    }

    fn id(value: u8) -> PlayerId {
        PlayerId::new(value).unwrap_or_else(|| unreachable!())
    }

    /// The number an answer welcomed its receiver as, if it did.
    fn welcomed(answer: Option<Packet>) -> Option<PlayerId> {
        match answer? {
            Packet::Welcome { player, .. } => Some(player),
            _ => None,
        }
    }

    #[test]
    fn the_right_password_joins_and_only_sealed_packets_reach_the_session() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&with_password("hunter2"), now)?;
        let mut session = Session::new();
        let joined = join(&mut gate, &mut session, client(1), "hunter2", now);
        let (answer, mut channel) = joined.map_err(|reply| format!("refused: {reply:?}"))?;
        assert_eq!(welcomed(Some(answer)), Some(id(0)));

        // A ping in the clear is ignored; sealed, it is answered, sealed.
        let ping = Packet::Ping { id: 3 };
        let in_the_clear = ping.encode();
        let answer = gate.receive(&mut session, client(1), &in_the_clear, now);
        assert_eq!(answer, Vec::<Vec<u8>>::new());
        let packet = sealed(&mut channel, &ping)?;
        let reply = decode(gate.receive(&mut session, client(1), &packet, now));
        let Some(Packet::Sealed { nonce, sealed }) = reply else {
            return Err(format!("expected a sealed reply, got {reply:?}").into());
        };
        let opened = channel.open(nonce, &sealed);
        let opened = opened.map(|bytes| b3313_protocol::unbundle(&bytes));
        assert_eq!(opened, Some(Ok(vec![Packet::Pong { id: 3 }])));
        // The same packet again is a replay.
        let replayed = gate.receive(&mut session, client(1), &packet, now);
        assert_eq!(replayed, Vec::<Vec<u8>>::new());
        Ok(())
    }

    /// What a bridge sends in a send slot arrives as one datagram, and the gate takes each
    /// message in it, in order, answering those that are answered in one datagram.
    #[test]
    fn a_bundle_is_taken_message_by_message_and_answered_in_one() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&Config::default(), now)?;
        let mut session = Session::new();
        let (_, mut channel) = join(&mut gate, &mut session, client(1), "", now)
            .map_err(|reply| format!("refused: {reply:?}"))?;
        let messages = [
            Packet::Ping { id: 1 },
            Packet::Alive {
                sequence: 1,
                away: false,
            },
            Packet::Ping { id: 2 },
        ];
        let bundled = b3313_protocol::bundle(&messages);
        assert_eq!(bundled.len(), 1);
        let (nonce, sealed) = channel.seal(&bundled.concat())?;
        let datagram = Packet::Sealed { nonce, sealed }.encode();
        let reply = decode(gate.receive(&mut session, client(1), &datagram, now));
        let Some(Packet::Sealed { nonce, sealed }) = reply else {
            return Err(format!("expected one sealed reply, got {reply:?}").into());
        };
        let opened = channel
            .open(nonce, &sealed)
            .map(|bytes| b3313_protocol::unbundle(&bytes));
        let pongs = vec![Packet::Pong { id: 1 }, Packet::Pong { id: 2 }];
        assert_eq!(opened, Some(Ok(pongs)));
        Ok(())
    }

    /// Each message of a bundle costs what a datagram of its own would: a bundle of more than
    /// the player's allowance holds is dropped whole, and one within it is taken whole.
    #[test]
    fn a_bundle_costs_its_sender_a_packet_for_each_message() -> TestResult {
        let now = Instant::now();
        // In bursts of half a second's worth: 20 at most at once.
        let config = Config {
            packets_per_second: 40,
            ..Config::default()
        };
        let mut gate = Gate::new(&config, now)?;
        let mut session = Session::new();
        let (_, mut channel) = join(&mut gate, &mut session, client(1), "", now)
            .map_err(|reply| format!("refused: {reply:?}"))?;
        let mut pings = |count: u32| -> Result<Vec<Vec<u8>>, Box<dyn std::error::Error>> {
            let messages: Vec<_> = (1..=count).map(|id| Packet::Ping { id }).collect();
            let (nonce, sealed) = channel.seal(&b3313_protocol::bundle(&messages).concat())?;
            let datagram = Packet::Sealed { nonce, sealed }.encode();
            Ok(gate.receive(&mut session, client(1), &datagram, now))
        };
        assert_eq!(pings(21)?, Vec::<Vec<u8>>::new(), "over the allowance");
        assert_eq!(pings(20)?.len(), 1, "within it, answered in one datagram");
        assert_eq!(pings(1)?, Vec::<Vec<u8>>::new(), "nothing left of it");
        Ok(())
    }

    /// The handshake's own messages travel only outside a seal, so a bundle that holds one is
    /// refused whole, the rest of it with it.
    #[test]
    fn a_bundle_holding_a_message_of_the_handshake_is_refused_whole() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&Config::default(), now)?;
        let mut session = Session::new();
        let (_, mut channel) = join(&mut gate, &mut session, client(1), "", now)
            .map_err(|reply| format!("refused: {reply:?}"))?;
        let welcome = Packet::Welcome {
            player: PlayerId::new(5).ok_or("no player 5")?,
            token: b3313_protocol::secure::Token::generate()?,
            features: Features::NONE,
        }
        .encode();
        // Without the magic and the version, as a message is written in a bundle.
        let message = welcome.get(5..).ok_or("too short")?;
        let length = u16::try_from(message.len())?.to_be_bytes();
        let ping = b3313_protocol::bundle(&[Packet::Ping { id: 1 }]).concat();
        let smuggled = [ping.as_slice(), &length, message].concat();
        let (nonce, sealed) = channel.seal(&smuggled)?;
        let datagram = Packet::Sealed { nonce, sealed }.encode();
        let answer = gate.receive(&mut session, client(1), &datagram, now);
        assert_eq!(answer, Vec::<Vec<u8>>::new());
        Ok(())
    }

    #[test]
    fn a_wrong_password_is_refused_and_repeated_guesses_are_locked_out() -> TestResult {
        let start = Instant::now();
        let mut gate = Gate::new(&with_password("hunter2"), start)?;
        let mut session = Session::new();
        let wrong = Some(Packet::Rejected(RejectReason::WrongPassword));
        for port in 0..u16::try_from(MAX_FAILURES)? {
            let refused = join(&mut gate, &mut session, client(port), "letmein", start).err();
            assert_eq!(refused, Some(wrong.clone()));
        }
        // Even the right password from the same machine is now refused for a while, unchecked.
        let locked = join(&mut gate, &mut session, client(9), "hunter2", start).err();
        assert_eq!(locked, Some(wrong.clone()));
        assert!(!session.is_player(client(9)));
        // Nor is a guesser who changes address within the one IPv6 network it holds.
        let of_network = |host: u16| {
            let ip = std::net::Ipv6Addr::new(0x2001, 0xdb8, 0, 7, 0, 0, 0, host);
            SocketAddr::from((ip, 4000))
        };
        for host in 0..u16::try_from(MAX_FAILURES)? {
            let refused = join(&mut gate, &mut session, of_network(host), "letmein", start).err();
            assert_eq!(refused, Some(wrong.clone()));
        }
        let locked = join(&mut gate, &mut session, of_network(99), "hunter2", start).err();
        assert_eq!(locked, Some(wrong.clone()));
        // Another machine is not kept out for those guesses.
        let elsewhere = SocketAddr::from((Ipv4Addr::new(10, 0, 0, 2), 9));
        let joined = join(&mut gate, &mut session, elsewhere, "hunter2", start);
        assert!(joined.is_ok(), "a machine that guessed nothing");
        session.kick(id(0), b3313_protocol::RemoveReason::Kicked);

        let later = start + LOCKOUT;
        let joined = join(&mut gate, &mut session, client(9), "hunter2", later);
        let answer = joined.ok().map(|(answer, _)| answer);
        assert_eq!(welcomed(answer), Some(id(0)));
        Ok(())
    }

    /// Typos a lockout's length apart, or before the right password, are no guessing: a
    /// machine is locked out only by failures close together, with none let in among them.
    #[test]
    fn typos_apart_or_before_the_right_password_lock_nobody_out() -> TestResult {
        let start = Instant::now();
        let mut gate = Gate::new(&with_password("hunter2"), start)?;
        let mut session = Session::new();
        let wrong = Some(Packet::Rejected(RejectReason::WrongPassword));
        let failures = u16::try_from(MAX_FAILURES)?;
        // One short of a lockout, then the right password, then one more typo.
        for port in 1..failures {
            let refused = join(&mut gate, &mut session, client(port), "letmein", start).err();
            assert_eq!(refused, Some(wrong.clone()));
        }
        assert!(join(&mut gate, &mut session, client(20), "hunter2", start).is_ok());
        join(&mut gate, &mut session, client(21), "letmein", start).ok();
        assert!(
            join(&mut gate, &mut session, client(22), "hunter2", start).is_ok(),
            "the count began again when someone there was let in"
        );
        // A typo a lockout's length after the last, as many times as would lock it out at
        // once: the right password just after the last is let in.
        let mut gate = Gate::new(&with_password("hunter2"), start)?;
        let mut now = start;
        for port in 0..failures {
            now += LOCKOUT;
            join(&mut gate, &mut session, client(30 + port), "letmein", now).ok();
        }
        let joined = join(&mut gate, &mut session, client(50), "hunter2", now);
        assert!(joined.is_ok(), "{:?}", joined.err());
        Ok(())
    }

    /// A locked-out joiner is told, but never with more than it sent: the refusal is smaller
    /// than the smallest Hello, one with no handshake at all.
    #[test]
    fn a_locked_out_joiner_is_told_no_more_than_it_sent() {
        let smallest = Packet::Hello {
            cookie: 1,
            game: 0,
            handshake: Vec::new(),
        };
        let refusal = Packet::Rejected(RejectReason::WrongPassword);
        assert!(refusal.encode().len() <= smallest.encode().len());
    }

    #[test]
    fn a_stranger_is_challenged_and_kept_out_until_it_returns_its_cookie() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&Config::default(), now)?;
        let mut session = Session::new();
        let (cookie, _) = challenge(&mut gate, &mut session, client(0), now);
        assert_ne!(cookie, 0, "expected a challenge");
        assert!(!session.is_player(client(0)));

        // A wrong cookie, or one given to another address, is answered with a fresh challenge.
        for (from, guess) in [(client(0), cookie ^ 2), (client(1), cookie)] {
            let hello = Packet::Hello {
                cookie: guess,
                game: 0,
                handshake: vec![1; 48],
            };
            let reply = decode(gate.receive(&mut session, from, &hello.encode(), now));
            assert!(matches!(reply, Some(Packet::Challenge { .. })), "{reply:?}");
        }

        // An old cookie is refused with a fresh challenge, which then works.
        let stale = now + COOKIE_PERIOD * 2;
        let old = Packet::Hello {
            cookie,
            game: 0,
            handshake: vec![1; 48],
        };
        let reply = decode(gate.receive(&mut session, client(0), &old.encode(), stale));
        assert!(matches!(reply, Some(Packet::Challenge { .. })), "{reply:?}");
        let stale_join = join(&mut gate, &mut session, client(0), "", stale);
        assert!(stale_join.is_ok(), "a fresh challenge should let it join");
        assert!(session.is_player(client(0)));
        Ok(())
    }

    #[test]
    fn a_full_session_says_so_inside_the_handshake() -> TestResult {
        let now = Instant::now();
        let config = Config {
            max_players: 1,
            ..Config::default()
        };
        let mut gate = Gate::new(&config, now)?;
        let mut session = Session::with_config(config);
        let first = join(&mut gate, &mut session, client(0), "", now).map(|(answer, _)| answer);
        assert_eq!(welcomed(first.ok()), Some(id(0)));
        let second = join(&mut gate, &mut session, client(1), "", now).map(|(answer, _)| answer);
        assert_eq!(second.ok(), Some(Packet::Rejected(RejectReason::Full)));
        // The refused client got no channel.
        let state = Packet::State {
            sequence: 1,
            state: [0; PLAYER_STATE_SIZE],
        };
        assert_eq!(gate.seal(client(1), &state), None);
        Ok(())
    }

    #[test]
    fn a_session_playing_another_game_says_which_inside_the_handshake() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&with_password("hunter2"), now)?;
        let mut session = Session::new();
        let mut answer_to = |port: u16, game: u8| {
            join_playing(
                &mut gate,
                &mut session,
                client(port),
                ("hunter2", game),
                now,
            )
            .map(|(answer, _)| answer)
            .ok()
        };
        assert_eq!(welcomed(answer_to(0, 2)), Some(id(0)));
        let refused = Packet::Rejected(RejectReason::WrongGame(2));
        assert_eq!(answer_to(1, 3), Some(refused));
        assert_eq!(welcomed(answer_to(2, 2)), Some(id(1)));
        // The refused client got no channel.
        assert_eq!(gate.seal(client(1), &Packet::Ping { id: 1 }), None);
        Ok(())
    }

    #[test]
    fn a_banned_address_gets_no_answer_until_unbanned() -> TestResult {
        let now = Instant::now();
        let config = Config {
            bans: vec![client(5).ip()],
            ..Config::default()
        };
        let mut gate = Gate::new(&config, now)?;
        let mut session = Session::new();
        // Banned from the config, at startup.
        let refused = join(&mut gate, &mut session, client(5), "", now).err();
        assert_eq!(refused, Some(None));

        assert!(gate.unban(client(5).ip()));
        let (_, mut channel) = join(&mut gate, &mut session, client(5), "", now)
            .map_err(|reply| format!("refused: {reply:?}"))?;

        // A ban drops the channel at once: what the player sends no longer gets through.
        gate.ban(client(5).ip());
        let ping = sealed(&mut channel, &Packet::Ping { id: 1 })?;
        let answer = gate.receive(&mut session, client(5), &ping, now);
        assert_eq!(answer, Vec::<Vec<u8>>::new());
        let elsewhere = Ipv4Addr::new(10, 0, 0, 1).into();
        assert!(!gate.unban(elsewhere), "never banned");

        // A socket that hears both kinds of address gives the same sender as an IPv6 one.
        let as_ipv6 = SocketAddr::from((Ipv4Addr::LOCALHOST.to_ipv6_mapped(), 5));
        let refused = join(&mut gate, &mut session, as_ipv6, "", now).err();
        assert_eq!(refused, Some(None));
        Ok(())
    }

    /// A machine commonly holds a whole IPv6 network of 64 bits and can send from any address
    /// of it: a ban of one of them keeps out the rest, and an unban of any of them lifts it.
    #[test]
    fn a_ban_of_an_ipv6_address_is_of_its_network() -> TestResult {
        let now = Instant::now();
        let of_network = |host: u16| {
            let ip = std::net::Ipv6Addr::new(0x2001, 0xdb8, 0, 7, 0, 0, 0, host);
            SocketAddr::from((ip, 4000))
        };
        let mut gate = Gate::new(&Config::default(), now)?;
        let mut session = Session::new();
        let (_, mut channel) = join(&mut gate, &mut session, of_network(1), "", now)
            .map_err(|reply| format!("refused: {reply:?}"))?;
        gate.ban(of_network(2).ip());
        let ping = sealed(&mut channel, &Packet::Ping { id: 1 })?;
        assert_eq!(
            gate.receive(&mut session, of_network(1), &ping, now),
            Vec::<Vec<u8>>::new(),
            "dropped with the network"
        );
        let refused = join(&mut gate, &mut session, of_network(3), "", now).err();
        assert_eq!(refused, Some(None));
        // Another ban in it is the same ban, and the list shows one.
        gate.ban(of_network(4).ip());
        assert_eq!(gate.bans(), [of_network(2).ip()]);
        // Another network is another machine.
        let next_door = std::net::Ipv6Addr::new(0x2001, 0xdb8, 0, 8, 0, 0, 0, 1);
        let next_door = SocketAddr::from((next_door, 4000));
        assert!(join(&mut gate, &mut session, next_door, "", now).is_ok());

        assert!(gate.unban(of_network(9).ip()), "any address of it");
        assert_eq!(gate.bans(), Vec::<std::net::IpAddr>::new());
        assert!(join(&mut gate, &mut session, of_network(3), "", now).is_ok());
        Ok(())
    }

    #[test]
    fn garbage_gets_no_answer_and_other_versions_are_told_why() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&Config::default(), now)?;
        let mut session = Session::new();
        let mut answer = |data: &[u8]| decode(gate.receive(&mut session, client(0), data, now));
        assert_eq!(answer(b"hello?"), None);
        let this_version = [
            b"B3NP".as_slice(),
            &[b3313_protocol::PROTOCOL_VERSION, 4, 0],
        ]
        .concat();
        assert_eq!(answer(&this_version), None);
        // Told only by a packet at least as large as the answer, which would otherwise make
        // the server a way to send a forged address more than was sent to it.
        let refusal = Packet::Rejected(RejectReason::WrongVersion);
        let mut probe = b"B3NP\x00\x01".to_vec();
        probe.resize(refusal.encode().len() - 1, 0);
        assert_eq!(answer(&probe), None);
        probe.push(0);
        assert_eq!(answer(&probe), Some(refusal));
        assert_eq!(session.take_events(), []);
        Ok(())
    }

    /// The `number`th of many machines, each at an address of its own.
    fn machine(number: u32) -> SocketAddr {
        let [_, high, middle, low] = number.to_be_bytes();
        SocketAddr::from((Ipv4Addr::new(10, high, middle, low), 1000))
    }

    fn cookieless_hello() -> Vec<u8> {
        Packet::Hello {
            cookie: 0,
            game: 0,
            handshake: vec![],
        }
        .encode()
    }

    #[test]
    fn hellos_without_a_cookie_share_one_allowance_and_are_counted() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&Config::default(), now)?;
        let mut session = Session::new();
        // An address that has its cookie already is not held up by the flood that follows.
        let (cookie, salt) = challenge(&mut gate, &mut session, client(1), now);
        let hello = cookieless_hello();
        let flood = 2 * STRANGERS_PER_SECOND;
        let answered = (0..flood)
            .filter(|&number| {
                let reply = gate.receive(&mut session, machine(number), &hello, now);
                !reply.is_empty()
            })
            .count();
        // Half a second's worth, less the challenge above.
        let burst = usize::try_from(STRANGERS_PER_SECOND / 2)?;
        assert_eq!(answered, burst - 1);
        assert_eq!(
            gate.take_rate_limited(),
            u64::from(flood) - u64::try_from(burst - 1)?
        );

        let key = derive_key("", &salt)?;
        let (_, handshake) = Initiator::start(&key, Binding { cookie, game: 0 }, &[])?;
        let returned = Packet::Hello {
            cookie,
            game: 0,
            handshake,
        };
        let reply = decode(gate.receive(&mut session, client(1), &returned.encode(), now));
        assert!(matches!(reply, Some(Packet::Accept { .. })), "{reply:?}");
        Ok(())
    }

    /// Forged packets, from as many addresses as the forger likes, must keep nobody out once
    /// they stop: the gate keeps nothing for an address until it has returned its cookie.
    #[test]
    fn packets_from_countless_forged_addresses_leave_room_for_a_newcomer() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&Config::default(), now)?;
        let mut session = Session::new();
        let hello = cookieless_hello();
        let garbage = Packet::Sealed {
            nonce: 9,
            sealed: vec![7; 40],
        }
        .encode();
        for number in 0..5000 {
            gate.receive(&mut session, machine(number), &hello, now);
            gate.receive(&mut session, machine(number), &garbage, now);
        }
        // A moment later, sooner than any address would be forgotten.
        let later = now + Duration::from_secs(1);
        let joined = join(&mut gate, &mut session, client(1), "", later);
        assert!(joined.is_ok(), "{:?}", joined.err());
        Ok(())
    }

    /// A Hello is smaller than the handshake's answer, and anyone can send one under a
    /// player's address: the answer is sent again only to a Hello with the cookie.
    #[test]
    fn a_hello_forged_under_a_players_address_does_not_draw_the_handshakes_answer() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&Config::default(), now)?;
        let mut session = Session::new();
        let (cookie, salt) = challenge(&mut gate, &mut session, client(1), now);
        let key = derive_key("", &salt)?;
        let (_, handshake) = Initiator::start(&key, Binding { cookie, game: 0 }, &[])?;
        let hello = |cookie| Packet::Hello {
            cookie,
            game: 0,
            handshake: handshake.clone(),
        };
        let first = decode(gate.receive(&mut session, client(1), &hello(cookie).encode(), now));
        assert!(matches!(first, Some(Packet::Accept { .. })), "{first:?}");

        let forged = decode(gate.receive(&mut session, client(1), &hello(0).encode(), now));
        assert!(
            matches!(forged, Some(Packet::Challenge { .. })),
            "{forged:?}"
        );
        // The player's own, its answer lost, is answered again as before.
        let again = decode(gate.receive(&mut session, client(1), &hello(cookie).encode(), now));
        assert_eq!(again, first);
        Ok(())
    }

    /// A first handshake message seen on the way, as on a shared network, holds no proof that
    /// its sender is the one sending it again. Replayed from another address, which returned
    /// a cookie of its own, it must not take a place in the session: one captured join would
    /// otherwise fill every place, from as many addresses as the replayer can receive at, and
    /// with no need of the password.
    #[test]
    fn a_first_handshake_message_replayed_from_another_address_joins_nobody() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&with_password("hunter2"), now)?;
        let mut session = Session::new();
        let (cookie, salt) = challenge(&mut gate, &mut session, client(1), now);
        let key = derive_key("hunter2", &salt)?;
        let opening = Opening {
            features: Features::NONE,
            claim: Claim::OwnSave,
        };
        let (_, handshake) =
            Initiator::start(&key, Binding { cookie, game: 0 }, &opening.encode())?;

        // The replayer has a cookie for its own address, and the player's message.
        let (own_cookie, _) = challenge(&mut gate, &mut session, client(2), now);
        let replayed = Packet::Hello {
            cookie: own_cookie,
            game: 0,
            handshake: handshake.clone(),
        };
        let reply = decode(gate.receive(&mut session, client(2), &replayed.encode(), now));
        assert!(!matches!(reply, Some(Packet::Accept { .. })), "{reply:?}");
        assert!(!session.is_player(client(2)), "a place taken by a replay");

        // The same message, said of another game, is not the one made either.
        let regamed = Packet::Hello {
            cookie,
            game: 2,
            handshake: handshake.clone(),
        };
        let reply = decode(gate.receive(&mut session, client(1), &regamed.encode(), now));
        assert!(!matches!(reply, Some(Packet::Accept { .. })), "{reply:?}");
        assert!(!session.is_player(client(1)));

        // The player's own, from where it was made for, still joins.
        let own = Packet::Hello {
            cookie,
            game: 0,
            handshake,
        };
        let reply = decode(gate.receive(&mut session, client(1), &own.encode(), now));
        assert!(matches!(reply, Some(Packet::Accept { .. })), "{reply:?}");
        assert!(session.is_player(client(1)));
        Ok(())
    }

    /// Seals `packet` on `channel` and passes it through the gate from `from`.
    fn send_sealed(
        gate: &mut Gate,
        session: &mut Session,
        (from, channel): (SocketAddr, &mut Channel),
        packet: &Packet,
        now: Instant,
    ) -> TestResult {
        let datagram = sealed(channel, packet)?;
        gate.receive(session, from, &datagram, now);
        Ok(())
    }

    /// What a player's bridge is told as it joins, and shows only over the sealed channel as
    /// it joins again: a router that gives the player another address in between, as many do,
    /// changes nothing of who they are.
    #[test]
    fn a_player_back_from_another_address_is_known_by_the_token_they_were_given() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&Config::default(), now)?;
        let mut session = Session::new();
        let introduce = |returning| Packet::Introduce {
            name: b3313_protocol::Name::new("Mario"),
            outfit: None,
            host_password: String::new(),
            returning,
        };
        let joined = join(&mut gate, &mut session, client(1), "", now);
        let (answer, mut first) = joined.map_err(|reply| format!("refused: {reply:?}"))?;
        let Packet::Welcome { token, .. } = answer else {
            return Err(format!("not welcomed: {answer:?}").into());
        };
        let link = (client(1), &mut first);
        send_sealed(&mut gate, &mut session, link, &introduce(None), now)?;

        let later = now + Duration::from_secs(3);
        let joined = join(&mut gate, &mut session, client(2), "", later);
        let (_, mut again) = joined.map_err(|reply| format!("refused: {reply:?}"))?;
        let link = (client(2), &mut again);
        let returning = introduce(Some(token));
        send_sealed(&mut gate, &mut session, link, &returning, later)?;

        let names: Vec<(SocketAddr, String)> = session
            .listing(later)
            .into_iter()
            .map(|listed| (listed.address, listed.name))
            .collect();
        assert_eq!(names, [(client(2), "Mario".to_owned())]);
        Ok(())
    }

    /// A sender's address is easy to forge. Packets sent under a player's that are not
    /// sealed under the player's channel must not use up what the player may send.
    #[test]
    fn a_flood_forged_under_a_players_address_does_not_cut_the_player_off() -> TestResult {
        let now = Instant::now();
        let mut gate = Gate::new(&Config::default(), now)?;
        let mut session = Session::new();
        let (_, mut channel) = join(&mut gate, &mut session, client(1), "", now)
            .map_err(|reply| format!("refused: {reply:?}"))?;

        let forged = Packet::Sealed {
            nonce: 9,
            sealed: vec![7; 40],
        }
        .encode();
        for _ in 0..500 {
            let answer = gate.receive(&mut session, client(1), &forged, now);
            assert_eq!(answer, Vec::<Vec<u8>>::new());
        }

        let ping = sealed(&mut channel, &Packet::Ping { id: 3 })?;
        let answer = gate.receive(&mut session, client(1), &ping, now);
        assert!(!answer.is_empty(), "the player's own packet is still heard");
        Ok(())
    }
}
