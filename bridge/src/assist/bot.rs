//! The bot that plays the game through the bot API: what it asks, answered or carried out,
//! what it is told each turn, and what ends with it when it goes.

use super::controller::{Pressing, end_press, release, take_controller};
use super::landing::landing;
use super::picture::{NO_PICTURE_KEPT, Shooting, take_picture};
use super::{
    Assist, BotNotice, NO_HEALING_IN_GAME, NOT_IN_A_LEVEL, is_for_a_role, ticking, warps_off,
};
use crate::bots::{self, Asked, Request, Ticking};
use crate::client::Connection;
use crate::game;
use crate::json::Value;
use crate::mailbox::Mailbox;
use crate::people::People;
use crate::ram::ProcessMemory;
use crate::travel::{GameMoves, Order, Origin, Seen};
use b3313_protocol::{Message, Rule};
use std::collections::VecDeque;
use std::io;
use std::time::Duration;

/// How long after the others were told of a bot they are told again when one says hello: a
/// bot that connects over and over is not to fill the chat.
const ANNOUNCE_AGAIN_AFTER: Duration = Duration::from_secs(300);

/// What the bot asked, and whether it left, while the game was not ready to be asked.
#[derive(Debug, Default)]
pub(super) struct Held {
    pub(super) asked: Vec<Asked>,
    pub(super) bot_left: bool,
}

/// The most requests kept for a game that is not ready; more are refused.
const HELD_MOST: usize = 64;

impl Assist {
    /// Turns the bot API off while the session has bots turned off, and on again once it
    /// allows them, saying which. A bot playing is let go at its next look, as one that left
    /// is: what it held and sent Mario to do ends.
    pub(super) fn obey_bots_rule(&mut self, allowed: bool, notices: &mut impl FnMut(BotNotice)) {
        let Some(bots) = &mut self.bots else {
            return;
        };
        if bots.is_on() == allowed {
            return;
        }
        bots.turn_off((!allowed).then_some(bots::BOTS_TURNED_OFF));
        if !allowed {
            notices(BotNotice::TurnedOff);
        } else if let Ok(address) = bots.address() {
            notices(BotNotice::Listening(address));
        }
    }

    /// Tells the bot what this turn brought: what was said, who came to another area, and
    /// the state, if it watches and is due it. Whether the bot was let go, for not reading
    /// what it is sent.
    pub(super) fn tell(
        &mut self,
        seen: &Seen<'_>,
        heard: Vec<(Option<String>, String)>,
        my_name: Option<&str>,
        ticking: Ticking,
    ) -> bool {
        let Some(bots) = &mut self.bots else {
            return false;
        };
        for (from, words) in heard {
            bots.tell(&bots::chat(from.as_deref(), &words));
        }
        for news in self.arrivals.moved(seen, my_name) {
            bots.tell(&news);
        }
        if bots.is_watch_due(seen.now) {
            bots.tell(&bots::state(seen, self.travel.doing(), ticking));
        }
        bots.flush()
    }

    /// The bot is gone: the player is told, the controller it held is let go, and what it sent
    /// Mario to do ends. What the player sent him to do goes on.
    pub(super) fn bot_gone<M: ProcessMemory>(
        &mut self,
        seen: &Seen<'_>,
        mailbox: &Mailbox<M>,
        people: &mut People,
        notices: &mut impl FnMut(BotNotice),
    ) -> io::Result<()> {
        notices(BotNotice::Left);
        // Its press is for nobody now, and the bot it would be told to is gone; so is a
        // picture it waited for, and the game has everyone's names again.
        self.pressing = None;
        self.shooting = None;
        people.show_names_of(None);
        release(&mut self.bot_holds, mailbox)?;
        if matches!(self.travel.origin(), Some(Origin::Bot(_))) {
            let mut moves = GameMoves { mailbox };
            let (_, reports) = self
                .travel
                .order(Order::Stop, Origin::Chat, seen, &mut moves)?;
            self.report(people, &reports);
        }
        Ok(())
    }

