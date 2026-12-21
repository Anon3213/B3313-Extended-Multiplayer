use super::{Connection, Received, player_for, slot_for};
use crate::mailbox::RemoteSlot;
use b3313_protocol::objects::object_id;
use b3313_protocol::secure::{Binding, Channel, Initiator, Responder, ServerKey, Token};
use b3313_protocol::{
    Features, GameSettings, Mode, Name, OBJECT_STATE_SIZE, ObjectSet, ObjectUpdate, Outfit,
    PROTOCOL_VERSION, Packet, PlayerId, Race, RejectReason, Role, RosterEntry, Rule, Rules, Timer,
};
use std::io;
use std::time::{Duration, Instant};

#[test]
fn a_name_with_both_kinds_of_address_is_joined_at_its_ipv4_one() {
    let parse = |text: &str| text.parse::<std::net::SocketAddr>().ok();
    let (v6, v4) = (parse("[::1]:41313"), parse("127.0.0.1:41313"));
    let both: Vec<_> = [v6, v4].into_iter().flatten().collect();
    assert_eq!(super::preferred(&both), v4);
    let only_v6: Vec<_> = v6.into_iter().collect();
    assert_eq!(super::preferred(&only_v6), v6);
    assert_eq!(super::preferred(&[]), None);
}

fn id(value: u8) -> PlayerId {
    PlayerId::new(value).unwrap_or_else(|| unreachable!())
}

/// A server of another version: it answers every packet as the real one answers a `Hello`
/// it cannot read, with a rejection in its own version's packets.
fn server_of_version(version: u8) -> io::Result<std::net::SocketAddr> {
    let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    let address = socket.local_addr()?;
    let mut answer = Packet::Rejected(RejectReason::WrongVersion).encode();
    if let Some(byte) = answer.get_mut(4) {
        *byte = version;
    }
    std::thread::spawn(move || {
        let mut buffer = [0; 2048];
        while let Ok((_, from)) = socket.recv_from(&mut buffer) {
            let _ = socket.send_to(&answer, from);
        }
    });
    Ok(address)
}

