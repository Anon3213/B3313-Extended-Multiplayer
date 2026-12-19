//! A server's sessions on a socket: every datagram through the gate to the session of its
//! player's game, a tick's packets out thirty times a second, and the commands of the server's
//! owner and of the chat carried out between.

use crate::gate::Gate;
use crate::limits::holder_of;
use crate::offered;
use crate::sessions::Sessions;
use crate::{Command, Config, Event, Order, Report, TICK_INTERVAL};
use b3313_protocol::{MAX_DATAGRAM_SIZE, Packet, PlayerId, RemoveReason, is_oversized_datagram};
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

/// How often `serve` checks its socket between ticks while anyone is playing. Not a socket
/// timeout: on Windows those round up to the 15.6 ms system timer, which made ticks late by up
/// to that much.
const POLL_STEP: Duration = Duration::from_millis(1);
/// How often it checks while nobody is playing, when there is no one for a late answer to
/// keep waiting but a stranger joining, whom this costs a twentieth of a second at most over
/// the handshake's two exchanges. Waking a thousand times a second for nobody took 1.4% of a
/// processor core, more than sixteen players add to it.
const IDLE_POLL_STEP: Duration = Duration::from_millis(20);
/// Datagrams taken in one turn of the serve loop before it looks whether a tick is due.
/// Sixteen bridges send far fewer in a turn; only a flood reaches it.
const MOST_RECEIVED_PER_TURN: usize = 256;

/// Sets a `serve` stop flag when dropped. Code that runs `serve` on another thread holds one, so
/// that if it panics, the server stops instead of keeping the thread, and the panic, waiting.
#[derive(Debug)]
pub struct StopOnDrop<'a>(pub &'a AtomicBool);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Runs a server's sessions on `socket` until `stop` is set, reporting what happens to `log`.
///
/// # Errors
/// Fails if the socket stops working. A single failed send does not stop the server.
pub fn serve(
    socket: &UdpSocket,
    config: Config,
    stop: &AtomicBool,
    log: impl FnMut(Report),
) -> io::Result<()> {
    let (_, no_commands) = mpsc::channel();
    serve_with_console(socket, config, stop, &no_commands, log).map(|_| ())
}

/// Tells the bridge at `address` that its player is out of the session, and why. The notice is
/// sent a few times, since UDP may lose one; a bridge that misses them all times out instead.
fn notify_removed(socket: &UdpSocket, gate: &mut Gate, address: SocketAddr, reason: RemoveReason) {
    /// How many times the notice goes. It cannot be sent until acknowledged, as the player's
    /// channel is forgotten with them.
    const NOTICES: u8 = 3;
    for _ in 0..NOTICES {
        if let Some(notice) = gate.seal(address, &Packet::Removed(reason)) {
            let _ = socket.send_to(&notice, address);
        }
    }
}

/// The socket, the sessions and the gate a command is carried out on.
struct Server<'a> {
    socket: &'a UdpSocket,
    sessions: Sessions,
    gate: Gate,
    started: Instant,
}

/// Why `serve_with_console` stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// Its stop flag was set; the players were told the session has ended.
    Asked,
    /// The server was ended: by its owner with `end`, or by the host in the chat of the one
    /// session that had players.
    Ended,
    /// `Command::Restart`: the players were told to join again, and whoever sent it starts the
    /// server again.
    Restarting,
}

/// Who gave a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asker {
    /// The server's owner, at its console or in the panel.
    Owner,
    /// A host or a moderator, in the chat of their session.
    Chat,
}

fn failed(why: String) -> Report {
    Report::of_server(Event::CommandFailed(why))
}

fn no_player(player: PlayerId) -> Report {
    failed(format!("There is no player {}.", player.get()))
}

/// What a command for the session of `game` is answered while that game has none.
fn nobody_plays(game: u8) -> Report {
    failed(format!(
        "Nobody is playing {}.",
        b3313_protocol::game::describe(game)
    ))
}

