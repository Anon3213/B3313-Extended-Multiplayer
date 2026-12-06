//! The Bots page: whether a bot on this PC may play the player's own game, and games beside it
//! for bots to play in the player's session (`crate::bot_games`), started and stopped here.

use super::messages::ToastTone;
use super::overview::{hint, label};
use super::play::PlayState;
use super::preferences_page::choice;
use super::{Page, Panel, page_frame};
use crate::bot_games::{self, BotGame, Status};
use crate::emulator;
use crate::icons::IconName;
use crate::join::Request;
use crate::page_layout::ArrangedPage;
use crate::preferences::server_parts;
use crate::theme::{MONO, Theme, scaled};
use crate::widgets::{Button, OneLine as _, Tone, card, card_header, dot, switch};
use b3313_bridge::bots;
use b3313_protocol::secure::{PublicKey, join_code};
use b3313_protocol::{Rule, Rules};
use gpui::{AnyElement, ClipboardItem, Context, SharedString, div, prelude::*};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

/// The bot games: how many to start, those running, and the player's request for the session
/// they join, while the player is in one.
#[derive(Debug)]
pub(super) struct BotGames {
    count: u8,
    /// Whether their Marios follow the player until a bot takes over, or wait for one.
    follow: bool,
    games: Vec<BotGame>,
    joined_with: Option<Request>,
    /// Until when other programs are kept from taking the focus (`emulator::hold_focus`), while
    /// bot games' windows open, at the latest.
    focus_held_until: Option<Instant>,
    /// The port a bot connected to the player's own game on, as it was when the switch was
    /// turned off, which may have been set by hand in the panel's preferences: turned on again,
    /// it is that port again.
    own_port_when_off: Option<u16>,
    /// Whether the command shown for a model has it hear every player's chat, and not its
    /// own player's alone.
    hear_everyone: bool,
    /// What the player's session allows, as its server last said: no bot game is started
    /// while it has bots turned off, and those running leave by themselves.
    rules: Rules,
    /// When the window, asked to close, began closing the bot games, which it closes after.
    closing_since: Option<Instant>,
}

/// The longest the focus is held while bot games open; they are usually in the session, their
/// windows open, within a few seconds.
const FOCUS_HELD_FOR: Duration = Duration::from_secs(20);

/// How long the window waits for the bot games to close before another click on its close
/// button closes it at once. They close within seconds, a game still joining once it has
/// looked the server up; one that never does must not keep the window open for good.
const CLOSING_PATIENCE: Duration = Duration::from_secs(30);

impl Default for BotGames {
    fn default() -> Self {
        Self {
            count: 1,
            follow: false,
            games: Vec::new(),
            joined_with: None,
            focus_held_until: None,
            own_port_when_off: None,
            hear_everyone: false,
            rules: Rules::ALLOWED,
            closing_since: None,
        }
    }
}

impl BotGames {
    /// The port a bot connects to the player's own game on, by `bot_port`, the preference,
    /// which is None while that is not allowed: the port it would have once it is.
    fn own_port(&self, bot_port: Option<u16>) -> u16 {
        bot_port
            .or(self.own_port_when_off)
            .unwrap_or(bots::DEFAULT_PORT)
    }

    /// Turns `bot_port`, the preference, off, keeping its port, or on again with that port.
    fn switch_own(&mut self, bot_port: &mut Option<u16>) {
        *bot_port = match bot_port.take() {
            Some(port) => {
                self.own_port_when_off = Some(port);
                None
            }
            None => Some(self.own_port(None)),
        };
    }

    /// Keeps the player's request as they join, for bot games to join the same session.
    pub(super) fn joining(&mut self, request: Request) {
        self.joined_with = Some(request);
    }

    /// Has bot games join the player's server by its key, once the player's join learned it,
    /// so that they join this server and no other at its address, as the player did.
    pub(super) fn server_key(&mut self, key: &PublicKey) {
        if let Some(request) = &mut self.joined_with {
            let place = server_parts(&request.server).0.to_owned();
            request.server = join_code(&place, key);
        }
    }