#[test]
fn a_server_of_another_version_is_named_not_waited_for() -> io::Result<()> {
    for (version, word) in [
        (PROTOCOL_VERSION + 1, "newer"),
        (PROTOCOL_VERSION - 1, "older"),
    ] {
        let started = std::time::Instant::now();
        let Err(error) = Connection::join(server_of_version(version)?, "", 0) else {
            unreachable!("a server of another version cannot be joined");
        };
        assert!(error.to_string().contains(word), "{error}");
        // Said at the first answer, not after the whole wait for a silent server.
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
    Ok(())
}

/// A server that gives a second cookie when the first comes back, as one does to a client
/// whose address changed as it joined, and lets in only a first handshake message made for
/// the cookie it came with.
fn server_giving_a_second_cookie() -> io::Result<std::net::SocketAddr> {
    use b3313_protocol::secure::derive_key;
    let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    let address = socket.local_addr()?;
    let salt = [5; 16];
    let key = derive_key("", &salt).map_err(io::Error::other)?;
    let identity = ServerKey::generate().map_err(io::Error::other)?;
    std::thread::spawn(move || {
        let mut buffer = [0; 2048];
        while let Ok((length, from)) = socket.recv_from(&mut buffer) {
            let Ok(Packet::Hello {
                cookie,
                game,
                handshake,
            }) = Packet::decode(buffer.get(..length).unwrap_or_default())
            else {
                continue;
            };
            let answer = if cookie < 2 {
                Packet::Challenge {
                    cookie: cookie + 1,
                    salt,
                }
            } else {
                let binding = Binding { cookie, game };
                let accepted = Responder::accept(&key, &identity, binding, &handshake);
                let Ok(token) = Token::generate() else {
                    return;
                };
                let welcome = Packet::Welcome {
                    player: id(3),
                    token,
                    features: Features::OURS,
                }
                .encode();
                match accepted.and_then(|(responder, _)| responder.finish(&welcome)) {
                    Ok((_, handshake)) => Packet::Accept { handshake },
                    Err(_) => Packet::Rejected(RejectReason::WrongPassword),
                }
            };
            let _ = socket.send_to(&answer.encode(), from);
        }
    });
    Ok(address)
}

#[test]
fn a_new_cookie_has_the_first_handshake_message_made_anew_for_it() -> io::Result<()> {
    let server = server_giving_a_second_cookie()?;
    let joined = Connection::join_within(server, "", 0, Duration::from_secs(5))?;
    assert_eq!(joined.player(), id(3));
    Ok(())
}

/// Two Challenges with different cookies, as when the server's cookie period turns
/// between two Hellos in flight: the server let in the first message the client made, and
/// answers with the Accept for it while the client is already asking with a second.
#[test]
fn a_join_whose_first_message_was_let_in_finishes_though_a_second_cookie_came_after_it()
-> io::Result<()> {
    let server = super::testing::server_whose_cookie_period_turns(0)?;
    let joined = Connection::join_within(server, "", 0, Duration::from_secs(5))?;
    assert_eq!(joined.player(), id(3));
    Ok(())
}

#[test]
fn every_other_player_gets_a_distinct_slot_and_nobody_gets_their_own() {
    for me in 0..16 {
        let slots: Vec<_> = (0..16)
            .filter_map(|other| slot_for(id(me), id(other)))
            .map(RemoteSlot::index)
            .collect();
        assert_eq!(slots, (0..15).collect::<Vec<_>>(), "player {me}");
    }
}

#[test]
fn each_slot_leads_back_to_the_player_it_shows() {
    for me in 0..16 {
        for other in (0..16).filter(|&other| other != me) {
            let slot = slot_for(id(me), id(other));
            let back = slot.and_then(|slot| player_for(id(me), slot));
            assert_eq!(back, Some(id(other)), "player {me} seeing {other}");
        }
    }
}

#[test]
fn a_join_is_asked_whether_to_go_on_while_it_waits_and_stops_when_told() -> io::Result<()> {
    // A server that is there and never answers: its socket takes what is sent.
    let silent = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    let server = silent.local_addr()?;
    let started = Instant::now();
    let mut asked = 0;
    let mut go_on = || {
        asked += 1;
        asked < 4
    };
    let joined =
        Connection::join_unless((server, None), "", 0, Duration::from_secs(30), &mut go_on);
    assert_eq!(
        joined.err().map(|error| error.kind()),
        Some(io::ErrorKind::Interrupted)
    );
    // Asked again as it waits, which keeps a game going meanwhile, and let go at the no,
    // nowhere near the thirty seconds allowed.
    assert_eq!(asked, 4);
    assert!(started.elapsed() < Duration::from_secs(5));
    Ok(())
}

#[test]
fn a_port_nobody_listens_at_is_waited_out_as_a_silent_server_is() -> io::Result<()> {
    // Linux reports an earlier send to a closed port as a refused connection, where
    // Windows reports it as a reset one: either is no answer yet, not the end of the join.
    assert!(super::is_quiet(&io::ErrorKind::ConnectionRefused.into()));
    assert!(super::is_quiet(&io::ErrorKind::ConnectionReset.into()));
    let closed = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))?.local_addr()?;
    let limit = Duration::from_millis(800);
    let started = Instant::now();
    let joined = Connection::join_within(closed, "", 0, limit);
    assert_eq!(
        joined.err().map(|error| error.kind()),
        Some(io::ErrorKind::TimedOut)
    );
    assert!(started.elapsed() >= limit);
    Ok(())
}

/// Acknowledgements taken over many packets go to the server as one, naming every stream,
/// and no more often than the server sends again what it has not had acknowledged.
#[test]
fn acknowledgements_go_together_once_a_tick() {
    use b3313_protocol::Stream;
    let start = Instant::now();
    let mut due = super::AcksDue::default();
    for stream in [Stream::Chat, Stream::Coins, Stream::Chat, Stream::Attacks] {
        due.note(stream);
    }
    assert_eq!(
        due.take(start),
        [Stream::Chat, Stream::Coins, Stream::Attacks]
    );
    assert_eq!(due.take(start), []);
    // More, a moment later: kept until a tick has passed since the last.
    due.note(Stream::Chat);
    let soon = start + super::ACK_INTERVAL / 2;
    assert_eq!(due.take(soon), []);
    assert_eq!(due.take(start + super::ACK_INTERVAL), [Stream::Chat]);
}