impl Server<'_> {
    /// Removes a player of `game`'s session and tells their bridge why.
    fn remove_player(&mut self, game: u8, player: PlayerId, reason: RemoveReason) -> bool {
        let session = self.sessions.session_mut(game);
        let Some(address) = session.and_then(|session| session.kick(player, reason)) else {
            return false;
        };
        notify_removed(self.socket, &mut self.gate, address, reason);
        self.gate.forget(address);
        true
    }

    /// Bans `ip`, and removes everyone playing from it in any session, each told why: a ban
    /// is of an address, or for IPv6 of its network (`holder_of`), and the gate hears nobody
    /// from it afterwards, whoever was meant. Nor is anything kept for players lost from it,
    /// who could otherwise come back to their name and role from another.
    fn ban_address(&mut self, ip: IpAddr) {
        let ip = ip.to_canonical();
        let holder = holder_of(ip);
        for (game, player, address) in self.sessions.players() {
            if holder_of(address.ip()) == holder {
                self.remove_player(game, player, RemoveReason::Banned);
            }
        }
        self.sessions.give_up_seats_at(ip);
        self.gate.ban(ip);
    }

    /// Tells those at `addresses` that their session has ended, and forgets their channels.
    fn tell_ended(&mut self, addresses: Vec<SocketAddr>) {
        for address in addresses {
            notify_removed(self.socket, &mut self.gate, address, RemoveReason::Ended);
            self.gate.forget(address);
        }
    }

    /// Carries out a command that names a player, in the session it is for.
    fn obey_of_player(&mut self, game: Option<u8>, command: &Command) -> Option<Report> {
        let game = match self.sessions.session_for(game, command) {
            Ok(game) => game,
            Err(why) => return Some(failed(why)),
        };
        match *command {
            // The session reports a kick, a change of role and a new host itself.
            Command::Kick(player) => {
                let removed = self.remove_player(game, player, RemoveReason::Kicked);
                (!removed).then(|| no_player(player))
            }
            Command::Ban(player) => {
                let playing = self.sessions.players();
                let found = playing
                    .iter()
                    .find(|&&(in_game, other, _)| in_game == game && other == player);
                let Some(&(_, _, address)) = found else {
                    return Some(no_player(player));
                };
                self.ban_address(address.ip());
                Some(Report::of_game(game, Event::Banned(player, address.ip())))
            }
            Command::Mod(player) | Command::Unmod(player) | Command::Host(player) => {
                let session = self.sessions.session_mut(game)?;
                let outcome = match command {
                    Command::Mod(_) => session.set_moderator(player, true),
                    Command::Unmod(_) => session.set_moderator(player, false),
                    _ => session.make_host(player),
                };
                outcome.err().map(failed)
            }
            _ => None,
        }
    }

    /// Starts or ends a game in the session it is for, as the server's owner asked. The
    /// session says what came of it in its chat and reports it; only a refusal is said here.
    fn obey_game(&mut self, game: Option<u8>, command: &Command) -> Option<Report> {
        let game = match self.sessions.session_for(game, command) {
            Ok(game) => game,
            Err(why) => return Some(failed(why)),
        };
        let session = self.sessions.session_mut(game)?;
        let now = Instant::now();
        let outcome = match command {
            Command::Hide(start) => session.start_hide_and_seek(start, None, now),
            Command::Race(start) => session.start_race(start, None, now),
            Command::Hunt(start) => session.start_hunt(start, None, now),
            Command::WhereAmI(start) => session.start_where_am_i(start, None, now),
            Command::Tag(start) => session.start_tag(start, None, now),
            _ => session.end_game(None, now),
        };
        outcome.err().map(failed)
    }

    /// Says what the timer of the session it is for reads, or changes it, as the server's
    /// owner asked. The session says a change in its chat and reports it; what it reads, and a
    /// refusal, are said here.
    fn obey_timer(
        &mut self,
        game: Option<u8>,
        command: &Command,
        order: crate::timer::Order,
    ) -> Option<Report> {
        let game = match self.sessions.session_for(game, command) {
            Ok(game) => game,
            Err(why) => return Some(failed(why)),
        };
        let session = self.sessions.session_mut(game)?;
        match session.order_timer(order, None, Instant::now()) {
            Ok(lines) if lines.is_empty() => None,
            Ok(lines) => Some(Report::of_game(game, Event::Timer(lines.join(" ")))),
            Err(why) => Some(failed(why)),
        }
    }

    /// Says how the game plays in the session it is for, as the server's owner asked.
    fn obey_settings(&mut self, game: Option<u8>, command: &Command) -> Option<Report> {
        let game = match self.sessions.session_for(game, command) {
            Ok(game) => game,
            Err(why) => return Some(failed(why)),
        };
        let session = self.sessions.session_mut(game)?;
        let lines = crate::game_settings::listing(session.game_settings());
        Some(Report::of_game(game, Event::Settings(lines.join(". "))))
    }

    /// Ends the session of `game` for its players, the server going on.
    fn end_session(&mut self, game: u8) -> Option<Report> {
        if self.sessions.session_mut(game).is_none() {
            return Some(nobody_plays(game));
        }
        let ended = self.sessions.end(game, Instant::now());
        self.tell_ended(ended);
        None
    }

    /// Carries out one command, and says what the session did not report itself and whether
    /// the server is to stop for it.
    fn obey(&mut self, order: Order, asker: Asker) -> (Vec<Report>, Option<Stopped>) {
        let Order { game, command } = order;
        let of_game = |report: &Report| game.is_none_or(|game| report.game == Some(game));
        let one = |report: Option<Report>| (report.into_iter().collect(), None);
        match command {
            Command::List => {
                let listed = self.sessions.listing(Instant::now());
                let mut listed: Vec<Report> = listed.into_iter().filter(of_game).collect();
                if listed.is_empty() {
                    listed.push(Report {
                        game,
                        event: Event::Players(Vec::new()),
                    });
                }
                (listed, None)
            }
            Command::Status => {
                let banned = self.gate.bans().len();
                let status = self.sessions.status(self.started.elapsed(), banned);
                let wanted: Vec<Report> = status.into_iter().filter(of_game).collect();
                if wanted.is_empty() {
                    return one(game.map(nobody_plays));
                }
                (wanted, None)
            }
            Command::Bans => one(Some(Report::of_server(Event::Bans(self.gate.bans())))),
            Command::Kick(_)
            | Command::Ban(_)
            | Command::Mod(_)
            | Command::Unmod(_)
            | Command::Host(_) => one(self.obey_of_player(game, &command)),
            Command::BanAddress(ip) => {
                self.ban_address(ip);
                one(Some(Report::of_server(Event::AddressBanned(ip))))
            }
            Command::Unban(ip) => one(Some(if self.gate.unban(ip) {
                Report::of_server(Event::Unbanned(ip))
            } else {
                failed(format!("{ip} is not banned."))
            })),
            // Each session reports what the server's owner says in it itself.
            Command::Say(text) => {
                if self.sessions.games_with_players().is_empty() {
                    return one(Some(failed("Nobody is playing to hear that.".to_owned())));
                }
                self.sessions.say_as_server(game, &text);
                (Vec::new(), None)
            }
            Command::Reset => {
                let ended = self.sessions.reset(game);
                self.tell_ended(ended);
                (Vec::new(), None)
            }
            // The sessions report it, or that there was nothing, themselves.
            Command::ResetStars => {
                self.sessions.reset_stars(game);
                (Vec::new(), None)
            }
            // The sessions report it, or why not, themselves.
            Command::Allow(rule) | Command::Forbid(rule) => {
                let allowed = matches!(command, Command::Allow(_));
                self.sessions.set_rule(game, rule, allowed);
                (Vec::new(), None)
            }
            // The sessions report it, or why not, themselves.
            Command::Setting(setting, value) => {
                self.sessions.set_game_setting(game, setting, &value);
                (Vec::new(), None)
            }
            Command::Settings => one(self.obey_settings(game, &command)),
            Command::Hide(_)
            | Command::Race(_)
            | Command::Hunt(_)
            | Command::WhereAmI(_)
            | Command::Tag(_)
            | Command::EndGame => one(self.obey_game(game, &command)),
            Command::Timer(order) => one(self.obey_timer(game, &command, order)),
            Command::End => self.obey_end(game, asker),
            // Whoever starts the server again says so, and where players reach the server is
            // known only to the program that runs it.
            Command::Restart => (Vec::new(), Some(Stopped::Restarting)),
            Command::Invite => (Vec::new(), None),
        }
    }

    /// Carries out `end`. The server's owner ends the whole server with no game named, and
    /// one session with one. A host ends their own session from the chat, and the server
    /// with it only if nobody else is left playing: on a server of one session, which is all
    /// a server once was, that is as it always went.
    fn obey_end(&mut self, game: Option<u8>, asker: Asker) -> (Vec<Report>, Option<Stopped>) {
        let Some(game) = game else {
            // `serve_with_console`, which stops for it, tells the players.
            return (vec![Report::of_server(Event::Ended)], Some(Stopped::Ended));
        };
        let others_play = self
            .sessions
            .games_with_players()
            .iter()
            .any(|playing| *playing != game);
        if asker == Asker::Chat && !others_play {
            return (
                vec![Report::of_game(game, Event::Ended)],
                Some(Stopped::Ended),
            );
        }
        (self.end_session(game).into_iter().collect(), None)
    }
}