    /// Closes every bot game, as the player's session ends, and starts none until the player
    /// joins again, whose session allows what its server says.
    pub(super) fn end_session(&mut self) {
        self.joined_with = None;
        self.rules = Rules::ALLOWED;
        self.stop_games();
    }

    /// Takes in what the player's session allows, as its server says.
    pub(super) const fn session_rules(&mut self, rules: Rules) {
        self.rules = rules;
    }

    /// Whether the player's session lets bot games join it.
    const fn allows_bots(&self) -> bool {
        self.rules.allows(Rule::Bots)
    }

    /// Takes every bot game out of the session and closes it. Done on a thread of its own:
    /// each waits for its session to leave and its emulator to close, which the window is not
    /// to wait for.
    fn stop_games(&mut self) {
        let games = self.take_games();
        if !games.is_empty() {
            // Should no thread start, they are closed here, the window waiting.
            let _ = std::thread::Builder::new()
                .name("b3313-bot-games".to_owned())
                .spawn(move || drop(games));
        }
    }

    /// Takes every bot game away, for whoever takes them to close by dropping them: each
    /// waits for its session to leave and its emulator to close.
    fn take_games(&mut self) -> Vec<BotGame> {
        self.release_focus();
        std::mem::take(&mut self.games)
    }

    /// Whether the window, asked to close, is to wait for the bot games it is closing: until
    /// they are closed, or `CLOSING_PATIENCE` has passed, `now` being the time asked again.
    pub(super) fn window_waits(&self, now: Instant) -> bool {
        self.closing_since
            .is_some_and(|since| now.saturating_duration_since(since) < CLOSING_PATIENCE)
    }

    /// How many bot games are running, in the session or on the way.
    pub(super) fn running(&self) -> usize {
        self.counts().1
    }

    /// Takes in what each bot game's session reported; whether anything changed.
    pub(super) fn poll(&mut self) -> bool {
        // Every game is polled, whatever the others report.
        let mut changed = false;
        for game in &mut self.games {
            changed |= game.poll();
        }
        // Once every window is open, as it is when its game is in the session, or ended.
        let opened = self
            .games
            .iter()
            .all(|game| matches!(game.status, Status::Playing(_) | Status::Ended(_)));
        let overdue = self
            .focus_held_until
            .is_some_and(|until| Instant::now() >= until);
        if opened || overdue {
            self.release_focus();
        }
        changed
    }

    /// Keeps the focus from the bot games' windows as they open (`emulator::hold_focus`).
    fn hold_focus(&mut self) {
        emulator::hold_focus(true);
        self.focus_held_until = Some(Instant::now() + FOCUS_HELD_FOR);
    }

    fn release_focus(&mut self) {
        if self.focus_held_until.take().is_some() {
            emulator::hold_focus(false);
        }
    }

    /// How many bot games are in the session, and how many are running at all.
    fn counts(&self) -> (usize, usize) {
        let playing = self
            .games
            .iter()
            .filter(|game| matches!(game.status, Status::Playing(_)))
            .count();
        let running = self
            .games
            .iter()
            .filter(|game| !matches!(game.status, Status::Ended(_)))
            .count();
        (playing, running)
    }
}

/// The `b3313-bridge` beside this program, which a model plays through (`b3313-bridge mcp`),
/// if it is there: looked for once, as the page is drawn far more often than the program is
/// put there.
static BRIDGE_PROGRAM: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
    let name = if cfg!(windows) {
        "b3313-bridge.exe"
    } else {
        "b3313-bridge"
    };
    let bridge = std::env::current_exe().ok()?.parent()?.join(name);
    bridge.is_file().then_some(bridge)
});

/// What follows the program's name for a model to play the game at `port`: the port is named
/// only when it is not the one the bridge takes unasked.
/// The model hears its own player alone unless `everyone` is to be heard, which is said.
fn mcp_arguments((port, everyone): (u16, bool)) -> Vec<String> {
    let mut arguments = vec!["mcp".to_owned()];
    if port != bots::DEFAULT_PORT {
        arguments.extend(["--bot-port".to_owned(), port.to_string()]);
    }
    if everyone {
        arguments.extend(["--hear".to_owned(), "everyone".to_owned()]);
    }
    arguments
}

