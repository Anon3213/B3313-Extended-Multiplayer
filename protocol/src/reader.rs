//! Reading a packet's fields from the network, each checked as it is read.

use crate::{
    Ack, ChatLine, Coin, DecodeError, FROM_SERVER, GameSettings, HitKind, Interaction,
    MAX_BUNDLE_SIZE, MAX_COIN_VALUE, MAX_COINS_PER_PACKET, MAX_GONE_CHILDREN, MAX_HITS_PER_PACKET,
    MAX_INTERACTIONS_PER_PACKET, MAX_LINES_PER_PACKET, MAX_LIVE_CHILDREN, MAX_OBJECTS_PER_PACKET,
    MAX_PLAYERS, MAX_STARS_PER_PACKET, Message, Mode, NO_LIVE_CHILDREN, NO_OUTFIT, Name, ObjectSet,
    ObjectState, Outfit, Packet, Ping, PlayerId, PlayerUpdate, Position, REJECT_WRONG_GAME,
    RejectReason, Role, RosterEntry, Rules, SESSION_SIZE, StarNews, Stream, Timer, UNCOUNTED_COIN,
    chat, is_child_name, is_object_id, mode, object_id, secure, stars, timer,
};

pub(crate) struct Reader<'a>(pub(crate) &'a [u8]);