/// Takes the datagrams waiting on `socket`, `most` at most, through the gate, and sends the
/// answers. Says whether it took all there were.
///
/// # Errors
/// Fails if the socket stops working.
fn receive_waiting(
    socket: &UdpSocket,
    gate: &mut Gate,
    sessions: &mut Sessions,
    most: usize,
) -> io::Result<bool> {
    let mut buffer = [0; MAX_DATAGRAM_SIZE + 1];
    for _ in 0..most {
        let (length, from) = match socket.recv_from(&mut buffer) {
            Ok(received) => received,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(true),
            // Windows reports an earlier send to a closed port as a failed receive.
            Err(error) if error.kind() == io::ErrorKind::ConnectionReset => continue,
            // Anyone can send one; it is no reason to stop.
            Err(error) if is_oversized_datagram(&error) => continue,
            Err(error) => return Err(error),
        };
        let data = buffer.get(..length).unwrap_or_default();
        for reply in gate.receive(sessions, from, data, Instant::now()) {
            // UDP gives no delivery promise anyway; the client resends Hello.
            send_counted(socket, sessions, from, &reply);
        }
    }
    Ok(false)
}

/// Sends `datagram` to `to` and counts it as sent to that player if it went. A failed send is
/// not an error: UDP promises no delivery, and every message that matters is sent again.
fn send_counted(socket: &UdpSocket, sessions: &mut Sessions, to: SocketAddr, datagram: &[u8]) {
    if let Ok(sent) = socket.send_to(datagram, to) {
        sessions.record_sent(to, sent);
    }
}

