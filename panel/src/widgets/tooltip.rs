//! Hover text: shown for as long as the user chose, following the mouse, and emptied at once
//! when what it says may no longer be shown.

use super::animate;
use crate::preferences::TOOLTIP_SECONDS_DEFAULT;
use crate::theme::{FONT, Theme, scaled};
use gpui::{AnyView, App, Context, SharedString, Window, div, prelude::*};
use std::time::Duration;

/// How long a tooltip takes to appear or fade, quick enough not to keep anyone waiting.
const TOOLTIP_FADE: Duration = Duration::from_millis(90);

/// How long a tooltip stays, a preference; zero means none at all. Every tooltip goes through
/// `Tip::tip` or a button's `tooltip`, which both ask this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooltipDuration(pub Duration);

impl gpui::Global for TooltipDuration {}

fn tooltip_duration(cx: &App) -> Duration {
    cx.try_global::<TooltipDuration>().map_or(
        Duration::from_secs(u64::from(TOOLTIP_SECONDS_DEFAULT)),
        |duration| duration.0,
    )
}

/// Adds hover text to an element, unless the user turned tooltips off.
pub trait Tip: StatefulInteractiveElement + Sized {
    #[must_use]
    fn tip(self, text: impl Into<SharedString>, cx: &App) -> Self {
        if tooltip_duration(cx).is_zero() {
            self
        } else {
            let text: SharedString = text.into();
            self.tooltip(Tooltip::text(text))
        }
    }
}

impl<E: StatefulInteractiveElement> Tip for E {}

/// The tooltips that exist: one while it shows or waits to be taken down.
#[derive(Clone, Debug, Default)]
struct OpenTooltips(Vec<gpui::WeakEntity<Tooltip>>);

impl gpui::Global for OpenTooltips {}

/// Makes tooltips follow the mouse: a tooltip shows over the element under it and goes as soon
/// as the mouse leaves. GPUI decides whether a tooltip still belongs only while drawing a frame,
/// and moving the mouse from one element to another draws none by itself, so a tooltip would
/// linger until something else changed, and its element could not show another meanwhile.
/// While a tooltip is open, each mouse movement draws a frame; otherwise nothing changes.
/// Called as the window paints.
pub fn follow_tooltips(window: &mut Window) {
    window.on_mouse_event(|_: &gpui::MouseMoveEvent, phase, window, cx| {
        let open = cx
            .try_global::<OpenTooltips>()
            .is_some_and(|open| !open.0.is_empty());
        if phase == gpui::DispatchPhase::Capture && open {
            window.refresh();
        }
    });
}

/// Counts calls to `dismiss_tooltips`; a tooltip written before the latest shows nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TooltipGeneration(u64);

impl gpui::Global for TooltipGeneration {}

fn tooltip_generation(cx: &App) -> TooltipGeneration {
    cx.try_global::<TooltipGeneration>()
        .copied()
        .unwrap_or_default()
}

/// Empties every tooltip open now, as when what they say may no longer be shown.
pub fn dismiss_tooltips(cx: &mut App) {
    cx.update_default_global::<TooltipGeneration, _>(|generation, _| {
        generation.0 = generation.0.wrapping_add(1);
    });
    // GPUI draws a tooltip again only when it is told to, as it draws any view; without this
    // an open one keeps showing what it said until the mouse moves.
    let open = cx
        .try_global::<OpenTooltips>()
        .map_or_default(|open| open.0.clone());
    for tooltip in open {
        let _ = tooltip.update(cx, |_, cx| cx.notify());
    }
}

/// Hover text, as for what an element may have cut short or what a number means. It goes
/// away after the user's chosen time, even if the mouse stays.
#[derive(Debug)]
pub struct Tooltip {
    text: SharedString,
    expired: bool,
    /// When it was written, against `dismiss_tooltips`.
    generation: TooltipGeneration,
}

impl Tooltip {
    /// What `tooltip` takes to show `text`.
    pub fn text(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
        let text = text.into();
        move |_, cx| {
            let lasts = tooltip_duration(cx);
            cx.new(|cx: &mut Context<Self>| {
                // Known while it exists, for `follow_tooltips` and `dismiss_tooltips`.
                let this = cx.entity().downgrade();
                let id = this.entity_id();
                cx.update_default_global::<OpenTooltips, _>(|open, _| open.0.push(this));
                cx.on_release(move |_, cx| {
                    cx.update_default_global::<OpenTooltips, _>(|open, _| {
                        open.0.retain(|tooltip| tooltip.entity_id() != id);
                    });
                })
                .detach();
                // GPUI keeps a tooltip while the mouse stays; this one empties itself instead.
                cx.spawn(async move |tooltip, cx| {
                    cx.background_executor().timer(lasts).await;
                    let _ = tooltip.update(cx, |tooltip, cx| {
                        tooltip.expired = true;
                        cx.notify();
                    });
                })
                .detach();
                Self {
                    text: text.clone(),
                    expired: false,
                    generation: tooltip_generation(cx),
                }
            })
            .into()
        }
    }
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Emptied at once when what it says may no longer be shown.
        if self.generation != tooltip_generation(cx) {
            return div().into_any_element();
        }
        let theme = cx.global::<Theme>();
        let tooltip = div()
            .max_w(scaled(640.))
            .px_3()
            .py_2()
            .rounded_md()
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .font_family(FONT)
            .text_size(scaled(13.))
            .text_color(theme.text)
            .child(self.text.clone());
        // It fades in rather than popping up, and out when its time is up. Leaving its element
        // takes it down at once: GPUI removes it then, and the next one is already wanted.
        if self.expired {
            animate(tooltip, "tooltip-out", TOOLTIP_FADE, |tooltip, delta| {
                tooltip.opacity(1.0 - delta)
            })
        } else {
            animate(tooltip, "tooltip-in", TOOLTIP_FADE, Styled::opacity)
        }
    }
}
