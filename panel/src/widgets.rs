//! The panel's building blocks: buttons, cards, badges and stat tiles, styled by the theme.

mod button;
mod headings;
mod scroll;
mod stat;
#[cfg(test)]
mod tests;
mod tooltip;

pub use button::{Button, Tone};
pub use headings::{COLUMN_HANDLE_WIDTH, ColumnAction, column_handle, sort_heading};
pub use scroll::{SCROLL_LINE, ScrollKey};
pub use stat::{Stat, Trend, stat_tile};
pub use tooltip::{Tip, TooltipDuration, dismiss_tooltips, follow_tooltips};

use crate::icons::{IconName, icon};
use crate::system;
use crate::theme::{Theme, scaled};
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, ClickEvent, DispatchPhase, Div, ElementId,
    FontWeight, Hsla, MouseDownEvent, SharedString, Stateful, StyleRefinement, Window, div,
    prelude::*,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Eases out: quick at first, settling gently, as things coming to rest do.
pub fn ease_out(delta: f32) -> f32 {
    1.0 - (1.0 - delta).powi(3)
}

/// `element` changed by `animator` over `duration`, from 0 to 1, starting the first time it is
/// drawn with this `id`; a new id starts it again. Drawn at the end at once if the system's
/// animations are off (`system::animations_on`).
pub fn animate<E: IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    duration: Duration,
    animator: impl Fn(E, f32) -> E + 'static,
) -> AnyElement {
    if system::animations_on() {
        element
            .with_animation(id, Animation::new(duration).with_easing(ease_out), animator)
            .into_any_element()
    } else {
        animator(element, 1.0).into_any_element()
    }
}

/// Whether the last input was a key rather than a mouse button. Focus outlines show only then,
/// as browsers' `:focus-visible` does: someone moving with Tab needs to see where they are,
/// while a click already shows it, and an outline left on a clicked button looks stuck.
/// One per process, as there is one window, so any element can ask without a context.
static KEYBOARD_NAVIGATION: AtomicBool = AtomicBool::new(false);

/// Notes a key pressed, showing focus outlines from then on. Keys reach this before anything
/// handles them, whatever has focus: a window's own key listeners hear only keys meant for
/// the focused element and what contains it. Registered once, as the panel starts.
pub fn notice_keyboard_navigation(cx: &mut App) -> gpui::Subscription {
    cx.intercept_keystrokes(|_, window, _| {
        if !KEYBOARD_NAVIGATION.swap(true, Ordering::Relaxed) {
            window.refresh();
        }
    })
}

/// Notes a mouse button pressed, hiding focus outlines until the next key. Mouse events reach
/// the window's listeners wherever the mouse is. Called as the window paints.
pub fn track_mouse_navigation(window: &mut Window) {
    window.on_mouse_event(|_: &MouseDownEvent, phase, window, _| {
        if phase == DispatchPhase::Capture && KEYBOARD_NAVIGATION.swap(false, Ordering::Relaxed) {
            window.refresh();
        }
    });
}

/// A focus outline that shows only while keys are being used; see `KEYBOARD_NAVIGATION`.
/// Use it rather than GPUI's `focus` for anything clickable.
pub trait FocusRing: InteractiveElement + Sized {
    #[must_use]
    fn focus_ring(self, style: impl FnOnce(StyleRefinement) -> StyleRefinement) -> Self {
        if KEYBOARD_NAVIGATION.load(Ordering::Relaxed) {
            self.focus(style)
        } else {
            self
        }
    }
}

impl<E: InteractiveElement> FocusRing for E {}

/// Text kept to one line, with "…" where it is cut for want of room.
pub trait OneLine: Styled + Sized {
    /// Use this, not GPUI's `truncate`, which turns wrapping off: GPUI measures unwrapped
    /// text once, before it knows the room there is, and so never cuts it. Text that may
    /// wrap is measured again, and one line of it is all that is kept.
    #[must_use]
    fn one_line(self) -> Self {
        self.line_clamp(1).text_ellipsis()
    }
}

