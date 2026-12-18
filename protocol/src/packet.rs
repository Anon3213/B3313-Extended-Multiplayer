//! The packets and messages themselves, and how each is written and read.

use std::fmt;

use crate::{
    Ack, ChatLine, Coin, FROM_SERVER, Feature, Features, GameSettings, HELLO_MIN_SIZE, Hit,
    HitKind, Hurt, Interaction, KIND_ACCEPT, KIND_ACKS, KIND_ALIVE, KIND_BYE, KIND_CHALLENGE,
    KIND_COINS, KIND_COINS_COLLECTED, KIND_HELLO, KIND_HITS, KIND_HURTS, KIND_INTERACTIONS,
    KIND_INTRODUCE, KIND_MODE, KIND_OBJECT_UPDATES, KIND_OBJECTS, KIND_OFFER_WORLD, KIND_PING,
    KIND_PINGED, KIND_PONG, KIND_PROGRESS, KIND_REACHED, KIND_REJECTED, KIND_REMOVED, KIND_ROSTER,
    KIND_RULES, KIND_SAID, KIND_SAY, KIND_SEALED, KIND_SESSION_PROGRESS, KIND_SETTINGS,
    KIND_SNAPSHOT, KIND_STARS, KIND_STATE, KIND_TERMS, KIND_TIMER, KIND_WEAR, KIND_WELCOME,
    KIND_WORLD, MAGIC, MAX_COINS_PER_PACKET, MAX_GONE_CHILDREN, MAX_HITS_PER_PACKET,
    MAX_INTERACTIONS_PER_PACKET, MAX_LINES_PER_PACKET, MAX_LIVE_CHILDREN, MAX_OBJECTS_PER_PACKET,
    MAX_PACKET_SIZE, MAX_STARS_PER_PACKET, Message, ModMessage, Mode, NO_LIVE_CHILDREN, NO_OUTFIT,
    Name, ObjectSet, ObjectState, ObjectUpdate, OfferMessage, Outfit, PROTOCOL_VERSION, Ping,
    PlayerId, PlayerState, PlayerUpdate, Progress, Reader, RejectReason, RemoveReason, RosterEntry,
    Rules, SESSION_SIZE, StarNews, Stream, Terms, Timer, WorldInputs, chat, mode, mods, offers,
    secure, stars, timer,
};

/// Writes a `Hello` after the packet's header.
fn encode_hello(out: &mut Vec<u8>, cookie: u64, game: u8, handshake: &[u8]) {
    out.push(KIND_HELLO);
    out.extend_from_slice(&cookie.to_be_bytes());
    out.push(game);
    // A handshake message is far under 255 bytes; a longer one is cut, and fails.
    let handshake = handshake.get(..usize::from(u8::MAX)).unwrap_or(handshake);
    out.push(u8::try_from(handshake.len()).unwrap_or(u8::MAX));
    out.extend_from_slice(handshake);
    out.resize(out.len().max(HELLO_MIN_SIZE), 0);
}

