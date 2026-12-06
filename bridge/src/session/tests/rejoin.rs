//! Joining the server again: only the one joined, after it started again, over a slow link,
//! into a full session, and with the game kept going meanwhile.

use crate::client::{Connection, is_wrong_password, wrong_server};
use crate::layout;
use crate::mailbox::Mailbox;
use crate::mailbox::testing::{game, make_ready, raw};
use crate::people::People;
use crate::ram::N64Ram;
use crate::session::finding::{LOOK_ELSEWHERE_AFTER, Lookout};
use crate::session::rejoin::{Link, rejoin};
use crate::session::testing::{CHAT_ROWS, options};
use crate::session::{End, Event, Options, STOPPED_AFTER, Session};
use crate::shown::apply_snapshot;
use crate::text;
use b3313_protocol::secure::ServerKey;
use b3313_protocol::{PLAYER_STATE_SIZE, Packet, PlayerId, RemoveReason, Role, WORLD_INPUTS_SIZE};
use b3313_server::{Command, Config, StopOnDrop, serve, serve_with_console};
use std::collections::HashSet;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// Steps a session until `done`, for five seconds at most, and returns why the server
/// removed its player, if it did.
fn play_on(
    link: &mut Link<'_>,
    mailbox: &Mailbox<'_, crate::ram::testing::FakeProcess>,
    done: impl Fn(&Session, &People) -> bool,
) -> io::Result<Option<RemoveReason>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let (_, nothing_typed) = mpsc::channel();
    while Instant::now() < deadline && !done(link.session, link.people) {
        let now = Instant::now();
        link.people.send(link.connection, &nothing_typed, now)?;
        let removed = link.session.step(
            mailbox,
            link.connection,
            now,
            link.people,
            &mut |_| {},
            false,
        )?;
        if removed.is_some() {
            return Ok(removed);
        }
    }
    Ok(None)
}

/// A server's settings with a key of its own, as a server started again has the same.
fn with_a_key() -> io::Result<Config> {
    let key = ServerKey::generate().map_err(io::Error::other)?;
    Ok(Config {
        key: Some(key),
        ..Config::default()
    })
}

#[test]
fn a_bridge_joins_again_only_the_server_it_was_in() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let (socket, stop) = (&socket, &stop);
        let first = scope.spawn(move || serve(socket, Config::default(), stop, |_| {}));
        let process = game();
        make_ready(&process)?;
        let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let options = options(server);
        let mut people = People::new(&options);
        let mut connection = Connection::join(server, "", 0)?;
        let was_in = connection.server_key();
        let mut session = Session::new(Instant::now());
        let mut link = Link {
            connection: &mut connection,
            session: &mut session,
            people: &mut people,
        };

        // The server goes, and another, with a key of its own, answers at its address:
        // as when the address has come to be someone else's, or someone poses as it.
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        first
            .join()
            .map_err(|_| io::Error::other("the first server panicked"))??;
        stop.store(false, std::sync::atomic::Ordering::Relaxed);
        scope.spawn(move || serve(socket, Config::default(), stop, |_| {}));
        let _stopping = StopOnDrop(stop);

        let never = AtomicBool::new(false);
        let game_kept = (&mut mailbox, &mut Lookout::default());
        let ended = rejoin(&options, &never, game_kept, &mut link, &mut |_| {});

        let Err(End::Refused(error)) = ended else {
            return Err(io::Error::other(format!("joined or ended as {ended:?}")));
        };
        let wrong = wrong_server(&error).ok_or_else(|| io::Error::other(error))?;
        assert_eq!(wrong.expected, was_in);
        assert_ne!(wrong.met, was_in);
        Ok(())
    })
}