    /// Keeps what the bot asked for a turn when the game is ready, refusing what is past
    /// `HELD_MOST`: a bot asking over and over of a game that is not coming back is no reason
    /// to keep its requests without end.
    pub(super) fn hold(&mut self, asked: Vec<Asked>, bot_left: bool) {
        self.held.bot_left = bot_left;
        for one in asked {
            if self.held.asked.len() < HELD_MOST {
                self.held.asked.push(one);
            } else if let Some(bots) = &mut self.bots {
                bots.refuse(one.ticket, "the game is not ready; ask again once it is");
            }
        }
    }

    /// Answers one request of the bot's.
    pub(super) fn answer<M: ProcessMemory>(
        &mut self,
        asked: Asked,
        seen: &Seen<'_>,
        mailbox: &Mailbox<M>,
        connection: &mut Connection,
        people: &mut People,
        notices: &mut impl FnMut(BotNotice),
    ) -> io::Result<()> {
        let Asked { request, ticket } = asked;
        let me = connection.player();
        let ram = mailbox.ram();
        let Some(bots) = &mut self.bots else {
            return Ok(());
        };
        match request {
            Request::Hello => {
                notices(BotNotice::Connected);
                // The others cannot tell a bot from a person, so they are told, as this
                // player's own line.
                let is_news = self.announced.is_none_or(|told| {
                    seen.now.saturating_duration_since(told) >= ANNOUNCE_AGAIN_AFTER
                });
                if is_news && let Some(line) = Message::new(bots::ANNOUNCEMENT) {
                    connection.queue_say(line);
                    self.announced = Some(seen.now);
                }
                let welcome = bots::welcome(mailbox.game()?, me, people.name_of(me));
                bots.reply(ticket, welcome);
            }
            Request::Help => bots.reply(ticket, bots::help()),
            Request::Look => {
                let state = bots::state(seen, self.travel.doing(), ticking(mailbox)?);
                bots.reply(ticket, state);
            }
            Request::Map => {
                let map = bots::map(seen, &game::areas(ram)?, &game::things(ram)?);
                bots.reply(ticket, map);
            }
            Request::Objects(_) if !seen.in_level => bots.refuse(ticket, NOT_IN_A_LEVEL),
            Request::Objects(which) => {
                let objects = bots::objects(seen, &game::areas(ram)?, &game::things(ram)?, &which);
                bots.reply(ticket, objects);
            }
            Request::Picture(_) if self.no_picture => bots.refuse(ticket, NO_PICTURE_KEPT),
            // Made on the session's thread, and each one large: none for a bot that has not
            // read what it was sent.
            Request::Picture(_) if bots.is_backed_up() => bots.refuse(
                ticket,
                "Much of what you were sent is still unread: read it, then ask for a picture.",
            ),
            // With no name to keep back, the picture the game has now; with names a game
            // that says where it draws them, that picture with them blanked; else one it has
            // yet to draw, with numbers for names.
            Request::Picture(shot) if !people.has_names_beyond(&shot.names, me) => {
                let drawn = people.chat_on_screen(seen.now);
                take_picture(bots, ticket, &shot, mailbox, drawn, &[])?;
            }
            Request::Picture(shot) if mailbox.name_tags()?.is_some() => {
                let kept_back = people.slots_kept_back(&shot.names, me);
                let drawn = people.chat_on_screen(seen.now);
                take_picture(bots, ticket, &shot, mailbox, drawn, &kept_back)?;
            }
            Request::Picture(_) if self.shooting.is_some() => bots.refuse(
                ticket,
                "A picture is being taken: ask for the next once that one has come.",
            ),
            Request::Picture(shot) => {
                people.show_names_of(Some(shot.names.clone()));
                self.shooting = Some(Shooting {
                    ticket,
                    shot,
                    asked: seen.now,
                    numbered_at: None,
                });
            }
            // Judged as the line the server will read: cleaning drops what is not printable
            // ASCII and the spaces at its ends, which could otherwise hide a command's slash.
            Request::Say(words) => match Message::new(&words) {
                Some(line) if is_for_a_role(&line) => bots.refuse(
                    ticket,
                    "A bot may not give a command that takes the host's or a moderator's role: \
                     the player whose game this is gives those themselves.",
                ),
                Some(line) => {
                    connection.queue_say(line);
                    bots.reply(ticket, ok());
                }
                None => bots.refuse(ticket, "nothing to say: a line needs a letter or digit"),
            },
            acting => self.act(acting, ticket, seen, mailbox, people)?,
        }
        Ok(())
    }

