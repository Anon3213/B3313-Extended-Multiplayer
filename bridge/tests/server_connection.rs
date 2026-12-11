//! The bridge's connection code against a real server on a loopback socket.

use b3313_bridge::client::{Connection, Playing, is_other_save, wrong_server};
use b3313_bridge::mailbox::RingCoin;
use b3313_bridge::server_mods::{self, Mine};
use b3313_protocol::metrics::REPORT_INTERVAL;
use b3313_protocol::secure::ServerKey;
use b3313_protocol::{
    ChatLine, Claim, HitKind, Message, Name, Outfit, PLAYER_STATE_SIZE, PlayerId, PlayerUpdate,
    RemoveReason, Role, RosterEntry, Rule, Rules, Terms, UNCOUNTED_COIN,
};
use b3313_server::config::Keeping;
use b3313_server::{Command, Config, Order, StopOnDrop, serve, serve_with_console};
use std::io;
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Runs `test` against a server, then stops the server, even if `test` panics.
fn with_server(test: impl FnOnce(std::net::SocketAddr) -> io::Result<()>) -> io::Result<()> {
    with_configured_server(Config::default(), test)
}

/// As `with_server`, with the server's settings given.
fn with_configured_server(
    config: Config,
    test: impl FnOnce(std::net::SocketAddr) -> io::Result<()>,
) -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let address = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let server = scope.spawn(|| serve(&socket, config, &stop, |_| {}));
        let stopping = StopOnDrop(&stop);
        let outcome = test(address);
        drop(stopping);
        server
            .join()
            .map_err(|_| io::Error::other("server thread panicked"))??;
        outcome
    })
}