#[test]
fn a_bridge_whose_server_starts_again_joins_the_new_one() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    let (commands, received) = mpsc::channel();
    let config = with_a_key()?;
    let again = config.clone();
    thread::scope(|scope| {
        let (socket, stop) = (&socket, &stop);
        let first =
            scope.spawn(move || serve_with_console(socket, config, stop, &received, |_| {}));
        let _stopping = StopOnDrop(stop);
        let process = game();
        make_ready(&process)?;
        let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let options = Options {
            name: "Luigi".to_owned(),
            ..options(server)
        };
        let mut people = People::new(&options);
        let mut connection = Connection::join(server, "", 0)?;
        let mut session = Session::new(Instant::now());
        // As if the session had given this game its world, which the first server did.
        session.world = Some(Box::new([7; WORLD_INPUTS_SIZE]));
        let mut link = Link {
            connection: &mut connection,
            session: &mut session,
            people: &mut people,
        };
        play_on(&mut link, &mailbox, |_, people| people.is_listed())?;
        assert!(link.people.is_listed());

        // The server's owner restarts it: it says so and stops, and another takes its place.
        commands
            .send(Command::Restart.into())
            .map_err(|_| io::Error::other("the first server has gone"))?;
        let told = play_on(&mut link, &mailbox, |_, _| false)?;
        assert_eq!(told, Some(RemoveReason::Restarting));
        first
            .join()
            .map_err(|_| io::Error::other("the first server panicked"))??;
        scope.spawn(move || serve(socket, again, stop, |_| {}));

        let mut said = Vec::new();
        let never = AtomicBool::new(false);
        let rejoined = rejoin(
            &options,
            &never,
            (&mut mailbox, &mut Lookout::default()),
            &mut link,
            &mut |event| match event {
                Event::Reconnecting(_) => said.push("reconnecting"),
                Event::Joined(_) => said.push("joined"),
                _ => {}
            },
        );
        assert!(rejoined.is_ok(), "{rejoined:?}");
        assert_eq!(said, ["reconnecting", "joined"]);

        // The new server knows nothing of the session: the bridge says again who its
        // player is, and gives it the world the session had, which it takes for its own.
        play_on(&mut link, &mailbox, |session, people| {
            people.is_listed() && session.has_session_world
        })?;
        assert!(link.people.is_listed());
        assert!(link.session.has_session_world);
        let name = link
            .people
            .roster()
            .first()
            .map(|entry| entry.name.as_str());
        assert_eq!(name, Some("Luigi"));
        // And the player in the game was told what went on.
        let rows = raw(&process, CHAT_ROWS, 8 * text::ROW_BYTES)?;
        let rows = String::from_utf8_lossy(&rows).into_owned();
        assert!(rows.contains("Connection lost"), "{rows}");
        assert!(rows.contains("Joined again"), "{rows}");
        Ok(())
    })
}

/// A connection that drops and comes back while the server runs on: the bridge joins again
/// from a socket of its own, so from another address, and the player is who they were,
/// though someone else who knows the host password asked for their name meanwhile.
#[test]
fn a_bridge_back_at_a_server_that_ran_on_has_its_players_name_and_role() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    let config = Config {
        host_password: "my own".to_owned(),
        ..Config::default()
    };
    thread::scope(|scope| {
        scope.spawn(|| serve(&socket, config, &stop, |_| {}));
        let _stopping = StopOnDrop(&stop);
        let process = game();
        make_ready(&process)?;
        let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let options = Options {
            name: "Mario".to_owned(),
            host_password: "my own".to_owned(),
            ..options(server)
        };
        let mut people = People::new(&options);
        let mut connection = Connection::join(server, "", 0)?;
        let mut session = Session::new(Instant::now());
        let mut link = Link {
            connection: &mut connection,
            session: &mut session,
            people: &mut people,
        };
        play_on(&mut link, &mailbox, |_, people| people.is_listed())?;
        let mut other = Connection::join(server, "", 0)?;
        other.introduce(b3313_protocol::Name::new("Mario").as_ref(), None, "my own")?;

        let never = AtomicBool::new(false);
        let game_kept = (&mut mailbox, &mut Lookout::default());
        let rejoined = rejoin(&options, &never, game_kept, &mut link, &mut |_| {});
        assert!(rejoined.is_ok(), "{rejoined:?}");
        let me = link.connection.player();
        let is_back = |people: &People| {
            let roster = people.roster();
            let mine = roster.iter().find(|entry| entry.player == me);
            mine.is_some_and(|entry| entry.name.as_str() == "Mario" && entry.role == Role::Host)
        };
        play_on(&mut link, &mailbox, |_, people| is_back(people))?;
        assert!(is_back(link.people), "{:?}", link.people.roster());
        Ok(())
    })
}

