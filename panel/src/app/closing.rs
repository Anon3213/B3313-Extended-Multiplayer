//! Closing the window: what it would lose, asked first, and what it closes before it goes.

use super::Panel;
use super::messages::ToastTone;
use crate::preferences::WindowPlacement;
use gpui::{Context, Window, WindowBounds};
use std::sync::mpsc::TryRecvError;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Why something that starts what the window would take away as it goes cannot, said on its
/// button while the window closes.
pub(super) const CLOSING: &str = "The panel is closing";

/// How long the window waits for what it closes first before another click on its close
/// button closes it at once. The bot games close within seconds, a game still joining once it
/// has looked the server up; one that never does must not keep the window open for good.
const CLOSING_PATIENCE: Duration = Duration::from_secs(30);

/// How long the window gives the recompiled game's download to end Windows' curl, which it
/// does within a fifth of a second; it waits no longer, as a download being unpacked runs to
/// its end first.
const DOWNLOAD_PATIENCE: Duration = Duration::from_secs(3);

/// Where closing the window stands.
#[derive(Debug, Default)]
pub(super) struct Closing {
    /// The user agreed to close, so closing does not ask again, and nothing the window would
    /// take away unasked is started meanwhile.
    agreed: bool,
    /// Since when the window waits for what it closes first, and what that is, in words.
    waiting: Option<(Instant, &'static str)>,
}

impl Closing {
    /// Whether the user agreed to close the window.
    pub(super) const fn agreed(&self) -> bool {
        self.agreed
    }

    /// What the window waits for to close, if, asked to close again at `now`, it is to wait
    /// still: until that is done, or `CLOSING_PATIENCE` has passed.
    fn waits_for(&self, now: Instant) -> Option<&'static str> {
        let (since, what) = self.waiting?;
        (now.saturating_duration_since(since) < CLOSING_PATIENCE).then_some(what)
    }
}

impl Panel {
    /// Lets the panel decide whether the window closes, as with settings not yet saved.
    pub(super) fn ask_before_closing(window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |this, cx| this.should_close(window, cx))
                .unwrap_or(true)
        });
    }

    fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Closing already, after what it closes first: closed now, the bot games would be
        // closed on this thread, the window standing still meanwhile.
        if let Some(what) = self.closing.waits_for(Instant::now()) {
            self.show_toast(ToastTone::Success, what.to_owned());
            cx.notify();
            return false;
        }
        let server_players = self.running.as_ref().map(|_| self.dashboard.player_count());
        let losses = closing_losses(
            server_players,
            self.play.in_session(),
            self.play.bots.running(),
            self.downloading(),
            self.form.is_dirty(),
        );
        if self.closing.agreed || losses.is_empty() {
            self.remember_window(window);
            return true;
        }
        Self::confirm(
            window,
            cx,
            "Close the panel?",
            &losses.join(" "),
            "Close",
            |this, window, cx| {
                this.closing.agreed = true;
                this.close_router_port();
                this.stop_now(cx);
                this.close_window_when_done(window, cx);
                cx.notify();
            },
        );
        false
    }

    /// Closes the bot games off the panel's thread and stops the recompiled game's download,
    /// the window standing meanwhile, and then the window: the program ends with it, and would
    /// cut short a thread left closing them, and leave the download's curl running.
    fn close_window_when_done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut bots = self.play.bots.stop_games();
        let download = self.stop_download();
        let what = match (&bots, &download) {
            (None, None) => {
                self.remember_window(window);
                window.remove_window();
                return;
            }
            (Some(_), _) => "Closing the bot games first; the panel closes once they have",
            (None, Some(_)) => "Stopping the download first; the panel closes once it has",
        };
        let since = Instant::now();
        // Another click on the close button waits for them meanwhile.
        self.closing.waiting = Some((since, what));
        cx.spawn_in(window, async move |this, cx| {
            loop {
                // Closed, or the thread ended without a word, as by a panic: done either way.
                if bots
                    .as_ref()
                    .is_some_and(|closed| !matches!(closed.try_recv(), Err(TryRecvError::Empty)))
                {
                    bots = None;
                }
                let download_ended = download.as_ref().is_none_or(JoinHandle::is_finished);
                if may_go(bots.is_none(), download_ended, since.elapsed()) {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
            // Last, so that what changed while the window waited is kept too.
            let _ = this.update_in(cx, |this, window, _| {
                this.remember_window(window);
                window.remove_window();
            });
        })
        .detach();
    }

    /// Saves where the window is and its size, to open there next time, and writes the
    /// preferences now, as the window is about to go.
    pub(super) fn remember_window(&mut self, window: &Window) {
        let (maximized, bounds) = match window.window_bounds() {
            WindowBounds::Windowed(bounds) => (false, bounds),
            // Full screen reopens maximized: the panel offers no full screen of its own.
            WindowBounds::Maximized(bounds) | WindowBounds::Fullscreen(bounds) => (true, bounds),
        };
        self.preferences.window = Some(WindowPlacement {
            maximized,
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
        });
        self.save_preferences();
        self.flush_preferences();
    }
}

