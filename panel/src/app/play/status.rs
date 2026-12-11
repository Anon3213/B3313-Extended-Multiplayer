//! How the session goes: its state, its link, what happened lately, and its chat.

use super::{PlayState, Standing, StateWords, sentence, standing_color};
use crate::app::chat::{Chat, ChatBox};
use crate::app::roles::{role_icon, role_meaning};
use crate::app::{Page, Panel};
use crate::crash::Noted;
use crate::format::{self, byte_rate, clock, millis};
use crate::icons::IconName;
use crate::theme::{MONO, Theme, scaled};
use crate::widgets::{Button, OneLine as _, Tip, Tone, card, card_header, dot};
use b3313_bridge::session::HEADLINE_MOST;
use b3313_protocol::{HitKind, MAX_MESSAGE_LENGTH, Message, PlayerId};
use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*};
use std::time::Instant;

/// What Save a report does, where its button is hovered.
const REPORT_MEANING: &str = "Saves what the panel and your session did lately to a file, to \
                              send with a problem you saw. IP addresses, server names, \
                              players' names, the chat and passwords are left out, and \
                              nothing is sent anywhere: the file is yours to pass on.";

impl Panel {
    /// How the session goes: its state, its link, and what happened lately.
    pub(super) fn render_play_status(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        card(theme)
            .p_5()
            .gap_4()
            .child(self.play_state(theme, cx))
            .children(self.render_mods_offer(theme, cx))
            .children(self.render_link(theme))
            .children(self.render_play_events(theme))
            .child(
                div().flex().child(
                    Button::new("save-session-report", "Save a report")
                        .icon(IconName::FileText)
                        .tone(Tone::Quiet)
                        .small()
                        .tooltip(REPORT_MEANING)
                        .on_click(cx.listener(|this, _, _, cx| this.save_session_report(cx))),
                ),
            )
            .into_any_element()
    }

