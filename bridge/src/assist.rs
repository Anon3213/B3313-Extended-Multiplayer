//! What a bridge does for its player beyond the session itself: the commands they send for
//! their own game (`/warp`, `/goto`, `/follow`, `/stop`; `travel`), and a bot that plays the
//! game through the bot API (`bots`). The session's loop gives it a turn each time round
//! (`Assist::turn`).

use crate::bots::{self, Arrivals, Asked, Bots, Request};
use crate::client::Connection;
use crate::game;
use crate::interpolation::Interpolator;
use crate::mailbox::{HeldPad, Mailbox};
use crate::people::People;
use crate::ram::ProcessMemory;
use crate::travel::{self, GameMoves, Order, Origin, Other, Report, Seen, Travel};
use b3313_protocol::{Message, PlayerId, PlayerState, Whereabouts};
use std::io;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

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
        let is_idle = asked_nothing && self.travel.doing().is_none();
        // A bot that only watches is told of moves soon enough at a tenth of a second.
        let is_look_due = watching
            && self
                .looked
                .is_none_or(|looked| now.saturating_duration_since(looked) >= WATCH_EVERY);
        if !watching {
            // For no bot: one that says hello later is not to be told what was said before.
            people.take_heard();
        }
        // The chat heard meanwhile waits in `people` for the next look.
        if is_idle && !is_look_due {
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
        for order in orders {
            let said = match order {
                Ok(order) => {
                    let (result, reports) =
                        self.travel.order(order, Origin::Chat, &seen, &mut moves)?;
                    self.report(people, &reports);
                    result.unwrap_or_else(|why| why)
                }
                Err(why) => why,
            };
            people.say_here(&said);
        }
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
        let reports = self.travel.step(&seen, &mut moves)?;
        self.report(people, &reports);
        let dropped = self.bots.as_mut().is_some_and(|bots| {
            for (from, words) in heard {
                bots.tell(&bots::chat(from.as_deref(), &words));
            }
            for news in self.arrivals.moved(&seen, people.name_of(me)) {
                bots.tell(&news);
            }
            if bots.is_watch_due(now) {
                bots.tell(&bots::state(&seen, self.travel.doing()));
            }
            bots.flush()
        });
        if dropped {
            self.bot_gone(&seen, mailbox, people, notices)?;
        }
        Ok(())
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
        let mut moves = GameMoves { mailbox };
        let Some(bots) = &mut self.bots else {
            return Ok(());
        };
        match request {
            Request::Hello => {
                notices(BotNotice::Connected);
                let welcome = bots::welcome(mailbox.game()?, me, people.name_of(me));
                bots.reply(ticket, welcome);
            }
            Request::Look => bots.reply(ticket, bots::state(seen, self.travel.doing())),
            Request::Map => bots.reply(ticket, bots::map(seen.place, &game::areas(mailbox.ram())?)),
            Request::Pad(pad) => {
                // The bot takes the controller back from whatever it sent Mario to do.
                if self.travel.doing().is_some() {
                    let (_, reports) =
                        self.travel
                            .order(Order::Stop, Origin::Chat, seen, &mut moves)?;
                    for report in &reports {
                        if let Origin::Bot(ticket) = report.origin {
                            bots.report(ticket, report);
                        } else {
                            people.say_here(&report.words);
                        }
                    }
                }
                mailbox.hold_pad(&pad)?;
                self.bot_holds = pad.frames > 0;
                bots.reply(ticket, ok());
            }
            Request::Say(words) => match Message::new(&words) {
                Some(line) => {
                    connection.queue_say(line);
                    bots.reply(ticket, ok());
                }
                None => bots.refuse(ticket, "nothing to say: a line needs a letter or digit"),
            },
            Request::Travel(order) => {
                let stopping = order == Order::Stop;
                let (result, reports) =
                    self.travel
                        .order(order, Origin::Bot(ticket), seen, &mut moves)?;
                // An order taken replaces what the bot held the controller for, as one refused
                // leaves what Mario was doing as it was.
                if result.is_ok() {
                    release(&mut self.bot_holds, mailbox)?;
                }
                match result {
                    Ok(_) if stopping => bots.reply(ticket, ok()),
                    Ok(doing) => bots.started(ticket, &doing),
                    Err(why) => bots.refuse(ticket, &why),
                }
                self.report(people, &reports);
            }
        }
        Ok(())
    }

    /// Tells whoever sent each order how it went: the player in the chat, a bot by its ticket.
    fn report(&mut self, people: &mut People, reports: &[Report]) {
        for report in reports {
            match (report.origin, &mut self.bots) {
                (Origin::Bot(ticket), Some(bots)) => bots.report(ticket, report),
                (Origin::Bot(_), None) => {}
                (Origin::Chat, _) => people.say_here(&report.words),
            }
        }
    }
}

/// Lets go of the controller the bot held, if `bot_holds` says it does.
fn release<M: ProcessMemory>(bot_holds: &mut bool, mailbox: &Mailbox<M>) -> io::Result<()> {
    if std::mem::take(bot_holds) {
        mailbox.hold_pad(&HeldPad::default())?;
    }
    Ok(())
}

fn ok() -> crate::json::Value {
    crate::json::Value::object([("type", "ok".into())])
}

/// The other players in a level, by the names the roster gives them.
pub(crate) fn named(
    people: &People,
    me: PlayerId,
    states: &[(PlayerId, PlayerState)],
) -> Vec<Other> {
    states
        .iter()
        .filter(|(player, _)| *player != me)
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
    use super::{Assist, BotNotice, Bots};
    use crate::client::{Connection, Received};
    use crate::interpolation::Interpolator;
    use crate::layout::len;
    use crate::mailbox::Mailbox;
    use crate::mailbox::testing::{game, make_ready, raw};
    use crate::people::People;
    use crate::ram::N64Ram;
    use crate::ram::testing::FakeProcess;
    use crate::session::Input;
    use crate::session::testing::options;
    use crate::travel::Origin;
    use b3313_protocol::{ChatLine, Message, PlayerId};
    use b3313_server::{Config, StopOnDrop, serve};
    use std::io::{self, Write as _};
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

        /// Whether the player was last told that a bot left, and of `times` bots so far.
        fn was_told_left(&self, times: usize) -> bool {
            let left = |notice: &&BotNotice| **notice == BotNotice::Left;
            self.notices.last() == Some(&BotNotice::Left)
                && self.notices.iter().filter(left).count() == times
        }
    }

    fn in_a_session(test: impl FnOnce(&mut Rig<'_>) -> io::Result<()>) -> io::Result<()> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = socket.local_addr()?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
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

    #[test]
    fn a_bot_that_leaves_does_not_end_what_the_player_sent_mario_to_do() -> io::Result<()> {
        in_a_session(|rig| {
            let (typed, input) = mpsc::channel();
            typed
                .send(Input::Say("/warp 9".to_owned()))
                .map_err(|_| io::Error::other("closed"))?;
            rig.people
                .send(&mut rig.connection, &input, Instant::now())?;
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
}
