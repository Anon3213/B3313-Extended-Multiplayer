//! The X11 display, as the keyboard and the pointer ask it about the game's window on Linux:
//! which window has the keyboard, which window the pointer is over, and which program a window
//! is. On a Wayland desktop the emulator is started under `XWayland`, so it is asked this way
//! there too (`emulator::XWAYLAND`).

use x11rb::connection::{Connection as _, RequestConnection as _};
use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _};
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, QueryPointerReply, Window};
use x11rb::rust_connection::RustConnection;

/// A connection to the X server named by `DISPLAY`.
pub struct Display {
    pub connection: RustConnection,
    /// The screen's root window, whose properties name the active window.
    pub root: Window,
    /// `_NET_ACTIVE_WINDOW`, the window manager's name for the window with the keyboard.
    active_window: Atom,
    /// `_NET_WM_PID`, a program's own word for which process its window is.
    wm_pid: Atom,
    /// Whether the server has X-Resource, which knows a window's process for itself.
    has_resources: bool,
}

impl std::fmt::Debug for Display {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Display")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl Display {
    /// Connects to the display, if there is one to connect to.
    #[must_use]
    pub fn open() -> Option<Self> {
        let (connection, screen) = x11rb::connect(None).ok()?;
        let root = connection.setup().roots.get(screen)?.root;
        let atom = |name: &[u8]| -> Option<Atom> {
            Some(connection.intern_atom(false, name).ok()?.reply().ok()?.atom)
        };
        let active_window = atom(b"_NET_ACTIVE_WINDOW")?;
        let wm_pid = atom(b"_NET_WM_PID")?;
        let has_resources = connection
            .extension_information(x11rb::protocol::res::X11_EXTENSION_NAME)
            .ok()
            .flatten()
            .is_some();
        Some(Self {
            connection,
            root,
            active_window,
            wm_pid,
            has_resources,
        })
    }

    /// The window that has the keyboard, as the window manager says: none while another
    /// display's window has it, as a Wayland window does on a Wayland desktop.
    #[must_use]
    pub fn active_window(&self) -> Option<Window> {
        let reply = self
            .connection
            .get_property(false, self.root, self.active_window, AtomEnum::WINDOW, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        reply.value32()?.next().filter(|&window| window != 0)
    }

    /// The process whose window `window` is: as the server knows it, from the connection the
    /// window was made over, which a program in a sandbox of its own cannot misstate; else as
    /// the program says.
    #[must_use]
    pub fn process_of(&self, window: Window) -> Option<u32> {
        if self.has_resources {
            let asked = [ClientIdSpec {
                client: window,
                mask: ClientIdMask::LOCAL_CLIENT_PID,
            }];
            let known = self
                .connection
                .res_query_client_ids(&asked)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .and_then(|reply| {
                    reply
                        .ids
                        .into_iter()
                        .find(|id| id.spec.mask == ClientIdMask::LOCAL_CLIENT_PID)?
                        .value
                        .first()
                        .copied()
                });
            if known.is_some() {
                return known;
            }
        }
        let said = self
            .connection
            .get_property(false, window, self.wm_pid, AtomEnum::CARDINAL, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        said.value32()?.next()
    }

    /// Where the pointer is, over `window`.
    #[must_use]
    pub fn pointer(&self, window: Window) -> Option<QueryPointerReply> {
        self.connection.query_pointer(window).ok()?.reply().ok()
    }
}
