//! The encrypted channel between a bridge and the server.
//!
//! Both ends turn the session password into a key with Argon2id, using a salt the server picks for
//! each run, then run the Noise `NXpsk0` handshake with that key. Its first message only decrypts
//! with the right key, so the server learns of a wrong password at once. The server's reply
//! carries its own long-term public key and proves it holds the private half: the password says
//! who may join, and that key says which server was reached, since every player knows the
//! password and could otherwise pose as the server. The first message is bound to the cookie
//! the server gave the client's address (`Binding`), so it cannot be replayed from another.
//! Every packet afterwards is sealed with
//! ChaCha20-Poly1305 under an explicit nonce, because UDP loses and reorders packets, and a
//! window of recent nonces turns away replays.
//!
//! All the cryptography is the `snow` and `argon2` crates'; this module only wires them together.

use argon2::Argon2;
use snow::{Builder, HandshakeState, StatelessTransportState};
use std::fmt;
use std::str::FromStr;

/// The Noise protocol: a pre-shared key mixed in first, fresh X25519 keys on both sides, the
/// server's long-term key sent in its reply, and ChaCha20-Poly1305 with BLAKE2s.
///
/// There is one pattern and no way to ask for another: a server that offered a handshake
/// without its key would have to say so before anything is authenticated, and someone between
/// the two could then choose the weaker one for them.
const NOISE_PATTERN: &str = "Noise_NXpsk0_25519_ChaChaPoly_BLAKE2s";
pub const SALT_SIZE: usize = 16;
pub type Salt = [u8; SALT_SIZE];
/// The key Argon2id derives from the password, and Noise mixes in as its pre-shared key.
pub type Key = [u8; 32];
/// The authentication tag sealing adds to every packet.
pub const TAG_SIZE: usize = 16;
/// Room for either handshake message with its payload.
const HANDSHAKE_BUFFER: usize = 1024;
/// How many nonces below the newest a packet may arrive and still be opened.
const REPLAY_WINDOW: u64 = 64;

#[derive(Debug)]
pub struct SecureError(String);

impl fmt::Display for SecureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SecureError {}

impl From<snow::Error> for SecureError {
    fn from(error: snow::Error) -> Self {
        Self(format!("noise: {error}"))
    }
}

/// Turns the session password into the handshake key. Slow on purpose: tens of milliseconds and
/// 19 MiB per guess, so a recorded handshake cannot be brute-forced cheaply.
///
/// # Errors
/// Fails only if Argon2 rejects its own default parameters.
pub fn derive_key(password: &str, salt: &Salt) -> Result<Key, SecureError> {
    let mut key = [0; 32];
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|error| SecureError(format!("argon2: {error}")))?;
    Ok(key)
}

/// `N` bytes of the system's random numbers, the source keys are made from: for what must be
/// fresh and not guessed, such as a server's salt, which a hasher's seed is not made to be.
///
/// # Errors
/// Fails if the system gives no random numbers.
pub fn random_bytes<const N: usize>() -> Result<[u8; N], SecureError> {
    use snow::resolvers::{CryptoResolver as _, DefaultResolver};
    let mut random = DefaultResolver
        .resolve_rng()
        .ok_or_else(|| SecureError("the system gives no random numbers".to_owned()))?;
    let mut bytes = [0; N];
    random.try_fill_bytes(&mut bytes)?;
    Ok(bytes)
}

/// A secret key for `MacKey::mac`: a keyed hash that only its holder can make or check, as
/// the server's cookies are.
///
/// Never shown: its `Debug` says nothing of it.
pub struct MacKey {
    key: [u8; 32],
    /// BLAKE2s, the hash the handshake already uses.
    hash: Box<dyn snow::types::Hash>,
}

impl fmt::Debug for MacKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MacKey(..)")
    }
}

impl MacKey {
    /// A new key, from the system's random numbers.
    ///
    /// # Errors
    /// Fails if the system gives no random numbers, or `snow` has no BLAKE2s.
    pub fn generate() -> Result<Self, SecureError> {
        use snow::params::HashChoice;
        use snow::resolvers::{CryptoResolver as _, DefaultResolver};
        let hash = DefaultResolver
            .resolve_hash(&HashChoice::Blake2s)
            .ok_or_else(|| SecureError("no BLAKE2s to make a keyed hash with".to_owned()))?;
        Ok(Self {
            key: random_bytes()?,
            hash,
        })
    }

