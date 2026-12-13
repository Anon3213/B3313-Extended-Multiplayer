//! Everyone in the session, with their link's health and the buttons to remove them; and one
//! player's details, their link over time and what they did, opened from their row.

mod detail;
mod table;
#[cfg(test)]
mod tests;

use super::chat::{Chat, ChatBox};
use super::overview::hint;
use super::server::server_buttons;
use super::{Panel, page_frame};
use crate::columns::{self, Widths};
use crate::dashboard::{PlayerColumn, PlayerRow, Seat};
use crate::icons::IconName;
use crate::page_layout::ArrangedPage;
use crate::theme::{Theme, scaled};
use crate::widgets::{Button, Tone, card, card_header};
use gpui::{AnyElement, Context, SharedString, Window, div, prelude::*, px};
use table::{RowLook, player_row, row_actions};

/// The columns' widths are the user's (`columns`), and the address column takes the rest. The
/// least it has: room for an address cut short, which is whole on hover.
const ADDRESS_MIN: u16 = 104;
/// The row's padding at its left.
const ROW_PADDING: u16 = 16;
/// The chevron that says a row opens.
const OPEN: u16 = 24;
/// The cell beside the rows: Kick and Ban with their words, the chevron, and the cell's padding
/// and gap.
const ACTIONS_CELL: u16 = 140 + OPEN + 32;
/// With the columns' usual widths the table has no room to spare: at 100% it must fit the page
/// at the window's starting width (1240 less the sidebar and margins, 942), so the buttons keep
/// their words there. That is why the world's mark is an icon: as a word it cut the name to
/// two letters.
const _: () = assert!(
    columns::PLAYER
        + columns::CONNECTED
        + columns::GAP
        + columns::LOSS
        + columns::TRAFFIC
        + columns::FLAGS
        + ADDRESS_MIN
        + ROW_PADDING
        + ACTIONS_CELL
        <= 942
);

/// How wide the rows must be, at 100%, for every column as the user has it: narrower than
/// this, they scroll sideways.
fn data_min_width(widths: &Widths<PlayerColumn>) -> f32 {
    f32::from(widths.total() + ADDRESS_MIN + ROW_PADDING)
}

/// A column's width as the user has it, at 100%. The address has none: it takes the rest.
fn width_of(widths: &Widths<PlayerColumn>, column: PlayerColumn) -> f32 {
    widths.of(column).map_or(0., f32::from)
}
const HEADER_HEIGHT: f32 = 38.;
/// The page's own margins, which the table does not get.
const PAGE_MARGINS: f32 = 64.;

// What the table's columns and the details' tiles mean; both say the same.
const LOSS_MEANING: &str = "Their updates lost on the way to the server, in the last report.";
const GAP_MEANING: &str = "The longest wait between their updates in the last report, which is what makes them \
     stutter for others.";
const FLAGS_MEANING: &str = "Times the server flagged unusual movement or progress faster than play allows since they joined. \
     Possible cheating, worth a look, but not proof.";
const WORLD_MEANING: &str =
    "Their game gave the session its world: the shared state everyone else's games follow.";

impl Panel {
    pub(super) fn render_players(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(selected) = self.selected {
            let activity = self.player_activity(selected);
            return self.render_player_detail(selected, &activity, cx);
        }
        let theme = *cx.global::<Theme>();
        let count = self.dashboard.player_count();
        let subtitle = match (&self.running, count) {
            (None, _) => "The server is stopped".to_owned(),
            (Some(_), 0) => "Nobody is playing".to_owned(),
            (Some(_), 1) => "1 player · select a row for details".to_owned(),
            (Some(_), count) => format!("{count} players · select a row for details"),
        };
        // The page's width at 100%, as the Overview works it out for its columns.
        let page_width = window.viewport_size().width / window.rem_size() * 16.
            - self.shown_sidebar_width()
            - PAGE_MARGINS;
        // Arrange first and what the page is for last, at the corner, as on every page.
        let mut actions = vec![self.arrange_button(ArrangedPage::Players, cx)];
        if self.running.is_none() {
            actions.extend(server_buttons(self, cx));
        }
        let panels = vec![
            ("chat", Some(self.render_server_chat(&theme, cx))),
            (
                "table",
                Some(self.render_players_table(&theme, page_width, cx)),
            ),
        ];
        let body = self.arranged(&theme, ArrangedPage::Players, panels, cx);
        page_frame(
            &theme,
            "Players",
            subtitle,
            actions,
            (body, &self.page_scroll),
        )
    }

