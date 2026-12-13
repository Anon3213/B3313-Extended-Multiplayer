//! One player's details, opened from their row: their link over time, what they did, and the
//! buttons to copy their address or details and to change their role.

use super::super::overview::{activity_row, hint};
use super::super::{Panel, Selected, page_frame};
use super::{FLAGS_MEANING, GAP_MEANING, LOSS_MEANING, moderation_buttons, player_name};
use crate::app::messages::ToastTone;
use crate::dashboard::{Dashboard, Kind, PlayerRow, Seat};
use crate::format::{byte_rate, clock, millis, scale_millis, scale_percent};
use crate::icons::{IconName, icon};
use crate::theme::{Theme, scaled};
use crate::widgets::{Button, Stat, Tone, Trend, banner, card, card_header, stat_tile};
use b3313_protocol::Role;
use b3313_server::health::{self, Health};
use gpui::{AnyElement, App, ClipboardItem, Context, div, prelude::*};
use std::rc::Rc;

/// Entries listed in a player's details, newest first.
pub(super) const ACTIVITY: usize = 100;

/// The newest entries about the player in `dashboard`'s log, newest first, by their places
/// in it. Their link reports are charted above the list, and left out of it as the Overview
/// leaves them out too.
pub(super) fn pick_activity(dashboard: &Dashboard, selected: Selected) -> Vec<usize> {
    dashboard
        .player_log(selected.seat, selected.joined_at)
        .rev()
        .filter(|(_, entry)| entry.kind != Kind::Report)
        .take(ACTIVITY)
        .map(|(place, _)| place)
        .collect()
}

impl Panel {
    /// What the player whose details are open did, as their details list it, by each
    /// entry's place in the log: found again only when the log or the player has changed.
    pub(super) fn player_activity(&mut self, selected: Selected) -> Rc<[usize]> {
        let dashboard = &self.dashboard;
        let generation = dashboard.log_generation();
        let picked = &mut self.log_list.activity;
        picked.get(generation, selected, |selected| {
            pick_activity(dashboard, *selected)
        })
    }

    pub(super) fn render_player_detail(
        &self,
        selected: Selected,
        activity: &[usize],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.global::<Theme>();
        let id = selected.seat;
        let number = id.player.get();
        // Still the same player only if their number was not given to someone who joined since.
        let row = self
            .dashboard
            .player(id)
            .filter(|row| row.joined_at == selected.joined_at);
        let mut actions = vec![
            Button::new("all-players", "All players")
                .icon(IconName::ArrowLeft)
                .tone(Tone::Quiet)
                .tooltip("Back to the table (Esc)")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selected = None;
                    cx.notify();
                }))
                .into_any_element(),
        ];
        if let Some(row) = row {
            actions.extend(moderator_button(id, row.role, cx));
            actions.extend(moderation_buttons(id, false, false, cx));
        }
        let subtitle = row.map_or_else(
            || "Left the session · Esc for all players".to_owned(),
            |row| {
                // What the table marks beside the name, in words: there is room for them here.
                let mut who = Vec::new();
                match row.role {
                    Role::Host => who.push("Host"),
                    Role::Moderator => who.push("Moderator"),
                    Role::Player => {}
                }
                if self.own_player() == Some(id) {
                    who.push("you");
                }
                if self.dashboard.world_from(id.game) == Some(id) {
                    who.push("their game gave the session its world");
                }
                who.push(b3313_protocol::game::name(id.game).unwrap_or("a version not known"));
                let who = who.iter().map(|mark| format!("{mark} · "));
                format!(
                    "{}{} · connected {} · Esc for all players",
                    who.collect::<String>(),
                    self.shown_address(row.address),
                    clock(row.joined.elapsed())
                )
            },
        );
        let activity: Vec<AnyElement> = activity
            .iter()
            .filter_map(|&place| self.dashboard.log().get(place))
            .enumerate()
            .map(|(index, entry)| {
                let shown = (self.entry_time(entry), self.entry_text(entry));
                activity_row(&theme, index, entry, shown, self.preferences.compact)
            })
            .collect();
        let empty = activity.is_empty();
        let body = div()
            .flex()
            .flex_col()
            .gap_5()
            .when(row.is_none(), |body| {
                body.child(banner(
                    theme.text_muted,
                    theme.hover,
                    IconName::History,
                    format!("Player {number} has left. What they did while here stays below."),
                ))
            })
            .children(row.map(|row| self.render_player_copy(&theme, row, cx)))
            .children(row.map(|row| link_tiles(&theme, row, cx)))
            .child(
                card(&theme)
                    .p_5()
                    .gap_3()
                    .child(card_header(
                        &theme,
                        "Activity",
                        Some(
                            "Joins, hits, flags and progress, newest first. The Log has the rest.",
                        ),
                    ))
                    .when(empty, |card| card.child(hint(&theme, "Nothing yet.")))
                    .children(activity),
            );
        let title = row.map_or_else(
            || format!("Player {number}"),
            |row| self.shown_text(&player_name(row)),
        );
        page_frame(&theme, &title, subtitle, actions, (body, &self.page_scroll))
    }
}