/// A tick's messages gathered for each receiver, in the order the receivers first appear and
/// each one's in the order sent, so that each goes out bundled in as few datagrams as hold them.
fn by_receiver(outgoing: Vec<(SocketAddr, Packet)>) -> Vec<(SocketAddr, Vec<Packet>)> {
    let mut gathered: Vec<(SocketAddr, Vec<Packet>)> = Vec::new();
    let mut place: HashMap<SocketAddr, usize> = HashMap::new();
    for (address, packet) in outgoing {
        let at = *place.entry(address).or_insert_with(|| {
            gathered.push((address, Vec::new()));
            gathered.len() - 1
        });
        if let Some((_, messages)) = gathered.get_mut(at) {
            messages.push(packet);
        }
    }
    gathered
}

/// How long the serve loop sleeps before its next turn, `until_tick` being the time left
/// before the next tick. None while datagrams were left waiting: a flood the turn stopped short
/// of would otherwise fill the system's buffer, which then drops players' packets with the
/// flood's long before the processor is busy.
fn pause(drained: bool, has_players: bool, until_tick: Duration) -> Duration {
    if !drained {
        return Duration::ZERO;
    }
    let longest = if has_players {
        POLL_STEP
    } else {
        IDLE_POLL_STEP
    };
    until_tick.min(longest)
}

