use super::windows_codes::{
    ARROW_DOWN, ARROW_LEFT, ARROW_RIGHT, ARROW_UP, BACKSPACE, DELETE, END, ENTER, ESCAPE, HOME,
    LETTER_A, PAGE_DOWN, PAGE_UP, TAB, TYPING_KEYS,
};
use super::{KEY_CODES, Keys, modified, takes_ctrl};
use crate::typing::{Key, Reach};
use std::mem::MaybeUninit;
use std::ptr;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, GetKeyboardLayout, HKL, MAPVK_VK_TO_VSC, MapVirtualKeyExW,
    ToUnicodeEx, VK_CAPITAL, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VkKeyScanExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, MSG, PM_NOREMOVE, PeekMessageW,
};

/// In a key's state as `ToUnicodeEx` takes it: the key is down, or, for a lock key, on.
const DOWN: u8 = 0x80;
const LOCKED: u8 = 0x01;
/// Has `ToUnicodeEx` leave the keyboard's own state alone, which it otherwise changes for
/// keys that put an accent on the next. Windows before 10 ignores it.
const KEEP_STATE: u32 = 0x4;

/// The keyboard of this PC, for the chat of the game in one emulator.
#[derive(Debug)]
pub struct WindowsKeys {
    /// The emulator's process: only its windows' keys are read.
    pid: u32,
}

impl WindowsKeys {
    /// The keyboard, for the game in process `pid`. Windows always has one to read.
    #[must_use]
    pub const fn open(pid: u32) -> Option<Self> {
        Some(Self { pid })
    }

    /// The thread of the window that has the keyboard, if the window is the emulator's.
    fn focused_thread(&self) -> Option<u32> {
        // SAFETY: takes no pointers.
        let window = unsafe { GetForegroundWindow() };
        let mut pid = 0;
        // SAFETY: `pid` is valid for one write. A window that is null, or has closed since
        // it was found, is reported as no thread.
        let thread = unsafe { GetWindowThreadProcessId(window, &raw mut pid) };
        (thread != 0 && pid == self.pid).then_some(thread)
    }

    /// The keyboard layout the emulator's window types with.
    fn layout(&self) -> Option<HKL> {
        let thread = self.focused_thread()?;
        // SAFETY: takes no pointers.
        Some(unsafe { GetKeyboardLayout(thread) })
    }

    /// The character `key` types now, if it types one the game can draw.
    fn character(&self, key: u16) -> Option<char> {
        let layout = self.layout()?;
        let mut state = [0_u8; KEY_CODES];
        for modifier in [VK_SHIFT, VK_CONTROL, VK_MENU] {
            if is_held(modifier)
                && let Some(held) = state.get_mut(usize::from(modifier))
            {
                *held = DOWN;
            }
        }
        if is_caps_lock_on()
            && let Some(lock) = state.get_mut(usize::from(VK_CAPITAL))
        {
            *lock = LOCKED;
        }
        // SAFETY: takes no pointers.
        let scan = unsafe { MapVirtualKeyExW(u32::from(key), MAPVK_VK_TO_VSC, layout) };
        let mut typed = [0_u16; 4];
        // SAFETY: `state` is the 256 bytes the call reads, and `typed` is valid for the 4
        // units it is told it may write.
        let count = unsafe {
            ToUnicodeEx(
                u32::from(key),
                scan,
                state.as_ptr(),
                typed.as_mut_ptr(),
                4,
                KEEP_STATE,
                layout,
            )
        };
        // One unit; or a dead key, an accent waiting for its letter, for which Windows writes
        // the accent as it stands alone: the chat has no accented letters to join it to,
        // and on US-International ' and " are dead keys, which nothing else would type.
        let unit = typed.first().filter(|_| count == 1 || count == -1)?;
        char::from_u32(u32::from(*unit))
    }
}

/// Whether `key` is down now.
fn is_held(key: u16) -> bool {
    // SAFETY: takes no pointers.
    let state = unsafe { GetAsyncKeyState(i32::from(key)) };
    state < 0
}

