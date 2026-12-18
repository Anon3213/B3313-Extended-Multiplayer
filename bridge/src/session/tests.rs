//! The session's tests: here its steps and its leaving, with what the tests of finding the
//! game again (`finding`) and of joining again (`rejoin`) share; and what it is given and says
//! (`api`).

mod api;
mod finding;
mod rejoin;

use super::api::HOST_PASSWORD_UNSENDABLE;
use super::rejoin::{Faults, play_alone};
use super::testing::{CHAT_DRAFT, CHAT_ROWS, CHAT_SHOWN, options, text_at};
use super::{End, Event, Session, is_other_game, leave_game, place_if_new, run};
use crate::client::Connection;
use crate::layout::{self, len};
use crate::mailbox::testing::{game, make_ready, raw};
use crate::mailbox::{Mailbox, Person};
use crate::people::People;
use crate::ram::N64Ram;
use crate::shown::{ShownPlayers, apply_snapshot};
use crate::text::{self, ChatSize};
use b3313_protocol::{
    GameSettings, ObjectSet, Outfit, PLAYER_STATE_SIZE, PROGRESS_SIZE, PlayerId, Progress, Role,
    TICK_INTERVAL, WORLD_INPUTS_SIZE,
};
use b3313_server::{Config, StopOnDrop, serve};
use std::io;
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

/// A report of a problem gives where the session went: each place once, as the player
/// comes to it, and not again in every send slot they stay there.
#[test]
fn a_place_is_said_once_for_each_change_of_level_or_area() {
    let state_in = |level: i16, area: u8| {
        let mut state = [0_u8; b3313_protocol::PLAYER_STATE_SIZE];
        let [high, low] = level.to_be_bytes();
        for (at, byte) in [
            (b3313_protocol::Whereabouts::AREA_AT, area),
            (b3313_protocol::Whereabouts::LEVEL_AT, high),
            (b3313_protocol::Whereabouts::LEVEL_AT + 1, low),
        ] {
            if let Some(place) = state.get_mut(at) {
                *place = byte;
            }
        }
        state
    };
    let mut said = None;
    assert_eq!(place_if_new(&mut said, &state_in(9, 1)), Some((9, 1)));
    assert_eq!(place_if_new(&mut said, &state_in(9, 1)), None);
    assert_eq!(place_if_new(&mut said, &state_in(9, 2)), Some((9, 2)));
    assert_eq!(place_if_new(&mut said, &state_in(300, 2)), Some((300, 2)));
    assert_eq!(place_if_new(&mut said, &state_in(9, 2)), Some((9, 2)));
}

/// Where the game keeps what a session gave it, from the mailbox's start, as
/// `TrollEngine/Multiplayer/mailbox.h` lays it out.
const BRIDGE_LEASE: usize = len::MAILBOX_BRIDGE_LEASE_OFFSET;
const FIRST_REMOTE_PLAYER: usize = len::MAILBOX_PLAYERS_OFFSET;
const OBJECTS_OWNED: usize = len::MAILBOX_OBJECTS_OWNED_OFFSET;
const PEOPLE: usize = len::MAILBOX_PEOPLE_OFFSET;
/// The lease as an address, to write there as the game does.
const BRIDGE_LEASE_ADDRESS: u32 = layout::MAILBOX_ADDR + layout::MAILBOX_BRIDGE_LEASE_OFFSET;

#[test]
fn a_player_the_session_leaves_is_told_why_in_the_game() -> io::Result<()> {
    let process = game();
    make_ready(&process)?;
    let mailbox = Mailbox::new(N64Ram::new(&process, 0));
    let ended = End::Removed(b3313_protocol::RemoveReason::Ended);

    leave_game(
        &mailbox,
        &mut ShownPlayers::default(),
        &ended,
        false,
        ChatSize::Normal,
    )?;

    assert_eq!(text_at(&process, CHAT_ROWS)?, "- The session was ended.");
    assert_eq!(raw(&process, CHAT_SHOWN, 4)?, [1, 0, 0, 0]);
    // No bridge is left to take the row off again. The game does, when it has counted
    // the lease down, so the lease is left running.
    let lease = raw(&process, BRIDGE_LEASE, 4)?;
    assert!(lease.last().is_some_and(|&frames| frames > 100));
    Ok(())
}