/// Polls until a snapshot with another player's state arrives, or `limit` passes.
fn first_snapshot(
    connection: &mut Connection,
    limit: Duration,
) -> io::Result<Option<Vec<PlayerUpdate>>> {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        let snapshot = connection.poll(Instant::now())?.snapshots.pop();
        if let Some(snapshot) = snapshot.filter(|snapshot| !snapshot.players.is_empty()) {
            return Ok(Some(snapshot.players));
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(None)
}

/// Windows fails a receive of a datagram longer than its buffer, where other systems cut the
/// datagram short; neither may end the server, which anyone can send to.
#[test]
fn a_join_that_names_the_servers_key_joins_that_server_and_no_other() -> io::Result<()> {
    let key = ServerKey::generate().map_err(io::Error::other)?;
    let another = ServerKey::generate().map_err(io::Error::other)?.public();
    // One place, so that the second join shows the first gave its place back.
    let config = Config {
        key: Some(key.clone()),
        max_players: 1,
        ..Config::default()
    };
    with_configured_server(config, |server| {
        let join = |expected| {
            let limit = Duration::from_secs(5);
            Connection::join_unless((server, Some(expected)), "", 0, limit, &mut || true)
        };

        // The server answers, and knows the password, and is not the one meant.
        let Err(error) = join(another) else {
            return Err(io::Error::other("joined a server with another key"));
        };
        let wrong = wrong_server(&error).ok_or_else(|| io::Error::other(error))?;
        assert_eq!((wrong.expected, wrong.met), (another, key.public()));

        let joined = join(key.public())?;
        assert_eq!(joined.server_key(), key.public());
        Ok(())
    })
}

/// A bridge held up, as by a slow look at the game, finds several ticks waiting: each is kept,
/// for a player elsewhere may be in only one of them.
#[test]
fn every_snapshot_that_waited_is_given_oldest_first() -> io::Result<()> {
    with_server(|server| {
        let mut waiting = Connection::join(server, "", 0)?;
        let mut moving = Connection::join(server, "", 0)?;
        let until = Instant::now() + Duration::from_millis(400);
        let mut sequence = 0_u8;
        while Instant::now() < until {
            sequence = sequence.wrapping_add(1);
            moving.send_state([sequence; PLAYER_STATE_SIZE]);
            moving.poll(Instant::now() + Duration::from_millis(33))?;
        }
        let received = waiting.poll(Instant::now())?;
        assert!(
            received.snapshots.len() >= 2,
            "{}",
            received.snapshots.len()
        );
        let arrived: Vec<Instant> = received.snapshots.iter().map(|s| s.arrived).collect();
        assert!(arrived.is_sorted(), "oldest first");
        Ok(())
    })
}

#[test]
fn a_datagram_too_long_to_be_a_packet_is_dropped() -> io::Result<()> {
    with_server(|server| {
        let stranger = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        stranger.send_to(&[0xA5; 2000], server)?;

        Connection::join(server, "", 0).map(|_| ())
    })
}

#[test]
fn bridges_of_different_versions_join_one_server_and_play_apart() -> io::Result<()> {
    with_server(|server| {
        let mut first = Connection::join(server, "", 2)?;
        let mut other_game = Connection::join(server, "", 1)?;
        // Each is the first of a session of their own.
        assert_eq!(first.player(), other_game.player());

        // All in one place: the first is shown the one who plays its game, and not the other.
        let mut same_game = Connection::join(server, "", 2)?;
        first.send_state(standing_at(0.0));
        other_game.send_state(standing_at(7.0));
        other_game.flush()?;
        same_game.send_state(standing_at(3.0));
        same_game.flush()?;
        let seen = first_snapshot(&mut first, Duration::from_secs(2))?;
        let seen: Vec<_> = seen.unwrap_or_default();
        let players: Vec<_> = seen.iter().map(|update| update.player).collect();
        assert_eq!(players, [same_game.player()]);
        assert_eq!(
            seen.first().map(|update| update.state),
            Some(standing_at(3.0))
        );
        // And the one of the other game, alone in its session, is shown nobody.
        assert_eq!(
            first_snapshot(&mut other_game, Duration::from_millis(300))?,
            None
        );
        Ok(())
    })
}

#[test]
fn a_bridge_whose_game_the_server_does_not_know_is_told_which_one_its_session_plays()
-> io::Result<()> {
    with_server(|server| {
        // The games a server does not know share a session, which plays one at a time.
        let _first = Connection::join(server, "", 200)?;
        let Err(error) = Connection::join(server, "", 201) else {
            return Err(io::Error::other("joined a session playing another game"));
        };
        // Both games, the session's first.
        let told = error.to_string();
        let session = told.find("number 200");
        let own = told.find("number 201");
        assert!(session.is_some() && session < own, "{told}");

        // The same game, and one that says no game, are let in.
        Connection::join(server, "", 200)?;
        Connection::join(server, "", 0).map(|_| ())
    })
}

#[test]
fn two_bridges_see_each_other() -> io::Result<()> {
    with_server(|server| {
        let mut first = Connection::join(server, "", 0)?;
        let mut second = Connection::join(server, "", 0)?;
        // In the same level and area, so each gets the other's every state.
        second.send_state(standing_at(0.0));
        first.send_state(standing_at(7.0));
        first.flush()?;

        let seen = first_snapshot(&mut second, Duration::from_secs(2))?;

        // The first state sent is the first sequence number.
        let expected = PlayerUpdate {
            player: first.player(),
            sequence: 1,
            state: standing_at(7.0),
        };
        assert_eq!(seen, Some(vec![expected]));
        assert!(second.is_server_alive(Instant::now()));
        Ok(())
    })
}

#[test]
fn a_ping_times_the_round_trip_and_the_report_counts_the_link() -> io::Result<()> {
    with_server(|server| {
        let mut connection = Connection::join(server, "", 0)?;
        let start = Instant::now();
        connection.ping_if_due(start);
        // Not due yet, so nothing is sent.
        connection.ping_if_due(start);
        let waited = Duration::from_millis(300);
        connection.poll(start + waited)?;

        let report = connection
            .report_if_due(start + REPORT_INTERVAL)
            .ok_or_else(|| io::Error::other("no report after a full interval"))?;
        assert_eq!(report.sent.packets, 1);
        assert_eq!(report.round_trips.count, 1);
        assert!(report.round_trips.max < waited);
        // The Pong and a snapshot every 33 ms, none of them lost on loopback.
        assert!(report.received.packets >= 4, "{report}");
        assert_eq!(report.losses.missing, 0);
        Ok(())
    })
}

/// A state in area 1 of level 16, `x` units along one axis.
fn standing_at(x: f32) -> b3313_protocol::PlayerState {
    let mut state = [0; PLAYER_STATE_SIZE];
    // struct MpPlayerSlot: active, areaIndex, levelNum, then pos[0].
    let place = [1, 1, 0, 16];
    let position = x.to_be_bytes();
    for (slot, byte) in state.iter_mut().zip(place.iter().chain(&position)) {
        *slot = *byte;
    }
    state
}

/// A bridge that joins again after its server went silent sends with its new connection the
/// coins the one before had not had acknowledged.
#[test]
fn coins_a_lost_connection_had_not_sent_go_with_the_one_joined_again() -> io::Result<()> {
    with_server(|server| {
        let mut other = Connection::join(server, "", 0)?;
        let mut lost = Connection::join(server, "", 0)?;
        // Collected as the server went silent: queued, and never sent.
        lost.queue_coin(&RingCoin {
            place: (16, 1),
            name: 5,
            value: 1,
        });
        let mut again = Connection::join(server, "", 0)?;
        again.carry_coins_from(&lost);

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut heard = Vec::new();
        while heard.is_empty() && Instant::now() < deadline {
            other.send_state(standing_at(0.0));
            other.flush()?;
            again.send_state(standing_at(7.0));
            again.send_coins();
            again.poll(Instant::now())?;
            heard = other
                .poll(Instant::now() + Duration::from_millis(33))?
                .coins;
        }
        let names: Vec<u16> = heard.iter().map(|coin| coin.name).collect();
        assert_eq!(names, [5]);
        Ok(())
    })
}

/// B3313's green, orange, purple and white coins are worth nothing or less to the game, which
/// reports that value's low byte: such a coin goes to the others as one that counts for nobody,
/// and one with no name, which no other game could find, is not sent at all.
#[test]
fn a_coin_whose_effect_was_its_collectors_alone_goes_uncounted() -> io::Result<()> {
    with_server(|server| {
        let mut other = Connection::join(server, "", 0)?;
        let mut collector = Connection::join(server, "", 0)?;
        let coin = |name: u16, value: u8| RingCoin {
            place: (16, 1),
            name,
            value,
        };
        // A green coin's -3, a nameless purple coin's -1, a white coin's 0, and a yellow one.
        let reported = [coin(5, 0xFD), coin(0, 0xFF), coin(6, 0), coin(7, 1)];
        for reported in &reported {
            collector.queue_coin(reported);
        }

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut heard = Vec::new();
        while heard.len() < 3 && Instant::now() < deadline {
            other.send_state(standing_at(0.0));
            other.flush()?;
            collector.send_state(standing_at(7.0));
            collector.send_coins();
            collector.poll(Instant::now())?;
            heard.extend(
                other
                    .poll(Instant::now() + Duration::from_millis(33))?
                    .coins,
            );
        }
        let heard: Vec<(u16, u8)> = heard.iter().map(|coin| (coin.name, coin.value)).collect();
        assert_eq!(heard, [(5, UNCOUNTED_COIN), (6, UNCOUNTED_COIN), (7, 1)]);
        Ok(())
    })
}

#[test]
fn a_hit_sent_over_and_over_reaches_its_target_once() -> io::Result<()> {
    with_server(|server| {
        let mut attacker = Connection::join(server, "", 0)?;
        let mut target = Connection::join(server, "", 0)?;
        attacker.send_state(standing_at(0.0));
        target.send_state(standing_at(100.0));
        target.flush()?;
        // Let both states reach the server before the hit is judged.
        attacker.poll(Instant::now() + Duration::from_millis(100))?;

        attacker.queue_hit(target.player(), HitKind::Kick);
        let mut hurts = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            attacker.send_hits();
            attacker.flush()?;
            let received = target.poll(Instant::now() + Duration::from_millis(33))?;
            hurts.extend(received.hurts);
        }

        let seen: Vec<_> = hurts.iter().map(|h| (h.attacker, h.kind)).collect();
        assert_eq!(seen, [(attacker.player(), HitKind::Kick)]);
        Ok(())
    })
}