/// A packet's kind, as the outer layer sees it: only these travel unencrypted.
#[must_use]
pub const fn is_unsealed_kind(packet: &Packet) -> bool {
    matches!(
        packet,
        Packet::Hello { .. }
            | Packet::Challenge { .. }
            | Packet::Accept { .. }
            | Packet::Rejected(_)
            | Packet::Sealed { .. }
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Packet {
    /// Client asks to join; sent again until answered. The first carries cookie 0 and no
    /// handshake, and the server answers with a `Challenge`; the next carries that cookie, proving
    /// the client receives at its address, and the first handshake message. Padded to the size of
    /// a `Challenge`, so the server never answers a stranger with more than it got.
    Hello {
        cookie: u64,
        /// The version of B3313 the client's game is, as `game` numbers them, or 0 if it is
        /// not known. In the clear, as the cookie is: it is no secret.
        game: u8,
        handshake: Vec<u8>,
    },
    /// The cookie for the client's address, to send back, and the salt for the password's key.
    Challenge {
        cookie: u64,
        salt: secure::Salt,
    },
    /// The server's handshake reply, whose payload is the encoded `Welcome` or `Rejected`, or
    /// the `Terms` for a client that asked them.
    Accept {
        handshake: Vec<u8>,
    },
    /// Inside an `Accept`, to a client that asked (`Claim::Ask`) and is not let in by it:
    /// what the session of its game asks of whoever joins.
    Terms(Terms),
    /// Every datagram after the handshake: a bundle of messages (`bundle`), encrypted and
    /// authenticated under `nonce`.
    Sealed {
        nonce: u64,
        sealed: Vec<u8>,
    },
    /// Inside an `Accept`: the client's number in the session, the token that its bridge
    /// shows (`Introduce`'s `returning`) when it joins again after losing the server, which
    /// the handshake's encryption keeps from anyone else, and what the server can do.
    Welcome {
        player: PlayerId,
        token: secure::Token,
        features: Features,
    },
    Rejected(RejectReason),
    /// Client's latest state. A higher `sequence` replaces a lower one, so late packets are ignored.
    State {
        sequence: u32,
        state: PlayerState,
    },
    /// Who else is in the session, and the latest state of those the receiver needs now: players
    /// in its level and area every tick, others now and then. A player not in `present` is not
    /// to be shown: gone, or away, as at a menu.
    Snapshot {
        tick: u32,
        /// One bit per player, `1 << id`.
        present: u16,
        players: Vec<PlayerUpdate>,
    },
    /// Client is leaving the session. `returning` if only this connection is, as before a
    /// bridge joins again, so that the server keeps the player's name and role for their
    /// token; otherwise the player leaves for good, and both are free at once.
    Bye {
        returning: bool,
    },
    /// Client has no state to send in this send slot, but is still in the session. It uses up
    /// a `sequence` number like a `State`, so the numbers keep counting send slots.
    Alive {
        sequence: u32,
        /// Whether the game has no Mario to show at all: it is at a menu or the title
        /// screen, or has stopped running, as one that crashed has. The others then stop
        /// showing this player. Not so for a game that is only paused, whose Mario stands
        /// where he was.
        away: bool,
    },
    /// Client's world, offered until the session has one; only the world owner's, the player
    /// longest in the session, is taken.
    OfferWorld(Box<WorldInputs>),
    /// The session's world, which every player generates levels from. Resent while players stay.
    World(Box<WorldInputs>),
    /// Client asks for a `Pong` with the same `id`, to time the round trip.
    Ping {
        id: u32,
    },
    Pong {
        id: u32,
    },
    /// Client's attacks that landed, oldest first; each is sent until acknowledged.
    Hits(Vec<Hit>),
    /// Attacks on the client accepted by the server, oldest first; each is sent until
    /// acknowledged.
    Hurts(Vec<Hurt>),
    /// The receiver is out of the session, and why. Sent sealed, so only the server can send it.
    Removed(RemoveReason),
    /// Client's synced objects in its level and area: states of those the server gave it to run,
    /// at most `MAX_OBJECTS_PER_PACKET`, which of the area's numbered objects are gone in its game,
    /// and the spawned enemies it ran that have just gone, at most `MAX_GONE_CHILDREN`.
    /// `sequence` is the send slot the states were read in, the one its `State` went under, so
    /// other bridges can place them in time beside its player.
    Objects {
        level: i16,
        area: u8,
        sequence: u32,
        gone: ObjectSet,
        gone_children: Vec<u16>,
        states: Vec<ObjectState>,
    },
    /// For the receiver's level and area: the numbered objects it runs for everyone, those their
    /// owners report gone, and the newest states from other owners that it has not been sent yet.
    ///
    /// `children` is every spawned enemy alive there, as the games that run them last said: the
    /// whole list, so a lost packet is made good by the next. The receiver's game removes its
    /// copy of another game's enemy that is not in it. It is sent when it changes and with each
    /// refresh, and not at all while there are more than `MAX_LIVE_CHILDREN`.
    ObjectUpdates {
        level: i16,
        area: u8,
        owned: ObjectSet,
        gone: ObjectSet,
        children: Option<Vec<u16>>,
        states: Vec<ObjectUpdate>,
    },
    /// Objects other players' games run that the client's Mario attacked or picked up, oldest
    /// first: its game runs each itself from then on, and asks to be its owner.
    Interactions(Vec<Interaction>),
    /// Everything client's game got during the session: stars, keys, cap switches and doors. Sent
    /// whenever it grows, and now and then in case one was lost.
    Progress(Box<Progress>),
    /// Everything every player got during the session, for the receiver's game to add to its save.
    /// Sent whenever it grows, and now and then.
    SessionProgress(Box<Progress>),
    /// Coins client's Mario collected, oldest first.
    Coins(Vec<Coin>),
    /// Coins other players in the receiver's level collected, accepted by the server.
    CoinsCollected(Vec<Coin>),
    /// Client's name and outfit, if its player chose them, and the host password, if it has
    /// one; sent until a `Roster` lists the client. `returning` is the token its bridge was
    /// given by the server last joined, if it is joining again: with it, the client is the
    /// player who had that token, and has their name and role back.
    Introduce {
        name: Option<Name>,
        outfit: Option<Outfit>,
        host_password: String,
        returning: Option<secure::Token>,
    },
    /// Everyone in the session, with their roles, outfits and names.
    Roster(Vec<RosterEntry>),
    /// The outfit the client's player now chooses to wear; sent until a `Roster` shows it.
    Wear(Outfit),
    /// Something the client's player typed; sent under one `id` until acknowledged.
    Say {
        id: u16,
        text: Message,
    },
    /// Chat lines for the receiver, oldest first; each is sent until acknowledged.
    Said(Vec<ChatLine>),
    /// How far the sender has taken the events of each stream named, so the receiver stops
    /// sending those again. Sent in answer to every packet of a stream.
    Acks(Vec<Ack>),
    /// The session's rules, whole: sent as a player joins and whenever they change, and again
    /// now and then, as the roster is. The receiver's bridge obeys them.
    Rules(Rules),
    /// A player in the receiver's level marked their place (`/ping`), where the server last had
    /// them. Sent in a few packets running, each with the same id.
    Pinged(Ping),
    /// The game played within the session, whole, or that none is: sent as a player joins,
    /// whenever it changes, and again now and then, as the rules are. The receiver's bridge
    /// obeys it.
    Mode(Option<Mode>),
    /// Stars the client's game came to know of, oldest first: each its Mario collected, and
    /// those its game placed in an area it loaded. Each is sent until acknowledged, at most
    /// `MAX_STARS_PER_PACKET` in a packet.
    Stars(Vec<StarNews>),
    /// The client's game arrived in this level and area by a warp of its bridge's that found
    /// its own way in, as a game's trip there would: so a warp can take players there. Sent
    /// once, as it arrives; one lost is made good by the next warp there.
    Reached {
        level: i16,
        area: u8,
    },
    /// The session's timer and each player's stars since it was last reset, whole: sent as a
    /// player joins, whenever either changes, and again now and then, as the rules are.
    Timer(Timer),
    /// What the recompiled game's mods share, between a player's program and the server only if
    /// both listed `Feature::Mods` (`mods`).
    Mods(ModMessage),
    /// Of the mods a server offers, only between it and a player's program that asked its
    /// terms, over the channel of that asking (`offers`).
    Offers(OfferMessage),
    /// The session's game settings, whole: sent as a player joins and whenever they change, to
    /// a program that listed `Feature::Settings`, whose bridge hands them to its game.
    Settings(GameSettings),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    NotOurs,
    WrongVersion(u8),
    Malformed,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotOurs => f.write_str("not a B3313 packet"),
            Self::WrongVersion(version) => write!(f, "protocol version {version}"),
            Self::Malformed => f.write_str("malformed packet"),
        }
    }
}