/// A server's cookie period may turn while a bridge joins again, which sends it two
/// Challenges: that is no refusal, and must not end the session.
#[test]
fn a_bridge_joins_again_though_the_servers_cookie_period_turned_as_it_did() -> io::Result<()> {
    // Joined as ever the first time, and the period turns as it joins again.
    let server = crate::client::testing::server_whose_cookie_period_turns(1)?;
    let process = game();
    make_ready(&process)?;
    let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
    let options = options(server);
    let mut people = People::new(&options);
    let mut connection = Connection::join_within(server, "", 0, Duration::from_secs(5))?;
    let mut session = Session::new(Instant::now());
    let mut link = Link {
        connection: &mut connection,
        session: &mut session,
        people: &mut people,
    };

    // Given up after a while, should it never join, rather than after two minutes.
    let leaving = AtomicBool::new(false);
    let (joined, ended) = mpsc::channel::<()>();
    let rejoined = thread::scope(|inner| {
        let leaving = &leaving;
        inner.spawn(move || {
            if ended.recv_timeout(Duration::from_secs(8)).is_err() {
                leaving.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
        let game_kept = (&mut mailbox, &mut Lookout::default());
        let rejoined = rejoin(&options, leaving, game_kept, &mut link, &mut |_| {});
        let _ = joined.send(());
        rejoined
    });
    assert!(rejoined.is_ok(), "{rejoined:?}");
    Ok(())
}

/// A link to `server` that holds every datagram `delay` on its way each way, as a satellite
/// does, for the one bridge that sends to it, and notes where each Hello that shows the server
/// a password came from: each try to join is made from a socket of its own. Its threads run
/// until the test ends.
fn slow_link(
    server: std::net::SocketAddr,
    delay: Duration,
) -> io::Result<(std::net::SocketAddr, Arc<Mutex<Vec<SocketAddr>>>)> {
    let near = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?);
    let far = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?);
    far.connect(server)?;
    let address = near.local_addr()?;
    let shown = Arc::new(Mutex::new(Vec::new()));
    let noted = shown.clone();
    // The bridge's address, which changes with each try to join.
    let bridge = std::sync::Arc::new(std::sync::Mutex::new(None));
    let held = move |send: Box<dyn FnOnce() + Send>| {
        thread::spawn(move || {
            thread::sleep(delay);
            send();
        });
    };
    let (out_near, out_far, out_bridge) = (near.clone(), far.clone(), bridge.clone());
    thread::spawn(move || {
        let mut buffer = [0; 2048];
        while let Ok((length, from)) = out_near.recv_from(&mut buffer) {
            if let Ok(mut bridge) = out_bridge.lock() {
                *bridge = Some(from);
            }
            let datagram = buffer.get(..length).unwrap_or_default().to_vec();
            if matches!(Packet::decode(&datagram), Ok(Packet::Hello { cookie, .. }) if cookie != 0)
                && let Ok(mut noted) = noted.lock()
            {
                noted.push(from);
            }
            let far = out_far.clone();
            held(Box::new(move || {
                let _ = far.send(&datagram);
            }));
        }
    });
    thread::spawn(move || {
        let mut buffer = [0; 2048];
        while let Ok(length) = far.recv(&mut buffer) {
            let to = bridge.lock().ok().and_then(|bridge| *bridge);
            let datagram = buffer.get(..length).unwrap_or_default().to_vec();
            let near = near.clone();
            if let Some(to) = to {
                held(Box::new(move || {
                    let _ = near.send_to(&datagram, to);
                }));
            }
        }
    });
    Ok((address, shown))
}

#[test]
fn a_bridge_joins_again_over_a_link_slower_than_a_second_a_join() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
        let _stopping = StopOnDrop(&stop);
        // 300 ms each way: a join's two round trips take 1.2 s, longer than the second
        // each try to join again once had.
        let (slow, _) = slow_link(server, Duration::from_millis(300))?;
        let process = game();
        make_ready(&process)?;
        let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let options = options(slow);
        let mut people = People::new(&options);
        let mut connection = Connection::join(server, "", 0)?;
        let mut session = Session::new(Instant::now());
        let mut link = Link {
            connection: &mut connection,
            session: &mut session,
            people: &mut people,
        };

        // Given up after a while, should it never join, rather than after two minutes.
        let leaving = AtomicBool::new(false);
        let (joined, ended) = mpsc::channel::<()>();
        let rejoined = thread::scope(|inner| {
            let leaving = &leaving;
            inner.spawn(move || {
                if ended.recv_timeout(Duration::from_secs(8)).is_err() {
                    leaving.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            });
            let game_kept = (&mut mailbox, &mut Lookout::default());
            let rejoined = rejoin(&options, leaving, game_kept, &mut link, &mut |_| {});
            let _ = joined.send(());
            rejoined
        });

        assert!(rejoined.is_ok(), "{rejoined:?}");
        Ok(())
    })
}