    /// Where the session is, in a heading and a line under it. When the game closed, hovering
    /// the line shows what the system said of it.
    pub(in crate::app) fn play_state(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let more = match &self.play.state {
            PlayState::Ended {
                left: false,
                detail: Some(detail),
                ..
            } => Some(self.shown_text(detail)),
            _ => None,
        };
        let words = self.play.words();
        let headline = words.headline.to_owned();
        let blocker = self.join_blocker(cx);
        let ready = self.play.state == PlayState::Idle && blocker.is_none();
        let (title, detail) = match &self.play.state {
            PlayState::Idle => match blocker {
                Some(blocker) => (headline, blocker),
                None => (
                    "Ready to join".to_owned(),
                    "Select Join, or press Enter in a field.".to_owned(),
                ),
            },
            PlayState::WaitingForGame | PlayState::Ended { left: true, .. } => {
                (headline, sentence(words.meaning))
            }
            PlayState::Joining => (
                headline,
                format!("Reaching {}…", self.shown_text(self.play.place())),
            ),
            PlayState::Reconnecting { until } => (
                headline,
                format!(
                    "{} went silent. Your game plays on alone; trying for {} more.",
                    self.shown_text(self.play.place()),
                    time_left(*until)
                ),
            ),
            PlayState::Playing { player, since } => (
                format!("Playing as {}", self.shown_text(&self.play.called(*player))),
                format!(
                    "On {} for {}",
                    self.shown_text(self.play.place()),
                    clock(since.elapsed())
                ),
            ),
            PlayState::Ended { reason, .. } => (headline, self.shown_text(reason)),
        };
        let color = if ready {
            theme.accent
        } else {
            standing_color(theme, words.standing)
        };
        let line = div()
            .id("play-state-detail")
            .text_size(scaled(13.))
            .text_color(theme.text_muted)
            .child(detail);
        let line = match more {
            Some(more) => line.tip(more, cx),
            None => line,
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div().flex().items_center().gap_2().child(dot(color)).child(
                    div()
                        .text_size(scaled(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                ),
            )
            .child(line)
    }

    /// The link's last report, in a row: round trip, loss, and traffic each way.
    pub(in crate::app) fn render_link(&self, theme: &Theme) -> Option<AnyElement> {
        let link = self.play.link.as_ref()?;
        let (sent, received) = link.byte_rates();
        let round_trip = link
            .round_trips
            .mean()
            .map_or_else(|| "—".to_owned(), millis);
        let facts = [
            ("Round trip", round_trip),
            ("Loss", format!("{:.1}%", link.losses.rate() * 100.0)),
            ("Sent", byte_rate(sent)),
            ("Received", byte_rate(received)),
        ];
        Some(
            div()
                .flex()
                .flex_wrap()
                .gap_8()
                .pt_3()
                .border_t_1()
                .border_color(theme.border)
                .children(facts.into_iter().map(|(name, value)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_size(scaled(12.))
                                .text_color(theme.text_muted)
                                .child(name),
                        )
                        .child(
                            div()
                                .text_size(scaled(16.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(value),
                        )
                }))
                .into_any_element(),
        )
    }

    fn render_play_events(&self, theme: &Theme) -> Option<AnyElement> {
        if self.play.events.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .pt_3()
                .border_t_1()
                .border_color(theme.border)
                .children(self.play_event_rows(theme))
                .into_any_element(),
        )
    }

    /// What happened in the session lately, newest first, a row each.
    pub(in crate::app) fn play_event_rows(&self, theme: &Theme) -> Vec<Div> {
        let rows = self.play.events.iter().map(|(at, text)| {
            div()
                .flex()
                .gap_3()
                .when(self.preferences.compact, Styled::py_0p5)
                .when(!self.preferences.compact, Styled::py_1)
                .text_size(scaled(13.))
                .child(
                    div()
                        .w(scaled(96.))
                        .flex_none()
                        .font_family(MONO)
                        .text_size(scaled(12.))
                        .text_color(theme.text_faint)
                        .child(format::time_of_day(*at, self.hour24)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .one_line()
                        .child(self.shown_text(text)),
                )
        });
        rows.collect()
    }

    /// The chat, once joined: who is here, and the chat's box.
    pub(super) fn render_chat_card(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.play.bridge.is_none() && self.play.chat.is_empty() {
            return None;
        }
        // Where to type it is said here, as the game itself says it only once.
        let in_game = self.preferences.chat_key.map_or_else(String::new, |key| {
            format!(
                " In the game, {} opens the chat and / opens it for a command.",
                key.to_ascii_uppercase()
            )
        });
        let map = self.preferences.map_key.map_or_else(String::new, |key| {
            format!(" {} shows or hides the minimap.", key.to_ascii_uppercase())
        });
        let about = format!(
            "Everyone in the session sees what you send, here and in their games.{in_game}{map} \
             /help lists the commands."
        );
        Some(
            card(theme)
                .p_5()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap_3()
                        .child(
                            // Free to be narrower than its text, which then wraps and leaves
                            // the button its room.
                            div().flex_1().min_w_0().child(card_header(
                                theme,
                                "Chat",
                                Some(&about),
                            )),
                        )
                        // Beside what they change: the key that opens the chat in the game,
                        // and how long its lines stay there.
                        .child(
                            div().flex_none().child(
                                Button::new("chat-settings", "Chat settings")
                                    .small()
                                    .tone(Tone::Quiet)
                                    .icon(IconName::SlidersHorizontal)
                                    .tooltip(
                                        "The chat's key in the game and how long lines stay there, \
                                     on the Preferences page",
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.go_to(Page::Preferences, cx);
                                    })),
                            ),
                        ),
                )
                .child(self.play_people(theme, cx))
                .child(self.play_chat_box(theme, "play-chat", cx))
                .into_any_element(),
        )
    }

    /// Everyone in the session joined, each with the host's or a moderator's mark.
    pub(in crate::app) fn play_people(&self, theme: &Theme, cx: &gpui::App) -> Div {
        let people = self.play.roster.iter().map(|entry| {
            div()
                .id(SharedString::from(format!("person-{}", entry.player.get())))
                .tip(
                    format!(
                        "Player {}, a {}",
                        entry.player.get(),
                        role_meaning(entry.role)
                    ),
                    cx,
                )
                .flex()
                .items_center()
                .gap_1()
                .h(scaled(24.))
                .px_2()
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .text_size(scaled(12.))
                .children(role_icon(theme, entry.role))
                .child(self.shown_text(entry.name.as_str()))
        });
        div().flex().flex_wrap().gap_2().children(people)
    }

    /// Whether anyone is listed in the session joined.
    pub(in crate::app) fn play_has_people(&self) -> bool {
        !self.play.roster.is_empty()
    }

    /// The session's chat in its box, speaking as this PC's player. `id` tells the box on one
    /// page from the same chat's on another.
    pub(in crate::app) fn play_chat_box(
        &self,
        theme: &Theme,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let joined = self.play.bridge.is_some();
        let lines = self
            .play
            .chat
            .lines()
            .map(|entry| self.chat_line(theme, entry))
            .collect();
        let send = Button::new(SharedString::from(format!("{id}-send")), "Send")
            .icon(IconName::MessageSquare)
            .tone(Tone::Primary)
            .enabled(joined)
            .tooltip(if joined {
                "Sends the message to everyone (Enter)"
            } else {
                "Join a session on the Play page to chat"
            })
            .on_click(cx.listener(|this, _, _, cx| this.send_chat(cx)))
            .into_any_element();
        let empty = if joined {
            "Nothing has been said yet."
        } else {
            "Not in a session. Join one on the Play page to chat."
        };
        let chat_box = ChatBox {
            chat: Chat::Session,
            id,
            empty,
        };
        self.chat_box(theme, chat_box, lines, (&self.play.say, send), cx)
    }

    /// The session this PC's player is in, in a few words, with the color that says how it
    /// stands: for the sidebar, where it shows on every page. None while there is none and
    /// has been none.
    pub(in crate::app) fn session_summary(&self, theme: &Theme) -> Option<(String, gpui::Hsla)> {
        let words = self.play.words();
        let text = match &self.play.state {
            // None to speak of: never joined, or left by choice.
            _ if words.standing == Standing::Out => return None,
            PlayState::Reconnecting { until } => {
                format!("{} · {}", words.headline, time_left(*until))
            }
            PlayState::Playing { player, .. } => {
                playing_headline(&self.shown_text(&self.play.called(*player)))
            }
            // Only what happened: the sidebar has room for a few words, and the Play page
            // says why and what to do about it.
            PlayState::Ended { headline, .. } => (*headline).to_owned(),
            PlayState::Idle | PlayState::WaitingForGame | PlayState::Joining => {
                words.headline.to_owned()
            }
        };
        Some((text, standing_color(theme, words.standing)))
    }
}