    /// The first eight bytes of the HMAC-BLAKE2s of `data` under this key.
    pub fn mac(&mut self, data: &[u8]) -> u64 {
        let mut out = [0; 32];
        self.hash.hmac(&self.key, data, &mut out);
        let mut first = [0; 8];
        for (byte, from) in first.iter_mut().zip(out) {
            *byte = from;
        }
        u64::from_be_bytes(first)
    }
}

/// What a client's first handshake message is made for, and good for nothing else: the cookie
/// the server gave the client's address, and the game the client says it plays, both sent in
/// the clear beside the message in its `Hello`.
///
/// Both ends mix these into the handshake as its prologue, so the message decrypts only beside
/// the cookie it was made with. A cookie is the server's keyed hash of an address, and so a
/// message seen on the way and sent again from another address, which can only have that
/// address's own cookie, does not decrypt: whoever replays it joins nothing. Nor can the game
/// beside it be changed on the way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub cookie: u64,
    pub game: u8,
}

/// The words that begin every prologue, so that no other use of the same key and pattern can
/// be taken for a join.
const PROLOGUE_LABEL: &[u8] = b"B3313 join";

impl Binding {
    fn prologue(self) -> Vec<u8> {
        let mut prologue = PROLOGUE_LABEL.to_vec();
        prologue.extend_from_slice(&self.cookie.to_be_bytes());
        prologue.push(self.game);
        prologue
    }
}

/// A handshake under `key`, whose first message is made for `prologue` alone.
fn builder<'a>(key: &'a Key, prologue: &'a [u8]) -> Result<Builder<'a>, SecureError> {
    let params = NOISE_PATTERN
        .parse()
        .map_err(|error: snow::Error| SecureError(format!("noise pattern: {error}")))?;
    Ok(Builder::new(params).psk(0, key)?.prologue(prologue)?)
}

/// The size of either half of a server's key.
pub const KEY_SIZE: usize = 32;
/// The letters a key is written in: RFC 4648's base32, which has no two that look alike in
/// both cases.
const KEY_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
/// How many letters a key is written in: five bits a letter, the last one's low bits unused.
pub const KEY_TEXT_LENGTH: usize = (KEY_SIZE * 8).div_ceil(5);

/// Writes a key's bytes as letters.
fn key_text(bytes: &[u8; KEY_SIZE]) -> String {
    let mut text = String::with_capacity(KEY_TEXT_LENGTH);
    let mut bits = 0_u32;
    let mut count = 0_u32;
    let mut letter = |index: u32| {
        let letter = usize::try_from(index & 31)
            .ok()
            .and_then(|index| KEY_ALPHABET.get(index));
        text.push(char::from(letter.copied().unwrap_or(b'A')));
    };
    for &byte in bytes {
        bits = (bits << 8) | u32::from(byte);
        count += 8;
        while count >= 5 {
            count -= 5;
            letter(bits >> count);
        }
    }
    if count > 0 {
        letter(bits << (5 - count));
    }
    text
}

/// Reads a key's bytes from its letters, in either case, or returns `None` if they are not
/// exactly one key: a letter outside the alphabet, too few or too many, or unused bits set,
/// which no key is written with.
fn key_bytes(text: &str) -> Option<[u8; KEY_SIZE]> {
    if text.len() != KEY_TEXT_LENGTH {
        return None;
    }
    let mut bytes = [0; KEY_SIZE];
    let mut filled = bytes.iter_mut();
    let mut bits = 0_u32;
    let mut count = 0_u32;
    for letter in text.bytes() {
        let letter = letter.to_ascii_uppercase();
        let value = KEY_ALPHABET.iter().position(|&known| known == letter)?;
        bits = (bits << 5) | u32::try_from(value).ok()?;
        count += 5;
        if count >= 8 {
            count -= 8;
            *filled.next()? = u8::try_from((bits >> count) & 0xFF).ok()?;
        }
    }
    let unused = bits & ((1 << count) - 1);
    (unused == 0).then_some(bytes)
}

/// The public half of a server's key: what a player's bridge knows a server by, wherever the
/// server's address has moved to. Written as `KEY_TEXT_LENGTH` letters.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PublicKey([u8; KEY_SIZE]);

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&key_text(&self.0))
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({self})")
    }
}

impl FromStr for PublicKey {
    type Err = SecureError;

    fn from_str(text: &str) -> Result<Self, SecureError> {
        key_bytes(text).map(Self).ok_or_else(|| {
            SecureError(format!(
                "a server's key is {KEY_TEXT_LENGTH} letters and digits"
            ))
        })
    }
}

/// What separates a server's address from its key in a join code.
pub const JOIN_CODE_SEPARATOR: char = '#';

