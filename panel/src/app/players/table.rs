//! The players' table: a row for each player, the cell of buttons beside it, and the headings
//! that sort it and change its columns' widths.

use super::super::column_resize::TableColumn;
use super::super::roles::{role_icon, role_meaning};
use super::super::{Panel, Selected};
use super::{
    FLAGS_MEANING, GAP_MEANING, HEADER_HEIGHT, LOSS_MEANING, OPEN, WORLD_MEANING,
    moderation_buttons, width_of,
};
use crate::columns::{self, Widths};
use crate::dashboard::{PlayerColumn, PlayerRow, Seat};
use crate::format::{byte_rate, clock, millis};
use crate::icons::{IconName, icon};
use crate::theme::{MONO, Theme, scaled};
use crate::widgets::{COLUMN_HANDLE_WIDTH, FocusRing as _, OneLine as _, Tip, badge, sort_heading};
use b3313_protocol::Role;
use b3313_server::health::{self, Health};
use gpui::{AnyElement, App, Context, Div, FontWeight, SharedString, div, prelude::*};

/// How a row of the table is drawn.
#[derive(Clone, Copy)]
pub(super) struct RowLook {
    /// Their game gave the session its world.
    pub(super) world_owner: bool,
    /// The word of the version they play, where it is to be marked: while players of
    /// several versions are here.
    pub(super) game: Option<&'static str>,
    /// Tighter rows, as the preferences ask.
    pub(super) compact: bool,
    /// Kick and Ban as icons alone, for want of room.
    pub(super) icons: bool,
}

/// The mark beside a player's name that says which version they play, by its `word`.
fn game_badge(
    theme: &Theme,
    seat: Seat,
    word: &'static str,
    version: &str,
    cx: &mut Context<Panel>,
) -> AnyElement {
    badge(word, theme.text_muted, theme.hover)
        .id(SharedString::from(seat.element("game")))
        .tip(
            format!(
                "Plays {version}. Each version has a session of its own on this server, with \
                 its own player numbers, host and chat."
            ),
            cx,
        )
        .into_any_element()
}

/// The mark beside the name of this PC's own player.
fn you_badge(theme: &Theme, seat: Seat, cx: &mut Context<Panel>) -> AnyElement {
    badge("you", theme.text_muted, theme.hover)
        .id(SharedString::from(seat.element("you")))
        .tip(
            "Your own player, joined from this panel. You are also this server's owner, which \
             is not a role in the session: see the server chat.",
            cx,
        )
        .into_any_element()
}