impl std::error::Error for DecodeError {}

impl Packet {
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(MAX_PACKET_SIZE);
        out.extend_from_slice(&MAGIC);
        out.push(PROTOCOL_VERSION);
        self.encode_message(&mut out);
        out
    }

    /// Writes the packet's kind and fields: the packet less its `MAGIC` and version, as a
    /// bundle carries it.
    pub(crate) fn encode_message(&self, out: &mut Vec<u8>) {
        match self {
            Self::Hello { .. }
            | Self::Challenge { .. }
            | Self::Accept { .. }
            | Self::Sealed { .. }
            | Self::Welcome { .. }
            | Self::Terms(_)
            | Self::Rejected(_) => self.encode_joining(out),
            Self::State { sequence, state } => {
                out.push(KIND_STATE);
                out.extend_from_slice(&sequence.to_be_bytes());
                out.extend_from_slice(state);
            }
            Self::Snapshot {
                tick,
                present,
                players,
            } => encode_snapshot(out, *tick, *present, players),
            Self::Bye { returning } => out.extend_from_slice(&[KIND_BYE, u8::from(*returning)]),
            Self::Alive { sequence, away } => {
                out.push(KIND_ALIVE);
                out.extend_from_slice(&sequence.to_be_bytes());
                out.push(u8::from(*away));
            }
            Self::OfferWorld(world) => {
                out.push(KIND_OFFER_WORLD);
                out.extend_from_slice(world.as_slice());
            }
            Self::World(world) => {
                out.push(KIND_WORLD);
                out.extend_from_slice(world.as_slice());
            }
            Self::Ping { id } => {
                out.push(KIND_PING);
                out.extend_from_slice(&id.to_be_bytes());
            }
            Self::Pong { id } => {
                out.push(KIND_PONG);
                out.extend_from_slice(&id.to_be_bytes());
            }
            Self::Hits(hits) => {
                out.push(KIND_HITS);
                let records = hits.iter().map(|hit| (hit.target, hit.kind, hit.id));
                encode_attacks(out, records);
            }
            Self::Hurts(hurts) => {
                out.push(KIND_HURTS);
                let records = hurts.iter().map(|hurt| (hurt.attacker, hurt.kind, hurt.id));
                encode_attacks(out, records);
            }
            Self::Removed(reason) => out.extend_from_slice(&[KIND_REMOVED, reason.code()]),
            Self::Objects { .. } | Self::ObjectUpdates { .. } => self.encode_objects(out),
            Self::Interactions(list) => encode_interactions(out, list),
            Self::Progress(progress) => {
                out.push(KIND_PROGRESS);
                out.extend_from_slice(progress.bytes());
            }
            Self::SessionProgress(progress) => {
                out.push(KIND_SESSION_PROGRESS);
                out.extend_from_slice(progress.bytes());
            }
            Self::Coins(coins) => encode_coins(out, KIND_COINS, coins),
            Self::CoinsCollected(coins) => encode_coins(out, KIND_COINS_COLLECTED, coins),
            Self::Introduce { .. } | Self::Roster(_) | Self::Say { .. } | Self::Said(_) => {
                self.encode_people(out);
            }
            Self::Wear(outfit) => out.extend_from_slice(&[KIND_WEAR, outfit.code()]),
            Self::Acks(acks) => encode_acks(out, acks),
            Self::Rules(rules) => out.extend_from_slice(&[KIND_RULES, rules.bits()]),
            Self::Pinged(ping) => encode_ping(out, ping),
            Self::Mode(mode) => {
                out.push(KIND_MODE);
                mode::encode(out, mode.as_ref());
            }
            Self::Stars(list) => {
                // The rest wait for the next packet, so that every packet decodes.
                let list = list.get(..MAX_STARS_PER_PACKET).unwrap_or(list);
                out.push(KIND_STARS);
                out.push(u8::try_from(list.len()).unwrap_or(0));
                for news in list {
                    stars::encode(out, news);
                }
            }
            Self::Reached { level, area } => {
                out.push(KIND_REACHED);
                out.extend_from_slice(&level.to_be_bytes());
                out.push(*area);
            }
            Self::Timer(timer) => {
                out.push(KIND_TIMER);
                timer::encode(out, timer);
            }
            Self::Mods(message) => message.encode(out),
            Self::Settings(settings) => {
                let [flags, knockback] = settings.encode();
                out.extend_from_slice(&[KIND_SETTINGS, flags, knockback]);
            }
            Self::Offers(message) => message.encode(out),
        }
    }

    /// The feature this message belongs to, which only a peer that listed it is sent, or none
    /// for a message every program of this protocol version reads.
    #[must_use]
    pub const fn feature(&self) -> Option<Feature> {
        match self {
            Self::Hello { .. }
            | Self::Challenge { .. }
            | Self::Accept { .. }
            | Self::Terms(_)
            | Self::Sealed { .. }
            | Self::Welcome { .. }
            | Self::Rejected(_)
            | Self::State { .. }
            | Self::Snapshot { .. }
            | Self::Bye { .. }
            | Self::Alive { .. }
            | Self::OfferWorld(_)
            | Self::World(_)
            | Self::Ping { .. }
            | Self::Pong { .. }
            | Self::Hits(_)
            | Self::Hurts(_)
            | Self::Removed(_)
            | Self::Objects { .. }
            | Self::ObjectUpdates { .. }
            | Self::Interactions(_)
            | Self::Progress(_)
            | Self::SessionProgress(_)
            | Self::Coins(_)
            | Self::CoinsCollected(_)
            | Self::Introduce { .. }
            | Self::Roster(_)
            | Self::Wear(_)
            | Self::Say { .. }
            | Self::Said(_)
            | Self::Acks(_)
            | Self::Rules(_)
            | Self::Pinged(_)
            | Self::Mode(_)
            | Self::Stars(_)
            | Self::Reached { .. }
            | Self::Timer(_)
            | Self::Offers(_) => None,
            Self::Mods(_) => Some(Feature::Mods),
            Self::Settings(_) => Some(Feature::Settings),
        }
    }

    /// Whether this travels in a sealed bundle: everything but what joining and the outer layer
    /// send, which travel alone.
    pub(crate) const fn is_bundled(&self) -> bool {
        !is_unsealed_kind(self) && !matches!(self, Self::Welcome { .. } | Self::Terms(_))
    }

    /// Writes a packet of joining or of the outer layer: a `Hello`, `Challenge`, `Accept`,
    /// `Sealed`, or what an `Accept` carries.
    fn encode_joining(&self, out: &mut Vec<u8>) {
        match self {
            Self::Hello {
                cookie,
                game,
                handshake,
            } => encode_hello(out, *cookie, *game, handshake),
            Self::Challenge { cookie, salt } => {
                out.push(KIND_CHALLENGE);
                out.extend_from_slice(&cookie.to_be_bytes());
                out.extend_from_slice(salt);
            }
            Self::Accept { handshake } => {
                out.push(KIND_ACCEPT);
                out.extend_from_slice(handshake);
            }
            Self::Sealed { nonce, sealed } => {
                out.push(KIND_SEALED);
                out.extend_from_slice(&nonce.to_be_bytes());
                out.extend_from_slice(sealed);
            }
            Self::Welcome {
                player,
                token,
                features,
            } => {
                out.extend_from_slice(&[KIND_WELCOME, player.0]);
                out.extend_from_slice(token.bytes());
                out.extend_from_slice(&features.to_bytes());
            }
            Self::Terms(terms) => out.extend_from_slice(&terms.encode(KIND_TERMS)),
            Self::Rejected(reason) => {
                out.push(KIND_REJECTED);
                reason.encode(out);
            }
            _ => {}
        }
    }

    /// Writes an `Introduce`, `Roster`, `Say` or `Said`: each text as a length byte and its
    /// characters, and a `Roster`'s entries and a `Said`'s lines after a count.
    fn encode_people(&self, out: &mut Vec<u8>) {
        match self {
            Self::Introduce {
                name,
                outfit,
                host_password,
                returning,
            } => {
                out.push(KIND_INTRODUCE);
                encode_text(out, name.as_ref().map_or("", Name::as_str));
                out.push(outfit.map_or(NO_OUTFIT, Outfit::code));
                // None unless one the decoder takes: any other would have the whole packet
                // refused, name and token too, and a password cut short is a wrong one.
                let is_sendable = chat::is_sendable_host_password(host_password.as_bytes());
                encode_text(out, if is_sendable { host_password } else { "" });
                // A length, as a text's, of none or one whole token.
                let token = returning.as_ref().map_or(&[][..], |token| token.bytes());
                out.push(u8::try_from(token.len()).unwrap_or(0));
                out.extend_from_slice(token);
            }
            Self::Roster(entries) => {
                let entries = entries.get(..SESSION_SIZE).unwrap_or(entries);
                out.push(KIND_ROSTER);
                out.push(u8::try_from(entries.len()).unwrap_or(0));
                for entry in entries {
                    out.extend_from_slice(&[
                        entry.player.0,
                        entry.role.code(),
                        entry.outfit.code(),
                    ]);
                    encode_text(out, entry.name.as_str());
                }
            }
            Self::Say { id, text } => {
                out.push(KIND_SAY);
                out.extend_from_slice(&id.to_be_bytes());
                encode_text(out, text.as_str());
            }
            Self::Said(lines) => {
                let lines = lines.get(..MAX_LINES_PER_PACKET).unwrap_or(lines);
                out.push(KIND_SAID);
                out.push(u8::try_from(lines.len()).unwrap_or(0));
                for line in lines {
                    out.extend_from_slice(&line.id.to_be_bytes());
                    out.push(line.from.map_or(FROM_SERVER, |player| player.0));
                    encode_text(out, line.text.as_str());
                }
            }
            _ => {}
        }
    }

    /// Parses a packet, accepting it only if every byte is accounted for.
    ///
    /// # Errors
    /// Fails for another program's data, another protocol version, or any malformed packet.
    pub fn decode(data: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader(data);
        if reader.array::<4>().ok() != Some(MAGIC) {
            return Err(DecodeError::NotOurs);
        }
        let version = reader.byte()?;
        if version != PROTOCOL_VERSION {
            return Err(DecodeError::WrongVersion(version));
        }
        // Unpadded, a stranger's Hello would draw a larger answer than itself.
        if reader.0.first() == Some(&KIND_HELLO) && data.len() < HELLO_MIN_SIZE {
            return Err(DecodeError::Malformed);
        }
        Self::decode_message(reader.0)
    }

    /// Parses a message as `encode_message` wrote it, accepting it only if every byte is
    /// accounted for.
    pub(crate) fn decode_message(data: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader(data);
        let packet = match reader.byte()? {
            KIND_HELLO => reader.hello()?,
            KIND_CHALLENGE => Self::Challenge {
                cookie: u64::from_be_bytes(reader.array()?),
                salt: reader.array()?,
            },
            KIND_ACCEPT => Self::Accept {
                handshake: reader.rest().to_vec(),
            },
            KIND_SEALED => reader.sealed()?,
            KIND_WELCOME => Self::Welcome {
                player: reader.player()?,
                token: secure::Token::from_bytes(reader.array()?),
                features: Features::from_bytes(reader.array()?),
            },
            KIND_REJECTED => Self::Rejected(reader.reject_reason()?),
            KIND_TERMS => Self::Terms(Terms::decode(reader.array()?, reader.byte()?)),
            KIND_STATE => Self::State {
                sequence: u32::from_be_bytes(reader.array()?),
                state: reader.array()?,
            },
            KIND_SNAPSHOT => reader.snapshot()?,
            KIND_BYE => Self::Bye {
                returning: reader.flag()?,
            },
            KIND_ALIVE => Self::Alive {
                sequence: u32::from_be_bytes(reader.array()?),
                away: reader.flag()?,
            },
            KIND_OFFER_WORLD => Self::OfferWorld(Box::new(reader.array()?)),
            KIND_WORLD => Self::World(Box::new(reader.array()?)),
            KIND_PING => Self::Ping {
                id: u32::from_be_bytes(reader.array()?),
            },
            KIND_PONG => Self::Pong {
                id: u32::from_be_bytes(reader.array()?),
            },
            KIND_HITS => Self::Hits(reader.attacks(|target, kind, id| Hit { target, kind, id })?),
            KIND_HURTS => {
                Self::Hurts(reader.attacks(|attacker, kind, id| Hurt { attacker, kind, id })?)
            }
            KIND_REMOVED => Self::Removed(
                RemoveReason::from_code(reader.byte()?).ok_or(DecodeError::Malformed)?,
            ),
            KIND_OBJECTS => reader.objects()?,
            KIND_OBJECT_UPDATES => Self::ObjectUpdates {
                level: i16::from_be_bytes(reader.array()?),
                area: reader.byte()?,
                owned: ObjectSet::from_bytes(reader.array()?),
                gone: ObjectSet::from_bytes(reader.array()?),
                children: reader.live_children()?,
                states: reader.object_states(|reader| {
                    Ok(ObjectUpdate {
                        owner: reader.player()?,
                        sequence: u32::from_be_bytes(reader.array()?),
                        state: reader.object_state()?,
                    })
                })?,
            },
            KIND_INTERACTIONS => Self::Interactions(reader.interactions()?),
            KIND_PROGRESS => Self::Progress(Box::new(Progress::from_bytes(reader.array()?))),
            KIND_SESSION_PROGRESS => {
                Self::SessionProgress(Box::new(Progress::from_bytes(reader.array()?)))
            }
            KIND_COINS => Self::Coins(reader.coins(1)?),
            KIND_COINS_COLLECTED => Self::CoinsCollected(reader.coins(0)?),
            KIND_INTRODUCE => reader.introduce()?,
            KIND_ROSTER => Self::Roster(reader.roster()?),
            KIND_WEAR => {
                Self::Wear(Outfit::from_code(reader.byte()?).ok_or(DecodeError::Malformed)?)
            }
            KIND_SAY => Self::Say {
                id: u16::from_be_bytes(reader.array()?),
                text: reader.message()?,
            },
            KIND_SAID => Self::Said(reader.said()?),
            KIND_ACKS => Self::Acks(reader.acks()?),
            KIND_RULES => Self::Rules(reader.rules()?),
            KIND_PINGED => Self::Pinged(reader.ping()?),
            KIND_MODE => Self::Mode(reader.mode()?),
            KIND_STARS => Self::Stars(reader.stars()?),
            KIND_REACHED => reader.reached()?,
            KIND_TIMER => Self::Timer(reader.timer()?),
            KIND_SETTINGS => Self::Settings(reader.settings()?),
            kind if mods::KINDS.contains(&kind) => {
                Self::Mods(ModMessage::decode(kind, &mut reader)?)
            }
            kind if offers::KINDS.contains(&kind) => {
                Self::Offers(OfferMessage::decode(kind, &mut reader)?)
            }
            _ => return Err(DecodeError::Malformed),
        };
        if reader.0.is_empty() {
            Ok(packet)
        } else {
            Err(DecodeError::Malformed)
        }
    }
}

