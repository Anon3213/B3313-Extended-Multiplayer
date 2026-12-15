//! The mouse pointer, as the chat watches it: while it rests over the chat's corner of the
//! game's window, the game shows the chat's rows, however long ago the last arrived, as a
//! player who wants to read back over it looks there (`People::show`).
//!
//! Only where the pointer is is asked, each time round the bridge's loop: no button and no
//! movement is read, and nothing is taken from the emulator.

use crate::text::ChatSize;

/// The game's picture, which the emulator draws as large as its window holds, in the middle.
const PICTURE_WIDTH: f64 = 320.0;
const PICTURE_HEIGHT: f64 = 240.0;
/// Where the ROM's chat is in the picture, with a little room around it: from the left edge to
/// past its box's right side, and from above its sixth row to the bottom, in each size of text,
/// as `TrollEngine/Multiplayer/people.c` lays it out.
const CHAT_RIGHT: [f64; 2] = [227.0, 275.0];
const CHAT_TOP_FROM_BOTTOM: [f64; 2] = [125.0, 215.0];
/// The chat box a linked recompiled game draws in sm64coopdx's measures (the fork's
/// `src/lua/lua_overlay.cpp`): 600 by 400 of its units at the lower left, a unit being a pixel
/// of a window 1080 high, and half as large again in large text.
const GAME_CHAT_WIDTH: f64 = 600.0 * PICTURE_HEIGHT / 1080.0;
const GAME_CHAT_HEIGHT: f64 = 400.0 * PICTURE_HEIGHT / 1080.0;
const GAME_CHAT_LARGE: f64 = 1.5;

/// Which chat is drawn, and so where the pointer finds it: the ROM's, or the one a recompiled
/// game linked to the session draws itself; each in its size of text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chat {
    Rom(ChatSize),
    Game(ChatSize),
}

impl Chat {
    /// How far right and how far up from its lower left corner the chat reaches, in the game's
    /// pixels.
    fn reach(self) -> (f64, f64) {
        match self {
            Self::Rom(size) => {
                let index = usize::from(size == ChatSize::Large);
                let right = CHAT_RIGHT.get(index).copied().unwrap_or_default();
                let top = CHAT_TOP_FROM_BOTTOM.get(index).copied().unwrap_or_default();
                (right, top)
            }
            Self::Game(size) => {
                let scale = if size == ChatSize::Large {
                    GAME_CHAT_LARGE
                } else {
                    1.0
                };
                (GAME_CHAT_WIDTH * scale, GAME_CHAT_HEIGHT * scale)
            }
        }
    }
}

/// Whether the point (`x`, `y`) of a window's inside, `width` by `height`, falls on the
/// chat's corner of the game's picture.
#[must_use]
pub fn is_over_chat(width: i32, height: i32, x: i32, y: i32, chat: Chat) -> bool {
    if width <= 0 || height <= 0 {
        return false;
    }
    let (width, height) = (f64::from(width), f64::from(height));
    let scale = (width / PICTURE_WIDTH).min(height / PICTURE_HEIGHT);
    let left = match chat {
        Chat::Rom(_) => (width - PICTURE_WIDTH * scale) / 2.0,
        // The recompiled game fills a wide window and draws its chat at the window's own edge.
        Chat::Game(_) => 0.0,
    };
    let top = (height - PICTURE_HEIGHT * scale) / 2.0;
    let across = (f64::from(x) - left) / scale;
    let up = PICTURE_HEIGHT - (f64::from(y) - top) / scale;
    let (right, chat_top) = chat.reach();
    (0.0..=right).contains(&across) && (0.0..=chat_top).contains(&up)
}

/// How often the pointer is looked at: often enough to seem at once, and not at every turn of
/// the bridge's loop, as it takes several calls to the system.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_millis(100);

#[cfg(windows)]
pub use system::WindowsPointer as SystemPointer;
#[cfg(target_os = "linux")]
pub use system::X11Pointer as SystemPointer;

#[cfg(target_os = "linux")]
mod system {
    use super::{Chat, LOOK_EVERY, is_over_chat};
    use crate::x11::Display;
    use std::time::Instant;
    use x11rb::protocol::xproto::ConnectionExt as _;

    /// How many windows deep the game's is looked for under the pointer: under a window
    /// manager's frame, or two.
    const DEEPEST: usize = 8;

    /// The pointer over the windows of one emulator, as the X server says.
    #[derive(Debug)]
    pub struct X11Pointer {
        display: Display,
        /// The emulator's process: only its windows count.
        pid: u32,
        /// What was found when the pointer was last looked at, and when.
        last: Option<(bool, Instant)>,
    }

    impl X11Pointer {
        /// The pointer, over the game in process `pid`, if there is an X server to ask.
        #[must_use]
        pub fn open(pid: u32) -> Option<Self> {
            Some(Self {
                display: Display::open()?,
                pid,
                last: None,
            })
        }