/// Runs `test` against a server that takes console commands, as `with_server` does.
fn with_console_server(
    test: impl FnOnce(std::net::SocketAddr, &mpsc::Sender<Order>) -> io::Result<()>,
) -> io::Result<()> {
    with_configured_console_server(Config::default(), test)
}

/// As `with_console_server`, with the server's settings given.
fn with_configured_console_server(
    config: Config,
    test: impl FnOnce(std::net::SocketAddr, &mpsc::Sender<Order>) -> io::Result<()>,
) -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    let (commands, received) = mpsc::channel();
    thread::scope(|scope| {
        let (socket, stop) = (&socket, &stop);
        // The command receiver moves to the server's thread; only the sender stays here.
        let serving =
            scope.spawn(move || serve_with_console(socket, config, stop, &received, |_| {}));
        let stopping = StopOnDrop(stop);
        let outcome = test(server, &commands);
        drop(stopping);
        serving
            .join()
            .map_err(|_| io::Error::other("server thread panicked"))??;
        outcome
    })
}

/// Polls until the server says why `connection` was removed, or two seconds pass.
fn removal(connection: &mut Connection) -> io::Result<Option<RemoveReason>> {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let received = connection.poll(Instant::now() + Duration::from_millis(33))?;
        if received.removed.is_some() {
            return Ok(received.removed);
        }
    }
    Ok(None)
}