/// Writes a count and up to one acknowledgement a stream.
fn encode_acks(out: &mut Vec<u8>, acks: &[Ack]) {
    let acks = acks.get(..Stream::ALL.len()).unwrap_or(acks);
    out.push(KIND_ACKS);
    out.push(u8::try_from(acks.len()).unwrap_or(0));
    for ack in acks {
        out.push(ack.stream.code());
        out.extend_from_slice(&ack.id.to_be_bytes());
    }
}

/// Writes a `Pinged`: whose, its id, the level and area, and the place.
fn encode_ping(out: &mut Vec<u8>, ping: &Ping) {
    out.extend_from_slice(&[KIND_PINGED, ping.from.0]);
    out.extend_from_slice(&ping.id.to_be_bytes());
    out.extend_from_slice(&ping.level.to_be_bytes());
    out.push(ping.area);
    out.extend_from_slice(&ping.position.bytes());
}

/// Writes a count and up to `MAX_HITS_PER_PACKET` (player, kind, id) records. Callers send any
/// more in a later packet; dropping them here keeps every packet decodable.
fn encode_attacks(out: &mut Vec<u8>, records: impl Iterator<Item = (PlayerId, HitKind, u16)>) {
    let records: Vec<_> = records.take(MAX_HITS_PER_PACKET).collect();
    out.push(u8::try_from(records.len()).unwrap_or(0));
    for (player, kind, id) in records {
        out.extend_from_slice(&[player.0, kind.code()]);
        out.extend_from_slice(&id.to_be_bytes());
    }
}

