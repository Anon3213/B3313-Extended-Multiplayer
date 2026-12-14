//! `b3313-bridge`: joins sessions from a command line, for developers, testers and players who
//! skip the panel. `play` and `host` ready the game and join as the panel's Play page does,
//! with the same code; the first form joins with an emulator already running the game, as it
//! is, which the project's demo scripts use.

mod args;
mod play;
mod report;

use args::{Flags, Mode, USAGE};
use b3313_bridge::client::resolve;
use b3313_bridge::join::rom_for_session;
use b3313_bridge::mcp::Hear;
use b3313_bridge::player::PlayerSettings;
use b3313_bridge::session::{self, Input, Options};
use b3313_protocol::PROTOCOL_VERSION;
use b3313_protocol::secure::split_join_code;
use report::Reporter;
use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;

/// The release this program is part of.
const VERSION: &str = env!("B3313_VERSION");

/// Set by Ctrl+C. The session then ends as the panel's Leave ends one: the server is told,
/// and the session is taken out of the game, where a killed bridge leaves both to time out.
static STOP: AtomicBool = AtomicBool::new(false);

/// Has Ctrl+C and Ctrl+Break set `STOP`, where they would end the program at once.
#[cfg(windows)]
fn leave_on_ctrl_c() {
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler,
    };

    /// Called by Windows on a thread of its own; says whether the key was dealt with.
    unsafe extern "system" fn on_control(kind: u32) -> windows_sys::core::BOOL {
        let is_ours = kind == CTRL_C_EVENT || kind == CTRL_BREAK_EVENT;
        if is_ours {
            STOP.store(true, Ordering::Relaxed);
        }
        windows_sys::core::BOOL::from(is_ours)
    }

    // SAFETY: `on_control` has the signature the call asks for and lives as long as the
    // program, and all it does is store to an atomic, which any thread may.
    let added = unsafe { SetConsoleCtrlHandler(Some(on_control), 1) };
    if added == 0 {
        eprintln!("Ctrl+C will end the bridge at once, without leaving the session in order.");
    }
}

/// Has Ctrl+C, and the signal that asks a program to stop, set `STOP`, where they would end the
/// program at once.
#[cfg(target_os = "linux")]
fn leave_on_ctrl_c() {
    extern "C" fn on_stop(_: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }

    let stop: extern "C" fn(libc::c_int) = on_stop;
    #[expect(
        clippy::as_conversions,
        reason = "signal takes its handler as a number, and a function's address is one"
    )]
    let handler = stop as libc::sighandler_t;
    for signal in [libc::SIGINT, libc::SIGTERM] {
        // SAFETY: the handler lives as long as the program, and all it does is store to an
        // atomic, which a signal handler may.
        let before = unsafe { libc::signal(signal, handler) };
        if before == libc::SIG_ERR {
            eprintln!("Ctrl+C will end the bridge at once, without leaving the session in order.");
        }
    }
}

/// Sends each line typed into the console to the chat, until the console closes.
fn chat_from_console() -> Receiver<Input> {
    let (lines, says) = mpsc::channel();
    thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                continue;
            }
            if let Some(why) = b3313_protocol::Message::refusal(&line) {
                eprintln!("{why}: not sent.");
                continue;
            }
            if lines.send(Input::Say(line)).is_err() {
                break;
            }
        }
    });
    says
}

/// The first form: joins with the emulator `pid`, already running the game at `rom`, as it
/// is. Its options are read as `play` reads them, but for the panel's settings.
fn attach(rom: PathBuf, pid: u32, server: String, flags: Flags) -> Result<(), Box<dyn Error>> {
    let flags = Flags {
        rom: Some(rom),
        pid: Some(pid),
        ..flags
    };
    let request = play::player_request(&flags, &PlayerSettings::default(), server)?;
    let (name, in_code) = split_join_code(&request.server)?;
    let server_key = match (in_code, play::chosen(None, "B3313_SERVER_KEY")) {
        (Some(key), _) => Some(key),
        (None, Some(key)) => Some(
            key.trim()
                .parse()
                .map_err(|error| format!("B3313_SERVER_KEY is not a server's key: {error}"))?,
        ),
        (None, None) => None,
    };
    let address = resolve(name).map_err(|error| format!("cannot find {name}: {error}"))?;
    let options = Options {
        rom: rom_for_session(
            std::fs::read(&request.rom)
                .map_err(|error| format!("cannot read {}: {error}", request.rom.display()))?,
        ),
        pid,
        server: address,
        server_name: Some(name.to_owned()),
        server_key,
        password: play::chosen(None, "B3313_PASSWORD").unwrap_or_default(),
        name: request.name,
        outfit: request.outfit,
        host_password: play::chosen(None, "B3313_HOST_PASSWORD").unwrap_or_default(),
        chat_key: request.chat_key,
        chat_seconds: request.chat_seconds,
        chat_lines: request.chat_lines,
        chat_on_hover: request.chat_on_hover,
        chat_size: request.chat_size,
        minimap: request.minimap,
        map_key: request.map_key,
        health: request.health,
        timer: request.timer,
        bot_port: request.bot_port,
        // A game someone else started, with the player's own save, which is all this way of
        // joining knows: `play` starts the game itself, with a server's save where it must.
        save: None,
        // A game someone else started has no link of the bridge's to share its mods through.
        mod_link: None,
    };
    let says = chat_from_console();
    let mut reporter = Reporter::new(name, flags.reports);
    let end = session::run(&options, &STOP, &says, |event| reporter.event(&event))?;
    // Closing the game is the usual way to finish, as `play` judges too.
    if end.is_expected() {
        println!("{}", end.describe());
        Ok(())
    } else {
        Err(end.describe().into())
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    // As the system gives them: a path need not be Unicode.
    let (mode, flags) = args::parse(std::env::args_os().skip(1))?;
    if mode == Mode::Mcp {
        // Its client ends it by closing its input, and Ctrl+C ends it at once, as it is in no
        // session to leave. Nothing but the protocol may be printed.
        let hear = Hear::named(flags.hear.as_deref().unwrap_or_default());
        return Ok(b3313_bridge::mcp::serve(
            play::mcp_port(&flags)?,
            hear,
            VERSION,
        )?);
    }
    leave_on_ctrl_c();
    match mode {
        Mode::Help => println!("{USAGE}"),
        Mode::Mcp => {}
        Mode::Version => println!("b3313-bridge {VERSION} (protocol {PROTOCOL_VERSION})"),
        Mode::Setup { vanilla, patch } => play::setup(&vanilla, &patch)?,
        Mode::Play { server } => play::play(server, &flags, &STOP)?,
        Mode::Host { address } => play::host(address, &flags, &STOP)?,
        Mode::Attach { rom, pid, server } => attach(rom, pid, server, flags)?,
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
