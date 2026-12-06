//! Finding the game again: elsewhere in the emulator's memory, where it was, as another
//! version, or never, and how often it is looked for meanwhile.

use super::{BRIDGE_LEASE_ADDRESS, step_until};
use crate::client::Connection;
use crate::layout;
use crate::mailbox::Mailbox;
use crate::mailbox::testing::make_ready_at;
use crate::people::People;
use crate::ram::N64Ram;
use crate::ram::testing::FakeProcess;
use crate::session::finding::{
    FIND_AGAIN_FOR, LOOK_AGAIN_EVERY, LOOK_AGAIN_MOST, LOOK_AGAIN_SOON, LOOK_ELSEWHERE_AFTER, Left,
    Lookout, see_to_game,
};
use crate::session::rejoin::{Link, rejoin};
use crate::session::testing::options;
use crate::session::{End, Event, Options, STOPPED_AFTER, Session};
use b3313_protocol::WORLD_INPUTS_SIZE;
use b3313_server::{Config, StopOnDrop, serve};
use std::io;
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

/// Where an emulator that loads the game again while it runs keeps it in the tests: after
/// the RAM it had at first, at 0.
const ELSEWHERE: usize = 0x0080_0000;

/// An emulator whose memory holds a game of `rom` running at 0, as version `game` of
/// B3313, and room for it to be loaded again `ELSEWHERE`.
fn emulator_with_game(rom: &[u8], game: u8) -> io::Result<FakeProcess> {
    let process = FakeProcess::new(0, 2 * ELSEWHERE);
    start_game(&process, 0, rom, game)?;
    Ok(process)
}

/// Starts a game of `rom` in `process` with its RAM at `base`, which marks itself at boot
/// as version `game`.
fn start_game(process: &FakeProcess, base: usize, rom: &[u8], game: u8) -> io::Result<()> {
    crate::ram::testing::run_game(process, base, rom)?;
    make_ready_at(process, base)?;
    let address = layout::MAILBOX_ADDR + layout::MAILBOX_GAME_OFFSET;
    N64Ram::new(process, base).write(address, &u32::from(game).to_be_bytes())
}

/// The emulator gives back the RAM of the game as it was found, at 0.
fn free_first_game(process: &FakeProcess) {
    process.freed.set(Some(crate::ram::Region {
        address: 0,
        size: ELSEWHERE,
    }));
}

/// What the player is told of the game being looked for.
fn told_of_the_game(event: &Event, told: &mut Vec<&'static str>) {
    match event {
        Event::LookingForGame => told.push("looking"),
        Event::GameFound => told.push("found"),
        _ => {}
    }
}

#[test]
fn a_game_the_emulator_loads_again_elsewhere_is_found_and_the_session_goes_on_in_it()
-> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
        let _stopping = StopOnDrop(&stop);
        let rom = crate::ram::testing::rom();
        let process = emulator_with_game(&rom, 1)?;
        let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut people = People::new(&options(server));
        let mut connection = Connection::join(server, "", 0)?;
        let mut session = Session::new(Instant::now());
        let mut lookout = Lookout::default();
        let mut told = Vec::new();
        let world = [7; WORLD_INPUTS_SIZE];
        session.take_world(&mailbox, Box::new(world))?;

        // The emulator closes the game, and its memory with it, and runs on.
        free_first_game(&process);
        let stepped = session.step(
            &mailbox,
            &mut connection,
            Instant::now(),
            &mut people,
            &mut |_| {},
            false,
        );
        assert!(stepped.is_ok(), "the session ended with {stepped:?}");
        let now = Instant::now();
        let seen = see_to_game(
            &process,
            (&rom, 1),
            &mut mailbox,
            (&mut session, &mut lookout),
            now,
            &mut |event| told_of_the_game(&event, &mut told),
        );
        assert!(seen.is_ok(), "{seen:?}");
        assert_eq!(told, ["looking"]);

        // It loads the game again, elsewhere in its memory: found at the second look that
        // sees it, which tells that it runs.
        start_game(&process, ELSEWHERE, &rom, 1)?;
        for looks in 1..=2 {
            let seen = see_to_game(
                &process,
                (&rom, 1),
                &mut mailbox,
                (&mut session, &mut lookout),
                now + LOOK_AGAIN_EVERY * looks,
                &mut |event| told_of_the_game(&event, &mut told),
            );
            assert!(seen.is_ok(), "{seen:?}");
        }
        assert_eq!(told, ["looking", "found"]);
        assert_eq!(mailbox.ram().base(), ELSEWHERE);

        // The session goes on in it as in a game started again: given the session's world
        // before it makes a level, and its bridge's lease.
        let world_at = layout::MAILBOX_ADDR + layout::MAILBOX_SESSION_WORLD_OFFSET;
        let moved = N64Ram::new(&process, ELSEWHERE);
        let has_session = || -> io::Result<bool> {
            let mut in_game = [0; WORLD_INPUTS_SIZE];
            moved.read(world_at, &mut in_game)?;
            let lease = moved.read_u32(BRIDGE_LEASE_ADDRESS)?;
            Ok(in_game == world && lease > 100)
        };
        let given = step_until(
            &mut session,
            &mailbox,
            &mut connection,
            &mut people,
            has_session,
        )?;
        assert!(given);
        Ok(())
    })
}