        /// Whether the pointer rests on the chat's corner of the emulator's game window, as of
        /// a moment ago at most.
        pub fn is_over_chat(&mut self, chat: Chat, now: Instant) -> bool {
            match self.last {
                Some((over, at)) if now.saturating_duration_since(at) < LOOK_EVERY => over,
                _ => {
                    let over = self.look(chat).unwrap_or(false);
                    self.last = Some((over, now));
                    over
                }
            }
        }

        /// Follows the windows under the pointer down from the screen's root to the first that
        /// is the game's, and asks where in it the pointer is. Only a window shown on the
        /// screen is ever under it, so a minimized one is not.
        fn look(&self, chat: Chat) -> Option<bool> {
            let mut window = self.display.pointer(self.display.root)?.child;
            for _ in 0..DEEPEST {
                if window == 0 {
                    return Some(false);
                }
                let pointer = self.display.pointer(window)?;
                if self.display.process_of(window) == Some(self.pid) {
                    let inside = self
                        .display
                        .connection
                        .get_geometry(window)
                        .ok()?
                        .reply()
                        .ok()?;
                    return Some(is_over_chat(
                        i32::from(inside.width),
                        i32::from(inside.height),
                        i32::from(pointer.win_x),
                        i32::from(pointer.win_y),
                        chat,
                    ));
                }
                window = pointer.child;
            }
            Some(false)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::X11Pointer;
        use crate::pointer::Chat;
        use crate::text::ChatSize;
        use std::time::{Duration, Instant};

        #[test]
        #[ignore = "needs an X server with XTest, as under xvfb-run"]
        fn the_pointer_over_the_games_window_is_found_on_its_chat_or_not()
        -> Result<(), Box<dyn std::error::Error>> {
            use x11rb::COPY_DEPTH_FROM_PARENT;
            use x11rb::connection::Connection as _;
            use x11rb::protocol::xproto::{
                ConnectionExt as _, CreateWindowAux, MOTION_NOTIFY_EVENT, WindowClass,
            };
            use x11rb::protocol::xtest::ConnectionExt as _;

            let (connection, screen) = x11rb::connect(None)?;
            let root = connection
                .setup()
                .roots
                .get(screen)
                .ok_or("no screen")?
                .root;
            let window = connection.generate_id()?;
            connection.create_window(
                COPY_DEPTH_FROM_PARENT,
                window,
                root,
                0,
                0,
                640,
                480,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new(),
            )?;
            connection.map_window(window)?;
            let move_to = |x: i16, y: i16| -> Result<(), Box<dyn std::error::Error>> {
                connection.xtest_fake_input(MOTION_NOTIFY_EVENT, 0, 0, root, x, y, 0)?;
                connection.get_input_focus()?.reply()?;
                Ok(())
            };
            // The game's process is this test's own, which made the window.
            let mut pointer = X11Pointer::open(std::process::id()).ok_or("no X server")?;
            let now = Instant::now();
            move_to(40, 460)?;
            let chat = Chat::Rom(ChatSize::Normal);
            assert!(pointer.is_over_chat(chat, now));
            move_to(40, 100)?;
            let later = now + Duration::from_secs(1);
            assert!(!pointer.is_over_chat(chat, later), "the HUD");
            Ok(())
        }
    }
}

#[cfg(windows)]
mod system {
    use super::{Chat, LOOK_EVERY, is_over_chat};
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetClientRect, GetCursorPos, GetWindowThreadProcessId, IsIconic,
        WindowFromPoint,
    };

    /// The pointer over the windows of one emulator.
    #[derive(Debug)]
    pub struct WindowsPointer {
        /// The emulator's process: only its windows count.
        pid: u32,
        /// What was found when the pointer was last looked at, and when.
        last: Option<(bool, Instant)>,
    }

    impl WindowsPointer {
        /// The pointer, over the game in process `pid`. Windows always has one to ask.
        #[must_use]
        pub const fn open(pid: u32) -> Option<Self> {
            Some(Self { pid, last: None })
        }

        /// Whether the pointer rests on the chat's corner of the emulator's game window, as of
        /// a moment ago at most.
        pub fn is_over_chat(&mut self, chat: Chat, now: Instant) -> bool {
            match self.last {
                Some((over, at)) if now.saturating_duration_since(at) < LOOK_EVERY => over,
                _ => {
                    let over = self.look(chat);
                    self.last = Some((over, now));
                    over
                }
            }
        }