impl Panel {
    /// Buttons that copy a player's address, IP or details, as for a firewall or a report. As
    /// the invite's do, they copy the real details, and show them on hover as the screen may.
    fn render_player_copy(
        &self,
        theme: &Theme,
        row: &PlayerRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let number = row.id.get();
        let copies = [
            (
                "copy-player-address",
                "Address",
                row.address.to_string(),
                "Address copied".to_owned(),
            ),
            (
                "copy-player-ip",
                "IP",
                row.address.ip().to_string(),
                "IP address copied".to_owned(),
            ),
            (
                "copy-player-details",
                "Details",
                player_details(row, self.dashboard.world_from(row.game) == Some(row.seat())),
                format!("Player {number}'s details copied"),
            ),
        ];
        let buttons = copies.into_iter().map(|(id, label, text, copied)| {
            Button::new(id, label)
                .small()
                .tooltip(self.shown_text(&text))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    this.show_toast(ToastTone::Success, copied.clone());
                    cx.notify();
                }))
                .into_any_element()
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(icon(IconName::Copy, 16., theme.text_faint))
            .child(
                div()
                    .text_size(scaled(13.))
                    .text_color(theme.text_muted)
                    .child("Copy"),
            )
            .children(buttons)
            .into_any_element()
    }
}

/// A player's details as text, to paste into a report: who, from where, for how long, and
/// their link by the latest report.
fn player_details(row: &PlayerRow, world: bool) -> String {
    let link = row.link.as_ref();
    let loss = link.map_or_else(
        || "—".to_owned(),
        |link| format!("{:.1}%", link.losses.rate() * 100.0),
    );
    let gap = link
        .filter(|link| link.gaps.count > 0)
        .map_or_else(|| "—".to_owned(), |link| millis(link.gaps.max));
    let received = link.map_or_else(|| "—".to_owned(), |link| byte_rate(link.byte_rates().1));
    let world = if world {
        "\nTheir game shares its world"
    } else {
        ""
    };
    format!(
        "Player {} of {}\nAddress: {}\nConnected for {}\nPacket loss: {loss} · Longest gap: \
         {gap} · Traffic in: {received}\nFlags: {}{world}",
        row.id.get(),
        b3313_protocol::game::describe(row.game),
        row.address,
        clock(row.joined.elapsed()),
        row.flags,
    )
}

/// The player's link as the overview shows the session's: the latest numbers, colored when
/// they need attention, over the last half hour.
fn link_tiles(theme: &Theme, row: &PlayerRow, cx: &App) -> AnyElement {
    let link = row.link.as_ref();
    let loss = link.map(|link| link.losses.rate());
    let gap = link
        .filter(|link| link.gaps.count > 0)
        .map(|link| link.gaps.max);
    let received = link.map(|link| link.byte_rates().1);
    let flags_health = if row.flags == 0 {
        Health::Good
    } else {
        Health::Fair
    };
    let trends = &row.trends;
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_4()
                .child(stat_tile(
                    theme,
                    Stat {
                        icon: IconName::Activity,
                        label: "Packet loss",
                        value: loss
                            .map_or_else(|| "—".to_owned(), |rate| format!("{:.1}%", rate * 100.0)),
                        detail: "Of their updates, last report".to_owned(),
                        health: loss.map_or(Health::Good, health::packet_loss),
                        trend: Some(Trend::new(&trends.loss_percent, scale_percent)),
                        explain: format!("{LOSS_MEANING} {}", health::packet_loss_scale()),
                    },
                    cx,
                ))
                .child(stat_tile(
                    theme,
                    Stat {
                        icon: IconName::Timer,
                        label: "Longest gap",
                        value: gap.map_or_else(|| "—".to_owned(), millis),
                        detail: "Between their updates".to_owned(),
                        health: gap.map_or(Health::Good, health::update_gap),
                        trend: Some(Trend::new(&trends.gap_ms, scale_millis)),
                        explain: format!("{GAP_MEANING} {}", health::update_gap_scale()),
                    },
                    cx,
                ))
                .child(stat_tile(
                    theme,
                    Stat {
                        icon: IconName::ArrowUpDown,
                        label: "Traffic in",
                        value: received.map_or_else(|| "—".to_owned(), byte_rate),
                        detail: "From their game".to_owned(),
                        health: Health::Good,
                        trend: Some(Trend::rate(&trends.traffic_in)),
                        explain: "What the server receives from their game each second, by \
                                  their latest report."
                            .to_owned(),
                    },
                    cx,
                ))
                .child(stat_tile(
                    theme,
                    Stat {
                        icon: IconName::Flag,
                        label: "Flags",
                        value: row.flags.to_string(),
                        detail: "Unusual movement or progress".to_owned(),
                        health: flags_health,
                        trend: None,
                        explain: FLAGS_MEANING.to_owned(),
                    },
                    cx,
                )),
        )
        .child(hint(
            theme,
            "Charts show up to their last 30 minutes, a point every 10 seconds; each runs from \
             zero to the value at its top right.",
        ))
        .into_any_element()
}

/// Makes a player a moderator, or an ordinary player again; nothing for the host, who is neither.
fn moderator_button(id: Seat, role: Role, cx: &mut Context<Panel>) -> Option<AnyElement> {
    let (label, tip, moderator) = match role {
        Role::Host => return None,
        Role::Player => (
            "Make moderator",
            "Lets them kick and ban ordinary players from the chat, until they leave the session",
            true,
        ),
        Role::Moderator => (
            "Remove moderator",
            "Makes them an ordinary player again",
            false,
        ),
    };
    Some(
        Button::new("moderator", label)
            .icon(IconName::Shield)
            .tooltip(tip)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_moderator(id, moderator);
                cx.notify();
            }))
            .into_any_element(),
    )
}