#[test]
fn a_session_that_ends_as_a_line_is_sent_leaves_the_keys_to_be_let_go() -> io::Result<()> {
    let process = game();
    make_ready(&process)?;
    let mailbox = Mailbox::new(N64Ram::new(&process, 0));
    let ended = End::Removed(b3313_protocol::RemoveReason::Ended);
    mailbox.write_chat_draft(&text::field("> /end_"))?;

    // The host typed /end: the Enter that sent it is the game's Start button, and is
    // still down when the server's answer ends the session.
    leave_game(
        &mailbox,
        &mut ShownPlayers::default(),
        &ended,
        true,
        ChatSize::Normal,
    )?;

    // No line is left to draw a box round, and the game counts the keys' lease down
    // by itself, with no bridge left to.
    assert_eq!(text_at(&process, CHAT_DRAFT)?, "");
    assert_eq!(raw(&process, CHAT_SHOWN, 4)?, [1, 30, 0, 0]);
    Ok(())
}

/// A paused game publishes nothing: its bridge is then to send no state, so the server
/// has other games run the objects it had.
#[test]
fn a_game_that_stops_publishing_its_mario_is_not_running() -> io::Result<()> {
    let process = game();
    let mailbox = Mailbox::new(N64Ram::new(&process, 0));
    let mut session = Session::new(Instant::now());
    let state = [1; PLAYER_STATE_SIZE];
    let count = || -> io::Result<u32> {
        let published = mailbox.read_local_published()?;
        published
            .map(|(_, count)| count)
            .ok_or_else(|| io::Error::other("nothing published"))
    };

    // A frame or two without a new publishing is nothing; half a second is a stop.
    crate::mailbox::testing::publish(&process, &state, 2)?;
    let mut running = Vec::new();
    for _ in 0..=super::STALLED_AFTER {
        running.push(session.is_game_running(count()?));
    }
    assert_eq!(running.pop(), Some(false));
    assert!(running.iter().all(|&running| running));

    // It goes on as soon as the game does.
    crate::mailbox::testing::publish(&process, &state, 4)?;
    assert!(session.is_game_running(count()?));
    Ok(())
}

/// A save state loaded from before the session, or from another, puts another world in
/// the game, which goes on making its levels from it while the server sends the right one.
#[test]
fn the_sessions_world_is_put_back_in_a_game_that_has_another() -> io::Result<()> {
    let process = game();
    make_ready(&process)?;
    let mailbox = Mailbox::new(N64Ram::new(&process, 0));
    let mut session = Session::new(Instant::now());
    let world = [7; WORLD_INPUTS_SIZE];
    let world_at = len::MAILBOX_SESSION_WORLD_OFFSET;
    let in_game = || raw(&process, world_at, WORLD_INPUTS_SIZE);

    session.take_world(&mailbox, Box::new(world))?;
    assert_eq!(in_game()?, world);

    // Sent again while the game has it: left alone, as a write could tear a read of it.
    crate::mailbox::testing::written(&process);
    session.take_world(&mailbox, Box::new(world))?;
    assert_eq!(
        crate::mailbox::testing::written(&process),
        Vec::<usize>::new()
    );

    // The save state, as from before the game had a session world.
    let address = layout::MAILBOX_ADDR + layout::MAILBOX_SESSION_WORLD_OFFSET;
    N64Ram::new(&process, 0).write(address, &[0; WORLD_INPUTS_SIZE])?;
    session.take_world(&mailbox, Box::new(world))?;
    assert_eq!(in_game()?, world);
    Ok(())
}