fn encode_snapshot(out: &mut Vec<u8>, tick: u32, present: u16, players: &[PlayerUpdate]) {
    out.push(KIND_SNAPSHOT);
    out.extend_from_slice(&tick.to_be_bytes());
    out.extend_from_slice(&present.to_be_bytes());
    // A snapshot never holds more players than a session can.
    out.push(u8::try_from(players.len()).unwrap_or(u8::MAX));
    for update in players {
        out.push(update.player.0);
        out.extend_from_slice(&update.sequence.to_be_bytes());
        out.extend_from_slice(&update.state);
    }
}

impl Packet {
    /// Writes an `Objects` or `ObjectUpdates`: its kind, level and area, an `Objects`' sequence,
    /// its sets, a count and up to `MAX_GONE_CHILDREN` names, then a count and up to
    /// `MAX_OBJECTS_PER_PACKET` states, each of an `ObjectUpdates` after its owner and sequence.
    /// Callers send any more later.
    fn encode_objects(&self, out: &mut Vec<u8>) {
        match self {
            Self::Objects {
                level,
                area,
                sequence,
                gone,
                gone_children,
                states,
            } => {
                out.push(KIND_OBJECTS);
                out.extend_from_slice(&level.to_be_bytes());
                out.push(*area);
                out.extend_from_slice(&sequence.to_be_bytes());
                out.extend_from_slice(gone.bytes());
                encode_child_names(out, gone_children);
                let states = states.get(..MAX_OBJECTS_PER_PACKET).unwrap_or(states);
                out.push(u8::try_from(states.len()).unwrap_or(0));
                for state in states {
                    out.extend_from_slice(state);
                }
            }
            Self::ObjectUpdates {
                level,
                area,
                owned,
                gone,
                children,
                states,
            } => {
                out.push(KIND_OBJECT_UPDATES);
                out.extend_from_slice(&level.to_be_bytes());
                out.push(*area);
                out.extend_from_slice(owned.bytes());
                out.extend_from_slice(gone.bytes());
                // A list too long to send is sent as none, which removes nothing.
                match children
                    .as_deref()
                    .filter(|names| names.len() <= MAX_LIVE_CHILDREN)
                {
                    Some(names) => {
                        out.push(u8::try_from(names.len()).unwrap_or(0));
                        for name in names {
                            out.extend_from_slice(&name.to_be_bytes());
                        }
                    }
                    None => out.push(NO_LIVE_CHILDREN),
                }
                let states = states.get(..MAX_OBJECTS_PER_PACKET).unwrap_or(states);
                out.push(u8::try_from(states.len()).unwrap_or(0));
                for update in states {
                    out.push(update.owner.0);
                    out.extend_from_slice(&update.sequence.to_be_bytes());
                    out.extend_from_slice(&update.state);
                }
            }
            _ => {}
        }
    }
}

