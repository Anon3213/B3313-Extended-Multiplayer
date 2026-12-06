//! The chat as the panel shows it: lines in a box that scrolls, the newest at the bottom, with
//! the field to type in and its button in the same frame. The Play page, the Players page and
//! the Overview's Chat panel all show one.

use super::Panel;
use super::play_page::role_icon;
use crate::format;
use crate::icons::{IconName, icon};
use crate::text_input::TextInput;
use crate::theme::{MONO, Theme, scaled};
use crate::widgets::{FocusRing as _, SCROLL_LINE, ScrollKey};
use b3313_protocol::{PlayerId, Role};
use gpui::{
    AnyElement, Context, DispatchPhase, Div, Entity, FontWeight, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, ScrollWheelEvent,
    SharedString, canvas, div, point, prelude::*, px,
};
use std::collections::VecDeque;
use std::hash::{Hash as _, Hasher as _};
use std::time::Duration;

/// Lines a chat keeps; older ones are dropped.
const LINES_KEPT: usize = 200;
/// How tall the list of lines is, at 100%.
const LIST_HEIGHT: f32 = 220.;

/// A line of chat.
#[derive(Clone, Debug)]
pub(super) struct ChatEntry {
    /// The time of day it arrived.
    pub(super) at: Duration,
    /// Who said it, or nobody for a line from the server or its owner.
    pub(super) from: Option<PlayerId>,
    /// The role its speaker had as it arrived. Kept with the line: looked up when the line
    /// is drawn, it would be the role of whoever has the speaker's number by then.
    pub(super) role: Option<Role>,
    pub(super) name: String,
    pub(super) text: String,
    /// What the line shows, and what that was worked out for: a chat of 200 lines is drawn
    /// whenever the page is, as when the mouse moves over it, and hiding addresses in each
    /// line for streamer mode takes a search of its text.
    shown: Option<(ShownFor, Shown)>,
}

impl ChatEntry {
    pub(super) const fn new(
        at: Duration,
        from: Option<PlayerId>,
        role: Option<Role>,
        name: String,
        text: String,
    ) -> Self {
        Self {
            at,
            from,
            role,
            name,
            text,
            shown: None,
        }
    }
}

/// What decides how a line shows: whether streamer mode is on, and then what it hides (see
/// `Panel::known_servers`, kept as a hash), and which clock its time is written on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ShownFor {
    streamer: bool,
    hidden: u64,
    hour24: bool,
}

/// A line's time, speaker and text as the screen shows them, shared with each drawing.
#[derive(Clone, Debug)]
pub(super) struct Shown {
    time: SharedString,
    name: SharedString,
    text: SharedString,
}

/// One of the panel's two chats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Chat {
    /// What the server hears, where its owner speaks as the server.
    Server,
    /// The session joined from the Play page, where the user speaks as their player.
    Session,
}

impl Chat {
    /// Who a line typed into this chat is from, and what a slash does there.
    const fn speaker(self) -> &'static str {
        match self {
            Self::Server => {
                "You speak as the server's owner: lines show as [Server]. A slash gives the \
                 server a command."
            }
            Self::Session => "You speak as your player, as in the game. /help lists commands.",
        }
    }

    /// The mark that goes with it: the server's, or the game's pad, as the Play page has.
    /// Not the crown, which is the host's, a player.
    const fn speaker_icon(self) -> IconName {
        match self {
            Self::Server => IconName::Server,
            Self::Session => IconName::Gamepad,
        }
    }
}

/// A scrollbar's handle being dragged: where the mouse took it, and where the list was then.
#[derive(Clone, Copy, Debug)]
struct Drag {
    from: Pixels,
    offset: Pixels,
}

/// Where a list's scrollbar handle is, down from the list's top, and how tall.
struct Thumb {
    top: Pixels,
    height: Pixels,
}

/// The shortest a scrollbar's handle gets, however many lines there are, at 100%.
const THUMB_MIN: f32 = 24.;

/// One chat's lines, oldest first, and where its list is scrolled to.
#[derive(Debug, Default)]
pub(super) struct ChatLog {
    lines: VecDeque<ChatEntry>,
    scroll: ScrollHandle,
    /// Clicked in, so the mouse wheel is its list's alone even with nothing to scroll.
    selected: bool,
    drag: Option<Drag>,
}

impl ChatLog {
    pub(super) fn push(&mut self, entry: ChatEntry) {
        if self.lines.len() == LINES_KEPT {
            self.lines.pop_front();
        }
        self.lines.push_back(entry);
    }

