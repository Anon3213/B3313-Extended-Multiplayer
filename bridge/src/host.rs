//! Runs a session server on a thread of its own, as `b3313-server` does in its process, for the
//! panel and `b3313-bridge host`, which join it as its host.
//!
//! The caller sends it console commands and reads back what it reports; neither side waits on
//! the other.

use b3313_protocol::secure::{PublicKey, SecureError, ServerKey, random_bytes};
use b3313_server::address::listen_error;
use b3313_server::key_file::load_or_create;
use b3313_server::{Command, Config, Order, Report, StopOnDrop, Stopped, serve_with_console};
use std::fmt::Write as _;
use std::net::{SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// How long a server asked to stop for a restart is given to say so to its players.
const RESTART_WAIT: Duration = Duration::from_secs(1);

/// What the server's thread reports.
#[derive(Debug)]
pub enum Notice {
    /// Something one of the server's sessions did, or the server itself.
    Report(Report),
    /// The server stopped by itself, because its socket failed.
    Failed(String),
    /// The server stopped because it was ended, by its owner's command or by the host in the
    /// chat of the one session that had players: its players have been told.
    Ended,
}

/// Where a server hosted here keeps each game's shared progress, if its settings say to keep
/// it: beside its key, in the folder of the key file its settings name, or else in `folder`,
/// the panel's own. None where there is neither, and nothing is then kept.
#[must_use]
pub fn progress_folder(config: &Config, folder: Option<&Path>) -> Option<PathBuf> {
    let beside_key = config.key_file.as_deref().and_then(Path::parent);
    beside_key.or(folder).map(Path::to_owned)
}

/// The key a server hosted here is known by: kept in the file its settings name, or else in
/// `folder`, the panel's own (`files::folder`), and made there the first time. None where there
/// is no such folder: the server then has a key for one run, and its invites stop working when
/// it stops.
///
/// # Errors
/// Fails, with a message for the user, if the file cannot be read or made, or is not a key.
pub fn server_key(config: &Config, folder: Option<&Path>) -> Result<Option<ServerKey>, String> {
    let ours = folder.map(|folder| folder.join(b3313_server::key_file::DEFAULT_NAME));
    let Some(path) = config.key_file.clone().or(ours) else {
        return Ok(None);
    };
    // The panel's folder is made when its preferences are first saved, which may be later;
    // this makes it if it is not there yet.
    load_or_create(&path).map(Some)
}

/// Empties the kept progress of a server that is not running: removes each game's save, and
/// the record of its stars kept beside it, from where `progress_folder` has them, and says of
/// how many games there were either. A running server is asked with `Command::Reset` instead,
/// which also ends the sessions that hold the progress, and empties the same files.
///
/// # Errors
/// Fails, with a message for the user, if a file is there and cannot be removed.
pub fn empty_kept_progress(config: &Config, folder: Option<&Path>) -> Result<usize, String> {
    let Some(folder) = progress_folder(config, folder) else {
        return Ok(0);
    };
    let mut emptied = 0;
    for game in b3313_protocol::game::GAMES {
        let mut had_any = false;
        // The stars go with the progress, as a running server's reset takes them: kept, they
        // would say stars are collected that the emptied save no longer has.
        for name in [
            b3313_server::progress::kept_file_name(game.number),
            b3313_server::stars::record_file_name(game.number),
        ] {
            let path = folder.join(name);
            match std::fs::remove_file(&path) {
                Ok(()) => had_any = true,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(format!("cannot remove {}: {error}", path.display())),
            }
        }
        emptied += usize::from(had_any);
    }
    Ok(emptied)
}

#[derive(Debug)]
pub struct Host {
    address: SocketAddr,
    /// The server's key, which players' bridges know it by and invites carry.
    key: PublicKey,
    /// The password that makes a player the host of the session.
    password: String,
    stop: Arc<AtomicBool>,
    commands: Sender<Order>,
    notices: Receiver<Notice>,
    thread: Option<JoinHandle<()>>,
}

impl Host {
    /// Listens on `address` and starts serving with `config`, whose `bans` are in force from the
    /// start, and whose `key` is the server's: with none, it has one for this run only.
    ///
    /// # Errors
    /// Fails, with a message for the user, if the address cannot be listened on.
    pub fn start(address: &str, mut config: Config) -> Result<Self, String> {
        // With none set, one nobody else can know, so the player who hosts is the host.
        if config.host_password.is_empty() {
            config.host_password = random_password()
                .map_err(|error| format!("Cannot make a host password: {error}"))?;
        }
        let password = config.host_password.clone();
        let key = match config.key.take() {
            Some(key) => key,
            None => ServerKey::generate()
                .map_err(|error| format!("Cannot make a key for the server: {error}"))?,
        };
        let public = key.public();
        config.key = Some(key);
        let address = address.trim();
        let socket = UdpSocket::bind(address).map_err(|error| listen_error(address, &error))?;
        let address = socket
            .local_addr()
            .map_err(|error| listen_error(address, &error))?;
        let stop = Arc::new(AtomicBool::new(false));
        let (commands, received) = mpsc::channel();
        let (notify, notices) = mpsc::channel();
        let thread = {
            let stop = Arc::clone(&stop);
            thread::Builder::new()
                .name("b3313-server".to_owned())
                .spawn(move || serve(&socket, config, &stop, &received, &notify))
                .map_err(|error| format!("Cannot start the server: {error}"))?
        };
        Ok(Self {
            address,
            key: public,
            password,
            stop,
            commands,
            notices,
            thread: Some(thread),
        })
    }

    #[must_use]
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// The server's key, which invites carry and a bridge joining it checks.
    #[must_use]
    pub const fn key(&self) -> PublicKey {
        self.key
    }

    /// The password that makes a player the host: the settings', or the one made up at start.
    #[must_use]
    pub fn host_password(&self) -> &str {
        &self.password
    }

    /// Passes a command to the server, which reports the outcome: an `Order`, which says the
    /// session it is for, or a `Command` alone, which leaves that to the command.
    pub fn send(&self, order: impl Into<Order>) {
        // Fails only once the server has stopped, which `drain` reports.
        let _ = self.commands.send(order.into());
    }

    /// Everything reported since the last call.
    #[must_use]
    pub fn drain(&self) -> Vec<Notice> {
        self.notices.try_iter().collect()
    }

    /// Stops the server and waits for its thread, which takes at most a few milliseconds.
    /// It tells every bridge that the session has ended as it goes.
    #[must_use]
    pub fn stop(mut self) -> Vec<Notice> {
        self.shut_down();
        self.drain()
    }

    /// Stops the server to start it again: it tells every bridge so, and each then joins the
    /// new one by itself, where `stop` would have ended their sessions.
    #[must_use]
    pub fn stop_to_restart(mut self) -> Vec<Notice> {
        self.send(Command::Restart);
        // It stops at its next look at its commands, a few milliseconds off; if it does not,
        // it is stopped as ever.
        let deadline = Instant::now() + RESTART_WAIT;
        let is_running = |host: &Self| host.thread.as_ref().is_some_and(|t| !t.is_finished());
        while is_running(&self) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        self.shut_down();
        self.drain()
    }

    fn shut_down(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            // A panic on that thread has already been reported by the panic hook.
            let _ = thread.join();
        }
    }
}