        fn look(&self, chat: Chat) -> bool {
            let mut point = POINT { x: 0, y: 0 };
            // SAFETY: `point` is valid for one write.
            if unsafe { GetCursorPos(&raw mut point) } == 0 {
                return false;
            }
            // SAFETY: takes the point by value.
            let under = unsafe { WindowFromPoint(point) };
            if under.is_null() {
                return false;
            }
            // SAFETY: takes no pointers; a window closed since is answered with null.
            let window = unsafe { GetAncestor(under, GA_ROOT) };
            let mut pid = 0;
            // SAFETY: `pid` is valid for one write; a window that is null or closed is no
            // thread.
            let thread = unsafe { GetWindowThreadProcessId(window, &raw mut pid) };
            // SAFETY: takes no pointers.
            if thread == 0 || pid != self.pid || unsafe { IsIconic(window) } != 0 {
                return false;
            }
            let mut inside = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            // SAFETY: `inside` is valid for one write.
            if unsafe { GetClientRect(window, &raw mut inside) } == 0 {
                return false;
            }
            // SAFETY: `point` is valid for one read and one write.
            if unsafe { ScreenToClient(window, &raw mut point) } == 0 {
                return false;
            }
            is_over_chat(inside.right, inside.bottom, point.x, point.y, chat)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CHAT_RIGHT, CHAT_TOP_FROM_BOTTOM, Chat, is_over_chat};
    use crate::layout::len;
    use crate::text::ChatSize;

    /// The corner the pointer shows the chat in holds all of the box the ROM draws it in, as
    /// `Multiplayer/mailbox.h` lays it out, in each size of text: as wide as its widest row and
    /// as high as its shown rows over the row being typed.
    #[test]
    fn the_roms_chat_box_is_inside_its_corner() {
        let widths = [len::CHAT_ROW_PIXELS, 2 * len::CHAT_ROW_PIXELS_LARGE];
        for (twice, width) in widths.into_iter().enumerate() {
            let right = len::CHAT_LEFT + width + len::CHAT_SIDE;
            let first_row = len::CHAT_DRAFT_BOTTOM
                + (len::CELL_HEIGHT << twice)
                + len::CHAT_PAD
                + len::CHAT_GAP;
            let top = first_row + len::CHAT_SHOWN_MOST * (len::LINE_HEIGHT << twice);
            let whole = |pixels: usize| f64::from(u32::try_from(pixels).unwrap_or(u32::MAX));
            let corner = (CHAT_RIGHT.get(twice), CHAT_TOP_FROM_BOTTOM.get(twice));
            let (Some(&corner_right), Some(&corner_top)) = corner else {
                unreachable!("a corner for each size")
            };
            assert!(corner_right >= whole(right), "right, size {twice}");
            assert!(corner_top >= whole(top), "top, size {twice}");
        }
    }

    #[test]
    fn the_chat_is_the_lower_left_of_the_picture_however_the_window_is_shaped() {
        let normal = Chat::Rom(ChatSize::Normal);
        // A window the picture fills: 2 window pixels to one of the game's.
        assert!(is_over_chat(640, 480, 40, 460, normal));
        assert!(is_over_chat(640, 480, 400, 300, normal));
        assert!(
            !is_over_chat(640, 480, 500, 460, normal),
            "the camera's mark"
        );
        assert!(!is_over_chat(640, 480, 40, 100, normal), "the HUD");
        // A wide window has the picture in the middle, with bars at its sides.
        assert!(!is_over_chat(1280, 480, 100, 460, normal), "the bar");
        assert!(is_over_chat(1280, 480, 360, 460, normal));
        // Large text reaches higher and further right.
        assert!(!is_over_chat(640, 480, 40, 150, normal));
        let large = Chat::Rom(ChatSize::Large);
        assert!(is_over_chat(640, 480, 40, 150, large));
        assert!(is_over_chat(640, 480, 520, 460, large));
        assert!(!is_over_chat(0, 0, 0, 0, normal));
    }

    #[test]
    fn a_game_that_draws_the_chat_is_over_its_box_alone() {
        // sm64coopdx's box: 600 by 400 of a window 1080 high, so about 133 by 89 of the
        // game's pixels, 266 by 178 here.
        let normal = Chat::Game(ChatSize::Normal);
        assert!(is_over_chat(640, 480, 40, 460, normal));
        assert!(is_over_chat(640, 480, 260, 310, normal));
        assert!(
            !is_over_chat(640, 480, 300, 460, normal),
            "right of the box, where the ROM's chat reaches"
        );
        assert!(
            !is_over_chat(640, 480, 40, 280, normal),
            "above the box, where the ROM's chat reaches"
        );
        // In a wide window it is at the window's own left edge, not the picture's.
        assert!(is_over_chat(1280, 480, 40, 460, normal));
        assert!(!is_over_chat(1280, 480, 360, 460, normal));
        // Large text has a box half as large again: 400 by 267 here.
        let large = Chat::Game(ChatSize::Large);
        assert!(is_over_chat(640, 480, 380, 460, large));
        assert!(is_over_chat(640, 480, 40, 230, large));
        assert!(!is_over_chat(640, 480, 420, 460, large));
        assert!(!is_over_chat(640, 480, 40, 200, large));
    }
}
