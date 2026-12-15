use super::{Keys, modified, takes_ctrl};
use crate::typing::{Key, Reach};
use crate::x11::Display;
use std::ops::RangeInclusive;
use x11rb::connection::Connection as _;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{ChangeWindowAttributesAux, ConnectionExt as _, EventMask, Window};

/// X11's names (keysyms) for the keys that edit a line.
const BACKSPACE: u32 = 0xff08;
const RETURN: u32 = 0xff0d;
const KEYPAD_ENTER: u32 = 0xff8d;
const ESCAPE: u32 = 0xff1b;
const PAGE_UP: u32 = 0xff55;
const PAGE_DOWN: u32 = 0xff56;
const UP: u32 = 0xff52;
const DOWN: u32 = 0xff54;
const TAB: u32 = 0xff09;
const LEFT: u32 = 0xff51;
const RIGHT: u32 = 0xff53;
const HOME: u32 = 0xff50;
const END: u32 = 0xff57;
const DELETE: u32 = 0xffff;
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
            shortcuts: 0,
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

    /// Whether `key` is the A key: by its letter, or where a US keyboard has it, as a layout
    /// of another alphabet leaves no Latin A.
    fn is_letter_a(&self, key: u16) -> bool {
        self.keysyms_of(key)
            .first()
            .is_some_and(|&keysym| keysym == 0x61 || keysym == 0x41)
            || us_key('a') == Some(key)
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
        TAB => Some(Key::Tab),
        RETURN | KEYPAD_ENTER => Some(Key::Enter),
        ESCAPE => Some(Key::Escape),
        PAGE_UP => Some(Key::PageUp),
        PAGE_DOWN => Some(Key::PageDown),
        UP => Some(Key::Up),
        DOWN => Some(Key::Down),
        DELETE => Some(Key::Delete),
        LEFT => Some(Key::Move {
            to: Reach::Left,
            select: false,
        }),
        RIGHT => Some(Key::Move {
            to: Reach::Right,
            select: false,
        }),
        HOME => Some(Key::Move {
            to: Reach::Start,
            select: false,
        }),
        END => Some(Key::Move {
            to: Reach::End,
            select: false,
        }),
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
        // With Alt or the system's key, a key is a shortcut: the emulator's, as Alt+Enter is,
        // or the desktop's. AltGr, which types, is a modifier of its own.
        if state & self.shortcuts != 0 {
            return None;
        }
        let (ctrl, shift) = (state & CONTROL != 0, state & SHIFT != 0);
        let keysyms = self.keysyms_of(key);
        match keysyms.first().copied().and_then(editing) {
            Some(plain) if ctrl && !takes_ctrl(plain) => None,
            Some(plain) => Some(modified(plain, ctrl, shift)),
            // With Control a letter is a shortcut, which types nothing; only A selects all.
            None if ctrl => (!shift && self.is_letter_a(key)).then_some(Key::SelectAll),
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
        30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17,
        45, 21, 44,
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
