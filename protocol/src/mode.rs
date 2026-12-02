//! A game played within a session, as its host or the server's owner started it: which one,
//! how far it has gone, and who is on which side. The server sends it whole to every bridge
//! (`Packet::Mode`), as it sends the rules, and each player's own bridge obeys it: as a seeker
//! of hide-and-seek, it shows its game no hider's name or mark, and holds its controller still
//! while the hiders hide. So the server also keeps from a seeker what it cheaply can (see
//! `server/src/hide_and_seek.rs`), and what it sends a seeker binds only an honest bridge. A
//! race to one star asks nothing of a bridge but what the rules already say.
//!
//! A mode more is a variant of `Mode`, with its own code on the wire and what follows it.

use crate::PlayerId;

/// The most seconds a phase of a game may have left: an hour, far beyond any a host starts,
/// so that a number past it on the wire is nonsense.
pub const MAX_PHASE_SECONDS: u16 = 3600;

/// Some of a session's players, one bit each by number, as a snapshot's `present` has them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlayerSet(u16);

impl PlayerSet {
    pub const EMPTY: Self = Self(0);

    #[must_use]
    pub const fn contains(self, player: PlayerId) -> bool {
        self.0 & player.bit() != 0
    }

    /// These players and `player`.
    #[must_use]
    pub const fn with(self, player: PlayerId) -> Self {
        Self(self.0 | player.bit())
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub(crate) const fn bits(self) -> u16 {
        self.0
    }

    pub(crate) const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }
}

impl FromIterator<PlayerId> for PlayerSet {
    fn from_iter<T: IntoIterator<Item = PlayerId>>(players: T) -> Self {
        players.into_iter().fold(Self::EMPTY, Self::with)
    }
}

/// How far a game of hide-and-seek has gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The hiders hide, and every seeker's own bridge holds its controller still.
    Hiding,
    /// The seekers seek.
    Seeking,
}

/// A game of hide-and-seek as a bridge is told it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HideAndSeek {
    pub phase: Phase,
    /// Whole seconds left of the phase, rounded up: of the hiding time while the hiders hide,
    /// of the game while the seekers seek.
    pub seconds_left: u16,
    pub seekers: PlayerSet,
    pub hiders: PlayerSet,
}

impl HideAndSeek {
    /// Whether `me` is to be shown nothing of `other` that the game itself does not draw:
    /// no name over their Mario, no mark on the minimap, no place to go to or track. So it is
    /// for a seeker and a hider; and whoever this message does not name yet, as a player who
    /// has only just joined or joined again under another number, is taken for a seeker if it
    /// is `me` and for a hider if it is `other`, so that a message a moment old shows nothing
    /// it should not.
    #[must_use]
    pub const fn hides(&self, me: PlayerId, other: PlayerId) -> bool {
        me.get() != other.get() && !self.hiders.contains(me) && !self.seekers.contains(other)
    }

    /// Whether `me` seeks now: named a seeker, or not named at all, as a player who joins
    /// while a game is played joins it as a seeker.
    #[must_use]
    pub const fn is_seeker(&self, me: PlayerId) -> bool {
        !self.hiders.contains(me)
    }
}

/// A race to one star as a bridge is told it: that one is run, and for how long yet. Which
/// star, and the hints toward it, are the chat's, alike for everyone; a bridge needs nothing
/// more, as warps, the one thing it must refuse meanwhile, are held off by the rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Race {
    /// Whole seconds left, rounded up.
    pub seconds_left: u16,
}

/// A game played within the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    HideAndSeek(HideAndSeek),
    Race(Race),
}

/// On the wire, each mode's code, and in place of one, that no game is being played.
pub(crate) const NO_MODE: u8 = 0;
pub(crate) const HIDE_AND_SEEK: u8 = 1;
pub(crate) const RACE: u8 = 2;

const HIDING: u8 = 1;
const SEEKING: u8 = 2;

/// Writes what is being played, if anything, as `Reader::mode` reads it back: a mode's code,
/// then what that mode has.
pub(crate) fn encode(out: &mut Vec<u8>, mode: Option<&Mode>) {
    match mode {
        None => out.push(NO_MODE),
        Some(Mode::HideAndSeek(game)) => {
            let phase = match game.phase {
                Phase::Hiding => HIDING,
                Phase::Seeking => SEEKING,
            };
            out.extend_from_slice(&[HIDE_AND_SEEK, phase]);
            out.extend_from_slice(&game.seconds_left.to_be_bytes());
            out.extend_from_slice(&game.seekers.bits().to_be_bytes());
            out.extend_from_slice(&game.hiders.bits().to_be_bytes());
        }
        Some(Mode::Race(race)) => {
            out.push(RACE);
            out.extend_from_slice(&race.seconds_left.to_be_bytes());
        }
    }
}

/// The race the wire's field after its code says, if it says one: no more seconds than a phase
/// of a game may have.
pub(crate) const fn race(seconds_left: u16) -> Option<Race> {
    if seconds_left <= MAX_PHASE_SECONDS {
        Some(Race { seconds_left })
    } else {
        None
    }
}

/// The game of hide-and-seek the wire's fields after its code say, if they say one: a phase
/// there is, no more seconds than a phase may have, and nobody on both sides.
pub(crate) fn hide_and_seek(
    phase: u8,
    seconds_left: u16,
    seekers: u16,
    hiders: u16,
) -> Option<HideAndSeek> {
    let phase = match phase {
        HIDING => Phase::Hiding,
        SEEKING => Phase::Seeking,
        _ => return None,
    };
    let fits = seconds_left <= MAX_PHASE_SECONDS && seekers & hiders == 0;
    fits.then_some(HideAndSeek {
        phase,
        seconds_left,
        seekers: PlayerSet::from_bits(seekers),
        hiders: PlayerSet::from_bits(hiders),
    })
}

#[cfg(test)]
mod tests {
    use super::{HideAndSeek, Phase, PlayerSet};
    use crate::PlayerId;

    fn id(number: u8) -> PlayerId {
        PlayerId::new(number).unwrap_or_else(|| unreachable!("{number} is a player's number"))
    }

    /// A seeker is shown nothing of a hider; a hider sees everyone, and seekers see each
    /// other. Whoever the message does not name is taken the safe way round.
    #[test]
    fn a_seeker_alone_has_hiders_hidden_and_whoever_is_not_named_is_taken_the_safe_way() {
        let game = HideAndSeek {
            phase: Phase::Seeking,
            seconds_left: 60,
            seekers: [id(0), id(1)].into_iter().collect(),
            hiders: [id(2), id(3)].into_iter().collect(),
        };
        assert!(game.hides(id(0), id(2)));
        assert!(!game.hides(id(0), id(1)), "seekers see each other");
        assert!(!game.hides(id(2), id(0)), "a hider sees the seekers");
        assert!(!game.hides(id(2), id(3)), "and the other hiders");
        // Player 5 joined a moment ago: a seeker, who is shown no hider, and who is hidden
        // from no one, as seekers are not.
        assert!(game.hides(id(5), id(3)) && game.is_seeker(id(5)));
        assert!(!game.hides(id(2), id(5)));
        // Player 6 came back under a new number the message does not have yet: hidden from
        // a seeker until it does.
        assert!(game.hides(id(1), id(6)));
        assert!(!game.hides(id(4), id(4)), "nobody is hidden from themself");
        assert!(PlayerSet::EMPTY.is_empty() && !game.hiders.is_empty());
    }
}
