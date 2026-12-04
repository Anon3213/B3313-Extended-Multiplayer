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

use b3313_protocol::{Mode, Phase, PlayerId};
use std::time::{Duration, Instant};

/// The game played, as the server last said, and when that came.
#[derive(Debug, Default)]
pub(crate) struct GameMode {
    told: Option<(Mode, Instant)>,
}

impl GameMode {
    /// Takes what the server says is played now, which came at `now`, and says whether who
    /// is on which side, or whether anything is played, changed with it.
    pub(crate) fn take(&mut self, mode: Option<Mode>, now: Instant) -> bool {
        let sides = |mode: Option<Mode>| match mode {
            Some(Mode::HideAndSeek(game)) => Some(Some((game.seekers, game.hiders))),
            Some(Mode::Race(_) | Mode::Hunt(_) | Mode::WhereAmI(_)) => Some(None),
            None => None,
        };
        let before = sides(self.told.map(|(mode, _)| mode));
        self.told = mode.map(|mode| (mode, now));
        before != sides(mode)
    }

    /// Whether a game that may have the player wear another outfit than their own is played:
    /// hide-and-seek, whose seekers wear orange. A race dresses nobody.
    pub(crate) const fn dresses(&self) -> bool {
        matches!(self.told, Some((Mode::HideAndSeek(_), _)))
    }

    /// Whether `me` is to be shown nothing of `other` beyond what the game draws itself.
    pub(crate) fn hides(&self, me: PlayerId, other: PlayerId) -> bool {
        match self.told {
            Some((Mode::HideAndSeek(game), _)) => game.hides(me, other),
            Some((Mode::Race(_) | Mode::Hunt(_) | Mode::WhereAmI(_), _)) | None => false,
        }
    }

    /// Whether `me`'s controller is to be held still at `now`: a seeker's, while the hiders
    /// hide, for as long as the server last said that would be.
    pub(crate) fn holds_still(&self, me: PlayerId, now: Instant) -> bool {
        let Some((Mode::HideAndSeek(game), at)) = self.told else {
            return false;
        };
        let until = at + Duration::from_secs(u64::from(game.seconds_left));
        game.phase == Phase::Hiding && game.is_seeker(me) && now < until
    }
}

#[cfg(test)]
mod tests {
    use super::GameMode;
    use b3313_protocol::{HideAndSeek, Mode, Phase, PlayerId, PlayerSet, Race};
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
    }
}