/// A connection joined to nobody, and the server's end of its channel, to seal with what it
/// is to receive.
fn connection_and_its_server() -> io::Result<(Connection, Channel)> {
    let (key, binding) = ([7; 32], Binding { cookie: 1, game: 0 });
    let identity = ServerKey::generate().map_err(io::Error::other)?;
    let (initiator, hello) = Initiator::start(&key, binding, &[]).map_err(io::Error::other)?;
    let (responder, _) =
        Responder::accept(&key, &identity, binding, &hello).map_err(io::Error::other)?;
    let (server, reply) = responder.finish(&[]).map_err(io::Error::other)?;
    let (channel, _, met) = initiator.finish(&reply).map_err(io::Error::other)?;
    let token = Token::generate().map_err(io::Error::other)?;
    let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    let connection = Connection::joined(socket, (id(3), token, Features::OURS), channel, met)?;
    Ok((connection, server))
}

/// `messages` as the server sends them together.
fn sealed(server: &mut Channel, messages: &[Packet]) -> io::Result<Vec<Vec<u8>>> {
    b3313_protocol::seal_all(server, messages).map_err(io::Error::other)
}

/// What the connection makes of `datagrams`, arriving in this order between two polls.
fn taken(connection: &mut Connection, datagrams: &[Vec<u8>]) -> Received {
    let mut received = Received::default();
    for datagram in datagrams {
        connection.receive(datagram, Instant::now(), &mut received);
    }
    received
}

/// What the server says whole, the last word stands for: a datagram the network held up
/// until after a later one takes nothing back, whether it comes in the same poll or the next.
#[test]
fn what_is_sent_whole_is_not_taken_back_by_a_datagram_come_late() -> io::Result<()> {
    let states_of = |rules, running: bool| {
        [
            Packet::Rules(rules),
            Packet::Settings(GameSettings::decode([0, u8::from(running)])),
            Packet::Mode(running.then_some(Mode::Race(Race { seconds_left: 60 }))),
            Packet::Timer(Timer {
                running,
                ..Timer::default()
            }),
            Packet::Roster(if running { vec![] } else { vec![listed(3)] }),
        ]
    };
    let forbidden = Rules::default().with(Rule::Hits, false);
    for same_poll in [true, false] {
        let (mut connection, mut server) = connection_and_its_server()?;
        let older = sealed(&mut server, &states_of(Rules::default(), false))?;
        let newer = sealed(&mut server, &states_of(forbidden, true))?;
        let mut received = taken(&mut connection, &newer);
        if same_poll {
            for datagram in &older {
                connection.receive(datagram, Instant::now(), &mut received);
            }
        } else {
            let late = taken(&mut connection, &older);
            assert_eq!(late.rules, None);
            assert_eq!(late.settings, None);
            assert_eq!(late.mode, None);
            assert_eq!(late.timer, None);
            assert_eq!(late.roster, None);
        }
        assert_eq!(received.rules, Some(forbidden));
        assert_eq!(received.settings, Some(GameSettings::decode([0, 1])));
        assert!(matches!(received.mode, Some(Some(Mode::Race(_)))));
        assert!(received.timer.is_some_and(|timer| timer.running));
        assert_eq!(received.roster, Some(vec![]));
        // Late or not, a roster with this player in it says that the server knows them.
        assert!(connection.listed);

        // What comes after both is news again.
        let latest = sealed(&mut server, &[Packet::Rules(Rules::default())])?;
        let received = taken(&mut connection, &latest);
        assert_eq!(received.rules, Some(Rules::default()));
    }
    Ok(())
}

fn listed(player: u8) -> RosterEntry {
    RosterEntry {
        player: id(player),
        role: Role::Player,
        outfit: Outfit::of_player(id(player)),
        name: Name::new("Luigi").unwrap_or_else(|| unreachable!()),
    }
}