    /// Keeps the newest line in view if it was when the list was last drawn, so that neither a
    /// new line nor a narrower window, which wraps lines onto more rows, leaves it below the
    /// edge; a reader who has scrolled up to older lines stays there.
    fn follow_newest(&self) {
        let below = self.scroll.max_offset().height + self.scroll.offset().y;
        if below < px(1.) && self.drag.is_none() {
            self.scroll.scroll_to_bottom();
        }
    }

    /// Whether the mouse wheel over the box is kept from the page: once clicked in, or while
    /// the list had lines out of view when last drawn.
    fn holds_wheel(&self) -> bool {
        self.selected || self.scroll.max_offset().height >= px(1.)
    }

    /// The scrollbar's handle, if the lines passed the list's height when last drawn; never
    /// shorter than `shortest`.
    fn thumb(&self, shortest: Pixels) -> Option<Thumb> {
        let hidden = self.scroll.max_offset().height;
        let view = self.scroll.bounds().size.height;
        if hidden < px(1.) || view <= shortest {
            return None;
        }
        let height = (view * (view / (view + hidden))).max(shortest);
        let top = (view - height) * (-self.scroll.offset().y / hidden).clamp(0., 1.);
        Some(Thumb { top, height })
    }

    /// Scrolls the list as its scrollbar's handle, never shorter than `shortest`, follows the
    /// mouse to `y`.
    fn drag_to(&self, y: Pixels, shortest: Pixels) {
        let (Some(drag), Some(thumb)) = (self.drag, self.thumb(shortest)) else {
            return;
        };
        let hidden = self.scroll.max_offset().height;
        let travel = self.scroll.bounds().size.height - thumb.height;
        if travel < px(1.) {
            return;
        }
        // The list goes up as the handle goes down, the whole of what is hidden over the
        // handle's whole travel.
        let offset = drag.offset - hidden * ((y - drag.from) / travel);
        let x = self.scroll.offset().x;
        self.scroll
            .set_offset(point(x, offset.clamp(-hidden, px(0.))));
    }

    pub(super) fn clear(&mut self) {
        self.lines.clear();
    }

    pub(super) fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub(super) fn lines(&self) -> impl Iterator<Item = &ChatEntry> {
        self.lines.iter()
    }

    /// Works out what each line shows by `show`, where it was not yet worked out for `now`.
    fn refresh_shown(&mut self, now: ShownFor, show: impl Fn(&ChatEntry) -> Shown) {
        for entry in &mut self.lines {
            if entry
                .shown
                .as_ref()
                .is_none_or(|(worked_for, _)| *worked_for != now)
            {
                entry.shown = Some((now, show(entry)));
            }
        }
    }
}

impl Panel {
    /// What decides how chat lines show now.
    fn shown_for(&self) -> ShownFor {
        let streamer = self.preferences.streamer_mode;
        // Only in streamer mode does anything hide; out of it, which servers are known
        // changes nothing on screen.
        let hidden = if streamer {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            for server in self.known_servers() {
                server.hash(&mut hasher);
            }
            self.home.hash(&mut hasher);
            hasher.finish()
        } else {
            0
        };
        ShownFor {
            streamer,
            hidden,
            hour24: self.hour24,
        }
    }

    /// `entry` as the screen shows it now.
    fn shown_line(&self, entry: &ChatEntry) -> Shown {
        Shown {
            time: format::time_of_day(entry.at, self.hour24).into(),
            name: self.shown_text(&entry.name).into(),
            text: self.shown_text(&entry.text).into(),
        }
    }

    /// Works out what the chats' lines show where that changed since they were last drawn:
    /// called before each drawing.
    pub(super) fn refresh_chat_lines(&mut self) {
        let now = self.shown_for();
        for chat in [Chat::Server, Chat::Session] {
            let mut log = std::mem::take(self.chat_log_mut(chat));
            log.refresh_shown(now, |entry| self.shown_line(entry));
            *self.chat_log_mut(chat) = log;
        }
    }

    /// One line of chat: its time, who said it, with their mark if they are the host or a
    /// moderator, and what; a line from nobody is fainter.
    pub(super) fn chat_line(&self, theme: &Theme, entry: &ChatEntry) -> Div {
        let shown = match &entry.shown {
            Some((_, shown)) => shown.clone(),
            // Every line is worked out before the page is drawn; this is only in case.
            None => self.shown_line(entry),
        };
        let speaker = (!entry.name.is_empty()).then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .font_weight(FontWeight::SEMIBOLD)
                .children(entry.role.and_then(|role| role_icon(theme, role)))
                // The server's owner, who is no player and has no role's mark.
                .when(entry.from.is_none(), |speaker| {
                    speaker.child(icon(IconName::Server, 13., theme.text_muted))
                })
                .child(shown.name)
        });
        div()
            .flex()
            .gap_3()
            .when(self.preferences.compact, Styled::py_0p5)
            .when(!self.preferences.compact, Styled::py_1)
            .text_size(scaled(13.))
            .child(
                div()
                    .w(scaled(84.))
                    .flex_none()
                    .font_family(MONO)
                    .text_size(scaled(12.))
                    .text_color(theme.text_faint)
                    .child(shown.time),
            )
            .children(speaker)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(entry.from.is_none() && entry.name.is_empty(), |text| {
                        text.text_color(theme.text_muted)
                    })
                    .child(shown.text),
            )
    }
}