/// A player's row. `name` and `address` are the row's as the screen may show them, and
/// `is_you` says the player is this PC's own, joined to the server it hosts.
pub(super) fn player_row(
    theme: &Theme,
    (row, name, address): (&PlayerRow, String, String),
    (look, is_you): (RowLook, bool),
    widths: &Widths<PlayerColumn>,
    cx: &mut Context<Panel>,
) -> AnyElement {
    let wide = |column| column_of(width_of(widths, column));
    let RowLook {
        world_owner,
        game,
        compact,
        ..
    } = look;
    let seat = row.seat();
    let number = row.id.get();
    let role = match row.role {
        Role::Player => String::new(),
        role => format!(" · {}", role_meaning(role)),
    };
    let version = b3313_protocol::game::describe(row.game);
    let game = game.map(|word| game_badge(theme, seat, word, &version, cx));
    let marks = game
        .into_iter()
        .chain(is_you.then(|| you_badge(theme, seat, cx)));
    let marks: Vec<AnyElement> = marks.collect();
    let selected = Selected {
        seat,
        joined_at: row.joined_at,
    };
    let (gap, loss, traffic) = link_cells(theme, row, cx);
    let flags = if row.flags == 0 {
        div().text_color(theme.text_faint).child("0")
    } else {
        badge(row.flags.to_string(), theme.warning, theme.warning_soft)
    };
    let flags = div()
        .id(SharedString::from(seat.element("flags")))
        .tip(FLAGS_MEANING, cx)
        .child(flags);
    let accent = theme.accent;
    div()
        .id(SharedString::from(seat.element("player")))
        .flex()
        .items_center()
        .h(scaled(row_height(compact)))
        .pl_4()
        .border_t_1()
        .border_color(theme.border)
        .cursor_pointer()
        .tab_index(0)
        .hover(|style| style.bg(theme.surface_sunken))
        .focus_ring(move |style| style.border_color(accent))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.selected = Some(selected);
            cx.notify();
        }))
        .child(
            wide(PlayerColumn::Player)
                .flex()
                .items_center()
                .gap_2()
                // Clear of the address beside it.
                .pr_3()
                .children(role_icon(theme, row.role))
                .child(
                    div()
                        .id(SharedString::from(seat.element("name")))
                        .tip(format!("{name} · player {number}{role} · {version}"), cx)
                        .min_w_0()
                        .one_line()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .children(marks)
                .when(world_owner, |cell| {
                    cell.child(
                        div()
                            .id(SharedString::from(seat.element("world")))
                            .tip(WORLD_MEANING, cx)
                            .flex_none()
                            .child(icon(IconName::Globe, 13., theme.accent)),
                    )
                }),
        )
        .child(
            div()
                .id(SharedString::from(seat.element("address")))
                .tip(address.clone(), cx)
                .flex_1()
                .min_w_0()
                .pr_3()
                .font_family(MONO)
                .text_size(scaled(13.))
                // Cut short inside the padding, which text would otherwise run through.
                .child(div().one_line().child(address)),
        )
        .child(cell(wide(PlayerColumn::Connected)).child(clock(row.joined.elapsed())))
        .child(cell(wide(PlayerColumn::Gap)).child(gap))
        .child(cell(wide(PlayerColumn::Loss)).child(loss))
        .child(
            cell(wide(PlayerColumn::Traffic))
                .text_size(scaled(13.))
                .child(traffic),
        )
        .child(wide(PlayerColumn::Flags).child(flags))
        .into_any_element()
}

/// Kick, Ban and the way in to a player's details, in a cell of their own beside the row: the
/// row scrolls sideways in a narrow window, and these must stay in reach.
pub(super) fn row_actions(
    theme: &Theme,
    row: &PlayerRow,
    look: RowLook,
    cx: &mut Context<Panel>,
) -> AnyElement {
    let seat = row.seat();
    let selected = Selected {
        seat,
        joined_at: row.joined_at,
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .h(scaled(row_height(look.compact)))
        .pl_2()
        .pr_4()
        .border_t_1()
        .border_color(theme.border)
        .children(moderation_buttons(seat, true, look.icons, cx))
        .child(
            column_of(f32::from(OPEN))
                .id(SharedString::from(seat.element("open")))
                .tip("Their details: link charts and what they did", cx)
                .flex()
                .justify_end()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected = Some(selected);
                    cx.notify();
                }))
                .child(icon(IconName::ChevronRight, 16., theme.text_faint)),
        )
        .into_any_element()
}

/// A row's height, at 100%: the same for its data and for the cell of buttons beside it.
fn row_height(compact: bool) -> f32 {
    if compact { 40. } else { 52. }
}

/// A row's longest gap, loss and traffic, the first two colored and explained.
fn link_cells(
    theme: &Theme,
    row: &PlayerRow,
    cx: &App,
) -> (impl IntoElement, impl IntoElement, String) {
    let who = row.seat();
    let link = row.link.as_ref();
    // The server measures no round trips (bridges ping it, not the reverse), but it does see
    // the longest wait between a player's updates, which is what makes them stutter for others.
    let measured_gap = link
        .filter(|link| link.gaps.count > 0)
        .map(|link| link.gaps.max);
    let gap = measured(
        theme,
        (who.element("gap"), health::update_gap_scale()),
        measured_gap.map_or_else(|| "—".to_owned(), millis),
        measured_gap.map_or(Health::Good, health::update_gap),
        cx,
    );
    let loss = measured(
        theme,
        (who.element("loss"), health::packet_loss_scale()),
        link.map_or_else(
            || "—".to_owned(),
            |link| format!("{:.1}%", link.losses.rate() * 100.0),
        ),
        link.map_or(Health::Good, |link| health::packet_loss(link.losses.rate())),
        cx,
    );
    let traffic = link.map_or_else(
        || "—".to_owned(),
        |link| {
            let (sent, received) = link.byte_rates();
            // As the server counts: in from this player, out to them.
            format!("{} / {}", byte_rate(received), byte_rate(sent))
        },
    );
    (gap, loss, traffic)
}