impl<E: Styled> OneLine for E {}

/// An on/off switch with its label and an explanation, the whole row pressable.
pub fn switch(
    theme: &Theme,
    id: impl Into<ElementId>,
    label: &str,
    detail: &str,
    on: bool,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (track, knob_side) = if on {
        (theme.accent, true)
    } else {
        (theme.border, false)
    };
    let knob = div().size(scaled(14.)).rounded_full().bg(if on {
        theme.on_accent
    } else {
        theme.text_muted
    });
    let accent = theme.accent;
    div()
        .id(id.into())
        .flex()
        .items_center()
        .gap_4()
        .py_2()
        .px_2()
        // Lined up with the card's heading; the padding is only for the hover background.
        .mx(scaled(-9.))
        .rounded_md()
        .border_1()
        .border_color(gpui::transparent_black())
        .tab_index(0)
        .cursor_pointer()
        .hover(|style| style.bg(theme.surface_sunken))
        .focus_ring(move |style| style.border_color(accent))
        .on_click(toggle)
        .child(
            // The text wraps rather than pushing the switch past the card's edge.
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .text_size(scaled(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(label.to_owned()),
                )
                .child(
                    div()
                        .text_size(scaled(12.))
                        .text_color(theme.text_muted)
                        .child(detail.to_owned()),
                ),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .when(knob_side, Div::justify_end)
                .w(scaled(36.))
                .h(scaled(20.))
                .px(scaled(3.))
                .rounded_full()
                .bg(track)
                .child(knob),
        )
        .into_any_element()
}

/// A raised area that groups related content.
pub fn card(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border)
        .rounded_lg()
}

/// A card's heading, with what it is for beneath.
pub fn card_header(theme: &Theme, title: &str, detail: Option<&str>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(
            div()
                .text_size(scaled(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(title.to_owned()),
        )
        .children(detail.map(|detail| {
            div()
                .text_size(scaled(13.))
                .text_color(theme.text_muted)
                .child(detail.to_owned())
        }))
}

/// A field's or a group's name, above what it names.
pub fn label(theme: &Theme, text: &str) -> Div {
    div()
        .text_size(scaled(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text)
        .child(text.to_owned())
}

/// A line of explanation beneath a field or a group.
pub fn hint(theme: &Theme, text: &str) -> Div {
    div()
        .text_size(scaled(12.))
        .text_color(theme.text_muted)
        .child(text.to_owned())
}

/// A square icon button `size` across: a panel's chevron and Remove, and the buttons at the
/// sidebar's foot.
pub fn icon_button(
    theme: &Theme,
    id: impl Into<ElementId>,
    glyph: IconName,
    size: f32,
) -> Stateful<Div> {
    let accent = theme.accent;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(scaled(size))
        .rounded_md()
        .border_1()
        .border_color(gpui::transparent_black())
        .tab_index(0)
        .cursor_pointer()
        .hover(|style| style.bg(theme.hover))
        .focus_ring(move |style| style.border_color(accent))
        .child(icon(glyph, 16., theme.text_muted))
}

/// A small rounded label, such as a count or a state.
pub fn badge(text: impl Into<SharedString>, color: Hsla, background: Hsla) -> Div {
    div()
        .flex_none()
        .px_2()
        .py(scaled(1.))
        .rounded_full()
        .bg(background)
        .text_color(color)
        .text_size(scaled(12.))
        .font_weight(FontWeight::MEDIUM)
        .child(text.into())
}

/// A round dot, as for a server's state.
pub fn dot(color: Hsla) -> Div {
    div().flex_none().size(scaled(8.)).rounded_full().bg(color)
}

/// A notice across a view, such as settings that wait for a restart.
pub fn banner(color: Hsla, background: Hsla, glyph: IconName, text: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_4()
        .py_3()
        .rounded_lg()
        .bg(background)
        .text_color(color)
        .text_size(scaled(13.))
        .child(icon(glyph, 16., color))
        // Wraps rather than pushing buttons beside it out of the banner.
        .child(div().flex_1().min_w_0().child(text))
}