/// Runs a server's sessions as `serve` does, also carrying out the console's commands as they
/// arrive. It runs until `stop` is set or the server is ended, from the console or the chat,
/// or the console asks it to restart, and says which. Every player's bridge is told, so none
/// waits out the silence to learn it: that the session has ended, or to join again.
///
/// # Errors
/// Fails if the socket stops working. A single failed send does not stop the server.
pub fn serve_with_console(
    socket: &UdpSocket,
    config: Config,
    stop: &AtomicBool,
    commands: &Receiver<Order>,
    mut log: impl FnMut(Report),
) -> io::Result<Stopped> {
    let started = Instant::now();
    let mut gate = Gate::new(&config, started).map_err(io::Error::other)?;
    if let Some(folder) = &config.mods_folder {
        match offered::read(folder) {
            Ok(offered) => {
                let news = Box::new(offered.news());
                log(Report::of_server(Event::ModsOffered(news)));
                gate.offer(offered);
            }
            Err(error) => log(Report::of_server(Event::CommandFailed(format!(
                "No mod is offered to players: the mods folder cannot be read ({error})"
            )))),
        }
    }
    let mut server = Server {
        socket,
        sessions: Sessions::new(config),
        gate,
        started,
    };
    socket.set_nonblocking(true)?;
    let mut next_tick = Instant::now() + TICK_INTERVAL;
    // Why the server stops, once a command or the chat says so.
    let mut stopped = None;
    while stopped.is_none() && !stop.load(Ordering::Relaxed) {
        // So many at most: a flood must not put the ticks off. The turn's first look is never
        // skipped, or what came in just before a tick would wait for the tick after.
        let Server { sessions, gate, .. } = &mut server;
        let drained = receive_waiting(socket, gate, sessions, MOST_RECEIVED_PER_TURN)?;
        let now = Instant::now();
        if now >= next_tick {
            let rate_limited = gate.take_rate_limited();
            for (address, messages) in by_receiver(sessions.tick(now)) {
                for sealed in gate.seal_all(address, &messages) {
                    send_counted(socket, sessions, address, &sealed);
                }
            }
            gate.forget_departed(sessions, now);
            let late = now.saturating_duration_since(next_tick);
            sessions.record_tick(rate_limited, late, now.elapsed());
            // From the schedule, not from now, so small delays do not add up over time. After a
            // long stall, such as the PC sleeping, it starts afresh instead of sending a burst.
            next_tick += TICK_INTERVAL;
            if next_tick <= now {
                next_tick = now + TICK_INTERVAL;
            }
        }
        // The console's commands, then what a host or a moderator asked for in the chat.
        let owners = commands.try_iter().map(|order| (order, Asker::Owner));
        let chats = server.sessions.take_orders().into_iter();
        let orders: Vec<(Order, Asker)> = owners
            .chain(chats.map(|order| (order, Asker::Chat)))
            .collect();
        for (order, asker) in orders {
            let (outcome, stopping) = server.obey(order, asker);
            stopped = stopped.or(stopping);
            // What the command did to a session, such as removing a banned player, comes
            // before the command's own report, as it happened.
            server
                .sessions
                .take_reports()
                .into_iter()
                .for_each(&mut log);
            outcome.into_iter().for_each(&mut log);
        }
        server
            .sessions
            .take_reports()
            .into_iter()
            .for_each(&mut log);
        let until_tick = next_tick.saturating_duration_since(Instant::now());
        thread::sleep(pause(drained, server.sessions.has_players(), until_tick));
    }
    let stopped = stopped.unwrap_or(Stopped::Asked);
    // What the players' bridges are told as the server stops: that the session is over, unless
    // the server is to be started again, when they are to come back.
    let parting = match stopped {
        Stopped::Restarting => RemoveReason::Restarting,
        Stopped::Asked | Stopped::Ended => RemoveReason::Ended,
    };
    for (_, _, address) in server.sessions.players() {
        notify_removed(socket, &mut server.gate, address, parting);
    }
    // A save that could not be written is said as the server goes.
    server.sessions.save_all(Instant::now());
    server
        .sessions
        .take_reports()
        .into_iter()
        .for_each(&mut log);
    Ok(stopped)
}