    /// Everyone playing, in a table; or what to do to have someone play.
    fn render_players_table(
        &self,
        theme: &Theme,
        page_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *theme;
        let count = self.dashboard.player_count();
        // Where the page is too narrow for every column, Kick and Ban give up their words, to
        // leave the columns what room there is.
        let widths = &self.preferences.player_widths;
        let data_min_width = data_min_width(widths);
        let icons = page_width < data_min_width + f32::from(ACTIONS_CELL);
        if count == 0 {
            let text = if self.running.is_some() {
                "Players appear here as they join. Copy an invite from the Overview \
                 to give them the address and, if one is set, the password."
            } else {
                "Start the server to let players join."
            };
            return card(&theme)
                .p_8()
                .items_center()
                .child(hint(&theme, text))
                .into_any_element();
        }
        let you = self.own_player();
        // Which version a player plays is marked only while players of several are here.
        let several_games = self.dashboard.games_playing().len() > 1;
        let (rows, actions): (Vec<AnyElement>, Vec<AnyElement>) = self
            .dashboard
            .sorted_players(self.player_sort)
            .into_iter()
            .map(|row| {
                let name = self.shown_text(&player_name(row));
                let shown = (row, name, self.shown_address(row.address));
                let seat = row.seat();
                let look = RowLook {
                    world_owner: self.dashboard.world_from(row.game) == Some(seat),
                    game: several_games.then(|| seat.game_word()),
                    compact: self.preferences.compact,
                    icons,
                };
                (
                    player_row(&theme, shown, (look, you == Some(seat)), widths, cx),
                    row_actions(&theme, row, look, cx),
                )
            })
            .unzip();
        // The rows scroll sideways in a window too narrow for them; the buttons are beside
        // that, not in it, so they are never out of reach.
        let mut data = div()
            .id("players-table")
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&self.page_scroll.players_table)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w(scaled(data_min_width))
                    .child(self.players_header(&theme, cx))
                    .children(rows),
            );
        // The wheel turned up or down is the page's alone: GPUI would have it move these rows
        // sideways as well. Turned sideways (tilted, or with Shift) it moves the rows, and
        // then GPUI would have it move the page as well, so it stops here while the rows have
        // somewhere to go.
        data.style().restrict_scroll_to_axis = Some(true);
        let rows_scroll = self.page_scroll.players_table.clone();
        card(&theme)
            .flex_row()
            .on_scroll_wheel(move |event, _, cx| {
                let sideways = event.delta.pixel_delta(px(1.)).x != px(0.);
                if sideways && rows_scroll.max_offset().width >= px(1.) {
                    cx.stop_propagation();
                }
            })
            .child(data)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .child(div().h(scaled(HEADER_HEIGHT)).bg(theme.surface_sunken))
                    .children(actions),
            )
            .into_any_element()
    }

    /// The chat as the server hears it: what players and its owner say, in a box with the
    /// field for the owner to speak to everyone, as the server, or give it a command.
    fn render_server_chat(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let running = self.running.is_some();
        let lines = self
            .server_chat
            .lines()
            .map(|entry| self.chat_line(theme, entry))
            .collect();
        let say = Button::new("say-as-server", "Say")
            .icon(IconName::MessageSquare)
            .tone(Tone::Primary)
            .enabled(running)
            .tooltip(if running {
                "Shows in every player's chat, and in their games, as from [Server] (Enter)"
            } else {
                "Start the server to speak to players"
            })
            .on_click(cx.listener(|this, _, window, cx| this.say_as_server(window, cx)))
            .into_any_element();
        let empty = if running {
            "Nothing has been said yet. What players say, and their commands, show here."
        } else {
            "The server is stopped."
        };
        let chat_box = ChatBox {
            chat: Chat::Server,
            id: "server-chat",
            empty,
        };
        // Said only to one who is both, which is most who host from the panel: the two are
        // easy to take for one, and they speak under different names.
        let about = if self.own_player().is_some() {
            "What everyone says. Here you speak as the server's owner, not as your player, \
             who is the host, with the crown, and speaks from the Play page or the game."
        } else {
            "What everyone says. Here you speak as the server's owner, to everyone."
        };
        card(theme)
            .p_5()
            .gap_3()
            .child(card_header(theme, "Server chat", Some(about)))
            .child(self.chat_box(theme, chat_box, lines, (&self.say_input, say), cx))
            .into_any_element()
    }
}

/// Kick and Ban for one player: small in a table row, and as their icons alone where the row
/// has no room for the words.
pub(super) fn moderation_buttons(
    id: Seat,
    small: bool,
    icons: bool,
    cx: &mut Context<Panel>,
) -> Vec<AnyElement> {
    let size = |button: Button| {
        let button = button.icon_only(icons);
        if small { button.small() } else { button }
    };
    vec![
        size(Button::new(SharedString::from(id.element("kick")), "Kick").icon(IconName::UserX))
            .tooltip("Removes them now; they can join again")
            .on_click(cx.listener(move |this, _, _, cx| {
                this.kick(id);
                cx.notify();
            }))
            .into_any_element(),
        size(
            Button::new(SharedString::from(id.element("ban")), "Ban")
                .icon(IconName::Ban)
                .tone(Tone::Danger),
        )
        .tooltip(
            "Refuses their IP address from now on, including anyone else playing from it; asks \
             first",
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.ban_player(id, window, cx);
        }))
        .into_any_element(),
    ]
}

/// What a player is called: the name they are listed under, or their number until they are.
pub(super) fn player_name(row: &PlayerRow) -> String {
    row.name
        .clone()
        .unwrap_or_else(|| format!("Player {}", row.id.get()))
}
