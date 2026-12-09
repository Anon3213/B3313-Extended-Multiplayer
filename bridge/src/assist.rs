//! What a bridge does for its player beyond the session itself: the commands they send for
//! their own game (`/warp`, `/goto`, `/follow`, `/stop`; `travel`), and a bot that plays the
//! game through the bot API (`bots`). The session's loop gives it a turn each time round
//! (`Assist::turn`).

use crate::bots::{self, Arrivals, Asked, Blanked, Bots, Request, Shot, Target, Ticking};
use crate::client::Connection;
use crate::game;
use crate::interpolation::Interpolator;
use crate::json::Value;
use crate::mailbox::{HeldPad, Mailbox, NameTags, RemoteSlot};
use crate::people::{ChatDrawn, People};
use crate::ram::{N64Ram, ProcessMemory};
use crate::travel::{self, GameMoves, Moves, Order, Origin, Other, Report, Seen, Travel};
use b3313_protocol::{Message, PlayerId, PlayerState, Rule, Rules, Whereabouts};
use std::collections::VecDeque;
use std::io;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

const NOT_IN_A_LEVEL: &str = "Mario is not in a level now.";
/// What a bot asking to heal Mario is told while the game played counts deaths.
const NO_HEALING_IN_GAME: &str =
    "The game being played counts deaths: a bot may not heal Mario until it ends.";

/// How often the game is looked at for a bot that asks nothing, and Mario is sent nowhere: for
/// the news of who moved where, and the state it watches, which it is sent no oftener.
const WATCH_EVERY: Duration = bots::WATCH_FASTEST;

/// Answers a bot's `picture` with the one the game's memory holds now, or refuses it if there
/// is none. Blanked in it as `shot` asks: the chat as `drawn`, and the names the game drew
/// over the Marios of the players in `kept_back` and its list of players, if it drew that, by
/// where the game says it drew them in its last few frames. That is read before the picture
/// and again after, as the game may draw a frame meanwhile; none of it for none kept back.
fn take_picture<M: ProcessMemory>(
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

/// What a session reports of its bot API, for the player to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BotNotice {
    /// Bots may connect here.
    Listening(SocketAddr),
    /// The port asked for could not be opened, for this reason: no bot can connect.
    Unavailable(String),
    /// A bot said hello.
    Connected,
    /// The bot connected went.
    Left,
    /// The session has bots turned off: a bot that connects is told so, and one playing was
    /// let go. `Listening` says when they are allowed again.
    TurnedOff,
}

impl BotNotice {
    /// The notice in a sentence.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Listening(address) => format!("A bot can connect to this game at {address}."),
            Self::Unavailable(why) => format!("No bot can connect to this game: {why}."),
            Self::Connected => "A bot is playing this game.".to_owned(),
            Self::Left => "The bot playing this game left.".to_owned(),
            Self::TurnedOff => {
                "Bots are turned off in this session: no bot can play this game.".to_owned()
            }
        }
    }
}

/// The player's travels and their bot, from one turn of the session to the next.
#[derive(Debug, Default)]
pub(crate) struct Assist {
    travel: Travel,
    bots: Option<Bots>,
    arrivals: Arrivals,
    /// Whether the bot holds the controller, which must be let go when it leaves.
    bot_holds: bool,
    /// When the game was last looked at for a bot that only watches.
    looked: Option<Instant>,
    /// What the bot asked while the game was not ready.
    held: Held,
    /// The bot's `press` under way, if one is.
    pressing: Option<Pressing>,
    /// The bot's picture that waits for the game to draw the names it may have, if one does.
    shooting: Option<Shooting>,
    /// When the others in the session were last told that a bot plays this game.
    announced: Option<Instant>,
    /// Why the controller is held still, if the game being played holds it: as a seeker's
    /// while the hiders hide, what the player or a bot is told of what would move Mario.
    held_still: Option<&'static str>,
    /// Until when a hunter who went to a runner is held still after arriving.
    stalled_until: Option<Instant>,
    /// The number of the game's last trip taken or refused for good, which is not taken again.
    trip_taken: Option<u8>,
    /// The level of the place the game's trip under way is to show the player, if it is one
    /// that shows a round's place: all that is said of it if the trip fails, as its area is
    /// what the player is to find.
    showing: Option<i16>,
    /// Whether the program running the game keeps no picture of it in the console's memory,
    /// as the recompiled game, which draws on the graphics card alone: what is where the
    /// picture would be is no picture.
    no_picture: bool,
}

/// What a bot asking for a picture of the recompiled game is told.
const NO_PICTURE_KEPT: &str = "This game is the recompiled one, which keeps no picture of the \
    game where the bridge can read it: no picture can be taken.";

/// How long a hunter who went to a runner by `/goto` is held still once there: long enough for
/// the runner to see them come and set off, as a hunter who walked there would be seen.
const STALL_AFTER_STALKING: Duration = Duration::from_secs(5);
const STALLED: &str = "You went to a runner: your controller is held still for a moment.";
/// How many of the game's frames each hold of the controller still lasts, and how few may be
/// left of it before it is given again: two seconds at the game's thirty a second, so that one
/// a bridge stopped giving lets go soon, given again long before it runs out.
const STILL_FRAMES: u16 = 60;
const STILL_RENEW_BELOW: u16 = 30;

/// A picture a bot asked for with names kept back, of a game built before it said where it
/// draws names (`Mailbox::name_tags`). Such a game draws each player's name over them, where
/// the bridge cannot know to blank it: so the game is told their numbers for names, the picture
/// is taken once it has drawn those, and the names are put back, which whoever watches that
/// game sees blink.
#[derive(Debug)]
struct Shooting {
    ticket: u32,
    shot: Shot,
    asked: Instant,
    /// The game's frame count when it was first seen to have the numbers.
    numbered_at: Option<u32>,
}

/// How many frames after the game was given the numbers its picture in memory is one drawn
/// with them: the frame it was building may have had the names, the next has the numbers, and
/// the emulator may copy a finished picture into the game's memory a frame late.
const FRAMES_TO_DRAW: u32 = 4;
/// How long a picture waits for those frames before it is refused, as when the game is paused
/// in the emulator.
const SHOT_WITHIN: Duration = Duration::from_secs(2);
/// How long after the others were told of a bot they are told again when one says hello: a
/// bot that connects over and over is not to fill the chat.
const ANNOUNCE_AGAIN_AFTER: Duration = Duration::from_secs(300);

/// A bot's `press` under way: the holds still to come after the one the game has, and the
/// ticket the bot is told the end under.
#[derive(Debug)]
struct Pressing {
    ticket: u32,
    steps: VecDeque<HeldPad>,
}

/// What the bot asked, and whether it left, while the game was not ready to be asked.
#[derive(Debug, Default)]
struct Held {
    asked: Vec<Asked>,
    bot_left: bool,
}

/// The most requests kept for a game that is not ready; more are refused.
const HELD_MOST: usize = 64;

impl Assist {
    /// Opens the bot API on `port`, if one is given, and tells `notices` where bots connect,
    /// or why none can.
    pub(crate) fn new(port: Option<u16>, notices: &mut impl FnMut(BotNotice)) -> Self {
        let Some(port) = port else {
            return Self::default();
        };
        let (bots, notice) = match Bots::open(port).and_then(|bots| Ok((bots.address()?, bots))) {
            Ok((address, bots)) => (Some(bots), BotNotice::Listening(address)),
            Err(error) => (
                None,
                BotNotice::Unavailable(format!("port {port} could not be opened ({error})")),
            ),
        };
        notices(notice);
        Self {
            bots,
            ..Self::default()
        }
    }

    /// Has a bot's pictures refused, for a game whose program keeps none where the bridge
    /// reads.
    pub(crate) const fn keeping_no_picture(mut self, none: bool) -> Self {
        self.no_picture = none;
        self
    }

