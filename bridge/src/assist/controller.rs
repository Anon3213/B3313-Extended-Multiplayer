//! The game's controller, as the bridge holds it: still, while the game being played says to,
//! and for a bot's presses, and let go again.

use super::{Assist, STALLED};
use crate::bots::Bots;
use crate::mailbox::{HeldPad, Mailbox};
use crate::people::People;
use crate::ram::ProcessMemory;
use crate::travel::{GameMoves, Moves, Order, Origin, Report, Seen, Travel};
use b3313_protocol::PlayerId;
use std::collections::VecDeque;
use std::io;
use std::time::Instant;

/// How many of the game's frames each hold of the controller still lasts, and how few may be
/// left of it before it is given again: two seconds at the game's thirty a second, so that one
/// a bridge stopped giving lets go soon, given again long before it runs out.
const STILL_FRAMES: u16 = 60;
const STILL_RENEW_BELOW: u16 = 30;

/// A bot's `press` under way: the holds still to come after the one the game has, and the
/// ticket the bot is told the end under.
#[derive(Debug)]
pub(super) struct Pressing {
    pub(super) ticket: u32,
    pub(super) steps: VecDeque<HeldPad>,
}

impl Assist {
    /// Holds the controller still while the game being played says to, as a seeker's while
    /// the hiders hide, and lets go once it no longer does. What Mario was sent to do ends as
    /// the hold begins, and a bot's press with it.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read or written.
    pub(super) fn hold_still<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        people: &mut People,
        me: PlayerId,
        now: Instant,
    ) -> io::Result<()> {
        let game = people.game();
        let why = if game.holds_still(me, now) {
            Some(game.why_still())
        } else {
            let stalled = self.stalled_until.is_some_and(|until| now < until);
            stalled.then_some(STALLED)
        };
        if why.is_none() && self.stalled_until.is_some_and(|until| now >= until) {
            self.stalled_until = None;
        }
        if (why.is_none() && self.held_still.is_none()) || !mailbox.is_ready()? {
            return Ok(());
        }
        let Some(why) = why else {
            self.held_still = None;
            return mailbox.hold_pad(&HeldPad::default());
        };
        if self.held_still.replace(why).is_none() {
            let mut moves = GameMoves { mailbox };
            if self.travel.doing().is_some() {
                let reports = self.travel.halt(why, &mut moves)?;
                self.report(people, &reports);
            }
            match &mut self.bots {
                Some(bots) => end_press(&mut self.pressing, bots, false),
                None => self.pressing = None,
            }
            self.bot_holds = false;
        }
        if mailbox.pad_frames_left()? < STILL_RENEW_BELOW {
            let held = HeldPad {
                frames: STILL_FRAMES,
                ..HeldPad::default()
            };
            mailbox.hold_pad(&held)?;
        }
        Ok(())
    }

    /// Goes on with the bot's `press`: gives the game the next hold once it has counted the
    /// last one down, and tells the bot when the last is over. The game reads the controller
    /// once a frame and the bridge looks oftener, so the next hold is there before the game
    /// reads again, and no frame between two holds is the player's own controller's.
    pub(super) fn press_on<M: ProcessMemory>(&mut self, mailbox: &Mailbox<M>) -> io::Result<()> {
        let Some(pressing) = &mut self.pressing else {
            return Ok(());
        };
        if mailbox.pad_frames_left()? > 0 {
            return Ok(());
        }
        if let Some(next) = pressing.steps.pop_front() {
            return mailbox.hold_pad(&next);
        }
        self.bot_holds = false;
        match &mut self.bots {
            Some(bots) => end_press(&mut self.pressing, bots, true),
            None => self.pressing = None,
        }
        Ok(())
    }
}

/// Lets go of the controller the bot held, if `bot_holds` says it does.
pub(super) fn release<M: ProcessMemory>(
    bot_holds: &mut bool,
    mailbox: &Mailbox<M>,
) -> io::Result<()> {
    if std::mem::take(bot_holds) {
        mailbox.hold_pad(&HeldPad::default())?;
    }
    Ok(())
}

/// Ends the bot's press, if one is under way, and tells the bot so: `done` if every hold of
/// it was held.
pub(super) fn end_press(pressing: &mut Option<Pressing>, bots: &mut Bots, done: bool) {
    if let Some(ended) = pressing.take() {
        let report = Report {
            origin: Origin::Bot(ended.ticket),
            done,
            words: if done { "Pressed." } else { "Stopped." }.to_owned(),
        };
        bots.report(ended.ticket, &report);
    }
}

/// The bot takes the controller back from whatever Mario was sent to do, and from a press of
/// its own still under way: whoever sent each is told it ended.
pub(super) fn take_controller(
    (travel, pressing): (&mut Travel, &mut Option<Pressing>),
    bots: &mut Bots,
    people: &mut People,
    seen: &Seen<'_>,
    moves: &mut impl Moves,
) -> io::Result<()> {
    if travel.doing().is_some() {
        let (_, reports) = travel.order(Order::Stop, Origin::Chat, seen, moves)?;
        for report in &reports {
            match report.origin {
                Origin::Bot(ticket) => bots.report(ticket, report),
                Origin::Chat | Origin::Stalk | Origin::Game => people.say_here(&report.words),
            }
        }
    }
    end_press(pressing, bots, false);
    Ok(())
}