/// Writes the join code for the server at `address` with `key`: what its owner gives players.
#[must_use]
pub fn join_code(address: &str, key: &PublicKey) -> String {
    format!("{address}{JOIN_CODE_SEPARATOR}{key}")
}

/// Splits what a player gave as a server into its address and the key it must have: a join
/// code has both, and a plain address no key.
///
/// # Errors
/// Fails if there is a key and it is not one, so that a mistyped key is never taken for none.
pub fn split_join_code(server: &str) -> Result<(&str, Option<PublicKey>), SecureError> {
    match server.split_once(JOIN_CODE_SEPARATOR) {
        Some((address, key)) => Ok((address.trim(), Some(key.trim().parse()?))),
        None => Ok((server.trim(), None)),
    }
}

/// A server's long-term key, both halves. The private half is what makes a server that
/// server: whoever has it can pose as it, so it is kept in a file of its own and never shown.
#[derive(Clone)]
pub struct ServerKey {
    private: [u8; KEY_SIZE],
    public: PublicKey,
}

impl fmt::Debug for ServerKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerKey")
            .field("public", &self.public)
            .finish_non_exhaustive()
    }
}

/// Two keys are one server's if their public halves are: the private half is never compared,
/// which would take a time that tells of it.
impl PartialEq for ServerKey {
    fn eq(&self, other: &Self) -> bool {
        self.public == other.public
    }
}

impl Eq for ServerKey {}

impl ServerKey {
    /// Makes a new key, as a server does the first time it runs.
    ///
    /// # Errors
    /// Fails if the system gives no random numbers.
    pub fn generate() -> Result<Self, SecureError> {
        let pair = builder(&[0; 32], &[])?.generate_keypair()?;
        let private = <[u8; KEY_SIZE]>::try_from(pair.private.as_slice())
            .map_err(|_| SecureError("the new key has the wrong size".to_owned()))?;
        Self::from_private(private)
    }

    /// The key whose private half is `private`.
    ///
    /// The public half is found by running the handshake against itself and reading the key
    /// the client's side met, so that it is by construction the one players will see, and the
    /// curve's arithmetic stays `snow`'s.
    fn from_private(private: [u8; KEY_SIZE]) -> Result<Self, SecureError> {
        let psk = [0; 32];
        let binding = Binding { cookie: 0, game: 0 };
        let (initiator, hello) = Initiator::start(&psk, binding, &[])?;
        // Its public half is not known yet, and the responder reads only the private one.
        let mut key = Self {
            private,
            public: PublicKey([0; KEY_SIZE]),
        };
        let (responder, _) = Responder::accept(&psk, &key, binding, &hello)?;
        let (_, reply) = responder.finish(&[])?;
        let (_, _, public) = initiator.finish(&reply)?;
        key.public = public;
        Ok(key)
    }

    /// The public half, which players' bridges check.
    #[must_use]
    pub const fn public(&self) -> PublicKey {
        self.public
    }

    /// The private half as text, for the server's key file and nowhere else.
    #[must_use]
    pub fn private_text(&self) -> String {
        key_text(&self.private)
    }

    /// Reads a key back from `private_text`'s form, as a key file holds it.
    ///
    /// # Errors
    /// Fails if the text is not a key.
    pub fn from_private_text(text: &str) -> Result<Self, SecureError> {
        let private = key_bytes(text.trim())
            .ok_or_else(|| SecureError("this is not a server's key".to_owned()))?;
        Self::from_private(private)
    }
}

/// The size of a `Token`: far more than anyone could guess within the time it is honoured.
pub const TOKEN_SIZE: usize = 16;

/// A secret the server gives a player as they join, inside the handshake's encrypted reply,
/// and that player's bridge alone shows again, sealed, when it joins again after losing the
/// server: what tells the server it is the same player, wherever they now join from.
///
/// Never shown: its `Debug` says nothing of it, and two are compared in constant time, so that
/// how long a comparison took tells nothing of how much of a guess was right.
#[derive(Clone, Copy)]
pub struct Token([u8; TOKEN_SIZE]);

impl Token {
    /// A new token, from the system's random numbers.
    ///
    /// # Errors
    /// Fails if the system gives no random numbers.
    pub fn generate() -> Result<Self, SecureError> {
        random_bytes().map(Self)
    }

    /// The token as the wire carries it.
    #[must_use]
    pub(crate) const fn bytes(&self) -> &[u8; TOKEN_SIZE] {
        &self.0
    }

    /// The token the wire carried.
    #[must_use]
    pub(crate) const fn from_bytes(bytes: [u8; TOKEN_SIZE]) -> Self {
        Self(bytes)
    }
}

