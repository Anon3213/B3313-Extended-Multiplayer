//! The recompiled game on the Game card: its download or update to the release this panel
//! pins, the folder its mods run from, and why it cannot play the player's game.

use crate::app::Panel;
#[cfg(windows)]
use crate::app::display_name;
#[cfg(windows)]
use crate::app::messages::ToastTone;
#[cfg(windows)]
use crate::game_setup;
#[cfg(windows)]
use crate::widgets::OneLine as _;
use crate::widgets::{Button, Tone};
use gpui::{AnyElement, Context};
#[cfg(windows)]
use gpui::{div, prelude::*};
#[cfg(windows)]
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{self, TryRecvError},
};
#[cfg(windows)]
use std::time::Duration;

/// What the recompiled game's mods are, said on the button that opens their folder.
const MODS_MEANING: &str = "Opens the folder the recompiled game runs Lua mods from, made if \
    it is not there: mods written for sm64coopdx, each a .lua file or a folder with a main.lua. \
    B3313 Recompiled 0.3.0 and later runs them. From 0.4.0 on, what a mod shares reaches the \
    other players whose games run the same mod; nothing else it adds is sent to anyone.";

impl Panel {
    /// Downloads the recompiled game this panel pins, on a thread of its own, and chooses it
    /// once it is checked and unpacked; one already unpacked is chosen at once. The player's
    /// saves and settings come from the release chosen now, if it is an earlier one.
    #[cfg(windows)]
    fn download_recomp(&mut self, cx: &mut Context<Self>) {
        use b3313_bridge::recomp_download::RELEASE;
        // Closing, the window would leave it to run on alone.
        if self.play.downloading.is_some() || self.closing.agreed() {
            return;
        }
        let Some(folder) = b3313_bridge::files::folder() else {
            self.report_problem("There is no folder to keep the recompiled game in.".to_owned());
            return;
        };
        let mut download = RecompDownload::default();
        // A program the player chooses meanwhile is theirs, and stays.
        let chosen_before = self.preferences.recomp.clone();
        let (progress, cancel) = (Arc::clone(&download.progress), Arc::clone(&download.cancel));
        let last_used = chosen_before.clone();
        let (sender, received) = mpsc::channel();
        // Not on the executor, whose few threads the rest of the panel's work waits for: a
        // download takes minutes on a slow connection.
        let started = std::thread::Builder::new()
            .name("b3313-recomp-download".to_owned())
            .spawn(move || {
                let installed =
                    RELEASE.install_from(&folder, &progress, last_used.as_deref(), &cancel);
                let _ = sender.send(installed);
            });
        match started {
            Ok(thread) => download.thread = Some(thread),
            Err(error) => {
                self.report_problem(format!("Could not start the download: {error}."));
                return;
            }
        }
        self.play.downloading = Some(download);
        // The bytes shown go on changing while the download runs, until it ends.
        cx.spawn(async move |this, cx| {
            let installed = loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                match received.try_recv() {
                    Ok(installed) => break installed,
                    // The thread ended without an answer, as by a panic.
                    Err(TryRecvError::Disconnected) => {
                        break Err("The download stopped unexpectedly.".to_owned());
                    }
                    Err(TryRecvError::Empty) => {
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            return;
                        }
                    }
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.recomp_downloaded(installed, chosen_before.as_ref());
                cx.notify();
            });
        })
        .detach();
    }

    /// Takes in how the download of the recompiled game ended: the program, to choose unless
    /// the player chose another since it began (`chosen_before`), or why there is none.
    #[cfg(windows)]
    fn recomp_downloaded(
        &mut self,
        installed: Result<std::path::PathBuf, String>,
        chosen_before: Option<&std::path::PathBuf>,
    ) {
        use b3313_bridge::recomp_download::RELEASE;
        let download = self.play.downloading.take();
        let cancelled = download.is_some_and(|download| download.cancel.load(Ordering::Relaxed));
        let chosen_since = self.preferences.recomp.as_ref() != chosen_before;
        match Downloaded::of(installed, cancelled, chosen_since) {
            Downloaded::Stopped => {
                let stopped = format!(
                    "Stopped the download of B3313 Recompiled {}; nothing was changed",
                    RELEASE.version
                );
                self.show_toast(ToastTone::Success, stopped);
            }
            Downloaded::DoneBeforeStopping => {
                let done = format!(
                    "B3313 Recompiled {} was already downloaded; the game chosen stays as it was",
                    RELEASE.version
                );
                self.show_toast(ToastTone::Success, done);
            }
            Downloaded::Chosen(program) => {
                self.preferences.recomp = Some(program);
                self.save_preferences();
                self.refresh_recomp_refusal();
                let ready = format!("B3313 Recompiled {} is ready", RELEASE.version);
                self.show_toast(ToastTone::Success, ready);
            }
            Downloaded::Beside(program) => {
                let ready = format!(
                    "B3313 Recompiled {} is downloaded, as {}; the program you chose meanwhile \
                     stays chosen",
                    RELEASE.version,
                    display_name(&program)
                );
                self.show_toast(ToastTone::Success, ready);
            }
            Downloaded::Failed(message) => self.report_problem(message),
        }
    }

    /// Whether the recompiled game is being downloaded.
    pub(in crate::app) const fn downloading(&self) -> bool {
        #[cfg(windows)]
        {
            self.play.downloading.is_some()
        }
        #[cfg(not(windows))]
        {
            // Nothing is downloaded there.
            let _ = self;
            false
        }
    }

    /// Stops the recompiled game's download, if one runs, as the window closes: Windows' curl
    /// is a program of its own, which would go on writing the download with the panel gone,
    /// beside the next one's. The thread that ends curl, for the window to give a moment.
    pub(in crate::app) fn stop_download(&mut self) -> Option<std::thread::JoinHandle<()>> {
        #[cfg(windows)]
        {
            let download = self.play.downloading.as_mut()?;
            download.cancel.store(true, Ordering::Relaxed);
            download.thread.take()
        }
        #[cfg(not(windows))]
        {
            let _ = self;
            None
        }
    }

    /// The button that downloads the recompiled game as `offer` says, or how far its download
    /// is, with a button that stops it.
    #[cfg(windows)]
    fn recomp_download_button(&self, offer: RecompOffer, cx: &mut Context<Self>) -> AnyElement {
        use b3313_bridge::recomp_download::RELEASE;
        // By kilobytes, which a u32 holds for any download.
        let megabytes =
            |bytes: u64| f64::from(u32::try_from(bytes / 1024).unwrap_or(u32::MAX)) / 1024.0;
        if let Some(download) = &self.play.downloading {
            let stopping = download.cancel.load(Ordering::Relaxed);
            let text = if stopping {
                "Stopping the download…".to_owned()
            } else {
                format!(
                    "Downloading… {:.1} of {:.1} MB",
                    megabytes(download.progress.load(Ordering::Relaxed)),
                    megabytes(RELEASE.size)
                )
            };
            let cancel = Arc::clone(&download.cancel);
            return div()
                .flex()
                .items_center()
                .gap_3()
                .min_w_0()
                .child(div().min_w_0().one_line().child(text))
                .child(
                    Button::new("recomp-download-cancel", "Cancel")
                        .small()
                        .tone(Tone::Secondary)
                        .enabled(!stopping)
                        .tooltip("Stops the download; the game chosen stays as it was")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cancel.store(true, Ordering::Relaxed);
                            cx.notify();
                        })),
                )
                .into_any_element();
        }
        let size = megabytes(RELEASE.size);
        let (id, text, tooltip, offered) = match offer {
            RecompOffer::Update => (
                "recomp-update",
                format!("Update to B3313 Recompiled {}", RELEASE.version),
                format!(
                    "Downloads B3313 Recompiled {} ({size:.0} MB) from its GitHub releases, \
                     checks it and plays it in place of the release chosen, with that one's \
                     saves and settings. The earlier release stays where it is.",
                    RELEASE.version
                ),
                true,
            ),
            RecompOffer::Download => (
                "recomp-download",
                "Download".to_owned(),
                format!(
                    "Downloads B3313 Recompiled {} ({size:.0} MB) from its GitHub releases, \
                     checks it and plays it in place of the emulator. It plays {} alone.",
                    RELEASE.version,
                    recomp_plays()
                ),
                true,
            ),
            RecompOffer::Unplayable(why) => ("recomp-download", "Download".to_owned(), why, false),
        };
        let (tooltip, offered) = if self.closing.agreed() {
            (crate::app::closing::CLOSING.to_owned(), false)
        } else {
            (tooltip, offered)
        };
        Button::new(id, text)
            .small()
            .enabled(offered)
            .tooltip(tooltip)
            .on_click(cx.listener(|this, _, _, cx| {
                this.download_recomp(cx);
                cx.notify();
            }))
            .into_any_element()
    }

    /// What the recompiled game's row offers to download: the game, until one is chosen, or an
    /// update of an earlier release downloaded here; or the download under way, whatever is
    /// chosen meanwhile. Nothing is downloaded but on Windows, where the program runs.
    #[cfg_attr(
        not(windows),
        expect(
            clippy::unused_self,
            reason = "one call for the Game card on every system; only Windows has anything to offer"
        )
    )]
    pub(super) fn recomp_download(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        #[cfg(windows)]
        {
            if self.play.downloading.is_some() {
                return Some(self.recomp_download_button(RecompOffer::Download, cx));
            }
            self.recomp_offer()
                .map(|offer| self.recomp_download_button(offer, cx))
        }
        #[cfg(not(windows))]
        {
            let _ = cx;
            None
        }
    }

    /// What the Game card offers of the pinned release of the recompiled game: to download it
    /// with none chosen, or to update an earlier release chosen to it. None while a program
    /// the player keeps elsewhere is chosen.
    #[cfg(windows)]
    fn recomp_offer(&self) -> Option<RecompOffer> {
        recomp_offer(
            self.preferences.recomp.as_deref(),
            b3313_bridge::files::folder().as_deref(),
            self.recomp_cannot_play_rom(),
        )
    }

    /// Why the pinned release of the recompiled game cannot play the player's game, if the
    /// panel built it and the release does not play that version: said in place of offering
    /// it.
    #[cfg(windows)]
    fn recomp_cannot_play_rom(&self) -> Option<String> {
        use b3313_bridge::recomp_download::RELEASE;
        let game = game_setup::built_at(self.preferences.rom.as_deref()?)?;
        (!RELEASE.plays(game.number())).then(|| {
            format!(
                "B3313 Recompiled {} plays {} alone, and your game is B3313 {}: play it in \
                 Parallel Launcher's emulator, or choose the patch of a version it plays.",
                RELEASE.version,
                recomp_plays(),
                game.name()
            )
        })
    }

    /// Works out again why the recompiled game chosen cannot play the player's game, if it is
    /// the release this panel downloads and does not play that version, in the bridge's words:
    /// said beside the choice, and by Join, which starts nothing for it. Done when either is
    /// chosen and when a page that says it comes into view, as it reads their files, and not
    /// each time it is drawn.
    pub(in crate::app) fn refresh_recomp_refusal(&mut self) {
        let (recomp, rom) = (&self.preferences.recomp, &self.preferences.rom);
        self.play.recomp_refusal = recomp
            .as_deref()
            .zip(rom.as_deref())
            .and_then(|(program, rom)| crate::join::recomp_cannot_play(program, rom));
    }

    /// The button that opens the folder the recompiled game at `program` runs Lua mods from,
    /// making it first: the game makes none itself, and a player has nowhere else to learn
    /// its name.
    pub(super) fn recomp_mods_button(program: &std::path::Path, cx: &mut Context<Self>) -> Button {
        let folder = b3313_bridge::recomp::Recomp::new(program.to_path_buf()).mods_folder();
        Button::new("recomp-mods", "Mods…")
            .small()
            .tone(Tone::Secondary)
            .tooltip(MODS_MEANING)
            .on_click(cx.listener(move |this, _, _, cx| {
                match std::fs::create_dir_all(&folder) {
                    Ok(()) => cx.open_with_system(&folder),
                    Err(error) => this.report_problem(format!(
                        "could not make the recompiled game's mods folder: {error}"
                    )),
                }
                cx.notify();
            }))
    }
}

