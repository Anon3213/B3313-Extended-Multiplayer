//! The handshake that joins a server, or asks it what joining takes: the Hellos sent until it
//! answers, and the first handshake messages made for each Challenge's cookie.

use super::{
    Connection, HELLO_INTERVAL, OtherVersion, Playing, REFUSAL_SETTLES, WrongPassword, is_quiet,
    is_wrong_password,
};
use b3313_protocol::secure::{Binding, Channel, Initiator, Key, PublicKey, Salt, derive_key};
use b3313_protocol::{
    DecodeError, Features, MAX_DATAGRAM_SIZE, Opening, PROTOCOL_VERSION, Packet, RejectReason,
};
use std::collections::VecDeque;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::thread;
use std::time::{Duration, Instant};

/// A handshake carried through: the socket it was made on, the channel it made, what the
/// server's reply carried, and the server's key, which the reply proved.
pub(super) struct Shaken {
    pub(super) socket: UdpSocket,
    pub(super) channel: Channel,
    pub(super) payload: Vec<u8>,
    pub(super) met: PublicKey,
}

/// The most first handshake messages a join keeps. A cookie period that turns between two
/// Hellos in flight gives two cookies; more come only from an address that changed as it
/// joined, a server started again, or Challenges forged on the way.
const FIRST_MESSAGES_KEPT: usize = 4;

/// A first handshake message, made for the cookie and under the salt of a Challenge.
#[derive(Debug)]
struct FirstMessage {
    cookie: u64,
    salt: Salt,
    initiator: Initiator,
    message: Vec<u8>,
}

/// The first handshake messages a join has made, one for each Challenge's cookie, as one made
/// for another is refused. The newest is sent, but the server may have let in an earlier one,
/// whose Accept it then sends to whatever comes after: so the earlier ones are kept to read it.
#[derive(Debug, Default)]
struct FirstMessages {
    /// The password's key, made once the server's salt is known, and again if a restarted
    /// server sends another.
    derived: Option<(Salt, Key)>,
    /// Oldest first.
    made: VecDeque<FirstMessage>,
}

impl FirstMessages {
    /// The Hello that asks the server now, with the newest first message, or with none before
    /// a Challenge has come.
    fn hello(&self, game: u8) -> Packet {
        let newest = self.made.back();
        Packet::Hello {
            cookie: newest.map_or(0, |made| made.cookie),
            game,
            handshake: newest.map_or_default(|made| made.message.clone()),
        }
    }

    /// Whether a Hello has carried a first message, and with it a proof of the password.
    fn has_shown(&self) -> bool {
        !self.made.is_empty()
    }

    /// The Challenge the newest first message was made for, which the next Hello shows.
    fn newest(&self) -> Option<(u64, Salt)> {
        self.made.back().map(|made| (made.cookie, made.salt))
    }

    /// Takes a Challenge: the newest first message is then the one made for its cookie, which
    /// is made now unless it was before.
    fn challenged(
        &mut self,
        (cookie, salt): (u64, Salt),
        password: &str,
        playing: Playing,
    ) -> io::Result<()> {
        let is_it = |made: &FirstMessage| made.cookie == cookie && made.salt == salt;
        if let Some(made) = (self.made.iter().position(is_it)).and_then(|at| self.made.remove(at)) {
            self.made.push_back(made);
            return Ok(());
        }
        let key = match self.derived {
            Some((known, key)) if known == salt => key,
            _ => {
                // Argon2 runs here, once a salt: tens of milliseconds by design.
                let key = derive_key(password, &salt).map_err(io::Error::other)?;
                self.derived = Some((salt, key));
                key
            }
        };
        let binding = Binding {
            cookie,
            game: playing.game,
        };
        let opening = Opening {
            features: Features::OURS,
            claim: playing.claim,
        };
        let (initiator, message) =
            Initiator::start(&key, binding, &opening.encode()).map_err(io::Error::other)?;
        if self.made.len() >= FIRST_MESSAGES_KEPT {
            self.made.pop_front();
        }
        self.made.push_back(FirstMessage {
            cookie,
            salt,
            initiator,
            message,
        });
        Ok(())
    }

    /// Reads an Accept with the first message it answers, trying the newest first, and returns
    /// the channel, what the server's reply carried, and the server's key; or none if it
    /// answers none of them, which leaves every one as it was.
    ///
    /// # Errors
    /// Fails if the handshake cannot be completed with a reply it read, which only a broken
    /// build would cause.
    fn accepted(&mut self, reply: &[u8]) -> io::Result<Option<(Channel, Vec<u8>, PublicKey)>> {
        let mut newest_first = self.made.iter_mut().enumerate().rev();
        let read = newest_first.find_map(|(at, made)| {
            let payload = made.initiator.read_reply(reply).ok()?;
            Some((at, payload))
        });
        let Some((made, payload)) = read.and_then(|(at, payload)| {
            let made = self.made.remove(at)?;
            Some((made, payload))
        }) else {
            return Ok(None);
        };
        let (channel, met) = (made.initiator.into_channel())
            .map_err(|_| io::Error::other("the server's handshake did not check out"))?;
        Ok(Some((channel, payload, met)))
    }
}

