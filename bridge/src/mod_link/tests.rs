//! The link with a game the test plays over a real connection, and a server that keeps what
//! it was sent. The link's clock is the test's; only what crosses the connection is waited
//! for.

use super::{
    ADDRESS_VARIABLE, APPLIED_EVERY, CASTS_HELD, COMMANDS_VERSION, HELLO_WITHIN, KIND_CHAT_COMMAND,
    KIND_CHAT_COMMANDS, KIND_CHAT_LINE, KIND_CHAT_VIEW, KIND_HELLO, KIND_MENU_OPEN, KIND_REFUSED,
    KIND_SAY, KIND_SESSION, KIND_SET, LANE_BYTES_HELD, LINK_VERSION, MARIO_EVERY, MENU_VERSION,
    MESSAGE_EVERY, MESSAGES_AT_ONCE, ModLink, ModListener, OLDEST_LINK_VERSION, OUT_AGAIN_AFTER,
    PENDING_MOST, Pace, RUN_AGAIN_AFTER, SECRET_VARIABLE, ToServer,
};
use crate::game_menu::{Change, FromGame};
use b3313_protocol::PlayerId;
use b3313_protocol::mods::{Field, Key, MARIO_BYTES, ModId, ModMessage, Out, Share, Table, Value};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

fn player(number: u8) -> PlayerId {
    PlayerId::new(number).unwrap_or_else(|| unreachable!())
}

/// The session's connection: this player's number, the round trip, and what the link sent the
/// server.
struct Server {
    me: PlayerId,
    round_trip: Option<Duration>,
    sent: Vec<ModMessage>,
}

impl ToServer for Server {
    fn player(&self) -> PlayerId {
        self.me
    }

    fn round_trip(&self) -> Option<Duration> {
        self.round_trip
    }

    fn send_mod(&mut self, message: ModMessage) {
        self.sent.push(message);
    }
}

impl Server {
    fn new() -> Self {
        Self {
            me: player(3),
            round_trip: None,
            sent: Vec::new(),
        }
    }

    fn take(&mut self) -> Vec<ModMessage> {
        std::mem::take(&mut self.sent)
    }
}

/// A recompiled game's end of the link.
struct Game {
    stream: TcpStream,
}

impl Game {
    fn connect(listener: &ModListener) -> io::Result<Self> {
        let [(_, address), _] = listener.environment()?;
        let stream = TcpStream::connect(address)?;
        stream.set_read_timeout(Some(Duration::from_millis(500)))?;
        Ok(Self { stream })
    }

    fn send_frame(&mut self, frame: &[u8]) -> io::Result<()> {
        let length = u16::try_from(frame.len()).map_err(io::Error::other)?;
        self.stream.write_all(&length.to_be_bytes())?;
        self.stream.write_all(frame)
    }

    fn hello(&mut self, secret: &[u8]) -> io::Result<()> {
        self.hello_as(LINK_VERSION, secret, &[])
    }

    /// A `Hello` of the link's `version`, with `more` after the secret, as a later version
    /// may say.
    fn hello_as(&mut self, version: u8, secret: &[u8], more: &[u8]) -> io::Result<()> {
        let mut frame = vec![KIND_HELLO, version];
        frame.extend_from_slice(secret);
        frame.extend_from_slice(more);
        self.send_frame(&frame)
    }

    fn send(&mut self, message: &ModMessage) -> io::Result<()> {
        self.send_frame(&message.to_bytes())
    }

    /// The next frame the link wrote, if one comes in time.
    fn frame(&mut self) -> Option<Vec<u8>> {
        let mut length = [0; 2];
        self.stream.read_exact(&mut length).ok()?;
        let mut frame = vec![0; usize::from(u16::from_be_bytes(length))];
        self.stream.read_exact(&mut frame).ok()?;
        Some(frame)
    }

    fn message(&mut self) -> Option<ModMessage> {
        ModMessage::from_bytes(&self.frame()?).ok()
    }

    /// Whether the link closed the connection.
    fn is_closed(&mut self) -> bool {
        let mut byte = [0; 1];
        match self.stream.read(&mut byte) {
            Ok(0) => true,
            Ok(_) => false,
            Err(error) => !matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ),
        }
    }
}