impl Reader<'_> {
    pub(crate) fn bytes(&mut self, count: usize) -> Result<&[u8], DecodeError> {
        if count > self.0.len() {
            return Err(DecodeError::Malformed);
        }
        let (bytes, rest) = self.0.split_at(count);
        self.0 = rest;
        Ok(bytes)
    }

    /// Takes everything left.
    pub(crate) fn rest(&mut self) -> &[u8] {
        std::mem::take(&mut self.0)
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let (bytes, rest) = self
            .0
            .split_first_chunk::<N>()
            .ok_or(DecodeError::Malformed)?;
        self.0 = rest;
        Ok(*bytes)
    }

    pub(crate) fn byte(&mut self) -> Result<u8, DecodeError> {
        let [byte] = self.array::<1>()?;
        Ok(byte)
    }

    /// A byte that is 0 for no and 1 for yes, and nothing else.
    pub(crate) fn flag(&mut self) -> Result<bool, DecodeError> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(DecodeError::Malformed),
        }
    }

    pub(crate) fn player(&mut self) -> Result<PlayerId, DecodeError> {
        PlayerId::new(self.byte()?).ok_or(DecodeError::Malformed)
    }

    /// A length byte and that many bytes.
    pub(crate) fn text(&mut self) -> Result<&[u8], DecodeError> {
        let length = usize::from(self.byte()?);
        self.bytes(length)
    }

    pub(crate) fn message(&mut self) -> Result<Message, DecodeError> {
        Message::from_wire(self.text()?).ok_or(DecodeError::Malformed)
    }

    pub(crate) fn introduce(&mut self) -> Result<Packet, DecodeError> {
        let name = match self.text()? {
            [] => None,
            bytes => Some(Name::from_wire(bytes).ok_or(DecodeError::Malformed)?),
        };
        let outfit = match self.byte()? {
            NO_OUTFIT => None,
            code => Some(Outfit::from_code(code).ok_or(DecodeError::Malformed)?),
        };
        let password = self.text()?;
        if !chat::is_sendable_host_password(password) {
            return Err(DecodeError::Malformed);
        }
        let host_password = String::from_utf8_lossy(password).into_owned();
        let returning = match self.text()? {
            [] => None,
            token => Some(secure::Token::from_bytes(
                token.try_into().map_err(|_| DecodeError::Malformed)?,
            )),
        };
        Ok(Packet::Introduce {
            name,
            outfit,
            host_password,
            returning,
        })
    }

    pub(crate) fn roster(&mut self) -> Result<Vec<RosterEntry>, DecodeError> {
        let count = usize::from(self.byte()?);
        if count > SESSION_SIZE {
            return Err(DecodeError::Malformed);
        }
        (0..count)
            .map(|_| {
                Ok(RosterEntry {
                    player: self.player()?,
                    role: Role::from_code(self.byte()?).ok_or(DecodeError::Malformed)?,
                    outfit: Outfit::from_code(self.byte()?).ok_or(DecodeError::Malformed)?,
                    name: Name::from_wire(self.text()?).ok_or(DecodeError::Malformed)?,
                })
            })
            .collect()
    }

    pub(crate) fn said(&mut self) -> Result<Vec<ChatLine>, DecodeError> {
        let count = usize::from(self.byte()?);
        if count > MAX_LINES_PER_PACKET {
            return Err(DecodeError::Malformed);
        }
        (0..count)
            .map(|_| {
                let id = u16::from_be_bytes(self.array()?);
                let from = match self.byte()? {
                    FROM_SERVER => None,
                    player => Some(PlayerId::new(player).ok_or(DecodeError::Malformed)?),
                };
                Ok(ChatLine {
                    id,
                    from,
                    text: self.message()?,
                })
            })
            .collect()
    }

    /// Reads an `Objects` after its kind.
    pub(crate) fn objects(&mut self) -> Result<Packet, DecodeError> {
        Ok(Packet::Objects {
            level: i16::from_be_bytes(self.array()?),
            area: self.byte()?,
            sequence: u32::from_be_bytes(self.array()?),
            gone: ObjectSet::from_bytes(self.array()?),
            gone_children: self.child_names()?,
            states: self.object_states(Self::object_state)?,
        })
    }

    /// Reads rules, every bit of which must be a rule's.
    pub(crate) fn rules(&mut self) -> Result<Rules, DecodeError> {
        Rules::from_bits(self.byte()?).ok_or(DecodeError::Malformed)
    }

    /// Reads game settings, every bit of which must be a setting's.
    pub(crate) fn settings(&mut self) -> Result<GameSettings, DecodeError> {
        GameSettings::decode(self.array()?).ok_or(DecodeError::Malformed)
    }

    /// Reads what is played in the session: a mode's code and what that mode has, or that
    /// nothing is. A mode not known, or what is no game of it, is malformed.
    pub(crate) fn mode(&mut self) -> Result<Option<Mode>, DecodeError> {
        match self.byte()? {
            mode::NO_MODE => Ok(None),
            mode::HIDE_AND_SEEK => {
                let phase = self.byte()?;
                let seconds_left = u16::from_be_bytes(self.array()?);
                let seekers = u16::from_be_bytes(self.array()?);
                let hiders = u16::from_be_bytes(self.array()?);
                let game = mode::hide_and_seek(phase, seconds_left, seekers, hiders);
                Ok(Some(Mode::HideAndSeek(game.ok_or(DecodeError::Malformed)?)))
            }
            mode::RACE => {
                let race = mode::race(u16::from_be_bytes(self.array()?));
                Ok(Some(Mode::Race(race.ok_or(DecodeError::Malformed)?)))
            }
            mode::HUNT => {
                let phase = self.byte()?;
                let seconds_left = u16::from_be_bytes(self.array()?);
                let runners = u16::from_be_bytes(self.array()?);
                let hunters = u16::from_be_bytes(self.array()?);
                let hunt = mode::hunt(phase, seconds_left, runners, hunters);
                Ok(Some(Mode::Hunt(hunt.ok_or(DecodeError::Malformed)?)))
            }
            mode::WHERE_AM_I => {
                let phase = self.byte()?;
                let seconds_left = u16::from_be_bytes(self.array()?);
                let trip = self.byte()?;
                let place = (i16::from_be_bytes(self.array()?), self.byte()?);
                let game = mode::where_am_i(phase, seconds_left, trip, place);
                Ok(Some(Mode::WhereAmI(game.ok_or(DecodeError::Malformed)?)))
            }
            mode::TAG => {
                let phase = self.byte()?;
                let seconds_left = u16::from_be_bytes(self.array()?);
                let tag = mode::tag(phase, seconds_left, self.byte()?);
                Ok(Some(Mode::Tag(tag.ok_or(DecodeError::Malformed)?)))
            }
            _ => Err(DecodeError::Malformed),
        }
    }

    /// Reads a count and that many stars reported, `MAX_STARS_PER_PACKET` at most, each a
    /// sighting there is at a place.
    pub(crate) fn stars(&mut self) -> Result<Vec<StarNews>, DecodeError> {
        let count = usize::from(self.byte()?);
        if count > MAX_STARS_PER_PACKET {
            return Err(DecodeError::Malformed);
        }
        (0..count)
            .map(|_| stars::decode(self.array()?).ok_or(DecodeError::Malformed))
            .collect()
    }

    /// Reads a `Reached`: the level and the area.
    pub(crate) fn reached(&mut self) -> Result<Packet, DecodeError> {
        Ok(Packet::Reached {
            level: i16::from_be_bytes(self.array()?),
            area: self.byte()?,
        })
    }

    /// Reads a session's timer, whose running flag must be one.
    pub(crate) fn timer(&mut self) -> Result<Timer, DecodeError> {
        timer::decode(self.array()?).ok_or(DecodeError::Malformed)
    }

    /// Reads a ping, whose place must be one.
    pub(crate) fn ping(&mut self) -> Result<Ping, DecodeError> {
        Ok(Ping {
            from: self.player()?,
            id: u16::from_be_bytes(self.array()?),
            level: i16::from_be_bytes(self.array()?),
            area: self.byte()?,
            position: Position::from_bytes(self.array()?).ok_or(DecodeError::Malformed)?,
        })
    }

    pub(crate) fn reject_reason(&mut self) -> Result<RejectReason, DecodeError> {
        match self.byte()? {
            1 => Ok(RejectReason::Full),
            2 => Ok(RejectReason::WrongVersion),
            3 => Ok(RejectReason::WrongPassword),
            REJECT_WRONG_GAME => Ok(RejectReason::WrongGame(self.byte()?)),
            5 => Ok(RejectReason::OtherSave),
            _ => Err(DecodeError::Malformed),
        }
    }

    pub(crate) fn hello(&mut self) -> Result<Packet, DecodeError> {
        let cookie = u64::from_be_bytes(self.array()?);
        let game = self.byte()?;
        let length = usize::from(self.byte()?);
        let handshake = self.bytes(length)?.to_vec();
        // Only zeros may pad it out.
        if self.rest().iter().any(|&byte| byte != 0) {
            return Err(DecodeError::Malformed);
        }
        Ok(Packet::Hello {
            cookie,
            game,
            handshake,
        })
    }

    pub(crate) fn sealed(&mut self) -> Result<Packet, DecodeError> {
        let nonce = u64::from_be_bytes(self.array()?);
        let sealed = self.rest();
        let sizes = secure::TAG_SIZE..=MAX_BUNDLE_SIZE + secure::TAG_SIZE;
        if !sizes.contains(&sealed.len()) {
            return Err(DecodeError::Malformed);
        }
        Ok(Packet::Sealed {
            nonce,
            sealed: sealed.to_vec(),
        })
    }

    pub(crate) fn snapshot(&mut self) -> Result<Packet, DecodeError> {
        let tick = u32::from_be_bytes(self.array()?);
        let present = u16::from_be_bytes(self.array()?);
        let count = self.byte()?;
        if count >= MAX_PLAYERS {
            return Err(DecodeError::Malformed);
        }
        let players: Vec<PlayerUpdate> = (0..count)
            .map(|_| {
                Ok(PlayerUpdate {
                    player: self.player()?,
                    sequence: u32::from_be_bytes(self.array()?),
                    state: self.array()?,
                })
            })
            .collect::<Result<_, DecodeError>>()?;
        // A state for a player not present contradicts the snapshot itself.
        let is_absent = |update: &PlayerUpdate| present & update.player.bit() == 0;
        if players.iter().any(is_absent) {
            return Err(DecodeError::Malformed);
        }
        Ok(Packet::Snapshot {
            tick,
            present,
            players,
        })
    }

    /// Reads a count and that many coins, each worth at least `least` or `UNCOUNTED_COIN`, and
    /// named, if at all, as an object. One that counts for nothing must have a name: it is only
    /// there to be taken away.
    pub(crate) fn coins(&mut self, least: u8) -> Result<Vec<Coin>, DecodeError> {
        let count = usize::from(self.byte()?);
        if count > MAX_COINS_PER_PACKET {
            return Err(DecodeError::Malformed);
        }
        (0..count)
            .map(|_| {
                let coin = Coin {
                    level: i16::from_be_bytes(self.array()?),
                    area: self.byte()?,
                    name: u16::from_be_bytes(self.array()?),
                    value: self.byte()?,
                    id: u16::from_be_bytes(self.array()?),
                };
                let named = is_object_id(coin.name);
                let counts = (least.max(1)..=MAX_COIN_VALUE).contains(&coin.value);
                let only_goes = (least == 0 && coin.value == 0) || coin.value == UNCOUNTED_COIN;
                if (named && only_goes) || ((named || coin.name == 0) && counts) {
                    Ok(coin)
                } else {
                    Err(DecodeError::Malformed)
                }
            })
            .collect()
    }

    /// Reads a count and that many acknowledgements, at most one a stream.
    pub(crate) fn acks(&mut self) -> Result<Vec<Ack>, DecodeError> {
        let count = usize::from(self.byte()?);
        if count > Stream::ALL.len() {
            return Err(DecodeError::Malformed);
        }
        (0..count)
            .map(|_| {
                Ok(Ack {
                    stream: Stream::from_code(self.byte()?).ok_or(DecodeError::Malformed)?,
                    id: u16::from_be_bytes(self.array()?),
                })
            })
            .collect()
    }

    /// Reads a count and that many spawned enemies' names, `most` at most.
    fn names_of_children(&mut self, count: usize, most: usize) -> Result<Vec<u16>, DecodeError> {
        if count > most {
            return Err(DecodeError::Malformed);
        }
        (0..count)
            .map(|_| {
                let name = u16::from_be_bytes(self.array()?);
                if is_child_name(name) {
                    Ok(name)
                } else {
                    Err(DecodeError::Malformed)
                }
            })
            .collect()
    }

    /// Reads the spawned enemies a client reports gone.
    fn child_names(&mut self) -> Result<Vec<u16>, DecodeError> {
        let count = usize::from(self.byte()?);
        self.names_of_children(count, MAX_GONE_CHILDREN)
    }

    /// Reads an area's list of spawned enemies alive, if the packet has one.
    pub(crate) fn live_children(&mut self) -> Result<Option<Vec<u16>>, DecodeError> {
        match self.byte()? {
            NO_LIVE_CHILDREN => Ok(None),
            count => self
                .names_of_children(usize::from(count), MAX_LIVE_CHILDREN)
                .map(Some),
        }
    }

    /// Reads a count and that many interactions, each naming an object.
    pub(crate) fn interactions(&mut self) -> Result<Vec<Interaction>, DecodeError> {
        let count = usize::from(self.byte()?);
        if count > MAX_INTERACTIONS_PER_PACKET {
            return Err(DecodeError::Malformed);
        }
        (0..count)
            .map(|_| {
                let interaction = Interaction {
                    level: i16::from_be_bytes(self.array()?),
                    area: self.byte()?,
                    object: u16::from_be_bytes(self.array()?),
                    status: u32::from_be_bytes(self.array()?),
                    id: u16::from_be_bytes(self.array()?),
                };
                if is_object_id(interaction.object) {
                    Ok(interaction)
                } else {
                    Err(DecodeError::Malformed)
                }
            })
            .collect()
    }

    /// Reads a count and that many object states, each as `read` reads one.
    pub(crate) fn object_states<T>(
        &mut self,
        read: impl Fn(&mut Self) -> Result<T, DecodeError>,
    ) -> Result<Vec<T>, DecodeError> {
        let count = usize::from(self.byte()?);
        if count > MAX_OBJECTS_PER_PACKET {
            return Err(DecodeError::Malformed);
        }
        (0..count).map(|_| read(self)).collect()
    }

    /// Reads an object's state, which must name an object.
    pub(crate) fn object_state(&mut self) -> Result<ObjectState, DecodeError> {
        let state: ObjectState = self.array()?;
        if is_object_id(object_id(&state)) {
            Ok(state)
        } else {
            Err(DecodeError::Malformed)
        }
    }

    /// Reads a count and that many (player, kind, id) records, built by `make`.
    pub(crate) fn attacks<T>(
        &mut self,
        make: impl Fn(PlayerId, HitKind, u16) -> T,
    ) -> Result<Vec<T>, DecodeError> {
        let count = usize::from(self.byte()?);
        if count > MAX_HITS_PER_PACKET {
            return Err(DecodeError::Malformed);
        }
        (0..count)
            .map(|_| {
                let player = self.player()?;
                let kind = HitKind::from_code(self.byte()?).ok_or(DecodeError::Malformed)?;
                Ok(make(player, kind, u16::from_be_bytes(self.array()?)))
            })
            .collect()
    }
}
