//! A bot's pictures of the game: the one its memory holds, with the chat and the names kept
//! back blanked, or one it has yet to draw with numbers for names.

use super::Assist;
use crate::bots::{self, Blanked, Bots, Shot};
use crate::game;
use crate::mailbox::{Mailbox, NameTags, RemoteSlot};
use crate::people::{ChatDrawn, People};
use crate::ram::ProcessMemory;
use std::io;
use std::time::{Duration, Instant};

/// What a bot asking for a picture of the recompiled game is told.
pub(super) const NO_PICTURE_KEPT: &str = "This game is the recompiled one, which keeps no \
    picture of the game where the bridge can read it: no picture can be taken.";

/// Answers a bot's `picture` with the one the game's memory holds now, or refuses it if there
/// is none. Blanked in it as `shot` asks: the chat as `drawn`, and the names the game drew
/// over the Marios of the players in `kept_back` and its list of players, if it drew that, by
/// where the game says it drew them in its last few frames. That is read before the picture
/// and again after, as the game may draw a frame meanwhile; none of it for none kept back.
pub(super) fn take_picture<M: ProcessMemory>(
    bots: &mut Bots,
    ticket: u32,
    shot: &Shot,
    mailbox: &Mailbox<M>,
    drawn: Option<ChatDrawn>,
    kept_back: &[RemoteSlot],
) -> io::Result<()> {
    let names_drawn = || -> io::Result<Option<NameTags>> {
        if kept_back.is_empty() {
            return Ok(None);
        }
        mailbox.name_tags()
    };
    let before = names_drawn()?;
    let Some(pixels) = game::frame(mailbox.ram())? else {
        bots.refuse(
            ticket,
            "The game's memory holds no picture now: the screen may be black, as it is \
             between two areas, so ask again in a moment. If it never holds one, this \
             emulator draws only on the graphics card: BOTS.md says which settings keep one.",
        );
        return Ok(());
    };
    let after = names_drawn()?;
    let mut blanked = Blanked {
        // Blanked only while the game draws rows there, or just did.
        chat: drawn.and_then(|drawn| shot.chat.blanks(&drawn)),
        ..Blanked::default()
    };
    for told in [before, after].into_iter().flatten() {
        blanked.list |= told.list;
        let theirs = told
            .tags
            .into_iter()
            .filter(|tag| kept_back.contains(&tag.slot));
        blanked.names.extend(theirs);
    }
    let picture = bots::picture(&pixels, shot.scale, shot.bits, shot.format, &blanked);
    bots.reply(ticket, picture);
    Ok(())
}

/// A picture a bot asked for with names kept back, of a game built before it said where it
/// draws names (`Mailbox::name_tags`). Such a game draws each player's name over them, where
/// the bridge cannot know to blank it: so the game is told their numbers for names, the picture
/// is taken once it has drawn those, and the names are put back, which whoever watches that
/// game sees blink.
#[derive(Debug)]
pub(super) struct Shooting {
    pub(super) ticket: u32,
    pub(super) shot: Shot,
    pub(super) asked: Instant,
    /// The game's frame count when it was first seen to have the numbers.
    pub(super) numbered_at: Option<u32>,
}

/// How many frames after the game was given the numbers its picture in memory is one drawn
/// with them: the frame it was building may have had the names, the next has the numbers, and
/// the emulator may copy a finished picture into the game's memory a frame late.
const FRAMES_TO_DRAW: u32 = 4;
/// How long a picture waits for those frames before it is refused, as when the game is paused
/// in the emulator.
const SHOT_WITHIN: Duration = Duration::from_secs(2);

impl Assist {
    /// Goes on with a picture that waits for the game to draw numbers for names: takes it
    /// once the game has, refuses it if that takes too long, and has the names put back.
    pub(super) fn shoot_on<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        people: &mut People,
        now: Instant,
    ) -> io::Result<()> {
        let Some(shooting) = &mut self.shooting else {
            return Ok(());
        };
        let frames = mailbox.frames_run()?;
        if shooting.numbered_at.is_none() && people.has_told_names() {
            shooting.numbered_at = Some(frames);
        }
        let numbered = shooting.numbered_at;
        let is_drawn = numbered.is_some_and(|at| frames.wrapping_sub(at) >= FRAMES_TO_DRAW);
        let is_late = now.saturating_duration_since(shooting.asked) >= SHOT_WITHIN;
        if !is_drawn && !is_late {
            return Ok(());
        }
        let Some(Shooting { ticket, shot, .. }) = self.shooting.take() else {
            return Ok(());
        };
        people.show_names_of(None);
        let Some(bots) = &mut self.bots else {
            return Ok(());
        };
        if is_drawn {
            let drawn = people.chat_on_screen(now);
            take_picture(bots, ticket, &shot, mailbox, drawn, &[])?;
        } else {
            bots.refuse(
                ticket,
                "The game drew no frame with the other players' names kept back, so no picture \
                 was taken: it may be paused in the emulator, or not yet in the session.",
            );
        }
        Ok(())
    }
}