    /// One turn: carries out what the player and the bot asked, moves Mario on with what he
    /// was sent to do, and tells the bot what happened. `session` holds the other players as
    /// the session draws them, and whether the game is in a level with its Mario. With nothing
    /// asked and nothing under way, it reads nothing of the game.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read or written.
    pub(crate) fn turn<M: ProcessMemory>(
        &mut self,
        mailbox: &Mailbox<M>,
        connection: &mut Connection,
        people: &mut People,
        (drawn, playing): (&Interpolator, bool),
        notices: &mut impl FnMut(BotNotice),
    ) -> io::Result<()> {
        let now = Instant::now();
        let rules = people.rules();
        self.obey_bots_rule(rules.allows(Rule::Bots), notices);
        self.hold_still(mailbox, people, connection.player(), now)?;
        let (asked, bot_left) = match &mut self.bots {
            Some(bots) => bots.poll(now),
            None => (Vec::new(), false),
        };
        let mut held = std::mem::take(&mut self.held);
        if bot_left {
            // Asked by the bot that went, and for nobody now.
            held.asked.clear();
        }
        held.asked.extend(asked);
        // A bot that went while the game was not ready, whose leaving is still to be seen to:
        // what is held since is the next bot's.
        let (asked, left_before) = (held.asked, held.bot_left);
        let watching = self.bots.as_ref().is_some_and(Bots::has_bot);
        let asked_nothing = !people.has_orders() && asked.is_empty() && !bot_left && !left_before;
        if !people.game().takes_trips() {
            // Numbers begin anew with each game: one of the next is no trip taken.
            self.trip_taken = None;
        }
        let trip_due =
            (people.game().trip()).is_some_and(|(trip, _)| self.trip_taken != Some(trip));
        let is_busy = self.travel.doing().is_some()
            || self.pressing.is_some()
            || self.shooting.is_some()
            || trip_due;
        let is_idle = asked_nothing && !is_busy;
        // A bot that only watches is told of moves soon enough at a tenth of a second.
        let is_look_due = watching
            && self
                .looked
                .is_none_or(|looked| now.saturating_duration_since(looked) >= WATCH_EVERY);
        if !watching {
            // For no bot: one that says hello later is not to be told what was said before.
            people.take_heard();
        }
        // The chat heard meanwhile waits in `people` for the next look. What the bot was told
        // all the same, as a request refused before its hello, goes now.
        if is_idle && !is_look_due {
            if self.bots.as_mut().is_some_and(Bots::flush) {
                // Let go for not reading: seen to at the next turn, as one that went while
                // the game was not ready.
                self.held.bot_left = true;
            }
            return Ok(());
        }
        if !mailbox.is_ready()? {
            // As through a reset: kept for when the game is back, as the player's orders and
            // the chat are in `people`, and not lost.
            // The last lines of a bot that went are for nobody: nothing came of them, and
            // kept, they would be answered to the next bot.
            let asked = if bot_left { Vec::new() } else { asked };
            self.hold(asked, bot_left || left_before);
            return Ok(());
        }
        let orders = people.take_orders();
        let heard = people.take_heard();
        self.looked = Some(now);
        let me = connection.player();
        let others = named(people, me, &drawn.sample(now));
        // The place and position the game published for its Mario, which it does only while
        // he runs, all of a piece. The level and area it keeps change one after the other
        // while an area loads: Mario is taken to be playing only when the two agree, so that
        // nothing is done, and nobody said to have moved, in a place half loaded.
        let mut mario = game::mario(mailbox.ram())?;
        let current = game::place(mailbox.ram())?;
        let published = mailbox
            .read_local_player()?
            .map(|state| Whereabouts::of(&state));
        let place = match published {
            Some(whereabouts) => {
                mario.position = whereabouts.position;
                (whereabouts.level, whereabouts.area)
            }
            None => current,
        };
        // The published state stays after the game goes to its menus; the level the game keeps
        // says so: the title screen's and the file select's is one of the menus'.
        let in_level = published.is_some() && travel::check_place(current.0, None).is_ok();
        let seen = Seen {
            now,
            playing: playing && in_level && place == current,
            in_level,
            // The play mode means something only in a level; at the menus it is left as it was.
            paused: in_level && game::is_paused(mailbox.ram())?,
            place,
            area_loads: mailbox.area_loads()?,
            mario,
            others: &others,
            game: mailbox.game()?,
        };
        let mut moves = GameMoves { mailbox };
        self.obey_orders(orders, (&seen, &mut moves), (people, me), rules)?;
        self.take_trip(&seen, &mut moves, people)?;
        // Before what the next bot asked, so that its controller and its order are not taken
        // for the gone one's.
        if left_before {
            self.bot_gone(&seen, mailbox, people, notices)?;
        }
        for one in asked {
            if !(bot_left && one.request.acts_on_the_game()) {
                self.answer(one, &seen, mailbox, connection, people, notices)?;
            }
        }
        // After its last lines: the controller it held before them is let go, and what it
        // sent Mario to do before them ends.
        if bot_left {
            self.bot_gone(&seen, mailbox, people, notices)?;
        }
        self.press_on(mailbox)?;
        self.shoot_on(mailbox, people, now)?;
        let reports = self.travel.step(&seen, &mut moves)?;
        self.report(people, &reports);
        if let Some(place) = self.travel.take_reached() {
            connection.reached(place);
        }
        if self.tell(&seen, heard, people.name_of(me), ticking(mailbox)?) {
            self.bot_gone(&seen, mailbox, people, notices)?;
        }
        Ok(())
    }

