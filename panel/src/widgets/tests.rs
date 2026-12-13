use super::ScrollKey;
use gpui::{KeyDownEvent, Keystroke, px};

fn pressed(keys: &str) -> Option<ScrollKey> {
    let keystroke = Keystroke::parse(keys).unwrap_or_else(|_| unreachable!("the test's own keys"));
    ScrollKey::pressed(&KeyDownEvent {
        keystroke,
        is_held: false,
    })
}

#[test]
fn only_the_scrolling_keys_pressed_by_themselves_scroll() {
    assert_eq!(pressed("up"), Some(ScrollKey::Up));
    assert_eq!(pressed("down"), Some(ScrollKey::Down));
    assert_eq!(pressed("pageup"), Some(ScrollKey::PageUp));
    assert_eq!(pressed("pagedown"), Some(ScrollKey::PageDown));
    // A page takes the keys no text field or button has a use for, and not the arrows.
    let for_pages = |key: &str| pressed(key).is_some_and(ScrollKey::is_for_pages);
    assert!(
        ["pageup", "pagedown", "home", "end"]
            .into_iter()
            .all(for_pages)
    );
    assert!(!for_pages("up") && !for_pages("down"));
    assert_eq!(pressed("home"), Some(ScrollKey::Home));
    assert_eq!(pressed("end"), Some(ScrollKey::End));
    // Tab moves on, letters are nothing here, and a held Ctrl makes another command.
    for other in ["tab", "a", "ctrl-end", "shift-up", "alt-down"] {
        assert_eq!(pressed(other), None, "{other}");
    }
}

#[test]
fn keys_scroll_a_list_by_lines_and_pages_and_stop_at_its_ends() {
    // A list 100 tall with 400 more out of view, so from 0 at its start to -400 at its
    // end, and lines of 30.
    let after = |key: ScrollKey, offset: f32| {
        f32::from(key.scroll(px(offset), px(400.), px(100.), px(30.)))
    };
    let near = |found: f32, expected: f32| (found - expected).abs() < 0.01;
    assert!(near(after(ScrollKey::Down, 0.), -30.));
    assert!(near(after(ScrollKey::Up, -90.), -60.));
    // A page is the view less a line.
    assert!(near(after(ScrollKey::PageDown, 0.), -70.));
    assert!(near(after(ScrollKey::PageUp, -200.), -130.));
    assert!(near(after(ScrollKey::Home, -250.), 0.));
    assert!(near(after(ScrollKey::End, -10.), -400.));
    // Never past either end.
    assert!(near(after(ScrollKey::Up, -10.), 0.));
    assert!(near(after(ScrollKey::PageUp, -10.), 0.));
    assert!(near(after(ScrollKey::Down, -390.), -400.));
    assert!(near(after(ScrollKey::PageDown, -390.), -400.));
    // A list with nothing out of view stays where it is, whatever GPUI last measured.
    for key in [ScrollKey::Down, ScrollKey::PageDown, ScrollKey::End] {
        let offset = f32::from(key.scroll(px(0.), px(-4.), px(100.), px(30.)));
        assert!(near(offset, 0.), "{key:?}");
    }
    // A view shorter than a line still moves a line a page.
    let short = f32::from(ScrollKey::PageDown.scroll(px(0.), px(400.), px(20.), px(30.)));
    assert!(near(short, -30.));
}
