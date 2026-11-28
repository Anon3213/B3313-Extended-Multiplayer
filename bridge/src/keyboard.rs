//! The PC's keyboard, as the chat reads it while the game's window is in front.
//!
//! The game cannot read a keyboard: the emulator gives it only the keys bound to its
//! controller. So the bridge reads the keyboard for it, and as little of it as will do: only
//! while the emulator's window has the keyboard, only the keys that open the chat and the one
//! that shows or hides the minimap until the chat opens, and the typing keys only while a line
//! is open. It asks the system, Windows or the X server, which of those keys are down each time
//! round its loop. It installs no hook, so no key pressed in another program ever passes
//! through here.
//!
//! Reading a key does not take it from the emulator: the emulator still acts on a hotkey
//! bound to it (the panel turns those on typing keys off in a game it starts) and still gives
//! the game a key bound to its controller, which the game ignores while a line is open
//! (`mp_read_pads` in `TrollEngine/Multiplayer/people.c`).

use crate::typing::Key;
use std::time::{Duration, Instant};

/// How long a key is held before it repeats, and how often it does from then on.
const REPEAT_DELAY: Duration = Duration::from_millis(450);
const REPEAT_INTERVAL: Duration = Duration::from_millis(40);
/// The longest the keys still held as the chat closes are waited on.
const SETTLE_LIMIT: Duration = Duration::from_secs(2);

/// One more than the highest key code, on Windows and in X11 alike.
const KEY_CODES: usize = 256;

/// Windows' codes for keys, which its backend reads by and tests press.
#[cfg(any(windows, test))]
mod windows_codes {
    use std::sync::LazyLock;

    /// The keys that edit a line; `Keys::typed` says what any key types.
    pub const BACKSPACE: u16 = 0x08;
    pub const ENTER: u16 = 0x0D;
    pub const ESCAPE: u16 = 0x1B;
    const SPACE: u16 = 0x20;
    /// The keys that scroll the open chat, and bring back the lines sent before.
    pub const PAGE_UP: u16 = 0x21;
    pub const PAGE_DOWN: u16 = 0x22;
    pub const ARROW_UP: u16 = 0x26;
    pub const ARROW_DOWN: u16 = 0x28;

    /// The keys watched while a line is open: those that edit it or scroll the chat, and
    /// every key that types a character on one keyboard layout or another. These are the
    /// space, the digits, the letters, the number pad, and the keys for marks, which differ by
    /// layout.
    pub static TYPING_KEYS: LazyLock<Vec<u16>> = LazyLock::new(|| {
        [
            BACKSPACE, ENTER, ESCAPE, SPACE, PAGE_UP, PAGE_DOWN, ARROW_UP, ARROW_DOWN,
        ]
        .into_iter()
        .chain(0x30..=0x39)
        .chain(0x41..=0x5A)
        .chain(0x60..=0x6F)
        // 0xC1 and 0xC2 are Brazilian ABNT2's /? key and its number pad's dot.
        .chain(0xBA..=0xC2)
        .chain(0xDB..=0xDF)
        .chain([0xE2])
        .collect()
    });
}

/// The keyboard as the system reports it. Apart from tests, this is `SystemKeys`.
pub trait Keys {
    /// Looks at the keyboard once for the questions that follow, where the system is best
    /// asked all at once.
    fn look(&mut self) {}
    /// The keys watched while a line is open: those that edit it or scroll the chat, and each
    /// key that types a character.
    fn typing_keys(&self) -> &[u16];
    /// Whether the game's window has the keyboard.
    fn has_focus(&self) -> bool;
    /// Whether `key` is down, or was pressed and let go since it was last asked about.
    fn is_down(&self, key: u16) -> bool;
    /// What pressing `key` does to a line now, with Shift, Caps Lock and the like as they are:
    /// a character, or one of the keys that edit. Nothing for a key that types nothing, or
    /// one pressed as a shortcut.
    fn typed(&self, key: u16) -> Option<Key>;
    /// The key that types `character`, alone or with Shift, if the keyboard has one.
    fn key_for(&self, character: char) -> Option<u16>;
}

/// Turns the keys' states into the keys pressed for the chat, and for the minimap.
#[derive(Debug)]
pub struct Keyboard<K> {
    keys: K,
    /// The character whose key opens the chat, if the player types in the game.
    opener: Option<char>,
    /// The character whose key shows or hides the minimap, if any does.
    map_key: Option<char>,
    /// Whether each key was down when it was last looked at.
    down: [bool; KEY_CODES],
    /// Whether a line was open at the last poll, if the window had the keyboard then.
    watching: Option<bool>,
    /// The key being held that repeats, and when it next does.
    repeat: Option<(u16, Instant)>,
    /// The keys that were down when the chat closed and have not been let go since, and when
    /// to stop waiting for them.
    settling: Vec<u16>,
    settle_until: Option<Instant>,
}

impl<K: Keys> Keyboard<K> {
    /// A reader of `keys` for a chat that the key typing `opener` opens, or none for a player
    /// who does not type in the game, and the slash then opens nothing either.
    pub const fn new(keys: K, opener: Option<char>) -> Self {
        Self {
            keys,
            opener,
            map_key: None,
            down: [false; KEY_CODES],
            watching: None,
            repeat: None,
            settling: Vec::new(),
            settle_until: None,
        }
    }