/// A chat's box as one place shows it.
#[derive(Clone, Copy)]
pub(super) struct ChatBox {
    pub(super) chat: Chat,
    /// Tells this box from the same chat's on another page.
    pub(super) id: &'static str,
    /// What the list says while it has no lines.
    pub(super) empty: &'static str,
}

impl Panel {
    fn chat_log(&self, chat: Chat) -> &ChatLog {
        match chat {
            Chat::Server => &self.server_chat,
            Chat::Session => &self.play.chat,
        }
    }

    fn chat_log_mut(&mut self, chat: Chat) -> &mut ChatLog {
        match chat {
            Chat::Server => &mut self.server_chat,
            Chat::Session => &mut self.play.chat,
        }
    }

    /// A chat's box: `lines` in a list that scrolls, with a scrollbar once they pass its
    /// height, over the field to type in and its button.
    ///
    /// The mouse wheel over the box scrolls only its list, not the page as well, while the
    /// list has lines out of view; with none, the wheel is the page's, so the box is no dead
    /// spot in it. A click in the box selects it, shown by its border, and then it keeps the
    /// wheel even so. A click or a turn of the wheel anywhere else lets go. With the focus,
    /// the list scrolls by the arrow keys, Page Up and Down, Home and End.
    pub(super) fn chat_box(
        &self,
        theme: &Theme,
        ChatBox { chat, id, empty }: ChatBox,
        lines: Vec<Div>,
        (input, send): (&Entity<TextInput>, AnyElement),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let log = self.chat_log(chat);
        log.follow_newest();
        let accent = theme.accent;
        let list = div()
            .id(id)
            .overflow_y_scroll()
            .track_scroll(&log.scroll)
            .h(scaled(LIST_HEIGHT))
            .rounded_t_md()
            .border_1()
            .border_color(gpui::transparent_black())
            // Reached with Tab or a click, and then scrolled with the keys. Scrolled up, it
            // stays there, and at its end again it follows the newest line: `follow_newest`
            // goes by where the list is, however it came there.
            .tab_index(0)
            .focus_ring(move |style| style.border_color(accent))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if let Some(key) = ScrollKey::pressed(event) {
                    cx.stop_propagation();
                    let line = scaled(SCROLL_LINE).to_pixels(window.rem_size());
                    key.scroll_list(&this.chat_log(chat).scroll, line);
                    cx.notify();
                }
            }))
            .pl_3()
            // Clear of the scrollbar.
            .pr_4()
            .py_2()
            // Not a flex column: that would squeeze the lines to fit, not scroll them.
            .when(lines.is_empty(), |list| {
                list.child(
                    div()
                        .text_size(scaled(13.))
                        .text_color(theme.text_faint)
                        .child(empty),
                )
            })
            .children(lines);
        let select = cx.listener(move |this, _: &MouseDownEvent, _, cx| {
            let log = this.chat_log_mut(chat);
            if !log.selected {
                log.selected = true;
                cx.notify();
            }
        });
        div()
            .relative()
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(if log.selected {
                theme.accent
            } else {
                theme.border
            })
            .bg(theme.surface_sunken)
            .on_mouse_down(MouseButton::Left, select)
            .on_mouse_down_out(cx.listener(move |this, _, _, cx| this.deselect_chat(chat, cx)))
            // The list has scrolled by now, and the page would too.
            .when(log.holds_wheel(), |chat_box| {
                chat_box.on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            })
            .child(self.chat_watcher(chat, cx))
            .child(
                div()
                    .relative()
                    .child(list)
                    .children(self.chat_scrollbar(theme, chat, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .p_2()
                    .border_t_1()
                    .border_color(theme.border)
                    // Who the line will be from, said where it is typed: the panel has two
                    // chats that look alike, and they speak as different people.
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(scaled(12.))
                            .text_color(theme.text_muted)
                            .child(icon(chat.speaker_icon(), 13., theme.text_muted))
                            .child(chat.speaker()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().child(input.clone()))
                            .child(send),
                    ),
            )
            .into_any_element()
    }

    /// The shortest a scrollbar's handle gets, at the interface size, which the window's rem
    /// size is set from.
    fn shortest_thumb(&self) -> Pixels {
        scaled(THUMB_MIN).to_pixels(px(self.preferences.zoom.rem_size()))
    }

    fn deselect_chat(&mut self, chat: Chat, cx: &mut Context<Self>) {
        let log = self.chat_log_mut(chat);
        if log.selected {
            log.selected = false;
            cx.notify();
        }
    }

    /// Hears the mouse wherever it is in the window, which the box's own listeners do not: the
    /// wheel turned outside a selected box lets go of it, and a scrollbar being dragged
    /// follows the mouse past the box's edges, until its button comes up.
    fn chat_watcher(&self, chat: Chat, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let log = self.chat_log(chat);
        let (selected, dragging) = (log.selected, log.drag.is_some());
        let panel = cx.entity().downgrade();
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                if selected {
                    let panel = panel.clone();
                    window.on_mouse_event(move |event: &ScrollWheelEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && !bounds.contains(&event.position) {
                            // The panel is only gone as the window closes.
                            let _ = panel.update(cx, |this, cx| this.deselect_chat(chat, cx));
                        }
                    });
                }
                if dragging {
                    let moved = panel.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            // A button let go outside the window sends no release: without
                            // this the list would follow the mouse until the next click.
                            let held = event.pressed_button == Some(MouseButton::Left);
                            let _ = moved.update(cx, |this, cx| {
                                if held {
                                    let shortest = this.shortest_thumb();
                                    this.chat_log(chat).drag_to(event.position.y, shortest);
                                } else {
                                    this.chat_log_mut(chat).drag = None;
                                }
                                cx.notify();
                            });
                        }
                    });
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = panel.update(cx, |this, cx| {
                                this.chat_log_mut(chat).drag = None;
                                cx.notify();
                            });
                        }
                    });
                }
            },
        )
        .absolute()
        .size_full()
    }

    /// The list's scrollbar, once its lines pass its height: where the list is among them, and
    /// a handle to drag there.
    fn chat_scrollbar(
        &self,
        theme: &Theme,
        chat: Chat,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let log = self.chat_log(chat);
        let thumb = log.thumb(self.shortest_thumb())?;
        let held = log.drag.is_some();
        Some(
            div()
                .id(SharedString::from(format!("{chat:?}-scrollbar")))
                .absolute()
                .top(thumb.top)
                .right(scaled(3.))
                .w(scaled(6.))
                .h(thumb.height)
                .rounded_full()
                .bg(if held {
                    theme.text_muted
                } else {
                    theme.text_faint
                })
                .hover(|thumb| thumb.bg(theme.text_muted))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        let log = this.chat_log_mut(chat);
                        log.drag = Some(Drag {
                            from: event.position.y,
                            offset: log.scroll.offset().y,
                        });
                        cx.notify();
                    }),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{ChatEntry, ChatLog, Shown, ShownFor};
    use std::cell::Cell;
    use std::time::Duration;

    #[test]
    fn a_line_is_worked_out_again_only_once_how_it_shows_changes() {
        let line =
            |text: &str| ChatEntry::new(Duration::ZERO, None, None, String::new(), text.to_owned());
        let mut log = ChatLog::default();
        log.push(line("hello"));
        log.push(line("at 203.0.113.7"));
        let worked = Cell::new(0);
        let show = |entry: &ChatEntry| {
            worked.set(worked.get() + 1);
            Shown {
                time: String::new().into(),
                name: String::new().into(),
                text: entry.text.to_uppercase().into(),
            }
        };
        let plain = ShownFor {
            streamer: false,
            hidden: 0,
            hour24: true,
        };
        log.refresh_shown(plain, show);
        log.refresh_shown(plain, show);
        assert_eq!(worked.get(), 2, "each line once while nothing changes");
        log.push(line("new"));
        log.refresh_shown(plain, show);
        assert_eq!(worked.get(), 3, "a new line alone");
        // Streamer mode, or another server to hide, or the other clock: every line again.
        for now in [
            ShownFor {
                streamer: true,
                hidden: 1,
                ..plain
            },
            ShownFor {
                streamer: true,
                hidden: 2,
                ..plain
            },
            ShownFor {
                hour24: false,
                ..plain
            },
        ] {
            let before = worked.get();
            log.refresh_shown(now, show);
            assert_eq!(worked.get(), before + 3, "{now:?}");
        }
        let shown: Vec<String> = log
            .lines()
            .filter_map(|entry| Some(entry.shown.as_ref()?.1.text.to_string()))
            .collect();
        assert_eq!(shown, ["HELLO", "AT 203.0.113.7", "NEW"]);
    }
}