/// Whether Caps Lock is on. Windows keeps that for each thread, as of the last key message
/// the thread took, and this thread has no window to be sent any: asking marks its record
/// as due to be brought up to date, looking for a message does so, and then it is right.
fn is_caps_lock_on() -> bool {
    // SAFETY: takes no pointers.
    unsafe { GetKeyState(i32::from(VK_CAPITAL)) };
    let mut message = MaybeUninit::<MSG>::uninit();
    // SAFETY: `message` is valid for one write, and is not read: there is none to take,
    // and with PM_NOREMOVE one would be left where it is.
    unsafe { PeekMessageW(message.as_mut_ptr(), ptr::null_mut(), 0, 0, PM_NOREMOVE) };
    // SAFETY: takes no pointers.
    let state = unsafe { GetKeyState(i32::from(VK_CAPITAL)) };
    state & 1 != 0
}

impl Keys for WindowsKeys {
    fn typing_keys(&self) -> &[u16] {
        &TYPING_KEYS
    }

    fn has_focus(&self) -> bool {
        self.focused_thread().is_some()
    }

    fn is_down(&self, key: u16) -> bool {
        // SAFETY: takes no pointers.
        let state = unsafe { GetAsyncKeyState(i32::from(key)) };
        // The low bit is a press since the last call, which catches a key tapped and let
        // go between two polls. Another program asking clears it, so it is only a help.
        state < 0 || state & 1 != 0
    }

    fn typed(&self, key: u16) -> Option<Key> {
        // With Alt or the Windows key, a key is a shortcut: the emulator's, as Alt+Enter is,
        // or Windows' own. Ctrl and Alt together are AltGr, which types.
        let (ctrl, alt) = (is_held(VK_CONTROL), is_held(VK_MENU));
        if (alt && !ctrl) || is_held(VK_LWIN) || is_held(VK_RWIN) {
            return None;
        }
        let ctrl = ctrl && !alt;
        let shift = is_held(VK_SHIFT);
        let plain = match key {
            BACKSPACE => Key::Backspace,
            TAB => Key::Tab,
            ENTER => Key::Enter,
            ESCAPE => Key::Escape,
            PAGE_UP => Key::PageUp,
            PAGE_DOWN => Key::PageDown,
            ARROW_UP => Key::Up,
            ARROW_DOWN => Key::Down,
            ARROW_LEFT => Key::Move {
                to: Reach::Left,
                select: false,
            },
            ARROW_RIGHT => Key::Move {
                to: Reach::Right,
                select: false,
            },
            HOME => Key::Move {
                to: Reach::Start,
                select: false,
            },
            END => Key::Move {
                to: Reach::End,
                select: false,
            },
            DELETE => Key::Delete,
            // With Ctrl a letter is a shortcut, which types nothing; only A selects all.
            LETTER_A if ctrl => return (!shift).then_some(Key::SelectAll),
            _ if ctrl => return None,
            _ => return self.character(key).map(Key::Character),
        };
        if ctrl && !takes_ctrl(plain) {
            return None;
        }
        Some(modified(plain, ctrl, shift))
    }

    fn key_for(&self, character: char) -> Option<u16> {
        let layout = self.layout()?;
        let unit = u16::try_from(u32::from(character)).ok()?;
        // SAFETY: takes no pointers.
        let found = unsafe { VkKeyScanExW(unit, layout) };
        // The key's code in the low byte, and the Shift it needs in the high one, which
        // `typed` sees for itself; or -1 if no key types it, as with a layout of another
        // alphabet, where a Latin letter or a digit is the key of its own code, its capital.
        let [key, _] = found.to_le_bytes();
        if found == -1 {
            let capital = character.to_ascii_uppercase();
            return u16::try_from(u32::from(capital))
                .ok()
                .filter(|_| capital.is_ascii_alphanumeric());
        }
        Some(u16::from(key))
    }
}