    /// Has the key typing `key` show and hide the minimap while the chat is closed. The chat's
    /// key comes first, should the two be the same.
    #[must_use]
    pub const fn with_map_key(mut self, key: Option<char>) -> Self {
        self.map_key = key;
        self
    }

    /// Has the next `poll` take nothing for a press: after a while in which the keys were
    /// not looked at, as while joining a server again, a key pressed then was for something
    /// else, and the system still reports it as pressed since the last look.
    pub fn look_afresh(&mut self) {
        self.watching = None;
        self.repeat = None;
    }

    /// The keys pressed for the chat since the last poll, in the order of their codes; `open`
    /// says whether a line is being typed.
    ///
    /// While none is, only the keys that open the chat are looked at. A key held down types
    /// again and again, as it does anywhere. A key that was already down when the chat opened
    /// or closed, or when the window came to the front, was pressed for something else, and
    /// types nothing until it is pressed again.
    pub fn poll(&mut self, open: bool, now: Instant) -> Vec<Key> {
        self.keys.look();
        if !self.keys.has_focus() {
            // What is typed into another window is not the chat's to see, or to wait on.
            self.watching = None;
            self.repeat = None;
            self.settling.clear();
            return Vec::new();
        }
        let was_watching = self.watching.replace(open);
        let is_same_watch = was_watching == Some(open);
        if was_watching == Some(true) && !open {
            self.settling = self
                .keys
                .typing_keys()
                .iter()
                .copied()
                .filter(|&key| self.keys.is_down(key))
                .collect();
            self.settle_until = Some(now + SETTLE_LIMIT);
        }
        self.settling.retain(|&key| self.keys.is_down(key));

        let watched: Vec<u16> = if open {
            self.keys.typing_keys().to_vec()
        } else {
            self.openers()
        };
        let mut pressed = Vec::new();
        for key in watched {
            let is_down = self.keys.is_down(key);
            let Some(was_down) = self.down.get_mut(usize::from(key)) else {
                continue;
            };
            let was_down = std::mem::replace(was_down, is_down);
            if is_down
                && !was_down
                && is_same_watch
                && let Some(typed) = self.press(key, open)
            {
                pressed.push(typed);
                self.repeat = Some((key, now + REPEAT_DELAY));
            }
        }
        pressed.extend(self.repeated(open, now));
        pressed
    }

    /// Whether the game's window had the keyboard at the last poll. A line cannot be typed
    /// while it has not, so one that is open then is best given up.
    #[must_use]
    pub const fn has_keyboard(&self) -> bool {
        self.watching.is_some()
    }

    /// Whether a key held as the chat closed is still down, so the game is not yet to see the
    /// keys: the Enter that sent a line is also the game's Start button, on many a keyboard.
    #[must_use]
    pub fn is_settling(&self, now: Instant) -> bool {
        !self.settling.is_empty() && self.settle_until.is_some_and(|until| now < until)
    }

    /// The keys watched while the chat is closed: the opener's and the slash's, which open it,
    /// and the minimap's.
    fn openers(&self) -> Vec<u16> {
        let slash = self.opener.map(|_| '/');
        let mut keys: Vec<u16> = [self.opener, slash, self.map_key]
            .into_iter()
            .flatten()
            .filter_map(|character| self.keys.key_for(character))
            .collect();
        keys.sort_unstable();
        keys.dedup();
        keys
    }

    /// What `key`, just pressed, is to the chat.
    fn press(&self, key: u16, open: bool) -> Option<Key> {
        let typed = self.keys.typed(key)?;
        if open {
            return Some(typed);
        }
        let Key::Character(character) = typed else {
            return None;
        };
        // By the character, or by the key that types it on a Latin layout: with a Russian one,
        // the T key types another letter, and the chat would never open.
        let is = |named: Option<char>| {
            named.is_some_and(|named| {
                named.eq_ignore_ascii_case(&character) || self.keys.key_for(named) == Some(key)
            })
        };
        if is(self.opener) {
            Some(Key::Chat)
        } else if character == '/' && self.opener.is_some() {
            Some(Key::Command)
        } else if is(self.map_key) {
            Some(Key::Map)
        } else {
            None
        }
    }

    /// The held key's repeat, if it is due; only a line being typed has one.
    fn repeated(&mut self, open: bool, now: Instant) -> Option<Key> {
        let (key, due) = self.repeat?;
        let is_held = self.down.get(usize::from(key)).is_some_and(|&down| down);
        if !open || !is_held {
            self.repeat = None;
            return None;
        }
        if now < due {
            return None;
        }
        self.repeat = Some((key, now + REPEAT_INTERVAL));
        self.keys.typed(key)
    }
}

#[cfg(windows)]
pub use system::WindowsKeys as SystemKeys;
#[cfg(target_os = "linux")]
pub use system::X11Keys as SystemKeys;