impl PartialEq for Token {
    fn eq(&self, other: &Self) -> bool {
        // Every byte is looked at whatever the first that differs: no early way out.
        let differences = self
            .0
            .iter()
            .zip(other.0)
            .fold(0, |seen, (mine, theirs)| seen | (mine ^ theirs));
        std::hint::black_box(differences) == 0
    }
}

impl Eq for Token {}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(..)")
    }
}

/// The client's half of a handshake in progress.
#[derive(Debug)]
pub struct Initiator(HandshakeState);

impl Initiator {
    /// Starts a handshake, returning the first message to send, which is made for `binding`
    /// alone and carries `payload` under the password's key: what the client says of the save
    /// its game plays (`joining::Claim`). A new cookie needs a new message.
    ///
    /// # Errors
    /// Fails if Noise cannot set up, which only a broken build would cause, or the payload is
    /// too large for one message.
    pub fn start(
        key: &Key,
        binding: Binding,
        payload: &[u8],
    ) -> Result<(Self, Vec<u8>), SecureError> {
        let prologue = binding.prologue();
        let mut state = builder(key, &prologue)?.build_initiator()?;
        let mut message = vec![0; HANDSHAKE_BUFFER];
        let length = state.write_message(payload, &mut message)?;
        message.truncate(length);
        Ok((Self(state), message))
    }

    /// Completes the handshake with the server's reply, returning the channel, the payload the
    /// server sent with it, and the server's key, which the reply proved the server holds.
    /// Whether that is the server the player meant is the caller's to check.
    ///
    /// # Errors
    /// Fails if the reply was not made by a server holding the same password's key.
    pub fn finish(mut self, reply: &[u8]) -> Result<(Channel, Vec<u8>, PublicKey), SecureError> {
        let payload = self.read_reply(reply)?;
        let (channel, server) = self.into_channel()?;
        Ok((channel, payload, server))
    }

    /// Reads the server's reply, returning the payload the server sent with it; `into_channel`
    /// then completes the handshake.
    ///
    /// A reply that does not check out leaves the handshake as it was, for another to be read:
    /// a client that made a first message for each cookie it was given cannot tell which of
    /// them the server let in, and tries the reply with each. `snow` puts a handshake state
    /// back as it was after a message it refused from 0.10.2 on, the version this crate asks
    /// for at least.
    ///
    /// # Errors
    /// Fails, changing nothing, if the reply was not made by a server holding the same
    /// password's key, in answer to this handshake's first message.
    pub fn read_reply(&mut self, reply: &[u8]) -> Result<Vec<u8>, SecureError> {
        let mut payload = vec![0; HANDSHAKE_BUFFER];
        let length = self.0.read_message(reply, &mut payload)?;
        payload.truncate(length);
        Ok(payload)
    }

    /// The channel of a handshake whose reply `read_reply` has read, and the server's key,
    /// which the reply proved the server holds.
    ///
    /// # Errors
    /// Fails if no reply has been read.
    pub fn into_channel(self) -> Result<(Channel, PublicKey), SecureError> {
        let server = self
            .0
            .get_remote_static()
            .and_then(|key| <[u8; KEY_SIZE]>::try_from(key).ok())
            .map(PublicKey)
            .ok_or_else(|| SecureError("the server sent no key".to_owned()))?;
        let channel = Channel::new(self.0.into_stateless_transport_mode()?);
        Ok((channel, server))
    }
}

/// The server's half of a handshake whose first message checked out.
#[derive(Debug)]
pub struct Responder(HandshakeState);

impl Responder {
    /// Reads a client's first handshake message, as the server whose key is `server`, and
    /// returns what the message carried with it. `binding` is what came beside it: the
    /// cookie, which the caller has checked is the one given to the sender's address, and
    /// the game.
    ///
    /// # Errors
    /// Fails if the message is malformed, was made with another key, as with a wrong password,
    /// or was made for another binding, as one replayed from another address is.
    pub fn accept(
        key: &Key,
        server: &ServerKey,
        binding: Binding,
        message: &[u8],
    ) -> Result<(Self, Vec<u8>), SecureError> {
        let prologue = binding.prologue();
        let mut state = builder(key, &prologue)?
            .local_private_key(&server.private)?
            .build_responder()?;
        let mut payload = vec![0; HANDSHAKE_BUFFER];
        let length = state.read_message(message, &mut payload)?;
        payload.truncate(length);
        Ok((Self(state), payload))
    }