#[test]
fn leaving_takes_the_session_out_of_the_game() -> io::Result<()> {
    let process = game();
    make_ready(&process)?;
    let mailbox = Mailbox::new(N64Ram::new(&process, 0));
    let me = PlayerId::new(0).ok_or_else(|| io::Error::other("no player 0"))?;
    let other = PlayerId::new(1).ok_or_else(|| io::Error::other("no player 1"))?;
    let gold = Outfit::named("gold").ok_or_else(|| io::Error::other("no gold"))?;

    // A session as the game has it: another player, a name and an outfit, a line of chat
    // on screen, and an area whose objects all but one are other games' to run.
    let mut shown = ShownPlayers::default();
    apply_snapshot(&mailbox, me, &[(other, [7; PLAYER_STATE_SIZE])], &mut shown)?;
    let mine = Person {
        role: Role::Host,
        outfit: gold,
        name: "Luigi",
    };
    mailbox.write_people(&mine, &[], GameSettings::DEFAULT)?;
    for row in text::rows("Luigi: hello", ChatSize::Normal) {
        mailbox.write_chat_row(0, &row)?;
    }
    mailbox.show_chat(1, false, ChatSize::Normal)?;
    let mut owned = ObjectSet::default();
    owned.insert(3);
    mailbox.write_objects_owned((9, 1), &owned, &ObjectSet::default())?;
    mailbox.write_session_progress(&Progress::from_bytes([0xFF; PROGRESS_SIZE]))?;

    leave_game(&mailbox, &mut shown, &End::Left, false, ChatSize::Normal)?;

    // The game takes a sequence of nothing for no progress to add to a save.
    let progress = len::MAILBOX_PROGRESS_IN_OFFSET + len::PROGRESS_SEQUENCE_OFFSET;
    assert_eq!(raw(&process, progress, 4)?, [0; 4]);

    assert_eq!(raw(&process, FIRST_REMOTE_PLAYER, 4)?.first(), Some(&0));
    assert_eq!(raw(&process, CHAT_SHOWN, 4)?.first(), Some(&0));
    // Nobody has a name, a role or an outfit: Mario wears the game's own colors again.
    let people = raw(&process, PEOPLE, len::PEOPLE_SEQUENCE_OFFSET)?;
    assert!(people.iter().all(|&byte| byte == 0));
    // The game takes its word on who runs what only for the level it is in, and no level
    // has a negative number, so every object runs as it would in a game alone.
    let place = raw(&process, OBJECTS_OWNED, 4)?;
    let level = place.first_chunk().map(|bytes| i16::from_be_bytes(*bytes));
    assert!(level.is_some_and(|level| level < 0));
    // Each record is whole: an odd sequence would have the game ignore it.
    for sequence_at in [
        OBJECTS_OWNED + len::OBJECTS_OWNED_SEQUENCE_OFFSET,
        PEOPLE + len::PEOPLE_SEQUENCE_OFFSET,
    ] {
        let sequence = raw(&process, sequence_at, 4)?;
        assert_eq!(sequence.last().map(|low| low % 2), Some(0));
    }
    Ok(())
}

/// Steps a session with no other player in it until `done`, for a second at most.
fn step_until(
    session: &mut Session,
    mailbox: &Mailbox<'_, crate::ram::testing::FakeProcess>,
    connection: &mut Connection,
    people: &mut People,
    done: impl Fn() -> io::Result<bool>,
) -> io::Result<bool> {
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        session.step(
            mailbox,
            connection,
            Instant::now(),
            people,
            &mut |_| {},
            false,
        )?;
        if done()? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A game that is reset counts its rings from nothing: a place the bridge kept in one
/// would be far ahead of the game's, and what the bridge wrote there never taken.
#[test]
fn a_game_started_again_has_its_rings_read_anew() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
        let _stopping = StopOnDrop(&stop);
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut people = People::new(&options(server));
        let mut connection = Connection::join(server, "", 0)?;
        let mut session = Session::new(Instant::now());
        let mut advance = |session: &mut Session| {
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
        advance(&mut session)?;

        // Far into the game's rings, as after a long session; then the game is reset,
        // and for a moment has no mailbox.
        let far = Some(4000);
        session.rings.in_count = far;
        N64Ram::new(&process, 0).write(layout::MAILBOX_ADDR, &[0; 4])?;
        advance(&mut session)?;
        assert_eq!(session.rings.in_count, far, "kept while there is no game");

        make_ready(&process)?;
        advance(&mut session)?;
        assert_ne!(session.rings.in_count, far);
        Ok(())
    })
}

