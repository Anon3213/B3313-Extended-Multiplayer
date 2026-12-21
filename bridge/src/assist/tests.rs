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
    let at = |level: i16| {
        b3313_protocol::Whereabouts {
            level,
            area: 1,
            position: [0.0; 3],
        }
        .state()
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

/// `/goto` and `/follow` would write their place into this game's Mario, and the game stops at
/// one too far off to make a whole number of.
#[test]
fn a_player_said_to_be_beyond_any_level_is_in_no_level() -> io::Result<()> {
    let people = People::new(&options((Ipv4Addr::LOCALHOST, 9).into()));
    let id = |n| PlayerId::new(n).ok_or_else(|| io::Error::other("no such player"));
    for (along, is_there) in [
        (-9000.0, true),
        (1.0e30, false),
        (-2.0e6, false),
        (f32::INFINITY, false),
        (f32::NAN, false),
    ] {
        for position in [[along, 0.0, 0.0], [0.0, along, 0.0], [0.0, 0.0, along]] {
            let state = b3313_protocol::Whereabouts {
                level: 9,
                area: 1,
                position,
            }
            .state();
            let named = super::named(&people, id(0)?, &[(id(1)?, state)]);
            assert_eq!(!named.is_empty(), is_there, "{position:?}");
        }
    }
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
        b3313_protocol::Whereabouts {
            level: 9,
            area: 1,
            position: [x, 0.0, 0.0],
        }
        .state()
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