#[test]
fn a_game_left_standing_where_it_was_is_followed_to_where_it_runs_now() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
        let _stopping = StopOnDrop(&stop);
        let rom = crate::ram::testing::rom();
        let process = emulator_with_game(&rom, 1)?;
        let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut people = People::new(&options(server));
        let mut connection = Connection::join(server, "", 0)?;
        let start = Instant::now();
        let mut session = Session::new(start);
        let mut lookout = Lookout::default();
        let mut told = Vec::new();

        // The game stops where it was and its memory stays as it was, as behind the
        // emulator's menu, or as when the emulator loads it again elsewhere and keeps the
        // memory it had. It is at its own menus, with no Mario: only its frames tell.
        crate::ram::testing::stop_game(&process, 0)?;
        session.step(
            &mailbox,
            &mut connection,
            start,
            &mut people,
            &mut |_| {},
            false,
        )?;
        let mut look =
            |mailbox: &mut Mailbox<'_, FakeProcess>, session: &mut Session, now: Instant| {
                see_to_game(
                    &process,
                    (&rom, 1),
                    mailbox,
                    (session, &mut lookout),
                    now,
                    &mut |event| told_of_the_game(&event, &mut told),
                )
            };
        // With no game running elsewhere, it is left where it is, and nothing is said:
        // it may be the emulator's menu.
        let later = start + STOPPED_AFTER;
        assert!(look(&mut mailbox, &mut session, later).is_ok());
        assert_eq!(mailbox.ram().base(), 0);

        // The game is running elsewhere: seen at the next look, and not before, as each
        // look reads all the memory the emulator has in use; and found to run at the look
        // after, which comes soon, though the game standing still where it was would have
        // the next look wait twice as long as the last.
        start_game(&process, ELSEWHERE, &rom, 1)?;
        let too_soon = later + LOOK_AGAIN_EVERY / 2;
        assert!(look(&mut mailbox, &mut session, too_soon).is_ok());
        assert_eq!(mailbox.ram().base(), 0);
        let later = later + LOOK_AGAIN_EVERY;
        assert!(look(&mut mailbox, &mut session, later).is_ok());
        assert_eq!(mailbox.ram().base(), 0);
        let too_soon = later + LOOK_AGAIN_SOON / 2;
        assert!(look(&mut mailbox, &mut session, too_soon).is_ok());
        assert_eq!(mailbox.ram().base(), 0);
        assert!(look(&mut mailbox, &mut session, later + LOOK_AGAIN_SOON).is_ok());
        assert_eq!(mailbox.ram().base(), ELSEWHERE);
        assert_eq!(told, ["found"]);

        // From now on nothing is written where it was: that memory is no longer the game's.
        process.written.take();
        let is_away_from_first = || Ok(false);
        step_until(
            &mut session,
            &mailbox,
            &mut connection,
            &mut people,
            is_away_from_first,
        )?;
        let written = process.written.take();
        assert_ne!(written, Vec::<usize>::new());
        assert!(written.iter().all(|&at| at >= ELSEWHERE), "{written:x?}");
        Ok(())
    })
}