impl Page {
    /// Whether the session is under way, for the sidebar's mark on Play.
    pub(in crate::app) fn play_mark(words: StateWords, theme: &Theme) -> Option<gpui::Hsla> {
        match words.standing {
            Standing::Busy | Standing::Playing => Some(standing_color(theme, words.standing)),
            Standing::Out | Standing::Failed => None,
        }
    }
}

/// Why the chat cannot carry `typed`, trimmed, as it is, if it cannot: it takes plain letters,
/// digits and signs only, which the game's font draws, and lines of `MAX_MESSAGE_LENGTH`
/// characters at most. Sent anyway, the line would arrive cut, or not at all.
pub(super) fn chat_refusal(typed: &str) -> Option<String> {
    let plain = typed
        .chars()
        .all(|character| character.is_ascii_graphic() || character == ' ');
    match Message::new(typed) {
        Some(line) if line.as_str() == typed => None,
        Some(_) if plain => Some(format!(
            "A line takes at most {MAX_MESSAGE_LENGTH} characters, to fit the chat"
        )),
        _ => Some("The chat takes plain letters only: no accents or emoji".to_owned()),
    }
}

/// A hit of `kind` between this player and `who`, `by_them` or by this player: "You punched
/// Luigi", "Luigi punched you".
pub(super) fn hit_text(who: &str, kind: HitKind, by_them: bool) -> String {
    let word = hit_word(kind);
    if by_them {
        format!("{who} {word} you")
    } else {
        format!("You {word} {who}")
    }
}

/// The same hit as a crash report keeps it, by the other player's number, as it leaves
/// players' names out: "You punched player 3".
pub(super) fn hit_noted(other: PlayerId, kind: HitKind, by_them: bool) -> Noted {
    let number = i64::from(other.get());
    let word = hit_word(kind);
    if by_them {
        Noted::fixed("Player ")
            .then_number(number)
            .then(" ")
            .then(word)
            .then(" you")
    } else {
        Noted::fixed("You ")
            .then(word)
            .then(" player ")
            .then_number(number)
    }
}

const fn hit_word(kind: HitKind) -> &'static str {
    match kind {
        HitKind::Punch => "punched",
        HitKind::Kick => "kicked",
        HitKind::Trip => "tripped",
    }
}

/// How long is left until `until`, as minutes and seconds: "1:40".
fn time_left(until: Instant) -> String {
    let left = until.saturating_duration_since(Instant::now()).as_secs();
    format!("{}:{:02}", left / 60, left % 60)
}

/// That this PC's player is in a session as `who`, in the few words the sidebar has room
/// for: without the name where it is too long for them, as a name may be 16 characters.
fn playing_headline(who: &str) -> String {
    let named = format!("Playing as {who}");
    if named.chars().count() <= HEADLINE_MOST {
        named
    } else {
        "Playing".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::{chat_refusal, playing_headline};
    use b3313_bridge::session::HEADLINE_MOST;
    use b3313_protocol::MAX_MESSAGE_LENGTH;

    #[test]
    fn the_chat_refuses_what_it_would_cut_or_drop_and_says_why() {
        assert_eq!(chat_refusal("meet at the castle, 2nd floor!"), None);
        assert_eq!(chat_refusal(&"x".repeat(MAX_MESSAGE_LENGTH)), None);
        // Cut to fit, it would arrive without its end: refused, saying how long a line may be.
        let long = chat_refusal(&"x".repeat(MAX_MESSAGE_LENGTH + 1));
        assert!(
            long.as_deref()
                .is_some_and(|why| why.contains(&MAX_MESSAGE_LENGTH.to_string())),
            "{long:?}"
        );
        // Accents would arrive dropped, and a line of nothing else not at all.
        for not_plain in ["héllo", "日本語", "\u{1f600}"] {
            let why = chat_refusal(not_plain);
            assert!(why.is_some() && why != long, "{not_plain}: {why:?}");
        }
    }

    #[test]
    fn the_sidebar_names_the_player_only_where_the_name_fits() {
        assert_eq!(playing_headline("Luigi"), "Playing as Luigi");
        // The name the server makes up for the last of sixteen players.
        assert_eq!(playing_headline("player 15"), "Playing as player 15");
        // A name as long as one may be, and one of letters that are not one byte each.
        for long in ["SixteenLettersOk", "ÉÉÉÉÉÉÉÉÉÉ"] {
            assert_eq!(playing_headline(long), "Playing", "{long}");
        }
        assert!(playing_headline("ÉÉÉÉÉÉÉÉÉ").chars().count() <= HEADLINE_MOST);
    }
}
