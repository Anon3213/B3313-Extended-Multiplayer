//! The panel's button.

use super::{FocusRing as _, Tip as _};
use crate::icons::{IconName, icon};
use crate::theme::{Theme, scaled};
use gpui::{App, ClickEvent, ElementId, FontWeight, SharedString, Window, div, prelude::*};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// The one main action of a view.
    Primary,
    Secondary,
    /// Removes or refuses someone.
    Danger,
    /// Text only, for actions next to others.
    Quiet,
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// A button that can be reached with Tab and pressed with Enter or Space.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    icon: Option<IconName>,
    tooltip: Option<SharedString>,
    tone: Tone,
    enabled: bool,
    small: bool,
    icon_only: bool,
    on_click: Option<ClickHandler>,
}

impl fmt::Debug for Button {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Button")
            .field("label", &self.label)
            .field("tone", &self.tone)
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            tooltip: None,
            tone: Tone::Secondary,
            enabled: true,
            small: false,
            icon_only: false,
            on_click: None,
        }
    }

    #[must_use]
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    /// A glyph before the label. Every button keeps its label: an icon alone would leave the
    /// user guessing.
    #[must_use]
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Hover text, such as exactly what the button copies, or why it is disabled; it shows
    /// either way.
    #[must_use]
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// For buttons in table rows.
    #[must_use]
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    /// Shows the icon without the label, where there is no room for the words. The label then
    /// leads the hover text, so the user is not left guessing what the icon does.
    #[must_use]
    pub fn icon_only(mut self, icon_only: bool) -> Self {
        self.icon_only = icon_only;
        self
    }

    #[must_use]
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        // Hover changes only the background: GPUI does not carry a hover's text color to the
        // label, so a color the label needs to stay readable cannot change on hover.
        let (background, hover, text, border) = match self.tone {
            Tone::Primary => (
                theme.accent,
                theme.accent_hover,
                theme.on_accent,
                theme.accent,
            ),
            Tone::Secondary => (theme.surface, theme.hover, theme.text, theme.border),
            Tone::Danger => (
                theme.danger_soft,
                theme.danger_hover,
                theme.danger,
                theme.danger_soft,
            ),
            Tone::Quiet => (
                gpui::transparent_black(),
                theme.hover,
                theme.text_muted,
                gpui::transparent_black(),
            ),
        };
        let button = div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(scaled(6.))
            .h(scaled(if self.small { 28. } else { 34. }))
            .px(scaled(if self.small { 10. } else { 14. }))
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(background)
            .text_color(text)
            .text_size(scaled(if self.small { 13. } else { 14. }))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .children(
                self.icon
                    .map(|name| icon(name, if self.small { 14. } else { 16. }, text)),
            );
        // Only a button with an icon can go without its label.
        let bare = self.icon_only && self.icon.is_some();
        let tooltip = match (self.tooltip, bare) {
            (Some(text), true) => Some(format!("{}: {text}", self.label).into()),
            (None, true) => Some(self.label.clone()),
            (tooltip, false) => tooltip,
        };
        let button = if bare {
            button.px(scaled(if self.small { 7. } else { 9. }))
        } else {
            button.child(self.label)
        };
        let button = match tooltip {
            Some(text) => button.tip(text, cx),
            None => button,
        };
        if !self.enabled {
            return button.opacity(0.45);
        }
        let button = button
            .tab_index(0)
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .focus_ring(move |style| style.border_color(theme.accent));
        match self.on_click {
            // A button's click is its own: a clickable row around it, such as a player's, must
            // not act on it too.
            Some(handler) => button.on_click(move |event, window, cx| {
                cx.stop_propagation();
                handler(event, window, cx);
            }),
            None => button,
        }
    }
}
