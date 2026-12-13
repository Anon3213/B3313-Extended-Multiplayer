//! A table's headings: sorting by a column, and the line that changes a column's width.

use super::{FocusRing as _, OneLine as _, Tip as _};
use crate::icons::{IconName, icon};
use crate::sort::SortOrder;
use crate::theme::{Theme, scaled};
use gpui::{
    AnyElement, App, ClickEvent, CursorStyle, Div, ElementId, KeyDownEvent, MouseButton, Pixels,
    SharedString, Window, div, prelude::*, px,
};
use std::rc::Rc;

/// A table heading that sorts by its column. The column sorted by shows its label in the
/// accent color with an arrow, up for ascending and down for descending; the tooltip says
/// what the column holds and what selecting does.
pub fn sort_heading(
    theme: &Theme,
    id: impl Into<ElementId>,
    label: &str,
    sorted: Option<SortOrder>,
    explain: &str,
    select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> gpui::Stateful<Div> {
    // No direction in words: GPUI builds a tooltip as the hover begins, so after a click it
    // would still name the old one. The arrow shows it.
    let action = if sorted.is_some() {
        "Sorted by this; select to reverse"
    } else {
        "Select to sort by this"
    }
    .to_owned();
    let tip = if explain.is_empty() {
        action
    } else {
        format!("{explain}\n{action}")
    };
    let accent = theme.accent;
    div()
        .id(id.into())
        .tip(tip, cx)
        .flex()
        .items_center()
        .gap_1()
        .min_w_0()
        .cursor_pointer()
        .tab_index(0)
        .rounded_sm()
        .border_1()
        .border_color(gpui::transparent_black())
        .focus_ring(move |style| style.border_color(accent))
        .when(sorted.is_some(), |heading| heading.text_color(theme.accent))
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            select(event, window, cx);
        })
        // In a column made narrow the words are cut short, and the arrow stays.
        .child(div().min_w_0().one_line().child(label.to_owned()))
        .children(sorted.map(|order| {
            let arrow = match order {
                SortOrder::Ascending => IconName::ArrowUp,
                SortOrder::Descending => IconName::ArrowDown,
            };
            div().flex_none().child(icon(arrow, 12., theme.accent))
        }))
}

/// The room the line at a column's right edge takes of its heading's cell, which the heading's
/// words keep clear of.
pub const COLUMN_HANDLE_WIDTH: f32 = 11.;

/// What the user does with the line between two columns' headings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColumnAction {
    /// Pressed with the mouse, here across the window, to be dragged.
    Grab(Pixels),
    /// Moved this far right, or left if negative, with the keyboard.
    Nudge(f32),
    /// Its column given its usual width back.
    Reset,
}

/// How far a key press moves a column's edge, in the panel's units.
const COLUMN_NUDGE: f32 = 8.;

/// The line at the right edge of a column's heading, between it and the next, which changes
/// the width of one of the two: dragged, or with the Left and Right keys while it has the
/// focus, and back to the usual width on a double click or Delete. It goes last in the
/// heading's cell, which must be `relative`, and shows while the mouse is over it, it has the
/// focus, or `active`, as while it is dragged. `name` tells the table's handles apart.
pub fn column_handle(
    theme: &Theme,
    name: impl Into<SharedString>,
    active: bool,
    cx: &App,
    act: impl Fn(ColumnAction, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let name: SharedString = name.into();
    let accent = theme.accent;
    let act = Rc::new(act);
    let pressed = Rc::clone(&act);
    div()
        .id(name.clone())
        .group(name.clone())
        .tip(
            "Drag to move this line and change the column's width, or select it and use the \
             Left and Right keys. Double-click it, or press Delete, for the usual width.",
            cx,
        )
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .w(scaled(COLUMN_HANDLE_WIDTH))
        // The line stands a little inside the column, clear of the next one's text.
        .pr(scaled(5.))
        .flex()
        .justify_end()
        .cursor(CursorStyle::ResizeLeftRight)
        .tab_index(0)
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            // Keep the press from sorting by the column, and the drag from selecting text.
            window.prevent_default();
            cx.stop_propagation();
            let action = if event.click_count > 1 {
                ColumnAction::Reset
            } else {
                ColumnAction::Grab(event.position.x)
            };
            pressed(action, window, cx);
        })
        .on_click(|_, _, cx| cx.stop_propagation())
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            let action = match event.keystroke.key.as_str() {
                "left" => ColumnAction::Nudge(-COLUMN_NUDGE),
                "right" => ColumnAction::Nudge(COLUMN_NUDGE),
                "delete" | "backspace" => ColumnAction::Reset,
                _ => return,
            };
            cx.stop_propagation();
            act(action, window, cx);
        })
        .child(
            div()
                .w(px(2.))
                .h_full()
                .bg(theme.border)
                .when(active, |line| line.bg(accent))
                .group_hover(name, move |style| style.bg(accent)),
        )
        .focus_ring(move |style| style.bg(accent.opacity(0.35)))
        .into_any_element()
}