    /// Completes the handshake, returning the channel and the reply carrying `payload`.
    ///
    /// # Errors
    /// Fails if the payload is too large for one message.
    pub fn finish(mut self, payload: &[u8]) -> Result<(Channel, Vec<u8>), SecureError> {
        let mut reply = vec![0; HANDSHAKE_BUFFER];
        let length = self.0.write_message(payload, &mut reply)?;
        reply.truncate(length);
        Ok((Channel::new(self.0.into_stateless_transport_mode()?), reply))
    }
}

/// Remembers which recent nonces were opened, so a replayed packet is turned away.
#[derive(Clone, Copy, Debug, Default)]
struct ReplayWindow {
    newest: Option<u64>,
    /// Bit `n` is set if nonce `newest - n` was opened.
    seen: u64,
}

impl ReplayWindow {
    fn is_fresh(&self, nonce: u64) -> bool {
        match self.newest {
            None => true,
            Some(newest) if nonce > newest => true,
            Some(newest) => {
                let behind = newest - nonce;
                behind < REPLAY_WINDOW && self.seen & (1 << behind) == 0
            }
        }
    }

    fn mark(&mut self, nonce: u64) {
        match self.newest {
            Some(newest) if nonce <= newest => self.seen |= 1 << (newest - nonce),
            Some(newest) => {
                let ahead = nonce - newest;
                self.seen = if ahead < REPLAY_WINDOW {
                    (self.seen << ahead) | 1
                } else {
                    1
                };
                self.newest = Some(nonce);
            }
            None => {
                self.seen = 1;
                self.newest = Some(nonce);
            }
        }
    }
}

/// An established channel: seals what one end sends and opens what the other sent.
pub struct Channel {
    transport: StatelessTransportState,
    next_nonce: u64,
    window: ReplayWindow,
}

impl fmt::Debug for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Channel")
            .field("next_nonce", &self.next_nonce)
            .finish_non_exhaustive()
    }
}

impl Channel {
    fn new(transport: StatelessTransportState) -> Self {
        Self {
            transport,
            next_nonce: 0,
            window: ReplayWindow::default(),
        }
    }

    /// Encrypts and authenticates `plaintext`, returning the nonce to send with it.
    ///
    /// # Errors
    /// Fails if the plaintext is too large, or after 2^64 packets.
    pub fn seal(&mut self, plaintext: &[u8]) -> Result<(u64, Vec<u8>), SecureError> {
        let nonce = self.next_nonce;
        self.next_nonce = nonce
            .checked_add(1)
            .ok_or_else(|| SecureError("nonces used up".to_owned()))?;
        let mut sealed = vec![0; plaintext.len() + TAG_SIZE];
        let transport = &self.transport;
        let length = transport.write_message(nonce, plaintext, &mut sealed)?;
        sealed.truncate(length);
        Ok((nonce, sealed))
    }

    /// Decrypts a sealed packet, or returns `None` if it fails authentication, as a forged or
    /// tampered packet does, or repeats one already opened.
    pub fn open(&mut self, nonce: u64, sealed: &[u8]) -> Option<Vec<u8>> {
        if !self.window.is_fresh(nonce) {
            return None;
        }
        let mut plaintext = vec![0; sealed.len()];
        let length = self
            .transport
            .read_message(nonce, sealed, &mut plaintext)
            .ok()?;
        // Only an authentic packet may move the window.
        self.window.mark(nonce);
        plaintext.truncate(length);
        Some(plaintext)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Binding, Channel, Initiator, KEY_TEXT_LENGTH, Key, MacKey, PublicKey, REPLAY_WINDOW,
        ReplayWindow, Responder, SecureError, ServerKey, Token, derive_key, join_code,
        random_bytes, split_join_code,
    };
    use proptest::prelude::{prop_assert_eq, proptest};
    use std::collections::BTreeSet;

    proptest! {
        /// Whatever order nonces come in, and however far apart, each is opened once, and none
        /// further behind the newest than the window reaches.
        #[test]
        fn each_nonce_in_the_windows_reach_is_opened_once(
            steps in proptest::collection::vec((0_u64..200, 0_u64..90), 1..300),
        ) {
            let (mut window, mut opened) = (ReplayWindow::default(), BTreeSet::new());
            let mut newest = 0;
            for (ahead, behind) in steps {
                // About where the newest is, or a jump ahead of it.
                let nonce = (newest + ahead / 20 * (ahead % 20)).saturating_sub(behind);
                let is_in_reach = opened.is_empty() || nonce + REPLAY_WINDOW > newest;
                let is_due = is_in_reach && !opened.contains(&nonce);
                prop_assert_eq!(window.is_fresh(nonce), is_due, "{} after {}", nonce, newest);
                if is_due {
                    window.mark(nonce);
                    opened.insert(nonce);
                    newest = newest.max(nonce);
                }
            }
        }
    }

