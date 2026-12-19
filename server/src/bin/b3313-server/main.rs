//! `b3313-server`: a session server run on its own, from a console or a service manager, with
//! everything the panel's hosting does that a server needs no window for.
//!
//! The server's owner types commands into its console; `console::help` lists them.

mod clock;
mod console;
mod output;
mod reaching;
mod settings;
mod signals;

use b3313_protocol::PROTOCOL_VERSION;
use b3313_protocol::secure::ServerKey;
use b3313_server::address::listen_error;
use b3313_server::bans::BanList;
use b3313_server::{Command, Config, Kind, Order, Report, Stopped, serve_with_console};
use console::Names;
use output::Output;
use reaching::Reaching;
use settings::{Loaded, Source};
use signals::{RELOAD, STOP};
use std::error::Error;
use std::io::IsTerminal as _;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

/// The release this program is part of.
const VERSION: &str = env!("B3313_VERSION");

const USAGE: &str = "b3313-server runs a B3313 Extended Multiplayer session.

Usage:
  b3313-server [<address:port>] [--config <file>]   run the server
  b3313-server --check [--config <file>]            check the settings and stop
  b3313-server --init <file>                        write a settings file of every default
  b3313-server --help | --version

The server listens on the settings' listen, or on the address given, else on 127.0.0.1:41313,
which lets in games on this machine only; 0.0.0.0:41313 lets in other machines. Without
--config every setting has its default, and the server's key is kept in server.key in the
folder it is run from. server.example.conf lists every setting.

While it runs, type help for the commands.";

/// The help: how to use the program, and what stops it on this system.
fn usage() -> String {
    format!("{USAGE}\n{}", signals::HOW_TO_STOP)
}

/// What the command line asks for.
enum Mode {
    Run(Source),
    Check(Source),
    Init(PathBuf),
    Help,
    Version,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Mode, String> {
    let mut args = args.into_iter();
    let (mut file, mut address, mut check, mut init) = (None, None, false, None);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" | "help" => return Ok(Mode::Help),
            "--version" | "-V" => return Ok(Mode::Version),
            "--config" | "-c" => {
                file = Some(PathBuf::from(args.next().ok_or("--config needs a file")?));
            }
            "--check" => check = true,
            "--init" => init = Some(PathBuf::from(args.next().ok_or("--init needs a file")?)),
            other if other.starts_with('-') => {
                return Err(format!(
                    "{other} is no option of b3313-server.\n\n{}",
                    usage()
                ));
            }
            other if address.is_none() => {
                address = Some(other.parse().map_err(|_| {
                    format!("{other} is not an address and port, such as 0.0.0.0:41313")
                })?);
            }
            other => return Err(format!("{other} is one argument too many.\n\n{}", usage())),
        }
    }
    let source = Source { file, address };
    Ok(match (init, check) {
        (Some(path), _) => Mode::Init(path),
        (None, true) => Mode::Check(source),
        (None, false) => Mode::Run(source),
    })
}

/// A value the server's threads share; one that panicked while holding it left nothing half
/// done that matters.
fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the console's thread, the reload watcher and the serving loop share.
#[derive(Clone)]
struct Shared {
    out: Arc<Mutex<Output>>,
    names: Arc<Mutex<Names>>,
    bans: Arc<Mutex<BanList>>,
    reaching: Arc<Mutex<Reaching>>,
    /// The settings a restart asked for, read and checked, for the serving loop to start with.
    pending: Arc<Mutex<Option<Loaded>>>,
    source: Arc<Source>,
    /// Where the server listens, which a restart keeps: it keeps its socket.
    listen: SocketAddr,
    commands: Sender<Order>,
}

/// Restarts the server with its settings read again, as the panel's Restart does: checked
/// first, so a mistake in them leaves the server running as it was.
fn restart(shared: &Shared) {
    let outcome = prepare_restart(shared);
    let mut out = lock(&shared.out);
    match outcome {
        Ok(said) => out.note(Kind::Session, &said),
        Err(why) => out.note(Kind::Problem, &format!("Not restarted: {why}")),
    }
}

/// The bans in force that no ban file keeps, which a ban file named after a restart takes in.
fn unkept_bans(shared: &Shared) -> Vec<IpAddr> {
    let bans = lock(&shared.bans);
    if bans.path().is_none() {
        bans.bans().to_vec()
    } else {
        Vec::new()
    }
}