/// A server whose owner changed its password and started it again refuses the bridge, which
/// ends the session at once: trying again for two minutes would show the server the old
/// password again and again, and it would stop answering the player's address.
#[test]
fn a_bridge_refused_its_password_as_it_joins_again_gives_up_at_once() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    let config = with_a_key()?;
    let changed = Config {
        password: "changed".to_owned(),
        ..config.clone()
    };
    thread::scope(|scope| {
        let (socket, stop) = (&socket, &stop);
        let first = scope.spawn(move || serve(socket, config, stop, |_| {}));
        let (watched, shown) = slow_link(server, Duration::ZERO)?;
        let process = game();
        make_ready(&process)?;
        let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let options = options(watched);
        let mut people = People::new(&options);
        let mut connection = Connection::join(watched, "", 0)?;
        let mut session = Session::new(Instant::now());
        let mut link = Link {
            connection: &mut connection,
            session: &mut session,
            people: &mut people,
        };

        stop.store(true, Ordering::Relaxed);
        first
            .join()
            .map_err(|_| io::Error::other("the first server panicked"))??;
        stop.store(false, Ordering::Relaxed);
        scope.spawn(move || serve(socket, changed, stop, |_| {}));
        let _stopping = StopOnDrop(stop);
        let shown_before = shown.lock().map_or(0, |shown| shown.len());

        // Left after eight seconds, should it not end by then, rather than after two minutes:
        // it is refused only if it ends sooner.
        let leaving = AtomicBool::new(false);
        let (done, ended) = mpsc::channel::<()>();
        let rejoined = thread::scope(|inner| {
            let leaving = &leaving;
            inner.spawn(move || {
                if ended.recv_timeout(Duration::from_secs(8)).is_err() {
                    leaving.store(true, Ordering::Relaxed);
                }
            });
            let game_kept = (&mut mailbox, &mut Lookout::default());
            let rejoined = rejoin(&options, leaving, game_kept, &mut link, &mut |_| {});
            let _ = done.send(());
            rejoined
        });

        let Err(End::Refused(error)) = rejoined else {
            return Err(io::Error::other(format!("ended as {rejoined:?}")));
        };
        assert!(is_wrong_password(&error), "{error}");
        // Shown in one try alone. Within it the Hello goes again each quarter second until
        // the server answers, which a busy machine may take that long to.
        let tries: HashSet<SocketAddr> = shown.lock().map_or_else(
            |_| HashSet::new(),
            |shown| shown.iter().skip(shown_before).copied().collect(),
        );
        assert_eq!(tries.len(), 1, "the password was shown in {tries:?}");
        Ok(())
    })
}

#[test]
fn a_player_who_leaves_while_the_server_is_gone_is_let_go_at_once() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
        let process = game();
        make_ready(&process)?;
        let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let options = options(server);
        let mut people = People::new(&options);
        let mut connection = Connection::join(server, "", 0)?;
        let mut session = Session::new(Instant::now());
        let me = connection.player();
        let other = PlayerId::new(1).ok_or_else(|| io::Error::other("no player 1"))?;
        let drawn = [(other, [7; PLAYER_STATE_SIZE])];
        apply_snapshot(&mailbox, me, &drawn, &mut session.shown)?;
        // The server goes for good, and the player presses Leave.
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let leaving = AtomicBool::new(true);
        let mut link = Link {
            connection: &mut connection,
            session: &mut session,
            people: &mut people,
        };

        let game_kept = (&mut mailbox, &mut Lookout::default());
        let ended = rejoin(&options, &leaving, game_kept, &mut link, &mut |_| {});

        assert!(matches!(ended, Err(End::Left)), "{ended:?}");
        Ok(())
    })
}

/// A session full as the bridge joins again, most often with its own place not yet freed,
/// is tried again, and the player told so once, until there is room.
#[test]
fn a_session_full_as_the_bridge_joins_again_is_waited_out() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    let config = Config {
        max_players: 1,
        ..Config::default()
    };
    thread::scope(|scope| {
        scope.spawn(|| serve(&socket, config, &stop, |_| {}));
        let _stopping = StopOnDrop(&stop);
        let process = game();
        make_ready(&process)?;
        let mut mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let options = options(server);
        let mut people = People::new(&options);
        let mut connection = Connection::join(server, "", 0)?;
        let mut session = Session::new(Instant::now());
        // Someone else takes the one place while this player is away, for two seconds.
        connection.leave();
        let mut other = Connection::join(server, "", 0)?;
        scope.spawn(move || {
            thread::sleep(Duration::from_secs(2));
            other.leave();
        });
        let mut link = Link {
            connection: &mut connection,
            session: &mut session,
            people: &mut people,
        };

        let never = AtomicBool::new(false);
        let game_kept = (&mut mailbox, &mut Lookout::default());
        let rejoined = rejoin(&options, &never, game_kept, &mut link, &mut |_| {});

        assert!(rejoined.is_ok(), "{rejoined:?}");
        let rows = raw(&process, CHAT_ROWS, 8 * text::ROW_BYTES)?;
        let rows = String::from_utf8_lossy(&rows).into_owned();
        assert_eq!(rows.matches("is full").count(), 1, "{rows}");
        Ok(())
    })
}