#[cfg(windows)]
mod system {
    use super::windows_codes::{
        ARROW_DOWN, ARROW_UP, BACKSPACE, ENTER, ESCAPE, PAGE_DOWN, PAGE_UP, TYPING_KEYS,
    };
    use super::{KEY_CODES, Keys};
    use crate::typing::Key;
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
            // With Ctrl, Alt or the Windows key, a key is a shortcut: the emulator's, as
            // Alt+Enter is, or Windows' own. Ctrl and Alt together are AltGr, which types.
            if is_held(VK_CONTROL) != is_held(VK_MENU) || is_held(VK_LWIN) || is_held(VK_RWIN) {
                return None;
            }
            match key {
                BACKSPACE => Some(Key::Backspace),
                ENTER => Some(Key::Enter),
                ESCAPE => Some(Key::Escape),
                PAGE_UP => Some(Key::PageUp),
                PAGE_DOWN => Some(Key::PageDown),
                ARROW_UP => Some(Key::Up),
                ARROW_DOWN => Some(Key::Down),
                _ => self.character(key).map(Key::Character),
            }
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
}

#[cfg(target_os = "linux")]
mod system {
    use super::Keys;
    use crate::typing::Key;
    use crate::x11::Display;
    use std::ops::RangeInclusive;
    use x11rb::connection::Connection as _;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{
        ChangeWindowAttributesAux, ConnectionExt as _, EventMask, Window,
    };

    /// X11's names (keysyms) for the keys that edit a line.
    const BACKSPACE: u32 = 0xff08;
    const RETURN: u32 = 0xff0d;
    const KEYPAD_ENTER: u32 = 0xff8d;
    const ESCAPE: u32 = 0xff1b;
    const PAGE_UP: u32 = 0xff55;
    const PAGE_DOWN: u32 = 0xff56;
    const UP: u32 = 0xff52;
    const DOWN: u32 = 0xff54;
    /// And for the keys that are modifiers, as the modifier map holds them.
    const NUM_LOCK: u32 = 0xff7f;
    /// `AltGr`, which chooses a key's third level, by either of its names.
    const LEVEL3: [u32; 2] = [0xfe03, 0xff7e];
    /// Alt and Meta, left and right.
    const ALT: [u32; 4] = [0xffe9, 0xffea, 0xffe7, 0xffe8];
    /// Super and Hyper, the keys with the system's logo, left and right.
    const SUPER: [u32; 4] = [0xffeb, 0xffec, 0xffed, 0xffee];
    /// The keypad's keys, whose second level Num Lock chooses.
    const KEYPAD: RangeInclusive<u32> = 0xff80..=0xffbd;
    /// The modifiers X11 always has where they are: Shift, Caps Lock and Control.
    const SHIFT: u16 = 1;
    const LOCK: u16 = 1 << 1;
    const CONTROL: u16 = 1 << 2;
    /// How many keysyms of a key are looked at: its first two groups' two levels, and the
    /// first group's third and fourth, `AltGr`'s.
    const LOOKED_AT: usize = 6;