/// A bridge in the chat: its connection, and the lines it has been sent that no check has
/// looked for yet.
struct Chatter {
    connection: Connection,
    lines: Vec<ChatLine>,
}

impl Chatter {
    fn join(server: std::net::SocketAddr, name: &str, host_password: &str) -> io::Result<Self> {
        let mut connection = Connection::join(server, "", 0)?;
        // Sent now, so that players are introduced in the order they join.
        connection.introduce(Name::new(name).as_ref(), None, host_password);
        connection.flush()?;
        Ok(Self {
            connection,
            lines: Vec::new(),
        })
    }

    fn poll(&mut self) -> io::Result<Option<RemoveReason>> {
        let until = Instant::now() + Duration::from_millis(33);
        let received = self.connection.poll(until)?;
        self.lines.extend(received.said);
        Ok(received.removed)
    }

    /// Has this player type `text`, sent as a bridge sends it: again each send slot until the
    /// server says it has it.
    fn say(&mut self, text: &str) -> io::Result<()> {
        let message = Message::new(text).ok_or_else(|| io::Error::other("an empty message"))?;
        self.connection.queue_say(message);
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.connection.says_waiting() > 0 {
            if Instant::now() >= deadline {
                return Err(io::Error::other(format!(
                    "\"{text}\" was never acknowledged"
                )));
            }
            self.connection.send_says();
            self.poll()?;
        }
        Ok(())
    }

    /// Waits until this bridge has been sent a chat line containing `wanted`, and returns who
    /// it was from; or an error once two seconds pass.
    fn heard(&mut self, wanted: &str) -> io::Result<Option<PlayerId>> {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let found = self
                .lines
                .iter()
                .position(|line| line.text.as_str().contains(wanted));
            if let Some(index) = found {
                return Ok(self.lines.remove(index).from);
            }
            if Instant::now() >= deadline {
                return Err(io::Error::other(format!("never heard \"{wanted}\"")));
            }
            self.poll()?;
        }
    }
}

/// Introduces `connection`'s player as `name`, knowing `host_password`, again each send slot
/// until the server's roster lists them, as a bridge does; and returns how it lists them.
fn introduce_until_listed(
    connection: &mut Connection,
    name: &str,
    host_password: &str,
) -> io::Result<RosterEntry> {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        connection.introduce(Name::new(name).as_ref(), None, host_password);
        let until = Instant::now() + Duration::from_millis(33);
        let roster = connection.poll(until)?.roster;
        let me = connection.player();
        let listed = roster.and_then(|roster| roster.into_iter().find(|entry| entry.player == me));
        if let Some(entry) = listed {
            return Ok(entry);
        }
    }
    Err(io::Error::other(format!("{name} was never listed")))
}

