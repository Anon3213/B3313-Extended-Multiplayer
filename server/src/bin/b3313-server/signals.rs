//! What stops or restarts the server from outside it: Ctrl+C in its console, and a service
//! manager's signals.

use std::sync::atomic::{AtomicBool, Ordering};

/// Set when the server is stopped from outside: it then tells every player's bridge that
/// the session has ended, as `end` does, where a server simply gone leaves them to wait out
/// the silence and try to join again for two minutes.
pub static STOP: AtomicBool = AtomicBool::new(false);

/// Set by SIGHUP, which `systemctl reload` sends, while the server's input is not a terminal:
/// the server restarts with its settings read again, as `restart` does.
pub static RELOAD: AtomicBool = AtomicBool::new(false);

/// What stops or restarts the server from outside it on this system, as its help says.
#[cfg(unix)]
pub const HOW_TO_STOP: &str = "Ctrl+C, or SIGTERM as a service manager's stop sends, ends the \
                               session for everyone and stops the server, as closing its \
                               terminal does;\nSIGHUP to a server whose input is not a \
                               terminal, such as a service, restarts it with its settings read \
                               again, as restart does.";
#[cfg(not(unix))]
pub const HOW_TO_STOP: &str = "Ctrl+C ends the session for everyone and stops the server.";

/// Has Ctrl+C and Ctrl+Break set `STOP`, where they would end the program at once.
#[cfg(windows)]
pub fn listen() {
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
        eprintln!("Ctrl+C will end the server at once, without telling the players.");
    }
}

/// Has the signals that ask a program to stop, Ctrl+C's and a service manager's, set `STOP`,
/// and SIGHUP set `RELOAD`, or `STOP` when the server's input is a terminal: a terminal sends
/// it as it closes, and leaves nobody at the server's console to see its log or stop it. A
/// SIGHUP ignored when the server started, as under `nohup`, stays ignored.
#[cfg(unix)]
pub fn listen() {
    use std::io::IsTerminal as _;

    extern "C" fn on_stop(_: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }
    extern "C" fn on_reload(_: libc::c_int) {
        RELOAD.store(true, Ordering::Relaxed);
    }

    let stop: extern "C" fn(libc::c_int) = on_stop;
    let reload: extern "C" fn(libc::c_int) = on_reload;
    let hang_up = if std::io::stdin().is_terminal() {
        stop
    } else {
        reload
    };
    for (signal, handler) in [
        (libc::SIGINT, stop),
        (libc::SIGTERM, stop),
        (libc::SIGHUP, hang_up),
    ] {
        #[expect(
            clippy::as_conversions,
            reason = "signal takes its handler as a number, and a function's address is one"
        )]
        let handler = handler as libc::sighandler_t;
        // SAFETY: the handler lives as long as the program, and all it does is store to an
        // atomic, which a signal handler may.
        let before = unsafe { libc::signal(signal, handler) };
        if before == libc::SIG_ERR {
            eprintln!("Signal {signal} will not reach the server in order.");
        } else if signal == libc::SIGHUP && before == libc::SIG_IGN {
            // Started under `nohup`, which has the server outlive its terminal: it still does.
            // SAFETY: SIG_IGN is a disposition `signal` takes, and runs no code of the program.
            let _ = unsafe { libc::signal(signal, libc::SIG_IGN) };
        }
    }
}

#[cfg(not(any(windows, unix)))]
pub fn listen() {}