    /// The modifiers that choose a key's level, as the X server's masks.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    struct Levels {
        num_lock: u16,
        level3: u16,
    }

    /// The character a key types, from its keysyms as the core protocol lists them (the first
    /// group's two levels, the second's, then the first's third and fourth) and the state of
    /// the modifiers, whose bits 13 and 14 are the group, as the X server gives them.
    fn character(keysyms: &[u32], state: u16, levels: Levels) -> Option<char> {
        let group = usize::from(state >> 13 & 3);
        let column = if state & levels.level3 != 0 && group == 0 {
            4
        } else {
            group * 2
        };
        // A group with nothing on this key types what the first does, as X has it.
        let column = if keysyms.get(column).is_some_and(|&keysym| keysym != 0) {
            column
        } else {
            0
        };
        let first = keysyms.get(column).copied().unwrap_or(0);
        let second = keysyms
            .get(column + 1)
            .copied()
            .filter(|&keysym| keysym != 0);
        let shifted = state & SHIFT != 0;
        let is_second = if second.is_some_and(|keysym| KEYPAD.contains(&keysym)) {
            shifted != (state & levels.num_lock != 0)
        } else {
            let capitals = state & LOCK != 0 && keysym_char(first).is_some_and(char::is_lowercase);
            shifted != capitals
        };
        match (is_second, second) {
            (true, Some(second)) => keysym_char(second),
            // A letter alone on its key has its capital as its second level.
            (true, None) => keysym_char(first)?.to_uppercase().next(),
            (false, _) => keysym_char(first),
        }
    }

    /// The character a keysym stands for, if it is one: Latin-1's are their own code, the
    /// rest of Unicode's are theirs plus `0x0100_0000`, and the keypad's have names of their
    /// own. A dead key, waiting for its letter, is its accent as it stands alone, as Windows
    /// gives it: the chat has no accented letters to join it to, and on US-International ' and
    /// " are dead keys, which nothing else would type.
    fn keysym_char(keysym: u32) -> Option<char> {
        match keysym {
            0x20..=0x7e | 0xa0..=0xff => char::from_u32(keysym),
            0x0100_00a0..=0x0110_ffff => char::from_u32(keysym - 0x0100_0000),
            0xff80 => Some(' '),
            0xffaa..=0xffaf | 0xffb0..=0xffb9 | 0xffbd => char::from_u32(keysym - 0xff80),
            0xfe50 => Some('`'),
            0xfe51 => Some('\''),
            0xfe52 => Some('^'),
            0xfe53 => Some('~'),
            0xfe57 => Some('"'),
            _ => None,
        }
    }

    /// The keyboard of the X server, for the chat of the game in one emulator.
    #[derive(Debug)]
    pub struct X11Keys {
        display: Display,
        /// The emulator's process: only its window's keys are read.
        pid: u32,
        /// The keyboard's mapping: `per_key` keysyms for each key from `first`.
        keysyms: Vec<u32>,
        per_key: usize,
        first: u8,
        levels: Levels,
        /// The modifiers of Alt and the system's key, with which a key is a shortcut.
        shortcuts: u16,
        typing: Vec<u16>,
        /// The last window seen with the keyboard, and whether it was the game's.
        last_window: Option<(Window, bool)>,
        /// The game's window whose key presses are sent here.
        listening: Option<Window>,
        /// As of the last `look`: whether the game's window had the keyboard, the keys down,
        /// one bit each, the modifiers and group, and each key pressed since the look before,
        /// with the modifiers and group it was pressed with.
        focused: bool,
        down: [u8; 32],
        state: u16,
        tapped: Vec<(u8, u16)>,
    }

    impl X11Keys {
        /// The keyboard, for the game in process `pid`, if there is an X server to ask.
        #[must_use]
        pub fn open(pid: u32) -> Option<Self> {
            let display = Display::open()?;
            let setup = display.connection.setup();
            let (first, last) = (setup.min_keycode, setup.max_keycode);
            let count = last.checked_sub(first)?.checked_add(1)?;
            let mapping = display
                .connection
                .get_keyboard_mapping(first, count)
                .ok()?
                .reply()
                .ok()?;
            let modifiers = display
                .connection
                .get_modifier_mapping()
                .ok()?
                .reply()
                .ok()?;
            let mut keys = Self {
                display,
                pid,
                keysyms: mapping.keysyms,
                per_key: usize::from(mapping.keysyms_per_keycode),
                first,
                levels: Levels::default(),
                shortcuts: CONTROL,
                typing: Vec::new(),
                last_window: None,
                listening: None,
                focused: false,
                down: [0; 32],
                state: 0,
                tapped: Vec::new(),
            };
            let per_modifier = usize::from(modifiers.keycodes_per_modifier()).max(1);
            for (modifier, keys_of_it) in modifiers.keycodes.chunks(per_modifier).enumerate() {
                let Some(mask) = u32::try_from(modifier)
                    .ok()
                    .and_then(|m| 1_u16.checked_shl(m))
                else {
                    continue;
                };
                for &key in keys_of_it.iter().filter(|&&key| key != 0) {
                    let names = keys.keysyms_of(u16::from(key));
                    let has = |wanted: &[u32]| names.iter().any(|name| wanted.contains(name));
                    let (num_lock, level3) = (has(&[NUM_LOCK]), has(&LEVEL3));
                    let shortcut = has(&ALT) || has(&SUPER);
                    let mask_if = |is: bool| if is { mask } else { 0 };
                    keys.levels.num_lock |= mask_if(num_lock);
                    keys.levels.level3 |= mask_if(level3);
                    keys.shortcuts |= mask_if(shortcut);
                }
            }
            keys.typing = (first..=last)
                .map(u16::from)
                .filter(|&key| keys.types_or_edits(key))
                .collect();
            Some(keys)
        }

        /// The keysyms of `key` that are looked at.
        fn keysyms_of(&self, key: u16) -> &[u32] {
            let Some(index) = usize::from(key).checked_sub(usize::from(self.first)) else {
                return &[];
            };
            let start = index * self.per_key;
            let end = start + self.per_key.min(LOOKED_AT);
            self.keysyms.get(start..end).unwrap_or_default()
        }

        /// Whether `key` edits a line or types something into one.
        fn types_or_edits(&self, key: u16) -> bool {
            let keysyms = self.keysyms_of(key);
            keysyms.first().copied().and_then(editing).is_some()
                || keysyms.iter().any(|&keysym| keysym_char(keysym).is_some())
        }

        /// Whether `window`, which has the keyboard, is the game's.
        fn is_games(&mut self, window: Window) -> bool {
            match self.last_window {
                Some((last, is_game)) if last == window => is_game,
                _ => {
                    let is_game = self.display.process_of(window) == Some(self.pid);
                    self.last_window = Some((window, is_game));
                    is_game
                }
            }
        }

        /// Asks for the key presses sent to the game's `window`, and to the windows inside it,
        /// one of which may be where they go: the X server sends each to every program that
        /// asks for those of the window it goes to. Only that window's: no key pressed in
        /// another reaches this program.
        fn listen_to(&mut self, window: Window) {
            let connection = &self.display.connection;
            let inside = connection
                .query_tree(window)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .map_or_default(|tree| tree.children);
            let presses = ChangeWindowAttributesAux::new().event_mask(EventMask::KEY_PRESS);
            for each in std::iter::once(window).chain(inside) {
                let _ = connection.change_window_attributes(each, &presses);
            }
            let _ = connection.flush();
            self.listening = Some(window);
        }

        /// The modifiers and group as `key` was pressed, if it was since the last look, as a
        /// key tapped between two looks is up again by the second; else as they are.
        fn state_for(&self, key: u16) -> u16 {
            self.tapped
                .iter()
                .find(|&&(tapped, _)| u16::from(tapped) == key)
                .map_or(self.state, |&(_, state)| state)
        }
    }

    /// What an editing key does to a line, by its keysym.
    const fn editing(keysym: u32) -> Option<Key> {
        match keysym {
            BACKSPACE => Some(Key::Backspace),
            RETURN | KEYPAD_ENTER => Some(Key::Enter),
            ESCAPE => Some(Key::Escape),
            PAGE_UP => Some(Key::PageUp),
            PAGE_DOWN => Some(Key::PageDown),
            UP => Some(Key::Up),
            DOWN => Some(Key::Down),
            _ => None,
        }
    }

    impl Keys for X11Keys {
        fn look(&mut self) {
            let active = self.display.active_window();
            self.focused = active.is_some_and(|window| self.is_games(window));
            self.tapped.clear();
            while let Ok(Some(event)) = self.display.connection.poll_for_event() {
                if let Event::KeyPress(press) = event
                    && self.focused
                {
                    self.tapped.push((press.detail, u16::from(press.state)));
                }
            }
            let Some(window) = active.filter(|_| self.focused) else {
                return;
            };
            if self.listening != Some(window) {
                self.listen_to(window);
            }
            let connection = &self.display.connection;
            if let Some(keymap) = connection.query_keymap().ok().and_then(|c| c.reply().ok()) {
                self.down = keymap.keys;
            }
            if let Some(pointer) = self.display.pointer(self.display.root) {
                self.state = u16::from(pointer.mask);
            }
        }

        fn typing_keys(&self) -> &[u16] {
            &self.typing
        }

        fn has_focus(&self) -> bool {
            self.focused
        }

        fn is_down(&self, key: u16) -> bool {
            let (byte, bit) = (usize::from(key / 8), key % 8);
            self.down.get(byte).is_some_and(|byte| byte >> bit & 1 != 0)
                || self
                    .tapped
                    .iter()
                    .any(|&(tapped, _)| u16::from(tapped) == key)
        }

        fn typed(&self, key: u16) -> Option<Key> {
            let state = self.state_for(key);
            // With Control, Alt or the system's key, a key is a shortcut: the emulator's, as
            // Alt+Enter is, or the desktop's. AltGr, which types, is a modifier of its own.
            if state & self.shortcuts != 0 {
                return None;
            }
            let keysyms = self.keysyms_of(key);
            match keysyms.first().copied().and_then(editing) {
                Some(edit) => Some(edit),
                None => character(keysyms, state, self.levels).map(Key::Character),
            }
        }

        fn key_for(&self, character: char) -> Option<u16> {
            let group = usize::from(self.state >> 13 & 3) * 2;
            let found = self.typing.iter().copied().find(|&key| {
                let keysyms = self.keysyms_of(key);
                [group, group + 1, 0, 1].iter().any(|&column| {
                    keysyms.get(column).copied().and_then(keysym_char) == Some(character)
                })
            });
            // With a layout of another alphabet alone, no key types a Latin letter: the key
            // where a US keyboard has it, as Windows takes it.
            found.or_else(|| us_key(character))
        }
    }

    /// The key a US keyboard types `character` with, a Latin letter or a digit, by its X11
    /// code: evdev's, which every Linux keyboard has, the kernel's key code plus 8.
    fn us_key(character: char) -> Option<u16> {
        // The kernel's codes of A to Z, and of 1 to 9 and then 0.
        const LETTERS: [u16; 26] = [
            30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47,
            17, 45, 21, 44,
        ];
        let index = |first: char| {
            let offset = u32::from(character.to_ascii_lowercase()) - u32::from(first);
            usize::try_from(offset).ok()
        };
        let code = match character.to_ascii_lowercase() {
            'a'..='z' => LETTERS.get(index('a')?).copied()?,
            '0' => 11,
            '1'..='9' => u16::try_from(index('1')?).ok()? + 2,
            _ => return None,
        };
        Some(code + 8)
    }

    #[cfg(test)]
    mod tests {
        use super::{Levels, character, keysym_char, us_key};

        #[test]
        fn a_latin_letter_or_digit_has_its_us_keys_code() {
            // evdev's codes, as `xev` shows them.
            assert_eq!(us_key('t'), Some(28));
            assert_eq!(us_key('A'), Some(38));
            assert_eq!(us_key('m'), Some(58));
            assert_eq!(us_key('1'), Some(10));
            assert_eq!(us_key('0'), Some(19));
            assert_eq!(us_key('/'), None);
        }

        const NONE: Levels = Levels {
            num_lock: 1 << 4,
            level3: 1 << 7,
        };
        const SHIFT: u16 = 1;
        const LOCK: u16 = 2;
        const NUM_LOCK: u16 = 1 << 4;
        const ALT_GR: u16 = 1 << 7;
        const SECOND_GROUP: u16 = 1 << 13;

        #[test]
        fn a_key_types_by_shift_caps_lock_altgr_and_the_layout_chosen() {
            // German Q: q, Q, the same in a second group, then @ and Ω on AltGr.
            let q = [0x71, 0x51, 0x71, 0x51, 0x40, 0x07a9];
            assert_eq!(character(&q, 0, NONE), Some('q'));
            assert_eq!(character(&q, SHIFT, NONE), Some('Q'));
            assert_eq!(character(&q, LOCK, NONE), Some('Q'));
            assert_eq!(character(&q, LOCK | SHIFT, NONE), Some('q'));
            assert_eq!(character(&q, ALT_GR, NONE), Some('@'));
            // A US and Russian keyboard's key: q, and й in the second layout.
            let q_and_short_i = [0x71, 0x51, 0x0100_0439, 0x0100_0419];
            assert_eq!(character(&q_and_short_i, SECOND_GROUP, NONE), Some('й'));
            assert_eq!(
                character(&q_and_short_i, SECOND_GROUP | SHIFT, NONE),
                Some('Й')
            );
        }

        #[test]
        fn caps_lock_leaves_marks_alone_and_a_lone_letter_has_its_capital() {
            // German 7: 7, and / with Shift, which Caps Lock does not change.
            let seven = [0x37, 0x2f, 0x37, 0x2f, 0x7b];
            assert_eq!(character(&seven, LOCK, NONE), Some('7'));
            assert_eq!(character(&seven, SHIFT, NONE), Some('/'));
            assert_eq!(character(&[0xe9], SHIFT, NONE), Some('É'));
        }

        #[test]
        fn the_keypad_types_digits_with_num_lock_and_moves_without() {
            let one = [0xff9c, 0xffb1];
            assert_eq!(character(&one, NUM_LOCK, NONE), Some('1'));
            assert_eq!(character(&one, 0, NONE), None, "End types nothing");
            assert_eq!(character(&one, NUM_LOCK | SHIFT, NONE), None);
        }

        /// Presses or lets go of `key` on the X server, as a person at its keyboard would.
        fn press(
            connection: &impl x11rb::connection::Connection,
            key: u16,
            down: bool,
        ) -> Result<(), Box<dyn std::error::Error>> {
            use x11rb::protocol::xproto::{ConnectionExt as _, KEY_PRESS_EVENT, KEY_RELEASE_EVENT};
            use x11rb::protocol::xtest::ConnectionExt as _;
            let kind = if down {
                KEY_PRESS_EVENT
            } else {
                KEY_RELEASE_EVENT
            };
            connection.xtest_fake_input(kind, u8::try_from(key)?, 0, 0, 0, 0, 0)?;
            // A round trip, so the server has taken the press before it is asked about.
            connection.get_input_focus()?.reply()?;
            Ok(())
        }

        #[test]
        #[ignore = "needs an X server with XTest, as under xvfb-run"]
        fn keys_pressed_in_the_games_window_are_read_and_others_are_not()
        -> Result<(), Box<dyn std::error::Error>> {
            use super::X11Keys;
            use crate::keyboard::{Keyboard, Keys as _};
            use crate::typing::Key;
            use std::time::Instant;
            use x11rb::COPY_DEPTH_FROM_PARENT;
            use x11rb::connection::Connection as _;
            use x11rb::protocol::xproto::{
                AtomEnum, ConnectionExt as _, CreateWindowAux, InputFocus, PropMode, WindowClass,
            };
            use x11rb::wrapper::ConnectionExt as _;

            let (connection, screen) = x11rb::connect(None)?;
            let root = connection
                .setup()
                .roots
                .get(screen)
                .ok_or("no screen")?
                .root;
            // The game's window, made by this test's process, which is the game's here; no
            // window manager runs, so the test says which window is active, as one would.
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
            let active = connection
                .intern_atom(false, b"_NET_ACTIVE_WINDOW")?
                .reply()?
                .atom;
            let make_active = |window: u32| {
                connection.change_property32(
                    PropMode::REPLACE,
                    root,
                    active,
                    AtomEnum::WINDOW,
                    &[window],
                )
            };
            make_active(window)?;
            // Where the X server sends keys, which a window manager would also set.
            connection.set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME)?;
            connection.flush()?;

            let keys = X11Keys::open(std::process::id()).ok_or("no X server")?;
            let [t, h, i] = ['t', 'h', 'i'].map(|character| keys.key_for(character));
            let (Some(t), Some(h), Some(i)) = (t, h, i) else {
                return Err("the keyboard has no t, h or i".into());
            };
            let shift = (8..=255_u16)
                .find(|&key| keys.keysyms_of(key).first() == Some(&0xffe1))
                .ok_or("the keyboard has no Shift")?;
            let mut keyboard = Keyboard::new(keys, Some('t'));
            let now = Instant::now();

            assert_eq!(keyboard.poll(false, now), []);
            press(&connection, t, true)?;
            assert_eq!(keyboard.poll(false, now), [Key::Chat]);
            press(&connection, t, false)?;

            // Keys tapped, down and up again, between two looks, as a quick typist's are.
            assert_eq!(keyboard.poll(true, now), []);
            press(&connection, h, true)?;
            press(&connection, h, false)?;
            assert_eq!(keyboard.poll(true, now), [Key::Character('h')]);
            press(&connection, shift, true)?;
            press(&connection, i, true)?;
            press(&connection, i, false)?;
            press(&connection, shift, false)?;
            assert_eq!(keyboard.poll(true, now), [Key::Character('I')]);

            // Another window has the keyboard: nothing typed there is read.
            make_active(root)?;
            connection.flush()?;
            press(&connection, t, true)?;
            let elsewhere = keyboard.poll(false, now);
            press(&connection, t, false)?;
            assert_eq!(elsewhere, []);
            Ok(())
        }

        #[test]
        fn keysyms_stand_for_their_characters() {
            assert_eq!(keysym_char(0x61), Some('a'));
            assert_eq!(keysym_char(0xfc), Some('ü'));
            assert_eq!(keysym_char(0x0100_20ac), Some('€'));
            assert_eq!(keysym_char(0xffab), Some('+'));
            assert_eq!(keysym_char(0xffb5), Some('5'));
            // A dead key types its accent alone: on US-International, ' and ".
            assert_eq!(keysym_char(0xfe51), Some('\''), "a dead acute accent");
            assert_eq!(keysym_char(0xfe57), Some('"'), "a dead diaeresis");
            assert_eq!(keysym_char(0xfe60), None, "a dead key of no ASCII accent");
            assert_eq!(keysym_char(0xff0d), None, "Return");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::windows_codes::{BACKSPACE, ENTER, TYPING_KEYS};
    use super::{Keyboard, Keys, REPEAT_DELAY, REPEAT_INTERVAL, SETTLE_LIMIT};
    use crate::typing::Key;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeSet;
    use std::time::Instant;

    const T: u16 = 0x54;
    const W: u16 = 0x57;
    const SEVEN: u16 = 0x37;
    const SLASH: u16 = 0xBF;
    const SHIFT: u16 = 0x10;

    /// A keyboard a test presses the keys of: letters and digits type themselves, and the
    /// slash is on its own key, or on Shift and 7 as German keyboards have it.
    #[derive(Default)]
    struct FakeKeys {
        unfocused: Cell<bool>,
        down: RefCell<BTreeSet<u16>>,
        german: bool,
        /// Its letter keys type Cyrillic letters, as a Russian layout's do.
        russian: bool,
    }

    impl FakeKeys {
        fn hold(&self, key: u16) {
            self.down.borrow_mut().insert(key);
        }

        fn release(&self, key: u16) {
            self.down.borrow_mut().remove(&key);
        }
    }

    impl Keys for &FakeKeys {
        fn typing_keys(&self) -> &[u16] {
            &TYPING_KEYS
        }

        fn has_focus(&self) -> bool {
            !self.unfocused.get()
        }

        fn is_down(&self, key: u16) -> bool {
            self.down.borrow().contains(&key)
        }

        fn typed(&self, key: u16) -> Option<Key> {
            let shifted = self.is_down(SHIFT);
            match key {
                BACKSPACE => Some(Key::Backspace),
                ENTER => Some(Key::Enter),
                SEVEN if self.german && shifted => Some(Key::Character('/')),
                SLASH if !self.german => Some(Key::Character('/')),
                0x41..=0x5A if self.russian => {
                    char::from_u32(0x430 + u32::from(key - 0x41)).map(Key::Character)
                }
                0x30..=0x39 | 0x41..=0x5A => {
                    let character = char::from(u8::try_from(key).ok()?);
                    Some(Key::Character(if shifted {
                        character
                    } else {
                        character.to_ascii_lowercase()
                    }))
                }
                _ => None,
            }
        }

        fn key_for(&self, character: char) -> Option<u16> {
            match character {
                '/' if self.german => Some(SEVEN),
                '/' => Some(SLASH),
                _ => u16::try_from(u32::from(character.to_ascii_uppercase())).ok(),
            }
        }
    }

    #[test]
    fn only_the_opening_keys_are_read_until_the_chat_opens() {
        let keys = FakeKeys::default();
        let mut keyboard = Keyboard::new(&keys, Some('t'));
        let now = Instant::now();
        assert_eq!(keyboard.poll(false, now), []);

        // Played with, not typed: no key but the chat's own says anything.
        keys.hold(W);
        assert_eq!(keyboard.poll(false, now), []);
        keys.hold(T);
        assert_eq!(keyboard.poll(false, now), [Key::Chat]);
        // Held, it opens the chat once.
        assert_eq!(keyboard.poll(false, now), []);
        keys.release(T);
        keys.hold(SLASH);
        assert_eq!(keyboard.poll(false, now), [Key::Command]);
    }

    #[test]
    fn the_map_key_toggles_while_the_chat_is_closed_and_types_while_it_is_open() {
        const M: u16 = 0x4D;
        let keys = FakeKeys::default();
        let mut keyboard = Keyboard::new(&keys, Some('t')).with_map_key(Some('m'));
        let now = Instant::now();
        assert_eq!(keyboard.poll(false, now), []);
        keys.hold(M);
        assert_eq!(keyboard.poll(false, now), [Key::Map]);
        // Held, it does not repeat.
        assert_eq!(keyboard.poll(false, now), []);
        keys.release(M);
        assert_eq!(keyboard.poll(true, now), []);
        keys.hold(M);
        assert_eq!(keyboard.poll(true, now), [Key::Character('m')]);

        // With the chat turned off, the map key is still read, and neither T nor the slash
        // opens anything.
        let keys = FakeKeys::default();
        let mut keyboard = Keyboard::new(&keys, None).with_map_key(Some('m'));
        assert_eq!(keyboard.poll(false, now), []);
        for key in [T, SLASH, M] {
            keys.hold(key);
        }
        assert_eq!(keyboard.poll(false, now), [Key::Map]);
    }

    #[test]
    fn the_chats_key_opens_it_on_a_layout_of_another_alphabet() {
        let keys = FakeKeys {
            russian: true,
            ..FakeKeys::default()
        };
        let mut keyboard = Keyboard::new(&keys, Some('t'));
        let now = Instant::now();
        assert_eq!(keyboard.poll(false, now), []);
        // The T key types another letter here, and is still the chat's key.
        keys.hold(T);
        assert_eq!(keyboard.poll(false, now), [Key::Chat]);
        keys.release(T);
        assert_eq!(keyboard.poll(true, now), []);
        keys.hold(T);
        assert_eq!(keyboard.poll(true, now), [Key::Character('у')]);
    }

    #[test]
    fn a_key_pressed_while_the_keys_were_not_looked_at_opens_nothing() {
        let keys = FakeKeys::default();
        let mut keyboard = Keyboard::new(&keys, Some('t'));
        let now = Instant::now();
        assert_eq!(keyboard.poll(false, now), []);

        // Pressed while the bridge was joining its server again, and still seen as pressed.
        keys.hold(T);
        keyboard.look_afresh();
        assert_eq!(keyboard.poll(false, now), []);
        // Pressed again, it is the player's.
        keys.release(T);
        assert_eq!(keyboard.poll(false, now), []);
        keys.hold(T);
        assert_eq!(keyboard.poll(false, now), [Key::Chat]);
    }

    #[test]
    fn the_slash_opens_the_chat_wherever_the_keyboard_has_it() {
        let keys = FakeKeys {
            german: true,
            ..FakeKeys::default()
        };
        let mut keyboard = Keyboard::new(&keys, Some('t'));
        let now = Instant::now();
        keyboard.poll(false, now);

        // A 7 is a 7, and with Shift it is the slash.
        keys.hold(SEVEN);
        assert_eq!(keyboard.poll(false, now), []);
        keys.release(SEVEN);
        keyboard.poll(false, now);
        keys.hold(SHIFT);
        keys.hold(SEVEN);
        assert_eq!(keyboard.poll(false, now), [Key::Command]);
    }

    #[test]
    fn keys_held_as_the_chat_opens_type_nothing_until_pressed_again() {
        let keys = FakeKeys::default();
        let mut keyboard = Keyboard::new(&keys, Some('t'));
        let now = Instant::now();
        keyboard.poll(false, now);
        // Running forward, the player opens the chat.
        keys.hold(W);
        keys.hold(T);
        assert_eq!(keyboard.poll(false, now), [Key::Chat]);

        assert_eq!(keyboard.poll(true, now), []);
        // Neither repeats, for all that both stay down.
        assert_eq!(keyboard.poll(true, now + REPEAT_DELAY * 2), []);
        keys.release(W);
        keys.release(T);
        keyboard.poll(true, now);
        keys.hold(W);
        assert_eq!(keyboard.poll(true, now), [Key::Character('w')]);
        keys.hold(T);
        assert_eq!(keyboard.poll(true, now), [Key::Character('t')]);
    }

    #[test]
    fn a_held_key_repeats_after_a_pause_and_stops_when_let_go() {
        let keys = FakeKeys::default();
        let mut keyboard = Keyboard::new(&keys, Some('t'));
        let start = Instant::now();
        keyboard.poll(true, start);

        keys.hold(BACKSPACE);
        assert_eq!(keyboard.poll(true, start), [Key::Backspace]);
        assert_eq!(keyboard.poll(true, start + REPEAT_DELAY / 2), []);
        let first = start + REPEAT_DELAY;
        assert_eq!(keyboard.poll(true, first), [Key::Backspace]);
        assert_eq!(keyboard.poll(true, first), []);
        assert_eq!(
            keyboard.poll(true, first + REPEAT_INTERVAL),
            [Key::Backspace]
        );

        keys.release(BACKSPACE);
        assert_eq!(keyboard.poll(true, first + REPEAT_INTERVAL * 5), []);
    }

    #[test]
    fn nothing_is_read_while_another_window_has_the_keyboard() {
        let keys = FakeKeys::default();
        let mut keyboard = Keyboard::new(&keys, Some('t'));
        let now = Instant::now();
        keyboard.poll(true, now);

        assert!(keyboard.has_keyboard());

        // Typed into another program.
        keys.unfocused.set(true);
        keys.hold(W);
        assert_eq!(keyboard.poll(true, now), []);
        assert!(!keyboard.has_keyboard());
        // Still down when the game's window comes back: not typed here either.
        keys.unfocused.set(false);
        assert_eq!(keyboard.poll(true, now), []);
        keys.release(W);
        keyboard.poll(true, now);
        keys.hold(W);
        assert_eq!(keyboard.poll(true, now), [Key::Character('w')]);
    }

    #[test]
    fn the_keys_held_as_the_chat_closes_are_waited_on_and_no_others() {
        let keys = FakeKeys::default();
        let mut keyboard = Keyboard::new(&keys, Some('t'));
        let start = Instant::now();
        keyboard.poll(true, start);
        assert!(!keyboard.is_settling(start));

        keys.hold(ENTER);
        assert_eq!(keyboard.poll(true, start), [Key::Enter]);
        // The line is sent and the chat closed, with Enter still down.
        keyboard.poll(false, start);
        assert!(keyboard.is_settling(start));
        // A key pressed since is the game's, and does not prolong the wait.
        keys.hold(W);
        keyboard.poll(false, start);
        keys.release(ENTER);
        keyboard.poll(false, start);
        assert!(!keyboard.is_settling(start));

        // One never let go is not waited on for ever.
        keyboard.poll(true, start);
        keys.hold(ENTER);
        keyboard.poll(true, start);
        keyboard.poll(false, start);
        assert!(keyboard.is_settling(start));
        assert!(!keyboard.is_settling(start + SETTLE_LIMIT));
    }
}