#[test]
fn a_bridge_joining_again_from_another_address_has_its_players_name_and_role_back() -> io::Result<()>
{
    let config = Config {
        host_password: "my own".to_owned(),
        ..Config::default()
    };
    with_configured_server(config, |server| {
        let mut first = Connection::join(server, "", 0)?;
        let host = introduce_until_listed(&mut first, "Mario", "my own")?;
        assert_eq!(host.role, Role::Host);
        // Another who knows the host password, and asks for the name, while Mario is in.
        let mut other = Connection::join(server, "", 0)?;
        let listed = introduce_until_listed(&mut other, "Mario", "my own")?;
        let as_listed = (listed.name.as_str(), listed.role);
        assert_eq!(as_listed, ("Mario 2", Role::Player));

        // Mario's bridge loses the server and joins again on a socket of its own, so from
        // another address, as after a router gave the player another.
        first.leave_to_return();
        let mut again = Connection::join(server, "", 0)?;
        again.come_back_from(&first);
        drop(first);
        let back = introduce_until_listed(&mut again, "Somebody", "")?;
        assert_eq!((back.name.as_str(), back.role), ("Mario", Role::Host));
        Ok(())
    })
}

#[test]
fn a_moderator_the_host_appoints_in_the_chat_removes_a_player() -> io::Result<()> {
    let config = Config {
        host_password: "my own".to_owned(),
        ..Config::default()
    };
    with_configured_server(config, |server| {
        let mut host = Chatter::join(server, "Mario", "my own")?;
        let mut helper = Chatter::join(server, "Luigi", "")?;
        let mut third = Chatter::join(server, "Peach", "")?;
        // Everyone is told as each is listed, and that comes from the server, not a player.
        assert_eq!(host.heard("Peach joined")?, None);

        helper.say("hello all")?;
        assert_eq!(host.heard("hello all")?, Some(helper.connection.player()));

        // Not a moderator yet, so told so; then appointed, and obeyed.
        helper.say("/kick Peach")?;
        assert_eq!(helper.heard("Only the host and moderators")?, None);
        host.say("/mod luigi")?;
        assert_eq!(third.heard("Luigi is now a moderator")?, None);
        helper.say("/kick Peach")?;
        assert_eq!(removal(&mut third.connection)?, Some(RemoveReason::Kicked));
        assert_eq!(host.heard("Peach was removed")?, None);
        Ok(())
    })
}

#[test]
fn each_line_of_help_is_one_row_of_the_chat_in_the_game() -> io::Result<()> {
    let config = Config {
        host_password: "my own".to_owned(),
        ..Config::default()
    };
    with_configured_server(config, |server| {
        let mut host = Chatter::join(server, "Mario", "my own")?;
        host.heard("Mario joined")?;

        host.say("/help")?;
        // The host's help is the longest, and its last line is the host's own command.
        let deadline = Instant::now() + Duration::from_secs(2);
        let is_all =
            |lines: &[ChatLine]| lines.iter().any(|line| line.text.as_str().contains("/end"));
        while !is_all(&host.lines) && Instant::now() < deadline {
            host.poll()?;
        }
        assert!(host.lines.len() >= 5, "{:?}", host.lines);
        // As the game shows a line from the server: after a dash. A line cut in two would
        // push another off the six rows the game shows at once.
        for line in &host.lines {
            let shown = format!("- {}", line.text.as_str());
            let normal = b3313_bridge::text::ChatSize::Normal;
            assert_eq!(b3313_bridge::text::rows(&shown, normal).len(), 1, "{shown}");
        }
        Ok(())
    })
}

/// A player's `/ping` reaches the bridge of another in their level as the place the server
/// has them at, and the rules the host sets reach every bridge.
#[test]
fn a_ping_and_the_rules_reach_the_other_bridges() -> io::Result<()> {
    let config = Config {
        host_password: "my own".to_owned(),
        ..Config::default()
    };
    with_configured_server(config, |server| {
        let mut host = Chatter::join(server, "Mario", "my own")?;
        let mut other = Chatter::join(server, "Luigi", "")?;
        host.heard("Luigi joined")?;
        host.connection.send_state(standing_at(250.0));
        other.connection.send_state(standing_at(0.0));
        other.connection.flush()?;
        host.say("/ping")?;
        host.say("/forbid bots")?;

        let deadline = Instant::now() + Duration::from_secs(2);
        let (mut pings, mut rules) = (Vec::new(), None);
        while (pings.is_empty() || rules != Some(Rules::ALLOWED.with(Rule::Bots, false)))
            && Instant::now() < deadline
        {
            let received = other
                .connection
                .poll(Instant::now() + Duration::from_millis(33))?;
            pings.extend(received.pings);
            rules = received.rules.or(rules);
        }
        let places: Vec<_> = pings.iter().map(|ping| (ping.from, ping.level)).collect();
        assert!(
            places.contains(&(host.connection.player(), 16)),
            "{pings:?}"
        );
        let at = pings.first().map(|ping| ping.position.get());
        assert_eq!(at, Some([250.0, 0.0, 0.0]));
        assert_eq!(rules, Some(Rules::ALLOWED.with(Rule::Bots, false)));
        Ok(())
    })
}