fn prepare_restart(shared: &Shared) -> Result<String, String> {
    let mut loaded = shared.source.load(&unkept_bans(shared))?;
    let mut said = vec![
        "Restarting with the settings read again; players' games join again by themselves."
            .to_owned(),
    ];
    if loaded.config.standalone.listen != shared.listen {
        said.push(format!(
            "listen is now {}, but a restart goes on listening on {}: stop and start the \
             server to move it.",
            loaded.config.standalone.listen, shared.listen
        ));
        loaded.config.standalone.listen = shared.listen;
    }
    let key = loaded.config.key.as_ref().map(ServerKey::public);
    if key != Some(lock(&shared.reaching).key()) {
        said.push(format!(
            "Its key is another, from {}: players need the new join code.",
            loaded.key_file.display()
        ));
    }
    *lock(&shared.pending) = Some(loaded);
    shared
        .commands
        .send(Command::Restart.into())
        .map_err(|_| "the server has stopped".to_owned())?;
    Ok(said.join(" "))
}

/// Asks the router to open the server's port, if it is to be asked, on a thread of its own:
/// a router may take a minute or so to answer, and the server is not kept waiting.
fn ask_router(shared: &Shared, open_port: bool) {
    let Some(local) = lock(&shared.reaching).begin_asking(open_port) else {
        return;
    };
    let shared = shared.clone();
    thread::spawn(move || {
        let answer = b3313_server::port_map::open(local);
        let mut reaching = lock(&shared.reaching);
        // A restart since may have turned open_port off.
        if !reaching.answered(answer) {
            return;
        }
        let text = reaching.describe();
        drop(reaching);
        lock(&shared.out).note(Kind::Session, &text);
    });
}

/// Takes the settings a restart read: the log, the bans, the key and where invites lead.
fn apply_restart(shared: &Shared, mut loaded: Loaded) -> Config {
    if let Err(why) = lock(&shared.out).configure(&loaded.config.standalone) {
        lock(&shared.out).note(Kind::Problem, &why);
    }
    // Opened again now, not kept from when the restart was asked for: a ban or unban the
    // console gave just before it was carried out since, and the list read then lacks it.
    match settings::open_bans(&mut loaded.config, &unkept_bans(shared)) {
        Ok(bans) => loaded.bans = bans,
        Err(why) => lock(&shared.out).note(Kind::Problem, &why),
    }
    *lock(&shared.bans) = loaded.bans;
    let standalone = &loaded.config.standalone;
    {
        let mut reaching = lock(&shared.reaching);
        if let Some(key) = &loaded.config.key {
            reaching.update(key.public(), &standalone.invite_address);
        }
        reaching.restarted(standalone.open_port);
    }
    ask_router(shared, standalone.open_port);
    loaded.config
}

/// Runs the server until it is stopped or its session ended.
fn serve_until_stopped(source: Source) -> Result<(), Box<dyn Error>> {
    let loaded = source.load(&[])?;
    let mut out = Output::new();
    out.configure(&loaded.config.standalone)?;
    let listen = loaded.config.standalone.listen;
    let socket =
        UdpSocket::bind(listen).map_err(|error| listen_error(&listen.to_string(), &error))?;
    let key = loaded.config.key.as_ref().map(ServerKey::public);
    let key = key.ok_or("the server has no key")?;
    let invite_address = &loaded.config.standalone.invite_address;
    let reaching = Reaching::new(socket.local_addr()?, key, invite_address);
    let (commands, received) = mpsc::channel();
    let shared = Shared {
        out: Arc::new(Mutex::new(out)),
        names: Arc::new(Mutex::new(Names::default())),
        bans: Arc::new(Mutex::new(loaded.bans)),
        reaching: Arc::new(Mutex::new(reaching)),
        pending: Arc::new(Mutex::new(None)),
        source: Arc::new(source),
        listen,
        commands,
    };
    tell_start(&shared, &loaded.key_file, &loaded.config);
    let mut config = loaded.config;
    ask_router(&shared, config.standalone.open_port);
    signals::listen();
    // Each reads for as long as the server runs, and ends with the process.
    let console = shared.clone();
    thread::spawn(move || console::read(&console));
    let reloads = shared.clone();
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_millis(200));
            if RELOAD.swap(false, Ordering::Relaxed) {
                restart(&reloads);
            }
        }
    });
    let stopped = loop {
        lock(&shared.names).clear();
        let current = config.clone();
        let log = |report: Report| {
            lock(&shared.names).follow(&report);
            let kept = lock(&shared.bans).update(&report.event);
            let mut out = lock(&shared.out);
            out.report(&report);
            // After the event, so a ban file that cannot be written shows with the ban.
            if let Err(why) = kept {
                out.note(Kind::Problem, &why);
            }
        };
        match serve_with_console(&socket, config, &STOP, &received, log) {
            Ok(Stopped::Restarting) => {
                let pending = lock(&shared.pending).take();
                config = pending.map_or(current, |loaded| apply_restart(&shared, loaded));
                let text = format!("Restarted.\n{}", lock(&shared.reaching).describe());
                lock(&shared.out).note(Kind::Session, &text);
            }
            stopped => break stopped,
        }
    };
    // The router's port is given back however the server stops: a port left open stays so until
    // its lease runs out, and for good on a router that opens ports only for good.
    let close_port = || {
        if let Some(map) = lock(&shared.reaching).take_port() {
            map.close();
        }
    };
    let stopped = match stopped {
        Ok(stopped) => stopped,
        Err(error) => {
            close_port();
            return Err(error.into());
        }
    };
    let said = match stopped {
        Stopped::Ended => "The session was ended; the server has stopped.",
        Stopped::Asked | Stopped::Restarting => {
            "The server has stopped, and told every player the session has ended."
        }
    };
    lock(&shared.out).note(Kind::Session, said);
    close_port();
    Ok(())
}

