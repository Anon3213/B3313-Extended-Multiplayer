//! The keys that scroll a list or a page.

use gpui::{KeyDownEvent, Pixels, px};

/// A key that scrolls a list while the list has the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollKey {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

/// How far the Up and Down keys scroll a list, at 100%: a row of the Log.
pub const SCROLL_LINE: f32 = 30.;

impl ScrollKey {
    /// The scrolling `event` asks for, if its key is one of these, pressed by itself: with
    /// Ctrl, Shift or Alt it is some other command's.
    #[must_use]
    pub fn pressed(event: &KeyDownEvent) -> Option<Self> {
        if event.keystroke.modifiers.modified() {
            return None;
        }
        match event.keystroke.key.as_str() {
            "up" => Some(Self::Up),
            "down" => Some(Self::Down),
            "pageup" => Some(Self::PageUp),
            "pagedown" => Some(Self::PageDown),
            "home" => Some(Self::Home),
            "end" => Some(Self::End),
            _ => None,
        }
    }

    /// Whether the key scrolls the page in view from wherever the focus is. Up and Down do
    /// not: they scroll a list that has the focus, and elsewhere would move a page under
    /// someone who pressed them in a text field.
    #[must_use]
    pub const fn is_for_pages(self) -> bool {
        !matches!(self, Self::Up | Self::Down)
    }

    /// Where the key leaves a list that was at `offset`, as GPUI counts it: zero at the
    /// list's start, down to `-hidden` at its end, `hidden` being how much of it is out of a
    /// view `view` tall. A page is the view less a `line`, so the eye keeps its place.
    #[must_use]
    pub fn scroll(self, offset: Pixels, hidden: Pixels, view: Pixels, line: Pixels) -> Pixels {
        let end = -hidden.max(px(0.));
        let page = (view - line).max(line);
        let offset = match self {
            Self::Up => offset + line,
            Self::Down => offset - line,
            Self::PageUp => offset + page,
            Self::PageDown => offset - page,
            Self::Home => px(0.),
            Self::End => end,
        };
        offset.clamp(end, px(0.))
    }

    /// Scrolls the list `handle` tracks, as it was last drawn. `line` is how far Up and Down
    /// go.
    pub fn scroll_list(self, handle: &gpui::ScrollHandle, line: Pixels) {
        let offset = handle.offset();
        let hidden = handle.max_offset().height;
        let view = handle.bounds().size.height;
        handle.set_offset(gpui::point(
            offset.x,
            self.scroll(offset.y, hidden, view, line),
        ));
    }
}