#[test]
fn the_host_ends_the_session_from_the_chat_and_everyone_is_told() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let config = Config {
        host_password: "my own".to_owned(),
        ..Config::default()
    };
    // Set only when the test is over: the server is to stop at the host's word alone.
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let serving = scope.spawn(|| serve(&socket, config, &stop, |_| {}));
        let _stopping = StopOnDrop(&stop);
        let mut host = Chatter::join(server, "Mario", "my own")?;
        let mut guest = Chatter::join(server, "Luigi", "")?;
        host.heard("Luigi joined")?;

        guest.say("/end")?;
        assert_eq!(guest.heard("Only the host can end")?, None);

        // Not with `say`, which would take the answer for itself: the answer is the removal.
        let end = Message::new("/end").ok_or_else(|| io::Error::other("an empty message"))?;
        host.connection.queue_say(end);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut told = None;
        while told.is_none() && Instant::now() < deadline {
            host.connection.send_says();
            told = host.poll()?;
        }
        assert_eq!(told, Some(RemoveReason::Ended));
        assert_eq!(removal(&mut guest.connection)?, Some(RemoveReason::Ended));

        while !serving.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            serving.is_finished(),
            "the server ran on after its session ended"
        );
        Ok(())
    })
}

#[test]
fn a_server_that_is_stopped_tells_its_players_the_session_has_ended() -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| serve(&socket, Config::default(), &stop, |_| {}));
        let stopping = StopOnDrop(&stop);
        let mut player = Connection::join(server, "", 0)?;

        drop(stopping);

        // At once, where it used to wait out the server's silence to learn it.
        assert_eq!(removal(&mut player)?, Some(RemoveReason::Ended));
        Ok(())
    })
}

/// Polls until the server's roster shows `player` wearing `outfit`, or two seconds pass.
fn sees_worn(connection: &mut Connection, player: PlayerId, outfit: Outfit) -> io::Result<bool> {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let received = connection.poll(Instant::now() + Duration::from_millis(33))?;
        let worn = received.roster.is_some_and(|roster| {
            roster
                .iter()
                .any(|entry| entry.player == player && entry.outfit == outfit)
        });
        if worn {
            return Ok(true);
        }
    }
    Ok(false)
}

#[test]
fn an_outfit_a_bridge_asks_to_wear_is_shown_to_everyone() -> io::Result<()> {
    with_server(|server| {
        let mut chooser = Chatter::join(server, "Luigi", "")?;
        let mut watcher = Chatter::join(server, "Peach", "")?;
        let luigi = chooser.connection.player();
        let gold = Outfit::named("gold").ok_or_else(|| io::Error::other("no gold outfit"))?;
        // Until he asks, he wears what his number gives, which is not gold.
        assert_ne!(Outfit::of_player(luigi), gold);

        chooser.connection.wear(gold);
        chooser.connection.flush()?;
        assert!(sees_worn(&mut watcher.connection, luigi, gold)?);
        assert!(sees_worn(&mut chooser.connection, luigi, gold)?);
        Ok(())
    })
}

#[test]
fn a_kicked_bridge_is_told_and_the_others_stay() -> io::Result<()> {
    with_console_server(|server, commands| {
        let mut stayer = Connection::join(server, "", 0)?;
        let mut kicked = Connection::join(server, "", 0)?;
        commands
            .send(Command::Kick(kicked.player()).into())
            .map_err(io::Error::other)?;

        assert_eq!(removal(&mut kicked)?, Some(RemoveReason::Kicked));

        // The other player is still in, and sees the kicked one gone.
        let mut present = u16::MAX;
        let deadline = Instant::now() + Duration::from_secs(2);
        while present != 0 && Instant::now() < deadline {
            let mut received = stayer.poll(Instant::now() + Duration::from_millis(33))?;
            if let Some(snapshot) = received.snapshots.pop() {
                present = snapshot.present;
            }
        }
        assert_eq!(present, 0);
        assert!(stayer.is_server_alive(Instant::now()));
        Ok(())
    })
}

