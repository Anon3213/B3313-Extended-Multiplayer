//! The list of players and the names over the others' Marios as a recompiled game draws them
//! itself, in sm64coopdx's manner: the list a panel in the middle of the screen, a row for each
//! player with their head, name, role and where they are, and each name over its Mario in the
//! color of their cap, larger the nearer, with their health over it if the player wants it.
//!
//! A game in an emulator draws both from the names the bridge writes into its mailbox
//! (`crate::people`). A recompiled game linked to the bridge (`crate::mod_link`) is given who
//! is in the session here instead, and meanwhile the bridge writes the emulator's code no
//! names of the others, so that it draws none over them; the game keeps the list's button from
//! that code itself. Where each player is and their health the game reads where the emulator's
//! code keeps them, the slots of the others' states, so they are not sent here.

use crate::mailbox::RemoteSlot;
use b3313_protocol::Role;

/// A player in the list, as the game is told of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Listed {
    /// The remote slot their state is drawn from, or none for the game's own player.
    pub slot: Option<RemoteSlot>,
    pub role: Role,
    /// The color of their cap, which their name is drawn in.
    pub color: [u8; 3],
    pub name: String,
    /// What follows the name: their stars, and for the game's own player the timer.
    pub after: String,
}

/// Everyone in the list, the game's own player first, and whether the player wants the
/// others' health shown over their names (`/health`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Players {
    pub health_shown: bool,
    pub rows: Vec<Listed>,
}

/// What a linked game was last told of the players, so that it is told again only of a
/// change.
#[derive(Debug, Default)]
pub(crate) struct PlayersTold(Option<Players>);

impl PlayersTold {
    /// The frame that tells the game `now`, if it is told it whole (as a game linked anew is)
    /// or it changed.
    pub(crate) fn frame(&mut self, whole: bool, now: Players) -> Option<Vec<u8>> {
        if !whole && self.0.as_ref() == Some(&now) {
            return None;
        }
        let frame = crate::mod_link::players_frame(&now);
        self.0 = Some(now);
        Some(frame)
    }

    /// The game no longer draws them: whatever it is told next is news.
    pub(crate) fn forget(&mut self) {
        self.0 = None;
    }
}