/// The command that tells Claude Code of the game at a port, played through `bridge`, and
/// whether the model hears everyone in the chat.
fn claude_code_command(bridge: &Path, game: (u16, bool)) -> String {
    format!(
        "claude mcp add b3313 -- \"{}\" {}",
        bridge.display(),
        mcp_arguments(game).join(" ")
    )
}

/// The same for Claude Desktop: the entry to add under `mcpServers` in its file of servers.
fn claude_desktop_entry(bridge: &Path, game: (u16, bool)) -> String {
    let quoted = |text: &str| format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""));
    let arguments: Vec<String> = mcp_arguments(game).iter().map(|one| quoted(one)).collect();
    format!(
        "\"b3313\": {{\n  \"command\": {},\n  \"args\": [{}]\n}}",
        quoted(&bridge.display().to_string()),
        arguments.join(", ")
    )
}

/// What a player is told below the setup for a model: where a bot game differs, and what a
/// model costs them and sends away.
fn model_notes(theme: &Theme) -> [gpui::Div; 2] {
    [
        hint(
            theme,
            "For a bot game, add --bot-port and the port Bot games lists for it, and --hear and \
             your name, as its own player is the bot. BOTS.md, beside this program, has the \
             tools a model gets and how to run one safely.",
        ),
        hint(
            theme,
            "What Claude is shown of the game goes to Anthropic, as all it works on does: \
             pictures of the game, players' names and the chat it hears. Everything it does \
             counts against your Claude plan or is paid for by use, pictures and waiting for \
             the chat too, so stop it when you are done.",
        ),
    ]
}

impl Panel {
    /// Closes the bot games off the panel's thread, the window standing meanwhile, and then
    /// the window, however that thread ends: as the panel closes, when the program ends with
    /// the window and would cut short a thread left closing them.
    pub(super) fn close_window_after_bot_games(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let games = self.play.bots.take_games();
        if games.is_empty() {
            window.remove_window();
            return;
        }
        let (sender, closed) = mpsc::channel::<()>();
        // On a thread of its own, as each game waits for its session and its emulator. Should
        // none start, the games, moved into it, are closed here as it is given up.
        let started = std::thread::Builder::new()
            .name("b3313-bot-games".to_owned())
            .spawn(move || {
                drop(games);
                let _ = sender.send(());
            });
        if started.is_err() {
            window.remove_window();
            return;
        }
        // Another click on the close button waits for them meanwhile (`window_waits`).
        self.play.bots.closing_since = Some(Instant::now());
        cx.spawn_in(window, async move |this, cx| {
            // Closed, or the thread ended without a word, as by a panic: the window goes either
            // way.
            while matches!(closed.try_recv(), Err(TryRecvError::Empty)) {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
            let _ = this.update_in(cx, |_, window, _| window.remove_window());
        })
        .detach();
    }

    pub(super) fn render_bots_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.global::<Theme>();
        let subtitle = match self.play.bots.counts() {
            (_, 0) => "Programs on this PC that play B3313 in your session".to_owned(),
            (playing, running) => format!("{playing} of {running} bot games in the session"),
        };
        let panels = vec![
            ("yours", Some(self.render_own_bot(&theme, cx))),
            ("games", Some(self.render_bot_games(&theme, cx))),
            ("model", Some(self.render_model_setup(&theme, cx))),
        ];
        let body = self.arranged(&theme, ArrangedPage::Bots, panels, cx);
        let actions = vec![self.arrange_button(ArrangedPage::Bots, cx)];
        page_frame(&theme, "Bots", subtitle, actions, (body, &self.page_scroll))
    }

    /// Whether a bot on this PC may play the player's own game.
    fn render_own_bot(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let port = self.play.bots.own_port(self.preferences.bot_port);
        let detail = format!(
            "While you are in a session, a program on this PC alone can connect to \
             127.0.0.1:{port} and play your game: see it, hold its controller, chat, and send \
             Mario about. BOTS.md, beside this program, says how to write one. Applies the \
             next time you join."
        );
        card(theme)
            .p_5()
            .gap_4()
            .child(card_header(
                theme,
                "Your game",
                Some("For a bot that plays your own game, with you watching or taking turns."),
            ))
            .child(switch(
                theme,
                "bot-port",
                "Let a bot play your game",
                &detail,
                self.preferences.bot_port.is_some(),
                cx.listener(|this, _, _, cx| {
                    this.play.bots.switch_own(&mut this.preferences.bot_port);
                    this.save_preferences();
                    cx.notify();
                }),
            ))
            .into_any_element()
    }

