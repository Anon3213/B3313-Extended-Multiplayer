//! What a bridge does for its player beyond the session itself: the commands they send for
//! their own game (`/warp`, `/goto`, `/follow`, `/stop`; `travel`), and a bot that plays the
//! game through the bot API (`bots`). The session's loop gives it a turn each time round
//! (`Assist::turn`).

mod bot;
mod controller;
mod landing;
mod picture;
#[cfg(test)]
mod tests;

use crate::bots::{self, Arrivals, Bots, Ticking};
use crate::client::Connection;
use crate::game::{self, GamePosition};
use crate::interpolation::Interpolator;
use crate::mailbox::Mailbox;
use crate::people::People;
use crate::ram::ProcessMemory;
use crate::travel::{self, GameMoves, Moves, Order, Origin, Other, Report, Seen, Travel};
use b3313_protocol::{Message, PlayerId, PlayerState, Rule, Rules, Whereabouts};
use bot::Held;
use controller::Pressing;
use picture::Shooting;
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

/// How long a hunter who went to a runner by `/goto` is held still once there: long enough for
/// the runner to see them come and set off, as a hunter who walked there would be seen.
const STALL_AFTER_STALKING: Duration = Duration::from_secs(5);
const STALLED: &str = "You went to a runner: your controller is held still for a moment.";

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

/// The game's frame count and what is left of the hold it has, as the state tells a bot.
fn ticking<M: ProcessMemory>(mailbox: &Mailbox<M>) -> io::Result<Ticking> {
    Ok(Ticking {
        frames_run: mailbox.frames_run()?,
        pad_frames_left: mailbox.pad_frames_left()?,
    })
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
            // or one there is none of, or beside them where the game can hold no Mario, either
            // of which stops the game.
            let in_level = travel::check_place(whereabouts.level, Some(whereabouts.area)).is_ok()
                && GamePosition::new(whereabouts.position).is_some();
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