    /// Holds the controller still while the game being played says to, as a seeker's while
    /// the hiders hide, and lets go once it no longer does. What Mario was sent to do ends as
    /// the hold begins, and a bot's press with it.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read or written.
    fn hold_still<M: ProcessMemory>(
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

    /// Carries out the commands the player sent for their own game, and says in the chat how
    /// each went; but first stops what Mario was doing if it warps him and `rules` have warps
    /// turned off, as they refuse any command that would, but a hunter's `/goto` to a runner.
    /// While the controller is held still they refuse all but `/stop`.
    fn obey_orders(
        &mut self,
        orders: Vec<Result<Order, String>>,
        (seen, moves): (&Seen<'_>, &mut impl Moves),
        (people, me): (&mut People, PlayerId),
        rules: Rules,
    ) -> io::Result<()> {
        let warps_allowed = rules.allows(Rule::Warps);
        let for_game = people.game().holds_warps_off();
        let passes = self.travel.origin().is_some_and(Origin::passes_warps_off);
        if !warps_allowed && self.travel.may_warp() && !passes {
            let why = if for_game {
                travel::STOPPED_FOR_GAME
            } else {
                travel::STOPPED_FOR_WARPS
            };
            let reports = self.travel.halt(why, moves)?;
            self.report(people, &reports);
        }
        for order in orders {
            let stalks = match &order {
                Ok(Order::Goto(name)) => travel::find(seen.others, name)
                    .is_ok_and(|other| people.game().may_stalk(me, other.player)),
                _ => false,
            };
            let said = match order {
                // Held still, Mario is sent nowhere, as a bot's request would not send him.
                Ok(order)
                    if order != Order::Stop
                        && let Some(why) = self.held_still =>
                {
                    why.to_owned()
                }
                Ok(order) if stalks => {
                    let (result, reports) = self.travel.order(order, Origin::Stalk, seen, moves)?;
                    self.report(people, &reports);
                    result.unwrap_or_else(|why| why)
                }
                Ok(order) if order.warps() && !warps_allowed => warps_off(people).to_owned(),
                Ok(order) => {
                    let (result, reports) = self.travel.order(order, Origin::Chat, seen, moves)?;
                    self.report(people, &reports);
                    result.unwrap_or_else(|why| why)
                }
                Err(why) => why,
            };
            people.say_here(&said);
        }
        Ok(())
    }

    /// Takes the player on the trip the game being played asks, once: to its level and area,
    /// as `/warp` would, though warps are held off. While Mario is not running, as paused or
    /// between areas, the trip waits; one the bridge refuses, as to a place that stops this
    /// version of the game, is not tried again, and the player is told why, or, of a trip to
    /// show them a round's place, only its level.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be written.
    fn take_trip(
        &mut self,
        seen: &Seen<'_>,
        moves: &mut impl Moves,
        people: &mut People,
    ) -> io::Result<()> {
        let Some((trip, (level, area))) = people.game().trip() else {
            return Ok(());
        };
        if self.trip_taken == Some(trip) || !seen.playing || seen.paused {
            return Ok(());
        }
        self.trip_taken = Some(trip);
        let shows = people.game().trip_shows_place();
        let order = Order::Warp {
            level,
            area: Some(area),
        };
        let (result, reports) = self.travel.order(order, Origin::Game, seen, moves)?;
        // What ended for it was the trip before, a trip to show a place among them.
        self.report(people, &reports);
        self.showing = shows.then_some(level);
        if let Err(why) = result {
            let said = match self.showing.take() {
                Some(level) => not_shown(level),
                None => format!("The game could not take you to {level}-{area}: {why}"),
            };
            people.say_here(&said);
        }
        Ok(())
    }

    /// Turns the bot API off while the session has bots turned off, and on again once it
    /// allows them, saying which. A bot playing is let go at its next look, as one that left
    /// is: what it held and sent Mario to do ends.
    fn obey_bots_rule(&mut self, allowed: bool, notices: &mut impl FnMut(BotNotice)) {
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
    fn tell(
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
    fn bot_gone<M: ProcessMemory>(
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
    fn hold(&mut self, asked: Vec<Asked>, bot_left: bool) {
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
    fn answer<M: ProcessMemory>(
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
                    let landed = Value::object([("type", "ok".into()), ("pos", position.into())]);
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

    /// Goes on with a picture that waits for the game to draw numbers for names: takes it
    /// once the game has, refuses it if that takes too long, and has the names put back.
    fn shoot_on<M: ProcessMemory>(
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

    /// Goes on with the bot's `press`: gives the game the next hold once it has counted the
    /// last one down, and tells the bot when the last is over. The game reads the controller
    /// once a frame and the bridge looks oftener, so the next hold is there before the game
    /// reads again, and no frame between two holds is the player's own controller's.
    fn press_on<M: ProcessMemory>(&mut self, mailbox: &Mailbox<M>) -> io::Result<()> {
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

    /// Tells whoever sent each order how it went: the player in the chat, a bot by its ticket.
    /// A hunter who went to a runner is held still a moment from arriving. A game's trip to
    /// show a round's place that ended short of it says only the place's level, as the words
    /// of why may name its area.
    fn report(&mut self, people: &mut People, reports: &[Report]) {
        for report in reports {
            match (report.origin, &mut self.bots) {
                (Origin::Bot(ticket), Some(bots)) => bots.report(ticket, report),
                (Origin::Bot(_), None) => {}
                (Origin::Chat, _) => people.say_here(&report.words),
                (Origin::Game, _) => match self.showing.take().filter(|_| !report.done) {
                    Some(level) => people.say_here(&not_shown(level)),
                    None => people.say_here(&report.words),
                },
                (Origin::Stalk, _) => {
                    people.say_here(&report.words);
                    if report.done {
                        self.stalled_until = Some(Instant::now() + STALL_AFTER_STALKING);
                    }
                }
            }
        }
    }
}

/// What a player the game's trip did not take to a round's place is told: its level, as the
/// game's hint at half time says, and nothing of its area, which they are to find.
fn not_shown(level: i16) -> String {
    format!("You were not taken to the place: it is in level {level}.")
}

/// Why a warp is refused while warps are off: for the game being played, if one is, as every
/// game holds them off until it ends, else by the session's rules.
fn warps_off(people: &People) -> &'static str {
    if people.game().holds_warps_off() {
        travel::WARPS_OFF_FOR_GAME
    } else {
        travel::WARPS_TURNED_OFF
    }
}

/// Lets go of the controller the bot held, if `bot_holds` says it does.
fn release<M: ProcessMemory>(bot_holds: &mut bool, mailbox: &Mailbox<M>) -> io::Result<()> {
    if std::mem::take(bot_holds) {
        mailbox.hold_pad(&HeldPad::default())?;
    }
    Ok(())
}

/// Whether a line for the chat is a command only the host or a moderator may give, as the
/// server reads it: to remove or ban a player, to give or take a role, or to end the session.
/// A bot plays whoever's game it is given, the host's too, and what it says may be what a
/// stranger asked of it; so it is never the one to give these, whatever its player's role.
/// A `Message`, as only the line cleaned is what the server reads.
fn is_for_a_role(line: &Message) -> bool {
    let line = line.as_str();
    line.starts_with('/')
        && b3313_server::commands::read(line)
            .is_ok_and(|(_, rule)| !rule.may.allows(b3313_protocol::Role::Player))
}

fn ok() -> Value {
    Value::object([("type", "ok".into())])
}

/// The game's frame count and what is left of the hold it has, as the state tells a bot.
fn ticking<M: ProcessMemory>(mailbox: &Mailbox<M>) -> io::Result<Ticking> {
    Ok(Ticking {
        frames_run: mailbox.frames_run()?,
        pad_frames_left: mailbox.pad_frames_left()?,
    })
}

/// Ends the bot's press, if one is under way, and tells the bot so: `done` if every hold of
/// it was held.
fn end_press(pressing: &mut Option<Pressing>, bots: &mut Bots, done: bool) {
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
fn take_controller(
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

/// Where Mario is put for a bot's `teleport`, or why he cannot be. He is only ever put over a
/// floor of the area's own that does not kill him: the game takes a Mario over nothing at all
/// for one fallen out of the level. Beside an object or an exit is where
/// `game::standing_place` finds such a floor.
fn landing<M: ProcessMemory>(
    target: Target,
    seen: &Seen<'_>,
    ram: &N64Ram<'_, M>,
) -> io::Result<Result<[f32; 3], String>> {
    if !seen.playing {
        return Ok(Err(NOT_IN_A_LEVEL.to_owned()));
    }
    let Some(surfaces) = game::static_surfaces(ram)? else {
        return Ok(Err(
            "The area's floors cannot be read now: ask again.".to_owned()
        ));
    };
    let (at, facing) = match target {
        Target::Point(point) => {
            let is_safe = point.iter().all(|along| along.is_finite())
                && game::safe_floor_under(&surfaces, point).is_some();
            return Ok(if is_safe {
                Ok(point)
            } else {
                Err(
                    "No floor of the area is under that point, or only one that kills: Mario \
                     would die there. A floor an object carries, as a lift, does not count."
                        .to_owned(),
                )
            });
        }
        Target::Object(slot) => {
            let things = game::things(ram)?;
            match things.iter().find(|thing| thing.slot == slot) {
                Some(thing) => (thing.position, Some(thing.yaw)),
                None => {
                    return Ok(Err(format!(
                        "There is no object {slot} now: ask for objects again."
                    )));
                }
            }
        }
        Target::Exit(node) => match exit_place(ram, seen.place.1, node)? {
            Some(place) => place,
            None => {
                return Ok(Err(format!(
                    "Exit {node} has no place in this area: map gives a pos for those that do."
                )));
            }
        },
    };
    Ok(game::standing_place(&surfaces, at, facing)
        .ok_or_else(|| "There is no floor to stand on beside it.".to_owned()))
}

/// Where the exit `node` of area `area`, the one loaded, is, and the way it faces: the object
/// Mario leaves by it through, or else where he arrives by it, which faces no way.
fn exit_place<M: ProcessMemory>(
    ram: &N64Ram<'_, M>,
    area: u8,
    node: u8,
) -> io::Result<Option<([f32; 3], Option<i16>)>> {
    let things = game::things(ram)?;
    if let Some(thing) = things.iter().find(|thing| thing.exit_node() == Some(node)) {
        return Ok(Some((thing.position, Some(thing.yaw))));
    }
    let areas = game::areas(ram)?;
    Ok(areas
        .iter()
        .find(|found| found.index == area)
        .and_then(|found| found.nodes.iter().find(|found| found.id == node))
        .and_then(|found| found.position)
        .map(|position| (position, None)))
}

/// The other players in a level, by the names the roster gives them: whom the minimap marks,
/// `/goto`, `/follow` and `/track` find, and a bot is told of. None the game being played
/// hides from this player, as a hider from a seeker (`game_mode`).
pub(crate) fn named(
    people: &People,
    me: PlayerId,
    states: &[(PlayerId, PlayerState)],
) -> Vec<Other> {
    states
        .iter()
        .filter(|(player, _)| *player != me && !people.game().hides(me, *player))
        .filter_map(|(player, state)| {
            let whereabouts = Whereabouts::of(state);
            // Somewhere a warp may go, as `/warp` checks: another's word is all that says where
            // they are, and `/goto` or `/follow` would warp this game there, to a menu's level
            // or one there is none of, which stops the game.
            let in_level = travel::check_place(whereabouts.level, Some(whereabouts.area)).is_ok()
                && whereabouts.position.iter().all(|value| value.is_finite());
            // The yaw is the second of the state's three angles (`MpPlayerSlot`'s `angle`).
            let yaw_at = crate::layout::len::PLAYER_SLOT_ANGLE_OFFSET + 2;
            let yaw = state
                .get(yaw_at..yaw_at + 2)
                .and_then(|bytes| bytes.try_into().ok())
                .map_or(0, i16::from_be_bytes);
            in_level.then(|| Other {
                player: *player,
                name: people.name_of(*player).unwrap_or("?").to_owned(),
                place: (whereabouts.level, whereabouts.area),
                position: whereabouts.position,
                yaw,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Assist, BotNotice, Bots, GameMoves};
    use crate::client::{Connection, Received};
    use crate::game::Mario;
    use crate::interpolation::Interpolator;
    use crate::json::{self, Value};
    use crate::layout::len;
    use crate::mailbox::testing::{game, make_ready, raw};
    use crate::mailbox::{HeldPad, Mailbox};
    use crate::people::People;
    use crate::ram::N64Ram;
    use crate::ram::testing::FakeProcess;
    use crate::session::Input;
    use crate::session::testing::options;
    use crate::travel::{Order, Origin, Other, Report, Seen};
    use b3313_protocol::{
        ChatLine, HideAndSeek, Hunt, HuntPhase, Message, Mode, Phase, PlayerId, RoundPhase, Rule,
        Rules, WhereAmI,
    };
    use b3313_server::{Config, StopOnDrop, serve};
    use std::io::{self, BufRead as _, BufReader, Write as _};
    use std::net::{Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    #[test]
    fn a_player_said_to_be_somewhere_no_warp_may_go_is_in_no_level() -> io::Result<()> {
        let people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
        let id = |n| PlayerId::new(n).ok_or_else(|| io::Error::other("no such player"));
        // MpPlayerSlot: active, area, level, then the position, which is 0 here.
        let at = |level: i16| {
            let mut state = [0; b3313_protocol::PLAYER_STATE_SIZE];
            state[..2].copy_from_slice(&[1, 1]);
            state[2..4].copy_from_slice(&level.to_be_bytes());
            state
        };
        let states = [(id(1)?, at(9)), (id(2)?, at(2)), (id(3)?, at(300))];
        let places: Vec<(i16, u8)> = super::named(&people, id(0)?, &states)
            .iter()
            .map(|other| other.place)
            .collect();
        // Level 2 is the file select, and there is no level 300: a warp to either stops the
        // game of whoever goes after them.
        assert_eq!(places, [(9, 1)]);
        Ok(())
    }

    /// Has `people` told the game of hide-and-seek in `phase`, `seconds_left` of it left, with
    /// players 0 and 2 seeking and 1 hiding.
    fn told_hide_and_seek(people: &mut People, me: PlayerId, (phase, seconds_left): (Phase, u16)) {
        let id = |number| PlayerId::new(number).unwrap_or_else(|| unreachable!("a number"));
        let mode = Mode::HideAndSeek(HideAndSeek {
            phase,
            seconds_left,
            seekers: [id(0), id(2)].into_iter().collect(),
            hiders: [id(1)].into_iter().collect(),
        });
        let mut received = Received {
            mode: Some(Some(mode)),
            ..Received::default()
        };
        people.receive(me, &mut received, &mut |_| {});
    }

    /// Who is marked on the minimap, and found by `/goto`, `/follow` and a bot: a seeker has
    /// no hider among them, and a hider has everyone.
    #[test]
    fn a_seeker_is_given_no_hider_to_mark_go_to_or_tell_a_bot_of() -> io::Result<()> {
        let id = |n| PlayerId::new(n).ok_or_else(|| io::Error::other("no such player"));
        let in_level = |x: f32| {
            let mut state = [0; b3313_protocol::PLAYER_STATE_SIZE];
            state[..4].copy_from_slice(&[1, 1, 0, 9]);
            state[4..8].copy_from_slice(&x.to_be_bytes());
            state
        };
        let states = [
            (id(0)?, in_level(0.0)),
            (id(1)?, in_level(100.0)),
            (id(2)?, in_level(200.0)),
        ];
        let seen_by = |me: PlayerId| -> Vec<PlayerId> {
            let mut people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
            told_hide_and_seek(&mut people, me, (Phase::Seeking, 60));
            let others = super::named(&people, me, &states);
            others.iter().map(|other| other.player).collect()
        };
        assert_eq!(seen_by(id(0)?), [id(2)?], "Mario seeks: not Luigi");
        assert_eq!(
            seen_by(id(1)?),
            [id(0)?, id(2)?],
            "Luigi hides, and sees both"
        );
        Ok(())
    }

    /// A seeker's controller is held still while the hiders hide, given again before it runs
    /// out, and let go as seeking begins; a hider's never is.
    #[test]
    fn a_seekers_controller_is_held_still_while_the_hiders_hide() -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let id = |n| PlayerId::new(n).ok_or_else(|| io::Error::other("no such player"));
        for (me, held) in [(id(0)?, true), (id(1)?, false)] {
            let mut people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
            let mut assist = Assist::default();
            told_hide_and_seek(&mut people, me, (Phase::Hiding, 20));
            assist.hold_still(&mailbox, &mut people, me, Instant::now())?;
            let frames = mailbox.pad_frames_left()?;
            assert_eq!(frames > 0, held, "player {}: {frames}", me.get());
            // The game counts the hold down; given again before it runs out.
            mailbox.hold_pad(&HeldPad {
                frames: 10,
                ..HeldPad::default()
            })?;
            assist.hold_still(&mailbox, &mut people, me, Instant::now())?;
            let renewed = mailbox.pad_frames_left()? > 10;
            assert_eq!(renewed, held, "player {}", me.get());
            told_hide_and_seek(&mut people, me, (Phase::Seeking, 300));
            assist.hold_still(&mailbox, &mut people, me, Instant::now())?;
            if held {
                assert_eq!(mailbox.pad_frames_left()?, 0, "let go");
            }
            mailbox.hold_pad(&HeldPad::default())?;
        }
        Ok(())
    }

    fn id(number: u8) -> PlayerId {
        PlayerId::new(number).unwrap_or_else(|| unreachable!("a number"))
    }

    /// People that were told `mode` is played, with warps turned off.
    fn told_with_warps_off(me: PlayerId, mode: Mode) -> People {
        let mut people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
        let mut received = Received {
            mode: Some(Some(mode)),
            rules: Some(Rules::ALLOWED.with(Rule::Warps, false)),
            ..Received::default()
        };
        people.receive(me, &mut received, &mut |_| {});
        people
    }

    /// A game seen running in 9-1, or paused there, with `others` drawn in it.
    fn seen_with(others: &[Other], paused: bool) -> Seen<'_> {
        Seen {
            now: Instant::now(),
            playing: true,
            in_level: true,
            paused,
            place: (9, 1),
            area_loads: 1,
            mario: Mario {
                position: [0.0; 3],
                velocity: [0.0; 3],
                forward_speed: 0.0,
                yaw: 0,
                action: 0,
                health: 0x880,
                coins: 0,
                stars: 0,
                lives: 4,
                camera_yaw: Some(0),
                floor: None,
            },
            others,
            game: 1,
        }
    }

    /// A hunter may `/goto` a runner with warps held off, and only a runner; the trip goes on
    /// though warps are off, and once there the hunter is held still a moment.
    #[test]
    fn a_hunter_goes_to_a_runner_with_warps_off_and_is_held_still_after() -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let (me, no_warps) = (id(0), Rules::ALLOWED.with(Rule::Warps, false));
        let mode = Mode::Hunt(Hunt {
            phase: HuntPhase::Hunting,
            seconds_left: 600,
            runners: [id(1)].into_iter().collect(),
            hunters: [id(0), id(2)].into_iter().collect(),
        });
        let mut people = told_with_warps_off(me, mode);
        let other = |number, name: &str| Other {
            player: id(number),
            name: name.to_owned(),
            place: (9, 1),
            position: [500.0, 0.0, 0.0],
            yaw: 0,
        };
        let others = [other(1, "Luigi"), other(2, "Peach")];
        let seen = seen_with(&others, false);
        let mut moves = GameMoves { mailbox: &mailbox };
        let mut assist = Assist::default();
        let mut obey = |assist: &mut Assist, people: &mut People, line: &str| {
            let order = Ok(Order::Goto(line.to_owned()));
            let orders = if line.is_empty() {
                Vec::new()
            } else {
                vec![order]
            };
            assist.obey_orders(orders, (&seen, &mut moves), (people, me), no_warps)
        };
        obey(&mut assist, &mut people, "Peach")?;
        assert_eq!(assist.travel.doing(), None, "not to another hunter");
        obey(&mut assist, &mut people, "Luigi")?;
        assert_eq!(assist.travel.origin(), Some(Origin::Stalk));
        obey(&mut assist, &mut people, "")?;
        assert_eq!(
            assist.travel.origin(),
            Some(Origin::Stalk),
            "goes on with warps off"
        );

        let arrived = Report {
            origin: Origin::Stalk,
            done: true,
            words: "There.".to_owned(),
        };
        assist.report(&mut people, &[arrived]);
        assist.hold_still(&mailbox, &mut people, me, Instant::now())?;
        assert_eq!(assist.held_still, Some(super::STALLED));
        assert!(mailbox.pad_frames_left()? > 0);
        obey(&mut assist, &mut people, "Luigi")?;
        assert_eq!(assist.travel.doing(), None, "not again while held");
        let later = Instant::now() + super::STALL_AFTER_STALKING;
        assist.hold_still(&mailbox, &mut people, me, later)?;
        assert_eq!(assist.held_still, None);
        assert_eq!(mailbox.pad_frames_left()?, 0, "let go");
        Ok(())
    }

    /// The game's trip is taken once by its number, though warps are off, and waits while the
    /// game is paused; one to a place no warp may go is refused once, for good. A trip to show
    /// a round's place that ends short of it says only the place's level; one back to the
    /// start says why.
    #[test]
    fn a_trip_of_the_games_is_taken_once_and_waits_out_a_pause() -> io::Result<()> {
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut moves = GameMoves { mailbox: &mailbox };
        let trip_in = |phase, trip, place| {
            Mode::WhereAmI(WhereAmI {
                phase,
                seconds_left: 15,
                trip,
                place: Some(place),
            })
        };
        let trip = |trip, place| trip_in(RoundPhase::Look, trip, place);
        let me = id(0);
        let mut people = told_with_warps_off(me, trip(7, (9, 2)));
        let mut assist = Assist::default();
        let no_warps = Rules::ALLOWED.with(Rule::Warps, false);
        assist.take_trip(&seen_with(&[], true), &mut moves, &mut people)?;
        assert_eq!(assist.travel.doing(), None, "paused: it waits");
        assist.take_trip(&seen_with(&[], false), &mut moves, &mut people)?;
        assert_eq!(assist.travel.origin(), Some(Origin::Game));
        assert_eq!(assist.trip_taken, Some(7));
        let seen = seen_with(&[], false);
        assist.obey_orders(Vec::new(), (&seen, &mut moves), (&mut people, me), no_warps)?;
        assert_eq!(
            assist.travel.origin(),
            Some(Origin::Game),
            "goes on with warps off"
        );
        // Taken once: stopped, it is not taken again.
        let stop = vec![Ok(Order::Stop)];
        assist.obey_orders(stop, (&seen, &mut moves), (&mut people, me), no_warps)?;
        assert!(people.said_here("You were not taken to the place: it is in level 9."));
        assist.take_trip(&seen, &mut moves, &mut people)?;
        assert_eq!(assist.travel.doing(), None);

        // Level 1 is the title screen.
        let mut people = told_with_warps_off(me, trip(8, (1, 0)));
        assist.take_trip(&seen, &mut moves, &mut people)?;
        assert_eq!(assist.travel.doing(), None);
        assert_eq!(assist.trip_taken, Some(8), "refused for good");
        assert!(people.said_here("You were not taken to the place: it is in level 1."));
        assert!(!people.said_here("The game could not take you to 1-0"));

        let mut people = told_with_warps_off(me, trip_in(RoundPhase::Back, 9, (1, 0)));
        assist.take_trip(&seen, &mut moves, &mut people)?;
        let why = "Level 1 is the title screen, not a level to play in.";
        let said = format!("The game could not take you to 1-0: {why}");
        assert!(people.said_here(&said), "the way back is no secret");
        Ok(())
    }

    /// Has `people` hear the server say `words`.
    fn hear(people: &mut People, me: PlayerId, id: u16, words: &str) -> io::Result<()> {
        let text = Message::new(words).ok_or_else(|| io::Error::other("not a line"))?;
        let mut received = Received::default();
        received.said.push(ChatLine {
            id,
            from: None,
            text,
        });
        people.receive(me, &mut received, &mut |_| {});
        Ok(())
    }

    #[test]
    fn chat_waits_between_a_watching_bots_looks_and_for_no_bot_is_dropped() -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let process = game();
            make_ready(&process)?;
            let mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let mut connection = Connection::join(server, "", 0)?;
            let me = connection.player();
            let mut people = People::new(&options(server));
            let mut port = None;
            let mut assist = Assist::new(Some(0), &mut |notice| {
                if let BotNotice::Listening(address) = notice {
                    port = Some(address);
                }
            });
            let port = port.ok_or_else(|| io::Error::other("no bot port"))?;
            let drawn = Interpolator::default();
            let mut turn = |assist: &mut Assist, people: &mut People| {
                assist.turn(
                    &mailbox,
                    &mut connection,
                    people,
                    (&drawn, true),
                    &mut |_| {},
                )
            };

            // No bot: what is said goes, or a bot that comes later would be told it.
            hear(&mut people, me, 1, "before")?;
            turn(&mut assist, &mut people)?;
            assert_eq!(people.take_heard(), []);

            let mut bot = TcpStream::connect(port)?;
            writeln!(bot, "{{\"type\":\"hello\"}}")?;
            let deadline = Instant::now() + Duration::from_secs(5);
            while !assist.bots.as_ref().is_some_and(Bots::has_bot) && Instant::now() < deadline {
                turn(&mut assist, &mut people)?;
            }
            assert!(assist.bots.as_ref().is_some_and(Bots::has_bot));

            // Its look was just now: the turns before the next have nothing to do, and the chat
            // waits for it.
            hear(&mut people, me, 2, "hello")?;
            turn(&mut assist, &mut people)?;
            assert_eq!(people.take_heard(), [(None, "hello".to_owned())]);
            Ok(())
        })
    }

    /// A ready game in a session, with its assist and a bot port, as the session's loop has
    /// them: what the tests of a bot coming and going share.
    struct Rig<'a> {
        process: &'a FakeProcess,
        mailbox: &'a Mailbox<'a, FakeProcess>,
        connection: Connection,
        people: People,
        assist: Assist,
        drawn: Interpolator,
        notices: Vec<BotNotice>,
    }

    impl Rig<'_> {
        fn port(&self) -> io::Result<SocketAddr> {
            self.notices
                .iter()
                .find_map(|notice| match notice {
                    BotNotice::Listening(address) => Some(*address),
                    _ => None,
                })
                .ok_or_else(|| io::Error::other("no bot port"))
        }

        fn turn(&mut self) -> io::Result<()> {
            let notices = &mut self.notices;
            self.assist.turn(
                self.mailbox,
                &mut self.connection,
                &mut self.people,
                (&self.drawn, true),
                &mut |notice| notices.push(notice),
            )
        }

        /// Turns until `done`, for five seconds at most; whether it came to be.
        fn turn_until(&mut self, done: impl Fn(&Self) -> io::Result<bool>) -> io::Result<bool> {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                self.turn()?;
                if done(self)? {
                    return Ok(true);
                }
                thread::sleep(Duration::from_millis(10));
            }
            Ok(false)
        }

        /// The frames the game still reads a held controller for, from `padIn`.
        fn pad_frames(&self) -> io::Result<u16> {
            let pad = raw(self.process, len::MAILBOX_PAD_IN_OFFSET, len::PAD_IN_SIZE)?;
            let at = len::PAD_IN_FRAMES_OFFSET;
            let frames = pad.get(at..at + 2).and_then(|bytes| bytes.try_into().ok());
            Ok(frames.map_or(0, u16::from_be_bytes))
        }

        /// The buttons the game is given to read in place of the controller, and for how many
        /// frames more, from `padIn`.
        fn pad(&self) -> io::Result<(u16, u16)> {
            let pad = raw(self.process, len::MAILBOX_PAD_IN_OFFSET, len::PAD_IN_SIZE)?;
            let buttons = pad.get(..2).and_then(|bytes| bytes.try_into().ok());
            Ok((buttons.map_or(0, u16::from_be_bytes), self.pad_frames()?))
        }

        /// Counts the hold the game has down to nothing at once, as the game does a frame at
        /// a time while it reads the controller.
        fn count_down(&self) -> io::Result<()> {
            let frames = crate::layout::MAILBOX_ADDR
                + crate::layout::MAILBOX_PAD_IN_OFFSET
                + crate::layout::PAD_IN_FRAMES_OFFSET;
            N64Ram::new(self.process, 0).write(frames, &[0; 4])
        }

        /// Whether the player was last told that a bot left, and of `times` bots so far.
        fn was_told_left(&self, times: usize) -> bool {
            let left = |notice: &&BotNotice| **notice == BotNotice::Left;
            self.notices.last() == Some(&BotNotice::Left)
                && self.notices.iter().filter(left).count() == times
        }
    }

    fn in_a_session(test: impl FnOnce(&mut Rig<'_>) -> io::Result<()>) -> io::Result<()> {
        in_a_session_of(Config::default(), test)
    }

    /// As `in_a_session`, on a server of `config`.
    fn in_a_session_of(
        config: Config,
        test: impl FnOnce(&mut Rig<'_>) -> io::Result<()>,
    ) -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, config, &stop, |_| {}));
            let _stopping = StopOnDrop(&stop);
            let process = game();
            make_ready(&process)?;
            let mailbox = Mailbox::new(N64Ram::new(&process, 0));
            let mut notices = Vec::new();
            let assist = Assist::new(Some(0), &mut |notice| notices.push(notice));
            let mut rig = Rig {
                process: &process,
                mailbox: &mailbox,
                connection: Connection::join(server, "", 0)?,
                people: People::new(&options(server)),
                assist,
                drawn: Interpolator::default(),
                notices,
            };
            test(&mut rig)
        })
    }

    /// Sends `lines` as a bot that leaves at once after them, as one that crashes does: its
    /// lines and its leaving are read in one turn.
    fn bot_that_leaves(port: SocketAddr, lines: &[&str]) -> io::Result<()> {
        let mut bot = TcpStream::connect(port)?;
        for line in lines {
            writeln!(bot, "{line}")?;
        }
        drop(bot);
        thread::sleep(Duration::from_millis(100));
        Ok(())
    }

    #[test]
    fn a_bot_that_leaves_after_its_last_lines_lets_go_of_what_they_asked() -> io::Result<()> {
        in_a_session(|rig| {
            let port = rig.port()?;
            bot_that_leaves(
                port,
                &[
                    r#"{"type":"hello"}"#,
                    r#"{"type":"pad","buttons":["A"],"frames":900}"#,
                ],
            )?;
            assert!(rig.turn_until(|rig| Ok(rig.was_told_left(1)))?);
            assert_eq!(rig.pad_frames()?, 0, "A is held for no bot");

            bot_that_leaves(
                port,
                &[r#"{"type":"hello"}"#, r#"{"type":"warp","level":9}"#],
            )?;
            assert!(rig.turn_until(|rig| Ok(rig.was_told_left(2)))?);
            assert_eq!(
                rig.assist.travel.doing(),
                None,
                "Mario goes nowhere for no bot"
            );
            assert_eq!(rig.assist.bots.as_ref().map(Bots::has_bot), Some(false));
            Ok(())
        })
    }

    /// A bot that connects again when the game is reset, as one written to do so will, asks
    /// before the game is back; the bot before it went in the same reset.
    #[test]
    fn a_bot_gone_through_a_reset_takes_nothing_from_the_bot_after_it() -> io::Result<()> {
        in_a_session(|rig| {
            let port = rig.port()?;
            let mut first = TcpStream::connect(port)?;
            writeln!(first, r#"{{"type":"hello"}}"#)?;
            writeln!(first, r#"{{"type":"pad","buttons":["A"],"frames":900}}"#)?;
            assert!(rig.turn_until(|rig| Ok(rig.pad_frames()? == 900))?);

            // The game is reset, and the first bot goes while it is not ready.
            N64Ram::new(rig.process, 0).write(crate::layout::MAILBOX_ADDR, &[0; 4])?;
            drop(first);
            thread::sleep(Duration::from_millis(100));
            rig.turn()?;
            let mut second = TcpStream::connect(port)?;
            writeln!(second, r#"{{"type":"hello"}}"#)?;
            writeln!(second, r#"{{"type":"pad","buttons":["B"],"frames":600}}"#)?;
            thread::sleep(Duration::from_millis(100));
            rig.turn()?;
            rig.turn()?;

            make_ready(rig.process)?;
            assert!(rig.turn_until(|rig| Ok(rig.pad_frames()? == 600))?);
            rig.turn()?;
            assert_eq!(rig.pad_frames()?, 600, "the second bot still holds B");
            assert_eq!(rig.notices.last(), Some(&BotNotice::Connected));
            Ok(())
        })
    }

    #[test]
    fn a_bots_order_to_travel_or_stop_lets_go_of_the_controller_it_held() -> io::Result<()> {
        in_a_session(|rig| {
            let mut bot = TcpStream::connect(rig.port()?)?;
            writeln!(bot, r#"{{"type":"hello"}}"#)?;
            writeln!(bot, r#"{{"type":"pad","stick":[0,1],"frames":900}}"#)?;
            assert!(rig.turn_until(|rig| Ok(rig.pad_frames()? == 900))?);

            writeln!(bot, r#"{{"type":"stop"}}"#)?;
            assert!(rig.turn_until(|rig| Ok(rig.pad_frames()? == 0))?);
            Ok(())
        })
    }

    /// The next line of `kind` the bridge sent the bot; those before it are passed over.
    fn next_of(heard: &mut BufReader<TcpStream>, kind: &str) -> io::Result<Value> {
        loop {
            let mut line = String::new();
            heard.read_line(&mut line)?;
            let told = json::parse(line.trim()).map_err(io::Error::other)?;
            if told.get("type").and_then(Value::as_str) == Some(kind) {
                return Ok(told);
            }
        }
    }

    #[test]
    fn a_press_holds_its_steps_in_turn_and_says_when_the_last_is_over() -> io::Result<()> {
        in_a_session(|rig| {
            let mut bot = TcpStream::connect(rig.port()?)?;
            bot.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut heard = BufReader::new(bot.try_clone()?);
            writeln!(bot, r#"{{"type":"hello"}}"#)?;
            let a_then_b = r#"[{"buttons":["A"],"frames":5},{"buttons":["B"],"frames":3}]"#;
            writeln!(bot, r#"{{"type":"press","id":1,"steps":{a_then_b}}}"#)?;
            assert!(rig.turn_until(|rig| Ok(rig.pad()? == (0x8000, 5)))?);
            // While the game still reads the first hold, the second waits its turn.
            rig.turn()?;
            assert_eq!(rig.pad()?, (0x8000, 5));
            rig.count_down()?;
            rig.turn()?;
            assert_eq!(rig.pad()?, (0x4000, 3));
            rig.count_down()?;
            rig.turn()?;
            let done = next_of(&mut heard, "done")?;
            assert_eq!(done.get("ok"), Some(&Value::Bool(true)));
            assert_eq!(done.get("re"), Some(&Value::Number(1.0)));

            // One stopped on the way is told so, and the controller is let go.
            let long = r#"[{"buttons":["A"],"frames":50},{"frames":50}]"#;
            writeln!(bot, r#"{{"type":"press","id":2,"steps":{long}}}"#)?;
            assert!(rig.turn_until(|rig| Ok(rig.pad()? == (0x8000, 50)))?);
            writeln!(bot, r#"{{"type":"stop","id":3}}"#)?;
            assert!(rig.turn_until(|rig| Ok(rig.pad_frames()? == 0))?);
            let done = next_of(&mut heard, "done")?;
            assert_eq!(done.get("ok"), Some(&Value::Bool(false)));
            assert_eq!(done.get("re"), Some(&Value::Number(2.0)));
            // And the second hold never comes, though the game has counted the first down.
            rig.turn()?;
            assert_eq!(rig.pad_frames()?, 0);
            Ok(())
        })
    }

    /// A bot may play the host's own game, and what it says may be what a stranger asked of
    /// it: the commands that take a role are never a bot's to give.
    #[test]
    fn a_bot_is_refused_the_commands_of_a_host_or_a_moderator() -> io::Result<()> {
        let is_for_a_role =
            |line: &str| Message::new(line).is_some_and(|line| super::is_for_a_role(&line));
        for line in [
            "/kick 1",
            "/ban Luigi",
            "/mod 2",
            " /HOST 2",
            "/end",
            "/unmod 2",
        ] {
            assert!(is_for_a_role(line), "{line}");
        }
        // What any player may say or ask, and what is no command at all, is the bot's too.
        for line in [
            "/list",
            "/name Mapper",
            "/color red",
            "kick 1",
            "the end",
            "/nonsense",
        ] {
            assert!(!is_for_a_role(line), "{line}");
        }
        in_a_session(|rig| {
            let mut bot = TcpStream::connect(rig.port()?)?;
            bot.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut heard = BufReader::new(bot.try_clone()?);
            writeln!(bot, r#"{{"type":"hello"}}"#)?;
            // What the chat cannot carry is dropped from a line before the server reads it, so
            // a command hidden behind it is still a command.
            let hidden = [
                "\"/end\"",
                "\"\u{e9}/end\"",
                "\"\u{200B}/kick Luigi\"",
                "\"   /ban 1\"",
                "\"\\t\\t/end\"",
            ];
            for (id, text) in (1_u8..).zip(hidden) {
                writeln!(bot, r#"{{"type":"say","text":{text},"id":{id}}}"#)?;
            }
            writeln!(bot, r#"{{"type":"say","text":"/list","id":9}}"#)?;
            let answered = |rig: &Rig<'_>| Ok(rig.notices.contains(&BotNotice::Connected));
            assert!(rig.turn_until(answered)?);
            rig.turn()?;
            for id in (1_u8..).take(hidden.len()) {
                let refused = next_of(&mut heard, "error")?;
                let re = Some(&Value::Number(f64::from(id)));
                assert_eq!(refused.get("re"), re, "{id}");
            }
            let taken = next_of(&mut heard, "ok")?;
            assert_eq!(taken.get("re"), Some(&Value::Number(9.0)));
            Ok(())
        })
    }

    /// A request before the hello is refused at once, though nothing else is under way: a bot
    /// is not left waiting for an answer until it gives up.
    #[test]
    fn a_request_before_hello_is_refused_at_once() -> io::Result<()> {
        in_a_session(|rig| {
            let mut bot = TcpStream::connect(rig.port()?)?;
            bot.set_read_timeout(Some(Duration::from_millis(20)))?;
            let mut heard = BufReader::new(bot.try_clone()?);
            writeln!(bot, r#"{{"type":"look","id":1}}"#)?;
            let mut line = String::new();
            let deadline = Instant::now() + Duration::from_secs(5);
            while line.is_empty() && Instant::now() < deadline {
                rig.turn()?;
                // Timed out while nothing came yet.
                let _ = heard.read_line(&mut line);
            }
            let refused = json::parse(line.trim()).map_err(io::Error::other)?;
            assert_eq!(refused.get("type").and_then(Value::as_str), Some("error"));
            assert_eq!(refused.get("re"), Some(&Value::Number(1.0)));
            Ok(())
        })
    }

    /// While a game that counts deaths is played, a bot may not heal its player, who would
    /// then never die; and while any game holds warps off, a warp is refused for the game.
    #[test]
    fn a_game_refuses_a_bots_healing_and_says_it_holds_warps_off() -> io::Result<()> {
        let hunt = |me| Hunt {
            phase: HuntPhase::Hunting,
            seconds_left: 600,
            runners: [me].into_iter().collect(),
            hunters: [id(2)].into_iter().collect(),
        };
        in_a_session(|rig| {
            let me = rig.connection.player();
            let mut received = Received {
                mode: Some(Some(Mode::Hunt(hunt(me)))),
                rules: Some(Rules::ALLOWED.with(Rule::Warps, false)),
                ..Received::default()
            };
            rig.people.receive(me, &mut received, &mut |_| {});
            let mut bot = TcpStream::connect(rig.port()?)?;
            bot.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut heard = BufReader::new(bot.try_clone()?);
            writeln!(bot, r#"{{"type":"hello"}}"#)?;
            writeln!(bot, r#"{{"type":"heal","id":1}}"#)?;
            writeln!(bot, r#"{{"type":"warp","level":9,"id":2}}"#)?;
            let connected = BotNotice::Connected;
            assert!(rig.turn_until(|rig| Ok(rig.notices.contains(&connected)))?);
            rig.turn()?;
            let why = |told: &Value| told.get("error").and_then(Value::as_str).map(str::to_owned);
            let healing = next_of(&mut heard, "error")?;
            assert_eq!(healing.get("re"), Some(&Value::Number(1.0)));
            assert_eq!(why(&healing).as_deref(), Some(super::NO_HEALING_IN_GAME));
            let warping = next_of(&mut heard, "error")?;
            assert_eq!(warping.get("re"), Some(&Value::Number(2.0)));
            assert_eq!(
                why(&warping).as_deref(),
                Some(super::travel::WARPS_OFF_FOR_GAME)
            );
            Ok(())
        })?;
        // The player's own /warp is told the same.
        let mut people = told_with_warps_off(id(0), Mode::Hunt(hunt(id(0))));
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut moves = GameMoves { mailbox: &mailbox };
        let warp = vec![Ok(Order::Warp {
            level: 9,
            area: None,
        })];
        let no_warps = Rules::ALLOWED.with(Rule::Warps, false);
        let seen = seen_with(&[], false);
        let mut assist = Assist::default();
        assist.obey_orders(warp, (&seen, &mut moves), (&mut people, id(0)), no_warps)?;
        assert!(people.said_here(super::travel::WARPS_OFF_FOR_GAME));
        Ok(())
    }

    #[test]
    fn a_bot_that_leaves_does_not_end_what_the_player_sent_mario_to_do() -> io::Result<()> {
        in_a_session(|rig| {
            let (typed, input) = mpsc::channel();
            typed
                .send(Input::Say("/warp 9".to_owned()))
                .map_err(|_| io::Error::other("closed"))?;
            rig.people.send(&mut rig.connection, &input, Instant::now());
            rig.turn()?;
            assert_eq!(rig.assist.travel.origin(), Some(Origin::Chat));

            let port = rig.port()?;
            let bot = TcpStream::connect(port)?;
            let mut writer = &bot;
            writeln!(writer, r#"{{"type":"hello"}}"#)?;
            let connected = BotNotice::Connected;
            assert!(rig.turn_until(|rig| Ok(rig.notices.contains(&connected)))?);
            drop(bot);
            assert!(rig.turn_until(|rig| Ok(rig.was_told_left(1)))?);
            assert_eq!(rig.assist.travel.origin(), Some(Origin::Chat));

            // Nor does a bot that sends Mario elsewhere, or takes the controller, as it goes.
            let last_lines = [
                r#"{"type":"hello"}"#,
                r#"{"type":"warp","level":6}"#,
                r#"{"type":"pad","buttons":["A"],"frames":900}"#,
            ];
            bot_that_leaves(port, &last_lines)?;
            assert!(rig.turn_until(|rig| Ok(rig.was_told_left(2)))?);
            assert_eq!(rig.assist.travel.origin(), Some(Origin::Chat));
            // The player's own order may press a button for a few frames; the bot's long hold
            // is not what holds the controller.
            assert_ne!(rig.pad_frames()?, 900);
            Ok(())
        })
    }

    impl Rig<'_> {
        /// Takes in what the server sent until the session's rules are `wanted`, for five
        /// seconds at most; whether they came to be.
        fn hear_rules(&mut self, wanted: Rules) -> io::Result<bool> {
            let deadline = Instant::now() + Duration::from_secs(5);
            let me = self.connection.player();
            while Instant::now() < deadline {
                let mut received = self
                    .connection
                    .poll(Instant::now() + Duration::from_millis(33))?;
                self.people.receive(me, &mut received, &mut |_| {});
                if self.people.rules() == wanted {
                    return Ok(true);
                }
            }
            Ok(false)
        }

        /// Has the player type `line` in the chat.
        fn type_line(&mut self, line: &str) -> io::Result<()> {
            let (typed, input) = mpsc::channel();
            typed
                .send(Input::Say(line.to_owned()))
                .map_err(|_| io::Error::other("closed"))?;
            self.people
                .send(&mut self.connection, &input, Instant::now());
            Ok(())
        }
    }

    /// The rules the server sends are those the bridge obeys: with warps turned off, a travel
    /// under way that warps stops, and neither the player nor a bot may warp, though a bot
    /// may still walk Mario.
    #[test]
    fn with_warps_turned_off_nobody_warps_and_a_warp_under_way_stops() -> io::Result<()> {
        let no_warps = Rules::ALLOWED.with(Rule::Warps, false);
        in_a_session(|rig| {
            rig.type_line("/warp 9")?;
            rig.turn()?;
            assert_eq!(rig.assist.travel.origin(), Some(Origin::Chat));

            // As the server would say, once the host turned them off.
            let mut received = Received {
                rules: Some(no_warps),
                ..Received::default()
            };
            let me = rig.connection.player();
            rig.people.receive(me, &mut received, &mut |_| {});
            rig.turn()?;
            assert_eq!(
                rig.assist.travel.doing(),
                None,
                "the warp under way stopped"
            );
            for line in ["/warp 6", "/goto Luigi", "/follow Luigi"] {
                rig.type_line(line)?;
                rig.turn()?;
                assert_eq!(rig.assist.travel.doing(), None, "{line}");
            }

            let mut bot = TcpStream::connect(rig.port()?)?;
            bot.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut heard = BufReader::new(bot.try_clone()?);
            writeln!(bot, r#"{{"type":"hello"}}"#)?;
            let warps = [
                r#"{"type":"warp","level":9,"id":1}"#,
                r#"{"type":"goto","player":"Luigi","id":2}"#,
                r#"{"type":"follow","player":"Luigi","id":3}"#,
                r#"{"type":"exit","node":10,"id":4}"#,
                r#"{"type":"teleport","x":0,"y":0,"z":0,"id":5}"#,
            ];
            for line in warps {
                writeln!(bot, "{line}")?;
            }
            writeln!(bot, r#"{{"type":"go","x":100,"y":0,"z":0,"id":6}}"#)?;
            let connected = BotNotice::Connected;
            assert!(rig.turn_until(|rig| Ok(rig.notices.contains(&connected)))?);
            rig.turn()?;
            for id in 1..=5 {
                let refused = next_of(&mut heard, "error")?;
                assert_eq!(refused.get("re"), Some(&Value::Number(f64::from(id))));
                let why = refused.get("error").and_then(Value::as_str);
                assert_eq!(why, Some(super::travel::WARPS_TURNED_OFF), "{id}");
            }
            // A walk is no warp: this game has no Mario in a level to walk, and says that.
            let walking = next_of(&mut heard, "error")?;
            assert_eq!(walking.get("re"), Some(&Value::Number(6.0)));
            let why = walking.get("error").and_then(Value::as_str);
            assert_eq!(why, Some(super::NOT_IN_A_LEVEL));
            Ok(())
        })?;

        // And from a server whose settings turn them off, the bridge has it from the server.
        let config = Config {
            rules: no_warps,
            ..Config::default()
        };
        in_a_session_of(config, |rig| {
            assert!(
                rig.hear_rules(no_warps)?,
                "the server said so as the player joined"
            );
            rig.type_line("/warp 9")?;
            rig.turn()?;
            assert_eq!(rig.assist.travel.doing(), None);
            Ok(())
        })
    }

    /// With bots turned off, the bot playing is told why and let go, with what it held; the
    /// player is told; and once they are allowed again, bots may connect where they did.
    #[test]
    fn with_bots_turned_off_the_bot_playing_is_let_go_and_told_why() -> io::Result<()> {
        in_a_session(|rig| {
            let port = rig.port()?;
            let mut bot = TcpStream::connect(port)?;
            bot.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut heard = BufReader::new(bot.try_clone()?);
            writeln!(bot, r#"{{"type":"hello"}}"#)?;
            writeln!(bot, r#"{{"type":"pad","buttons":["A"],"frames":900}}"#)?;
            assert!(rig.turn_until(|rig| Ok(rig.pad_frames()? == 900))?);

            let me = rig.connection.player();
            let set = |rig: &mut Rig<'_>, rules| {
                let mut received = Received {
                    rules: Some(rules),
                    ..Received::default()
                };
                rig.people.receive(me, &mut received, &mut |_| {});
            };
            set(rig, Rules::ALLOWED.with(Rule::Bots, false));
            assert!(rig.turn_until(|rig| Ok(rig.was_told_left(1)))?);
            assert!(rig.notices.contains(&BotNotice::TurnedOff));
            assert_eq!(rig.pad_frames()?, 0, "A is held for no bot");
            let parting = next_of(&mut heard, "error")?;
            assert_eq!(parting.get("re"), None, "it answers nothing asked");
            let why = parting.get("error").and_then(Value::as_str);
            assert_eq!(why, Some(super::bots::BOTS_TURNED_OFF));

            set(rig, Rules::ALLOWED);
            rig.turn()?;
            assert_eq!(rig.notices.last(), Some(&BotNotice::Listening(port)));
            Ok(())
        })
    }
}
