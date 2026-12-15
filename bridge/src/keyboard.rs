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

#[cfg(target_os = "linux")]
mod linux;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::X11Keys as SystemKeys;
#[cfg(windows)]
pub use windows::WindowsKeys as SystemKeys;

use crate::typing::{Key, Reach};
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
    pub const TAB: u16 = 0x09;
    const SPACE: u16 = 0x20;
    /// The keys that scroll the open chat, and bring back the lines sent before.
    pub const PAGE_UP: u16 = 0x21;
    pub const PAGE_DOWN: u16 = 0x22;
    pub const ARROW_UP: u16 = 0x26;
    pub const ARROW_DOWN: u16 = 0x28;
    /// The keys that move the cursor and delete, and A, which Ctrl turns into select all.
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const ARROW_LEFT: u16 = 0x25;
    pub const ARROW_RIGHT: u16 = 0x27;
    pub const DELETE: u16 = 0x2E;
    #[cfg(windows)]
    pub const LETTER_A: u16 = 0x41;

    /// The keys watched while a line is open: those that edit it or scroll the chat, and
    /// every key that types a character on one keyboard layout or another. These are the
    /// space, the digits, the letters, the number pad, and the keys for marks, which differ by
    /// layout.
    pub static TYPING_KEYS: LazyLock<Vec<u16>> = LazyLock::new(|| {
        [
            BACKSPACE,
            TAB,
            ENTER,
            ESCAPE,
            SPACE,
            PAGE_UP,
            PAGE_DOWN,
            END,
            HOME,
            ARROW_LEFT,
            ARROW_UP,
            ARROW_RIGHT,
            ARROW_DOWN,
            DELETE,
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
    /// a character, or one of the keys that edit (`modified` says how Ctrl and Shift change
    /// them). Nothing for a key that types nothing, or one pressed as a shortcut: with Ctrl, a
    /// letter types nothing, and only A and the keys that edit and move are the chat's; with
    /// Alt or the system's key, nothing is.
    fn typed(&self, key: u16) -> Option<Key>;
    /// The key that types `character`, alone or with Shift, if the keyboard has one.
    fn key_for(&self, character: char) -> Option<u16>;
}

/// What an editing key that was read plain becomes with Ctrl and Shift held: Ctrl takes a
/// word where the key takes a character, and Shift selects as the cursor moves. Which keys
/// Ctrl may go with is `takes_ctrl`'s.
pub(crate) const fn modified(key: Key, ctrl: bool, shift: bool) -> Key {
    match key {
        Key::Backspace if ctrl => Key::WordBackspace,
        Key::Delete if ctrl => Key::WordDelete,
        Key::Move { to, .. } => {
            let to = match (to, ctrl) {
                (Reach::Left, true) => Reach::WordLeft,
                (Reach::Right, true) => Reach::WordRight,
                (to, _) => to,
            };
            Key::Move { to, select: shift }
        }
        key => key,
    }
}

/// Whether `key` is one of those Ctrl may go with in the chat: the keys that edit a line and
/// move the cursor in it.
pub(crate) const fn takes_ctrl(key: Key) -> bool {
    matches!(key, Key::Backspace | Key::Delete | Key::Move { .. })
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