/// The versions of B3313 the pinned release of the recompiled game plays, by name.
#[cfg(windows)]
fn recomp_plays() -> String {
    use b3313_bridge::recomp_download::RELEASE;
    let names: Vec<&str> = game_setup::GAMES
        .iter()
        .filter(|game| RELEASE.plays(game.number()))
        .map(game_setup::Game::name)
        .collect();
    names.join(" and ")
}

/// What the Game card offers of the recompiled game this panel downloads.
#[cfg(windows)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RecompOffer {
    /// To download it, with no recompiled game chosen.
    Download,
    /// To download it in place of an earlier release chosen.
    Update,
    /// Nothing, as it cannot play the player's game, for this reason.
    Unplayable(String),
}

/// What the Game card offers of the recompiled game this panel downloads, with `chosen` the
/// program chosen, `folder` the panel's and `unplayable` why the release cannot play the
/// player's game, if it cannot: to download it with none chosen, or to update an earlier release
/// downloaded here to it. Nothing while a program the player keeps elsewhere is chosen.
#[cfg(windows)]
pub(super) fn recomp_offer(
    chosen: Option<&std::path::Path>,
    folder: Option<&std::path::Path>,
    unplayable: Option<String>,
) -> Option<RecompOffer> {
    use b3313_bridge::recomp_download::RELEASE;
    match chosen {
        None => Some(unplayable.map_or(RecompOffer::Download, RecompOffer::Unplayable)),
        // An update the player's game cannot play either is no update for them.
        Some(program) => (RELEASE.replaces(program, folder?) && unplayable.is_none())
            .then_some(RecompOffer::Update),
    }
}