/// Writes a count and up to `MAX_GONE_CHILDREN` spawned enemies' names.
fn encode_child_names(out: &mut Vec<u8>, names: &[u16]) {
    let names = names.get(..MAX_GONE_CHILDREN).unwrap_or(names);
    out.push(u8::try_from(names.len()).unwrap_or(0));
    for name in names {
        out.extend_from_slice(&name.to_be_bytes());
    }
}

/// Writes a count and up to `MAX_INTERACTIONS_PER_PACKET` interactions; callers send any more
/// later.
fn encode_interactions(out: &mut Vec<u8>, list: &[Interaction]) {
    let list = list.get(..MAX_INTERACTIONS_PER_PACKET).unwrap_or(list);
    out.push(KIND_INTERACTIONS);
    out.push(u8::try_from(list.len()).unwrap_or(0));
    for interaction in list {
        out.extend_from_slice(&interaction.level.to_be_bytes());
        out.push(interaction.area);
        out.extend_from_slice(&interaction.object.to_be_bytes());
        out.extend_from_slice(&interaction.status.to_be_bytes());
        out.extend_from_slice(&interaction.id.to_be_bytes());
    }
}

/// Writes a count and up to `MAX_COINS_PER_PACKET` coins; callers send any more later.
fn encode_coins(out: &mut Vec<u8>, kind: u8, coins: &[Coin]) {
    let coins = coins.get(..MAX_COINS_PER_PACKET).unwrap_or(coins);
    out.push(kind);
    out.push(u8::try_from(coins.len()).unwrap_or(0));
    for coin in coins {
        out.extend_from_slice(&coin.level.to_be_bytes());
        out.push(coin.area);
        out.extend_from_slice(&coin.name.to_be_bytes());
        out.push(coin.value);
        out.extend_from_slice(&coin.id.to_be_bytes());
    }
}

/// Writes a length byte and the text. Every caller keeps its text under 256 bytes; a longer one
/// is written as empty, which the receiver refuses, rather than cut into something else.
fn encode_text(out: &mut Vec<u8>, text: &str) {
    let text = if u8::try_from(text.len()).is_ok() {
        text
    } else {
        ""
    };
    out.push(u8::try_from(text.len()).unwrap_or(0));
    out.extend_from_slice(text.as_bytes());
}