#[test]
fn banning_an_address_removes_everyone_playing_from_it() -> io::Result<()> {
    with_console_server(|server, commands| {
        let mut first = Connection::join(server, "", 0)?;
        let mut second = Connection::join(server, "", 0)?;
        commands
            .send(Command::BanAddress(Ipv4Addr::LOCALHOST.into()).into())
            .map_err(io::Error::other)?;

        assert_eq!(removal(&mut first)?, Some(RemoveReason::Banned));
        assert_eq!(removal(&mut second)?, Some(RemoveReason::Banned));
        Ok(())
    })
}

#[test]
fn a_bridge_with_nothing_to_send_stays_in_the_session() -> io::Result<()> {
    with_server(|server| {
        let mut idle = Connection::join(server, "", 0)?;
        let timeout = Config::default().player_timeout;
        let deadline = Instant::now() + timeout + Duration::from_secs(1);
        while Instant::now() < deadline {
            idle.keep_alive(true);
            idle.poll(Instant::now())?;
            thread::sleep(Duration::from_millis(100));
        }

        let mut newcomer = Connection::join(server, "", 0)?;
        assert_ne!(
            newcomer.player(),
            idle.player(),
            "the idle player's number was reused"
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut shown = None;
        while shown.is_none() && Instant::now() < deadline {
            let mut received = newcomer.poll(Instant::now() + Duration::from_millis(33))?;
            shown = received.snapshots.pop().map(|snapshot| snapshot.present);
        }
        // Still in the session, as their number shows, and not shown to anyone: a game at a
        // menu has no Mario.
        assert_eq!(shown, Some(0));
        assert!(idle.is_server_alive(Instant::now()));
        Ok(())
    })
}

/// A server that keeps the save its players play, in a folder of the test's own, which is
/// removed once `test` has run.
fn with_server_that_owns_its_save(
    name: &str,
    test: impl FnOnce(std::net::SocketAddr, &mpsc::Sender<Order>) -> io::Result<()>,
) -> io::Result<()> {
    let folder = std::env::temp_dir().join(format!("b3313-own-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let config = Config {
        progress: Keeping::Own,
        progress_folder: Some(folder.clone()),
        ..Config::default()
    };
    let outcome = with_configured_console_server(config, test);
    let _ = std::fs::remove_dir_all(&folder);
    outcome
}

/// Asks the server what its session of `game` asks of whoever joins.
fn ask(server: std::net::SocketAddr, game: u8) -> io::Result<Terms> {
    let asked = Connection::ask(
        (server, None),
        "",
        game,
        Duration::from_secs(5),
        &mut || true,
    );
    asked.map(|(terms, _)| terms)
}

/// Joins the server's session of `game`, saying `claim` of the save the game plays.
fn join_saying(server: std::net::SocketAddr, game: u8, claim: Claim) -> io::Result<Connection> {
    let playing = Playing { game, claim };
    let limit = Duration::from_secs(5);
    Connection::join_unless((server, None), "", playing, limit, &mut || true)
}

/// The number of the first to join a session.
fn first_player() -> io::Result<PlayerId> {
    PlayerId::new(0).ok_or_else(|| io::Error::other("0 is a player's number"))
}

#[test]
fn a_bridge_that_asks_is_told_what_save_to_start_its_game_with_and_holds_no_place() -> io::Result<()>
{
    // Where players play their own saves, nothing is asked of them, and the asker is not in.
    with_server(|server| {
        assert_eq!(ask(server, 2)?, Terms::default());
        let first = Connection::join(server, "", 2)?;
        assert_eq!(first.player(), first_player()?);
        Ok(())
    })?;
    with_server_that_owns_its_save("ask", |server, _| {
        let terms = ask(server, 2)?;
        assert!(terms.save.is_some(), "the save is the server's");
        assert_eq!(ask(server, 2)?, terms, "the same to whoever asks");
        assert_ne!(ask(server, 3)?, terms, "each version has a save of its own");
        // A version the server does not know has no save kept for it.
        assert_eq!(ask(server, 200)?, Terms::default());
        let first = join_saying(server, 2, Claim::of(terms))?;
        assert_eq!(first.player(), first_player()?);
        Ok(())
    })
}

#[test]
fn only_a_game_started_with_the_servers_save_plays_where_the_save_is_the_servers() -> io::Result<()>
{
    with_server_that_owns_its_save("join", |server, commands| {
        let terms = ask(server, 2)?;
        let _playing = join_saying(server, 2, Claim::of(terms))?;

        // A game that plays its player's own save is told why not, in words for the player.
        let Err(refused) = Connection::join(server, "", 2) else {
            return Err(io::Error::other("joined with the player's own save"));
        };
        assert!(is_other_save(&refused), "{refused}");
        assert!(refused.to_string().contains("join again"), "{refused}");

        // The save emptied, it is another: a game started with the old one is not let back
        // in with what it holds, and one that asks anew is.
        commands
            .send(Order::of_game(2, Command::Reset))
            .map_err(io::Error::other)?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut emptied = terms;
        while emptied == terms && Instant::now() < deadline {
            emptied = ask(server, 2)?;
        }
        assert!(emptied.save.is_some() && emptied != terms, "{emptied:?}");
        let stale = join_saying(server, 2, Claim::of(terms));
        assert!(stale.is_err_and(|error| is_other_save(&error)));
        join_saying(server, 2, Claim::of(emptied)).map(|_| ())
    })
}

#[test]
fn a_game_started_with_a_servers_save_is_kept_out_where_players_play_their_own() -> io::Result<()> {
    // What it got would never reach its player's save.
    with_server(|server| {
        let lost = join_saying(server, 2, Claim::ServerSave(7));
        assert!(lost.is_err_and(|error| is_other_save(&error)));
        Ok(())
    })
}

#[test]
fn the_mods_a_server_offers_are_listed_and_fetched_whole_into_the_cache() -> io::Result<()> {
    let folder = std::env::temp_dir().join(format!("b3313-offers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let (mods, cache) = (folder.join("mods"), folder.join("cache"));
    std::fs::create_dir_all(mods.join("tag"))?;
    // Larger than a run of pieces asked for at once, and not a whole number of pieces.
    let script = "-- a line of the mod\n".repeat(4000);
    let main = format!("-- name: Tag\n-- description: Catch them.\n{script}");
    std::fs::write(mods.join("tag").join("main.lua"), main)?;
    std::fs::write(mods.join("hud.lua"), "print(1)")?;
    let config = Config {
        mods_folder: Some(mods.clone()),
        ..Config::default()
    };
    let outcome = with_configured_server(config, |server| {
        let limit = Duration::from_secs(5);
        let (terms, link) = Connection::ask((server, None), "", 2, limit, &mut || true)?;
        assert_eq!(terms.mods, 2);
        let mut link = link.ok_or_else(|| io::Error::other("no channel to fetch over"))?;
        let listings = server_mods::list(&mut link, terms.mods, &mut || true)?;
        let mut ids: Vec<&str> = listings.iter().map(|listing| listing.id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(ids, ["hud", "tag"]);
        assert!(listings.iter().any(|listing| listing.size > 64 * 1024));
        let mut arrived = 0;
        for listing in &listings {
            let mut progress = |bytes: usize| arrived += bytes;
            server_mods::fetch(&mut link, listing, &cache, &mut || true, &mut progress)?;
            assert!(server_mods::is_cached(&cache, &listing.hash));
        }
        let sizes: u32 = listings.iter().map(|listing| listing.size).sum();
        assert_eq!(u32::try_from(arrived).ok(), Some(sizes));
        // The server owner's own mods are the same mods as those taken.
        let compared = server_mods::compare(listings, &mods);
        assert!(compared.iter().all(|offer| offer.mine == Mine::Same));
        Ok(())
    });
    let _ = std::fs::remove_dir_all(&folder);
    outcome
}