#[test]
fn a_game_whose_memory_is_used_again_is_found_where_it_runs_now() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
        let _stopping = StopOnDrop(&stop);
        let rom = crate::ram::testing::rom();
        let process = emulator_with_game(&rom, 1)?;
        let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut people = People::new(&options(server));
        let mut connection = Connection::join(server, "", 0)?;
        let start = Instant::now();
        let mut session = Session::new(start);
        let mut lookout = Lookout::default();

        // The emulator loads the game again elsewhere, and puts something else of its own
        // where the game was, over the mailbox's mark.
        crate::ram::testing::stop_game(&process, 0)?;
        N64Ram::new(&process, 0).write(layout::MAILBOX_ADDR, &[0; 4])?;
        start_game(&process, ELSEWHERE, &rom, 1)?;
        session.step(
            &mailbox,
            &mut connection,
            start,
            &mut people,
            &mut |_| {},
            false,
        )?;
        // Looked for once it has been unmarked for longer than a reset leaves it so, and
        // found at the second look, which sees it has run since the first.
        for looks in 0..2 {
            let seen = see_to_game(
                &process,
                (&rom, 1),
                &mut mailbox,
                (&mut session, &mut lookout),
                start + LOOK_ELSEWHERE_AFTER + LOOK_AGAIN_EVERY * looks,
                &mut |_| {},
            );
            assert!(seen.is_ok(), "{seen:?}");
        }

        assert_eq!(mailbox.ram().base(), ELSEWHERE);
        Ok(())
    })
}

#[test]
fn a_game_whose_emulator_closed_ends_the_session_as_closed() -> io::Result<()> {
    let rom = crate::ram::testing::rom();
    let process = emulator_with_game(&rom, 1)?;
    let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
    let mut session = Session::new(Instant::now());
    let mut lookout = Lookout::default();

    free_first_game(&process);
    process.exited.set(true);
    let seen = see_to_game(
        &process,
        (&rom, 1),
        &mut mailbox,
        (&mut session, &mut lookout),
        Instant::now(),
        &mut |_| {},
    );

    assert!(matches!(seen, Err(End::GameClosed(_))), "{seen:?}");
    Ok(())
}

#[test]
fn a_game_not_found_again_in_time_ends_the_session_as_closed() -> io::Result<()> {
    let rom = crate::ram::testing::rom();
    let process = emulator_with_game(&rom, 1)?;
    let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
    let start = Instant::now();
    let mut session = Session::new(start);
    let mut lookout = Lookout::default();
    let mut look = |now| {
        see_to_game(
            &process,
            (&rom, 1),
            &mut mailbox,
            (&mut session, &mut lookout),
            now,
            &mut |_| {},
        )
    };

    // The emulator closes the game, runs on, and is given no game again.
    free_first_game(&process);
    assert!(look(start).is_ok());
    let almost = start + FIND_AGAIN_FOR.saturating_sub(LOOK_AGAIN_EVERY);
    assert!(look(almost).is_ok());
    let seen = look(start + FIND_AGAIN_FOR);

    assert!(matches!(seen, Err(End::GameClosed(_))), "{seen:?}");
    Ok(())
}

#[test]
fn another_version_loaded_in_place_of_the_sessions_ends_the_session() -> io::Result<()> {
    let rom = crate::ram::testing::rom();
    let process = emulator_with_game(&rom, 1)?;
    let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
    let mut session = Session::new(Instant::now());
    let mut lookout = Lookout::default();

    free_first_game(&process);
    start_game(&process, ELSEWHERE, &rom, 2)?;
    process.written.take();
    let now = Instant::now();
    let mut look = |now| {
        see_to_game(
            &process,
            (&rom, 1),
            &mut mailbox,
            (&mut session, &mut lookout),
            now,
            &mut |_| {},
        )
    };
    assert!(look(now).is_ok());
    let seen = look(now + LOOK_AGAIN_EVERY);

    assert!(matches!(seen, Err(End::OtherGame)), "{seen:?}");
    // Nothing is written into a game the session does not play.
    assert_eq!(process.written.take(), Vec::<usize>::new());
    Ok(())
}