/// An `ObjectUpdates` about `place` giving object `owned` to this player and saying `alive`
/// is, with a state of object `moved` of player 1's.
fn objects(place: (i16, u8), owned: u16, alive: u16, moved: u16) -> Packet {
    let mut set = ObjectSet::default();
    set.insert(owned);
    let mut state = [0; OBJECT_STATE_SIZE];
    state[..2].copy_from_slice(&moved.to_be_bytes());
    Packet::ObjectUpdates {
        level: place.0,
        area: place.1,
        owned: set,
        gone: ObjectSet::default(),
        children: Some(vec![alive]),
        states: vec![ObjectUpdate {
            owner: id(1),
            sequence: 1,
            state,
        }],
    }
}

/// Who runs which object is the last word's too, but a state come late is still taken, as the
/// later news may have none of that object: only one about a place left is of no use.
#[test]
fn late_object_news_gives_its_states_and_not_who_runs_what() -> io::Result<()> {
    let (mut connection, mut server) = connection_and_its_server()?;
    let elsewhere = sealed(&mut server, &[objects((9, 1), 1, 0x8081, 30)])?;
    let older = sealed(&mut server, &[objects((16, 1), 1, 0x8081, 31)])?;
    let newer = sealed(&mut server, &[objects((16, 1), 2, 0x8101, 32)])?;
    let news_of = |received: Received| {
        received.objects.map(|news| {
            let moved: Vec<u16> = news.states.iter().map(|it| object_id(&it.state)).collect();
            let owned: Vec<u16> = news.owned.ids().collect();
            (news.place, owned, news.children, moved)
        })
    };
    let told = |moved: &[u16]| Some(((16, 1), vec![2], Some(vec![0x8101]), moved.to_vec()));

    assert_eq!(news_of(taken(&mut connection, &newer)), told(&[32]));
    assert_eq!(news_of(taken(&mut connection, &older)), told(&[31]));
    assert_eq!(news_of(taken(&mut connection, &elsewhere)), None);
    Ok(())
}

/// A network gone for a moment, as while Wi-Fi moves to another access point, loses the
/// packets sent meanwhile and is no reason to leave the session; whatever else a send says
/// is.
#[test]
fn a_network_gone_for_a_moment_only_loses_what_is_sent() {
    for kind in [
        io::ErrorKind::NetworkUnreachable,
        io::ErrorKind::HostUnreachable,
        io::ErrorKind::NetworkDown,
        io::ErrorKind::AddrNotAvailable,
        io::ErrorKind::WouldBlock,
        io::ErrorKind::ConnectionReset,
    ] {
        assert!(super::is_lost_in_sending(&kind.into()), "{kind:?}");
    }
    for kind in [io::ErrorKind::PermissionDenied, io::ErrorKind::InvalidInput] {
        assert!(!super::is_lost_in_sending(&kind.into()), "{kind:?}");
    }
}

/// What someone between a bridge and its server does with a Hello: the datagrams sent to
/// the bridge, as from the server, ahead of whatever the server answers, and whether the
/// Hello goes on to the server.
struct Forged {
    sent: Vec<Vec<u8>>,
    passed: bool,
}

/// Someone between a bridge and its server, asked what to do with each Hello by its cookie.
type Forger = Box<dyn FnMut(u64) -> Forged + Send>;

/// A link to `server` on which `forge` is asked what to do with each Hello whose cookie
/// it is given. Its threads run until the test ends.
fn forging_link(
    server: std::net::SocketAddr,
    mut forge: impl FnMut(u64) -> Forged + Send + 'static,
) -> io::Result<std::net::SocketAddr> {
    use std::net::{Ipv4Addr, UdpSocket};
    use std::sync::{Arc, Mutex};
    let near = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?);
    let far = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?);
    far.connect(server)?;
    let address = near.local_addr()?;
    let bridge = Arc::new(Mutex::new(None));
    let (out_near, out_far, out_bridge) = (near.clone(), far.clone(), bridge.clone());
    std::thread::spawn(move || {
        let mut buffer = [0; 2048];
        while let Ok((length, from)) = out_near.recv_from(&mut buffer) {
            if let Ok(mut bridge) = out_bridge.lock() {
                *bridge = Some(from);
            }
            let datagram = buffer.get(..length).unwrap_or_default();
            let forged = match Packet::decode(datagram) {
                Ok(Packet::Hello { cookie, .. }) => forge(cookie),
                _ => Forged {
                    sent: Vec::new(),
                    passed: true,
                },
            };
            for sent in &forged.sent {
                let _ = out_near.send_to(sent, from);
            }
            if forged.passed {
                let _ = out_far.send(datagram);
            }
        }
    });
    std::thread::spawn(move || {
        let mut buffer = [0; 2048];
        while let Ok(length) = far.recv(&mut buffer) {
            if let Some(to) = bridge.lock().ok().and_then(|bridge| *bridge) {
                let _ = near.send_to(buffer.get(..length).unwrap_or_default(), to);
            }
        }
    });
    Ok(address)
}