impl Connection {
    /// Carries the handshake through with the server at `server`, saying what `playing`
    /// has to say, and returns what came of it for `join_unless` or `ask` to read.
    pub(super) fn shake_hands(
        server: SocketAddr,
        password: &str,
        playing: Playing,
        limit: Duration,
        go_on: &mut dyn FnMut() -> bool,
    ) -> io::Result<Shaken> {
        let game = playing.game;
        let local: SocketAddr = if server.is_ipv4() {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        } else {
            (Ipv6Addr::UNSPECIFIED, 0).into()
        };
        let socket = UdpSocket::bind(local)?;
        // A connected socket drops datagrams from anyone but the server.
        socket.connect(server)?;
        socket.set_read_timeout(Some(HELLO_INTERVAL))?;

        let deadline = Instant::now() + limit;
        let mut buffer = [0; MAX_DATAGRAM_SIZE + 1];
        let mut first = FirstMessages::default();
        // A refusal said outside the handshake, and when it came: see `REFUSAL_SETTLES`.
        let mut refused: Option<(io::Error, Instant)> = None;
        // Once the password was refused, the Challenge of the last first message shown. That
        // message is not shown again: a server counts each wrong password it is shown, and
        // stops answering an address that showed it a few. One made for a Challenge that came
        // after is shown once, as the refusal may have been forged for a forged Challenge; a
        // server counts a wrong password only for a cookie it gave, so that costs at most one
        // count for each real cookie. A refusal of the version stops nothing: it shows no
        // password, and the server's Challenge may yet come.
        let mut hushed: Option<Option<(u64, Salt)>> = None;
        while Instant::now() < deadline {
            // Asked every `HELLO_INTERVAL`, which is as long as a receive waits.
            if !go_on() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if refused
                .as_ref()
                .is_some_and(|(_, since)| since.elapsed() >= REFUSAL_SETTLES)
            {
                break;
            }
            let asked = Instant::now();
            if hushed.is_none_or(|last| last != first.newest()) {
                if hushed.is_some() {
                    hushed = Some(first.newest());
                }
                let hello = first.hello(game);
                // An error kept from an earlier send to a closed port may come back here too.
                if let Err(error) = socket.send(&hello.encode())
                    && !is_quiet(&error)
                {
                    return Err(error);
                }
            }
            let length = match socket.recv(&mut buffer) {
                Ok(length) => length,
                Err(error) if is_quiet(&error) => {
                    // A port nobody listens at is said at once, where a silent server is
                    // waited out: either way the next Hello goes an interval after this one.
                    thread::sleep(HELLO_INTERVAL.saturating_sub(asked.elapsed()));
                    continue;
                }
                Err(error) => return Err(error),
            };
            match Packet::decode(buffer.get(..length).unwrap_or_default()) {
                Ok(Packet::Challenge { cookie, salt }) => {
                    first.challenged((cookie, salt), password, playing)?;
                }
                // One that answers none of the first messages made here was not made by the
                // server, or answers one given up, and is not trusted: the server answers the
                // next Hello again.
                Ok(Packet::Accept { handshake: reply }) => {
                    if let Some((channel, payload, met)) = first.accepted(&reply)? {
                        return Ok(Shaken {
                            socket,
                            channel,
                            payload,
                            met,
                        });
                    }
                }
                // Only once a password was shown: no server refuses one before. Read in this
                // version's packets, it is told over a refusal of the version noted before,
                // which then was not the server's.
                Ok(Packet::Rejected(RejectReason::WrongPassword)) if first.has_shown() => {
                    hushed = Some(first.newest());
                    if !refused
                        .as_ref()
                        .is_some_and(|(error, _)| is_wrong_password(error))
                    {
                        let wrong = io::Error::new(io::ErrorKind::PermissionDenied, WrongPassword);
                        refused = Some((wrong, Instant::now()));
                    }
                }
                // A server of another version rejects in its own version's packets, which do
                // not decode here; their version number is what says so.
                Err(DecodeError::WrongVersion(theirs)) => {
                    let newer = theirs > PROTOCOL_VERSION;
                    let other = io::Error::other(OtherVersion { newer });
                    refused.get_or_insert((other, Instant::now()));
                }
                // Noise, or a late answer to an earlier Hello; keep asking.
                Ok(_) | Err(_) => {}
            }
        }
        Err(refused.map_or_else(
            || io::Error::new(io::ErrorKind::TimedOut, "the server did not answer"),
            |(error, _)| error,
        ))
    }
}