/// How a download of the recompiled game came out, for the Game card to take in.
#[cfg(windows)]
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Downloaded {
    /// The player stopped it: nothing is chosen for it, as the player asked for no change.
    Stopped,
    /// The player asked it to stop once it could no longer, as while it was unpacked: it is
    /// downloaded, and still not chosen.
    DoneBeforeStopping,
    /// The program, to choose.
    Chosen(std::path::PathBuf),
    /// The program, left beside the one the player chose by hand while it downloaded.
    Beside(std::path::PathBuf),
    Failed(String),
}

#[cfg(windows)]
impl Downloaded {
    pub(super) fn of(
        installed: Result<std::path::PathBuf, String>,
        cancelled: bool,
        chosen_since: bool,
    ) -> Self {
        match installed {
            Ok(_) if cancelled => Self::DoneBeforeStopping,
            _ if cancelled => Self::Stopped,
            Ok(program) if chosen_since => Self::Beside(program),
            Ok(program) => Self::Chosen(program),
            Err(why) => Self::Failed(why),
        }
    }
}

/// The recompiled game's download under way: the bytes in so far, whether the player asked for
/// it to stop, and its thread, until the window, closing, takes it to wait for.
#[cfg(windows)]
#[derive(Debug, Default)]
pub(in crate::app::play) struct RecompDownload {
    progress: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