/// A refusal of the password, as the server would send it.
fn forged_wrong_password() -> Vec<u8> {
    Packet::Rejected(RejectReason::WrongPassword).encode()
}

/// Someone who sends the bridge a refusal of its password at once each of the first two
/// times it asks: before it has a cookie, and as it shows its password, ahead of the
/// server's answer.
fn refusing_twice() -> impl FnMut(u64) -> Forged + Send + 'static {
    let mut asked = 0;
    move |cookie| {
        let mut sent = Vec::new();
        if asked == 0 || (asked == 1 && cookie != 0) {
            asked += 1;
            sent.push(forged_wrong_password());
        }
        Forged { sent, passed: true }
    }
}

/// Someone who answers the bridge's first Hello with a refusal of its version, ahead of
/// the server's Challenge: one that needs no password to make.
fn refusing_the_version() -> impl FnMut(u64) -> Forged + Send + 'static {
    let mut asked = 0;
    move |_| {
        asked += 1;
        let mut refusal = forged_wrong_password();
        if let Some(byte) = refusal.get_mut(4) {
            *byte = PROTOCOL_VERSION + 1;
        }
        let sent = if asked == 1 {
            vec![refusal]
        } else {
            Vec::new()
        };
        Forged { sent, passed: true }
    }
}

/// Someone who keeps the bridge's first Hellos from the server and answers with a
/// Challenge of their own, then refuses the password shown for it, ahead of the
/// server's real Challenge, which that Hello then brings.
fn challenging_then_refusing() -> impl FnMut(u64) -> Forged + Send + 'static {
    const FORGED_COOKIE: u64 = 0x5EED;
    let mut refused = false;
    move |cookie| match cookie {
        0 => Forged {
            sent: vec![
                Packet::Challenge {
                    cookie: FORGED_COOKIE,
                    salt: [9; 16],
                }
                .encode(),
            ],
            passed: false,
        },
        FORGED_COOKIE if !std::mem::replace(&mut refused, true) => Forged {
            sent: vec![forged_wrong_password()],
            passed: true,
        },
        _ => Forged {
            sent: Vec::new(),
            passed: true,
        },
    }
}

/// A refusal outside the handshake proves nothing: one forged does not keep a player out
/// of a server that lets them in, and one the server means is still told within seconds.
#[test]
fn a_forged_refusal_is_outlasted_and_a_real_one_still_told_at_once() -> io::Result<()> {
    use b3313_server::{Config, StopOnDrop, serve};
    let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    let server = socket.local_addr()?;
    let stop = std::sync::atomic::AtomicBool::new(false);
    let config = Config {
        password: "right".to_owned(),
        ..Config::default()
    };
    std::thread::scope(|scope| {
        scope.spawn(|| serve(&socket, config, &stop, |_| {}));
        let _stopping = StopOnDrop(&stop);
        let forgeries: [(&str, Forger); 3] = [
            ("refusing twice", Box::new(refusing_twice())),
            ("refusing the version", Box::new(refusing_the_version())),
            (
                "challenging then refusing",
                Box::new(challenging_then_refusing()),
            ),
        ];
        for (forgery, forge) in forgeries {
            let forging = forging_link(server, forge)?;
            let joined = Connection::join_within(forging, "right", 0, Duration::from_secs(5));
            assert!(joined.is_ok(), "{forgery}: {:?}", joined.err());
        }

        let started = Instant::now();
        let refused = Connection::join_within(server, "wrong", 0, Duration::from_secs(10));
        let error = refused.err().ok_or_else(|| io::Error::other("joined"))?;
        assert!(super::is_wrong_password(&error), "{error}");
        assert!(started.elapsed() < Duration::from_millis(2500));
        Ok(())
    })
}