    /// Carries out a request of the bot's that takes the controller, moves Mario or changes
    /// him.
    fn act<M: ProcessMemory>(
        &mut self,
        request: Request,
        ticket: u32,
        seen: &Seen<'_>,
        mailbox: &Mailbox<M>,
        people: &mut People,
    ) -> io::Result<()> {
        let mut moves = GameMoves { mailbox };
        let Some(bots) = &mut self.bots else {
            return Ok(());
        };
        // Walking, the controller and healing play the game, as a bot may while bots are
        // allowed; whatever moves Mario as no player could is a warp.
        let warps_allowed = people.rules().allows(Rule::Warps);
        let held = self.held_still;
        match request {
            Request::Travel(order)
                if order != Order::Stop
                    && let Some(why) = held =>
            {
                bots.refuse(ticket, why);
            }
            Request::Pad(_) | Request::Press(_) | Request::Teleport(_) if let Some(why) = held => {
                bots.refuse(ticket, why);
            }
            Request::Travel(order) if order.warps() && !warps_allowed => {
                bots.refuse(ticket, warps_off(people));
            }
            Request::Teleport(_) if !warps_allowed => {
                bots.refuse(ticket, warps_off(people));
            }
            Request::Pad(pad) => {
                let (travel, pressing) = (&mut self.travel, &mut self.pressing);
                take_controller((travel, pressing), bots, people, seen, &mut moves)?;
                mailbox.hold_pad(&pad)?;
                self.bot_holds = pad.frames > 0;
                bots.reply(ticket, ok());
            }
            Request::Press(steps) => {
                let (travel, pressing) = (&mut self.travel, &mut self.pressing);
                take_controller((travel, pressing), bots, people, seen, &mut moves)?;
                let mut steps = VecDeque::from(steps);
                if let Some(first) = steps.pop_front() {
                    mailbox.hold_pad(&first)?;
                }
                self.bot_holds = true;
                self.pressing = Some(Pressing { ticket, steps });
                bots.started(ticket, "Pressing.");
            }
            Request::Travel(order) => {
                let stopping = order == Order::Stop;
                let (result, reports) =
                    self.travel
                        .order(order, Origin::Bot(ticket), seen, &mut moves)?;
                // An order taken replaces what the bot held the controller for, as one refused
                // leaves what Mario was doing as it was.
                if result.is_ok() {
                    release(&mut self.bot_holds, mailbox)?;
                    end_press(&mut self.pressing, bots, false);
                }
                match result {
                    Ok(_) if stopping => bots.reply(ticket, ok()),
                    Ok(doing) => bots.started(ticket, &doing),
                    Err(why) => bots.refuse(ticket, &why),
                }
                self.report(people, &reports);
            }
            Request::Teleport(target) => match landing(target, seen, mailbox.ram())? {
                Ok(position) => {
                    game::teleport(mailbox.ram(), position)?;
                    let pos = position.get().into();
                    let landed = Value::object([("type", "ok".into()), ("pos", pos)]);
                    bots.reply(ticket, landed);
                }
                Err(why) => bots.refuse(ticket, &why),
            },
            // The game played counts deaths, and a bot is not to keep its player from one.
            Request::Heal(_) if people.game().counts_deaths() => {
                bots.refuse(ticket, NO_HEALING_IN_GAME);
            }
            Request::Heal(_) if !seen.in_level => bots.refuse(ticket, NOT_IN_A_LEVEL),
            Request::Heal(lives) => {
                game::heal(mailbox.ram(), lives)?;
                bots.reply(ticket, ok());
            }
            // The requests that only ask, which `answer` has taken.
            Request::Hello
            | Request::Help
            | Request::Look
            | Request::Map
            | Request::Objects(_)
            | Request::Picture(_)
            | Request::Say(_) => {}
        }
        Ok(())
    }
}

fn ok() -> Value {
    Value::object([("type", "ok".into())])
}