/// A host password for a server whose settings have none: 32 hexadecimal digits of the
/// system's random numbers, which the server's key and its players' tokens are made from.
fn random_password() -> Result<String, SecureError> {
    let bytes: [u8; 16] = random_bytes()?;
    Ok(bytes.iter().fold(String::new(), |mut text, byte| {
        // Writing to a String cannot fail.
        let _ = write!(text, "{byte:02x}");
        text
    }))
}

impl Drop for Host {
    fn drop(&mut self) {
        self.shut_down();
    }
}

/// Says the server failed if its thread panics, which nothing else would.
struct FailedOnPanic<'a>(&'a Sender<Notice>);

impl Drop for FailedOnPanic<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // The panel writes a crash report and says so itself; `b3313-bridge` has none.
            let message = "the server stopped for a fault in this program";
            let _ = self.0.send(Notice::Failed(message.to_owned()));
        }
    }
}

fn serve(
    socket: &UdpSocket,
    config: Config,
    stop: &AtomicBool,
    commands: &Receiver<Order>,
    notify: &Sender<Notice>,
) {
    // A panic in the server marks it stopped, so `Host` never waits on a dead thread, and
    // says so, or the panel would show it running for good.
    let _stopping = StopOnDrop(stop);
    let _failed = FailedOnPanic(notify);
    let log = |report| {
        let _ = notify.send(Notice::Report(report));
    };
    match serve_with_console(socket, config, stop, commands, log) {
        Err(error) => {
            let _ = notify.send(Notice::Failed(format!("the server stopped: {error}")));
        }
        // Not asked to by the panel, so by whoever ended the session.
        Ok(Stopped::Ended) => {
            let _ = notify.send(Notice::Ended);
        }
        // The panel stopped it, or is starting it again.
        Ok(Stopped::Asked | Stopped::Restarting) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{Host, Notice, empty_kept_progress, progress_folder, server_key};
    use crate::client::Connection;
    use b3313_protocol::{RemoveReason, Role};
    use b3313_server::{Command, Config, Event};
    use std::net::{IpAddr, Ipv4Addr};
    use std::time::{Duration, Instant};

    /// Waits up to two seconds for an event that `wanted` picks out.
    fn wait_for<T>(host: &Host, wanted: impl Fn(&Event) -> Option<T>) -> Option<T> {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            for notice in host.drain() {
                if let Notice::Report(report) = notice
                    && let Some(found) = wanted(&report.event)
                {
                    return Some(found);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn a_hosted_server_always_has_a_host_password_and_keeps_the_settings_one() -> Result<(), String>
    {
        let first = Host::start("127.0.0.1:0", Config::default())?;
        let second = Host::start("127.0.0.1:0", Config::default())?;
        // Made up, long enough not to be guessed, and not the same twice.
        assert_eq!(first.host_password().len(), 32);
        assert_ne!(first.host_password(), second.host_password());

        let config = Config {
            host_password: "my own".to_owned(),
            ..Config::default()
        };
        assert_eq!(
            Host::start("127.0.0.1:0", config)?.host_password(),
            "my own"
        );
        Ok(())
    }

    #[test]
    fn a_server_started_again_is_the_same_server_to_its_players() -> Result<(), String> {
        let folder = std::env::temp_dir().join(format!("b3313-host-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        // The panel's folder is not there yet, as before its preferences were ever saved.
        let key_of_a_run = || {
            let key = server_key(&Config::default(), Some(&folder))?;
            let config = Config {
                key,
                ..Config::default()
            };
            let host = Host::start("127.0.0.1:0", config)?;
            // What a player's bridge meets is what the panel puts in its invites.
            let bridge = Connection::join(host.address(), "", 0).map_err(|e| e.to_string())?;
            assert_eq!(bridge.server_key(), host.key());
            Ok::<_, String>(host.key())
        };
        let outcome = key_of_a_run().and_then(|first| Ok((first, key_of_a_run()?)));
        let _ = std::fs::remove_dir_all(&folder);
        let (first, again) = outcome?;
        assert_eq!(again, first);

        // With no folder to keep one in, a key for the run, and no file made anywhere.
        assert_eq!(server_key(&Config::default(), None)?, None);
        Ok(())
    }

    #[test]
    fn progress_is_kept_beside_the_key_and_emptied_there_while_the_server_is_stopped()
    -> Result<(), String> {
        let folder = std::env::temp_dir().join(format!("b3313-host-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let elsewhere = folder.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).map_err(|error| error.to_string())?;
        let named = Config {
            key_file: Some(elsewhere.join("my.key")),
            ..Config::default()
        };
        // Beside the key file the settings name, or else in the panel's folder; nowhere
        // with neither.
        assert_eq!(
            progress_folder(&named, Some(&folder)),
            Some(elsewhere.clone())
        );
        let ours = Config::default();
        assert_eq!(progress_folder(&ours, Some(&folder)), Some(folder.clone()));
        assert_eq!(progress_folder(&ours, None), None);
        assert_eq!(empty_kept_progress(&ours, None), Ok(0));

        // Two games' saves in the panel's folder, and another server's that is not ours.
        let save = |folder: &std::path::Path, game: u8| {
            let path = folder.join(b3313_server::progress::kept_file_name(game));
            std::fs::write(path, "kept").map_err(|error| error.to_string())
        };
        save(&folder, 1)?;
        save(&folder, 3)?;
        save(&elsewhere, 2)?;
        // The stars recorded beside the saves, and those of a game whose save is gone already.
        let stars = |folder: &std::path::Path, game: u8| {
            folder.join(b3313_server::stars::record_file_name(game))
        };
        for (folder, game) in [(&folder, 1), (&folder, 2), (&elsewhere, 2)] {
            std::fs::write(stars(folder, game), "stars").map_err(|error| error.to_string())?;
        }
        let emptied = empty_kept_progress(&ours, Some(&folder));
        let left: Vec<bool> = [(&folder, 1), (&folder, 3), (&elsewhere, 2)]
            .iter()
            .map(|(folder, game)| {
                folder
                    .join(b3313_server::progress::kept_file_name(*game))
                    .exists()
            })
            .collect();
        let stars_left: Vec<bool> = [(&folder, 1), (&folder, 2), (&elsewhere, 2)]
            .iter()
            .map(|(folder, game)| stars(folder, *game).exists())
            .collect();
        let again = empty_kept_progress(&ours, Some(&folder));
        let _ = std::fs::remove_dir_all(&folder);
        // Three games had something kept in the panel's folder, one only its stars.
        assert_eq!(emptied, Ok(3));
        assert_eq!(left, [false, false, true]);
        assert_eq!(stars_left, [false, false, true]);
        assert_eq!(again, Ok(0), "nothing was left to empty");
        Ok(())
    }

    #[test]
    fn a_player_with_the_hosts_password_is_the_host() -> Result<(), String> {
        let host = Host::start("127.0.0.1:0", Config::default())?;
        let mut bridge = Connection::join(host.address(), "", 0).map_err(|e| e.to_string())?;
        bridge.introduce(None, None, host.host_password());
        // Sent as a poll begins, with whatever else the send slot sent.
        bridge.poll(Instant::now()).map_err(|e| e.to_string())?;
        let role = wait_for(&host, |event| match event {
            Event::RoleChanged(_, role) => Some(*role),
            _ => None,
        });
        assert_eq!(role, Some(Role::Host));
        Ok(())
    }

    #[test]
    fn a_hosted_server_admits_players_and_obeys_the_panel() -> Result<(), String> {
        let host = Host::start("127.0.0.1:0", Config::default())?;
        let mut bridge = Connection::join(host.address(), "", 0).map_err(|e| e.to_string())?;
        let player = bridge.player();
        let joined = wait_for(&host, |event| match event {
            Event::Joined(id, _) => Some(*id),
            _ => None,
        });
        assert_eq!(joined, Some(player));

        host.send(Command::Kick(player));
        let kicked = wait_for(&host, |event| match event {
            Event::Kicked(id) => Some(*id),
            _ => None,
        });
        assert_eq!(kicked, Some(player));
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut removed = None;
        while removed.is_none() && Instant::now() < deadline {
            let received = bridge.poll(Instant::now() + Duration::from_millis(33));
            removed = received.map_err(|e| e.to_string())?.removed;
        }
        assert_eq!(removed, Some(RemoveReason::Kicked));
        Ok(())
    }

    #[test]
    fn a_session_the_host_ends_stops_the_server_and_its_players_are_told() -> Result<(), String> {
        let host = Host::start("127.0.0.1:0", Config::default())?;
        let mut bridge = Connection::join(host.address(), "", 0).map_err(|e| e.to_string())?;

        host.send(Command::End);

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut ended = false;
        let mut removed = None;
        while !(ended && removed.is_some()) && Instant::now() < deadline {
            let notices = host.drain();
            ended |= notices.iter().any(|notice| matches!(notice, Notice::Ended));
            let received = bridge.poll(Instant::now() + Duration::from_millis(33));
            removed = removed.or(received.map_err(|e| e.to_string())?.removed);
        }
        assert!(ended, "the panel was not told its server had stopped");
        assert_eq!(removed, Some(RemoveReason::Ended));
        Ok(())
    }

    #[test]
    fn a_server_stopped_to_start_again_tells_its_players_to_come_back() -> Result<(), String> {
        let host = Host::start("127.0.0.1:0", Config::default())?;
        let mut bridge = Connection::join(host.address(), "", 0).map_err(|e| e.to_string())?;

        let notices = host.stop_to_restart();

        // Not the host's ending the session, which the panel would say and act on.
        assert!(
            notices
                .iter()
                .all(|notice| matches!(notice, Notice::Report(_)))
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut removed = None;
        while removed.is_none() && Instant::now() < deadline {
            let received = bridge.poll(Instant::now() + Duration::from_millis(33));
            removed = received.map_err(|e| e.to_string())?.removed;
        }
        assert_eq!(removed, Some(RemoveReason::Restarting));
        Ok(())
    }

    /// The panel shows the last moderation event, which for a ban must be the ban.
    #[test]
    fn a_ban_reports_the_removal_before_the_ban() -> Result<(), String> {
        let host = Host::start("127.0.0.1:0", Config::default())?;
        let bridge = Connection::join(host.address(), "", 0).map_err(|e| e.to_string())?;
        host.send(Command::Ban(bridge.player()));
        let mut moderation = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(2);
        while moderation.len() < 2 && Instant::now() < deadline {
            for notice in host.drain() {
                match notice {
                    Notice::Report(report) if matches!(report.event, Event::Kicked(_)) => {
                        moderation.push("kicked");
                    }
                    Notice::Report(report) if matches!(report.event, Event::Banned(..)) => {
                        moderation.push("banned");
                    }
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(moderation, ["kicked", "banned"]);
        Ok(())
    }

    #[test]
    fn the_starting_bans_are_in_force() -> Result<(), String> {
        let loopback = IpAddr::from(Ipv4Addr::LOCALHOST);
        let config = Config {
            bans: vec![loopback],
            ..Config::default()
        };
        let host = Host::start("127.0.0.1:0", config)?;
        host.send(Command::Unban(loopback));
        let unbanned = wait_for(&host, |event| match event {
            Event::Unbanned(ip) => Some(*ip),
            Event::CommandFailed(_) => Some(IpAddr::from(Ipv4Addr::UNSPECIFIED)),
            _ => None,
        });
        assert_eq!(
            unbanned,
            Some(loopback),
            "unbanning works only on a ban in force"
        );
        Ok(())
    }

    #[test]
    fn stopping_frees_the_address_and_a_taken_one_is_reported() -> Result<(), String> {
        let host = Host::start("127.0.0.1:0", Config::default())?;
        let address = host.address().to_string();
        let taken = Host::start(&address, Config::default());
        // In the panel's words, not the system's, which run to twice the length.
        let said = taken.err().unwrap_or_default();
        assert!(said.contains(&address), "{said}");
        assert!(
            said.contains("another program is using that port"),
            "{said}"
        );
        assert!(!said.contains("os error"), "{said}");

        // Stopped by the panel: neither a failure nor the host's ending it from the chat.
        let notices = host.stop();
        assert!(
            notices
                .iter()
                .all(|notice| matches!(notice, Notice::Report(_)))
        );
        let again = Host::start(&address, Config::default())?;
        assert_eq!(again.address().to_string(), address);
        Ok(())
    }

    #[test]
    fn an_unusable_address_is_explained() {
        let error = Host::start("not an address", Config::default()).err();
        assert!(error.is_some_and(|message| message.contains("not an address")));
    }
}