/// A measurement, in the warning or danger color when it is out of its usual range, with the
/// range explained on hover. `tip` is the cell's id and that explanation.
fn measured(
    theme: &Theme,
    tip: (String, String),
    text: String,
    health: Health,
    cx: &App,
) -> impl IntoElement {
    let (id, explain) = tip;
    div()
        .id(SharedString::from(id))
        .tip(explain, cx)
        .when_some(theme.health(health), |cell, color| {
            cell.text_color(color).font_weight(FontWeight::SEMIBOLD)
        })
        .child(text)
}

/// A column `width` wide at 100%, which neither grows nor gives way.
fn column_of(width: f32) -> Div {
    div().flex_none().w(scaled(width))
}

/// A column's cell of text, which a column made too narrow for it cuts short, clear of the
/// column beside it.
fn cell(column: Div) -> Div {
    column.pr_2().one_line()
}

impl Panel {
    /// Column headings, each sorting by its column and explaining it on hover, with a line
    /// between each two that changes a column's width.
    pub(super) fn players_header(&self, theme: &Theme, cx: &Context<Self>) -> AnyElement {
        let sort = self.player_sort;
        let widths = &self.preferences.player_widths;
        let heading = |sorts: PlayerColumn, text: &str, explain: String| {
            let cell = sort_heading(
                theme,
                SharedString::from(format!("heading-{text}")),
                text,
                (sort.column == sorts).then_some(sort.order),
                &explain,
                cx.listener(move |this, _, _, cx| {
                    this.player_sort = this.player_sort.select(sorts);
                    this.remember_views();
                    cx.notify();
                }),
                cx,
            );
            // As wide as its column in the rows: the address takes the rest there too.
            let column = match widths.of(sorts) {
                Some(width) => column_of(f32::from(width)),
                None => div().flex_1().min_w_0(),
            };
            // The line at its right edge, between it and the next column's heading.
            let line = columns::line_after(sorts).map(|(changed, rightward)| {
                self.column_handle(theme, (TableColumn::Player(changed), rightward), cx)
            });
            column
                .relative()
                .h_full()
                .flex()
                .items_center()
                .overflow_hidden()
                .pr(scaled(COLUMN_HANDLE_WIDTH))
                .child(cell)
                .children(line)
                .into_any_element()
        };
        header_row(theme, heading)
    }
}

/// The table's headings in their row, each made by `heading` from its column, its words and
/// what it means.
fn header_row(
    theme: &Theme,
    heading: impl Fn(PlayerColumn, &str, String) -> AnyElement,
) -> AnyElement {
    let player = heading(
        PlayerColumn::Player,
        "PLAYER",
        "Who they are, with the host's or a moderator's mark; sorts by their number in the \
         session, given as they join"
            .to_owned(),
    );
    let address = heading(
        PlayerColumn::Address,
        "ADDRESS",
        "The IP address and port they connect from; a ban refuses the IP address".to_owned(),
    );
    let connected = heading(
        PlayerColumn::Connected,
        "CONNECTED",
        "How long since they joined".to_owned(),
    );
    let gap = heading(
        PlayerColumn::Gap,
        "LONGEST GAP",
        format!("{GAP_MEANING} {}", health::update_gap_scale()),
    );
    let loss = heading(
        PlayerColumn::Loss,
        "LOSS",
        format!("{LOSS_MEANING} {}", health::packet_loss_scale()),
    );
    let traffic = heading(
        PlayerColumn::Traffic,
        "TRAFFIC IN / OUT",
        "What comes from their game each second / what goes to it, by their latest report; \
         sorts by what comes in"
            .to_owned(),
    );
    let flags = heading(PlayerColumn::Flags, "FLAGS", FLAGS_MEANING.to_owned());
    div()
        .flex()
        .items_center()
        .h(scaled(HEADER_HEIGHT))
        .pl_4()
        .bg(theme.surface_sunken)
        .text_size(scaled(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_muted)
        .child(player)
        .child(address)
        .child(connected)
        .child(gap)
        .child(loss)
        .child(traffic)
        .child(flags)
        .into_any_element()
}
