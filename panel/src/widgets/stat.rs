//! Stat tiles: a headline number, with a chart of its recent values.

use super::{Tip as _, badge, card};
use crate::chart::{self, sparkline};
use crate::dashboard::Series;
use crate::format;
use crate::icons::{IconName, icon};
use crate::theme::{Theme, scaled};
use b3313_server::health::Health;
use gpui::{AnyElement, App, Div, FontWeight, Hsla, SharedString, div, prelude::*};
use std::fmt;

/// One headline number: what it measures, the number, and an explanation.
#[derive(Debug)]
pub struct Stat<'a> {
    pub icon: IconName,
    pub label: &'static str,
    pub value: String,
    pub detail: String,
    /// Colors the number, and says the state in a word, when it needs attention.
    pub health: Health,
    /// Its recent values, charted under the number.
    pub trend: Option<Trend<'a>>,
    /// What it measures and, for one that can need attention, where its limits are; shown on
    /// hover over the tile.
    pub explain: String,
}

/// A measurement's recent values, and how to write one, as its chart's scale does.
#[derive(Clone, Copy)]
pub struct Trend<'a> {
    pub series: &'a Series,
    pub unit: fn(f64) -> String,
    /// What the series' values are multiplied by for the scale, as bytes are to make bits, so
    /// its top is a round number in the unit shown.
    pub factor: f64,
}

impl<'a> Trend<'a> {
    #[must_use]
    pub fn new(series: &'a Series, unit: fn(f64) -> String) -> Self {
        Self {
            series,
            unit,
            factor: 1.0,
        }
    }

    /// A series of bytes per second, its scale in the user's unit for rates.
    #[must_use]
    pub fn rate(series: &'a Series) -> Self {
        Self {
            series,
            unit: format::scale_rate,
            factor: format::rate_unit().per_byte(),
        }
    }
}

impl fmt::Debug for Trend<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Trend")
            .field("series", self.series)
            .finish_non_exhaustive()
    }
}

/// A chart with its scale: the value at its top and zero at the right, and how far back it
/// reaches beneath, so a line can be read, not only its shape.
fn chart_with_scale(theme: &Theme, trend: Trend<'_>, health: Health) -> Div {
    const HEIGHT: f32 = 36.;
    // The scale's labels are a line this tall, centered on the lines they name.
    const LABEL: f32 = 12.;
    let (line, fill) = chart_colors(theme, health);
    let values = trend.series.values();
    // Rounded in the unit shown, then back in the series' own for drawing.
    let shown_top = chart::top(values.iter().map(|value| value * trend.factor));
    let top = shown_top / trend.factor;
    let minutes = (chart::span(values.len()).as_secs() + 30) / 60;
    let small = |text: String| {
        div()
            .text_size(scaled(11.))
            .line_height(scaled(LABEL))
            .text_color(theme.text_faint)
            .child(text)
    };
    div()
        .pt_2()
        .flex()
        .items_start()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    // Faint lines at the top and bottom, where the scale's values are.
                    div()
                        .border_t_1()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(sparkline(trend.series, top, line, fill, HEIGHT)),
                )
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(small(format!("{minutes} min ago")))
                        .child(small("now".to_owned())),
                ),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .flex_col()
                .justify_between()
                // From half a label above the top line to half one below the bottom line, the
                // chart's height and its two one-pixel lines apart.
                .h(scaled(HEIGHT + 2. + LABEL))
                .mt(scaled(-LABEL / 2.))
                .child(small((trend.unit)(shown_top)))
                .child(small("0".to_owned())),
        )
}

/// The colors of a chart: the accent, or the state's color when it needs attention, so the
/// line agrees with the number above it.
pub fn chart_colors(theme: &Theme, health: Health) -> (Hsla, Hsla) {
    let line = theme.health(health).unwrap_or(theme.accent);
    (line, line.opacity(0.16))
}

pub fn stat_tile(theme: &Theme, stat: Stat<'_>, cx: &App) -> AnyElement {
    let alert = theme.health(stat.health);
    let chart = stat
        .trend
        .map(|trend| chart_with_scale(theme, trend, stat.health));
    card(theme)
        .id(SharedString::from(format!("tile-{}", stat.label)))
        .tip(stat.explain, cx)
        .flex_1()
        .min_w(scaled(170.))
        .p_4()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(scaled(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(icon(stat.icon, 14., theme.text_faint))
                .child(div().flex_1().child(stat.label.to_uppercase()))
                .children(alert.map(|color| {
                    let soft = color.opacity(0.14);
                    badge(stat.health.word(), color, soft)
                })),
        )
        .child(
            div()
                .text_size(scaled(24.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(alert.unwrap_or(theme.text))
                .child(stat.value),
        )
        .child(
            div()
                .text_size(scaled(12.))
                .text_color(theme.text_faint)
                .child(stat.detail),
        )
        .children(chart)
        .into_any_element()
}