    /// How to give a model such as Claude the player's game: the command for Claude Code, shown
    /// and copied, and the entry for Claude Desktop's list of servers, copied.
    fn render_model_setup(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let port = self.play.bots.own_port(self.preferences.bot_port);
        let Some(bridge) = BRIDGE_PROGRAM.as_deref() else {
            return card(theme)
                .p_5()
                .gap_3()
                .child(card_header(theme, "For a model", None))
                .child(hint(
                    theme,
                    "b3313-bridge is not beside this program, and it is what a model plays \
                     through. BOTS.md has the setup.",
                ))
                .into_any_element();
        };
        let everyone = self.play.bots.hear_everyone;
        let command = claude_code_command(bridge, (port, everyone));
        let entry = claude_desktop_entry(bridge, (port, everyone));
        let copy = |id: &'static str, text: &'static str, copied: String, said: &'static str| {
            Button::new(id, text)
                .small()
                .icon(IconName::Copy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    this.show_toast(ToastTone::Success, said.to_owned());
                    cx.notify();
                }))
        };
        card(theme)
            .p_5()
            .gap_3()
            .child(card_header(
                theme,
                "For a model",
                Some(
                    "Claude can be the bot, with no program written. Tell it of your game once, \
                     then turn on Let a bot play your game and join a session.",
                ),
            ))
            .child(switch(
                theme,
                "model-hear-everyone",
                "Claude hears every player",
                "Off, Claude is told only what you say in the chat, and that others spoke but \
                 not what they said. On, anyone in the session can ask things of it, and a \
                 Claude that can reach your files could be asked for those: turn it on only \
                 in a session of people you trust. It is part of the command below, so give \
                 Claude the command again after changing it.",
                everyone,
                cx.listener(|this, _, _, cx| {
                    this.play.bots.hear_everyone = !this.play.bots.hear_everyone;
                    cx.notify();
                }),
            ))
            .child(label(theme, "Claude Code: run this in a terminal"))
            .child(
                div()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(theme.hover)
                    .font_family(MONO)
                    .text_sm()
                    .child(self.shown_text(&command)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(copy(
                        "model-copy-code",
                        "Copy the command",
                        command.clone(),
                        "Command copied",
                    ))
                    .child(
                        copy(
                            "model-copy-desktop",
                            "Copy for Claude Desktop",
                            entry,
                            "Entry copied",
                        )
                        .tone(Tone::Quiet)
                        .tooltip(
                            "The entry for \"mcpServers\" in claude_desktop_config.json; start \
                             Claude Desktop again after adding it",
                        ),
                    ),
            )
            .children(model_notes(theme))
            .into_any_element()
    }

    /// Games beside the player's for bots to play: how many to start, or those running.
    fn render_bot_games(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let changes: Vec<&str> = emulator::bot_changes().collect();
        let about = format!(
            "Games beside yours for bots on this PC to play, each a player of its own in your \
             session. Each is your game in an emulator of its own. {} Each takes about a tenth \
             of a processor core and 600 MB of memory, and a player's place on the server. \
             They close when you stop them or leave.",
            changes.join(" ")
        );
        let in_session = matches!(self.play.state, PlayState::Playing { .. })
            && self.play.bots.joined_with.is_some();
        let body = if !self.play.bots.games.is_empty() {
            self.bot_game_rows(theme, cx)
        } else if in_session && !self.play.bots.allows_bots() {
            div().child(hint(
                theme,
                "Your session has bots turned off, so no bot game can join it. Its host can \
                 allow them again with /allow bots in the chat.",
            ))
        // Once the player is in, not while their game is still being built or started: a bot
        // game copies the player's ROM, which may be the one being replaced.
        } else if in_session {
            self.bot_game_starter(theme, cx)
        } else {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(hint(
                    theme,
                    "Join a session on the Play page first: bot games join the one you are in.",
                ))
                .child(
                    Button::new("bot-games-play", "Go to Play")
                        .small()
                        .tone(Tone::Quiet)
                        .icon(IconName::Gamepad)
                        .on_click(cx.listener(|this, _, _, cx| this.go_to(Page::Play, cx))),
                )
        };
        card(theme)
            .p_5()
            .gap_3()
            .child(card_header(theme, "Bot games", Some(&about)))
            .child(body)
            .into_any_element()
    }

    /// Starts as many bot games as chosen, in the session the player is in.
    fn start_bot_games(&mut self, cx: &mut Context<Self>) {
        let Some(mut joined) = self.play.bots.joined_with.clone() else {
            return;
        };
        // The panel's own server as it runs now, not as it ran when the player joined: it may
        // have been stopped, or started again elsewhere, since.
        joined.hosting = self.hosting();
        if !matches!(self.play.state, PlayState::Playing { .. }) || !self.play.bots.allows_bots() {
            return;
        }
        // By the name the server gave the player, which may not be the one typed.
        let follow = match self.play.state {
            PlayState::Playing { player, .. } if self.play.bots.follow => {
                Some(self.play.called(player))
            }
            _ => None,
        };
        // Pressing Start leaves the panel in front, so it may keep the windows from taking
        // the focus as they open.
        self.play.bots.hold_focus();
        for number in 1..=self.play.bots.count {
            // After the port the player's own bridge was started with, which the switch may
            // have changed since: the bridge keeps it until the session ends.
            let started = bot_games::port(joined.bot_port, number)
                .ok_or_else(|| "No port is left after yours for a bot game.".to_owned())
                .and_then(|port| BotGame::start(&joined, number, port, follow.clone()));
            match started {
                Ok(game) => self.play.bots.games.push(game),
                Err(message) => {
                    self.report_problem(message);
                    break;
                }
            }
        }
        cx.notify();
    }

    /// How many to start, and the button that starts them.
    fn bot_game_starter(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let count = self.play.bots.count;
        let step = |id: &'static str, text: &'static str, to: u8, tip: &str| {
            let enabled = (1..=bot_games::MOST).contains(&to) && to != count;
            Button::new(id, text)
                .small()
                .enabled(enabled)
                .tooltip(tip.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.play.bots.count = to;
                    cx.notify();
                }))
                .into_any_element()
        };
        let games = if count == 1 { "game" } else { "games" };
        let follow = self.play.bots.follow;
        let what = [
            (
                false,
                "Wait for a bot",
                "They stay at the title screen until a bot connects and plays them",
            ),
            (
                true,
                "Follow you",
                "Their Marios get into the game and follow yours, through paintings and doors, \
                 until a bot connects and takes over",
            ),
        ]
        .into_iter()
        .map(|(on, text, tip)| {
            choice(
                SharedString::from(format!("bot-games-follow-{on}")),
                text,
                on == follow,
                tip,
                cx.listener(move |this, _, _, cx| {
                    this.play.bots.follow = on;
                    cx.notify();
                }),
            )
        });
        let starter = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(step(
                "bot-games-fewer",
                "−",
                count.saturating_sub(1),
                "One fewer",
            ))
            .child(
                div()
                    .flex()
                    .justify_center()
                    .w(scaled(32.))
                    .child(label(theme, &count.to_string())),
            )
            .child(step(
                "bot-games-more",
                "+",
                count.saturating_add(1),
                &format!("One more, up to {}", bot_games::MOST),
            ))
            .child(
                Button::new("bot-games-start", format!("Start {count} bot {games}"))
                    .small()
                    .icon(IconName::Play)
                    .tooltip(
                        "Starts them, each in an emulator of its own, and joins them to your \
                         session",
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.start_bot_games(cx))),
            );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(label(theme, "When they join"))
                    .children(what),
            )
            .child(starter)
    }

    /// Each bot game: its name, where its bot connects, and where its session is; and the
    /// button that stops them all.
    fn bot_game_rows(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let rows = self.play.bots.games.iter().map(|game| {
            let color = match game.status {
                Status::Playing(_) if game.has_bot => theme.success,
                Status::Playing(_) => theme.accent,
                Status::Ended(_) => theme.danger,
                _ => theme.warning,
            };
            let doing = match (&game.following, game.has_bot) {
                (_, true) => "a bot is connected".to_owned(),
                (Some(name), false) => format!("following {}", self.shown_text(name)),
                (None, false) => "waiting for a bot".to_owned(),
            };
            let detail = match (&game.status, game.address) {
                (Status::Ended(_), _) => self.shown_text(&game.status.describe()),
                (status, Some(address)) => format!(
                    "{}; {doing}; its bot connects to {}",
                    status.describe(),
                    self.shown_address(address),
                ),
                (status, None) => status.describe(),
            };
            div()
                .flex()
                .items_center()
                .gap_3()
                .min_w_0()
                .child(dot(color))
                .child(
                    div()
                        .flex_none()
                        .w(scaled(56.))
                        .child(label(theme, &game.name)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(hint(theme, &detail).one_line()),
                )
        });
        div().flex().flex_col().gap_2().children(rows).child(
            // A row of its own, so the button is as wide as its words.
            div().pt_1().flex().child(
                Button::new("bot-games-stop", "Stop bot games")
                    .small()
                    .icon(IconName::Square)
                    .tone(Tone::Danger)
                    .tooltip("Takes them out of the session and closes their emulators")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.play.bots.stop_games();
                        cx.notify();
                    })),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{BotGames, CLOSING_PATIENCE, claude_code_command, claude_desktop_entry};
    use b3313_bridge::bots;
    use std::path::Path;
    use std::time::{Duration, Instant};

    /// Another click on the close button waits while the bot games close, but not for good.
    #[test]
    fn the_window_waits_for_the_bot_games_it_is_closing_for_a_while() {
        let now = Instant::now();
        let mut games = BotGames::default();
        assert!(!games.window_waits(now), "nothing is being closed");
        games.closing_since = Some(now);
        assert!(games.window_waits(now + Duration::from_secs(1)));
        assert!(!games.window_waits(now + CLOSING_PATIENCE));
    }

    #[test]
    fn a_model_is_given_the_bridge_and_the_port_only_when_it_is_not_the_usual() {
        let bridge = Path::new(r"C:\Games\B3313 \b3313-bridge.exe");
        // Unless everyone is to be heard, nothing says so: the model hears its player alone.
        assert_eq!(
            claude_code_command(bridge, (bots::DEFAULT_PORT, false)),
            r#"claude mcp add b3313 -- "C:\Games\B3313 \b3313-bridge.exe" mcp"#
        );
        assert!(claude_code_command(bridge, (33131, false)).ends_with(" mcp --bot-port 33131"));
        assert!(
            claude_code_command(bridge, (bots::DEFAULT_PORT, true))
                .ends_with(" mcp --hear everyone")
        );
        // In Claude Desktop's file the path is JSON, its backslashes doubled.
        assert_eq!(
            claude_desktop_entry(bridge, (33131, true)),
            "\"b3313\": {\n  \"command\": \"C:\\\\Games\\\\B3313 \\\\b3313-bridge.exe\",\n  \
             \"args\": [\"mcp\", \"--bot-port\", \"33131\", \"--hear\", \"everyone\"]\n}"
        );
    }

    #[test]
    fn the_switch_turned_on_again_gives_back_the_port_it_had() {
        let mut games = BotGames::default();
        // As set by hand in the panel's preferences.
        let mut bot_port = Some(40_000);
        games.switch_own(&mut bot_port);
        assert_eq!(bot_port, None);
        assert_eq!(games.own_port(bot_port), 40_000, "the port said meanwhile");
        games.switch_own(&mut bot_port);
        assert_eq!(bot_port, Some(40_000));
        // Never set, it is the usual one.
        let mut never_set = None;
        BotGames::default().switch_own(&mut never_set);
        assert_eq!(never_set, Some(bots::DEFAULT_PORT));
    }
}