/// The coins the game's Mario collects while the server is away are kept for it as they
/// come, beyond the few the game's ring holds.
#[test]
fn coins_collected_while_the_server_is_away_are_all_kept() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
        let _stopping = StopOnDrop(&stop);
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let options = options(server);
        let mut people = People::new(&options);
        let mut connection = Connection::join(server, "", 0)?;
        let me = connection.player();
        let mut session = Session::new(Instant::now());
        let mut link = Link {
            connection: &mut connection,
            session: &mut session,
            people: &mut people,
        };
        let ram = N64Ram::new(&process, 0);
        let ring = layout::MAILBOX_ADDR + layout::MAILBOX_COINS_OUT_OFFSET;
        let collect = |from: u32, to: u32| -> io::Result<()> {
            for count in from..to {
                let [n0, n1] = u16::try_from(count).unwrap_or(0).to_be_bytes();
                let entry = ring + 4 + count % layout::COIN_ENTRIES * 8;
                ram.write(entry, &[0, 9, 1, 1, n0, n1, 0, 0])?;
                ram.write(ring, &(count + 1).to_be_bytes())?;
            }
            Ok(())
        };

        super::play_alone(&mailbox, &mut link, me, 120, Instant::now())?;
        collect(0, 10)?;
        super::play_alone(&mailbox, &mut link, me, 120, Instant::now())?;
        collect(10, 20)?;
        super::play_alone(&mailbox, &mut link, me, 120, Instant::now())?;

        assert_eq!(link.connection.coins_waiting(), 20);
        Ok(())
    })
}

/// A game reset while the server is away is taken for one started again once it is ready,
/// as the session's step takes it: not for one that may have moved, to be looked for
/// elsewhere in the emulator's memory while it runs where it is.
#[test]
fn a_game_reset_while_the_server_is_away_is_not_looked_for_elsewhere() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
        let _stopping = StopOnDrop(&stop);
        let process = game();
        make_ready(&process)?;
        let mailbox = Mailbox::new(N64Ram::new(&process, 0));
        let options = options(server);
        let mut people = People::new(&options);
        let mut connection = Connection::join(server, "", 0)?;
        let me = connection.player();
        let mut session = Session::new(Instant::now());
        let mut link = Link {
            connection: &mut connection,
            session: &mut session,
            people: &mut people,
        };

        let start = Instant::now();
        N64Ram::new(&process, 0).write(layout::MAILBOX_ADDR, &[0; 4])?;
        super::play_alone(&mailbox, &mut link, me, 120, start)?;
        make_ready(&process)?;
        super::play_alone(&mailbox, &mut link, me, 120, start)?;

        // Longer than a game unmarked is waited on before it is looked for elsewhere, and not
        // as long as its frames may stand still, which they do here.
        let later = start + LOOK_ELSEWHERE_AFTER * 2;
        assert!(later < start + STOPPED_AFTER);
        assert!(!link.session.may_have_moved(later));
        Ok(())
    })
}

/// Lives lost before the server went and after it came back are counted as one run of
/// deaths: the count goes on, as the server's games judge by it.
#[test]
fn deaths_are_counted_on_across_joining_again() {
    let mut session = Session::new(Instant::now());
    session.vitals.note(4, 0x880);
    session.start_again(Instant::now());
    assert_eq!(session.vitals.note(3, 0x480).deaths, 1);
}

#[test]
fn joining_again_is_given_up_only_for_failures_in_a_quick_run() {
    let start = Instant::now();
    let mut faults = super::Faults::default();
    // Now and then, as a network that drops does: joined again every time.
    for minute in 0..10 {
        assert!(!faults.is_one_too_many(start + Duration::from_mins(minute)));
    }
    // One after another: the fourth ends it.
    let run = start + Duration::from_hours(1);
    let ends: Vec<bool> = (0..4)
        .map(|second| faults.is_one_too_many(run + Duration::from_secs(second)))
        .collect();
    assert_eq!(ends, [false, false, false, true]);
}