    const SALT: [u8; 16] = [7; 16];
    /// What the tests' first messages are made for, as a client that was given cookie 41 and
    /// plays game 2 makes them.
    const BOUND: Binding = Binding {
        cookie: 41,
        game: 2,
    };

    /// A handshake between two keys, as a client and server with these passwords would run it.
    fn connect(client: &Key, server: &Key) -> Result<(Channel, Channel, Vec<u8>), SecureError> {
        let (initiator, hello) = Initiator::start(client, BOUND, &[])?;
        let (responder, _) = Responder::accept(server, &ServerKey::generate()?, BOUND, &hello)?;
        let (server_channel, reply) = responder.finish(b"welcome")?;
        let (client_channel, payload, _) = initiator.finish(&reply)?;
        Ok((client_channel, server_channel, payload))
    }

    #[test]
    fn the_first_message_carries_what_the_client_says() -> Result<(), SecureError> {
        let key = derive_key("hunter2", &SALT)?;
        let server = ServerKey::generate()?;
        for said in [&b""[..], b"\x03\x00\x00\x00\x00\x00\x00\x00\x07"] {
            let (initiator, hello) = Initiator::start(&key, BOUND, said)?;
            let (responder, heard) = Responder::accept(&key, &server, BOUND, &hello)?;
            assert_eq!(heard, said);
            let (_, reply) = responder.finish(b"welcome")?;
            let (_, payload, met) = initiator.finish(&reply)?;
            assert_eq!(
                (payload.as_slice(), met),
                (&b"welcome"[..], server.public())
            );
        }
        // Under the password's key: with another, it is not read at all.
        let wrong = derive_key("hunter3", &SALT)?;
        let (_, hello) = Initiator::start(&wrong, BOUND, b"\x01")?;
        assert!(Responder::accept(&key, &server, BOUND, &hello).is_err());
        Ok(())
    }

    /// A first message seen on the way is worth nothing beside another cookie, as whoever sends
    /// it again from another address has, or beside another game.
    #[test]
    fn a_first_message_is_read_only_beside_what_it_was_made_for() -> Result<(), SecureError> {
        let key = derive_key("hunter2", &SALT)?;
        let server = ServerKey::generate()?;
        let (_, hello) = Initiator::start(&key, BOUND, b"\x02")?;
        let elsewhere = Binding {
            cookie: BOUND.cookie ^ 4,
            ..BOUND
        };
        let other_game = Binding { game: 3, ..BOUND };
        for binding in [elsewhere, other_game] {
            let read = Responder::accept(&key, &server, binding, &hello);
            assert!(read.is_err(), "read beside {binding:?}");
        }
        assert!(Responder::accept(&key, &server, BOUND, &hello).is_ok());
        Ok(())
    }

    /// A client that made a first message for each of two cookies tries the server's reply
    /// with each: a reply to the other message, or one that is no reply at all, must leave the
    /// handshake able to read its own.
    #[test]
    fn a_reply_to_another_first_message_leaves_the_handshake_to_read_its_own()
    -> Result<(), SecureError> {
        let key = derive_key("hunter2", &SALT)?;
        let server = ServerKey::generate()?;
        let (mut mine, hello) = Initiator::start(&key, BOUND, &[])?;
        let elsewhere = Binding {
            cookie: BOUND.cookie ^ 4,
            ..BOUND
        };
        let (_, other_hello) = Initiator::start(&key, elsewhere, &[])?;
        let (_, other_reply) = Responder::accept(&key, &server, elsewhere, &other_hello)?
            .0
            .finish(b"theirs")?;
        assert!(mine.read_reply(&other_reply).is_err());
        assert!(mine.read_reply(b"not a reply").is_err());

        let (mut server_channel, reply) = Responder::accept(&key, &server, BOUND, &hello)?
            .0
            .finish(b"mine")?;
        assert_eq!(mine.read_reply(&reply)?, b"mine");
        let (mut client_channel, met) = mine.into_channel()?;
        assert_eq!(met, server.public());
        let (nonce, sealed) = client_channel.seal(b"hello")?;
        assert_eq!(server_channel.open(nonce, &sealed), Some(b"hello".to_vec()));
        Ok(())
    }

    /// The key a client meets at a server that has `server`, both with one password.
    fn key_met(server: &ServerKey) -> Result<PublicKey, SecureError> {
        let key = derive_key("hunter2", &SALT)?;
        let (initiator, hello) = Initiator::start(&key, BOUND, &[])?;
        let (_, reply) = Responder::accept(&key, server, BOUND, &hello)?
            .0
            .finish(b"")?;
        let (_, _, met) = initiator.finish(&reply)?;
        Ok(met)
    }