#[cfg(test)]
mod tests {
    use super::{Asker, IDLE_POLL_STEP, POLL_STEP, Server, Stopped, pause, receive_waiting};
    use crate::gate::{Door as _, Gate};
    use crate::sessions::Sessions;
    use crate::{Command, Config, Event, Order, Report};
    use b3313_protocol::secure::{SecureError, Token};
    use b3313_protocol::{Name, Packet, PlayerId, Role};
    use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
    use std::time::{Duration, Instant};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_turn_says_whether_it_left_datagrams_waiting() -> Result<(), Box<dyn std::error::Error>> {
        let server = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let sender = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let mut gate = Gate::new(&Config::default(), Instant::now())?;
        let mut session = Sessions::new(Config::default());
        for _ in 0..5 {
            sender.send_to(b"noise", server.local_addr()?)?;
        }
        // Each waited for as it comes, so the turn surely finds more than it may take.
        server.set_read_timeout(Some(Duration::from_secs(5)))?;
        let drained = receive_waiting(&server, &mut gate, &mut session, 3)?;
        assert!(!drained, "two were left");

        server.set_nonblocking(true)?;
        let drained = receive_waiting(&server, &mut gate, &mut session, 10)?;
        assert!(drained, "all were taken");
        Ok(())
    }

    /// A server with a player of each of `games`, the first at port 1, and so on.
    fn server_with<'a>(socket: &'a UdpSocket, games: &[u8]) -> Result<Server<'a>, SecureError> {
        let started = Instant::now();
        let mut sessions = Sessions::new(Config::default());
        for (port, game) in (1..).zip(games) {
            let hello = Packet::Hello {
                cookie: 0,
                game: *game,
                handshake: Vec::new(),
            };
            sessions.receive(player_at(port), hello, started);
        }
        sessions.take_reports();
        Ok(Server {
            socket,
            sessions,
            gate: Gate::new(&Config::default(), started)?,
            started,
        })
    }

    fn player_at(port: u16) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, port))
    }

    /// The number of the first to join a session.
    fn first_player() -> PlayerId {
        PlayerId::new(0).unwrap_or_else(|| unreachable!("0 is a player's number"))
    }

    /// Whether a command was refused, with words that hold `said`.
    fn refused(reports: &[Report], said: &str) -> bool {
        matches!(
            reports,
            [Report { game: None, event: Event::CommandFailed(why) }] if why.contains(said)
        )
    }

    #[test]
    fn a_host_ends_their_own_session_and_the_server_only_if_nobody_else_plays() -> TestResult {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        // As a server of one session always went: the host's `/end` stops it.
        let mut alone = server_with(&socket, &[2])?;
        let (said, stopping) = alone.obey(Order::of_game(2, Command::End), Asker::Chat);
        assert_eq!(stopping, Some(Stopped::Ended));
        assert_eq!(said, [Report::of_game(2, Event::Ended)]);

        // With another session playing, only the host's own ends.
        let mut shared = server_with(&socket, &[1, 2])?;
        let (_, stopping) = shared.obey(Order::of_game(2, Command::End), Asker::Chat);
        assert_eq!(stopping, None);
        assert_eq!(shared.sessions.games_with_players(), [1]);
        let reports = shared.sessions.take_reports();
        assert_eq!(reports, [Report::of_game(2, Event::Ended)]);
        Ok(())
    }

    #[test]
    fn the_owner_ends_the_server_or_the_one_session_named() -> TestResult {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let mut server = server_with(&socket, &[1])?;
        // One session named ends alone, though nobody else is playing.
        let (_, stopping) = server.obey(Order::of_game(1, Command::End), Asker::Owner);
        assert_eq!(stopping, None);
        assert!(!server.sessions.has_players());
        let (said, _) = server.obey(Order::of_game(1, Command::End), Asker::Owner);
        assert!(refused(&said, "Nobody is playing"), "{said:?}");

        let (said, stopping) = server.obey(Command::End.into(), Asker::Owner);
        assert_eq!(stopping, Some(Stopped::Ended));
        assert_eq!(said, [Report::of_server(Event::Ended)]);
        let (_, stopping) = server.obey(Command::Restart.into(), Asker::Owner);
        assert_eq!(stopping, Some(Stopped::Restarting));
        Ok(())
    }

    #[test]
    fn a_player_is_removed_from_the_session_named_or_the_only_one_playing() -> TestResult {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let kick = || Command::Kick(first_player());
        let mut server = server_with(&socket, &[1, 2])?;
        // Each session has a player 0: which is meant must be said.
        let (said, _) = server.obey(kick().into(), Asker::Owner);
        assert!(refused(&said, "a2ae kick 0"), "{said:?}");
        assert_eq!(server.sessions.games_with_players(), [1, 2]);

        server.obey(Order::of_game(2, kick()), Asker::Owner);
        assert_eq!(server.sessions.games_with_players(), [1]);
        let reports = server.sessions.take_reports();
        assert_eq!(reports, [Report::of_game(2, Event::Kicked(first_player()))]);

        // With one session playing, no game need be named, as on a server of one session.
        server.obey(kick().into(), Asker::Owner);
        assert!(!server.sessions.has_players());
        let (said, _) = server.obey(kick().into(), Asker::Owner);
        assert!(refused(&said, "Nobody is playing"), "{said:?}");
        Ok(())
    }

    #[test]
    fn a_ban_is_the_servers_and_removes_its_address_from_every_session() -> TestResult {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let mut server = server_with(&socket, &[1, 2, 3])?;
        // All three play from this machine's address.
        let ban = Order::of_game(3, Command::Ban(first_player()));
        let (said, _) = server.obey(ban, Asker::Owner);
        let banned = Event::Banned(first_player(), Ipv4Addr::LOCALHOST.into());
        assert_eq!(said, [Report::of_game(3, banned)]);
        assert!(!server.sessions.has_players());
        let (said, _) = server.obey(Command::Bans.into(), Asker::Owner);
        let bans = Event::Bans(vec![Ipv4Addr::LOCALHOST.into()]);
        assert_eq!(said, [Report::of_server(bans)]);
        Ok(())
    }

    /// A server whose session of game 1 has Mario, its host, at 127.0.0.3, and Luigi, a
    /// moderator, at 127.0.0.2; with Luigi's token.
    fn server_with_a_moderator(
        socket: &UdpSocket,
        now: Instant,
    ) -> Result<(Server<'_>, Token), Box<dyn std::error::Error>> {
        let config = Config {
            host_password: "my own".to_owned(),
            ..Config::default()
        };
        let mut server = Server {
            socket,
            sessions: Sessions::new(config.clone()),
            gate: Gate::new(&config, now)?,
            started: now,
        };
        let mut luigis = None;
        for (at, name, host_password) in [(MARIO, "Mario", "my own"), (LUIGI, "Luigi", "")] {
            let hello = Packet::Hello {
                cookie: 0,
                game: 1,
                handshake: Vec::new(),
            };
            if let Some(Packet::Welcome { token, .. }) = server.sessions.receive(at, hello, now) {
                luigis = Some(token);
            }
            let introduce = Packet::Introduce {
                name: Name::new(name),
                outfit: None,
                host_password: host_password.to_owned(),
                returning: None,
            };
            server.sessions.receive(at, introduce, now);
        }
        let luigi = PlayerId::new(1).ok_or("no player 1")?;
        server.obey(Order::of_game(1, Command::Mod(luigi)), Asker::Owner);
        let token = luigis.ok_or("Luigi was not let in")?;
        Ok((server, token))
    }

    const MARIO: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 3)), 1);
    const LUIGI: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2)), 1);
    /// Where a banned player comes back from: an address nobody banned.
    const ELSEWHERE: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 4)), 1);

    /// Has the bridge at `ELSEWHERE` join game 1's session showing `token`, as Luigi's joining
    /// again would, and returns Luigi's role there.
    fn luigi_back_with(server: &mut Server<'_>, token: Token) -> Option<Role> {
        let now = Instant::now();
        let hello = Packet::Hello {
            cookie: 0,
            game: 1,
            handshake: Vec::new(),
        };
        server.sessions.receive(ELSEWHERE, hello, now);
        let introduce = Packet::Introduce {
            name: Name::new("Luigi"),
            outfit: None,
            host_password: String::new(),
            returning: Some(token),
        };
        server.sessions.receive(ELSEWHERE, introduce, now);
        let roster = server.sessions.session_mut(1)?.roster();
        let luigi = roster.iter().find(|entry| entry.name.as_str() == "Luigi");
        luigi.map(|entry| entry.role)
    }

    /// A ban of a player's address keeps nothing for them: not even a moderator, whose
    /// connection dropped before the ban, has the role back by joining from another address
    /// with their token.
    #[test]
    fn a_ban_leaves_nothing_kept_for_whoever_played_from_the_address() -> TestResult {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let now = Instant::now();
        let away = Packet::Bye { returning: true };

        // Unbanned, a moderator away comes back from anywhere with their token.
        let (mut server, token) = server_with_a_moderator(&socket, now)?;
        server.sessions.receive(LUIGI, away.clone(), now);
        assert_eq!(luigi_back_with(&mut server, token), Some(Role::Moderator));

        // Banned while here.
        let (mut server, token) = server_with_a_moderator(&socket, now)?;
        let luigi = PlayerId::new(1).ok_or("no player 1")?;
        server.obey(Order::of_game(1, Command::Ban(luigi)), Asker::Owner);
        assert_eq!(luigi_back_with(&mut server, token), Some(Role::Player));

        // Banned by address while away, their bridge trying to join again.
        let (mut server, token) = server_with_a_moderator(&socket, now)?;
        server.sessions.receive(LUIGI, away, now);
        let ban = Command::BanAddress(LUIGI.ip());
        server.obey(ban.into(), Asker::Owner);
        assert_eq!(luigi_back_with(&mut server, token), Some(Role::Player));
        Ok(())
    }

    #[test]
    fn list_and_status_are_of_every_session_or_the_one_named() -> TestResult {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        let mut server = server_with(&socket, &[])?;
        // A server nobody has joined still answers, as itself.
        let (said, _) = server.obey(Command::Status.into(), Asker::Owner);
        assert!(
            matches!(
                said.as_slice(),
                [Report {
                    game: None,
                    event: Event::Status(_)
                }]
            ),
            "{said:?}"
        );
        let (said, _) = server.obey(Command::List.into(), Asker::Owner);
        assert_eq!(said, [Report::of_server(Event::Players(Vec::new()))]);

        let mut server = server_with(&socket, &[1, 3])?;
        let games = |reports: &[Report]| -> Vec<Option<u8>> {
            reports.iter().map(|report| report.game).collect()
        };
        for command in [Command::Status, Command::List] {
            let (all, _) = server.obey(command.clone().into(), Asker::Owner);
            assert_eq!(games(&all), [Some(1), Some(3)], "{command:?}");
            let (one, _) = server.obey(Order::of_game(3, command.clone()), Asker::Owner);
            assert_eq!(games(&one), [Some(3)], "{command:?}");
        }
        let (said, _) = server.obey(Order::of_game(2, Command::Status), Asker::Owner);
        assert!(refused(&said, "Nobody is playing"), "{said:?}");
        let (said, _) = server.obey(Order::of_game(2, Command::List), Asker::Owner);
        assert_eq!(said, [Report::of_game(2, Event::Players(Vec::new()))]);
        Ok(())
    }

    #[test]
    fn the_loop_sleeps_only_once_nothing_is_left_waiting() {
        let tick = Duration::from_millis(30);
        assert_eq!(pause(false, true, tick), Duration::ZERO);
        assert_eq!(pause(false, false, tick), Duration::ZERO);
        assert_eq!(pause(true, true, tick), POLL_STEP);
        assert_eq!(pause(true, false, tick), IDLE_POLL_STEP);
        // Never past the tick.
        let soon = IDLE_POLL_STEP / 4;
        assert_eq!(pause(true, false, soon), soon);
    }
}
