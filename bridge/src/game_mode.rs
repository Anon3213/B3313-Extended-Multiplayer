//! The game the session plays (`b3313_protocol::Mode`), as this bridge was last told it, and
//! what obeying it asks: the one place that says so, which the rest of the bridge asks.
//!
//! A seeker of hide-and-seek is shown nothing of a hider that their own game does not draw by
//! itself: no name over the hider's Mario (`People::show`), no mark of them on the minimap, no
//! place of theirs to go to, follow or tell a bot of (`assist::named`), and no tracking of them
//! (`tracking`); and while the hiders hide, the seeker's controller is held still (`Assist`).
//! The server, for its part, sends a seeker no hider's place outside the seeker's own area, nor
//! anywhere while the hiders hide (`server/src/hide_and_seek.rs`), so the game itself draws a
//! hider only where the seeker could see them. Within the area it must, to draw their Mario,
//! and the game's player list (held on the D-pad) then shows a row for them with no name and
//! the level and area of the seeker's own: the list is the game's own drawing, from the slot
//! its Mario is drawn from, which no bridge can change without hiding the Mario too.
//!
//! A race to one star asks nothing here: the rules hold warps off while it runs, and the hints
//! toward its star come in the chat. Its own reports of stars are `stars`'.
//!
//! A hunt hides nothing. A hunter wears orange, is held still through the runners' head start,
//! and may `/goto` a runner though warps are held off, after which `Assist` holds them still a
//! moment (`may_stalk`), so the runner has a chance to see them come.
//!
//! "Where am I?" sends everyone on trips, to the round's place and back to the start: `Assist`
//! takes each once by its number, as a `/warp` to its level and area, though warps are held off,
//! and of a trip to the round's place that fails tells the player only its level.
//!
//! Tag hides nothing either. Whoever is it wears orange and is held still through the others'
//! head start, as a hunter is.

use b3313_protocol::{HuntPhase, Mode, Phase, PlayerId, RoundPhase, TagPhase};
use std::time::{Duration, Instant};

/// The game played, as the server last said, and when that came.
#[derive(Debug, Default)]
pub(crate) struct GameMode {
    told: Option<(Mode, Instant)>,
}

impl GameMode {
    /// Takes what the server says is played now, which came at `now`, and says whether whom
    /// the game hides from whom may have changed with it: whether anything is played, or who
    /// seeks and who hides in hide-and-seek, the one game that hides anyone. The sides of the
    /// other games change nothing hidden, and are not reported.
    pub(crate) fn take(&mut self, mode: Option<Mode>, now: Instant) -> bool {
        let sides = |mode: Option<Mode>| match mode {
            Some(Mode::HideAndSeek(game)) => Some(Some((game.seekers, game.hiders))),
            Some(Mode::Race(_) | Mode::Hunt(_) | Mode::WhereAmI(_) | Mode::Tag(_)) => Some(None),
            None => None,
        };
        let before = sides(self.told.map(|(mode, _)| mode));
        self.told = mode.map(|mode| (mode, now));
        before != sides(mode)
    }

    /// Whether a game that may have the player wear another outfit than their own is played:
    /// hide-and-seek, whose seekers wear orange, a hunt, whose hunters do, or tag, where
    /// whoever is it does. A race dresses nobody.
    pub(crate) const fn dresses(&self) -> bool {
        matches!(
            self.told,
            Some((Mode::HideAndSeek(_) | Mode::Hunt(_) | Mode::Tag(_), _))
        )
    }

    /// What is played, as the server last said it.
    pub(crate) const fn mode(&self) -> Option<&Mode> {
        match &self.told {
            Some((mode, _)) => Some(mode),
            None => None,
        }
    }

    /// Whether `me` is to be shown nothing of `other` beyond what the game draws itself.
    pub(crate) fn hides(&self, me: PlayerId, other: PlayerId) -> bool {
        match self.told {
            Some((Mode::HideAndSeek(game), _)) => game.hides(me, other),
            Some((Mode::Race(_) | Mode::Hunt(_) | Mode::WhereAmI(_) | Mode::Tag(_), _)) | None => {
                false
            }
        }
    }

