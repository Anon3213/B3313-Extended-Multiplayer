//! A game played within a session, as its host or the server's owner started it: which one,
//! how far it has gone, and who is on which side. The server sends it whole to every bridge
//! (`Packet::Mode`), as it sends the rules, and each player's own bridge obeys it: as a seeker
//! of hide-and-seek, it shows its game no hider's name or mark, and holds its controller still
//! while the hiders hide. So the server also keeps from a seeker what it cheaply can (see
//! `server/src/hide_and_seek.rs`), and what it sends a seeker binds only an honest bridge. A
//! race to one star asks nothing of a bridge but what the rules already say. A hunt has a
//! hunter's bridge hold it still through the head start and after it goes to a runner; "Where
//! am I?" has every bridge take its player where the game names; tag has the bridge of whoever
//! is it hold it still through the head start.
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

/// How far a hunt has gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HuntPhase {
    /// The runners get away, and every hunter's own bridge holds its controller still.
    HeadStart,
    /// The hunters hunt.
    Hunting,
}

/// A hunt as a bridge is told it: runners collect stars while hunters try to stop them.
/// Nothing is hidden; a bridge holds a hunter still through the head start, lets a hunter go
/// to a runner by `/goto` though warps are held off, and holds them still a while after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hunt {
    pub phase: HuntPhase,
    /// Whole seconds left of the phase, rounded up: of the head start, then of the hunt.
    pub seconds_left: u16,
    pub runners: PlayerSet,
    pub hunters: PlayerSet,
}

impl Hunt {
    /// Whether `me` hunts now: named a hunter, or not named at all, as a player who joins
    /// while a hunt is on joins it as a hunter.
    #[must_use]
    pub const fn is_hunter(&self, me: PlayerId) -> bool {
        !self.runners.contains(me)
    }

    /// Whether `me` may go to `other` by `/goto` though warps are held off: a hunter to a
    /// runner, once the head start is over.
    #[must_use]
    pub const fn may_stalk(&self, me: PlayerId, other: PlayerId) -> bool {
        matches!(self.phase, HuntPhase::Hunting)
            && self.is_hunter(me)
            && self.runners.contains(other)
    }
}

/// How far a round of "Where am I?" has gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoundPhase {
    /// Everyone is shown the round's place: each bridge takes its player there.
    Look,
    /// Everyone is taken back to where the game began.
    Back,
    /// Everyone makes their way to the place they were shown, warps held off.
    Seek,
    /// A pause between rounds.
    Rest,
}

/// A game of "Where am I?" as a bridge is told it. While everyone is to be taken somewhere,
/// it names the place and a trip number new for that trip, which each bridge carries out
/// once, as a `/warp` to that level and area would, though warps are held off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WhereAmI {
    pub phase: RoundPhase,
    /// Whole seconds left of the phase, rounded up.
    pub seconds_left: u16,
    /// Which trip `place` is for: a number that changes with every trip the game sends
    /// everyone on, so that a bridge takes each once however often it is told of it.
    pub trip: u8,
    /// The level and area to be taken to: the round's place while everyone looks, where the
    /// game began while everyone goes back and seeks (a game that could not go back at once
    /// goes late, under the same trip), and none while they rest.
    pub place: Option<(i16, u8)>,
}

/// How far a game of tag has gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagPhase {
    /// The others get away, and the bridge of whoever is it holds its controller still.
    HeadStart,
    /// Whoever is it tags.
    Tagging,
}

/// A game of tag as a bridge is told it: who is it, whom the server dresses in orange, and
/// how long is left. Nothing is hidden; a bridge holds whoever is it still through the head
/// start, as a hunter is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tag {
    pub phase: TagPhase,
    /// Whole seconds left of the phase, rounded up: of the head start, then of the game.
    pub seconds_left: u16,
    /// Who is it, or none while whoever is it is out of the session.
    pub it: Option<PlayerId>,
}

impl Tag {
    /// Whether `me` is it now. A player the message does not name is not, so a message a
    /// moment old holds nobody still who has only just joined.
    #[must_use]
    pub const fn is_it(&self, me: PlayerId) -> bool {
        match self.it {
            Some(it) => it.get() == me.get(),
            None => false,
        }
    }
}

/// A game played within the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    HideAndSeek(HideAndSeek),
    Race(Race),
    Hunt(Hunt),
    WhereAmI(WhereAmI),
    Tag(Tag),
}

/// On the wire, each mode's code, and in place of one, that no game is being played.
pub(crate) const NO_MODE: u8 = 0;
pub(crate) const HIDE_AND_SEEK: u8 = 1;
pub(crate) const RACE: u8 = 2;
pub(crate) const HUNT: u8 = 3;
pub(crate) const WHERE_AM_I: u8 = 4;
pub(crate) const TAG: u8 = 5;

const HIDING: u8 = 1;
const SEEKING: u8 = 2;

const HEAD_START: u8 = 1;
const HUNTING: u8 = 2;
const TAGGING: u8 = 2;
/// In place of the number of who is it, that nobody in the session is now.
const NOBODY: u8 = 0xFF;