/// Whether the window, closing, may go: once the bot games are closed, and the recompiled
/// game's download has ended, or after `DOWNLOAD_PATIENCE`, `waited` being how long it has.
fn may_go(bots_closed: bool, download_ended: bool, waited: Duration) -> bool {
    bots_closed && (download_ended || waited >= DOWNLOAD_PATIENCE)
}

/// What closing the window would lose, which asks the user first if anything: `server_players`,
/// the players on the server while it runs, `in_session`, whether this PC's player is in a
/// session, `bot_games`, how many bot games are running, `downloading`, whether the recompiled
/// game is being downloaded, and `unsaved`, whether the settings have changes not saved. A
/// running server always asks, as its owner may not have meant to stop it; it names players
/// only if any.
fn closing_losses(
    server_players: Option<usize>,
    in_session: bool,
    bot_games: usize,
    downloading: bool,
    unsaved: bool,
) -> Vec<String> {
    let mut losses = Vec::new();
    match server_players {
        Some(0) => losses.push("The server will stop.".to_owned()),
        Some(1) => {
            losses.push("The server will stop, disconnecting the one player on it.".to_owned());
        }
        Some(players) => losses.push(format!(
            "The server will stop, disconnecting the {players} players playing."
        )),
        // The session is the panel's to keep: a window closed by mistake would take the
        // player out of it without a word.
        None if in_session => {
            losses.push("You will leave the session; your game plays on alone.".to_owned());
        }
        None => {}
    }
    match bot_games {
        0 => {}
        1 => losses.push("The bot game will close.".to_owned()),
        games => losses.push(format!("The {games} bot games will close.")),
    }
    if downloading {
        losses.push("The download of B3313 Recompiled will stop.".to_owned());
    }
    if unsaved {
        losses.push("Unsaved settings will be lost.".to_owned());
    }
    losses
}

#[cfg(test)]
mod tests {
    use super::{CLOSING_PATIENCE, Closing, DOWNLOAD_PATIENCE, closing_losses, may_go};
    use std::time::{Duration, Instant};

    #[test]
    fn closing_asks_while_a_server_runs_and_names_players_only_if_any() {
        // Nothing to lose: closed without a question.
        assert_eq!(
            closing_losses(None, false, 0, false, false),
            Vec::<String>::new()
        );
        // A server with nobody on it still asks, without saying anyone is disconnected.
        let empty = closing_losses(Some(0), false, 0, false, false).join(" ");
        assert_ne!(empty, "");
        assert!(!empty.contains("disconnect"), "{empty}");
        let busy = closing_losses(Some(3), false, 0, false, false).join(" ");
        assert!(busy.contains("disconnecting the 3 players"), "{busy}");
        // Joined to another's server, and settings not saved.
        assert_eq!(closing_losses(None, true, 0, false, true).len(), 2);
        // Bot games running, which close with the panel.
        let bots = closing_losses(None, true, 2, false, false).join(" ");
        assert!(bots.contains("2 bot games"), "{bots}");
    }

    /// The recompiled game's download, which closing stops, is reason enough to ask.
    #[test]
    fn closing_asks_while_the_recompiled_game_downloads() {
        let download = closing_losses(None, false, 0, true, false);
        assert_eq!(download.len(), 1);
        assert!(download.join(" ").contains("download"), "{download:?}");
    }

    /// The window waits for the bot games however long they take, until clicked again, and
    /// for the download a moment at most.
    #[test]
    fn the_window_goes_once_the_bot_games_are_closed_and_the_download_ended_or_had_its_moment() {
        let soon = Duration::from_millis(100);
        assert!(may_go(true, true, soon));
        assert!(!may_go(false, true, soon));
        assert!(!may_go(false, true, CLOSING_PATIENCE * 2));
        assert!(!may_go(true, false, soon));
        assert!(may_go(true, false, DOWNLOAD_PATIENCE));
    }

    /// Another click on the close button waits while what closes first closes, but not for
    /// good.
    #[test]
    fn the_window_waits_for_what_it_is_closing_for_a_while() {
        let now = Instant::now();
        let mut closing = Closing::default();
        assert_eq!(closing.waits_for(now), None, "nothing is being closed");
        closing.waiting = Some((now, "the bot games"));
        assert_eq!(
            closing.waits_for(now + Duration::from_secs(1)),
            Some("the bot games")
        );
        assert_eq!(closing.waits_for(now + CLOSING_PATIENCE), None);
    }
}
