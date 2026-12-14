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
mod tests;