/// A game left standing still where it was, as behind the emulator's menu for minutes, is
/// looked for elsewhere less and less often, as each look reads all the memory the emulator
/// has in use; one the player was told is the wrong ROM once a minute; any other at the
/// usual pace, as it may be loading again.
#[test]
fn a_game_standing_still_is_looked_for_less_and_less_often() {
    let mut lookout = Lookout::default();
    let waits: Vec<u64> = (0..6)
        .map(|_| lookout.wait_after_look(Left::StandingStill).as_secs())
        .collect();
    assert_eq!(waits, [5, 10, 20, 40, 60, 60]);
    assert_eq!(lookout.wait_after_look(Left::Unmarked), LOOK_AGAIN_EVERY);
    assert_eq!(
        lookout.wait_after_look(Left::StandingStill),
        LOOK_AGAIN_EVERY
    );
    assert_eq!(lookout.wait_after_look(Left::Unreadable), LOOK_AGAIN_EVERY);
    assert_eq!(lookout.wait_after_look(Left::WrongRom), LOOK_AGAIN_MOST);
    assert_eq!(LOOK_AGAIN_MOST, Duration::from_mins(1));
}

/// A game reset in place as another version, as from the emulator's menu, is no game of
/// the session's: nothing of it is written there, and the session ends.
#[test]
fn a_game_started_again_in_place_as_another_version_is_given_nothing() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
        let _stopping = StopOnDrop(&stop);
        let rom = crate::ram::testing::rom();
        let process = emulator_with_game(&rom, 1)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut people = People::new(&options(server));
        let mut connection = Connection::join(server, "", 0)?;
        let mut session = Session::new(Instant::now());
        session.game = 1;
        session.world = Some(Box::new([7; WORLD_INPUTS_SIZE]));
        let mut take_turn = |session: &mut Session| {
            let now = Instant::now();
            session.step(
                &mailbox,
                &mut connection,
                now,
                &mut people,
                &mut |_| {},
                false,
            )
        };
        take_turn(&mut session)?;

        // Reset, which unmarks the mailbox, and booted as version 2, which marks it again.
        N64Ram::new(&process, 0).write(layout::MAILBOX_ADDR, &[0; 4])?;
        take_turn(&mut session)?;
        start_game(&process, 0, &rom, 2)?;
        process.written.take();
        let stepped = take_turn(&mut session);

        assert!(
            stepped.as_ref().is_err_and(super::is_other_game),
            "{stepped:?}"
        );
        assert_eq!(process.written.take(), Vec::<usize>::new());
        Ok(())
    })
}

/// A game that cannot be read while the server is joined again may be one the emulator is
/// loading again: it is looked for, and the session goes on. One whose emulator closed ends
/// it as closed.
#[test]
fn a_game_unreadable_while_joining_again_is_looked_for_unless_its_emulator_closed() -> io::Result<()>
{
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
        let _stopping = StopOnDrop(&stop);
        let rom = crate::ram::testing::rom();
        let process = emulator_with_game(&rom, 1)?;
        let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let options = Options {
            rom: rom.clone(),
            ..options(server)
        };
        let mut people = People::new(&options);
        let mut connection = Connection::join(server, "", 0)?;
        let mut session = Session::new(Instant::now());
        session.game = 1;
        let mut lookout = Lookout::default();
        let mut link = Link {
            connection: &mut connection,
            session: &mut session,
            people: &mut people,
        };
        let never = AtomicBool::new(false);
        let mut told = Vec::new();

        free_first_game(&process);
        let rejoined = rejoin(
            &options,
            &never,
            (&mut mailbox, &mut lookout),
            &mut link,
            &mut |event| told_of_the_game(&event, &mut told),
        );
        assert!(rejoined.is_ok(), "{rejoined:?}");
        assert_eq!(told, ["looking"]);

        process.exited.set(true);
        let game_kept = (&mut mailbox, &mut lookout);
        let ended = rejoin(&options, &never, game_kept, &mut link, &mut |_| {});
        assert!(matches!(ended, Err(End::GameClosed(_))), "{ended:?}");
        Ok(())
    })
}