#[test]
fn the_game_is_told_its_bridge_is_here_for_as_long_as_it_is() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
        let _stopping = StopOnDrop(&stop);
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut people = People::new(&options(server));
        let mut connection = Connection::join(server, "", 0)?;
        let mut session = Session::new(Instant::now());
        let lease =
            || -> io::Result<Option<u8>> { Ok(raw(&process, BRIDGE_LEASE, 4)?.last().copied()) };
        let is_fresh = || Ok(lease()?.is_some_and(|frames| frames > 100));

        let given = step_until(
            &mut session,
            &mailbox,
            &mut connection,
            &mut people,
            is_fresh,
        )?;
        assert!(given);

        // The game counts it down as it runs, and the bridge puts it back.
        N64Ram::new(&process, 0).write(BRIDGE_LEASE_ADDRESS, &1_u32.to_be_bytes())?;
        let renewed = step_until(
            &mut session,
            &mailbox,
            &mut connection,
            &mut people,
            is_fresh,
        )?;
        assert!(renewed);

        // A bridge that leaves says so at once, and does not leave the game to find out.
        leave_game(
            &mailbox,
            &mut session.shown,
            &End::Left,
            false,
            ChatSize::Normal,
        )?;
        assert_eq!(lease()?, Some(0));
        Ok(())
    })
}

#[test]
fn leaving_writes_nothing_to_a_game_that_is_not_the_multiplayer_one() -> io::Result<()> {
    let process = game();
    let mailbox = Mailbox::new(N64Ram::new(&process, 0));

    leave_game(
        &mailbox,
        &mut ShownPlayers::default(),
        &End::Left,
        false,
        ChatSize::Normal,
    )?;

    assert!(process.bytes.borrow().iter().all(|&byte| byte == 0));
    Ok(())
}

#[test]
fn a_game_not_ready_still_paces_the_loop() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
        let _stopping = StopOnDrop(&stop);
        // Never made ready, as a game being reset is for a moment, or another ROM for good.
        let process = game();
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut people = People::new(&options(server));
        let mut connection = Connection::join(server, "", 0)?;
        let mut session = Session::new(Instant::now());

        let span = Duration::from_millis(300);
        let deadline = Instant::now() + span;
        let mut steps = 0_u32;
        while Instant::now() < deadline {
            session.step(
                &mailbox,
                &mut connection,
                Instant::now(),
                &mut people,
                &mut |_| {},
                false,
            )?;
            steps += 1;
        }
        // Each step waits for the next send or frame, as it does with the game ready; a
        // loop that did not would take a whole core and read the game's RAM thousands of
        // times a second.
        // The frames are the shorter of the two; a few times as many steps is still paced.
        let paced = span.as_millis() / super::FRAME_INTERVAL.as_millis();
        assert!(u128::from(steps) <= paced * 3, "{steps} steps in {span:?}");
        Ok(())
    })
}

#[test]
fn other_players_are_not_written_to_a_game_that_is_not_the_multiplayer_one() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
        let _stopping = StopOnDrop(&stop);
        // Never made ready: a game without the mailbox, whose RAM here is its own.
        let process = game();
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let mut people = People::new(&options(server));
        let mut connection = Connection::join(server, "", 0)?;
        let mut other = Connection::join(server, "", 0)?;
        let mut session = Session::new(Instant::now());

        // Long enough for the other player, who is elsewhere to a game in no level, to be
        // sent and then drawn.
        let deadline = Instant::now() + Duration::from_millis(1500);
        let mut next_state = Instant::now();
        while Instant::now() < deadline {
            let now = Instant::now();
            if now >= next_state {
                other.send_state([1; PLAYER_STATE_SIZE]);
                next_state = now + TICK_INTERVAL;
            }
            other.poll(now)?;
            session.step(
                &mailbox,
                &mut connection,
                now,
                &mut people,
                &mut |_| {},
                false,
            )?;
        }

        assert!(process.bytes.borrow().iter().all(|&byte| byte == 0));

        // The player, who sees nobody, is told why: once, and that the game has no
        // mailbox at all.
        let mut told = Vec::new();
        for later in [super::WRONG_ROM_AFTER, super::WRONG_ROM_AFTER * 2] {
            let now = Instant::now() + later;
            let mut note = |event| {
                if let Event::WrongRom(found) = event {
                    told.push(found);
                }
            };
            session.step(
                &mailbox,
                &mut connection,
                now,
                &mut people,
                &mut note,
                false,
            )?;
        }
        assert_eq!(told, [None]);
        Ok(())
    })
}