    #[test]
    fn a_client_meets_the_servers_own_key_and_no_other_servers() -> Result<(), SecureError> {
        let server = ServerKey::generate()?;
        assert_eq!(key_met(&server)?, server.public());
        assert_eq!(key_met(&server)?, server.public(), "the same at every join");
        // Another server, though it has the password, is seen to be another.
        let impostor = ServerKey::generate()?;
        assert_ne!(key_met(&impostor)?, server.public());
        Ok(())
    }

    #[test]
    fn a_key_read_back_from_its_file_is_the_same_server() -> Result<(), SecureError> {
        let server = ServerKey::generate()?;
        let kept = server.private_text();
        let restored = ServerKey::from_private_text(&format!("{kept}\n"))?;
        assert_eq!(restored.public(), server.public());
        assert_eq!(key_met(&restored)?, server.public());
        assert!(!format!("{server:?}").contains(&kept), "shown in a log");
        assert!(ServerKey::from_private_text("not a key").is_err());
        Ok(())
    }

    #[test]
    fn tokens_are_unlike_each_other_and_never_shown() -> Result<(), SecureError> {
        let tokens: Result<Vec<Token>, _> = (0..64).map(|_| Token::generate()).collect();
        let tokens = tokens?;
        for (index, token) in tokens.iter().enumerate() {
            let alike = tokens.iter().filter(|other| *other == token).count();
            assert_eq!(alike, 1, "token {index} drawn twice");
        }
        let token = tokens.first().copied().ok_or(SecureError(String::new()))?;
        assert_eq!(Token::from_bytes(*token.bytes()), token);
        // One byte off is another token, wherever the byte is.
        for at in 0..super::TOKEN_SIZE {
            let mut bytes = *token.bytes();
            if let Some(byte) = bytes.get_mut(at) {
                *byte ^= 1;
            }
            assert_ne!(Token::from_bytes(bytes), token, "byte {at}");
        }
        // Nothing of it in a log line, nor in a packet's, which shows its fields.
        assert_eq!(format!("{token:?}"), "Token(..)");
        Ok(())
    }

    /// A keyed hash is the same for the same key and data, and another for other data or
    /// another key; the key is never shown.
    #[test]
    fn a_keyed_hash_depends_on_its_key_and_its_data() -> Result<(), SecureError> {
        let (mut key, mut other) = (MacKey::generate()?, MacKey::generate()?);
        let data = b"203.0.113.9 50000 7";
        assert_eq!(key.mac(data), key.mac(data));
        assert_ne!(key.mac(data), key.mac(b"203.0.113.9 50000 8"));
        assert_ne!(key.mac(data), other.mac(data));
        assert_eq!(format!("{key:?}"), "MacKey(..)");
        let salts: Result<Vec<[u8; 16]>, _> = (0..8).map(|_| random_bytes()).collect();
        let salts = salts?;
        assert!(
            salts
                .iter()
                .enumerate()
                .all(|(at, salt)| { salts.iter().skip(at + 1).all(|later| later != salt) })
        );
        Ok(())
    }

    #[test]
    fn a_public_key_is_read_from_its_text_and_from_nothing_else() -> Result<(), SecureError> {
        let key = ServerKey::generate()?.public();
        let text = key.to_string();
        assert_eq!(text.len(), KEY_TEXT_LENGTH);
        assert_eq!(text.parse::<PublicKey>()?, key);
        assert_eq!(text.to_lowercase().parse::<PublicKey>()?, key);

        let cut = text.get(1..).unwrap_or_default();
        assert!(cut.parse::<PublicKey>().is_err(), "too short");
        assert!(format!("{text}A").parse::<PublicKey>().is_err(), "too long");
        assert!(
            format!("1{cut}").parse::<PublicKey>().is_err(),
            "no such letter"
        );
        // The last letter carries one bit of the key and four that no key sets: two texts
        // must never be read as one key.
        let all_ones = "7".repeat(KEY_TEXT_LENGTH);
        assert!(all_ones.parse::<PublicKey>().is_err(), "unused bits set");
        Ok(())
    }

    #[test]
    fn a_join_code_gives_the_address_and_the_key() -> Result<(), SecureError> {
        let key = ServerKey::generate()?.public();
        let code = join_code("play.example:7777", &key);
        assert_eq!(split_join_code(&code)?, ("play.example:7777", Some(key)));
        assert_eq!(split_join_code(" [::1]:7777 ")?, ("[::1]:7777", None));
        // A key that is not one is an error, never a join with no key to check.
        assert!(split_join_code("play.example:7777#oops").is_err());
        assert!(split_join_code("play.example:7777#").is_err());
        Ok(())
    }