const LOOK: u8 = 1;
const BACK: u8 = 2;
const SEEK: u8 = 3;
const REST: u8 = 4;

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
        Some(Mode::Hunt(hunt)) => {
            let phase = match hunt.phase {
                HuntPhase::HeadStart => HEAD_START,
                HuntPhase::Hunting => HUNTING,
            };
            out.extend_from_slice(&[HUNT, phase]);
            out.extend_from_slice(&hunt.seconds_left.to_be_bytes());
            out.extend_from_slice(&hunt.runners.bits().to_be_bytes());
            out.extend_from_slice(&hunt.hunters.bits().to_be_bytes());
        }
        Some(Mode::WhereAmI(game)) => {
            let phase = match game.phase {
                RoundPhase::Look => LOOK,
                RoundPhase::Back => BACK,
                RoundPhase::Seek => SEEK,
                RoundPhase::Rest => REST,
            };
            let (level, area) = game.place.unwrap_or((0, 0));
            out.extend_from_slice(&[WHERE_AM_I, phase]);
            out.extend_from_slice(&game.seconds_left.to_be_bytes());
            out.push(game.trip);
            out.extend_from_slice(&level.to_be_bytes());
            out.push(area);
        }
        Some(Mode::Tag(tag)) => {
            let phase = match tag.phase {
                TagPhase::HeadStart => HEAD_START,
                TagPhase::Tagging => TAGGING,
            };
            out.extend_from_slice(&[TAG, phase]);
            out.extend_from_slice(&tag.seconds_left.to_be_bytes());
            out.push(tag.it.map_or(NOBODY, PlayerId::get));
        }
    }
}

/// The game of tag the wire's fields after its code say, if they say one: a phase there is,
/// no more seconds than a phase may have, and as who is it a player's number or nobody.
pub(crate) fn tag(phase: u8, seconds_left: u16, it: u8) -> Option<Tag> {
    let phase = match phase {
        HEAD_START => TagPhase::HeadStart,
        TAGGING => TagPhase::Tagging,
        _ => return None,
    };
    let it = match it {
        NOBODY => None,
        number => Some(PlayerId::new(number)?),
    };
    (seconds_left <= MAX_PHASE_SECONDS).then_some(Tag {
        phase,
        seconds_left,
        it,
    })
}

/// The hunt the wire's fields after its code say, if they say one: a phase there is, no more
/// seconds than a phase may have, and nobody on both sides.
pub(crate) fn hunt(phase: u8, seconds_left: u16, runners: u16, hunters: u16) -> Option<Hunt> {
    let phase = match phase {
        HEAD_START => HuntPhase::HeadStart,
        HUNTING => HuntPhase::Hunting,
        _ => return None,
    };
    let fits = seconds_left <= MAX_PHASE_SECONDS && runners & hunters == 0;
    fits.then_some(Hunt {
        phase,
        seconds_left,
        runners: PlayerSet::from_bits(runners),
        hunters: PlayerSet::from_bits(hunters),
    })
}

/// The game of "Where am I?" the wire's fields after its code say, if they say one: a phase
/// there is, no more seconds than a phase may have, and a place, a level past 0, in every phase
/// but the rest; no place is level and area 0.
pub(crate) fn where_am_i(
    phase: u8,
    seconds_left: u16,
    trip: u8,
    (level, area): (i16, u8),
) -> Option<WhereAmI> {
    let phase = match phase {
        LOOK => RoundPhase::Look,
        BACK => RoundPhase::Back,
        SEEK => RoundPhase::Seek,
        REST => RoundPhase::Rest,
        _ => return None,
    };
    let place = match phase {
        RoundPhase::Look | RoundPhase::Back | RoundPhase::Seek if level > 0 => Some((level, area)),
        RoundPhase::Rest if (level, area) == (0, 0) => None,
        _ => return None,
    };
    (seconds_left <= MAX_PHASE_SECONDS).then_some(WhereAmI {
        phase,
        seconds_left,
        trip,
        place,
    })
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
    use super::{HideAndSeek, Hunt, HuntPhase, Phase, PlayerSet};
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

    /// A hunter may go to a runner once the head start is over, and nobody else to anyone;
    /// whoever the message does not name yet hunts, as a joiner does.
    #[test]
    fn only_a_hunter_stalks_and_only_a_runner_once_the_head_start_is_over() {
        let mut hunt = Hunt {
            phase: HuntPhase::HeadStart,
            seconds_left: 10,
            runners: [id(0)].into_iter().collect(),
            hunters: [id(1), id(2)].into_iter().collect(),
        };
        assert!(!hunt.may_stalk(id(1), id(0)), "not during the head start");
        hunt.phase = HuntPhase::Hunting;
        assert!(hunt.may_stalk(id(1), id(0)));
        assert!(!hunt.may_stalk(id(1), id(2)), "not to another hunter");
        assert!(!hunt.may_stalk(id(0), id(1)), "a runner does not stalk");
        assert!(hunt.is_hunter(id(5)) && hunt.may_stalk(id(5), id(0)));
        assert!(!hunt.may_stalk(id(1), id(5)), "nor to whoever is not named");
    }
}