/// Turns the link with the clock at `now`, a few milliseconds apart as the session does, until
/// `done` says so; whether it did.
fn turn_until(
    link: &mut ModLink,
    server: &mut Server,
    now: Instant,
    mut done: impl FnMut(&ModLink, &Server) -> bool,
) -> bool {
    for _ in 0..400 {
        link.turn(server, Vec::new(), now);
        if done(link, server) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

/// Turns the link a moment with the clock at `now`, for what crosses the connection to cross.
fn turns(link: &mut ModLink, server: &mut Server, now: Instant) {
    for _ in 0..20 {
        link.turn(server, Vec::new(), now);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn is_proven(link: &ModLink, _: &Server) -> bool {
    link.game.is_some()
}

fn mod_id(number: u8) -> ModId {
    ModId {
        name: format!("mod {number}"),
        hash: [number; 32],
    }
}

fn writes(value: i64) -> Out {
    Out::Writes(vec![Field {
        table: Table::Global,
        path: vec![Key::Text(b"score".to_vec())],
        value: Value::Integer(value),
    }])
}

/// An item that fills a `ModOut` by itself.
fn large() -> Out {
    Out::Message {
        to: None,
        payload: vec![0; 1000],
    }
}

fn list_of(mods: u8, list: u16) -> ModMessage {
    ModMessage::ModsRun {
        list,
        first: 0,
        total: mods,
        mods: (0..mods).map(mod_id).collect(),
    }
}

fn no_list(list: u16) -> ModMessage {
    ModMessage::ModsRun {
        list,
        first: 0,
        total: 0,
        mods: Vec::new(),
    }
}

/// A share in round 1 of each of `mods` mods, numbered from 0.
fn shares_of(mods: u8) -> Vec<Option<Share>> {
    (0..mods)
        .map(|number| Some(Share { number, round: 1 }))
        .collect()
}

/// A game that connects to `link` and proves itself, told its number.
fn proven(link: &mut ModLink, server: &mut Server, now: Instant) -> io::Result<Game> {
    let mut game = Game::connect(&link.listener.clone())?;
    game.hello(&link.listener.secret)?;
    assert!(turn_until(link, server, now, is_proven));
    assert_eq!(game.frame(), Some(vec![KIND_SESSION, server.me.get()]));
    Ok(game)
}

/// A link with a game proven and told its number, whose list of `mods` (its number 40, the
/// bridge's 1) the server answered with a share in round 1 of each.
fn linked(mods: u8, now: Instant) -> io::Result<(ModLink, Server, Game)> {
    let mut link = ModLink::new(ModListener::open()?, now);
    let mut server = Server::new();
    let mut game = proven(&mut link, &mut server, now)?;
    game.send(&list_of(mods, 40))?;
    assert!(turn_until(&mut link, &mut server, now, |_, server| {
        !server.sent.is_empty()
    }));
    server.take();
    let answer = ModMessage::ModsShared {
        list: 1,
        shares: shares_of(mods),
    };
    link.turn(&mut server, vec![answer], now);
    assert!(matches!(
        game.message(),
        Some(ModMessage::ModsShared { list: 40, .. })
    ));
    Ok((link, server, game))
}

/// A connection is taken for the game only with the secret, and the game is then told its
/// number; one that says nothing in time is let go, and none is taken while the game holds the
/// link.
#[test]
fn a_game_proves_itself_by_the_secret_and_is_told_its_number() -> io::Result<()> {
    let now = Instant::now();
    let listener = ModListener::open()?;
    let secret = listener.secret;
    let mut link = ModLink::new(listener.clone(), now);
    let mut server = Server::new();

    let mut stranger = Game::connect(&listener)?;
    let mut wrong = secret;
    wrong[0] ^= 1;
    stranger.hello(&wrong)?;
    turns(&mut link, &mut server, now);
    assert!(stranger.is_closed());

    let mut silent = Game::connect(&listener)?;
    assert!(turn_until(&mut link, &mut server, now, |link, _| {
        !link.pending.is_empty()
    }));
    link.turn(&mut server, Vec::new(), now + HELLO_WITHIN);
    assert!(link.pending.is_empty());
    assert!(silent.is_closed());

    let _game = proven(&mut link, &mut server, now)?;
    let mut another = Game::connect(&listener)?;
    turns(&mut link, &mut server, now);
    assert!(another.is_closed());
    assert!(is_proven(&link, &server));
    assert_eq!(server.take(), Vec::new());
    Ok(())
}

/// A game of another version of the link, older or newer and saying more, is told the
/// bridge's version and closed, and the game of this version proves itself after it; without
/// the secret, another version is told nothing. This version's `Hello` with more after the
/// secret proves nothing.
#[test]
fn a_game_of_another_version_is_told_this_one_and_let_go() -> io::Result<()> {
    let now = Instant::now();
    let listener = ModListener::open()?;
    let secret = listener.secret;
    let mut link = ModLink::new(listener.clone(), now);
    let mut server = Server::new();
    let refusal = Some(vec![KIND_REFUSED, LINK_VERSION]);

    for (version, more) in [
        (OLDEST_LINK_VERSION - 1, &[][..]),
        (LINK_VERSION + 1, &[7, 7][..]),
    ] {
        let mut other = Game::connect(&listener)?;
        other.hello_as(version, &secret, more)?;
        turns(&mut link, &mut server, now);
        assert_eq!(other.frame(), refusal);
        assert!(other.is_closed());
        assert!(!is_proven(&link, &server));
    }

    let mut wrong = secret;
    wrong[0] ^= 1;
    let mut stranger = Game::connect(&listener)?;
    stranger.hello_as(LINK_VERSION + 1, &wrong, &[])?;
    let mut longer = Game::connect(&listener)?;
    longer.hello_as(LINK_VERSION, &secret, &[7])?;
    turns(&mut link, &mut server, now);
    assert!(stranger.is_closed());
    assert!(longer.is_closed());
    assert!(!is_proven(&link, &server));

    proven(&mut link, &mut server, now)?;
    assert_eq!(server.take(), Vec::new());
    Ok(())
}

/// Connections that say nothing do not keep the game from proving itself, up to a few of
/// them; it is the game's, and they are closed.
#[test]
fn connections_that_say_nothing_do_not_keep_the_game_out() -> io::Result<()> {
    let now = Instant::now();
    let listener = ModListener::open()?;
    let mut link = ModLink::new(listener.clone(), now);
    let mut server = Server::new();
    let mut strangers = Vec::new();
    for _ in 1..PENDING_MOST {
        strangers.push(Game::connect(&listener)?);
    }
    assert!(turn_until(&mut link, &mut server, now, |link, _| {
        link.pending.len() == PENDING_MOST - 1
    }));
    proven(&mut link, &mut server, now)?;
    assert!(link.pending.is_empty());
    for stranger in &mut strangers {
        assert!(stranger.is_closed());
    }
    Ok(())
}

/// The game's list, given in parts, goes to the server whole under the bridge's number, again
/// each second until the server answers it, and the answer to it alone comes back to the game
/// under the game's number.
#[test]
fn the_list_goes_whole_until_answered_and_its_answer_comes_back() -> io::Result<()> {
    let now = Instant::now();
    let mut link = ModLink::new(ModListener::open()?, now);
    let mut server = Server::new();
    let mut game = proven(&mut link, &mut server, now)?;

    let mods: Vec<ModId> = (0..10).map(mod_id).collect();
    let (first, rest) = mods.split_at(8);
    for (at, part) in [(0, first), (8, rest)] {
        game.send(&ModMessage::ModsRun {
            list: 40,
            first: at,
            total: 10,
            mods: part.to_vec(),
        })?;
    }
    assert!(turn_until(&mut link, &mut server, now, |_, server| {
        server.sent.len() == 2
    }));
    let said = vec![
        ModMessage::ModsRun {
            list: 1,
            first: 0,
            total: 10,
            mods: first.to_vec(),
        },
        ModMessage::ModsRun {
            list: 1,
            first: 8,
            total: 10,
            mods: rest.to_vec(),
        },
    ];
    assert_eq!(server.take(), said);
    link.turn(&mut server, Vec::new(), now + RUN_AGAIN_AFTER / 2);
    assert_eq!(server.take(), Vec::new());
    link.turn(&mut server, Vec::new(), now + RUN_AGAIN_AFTER);
    assert_eq!(server.take(), said);

    let shares = vec![Some(Share {
        number: 4,
        round: 1,
    })];
    let answers = vec![
        ModMessage::ModsShared {
            list: 9,
            shares: Vec::new(),
        },
        ModMessage::ModsShared {
            list: 1,
            shares: shares.clone(),
        },
    ];
    link.turn(&mut server, answers, now + RUN_AGAIN_AFTER);
    assert_eq!(
        game.message(),
        Some(ModMessage::ModsShared { list: 40, shares })
    );
    link.turn(&mut server, Vec::new(), now + RUN_AGAIN_AFTER * 3);
    assert_eq!(server.take(), Vec::new());
    Ok(())
}

/// The same list given again is not said again: its answer comes back under the game's new
/// number.
#[test]
fn the_same_list_again_has_its_answer_again() -> io::Result<()> {
    let now = Instant::now();
    let (mut link, mut server, mut game) = linked(2, now)?;
    game.send(&list_of(2, 41))?;
    turns(&mut link, &mut server, now);
    let again = ModMessage::ModsShared {
        list: 41,
        shares: shares_of(2),
    };
    assert_eq!(game.message(), Some(again));
    link.turn(&mut server, Vec::new(), now + RUN_AGAIN_AFTER * 2);
    assert_eq!(server.take(), Vec::new());
    Ok(())
}

/// A lane's items go once, in order and each once however often the game gives it, again from
/// the oldest not taken once that has waited too long, and are let go once the server took
/// them.
#[test]
fn a_lanes_items_go_again_until_taken() -> io::Result<()> {
    let now = Instant::now();
    let (mut link, mut server, mut game) = linked(1, now)?;
    game.send(&ModMessage::ModOut {
        number: 0,
        round: 1,
        items: vec![(1, writes(1)), (2, writes(2)), (2, writes(9))],
    })?;
    game.send(&ModMessage::ModOut {
        number: 0,
        round: 1,
        items: vec![(1, writes(1))],
    })?;
    assert!(turn_until(&mut link, &mut server, now, |_, server| {
        !server.sent.is_empty()
    }));
    let both = ModMessage::ModOut {
        number: 0,
        round: 1,
        items: vec![(1, writes(1)), (2, writes(2))],
    };
    assert_eq!(server.take(), vec![both.clone()]);
    link.turn(&mut server, Vec::new(), now + OUT_AGAIN_AFTER / 2);
    assert_eq!(server.take(), Vec::new());
    let again = now + OUT_AGAIN_AFTER;
    link.turn(&mut server, Vec::new(), again);
    assert_eq!(server.take(), vec![both]);

    let taken = ModMessage::ModTaken {
        number: 0,
        round: 1,
        out: 1,
        at: 7,
    };
    let at = again + Duration::from_millis(10);
    link.turn(&mut server, vec![taken.clone()], at);
    assert_eq!(game.message(), Some(taken));
    link.turn(&mut server, Vec::new(), at + OUT_AGAIN_AFTER);
    let second = ModMessage::ModOut {
        number: 0,
        round: 1,
        items: vec![(2, writes(2))],
    };
    assert_eq!(server.take(), vec![second]);
    Ok(())
}

/// Over a long round trip, a lane is sent again only after twice that.
#[test]
fn a_lane_waits_twice_the_round_trip_to_go_again() -> io::Result<()> {
    let now = Instant::now();
    let (mut link, mut server, mut game) = linked(1, now)?;
    server.round_trip = Some(Duration::from_millis(400));
    game.send(&ModMessage::ModOut {
        number: 0,
        round: 1,
        items: vec![(1, writes(1))],
    })?;
    assert!(turn_until(&mut link, &mut server, now, |_, server| {
        !server.sent.is_empty()
    }));
    server.take();
    link.turn(&mut server, Vec::new(), now + OUT_AGAIN_AFTER);
    assert_eq!(server.take(), Vec::new());
    link.turn(&mut server, Vec::new(), now + Duration::from_millis(800));
    assert_eq!(server.sent.len(), 1);
    Ok(())
}

/// Items of a share the server did not give are passed over, and a lane with an item left out
/// closes the link, as only a broken game sends one.
#[test]
fn a_lane_is_kept_only_for_a_share_and_whole() -> io::Result<()> {
    let now = Instant::now();
    let (mut link, mut server, mut game) = linked(1, now)?;
    game.send(&ModMessage::ModOut {
        number: 5,
        round: 1,
        items: vec![(1, writes(1))],
    })?;
    game.send(&ModMessage::ModOut {
        number: 0,
        round: 1,
        items: vec![(1, writes(1)), (3, writes(3))],
    })?;
    assert!(turn_until(&mut link, &mut server, now, |link, _| {
        link.game.is_none()
    }));
    assert!(game.is_closed());
    assert!(
        !server
            .sent
            .iter()
            .any(|message| matches!(message, ModMessage::ModOut { number: 5, .. }))
    );
    assert!(server.sent.contains(&no_list(2)));
    Ok(())
}

/// A game that keeps more of a lane than the link holds is let go, and the server told it runs
/// no mod.
#[test]
fn a_game_past_its_lanes_room_is_let_go_and_its_mods_left() -> io::Result<()> {
    let now = Instant::now();
    let (mut link, mut server, mut game) = linked(1, now)?;
    let items = LANE_BYTES_HELD / 1000 + 1;
    for id in 1..=u32::try_from(items).map_err(io::Error::other)? {
        game.send(&ModMessage::ModOut {
            number: 0,
            round: 1,
            items: vec![(id, large())],
        })?;
    }
    assert!(turn_until(&mut link, &mut server, now, |_, server| {
        server.sent.contains(&no_list(2))
    }));
    assert!(link.game.is_none());
    assert!(game.is_closed());
    Ok(())
}

/// How far the game applied each mod goes to the server as its newest, at most ten times a
/// second, before any lane, and a report the pace held back goes as soon as it allows.
#[test]
fn how_far_the_game_applied_goes_first_and_ten_times_a_second() -> io::Result<()> {
    let now = Instant::now();
    let (mut link, mut server, mut game) = linked(2, now)?;
    link.applied_sent = Some(now);
    for (number, applied) in [(0, 5), (0, 9), (1, 2)] {
        game.send(&ModMessage::ModApplied {
            number,
            round: 1,
            applied,
        })?;
    }
    assert!(turn_until(&mut link, &mut server, now, |link, _| {
        link.applied.get(&(0, 1)) == Some(&9) && link.applied.contains_key(&(1, 1))
    }));
    assert_eq!(server.take(), Vec::new());
    let due = now + APPLIED_EVERY;
    link.turn(&mut server, Vec::new(), due);
    let applied = |number, applied| ModMessage::ModApplied {
        number,
        round: 1,
        applied,
    };
    assert_eq!(server.take(), vec![applied(0, 9), applied(1, 2)]);

    // With no message allowed, a report and a lane wait; the first allowed is the report's.
    let later = due + APPLIED_EVERY;
    link.pace = Pace {
        allowed: 0,
        at: later,
    };
    game.send(&ModMessage::ModOut {
        number: 0,
        round: 1,
        items: vec![(1, large()), (2, large())],
    })?;
    game.send(&applied(1, 4))?;
    assert!(turn_until(&mut link, &mut server, later, |link, _| {
        link.applied.contains_key(&(1, 1)) && link.lanes.contains_key(&(0, 1))
    }));
    assert_eq!(server.take(), Vec::new());
    link.turn(&mut server, Vec::new(), later + MESSAGE_EVERY);
    assert_eq!(server.take(), vec![applied(1, 4)]);
    Ok(())
}

/// When the pace allows fewer messages than the lanes have, each lane has its turn.
#[test]
fn each_lane_has_its_turn() -> io::Result<()> {
    let now = Instant::now();
    let (mut link, mut server, mut game) = linked(2, now)?;
    link.pace = Pace {
        allowed: 0,
        at: now,
    };
    for number in [0, 1] {
        game.send(&ModMessage::ModOut {
            number,
            round: 1,
            items: vec![(1, large()), (2, large())],
        })?;
    }
    assert!(turn_until(&mut link, &mut server, now, |link, _| {
        link.lanes.len() == 2
    }));
    link.pace = Pace {
        allowed: 2,
        at: now,
    };
    link.turn(&mut server, Vec::new(), now);
    let numbers: Vec<u8> = server
        .take()
        .iter()
        .filter_map(|message| match message {
            ModMessage::ModOut { number, .. } => Some(*number),
            _ => None,
        })
        .collect();
    assert_eq!(numbers.len(), 2);
    assert!(numbers.contains(&0) && numbers.contains(&1), "{numbers:?}");
    Ok(())
}

/// A message sent once goes ahead of a lane kept full, waiting for the pace, and past
/// `CASTS_HELD` waiting the oldest is lost.
#[test]
fn a_message_sent_once_goes_before_the_lanes() -> io::Result<()> {
    let now = Instant::now();
    let (mut link, mut server, mut game) = linked(1, now)?;
    link.pace = Pace {
        allowed: 0,
        at: now,
    };
    game.send(&ModMessage::ModOut {
        number: 0,
        round: 1,
        items: vec![(1, large()), (2, large())],
    })?;
    let cast = |n: u8| ModMessage::ModCast {
        number: 0,
        peer: None,
        payload: vec![n],
    };
    for n in 0..=u8::try_from(CASTS_HELD).unwrap_or(u8::MAX) {
        game.send(&cast(n))?;
    }
    assert!(turn_until(&mut link, &mut server, now, |link, _| {
        link.casts.len() == CASTS_HELD && !link.lanes.is_empty()
    }));
    assert!(
        server.take().is_empty(),
        "nothing while the pace allows none"
    );
    link.pace = Pace {
        allowed: 2,
        at: now,
    };
    link.turn(&mut server, Vec::new(), now);
    assert_eq!(
        server.take(),
        [cast(1), cast(2)],
        "the oldest lost, the next first"
    );
    Ok(())
}

/// The game's newest Mario goes, ten times a second at most, and the others' come back.
#[test]
fn the_newest_mario_goes_at_its_rate_and_the_others_come_back() -> io::Result<()> {
    let now = Instant::now();
    let (mut link, mut server, mut game) = linked(1, now)?;
    let mario = |marker: u8| ModMessage::MarioOut([marker; MARIO_BYTES]);
    link.pace = Pace {
        allowed: 0,
        at: now,
    };
    game.send(&mario(1))?;
    game.send(&mario(2))?;
    assert!(turn_until(&mut link, &mut server, now, |link, _| {
        link.mario == Some([2; MARIO_BYTES])
    }));
    link.pace = Pace {
        allowed: MESSAGES_AT_ONCE,
        at: now,
    };
    link.turn(&mut server, Vec::new(), now);
    assert_eq!(server.take(), [mario(2)], "the newest alone");
    game.send(&mario(3))?;
    turns(&mut link, &mut server, now);
    assert_eq!(server.take(), [], "not again so soon");
    turns(&mut link, &mut server, now + MARIO_EVERY);
    assert_eq!(server.take(), [mario(3)]);
    let marios = ModMessage::Marios(vec![(player(2), [9; MARIO_BYTES])]);
    link.turn(&mut server, vec![marios.clone()], now + MARIO_EVERY);
    assert_eq!(game.message(), Some(marios));
    // Out of every mod, it is the server's to drop; the link keeps it back.
    let (mut link, mut server, mut game) = linked(0, now)?;
    game.send(&mario(4))?;
    turns(&mut link, &mut server, now);
    assert!(
        !server
            .take()
            .iter()
            .any(|message| matches!(message, ModMessage::MarioOut(_)))
    );
    Ok(())
}

/// The pace allows a few messages at once, then one each `MESSAGE_EVERY`.
#[test]
fn the_pace_allows_a_few_at_once_then_one_at_a_time() {
    let now = Instant::now();
    let mut pace = Pace {
        allowed: MESSAGES_AT_ONCE,
        at: now,
    };
    for _ in 0..MESSAGES_AT_ONCE {
        assert!(pace.take(now));
    }
    assert!(!pace.take(now));
    let next = now + MESSAGE_EVERY;
    assert!(pace.take(next));
    assert!(!pace.take(next));
    let rested = next + Duration::from_secs(10);
    let allowed = (0..20).filter(|_| pace.take(rested)).count();
    assert_eq!(allowed, usize::try_from(MESSAGES_AT_ONCE).unwrap_or(0));
}

/// A game that leaves has its mods left; the list of a game that comes after waits until the
/// server has answered that, so that it begins in new rounds.
#[test]
fn a_game_that_leaves_has_its_mods_left_before_the_next_is_said() -> io::Result<()> {
    let now = Instant::now();
    let (mut link, mut server, game) = linked(1, now)?;
    drop(game);
    assert!(turn_until(&mut link, &mut server, now, |_, server| {
        server.sent.contains(&no_list(2))
    }));
    assert!(link.game.is_none());
    server.take();

    let mut next = proven(&mut link, &mut server, now)?;
    next.send(&list_of(1, 50))?;
    assert!(turn_until(&mut link, &mut server, now, |link, _| {
        link.next_list.is_some()
    }));
    link.turn(&mut server, Vec::new(), now + RUN_AGAIN_AFTER);
    assert_eq!(server.take(), vec![no_list(2)], "the empty list said again");
    let answer = ModMessage::ModsShared {
        list: 2,
        shares: Vec::new(),
    };
    link.turn(&mut server, vec![answer], now + RUN_AGAIN_AFTER);
    assert_eq!(server.take(), vec![list_of(1, 3)]);
    Ok(())
}

/// A bridge that joined again, perhaps as another player, has the game begin anew and its list
/// said again under a new number, and lets go of what the game had not had taken.
#[test]
fn a_bridge_joined_again_has_the_game_begin_anew() -> io::Result<()> {
    let now = Instant::now();
    let (mut link, mut server, mut game) = linked(1, now)?;
    game.send(&ModMessage::ModOut {
        number: 0,
        round: 1,
        items: vec![(1, writes(1))],
    })?;
    assert!(turn_until(&mut link, &mut server, now, |_, server| {
        !server.sent.is_empty()
    }));
    server.take();

    let mut link = link.joined_again();
    server.me = player(5);
    link.turn(&mut server, Vec::new(), now);
    assert_eq!(game.frame(), Some(vec![KIND_SESSION, 5]));
    assert_eq!(server.take(), vec![list_of(1, 2)]);
    link.turn(&mut server, Vec::new(), now + OUT_AGAIN_AFTER * 2);
    assert_eq!(server.take(), Vec::new());
    Ok(())
}

/// The chat is given only to a game that was told its number, and goes to it in whole frames, in
/// order.
#[test]
fn chat_frames_reach_a_game_only_after_its_number_and_in_order() -> io::Result<()> {
    let now = Instant::now();
    let mut link = ModLink::new(ModListener::open()?, now);
    let mut server = Server::new();
    let hi = vec![KIND_CHAT_LINE, 1, 0, 0, 0, 0, b'h', b'i'];
    let view = vec![KIND_CHAT_VIEW, 0, 6, 5, 0, 0];

    link.tell_chat(std::slice::from_ref(&hi));
    assert!(!link.draws_chat(), "no game yet");
    let mut game = proven(&mut link, &mut server, now)?;
    assert!(link.draws_chat());
    assert_eq!(game.frame(), None, "what was given before it is gone");

    // Linked anew, the game is yet to be told its number, and is given nothing before it.
    let mut link = link.joined_again();
    assert!(!link.draws_chat());
    link.tell_chat(std::slice::from_ref(&hi));
    link.turn(&mut server, Vec::new(), now);
    assert_eq!(game.frame(), Some(vec![KIND_SESSION, server.me.get()]));
    assert_eq!(game.frame(), None);

    assert!(link.draws_chat());
    link.tell_chat(&[hi.clone(), view.clone()]);
    assert_eq!(game.frame(), Some(hi));
    assert_eq!(game.frame(), Some(view));
    Ok(())
}

/// A game of `version` that connects to `link` and proves itself, told its number.
fn proven_as(
    version: u8,
    link: &mut ModLink,
    server: &mut Server,
    now: Instant,
) -> io::Result<Game> {
    let mut game = Game::connect(&link.listener.clone())?;
    game.hello_as(version, &link.listener.secret, &[])?;
    assert!(turn_until(link, server, now, is_proven));
    assert_eq!(game.frame(), Some(vec![KIND_SESSION, server.me.get()]));
    Ok(game)
}

/// A game of the released version 3 links as before, is sent no kind it does not know, and is
/// cut off if it says one of the later versions' kinds.
#[test]
fn a_game_of_version_3_is_linked_and_given_none_of_version_4() -> io::Result<()> {
    let now = Instant::now();
    let mut link = ModLink::new(ModListener::open()?, now);
    let mut server = Server::new();
    let mut game = proven_as(OLDEST_LINK_VERSION, &mut link, &mut server, now)?;
    assert!(link.draws_chat());
    assert!(!link.knows_commands());
    link.send_chat_command("score 3");
    assert_eq!(game.frame(), None);

    game.send_frame(&[KIND_CHAT_COMMANDS, 1, b'a', 0])?;
    assert!(turn_until(&mut link, &mut server, now, |link, _| {
        link.game.is_none()
    }));
    assert_eq!(link.commands(), []);
    Ok(())
}

/// A game of version 4 is sent the commands typed for its mods, and its list of them is kept
/// until it is replaced or the game goes.
#[test]
fn a_game_of_version_4_gets_mod_commands_and_gives_its_own() -> io::Result<()> {
    let now = Instant::now();
    let mut link = ModLink::new(ModListener::open()?, now);
    let mut server = Server::new();
    let mut game = proven_as(COMMANDS_VERSION, &mut link, &mut server, now)?;
    assert!(link.knows_commands());
    assert!(!link.knows_menu());
    link.send_chat_command("score 3");
    let mut said = vec![KIND_CHAT_COMMAND];
    said.extend_from_slice(b"score 3");
    assert_eq!(game.frame(), Some(said));

    game.send_frame(&[
        KIND_CHAT_COMMANDS,
        5,
        b's',
        b'c',
        b'o',
        b'r',
        b'e',
        2,
        b'[',
        b']',
    ])?;
    assert!(turn_until(&mut link, &mut server, now, |link, _| {
        !link.commands().is_empty()
    }));
    assert_eq!(link.commands().len(), 1);
    assert_eq!(
        link.commands().first().map(|c| c.about.as_str()),
        Some("[]")
    );
    // Said whole each time: an empty list takes them all back.
    game.send_frame(&[KIND_CHAT_COMMANDS])?;
    assert!(turn_until(&mut link, &mut server, now, |link, _| {
        link.commands().is_empty()
    }));
    // An entry cut short breaks the link.
    game.send_frame(&[KIND_CHAT_COMMANDS, 5, b's'])?;
    assert!(turn_until(&mut link, &mut server, now, |link, _| {
        link.game.is_none()
    }));
    Ok(())
}

/// What the player does in the menu of a game of version 5 is kept in order until it is asked
/// for, and a frame of it in another shape breaks the link.
#[test]
fn the_acts_of_the_games_menu_are_kept_in_order_and_one_misshapen_breaks_the_link() -> io::Result<()>
{
    let now = Instant::now();
    let mut link = ModLink::new(ModListener::open()?, now);
    let mut server = Server::new();
    let mut game = proven_as(MENU_VERSION, &mut link, &mut server, now)?;
    assert!(link.knows_menu());
    game.send_frame(&[KIND_MENU_OPEN, 1])?;
    game.send_frame(&[&[KIND_SAY], "/kick 3".as_bytes()].concat())?;
    game.send_frame(&[KIND_SET, 4, 2])?;
    assert!(turn_until(&mut link, &mut server, now, |link, _| {
        link.menu_acts.len() == 3
    }));
    assert_eq!(
        link.take_from_menu(),
        [
            FromGame::Open(true),
            FromGame::Say("/kick 3".to_owned()),
            FromGame::Set(Change {
                setting: 4,
                value: 2
            }),
        ]
    );
    assert_eq!(link.take_from_menu(), []);
    game.send_frame(&[KIND_SET, 4])?;
    assert!(turn_until(&mut link, &mut server, now, |link, _| {
        link.game.is_none()
    }));
    Ok(())
}

/// A game that proves itself is owed every line kept, once; so is the next, when the first is
/// lost.
#[test]
fn each_game_that_links_is_owed_the_whole_chat_once() -> io::Result<()> {
    let now = Instant::now();
    let mut link = ModLink::new(ModListener::open()?, now);
    let mut server = Server::new();
    assert!(!link.take_chat_owed(), "no game");

    let game = proven(&mut link, &mut server, now)?;
    assert!(link.take_chat_owed());
    assert!(!link.take_chat_owed(), "once");

    drop(game);
    assert!(turn_until(&mut link, &mut server, now, |link, _| {
        link.game.is_none()
    }));
    assert!(!link.take_chat_owed());
    let _next = proven(&mut link, &mut server, now)?;
    assert!(link.take_chat_owed());
    Ok(())
}

/// The game is told where the link is and its secret, which the options' printing never
/// shows.
#[test]
fn the_games_variables_name_the_link_and_nothing_prints_the_secret() -> io::Result<()> {
    let listener = ModListener::open()?;
    let [(address_name, address), (secret_name, secret)] = listener.environment()?;
    assert_eq!(address_name, ADDRESS_VARIABLE);
    assert!(address.starts_with("127.0.0.1:"), "{address}");
    assert_eq!(secret_name, SECRET_VARIABLE);
    assert_eq!(secret.len(), 32);
    assert!(secret.chars().all(|digit| digit.is_ascii_hexdigit()));
    let printed = format!("{listener:?}");
    assert!(!printed.contains(&secret), "{printed}");
    Ok(())
}