/// What the server's owner is told as it starts: what runs where, who can join, the join code,
/// and where its key and bans are kept.
fn tell_start(shared: &Shared, key_file: &std::path::Path, config: &Config) {
    let reaching = lock(&shared.reaching).describe();
    let settings = shared.source.file.as_ref().map_or_else(
        || "No settings file: every setting has its default.".to_owned(),
        |path| format!("Settings from {}.", path.display()),
    );
    let bans = match lock(&shared.bans).path() {
        Some(path) => format!("bans are kept in {}", path.display()),
        None => "bans last until it stops (no ban_file)".to_owned(),
    };
    let kept_in = config.progress_folder.clone().unwrap_or_default();
    let progress = settings::progress_said(config.progress, &kept_in);
    let commands = if std::io::stdin().is_terminal() {
        "Type help for the commands."
    } else {
        "Commands are read from the console's input, a line each; help lists them."
    };
    let text = format!(
        "B3313 Extended Multiplayer server {VERSION} (protocol {PROTOCOL_VERSION}), listening \
         on {}.\nEach version of the game has a session of its own here, made when its first \
         player joins.\n{reaching}\n{settings} This server's key is kept in {}: show that file \
         to nobody. Its {bans}.\n{progress}\n{commands}",
        shared.listen,
        key_file.display()
    );
    lock(&shared.out).note(Kind::Session, &text);
}

/// Writes a settings file of every default, never over one that is there.
fn init(path: &std::path::Path) -> Result<String, String> {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    file.write_all(Config::default().format().as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    Ok(format!(
        "Wrote {}, every setting at its default. Edit it, then start the server with:\n  \
         b3313-server --config {}",
        path.display(),
        path.display()
    ))
}

fn run() -> Result<(), Box<dyn Error>> {
    match parse_args(std::env::args().skip(1))? {
        Mode::Help => println!("{}", usage()),
        Mode::Version => println!("b3313-server {VERSION} (protocol {PROTOCOL_VERSION})"),
        Mode::Init(path) => println!("{}", init(&path)?),
        Mode::Check(source) => println!("{}", source.check()?),
        Mode::Run(source) => serve_until_stopped(source)?,
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, parse_args};

    fn parsed(args: &[&str]) -> Result<Mode, String> {
        parse_args(args.iter().map(|&arg| arg.to_owned()))
    }

    #[test]
    fn the_command_line_says_what_to_do() {
        let run = parsed(&["0.0.0.0:41313", "--config", "server.conf"]);
        assert!(matches!(
            run,
            Ok(Mode::Run(ref source))
                if source.address.is_some_and(|a| a.port() == 41313)
                    && source.file.as_deref() == Some("server.conf".as_ref())
        ));
        assert!(
            matches!(parsed(&[]), Ok(Mode::Run(ref s)) if s.file.is_none() && s.address.is_none())
        );
        assert!(matches!(
            parsed(&["--check", "-c", "a.conf"]),
            Ok(Mode::Check(_))
        ));
        assert!(matches!(parsed(&["--init", "new.conf"]), Ok(Mode::Init(_))));
        assert!(matches!(parsed(&["-V"]), Ok(Mode::Version)));
        assert!(matches!(parsed(&["--help"]), Ok(Mode::Help)));
        for wrong in [
            &["--config"][..],
            &["nowhere"],
            &["1.2.3.4:5", "6.7.8.9:10"],
            &["--port"],
        ] {
            assert!(parsed(wrong).is_err(), "{wrong:?}");
        }
    }
}