    /// Whether `me`'s controller is to be held still at `now`: a seeker's while the hiders
    /// hide, a hunter's through the runners' head start, and that of whoever is it through
    /// the others' head start at tag, for as long as the server last said that would be.
    pub(crate) fn holds_still(&self, me: PlayerId, now: Instant) -> bool {
        let Some((mode, at)) = self.told else {
            return false;
        };
        let (held, seconds_left) = match mode {
            Mode::HideAndSeek(game) => (
                game.phase == Phase::Hiding && game.is_seeker(me),
                game.seconds_left,
            ),
            Mode::Hunt(hunt) => (
                hunt.phase == HuntPhase::HeadStart && hunt.is_hunter(me),
                hunt.seconds_left,
            ),
            Mode::Tag(tag) => (
                tag.phase == TagPhase::HeadStart && tag.is_it(me),
                tag.seconds_left,
            ),
            Mode::Race(_) | Mode::WhereAmI(_) => (false, 0),
        };
        held && now < at + Duration::from_secs(u64::from(seconds_left))
    }

    /// Whether a game is played that counts the players' deaths, which a bot's `heal` would
    /// keep from coming: a hunt, whose runners lose their lives, and hide-and-seek, whose
    /// hider who dies seeks.
    pub(crate) const fn counts_deaths(&self) -> bool {
        matches!(self.told, Some((Mode::Hunt(_) | Mode::HideAndSeek(_), _)))
    }

    /// Whether a game is played that holds warps off while it runs, as each of them does
    /// (the server's `Game::holds_off`): so warps refused now are refused for the game, and
    /// not for the session's rules alone.
    pub(crate) const fn holds_warps_off(&self) -> bool {
        matches!(
            self.told,
            Some((
                Mode::HideAndSeek(_)
                    | Mode::Race(_)
                    | Mode::Hunt(_)
                    | Mode::WhereAmI(_)
                    | Mode::Tag(_),
                _
            ))
        )
    }

