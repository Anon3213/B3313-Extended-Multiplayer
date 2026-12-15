//! The player's own health and deaths, which their bridge puts into each state it sends
//! (`b3313_protocol::Vitals`): the server judges a game's catches and deaths by them, and the
//! other players' bridges count their deaths for the popups of a game that draws the chat.
//!
//! The game keeps no count of deaths, so one is counted here from his lives: each time they
//! are one fewer than a moment before, he died, whether to an enemy, a fall out of the level or
//! another player. More than one fewer at once is no death but another count of lives, as
//! a save file started anew or a bot's `heal` gives.

use b3313_protocol::Vitals;

/// What the bridge has seen of its own Mario's lives, and the deaths it counted from them.
#[derive(Debug, Default)]
pub(crate) struct OwnVitals {
    lives: Option<i8>,
    deaths: u8,
}

impl OwnVitals {
    /// Notes the lives and health the game has for Mario now, and gives what the state sent
    /// next is to carry.
    pub(crate) fn note(&mut self, lives: i8, health: i16) -> Vitals {
        if self
            .lives
            .is_some_and(|before| i16::from(before) - i16::from(lives) == 1)
        {
            self.deaths = self.deaths.wrapping_add(1);
        }
        self.lives = Some(lives);
        Vitals {
            health: Some(Vitals::wedges(health)),
            deaths: self.deaths,
        }
    }

    /// The game started again, whose lives are counted anew: what it has first is no death.
    pub(crate) const fn game_started_again(&mut self) {
        self.lives = None;
    }
}

#[cfg(test)]
mod tests {
    use super::OwnVitals;
    use b3313_protocol::Vitals;

    /// A life lost is a death, counted once; lives gained, a count set anew, or the first
    /// lives a game started again has, are none.
    #[test]
    fn a_life_lost_is_a_death_and_lives_set_anew_are_not() {
        let mut own = OwnVitals::default();
        let vitals = |health, deaths| Vitals {
            health: Some(health),
            deaths,
        };
        assert_eq!(own.note(4, 0x880), vitals(8, 0));
        assert_eq!(own.note(3, 0x480).deaths, 1, "one life lost");
        assert_eq!(own.note(3, 0x480).deaths, 1, "and counted once");
        assert_eq!(own.note(5, 0x880).deaths, 1, "a 1-up is no death");
        let set_anew = own.note(2, 0x880).deaths;
        assert_eq!(set_anew, 1, "three fewer at once is a count set anew");
        own.game_started_again();
        let begun = own.note(1, 0x880).deaths;
        assert_eq!(begun, 1, "a game started again begins its count");
        assert_eq!(own.note(0, 0x00FF), vitals(0, 2));
    }
}