    #[test]
    fn the_same_password_connects_and_carries_the_payload() -> Result<(), SecureError> {
        let key = derive_key("hunter2", &SALT)?;
        let (mut client, mut server, payload) = connect(&key, &key)?;
        assert_eq!(payload, b"welcome");

        let (nonce, sealed) = client.seal(b"state")?;
        assert_ne!(sealed.get(..5), Some(&b"state"[..]), "sent in the clear");
        assert_eq!(server.open(nonce, &sealed), Some(b"state".to_vec()));
        let (nonce, sealed) = server.seal(b"snapshot")?;
        assert_eq!(client.open(nonce, &sealed), Some(b"snapshot".to_vec()));
        Ok(())
    }

    #[test]
    fn a_wrong_password_is_caught_by_the_first_message() -> Result<(), SecureError> {
        let right = derive_key("hunter2", &SALT)?;
        let wrong = derive_key("hunter3", &SALT)?;
        let (_, hello) = Initiator::start(&wrong, BOUND, &[])?;
        assert!(Responder::accept(&right, &ServerKey::generate()?, BOUND, &hello).is_err());
        // The salt matters as much as the password.
        assert_ne!(derive_key("hunter2", &[8; 16])?, right);
        Ok(())
    }

    #[test]
    fn tampered_replayed_and_forged_packets_are_turned_away() -> Result<(), SecureError> {
        let key = derive_key("", &SALT)?;
        let (mut client, mut server, _) = connect(&key, &key)?;
        let (nonce, sealed) = client.seal(b"state")?;

        let mut tampered = sealed.clone();
        if let Some(byte) = tampered.first_mut() {
            *byte ^= 1;
        }
        assert_eq!(server.open(nonce, &tampered), None);
        // The same packet presented under another nonce.
        assert_eq!(server.open(nonce + 1, &sealed), None);
        assert!(server.open(nonce, &sealed).is_some());
        assert_eq!(server.open(nonce, &sealed), None, "replayed");

        // A packet sealed on another session with the same password does not open here.
        let (mut stranger, _, _) = connect(&key, &key)?;
        let (nonce, forged) = stranger.seal(b"state")?;
        assert_eq!(server.open(nonce, &forged), None);
        Ok(())
    }

    #[test]
    fn late_packets_open_once_within_the_window() -> Result<(), SecureError> {
        let key = derive_key("", &SALT)?;
        let (mut client, mut server, _) = connect(&key, &key)?;
        let sealed: Vec<(u64, Vec<u8>)> = (0..100)
            .map(|_| client.seal(b"x"))
            .collect::<Result<_, _>>()?;
        let open = |server: &mut Channel, index: usize| {
            sealed
                .get(index)
                .and_then(|(nonce, packet)| server.open(*nonce, packet))
                .is_some()
        };

        assert!(open(&mut server, 99));
        assert!(open(&mut server, 50), "late but inside the window");
        assert!(!open(&mut server, 50), "a second time");
        assert!(!open(&mut server, 20), "too late");
        assert!(open(&mut server, 98));
        Ok(())
    }

    /// What was opened stays opened as newer packets arrive: the record of it moves along
    /// with the newest, and is not begun again.
    #[test]
    fn a_packet_cannot_be_replayed_after_newer_ones_arrived() -> Result<(), SecureError> {
        let key = derive_key("", &SALT)?;
        let (mut client, mut server, _) = connect(&key, &key)?;
        let sealed: Vec<(u64, Vec<u8>)> = (0..300)
            .map(|_| client.seal(b"x"))
            .collect::<Result<_, _>>()?;
        let open = |server: &mut Channel, index: usize| {
            sealed
                .get(index)
                .and_then(|(nonce, packet)| server.open(*nonce, packet))
                .is_some()
        };

        for index in 0..3 {
            assert!(open(&mut server, index), "in order: {index}");
        }
        assert!(!open(&mut server, 0) && !open(&mut server, 1), "replayed");
        // One that was skipped is still new, once.
        assert!(open(&mut server, 10));
        assert!(open(&mut server, 5) && !open(&mut server, 5));
        assert!(!open(&mut server, 2), "replayed after the window moved");
        // The newest leaps further than the window is wide: everything before it is too old.
        assert!(open(&mut server, 299));
        assert!(!open(&mut server, 10) && !open(&mut server, 11));
        assert!(open(&mut server, 298) && !open(&mut server, 298));
        Ok(())
    }
}