    /// What the player is told of what would move Mario while `holds_still` holds them.
    pub(crate) const fn why_still(&self) -> &'static str {
        match self.told {
            Some((Mode::Hunt(_), _)) => {
                "You hunt: your controller is held still for the runners' head start."
            }
            Some((Mode::Tag(_), _)) => {
                "You are it: your controller is held still for the others' head start."
            }
            _ => "You seek: your controller is held still until the hiders have hidden.",
        }
    }

    /// The trip the game asks to take the player on, if it asks one: its number, which is new
    /// for each, and the level and area, which the player is taken to as `/warp` would.
    pub(crate) const fn trip(&self) -> Option<(u8, (i16, u8))> {
        match self.told {
            Some((Mode::WhereAmI(game), _)) => match game.place {
                Some(place) => Some((game.trip, place)),
                None => None,
            },
            _ => None,
        }
    }

    /// Whether the game's trip is the one that shows the player a round's place, which they
    /// are then to find their own way back to.
    pub(crate) const fn trip_shows_place(&self) -> bool {
        matches!(
            self.told,
            Some((Mode::WhereAmI(game), _)) if matches!(game.phase, RoundPhase::Look)
        )
    }

    /// Whether a game that sends the player on trips is played, whose trips' numbers count.
    pub(crate) const fn takes_trips(&self) -> bool {
        matches!(self.told, Some((Mode::WhereAmI(_), _)))
    }

    /// Whether `me` may go to `other` by `/goto` though warps are held off: a hunter to a
    /// runner, once the head start is over.
    pub(crate) fn may_stalk(&self, me: PlayerId, other: PlayerId) -> bool {
        match self.told {
            Some((Mode::Hunt(hunt), _)) => hunt.may_stalk(me, other),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::GameMode;
    use b3313_protocol::{
        HideAndSeek, Hunt, HuntPhase, Mode, Phase, PlayerId, PlayerSet, Race, Tag, TagPhase,
    };
    use std::time::{Duration, Instant};

    fn id(number: u8) -> PlayerId {
        PlayerId::new(number).unwrap_or_else(|| unreachable!("{number} is a player's number"))
    }

    fn told(phase: Phase, seconds_left: u16) -> Mode {
        Mode::HideAndSeek(HideAndSeek {
            phase,
            seconds_left,
            seekers: [id(0)].into_iter().collect(),
            hiders: [id(1), id(2)].into_iter().collect::<PlayerSet>(),
        })
    }

    /// A seeker is held for as long as the hiding time the server last said, and no longer
    /// though nothing more comes; a hider never is, nor anyone once seeking begins.
    #[test]
    fn a_seeker_is_held_still_for_the_hiding_time_alone() {
        let now = Instant::now();
        let mut mode = GameMode::default();
        assert!(!mode.holds_still(id(0), now) && !mode.hides(id(0), id(1)));
        mode.take(Some(told(Phase::Hiding, 20)), now);
        assert!(mode.holds_still(id(0), now + Duration::from_secs(19)));
        assert!(!mode.holds_still(id(0), now + Duration::from_secs(20)));
        assert!(!mode.holds_still(id(1), now), "a hider moves");
        assert!(mode.holds_still(id(5), now), "a player just come seeks");
        assert!(mode.hides(id(0), id(1)) && !mode.hides(id(1), id(0)));
        mode.take(Some(told(Phase::Seeking, 300)), now);
        assert!(!mode.holds_still(id(0), now) && mode.hides(id(0), id(2)));
        mode.take(None, now);
        assert!(!mode.dresses() && !mode.hides(id(0), id(2)));
    }

    /// A race holds nobody still, hides nobody from anyone and dresses nobody: what changes
    /// for it is that warps are off, which the rules say.
    #[test]
    fn a_race_asks_nothing_of_the_bridge_but_what_the_rules_say() {
        let now = Instant::now();
        let mut mode = GameMode::default();
        mode.take(Some(told(Phase::Hiding, 20)), now);
        assert!(mode.dresses());
        assert!(mode.take(Some(Mode::Race(Race { seconds_left: 600 })), now));
        assert!(!mode.holds_still(id(0), now) && !mode.hides(id(0), id(1)));
        assert!(!mode.dresses());
        assert!(!mode.take(Some(Mode::Race(Race { seconds_left: 599 })), now));
        // Its warps are off for the game, and nobody's deaths count in it.
        assert!(mode.holds_warps_off() && !mode.counts_deaths());
        mode.take(Some(told(Phase::Seeking, 300)), now);
        assert!(
            mode.holds_warps_off() && mode.counts_deaths(),
            "a hider who dies seeks"
        );
        mode.take(None, now);
        assert!(!mode.holds_warps_off() && !mode.counts_deaths());
    }

    /// A hunter is held through the head start and may go to a runner after it; a runner is
    /// never held, nobody is hidden, and hunters are dressed.
    #[test]
    fn a_hunter_is_held_through_the_head_start_and_may_go_to_a_runner_after() {
        let now = Instant::now();
        let mut mode = GameMode::default();
        let hunt = |phase| {
            Mode::Hunt(Hunt {
                phase,
                seconds_left: 10,
                runners: [id(1)].into_iter().collect(),
                hunters: [id(0), id(2)].into_iter().collect(),
            })
        };
        mode.take(Some(hunt(HuntPhase::HeadStart)), now);
        assert!(mode.dresses() && !mode.hides(id(0), id(1)));
        assert!(mode.holds_still(id(0), now + Duration::from_secs(9)));
        assert!(!mode.holds_still(id(0), now + Duration::from_secs(10)));
        assert!(!mode.holds_still(id(1), now), "a runner runs");
        assert!(mode.why_still().contains("head start"));
        assert!(!mode.may_stalk(id(0), id(1)), "not during the head start");
        mode.take(Some(hunt(HuntPhase::Hunting)), now);
        assert!(!mode.holds_still(id(0), now));
        assert!(mode.may_stalk(id(0), id(1)) && !mode.may_stalk(id(0), id(2)));
        assert!(!mode.may_stalk(id(1), id(0)));
        mode.take(None, now);
        assert!(!mode.may_stalk(id(0), id(1)) && !mode.dresses());
    }

    /// Whoever is it at tag is held through the head start alone, and nobody else ever is;
    /// nobody is hidden, nobody may stalk, and whoever is it is dressed.
    #[test]
    fn whoever_is_it_is_held_through_the_head_start_alone() {
        let now = Instant::now();
        let mut mode = GameMode::default();
        let tag = |phase, it| {
            Mode::Tag(Tag {
                phase,
                seconds_left: 10,
                it,
            })
        };
        assert!(mode.take(Some(tag(TagPhase::HeadStart, Some(id(1)))), now));
        assert!(mode.dresses() && !mode.hides(id(0), id(1)));
        assert!(mode.holds_still(id(1), now + Duration::from_secs(9)));
        assert!(!mode.holds_still(id(1), now + Duration::from_secs(10)));
        assert!(!mode.holds_still(id(0), now), "the others run");
        assert!(mode.why_still().contains("You are it"));
        assert!(!mode.may_stalk(id(1), id(0)));
        // Who is it changing is no change of sides that hide anyone.
        assert!(!mode.take(Some(tag(TagPhase::Tagging, Some(id(0)))), now));
        assert!(!mode.holds_still(id(0), now) && !mode.holds_still(id(1), now));
        mode.take(Some(tag(TagPhase::HeadStart, None)), now);
        assert!(!mode.holds_still(id(1), now), "nobody named is held");
    }
}
