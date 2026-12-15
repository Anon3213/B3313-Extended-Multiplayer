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

#[test]
fn the_keys_that_move_and_delete_take_ctrl_for_a_word_and_shift_to_select() {
    use super::{modified, takes_ctrl};
    use crate::typing::Reach;
    let go = |to, select| Key::Move { to, select };
    let left = go(Reach::Left, false);
    assert_eq!(modified(left, false, false), left);
    assert_eq!(modified(left, true, false), go(Reach::WordLeft, false));
    assert_eq!(modified(left, true, true), go(Reach::WordLeft, true));
    assert_eq!(
        modified(go(Reach::End, false), false, true),
        go(Reach::End, true)
    );
    assert_eq!(modified(Key::Backspace, true, false), Key::WordBackspace);
    assert_eq!(modified(Key::Delete, true, true), Key::WordDelete);
    assert_eq!(modified(Key::Backspace, false, true), Key::Backspace);
    assert!(takes_ctrl(Key::Delete) && takes_ctrl(left));
    // Ctrl with any other key is a shortcut, which the chat leaves alone.
    for key in [
        Key::Enter,
        Key::Escape,
        Key::Tab,
        Key::Up,
        Key::PageUp,
        Key::Character('a'),
    ] {
        assert!(!takes_ctrl(key), "{key:?}");
    }
}
