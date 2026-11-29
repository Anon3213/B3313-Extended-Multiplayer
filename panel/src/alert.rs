//! Getting the user's attention while the panel is behind other windows, as while they play.

use gpui::Window;

/// The title of a box the panel shows with no window of its own, and of its sound.
#[cfg(target_os = "linux")]
const TITLE: &str = crate::APP_NAME;

/// Flashes the panel's taskbar button until the user brings the panel to the front: on X11, the
/// window manager is asked to mark the window as wanting attention, which it shows as its own
/// does and stops when the window comes to the front. Does nothing where there is no such
/// thing, as on Wayland, which lets a window ask only with a token from the compositor that
/// GPUI does not give, or if the window cannot be reached.
pub fn flash_taskbar(window: &Window) {
    #[cfg(windows)]
    windows_flash(window);
    #[cfg(target_os = "linux")]
    let _ = x11_flash(window);
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = window;
}

/// Plays the system's own short sound for a notice, at the volume and with the sound the user
/// has set for it there, which may be none: Windows', or the desktop's sound theme's, through
/// libcanberra's player where it is installed. Nothing where neither is there.
pub fn sound() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Diagnostics::Debug::MessageBeep;
        use windows::Win32::UI::WindowsAndMessaging::MB_ICONASTERISK;

        // SAFETY: takes no pointers. A sound that cannot be played is no sound.
        let _ = unsafe { MessageBeep(MB_ICONASTERISK) };
    }
    #[cfg(target_os = "linux")]
    {
        use std::process::{Command, Stdio};
        let played = Command::new("canberra-gtk-play")
            .args(["--id", "dialog-information", "--description", TITLE])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut player) = played {
            // Waited for, so that it does not stay in the process list once it ends.
            std::thread::spawn(move || player.wait());
        }
    }
}

/// Tells the user of a failure that leaves the panel no window to say it in, in the terminal
/// and in a box of the system's own, and waits for them to close it: Windows', or GNOME's
/// (`zenity`) or KDE's (`kdialog`).
pub fn say_without_a_window(message: &str) {
    // Always in the terminal, where there is one: a box may not open, and that cannot be told
    // from its program's exit, as zenity exits with the same code when it finds no display as
    // when the user closes its box.
    eprintln!("{message}");
    #[cfg(target_os = "linux")]
    {
        use std::process::{Command, Stdio};
        let shown = |program: &str, arguments: &[&str]| {
            Command::new(program)
                .args(arguments)
                .stdin(Stdio::null())
                .status()
                .is_ok_and(|status| status.code().is_some())
        };
        let zenity = [
            "--error",
            "--no-markup",
            "--title",
            TITLE,
            "--text",
            message,
        ];
        // KDE's only where GNOME's could not be started, so that the user is not shown two.
        if !shown("zenity", &zenity) {
            shown("kdialog", &["--title", TITLE, "--error", message]);
        }
    }
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        use windows::core::HSTRING;

        let (text, title) = (HSTRING::from(message), HSTRING::from(crate::APP_NAME));
        // SAFETY: both strings are valid and end in zero for the length of the call, and
        // the box has no window of the panel's to belong to.
        let _ = unsafe { MessageBoxW(None, &text, &title, MB_OK | MB_ICONERROR) };
    }
}

/// Asks the window manager, as the standard for X11 desktops (EWMH) has it, to mark the panel's
/// window as wanting attention. None if the window is no X11 one, or the X server cannot be
/// reached.
#[cfg(target_os = "linux")]
fn x11_flash(window: &Window) -> Option<()> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt as _, EventMask};
    /// `_NET_WM_STATE`'s action that adds a state; and what the window asks as, an application.
    const ADD: u32 = 1;
    const FROM_AN_APPLICATION: u32 = 1;

    // The trait's method: GPUI's own `window_handle` is another thing of the same name.
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let window = match handle.as_raw() {
        RawWindowHandle::Xcb(handle) => handle.window.get(),
        RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok()?,
        _ => return None,
    };
    let (connection, screen) = x11rb::connect(None).ok()?;
    let root = connection.setup().roots.get(screen)?.root;
    let atom = |name: &[u8]| Some(connection.intern_atom(false, name).ok()?.reply().ok()?.atom);
    let state = atom(b"_NET_WM_STATE")?;
    let attention = atom(b"_NET_WM_STATE_DEMANDS_ATTENTION")?;
    let asked = ClientMessageEvent::new(
        32,
        window,
        state,
        [ADD, attention, 0, FROM_AN_APPLICATION, 0],
    );
    let to_window_manager = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
    connection
        .send_event(false, root, to_window_manager, asked)
        .ok()?;
    connection.flush().ok()
}

#[cfg(windows)]
fn windows_flash(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx,
    };

    // The trait's method: GPUI's own `window_handle` is another thing of the same name.
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let Ok(size) = u32::try_from(size_of::<FLASHWINFO>()) else {
        return;
    };
    let info = FLASHWINFO {
        cbSize: size,
        hwnd: HWND(std::ptr::with_exposed_provenance_mut(
            handle.hwnd.get().cast_unsigned(),
        )),
        // Flash the taskbar button until the window comes to the front.
        dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
        uCount: 0,
        dwTimeout: 0,
    };
    // SAFETY: `info` is a fully initialized FLASHWINFO with its own size in `cbSize`, and it
    // outlives the call; `hwnd` is the panel's own window, which GPUI keeps open while `window`
    // is borrowed. The returned BOOL only reports the window's previous state.
    let _ = unsafe { FlashWindowEx(&raw const info) };
}
