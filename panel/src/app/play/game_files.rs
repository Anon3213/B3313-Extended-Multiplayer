//! The Game card: the player as others see them, the game's files and what runs it.

use crate::app::messages::ToastTone;
use crate::app::overview::{hint, label};
use crate::app::{Panel, before_dialog, dialog_answer, display_name};
use crate::emulator::Change;
use crate::game_setup;
use crate::icons::IconName;
use crate::theme::{Theme, scaled};
use crate::widgets::{Button, FocusRing as _, OneLine as _, Tip, Tone, card, card_header, dot};
use b3313_protocol::Outfit;
use gpui::{AnyElement, Context, Div, PathPromptOptions, SharedString, Window, div, prelude::*};
#[cfg(windows)]
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
#[cfg(windows)]
use std::time::Duration;

/// Where the game comes from and what runs it, under the Game heading here and on the Overview.
pub(in crate::app) const GAME_MEANING: &str = "Built once from your own Super Mario 64 ROM and \
                                               a B3313 patch, and run in Parallel Launcher's \
                                               emulator.";
/// What to do with no Parallel Launcher found, in short and in full. On Linux a game started
/// any other way cannot be read: the system lets the panel read only a game it started.
#[cfg(windows)]
const START_IT_YOURSELF: (&str, &str) = (
    "Install Parallel Launcher, or start the multiplayer ROM yourself",
    "Parallel Launcher's emulator was not found. Install Parallel Launcher and start any game \
     in it once, or start the multiplayer ROM in RetroArch yourself.",
);
#[cfg(not(windows))]
const START_IT_YOURSELF: (&str, &str) = (
    "Install Parallel Launcher, and start any game in it once",
    "Parallel Launcher's emulator was not found. Install Parallel Launcher and start any game \
     in it once; then Join starts the game for you, as it must on Linux.",
);

/// What playing the recompiled game means, said under it once it is chosen.
const RECOMP_MEANING: &str = "Join starts the recompiled game with your multiplayer ROM, \
    which must be the one it was made from. It plays with players in the emulator. A bot cannot \
    see its picture, and it cannot play a server's own save: join such a server with the \
    emulator.";

/// A file the Game card asks the player for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GameFile {
    Sm64Rom,
    B3313Patch,
    /// A multiplayer ROM the player built themself, in place of the one made here.
    OwnRom,
    /// The recompiled game, played in place of Parallel Launcher's emulator.
    Recomp,
}

impl Panel {
    /// Asks for one of the game's files and keeps the answer. Once the Super Mario 64 ROM and
    /// the B3313 patch are both known, the multiplayer ROM is built from them.
    fn choose_game_file(file: GameFile, window: &mut Window, cx: &mut Context<Self>) {
        before_dialog(window);
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Some(paths) = dialog_answer(chosen.await, &this, cx)
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| {
                    match file {
                        GameFile::Sm64Rom => this.preferences.sm64_rom = Some(path),
                        GameFile::B3313Patch => this.preferences.b3313_patch = Some(path),
                        GameFile::OwnRom => this.preferences.rom = Some(path),
                        GameFile::Recomp => this.preferences.recomp = Some(path),
                    }
                    this.save_preferences();
                    if matches!(file, GameFile::Sm64Rom | GameFile::B3313Patch) {
                        this.build_game(cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Builds the multiplayer ROM from the two files, if both are chosen, off the panel's own
    /// thread: it reads and checks some hundred megabytes.
    fn build_game(&mut self, cx: &mut Context<Self>) {
        let (Some(sm64), Some(patch)) = (
            self.preferences.sm64_rom.clone(),
            self.preferences.b3313_patch.clone(),
        ) else {
            return;
        };
        if self.play.building {
            return;
        }
        self.play.building = true;
        let built_from = (Some(sm64.clone()), Some(patch.clone()));
        // A multiplayer ROM the player chooses meanwhile is theirs, and stays.
        let rom_before = self.preferences.rom.clone();
        let built = cx
            .background_executor()
            .spawn(async move { game_setup::set_up(&sm64, &patch) });
        cx.spawn(async move |this, cx| {
            let built = built.await;
            let _ = this.update(cx, |this, cx| {
                this.play.building = false;
                // Another file was chosen while this was built: the game shown as ready
                // must be the one of the files shown, so it is built from those now.
                let chosen = (
                    this.preferences.sm64_rom.clone(),
                    this.preferences.b3313_patch.clone(),
                );
                if chosen != built_from {
                    this.build_game(cx);
                    return;
                }
                match built {
                    Ok(_) if this.preferences.rom != rom_before => {}
                    Ok(built) => {
                        this.preferences.rom = Some(built.rom);
                        this.save_preferences();
                        // Which version it is decides who the player can share a session with.
                        let ready = format!("The game is ready: B3313 {}", built.game.name);
                        this.show_toast(ToastTone::Success, ready);
                    }
                    Err(message) => this.report_problem(message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Downloads the recompiled game this panel pins, off the panel's own thread, and chooses
    /// it once it is checked and unpacked; one already unpacked is chosen at once.
    #[cfg(windows)]
    fn download_recomp(&mut self, cx: &mut Context<Self>) {
        use b3313_bridge::recomp_download::RELEASE;
        if self.play.downloading.is_some() {
            return;
        }
        let Some(folder) = b3313_bridge::files::folder() else {
            self.report_problem("There is no folder to keep the recompiled game in.".to_owned());
            return;
        };
        let progress = Arc::new(AtomicU64::new(0));
        self.play.downloading = Some(Arc::clone(&progress));
        // A program the player chooses meanwhile is theirs, and stays.
        let chosen_before = self.preferences.recomp.clone();
        let fetched = Arc::clone(&progress);
        let installed = cx
            .background_executor()
            .spawn(async move { RELEASE.install(&folder, &fetched) });
        // The bytes shown go on changing while the download runs.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let going = this.update(cx, |this, cx| {
                    cx.notify();
                    this.play.downloading.is_some()
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let installed = installed.await;
            let _ = this.update(cx, |this, cx| {
                this.play.downloading = None;
                match installed {
                    Ok(program) if this.preferences.recomp == chosen_before => {
                        this.preferences.recomp = Some(program);
                        this.save_preferences();
                        let ready = format!("B3313 Recompiled {} is ready", RELEASE.version);
                        this.show_toast(ToastTone::Success, ready);
                    }
                    Ok(program) => {
                        let ready = format!(
                            "B3313 Recompiled {} is downloaded, as {}; the program you \
                             chose meanwhile stays chosen",
                            RELEASE.version,
                            display_name(&program)
                        );
                        this.show_toast(ToastTone::Success, ready);
                    }
                    Err(message) => this.report_problem(message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The button that downloads the recompiled game, or how far its download is.
    #[cfg(windows)]
    fn recomp_download_button(&self, cx: &mut Context<Self>) -> AnyElement {
        use b3313_bridge::recomp_download::RELEASE;
        // By kilobytes, which a u32 holds for any download.
        let megabytes =
            |bytes: u64| f64::from(u32::try_from(bytes / 1024).unwrap_or(u32::MAX)) / 1024.0;
        if let Some(progress) = &self.play.downloading {
            let got = progress.load(Ordering::Relaxed);
            let text = format!(
                "Downloading… {:.1} of {:.1} MB",
                megabytes(got),
                megabytes(RELEASE.size)
            );
            return div().one_line().child(text).into_any_element();
        }
        Button::new("recomp-download", "Download")
            .small()
            .tooltip(format!(
                "Downloads B3313 Recompiled {} ({:.0} MB) from its GitHub releases, checks it \
                 and plays it in place of the emulator. It plays the A2AE version alone.",
                RELEASE.version,
                megabytes(RELEASE.size)
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                this.download_recomp(cx);
                cx.notify();
            }))
            .into_any_element()
    }

    /// The name other players see, which the next Join uses.
    fn render_name_field(&self, theme: &Theme) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(label(theme, "Your name"))
            // In a box of its own: the field fills its parent, which in a column is no height.
            .child(div().max_w(scaled(320.)).child(self.play.name.clone()))
            .child(hint(
                theme,
                "Shown over your Mario and in the chat: up to 16 plain characters, with no \
                 accents. Applies the next time you join; in a session, /name and a new name in \
                 the chat changes it. If someone in the session has the name, you get a number \
                 after it and are told so. Empty, the server calls you Player and a number.",
            ))
    }

    /// Has the player's Mario wear `outfit`: at once if a session is joined, and from the
    /// next join on either way.
    fn choose_outfit(&mut self, outfit: Outfit, cx: &mut Context<Self>) {
        self.preferences.player_outfit = Some(outfit);
        self.save_preferences();
        if let Some(bridge) = &self.play.bridge {
            bridge.wear(outfit);
        }
        cx.notify();
    }

    /// The outfits to choose from, each as a swatch of its cap over its overalls, the one worn
    /// marked.
    fn render_outfits(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let color = |[red, green, blue]: [u8; 3]| {
            gpui::rgb(u32::from(red) << 16 | u32::from(green) << 8 | u32::from(blue))
        };
        let accent = theme.accent;
        let swatches = Outfit::all().map(|outfit| {
            let worn = self.preferences.player_outfit == Some(outfit);
            div()
                .id(("outfit", usize::from(outfit.code())))
                .tip(outfit.name(), cx)
                .flex()
                .flex_col()
                .size(scaled(26.))
                .rounded_md()
                .overflow_hidden()
                .border_2()
                .border_color(if worn { accent } else { theme.border })
                .tab_index(0)
                .cursor_pointer()
                .focus_ring(move |style| style.border_color(accent))
                .on_click(cx.listener(move |this, _, _, cx| this.choose_outfit(outfit, cx)))
                .child(div().flex_1().bg(color(outfit.cap())))
                .child(div().flex_1().bg(color(outfit.overalls())))
        });
        let worn = self.preferences.player_outfit.map_or_else(
            || "Not chosen: the server gives you one by your number.".to_owned(),
            |outfit| format!("You wear {}.", outfit.name()),
        );
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(label(theme, "Your colors"))
            .child(div().flex().flex_wrap().gap_1p5().children(swatches))
            .child(hint(
                theme,
                &format!(
                    "{worn} Your Mario's cap and shirt over his overalls, as everyone sees \
                     him. /color in the chat changes it too."
                ),
            ))
    }

    /// One of the game's files: what it is, which file is chosen, and a button to choose it.
    fn game_file_row(&self, theme: &Theme, file: GameFile, cx: &mut Context<Self>) -> Div {
        let preferences = &self.preferences;
        let (id, title, path, missing, tooltip) = match file {
            GameFile::Sm64Rom => (
                "sm64-rom",
                "Super Mario 64 ROM",
                preferences.sm64_rom.as_deref(),
                "Not chosen yet",
                "Picks your own Super Mario 64 (USA) ROM, in any dump format".to_owned(),
            ),
            GameFile::B3313Patch => (
                "b3313-patch",
                "B3313 patch",
                preferences.b3313_patch.as_deref(),
                "Not chosen yet",
                format!(
                    "Picks a B3313 patch, a .bps file, of the version the session plays: {}",
                    game_setup::game_names()
                ),
            ),
            GameFile::OwnRom => (
                "multiplayer-rom",
                "Multiplayer ROM",
                preferences.rom.as_deref(),
                "Made when the two files above are chosen",
                "Picks a multiplayer ROM you built yourself, in place of the one made here"
                    .to_owned(),
            ),
            GameFile::Recomp => (
                "recomp",
                "Recompiled game",
                preferences.recomp.as_deref(),
                "None: the game plays in Parallel Launcher's emulator",
                "Picks the recompiled game, a program made from one version's multiplayer ROM, \
                 to play in place of the emulator; it plays that ROM alone"
                    .to_owned(),
            ),
        };
        // The recompiled game is left for the emulator by choosing none.
        let clear = (file == GameFile::Recomp && path.is_some()).then(|| {
            Button::new("recomp-clear", "Use the emulator")
                .small()
                .tone(Tone::Secondary)
                .tooltip("Plays in Parallel Launcher's emulator again")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.preferences.recomp = None;
                    this.save_preferences();
                    cx.notify();
                }))
        });
        // The recompiled game can be downloaded in place of chosen, until it is chosen.
        #[cfg(windows)]
        let download =
            (file == GameFile::Recomp && path.is_none()).then(|| self.recomp_download_button(cx));
        #[cfg(not(windows))]
        let download: Option<AnyElement> = None;
        let text = match path {
            _ if file == GameFile::OwnRom && self.play.building => "Building…".to_owned(),
            Some(path) => display_name(path),
            None => missing.to_owned(),
        };
        let tip = path.map_or_else(|| tooltip.clone(), |path| self.shown_path(path));
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(label(theme, title))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .id(SharedString::from(format!("{id}-name")))
                            .tip(tip, cx)
                            .min_w_0()
                            .one_line()
                            .child(text),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{id}-choose")), "Choose…")
                            .small()
                            .tooltip(tooltip)
                            .on_click(cx.listener(move |_, _, window, cx| {
                                Self::choose_game_file(file, window, cx);
                            })),
                    )
                    .children(clear)
                    .children(download),
            )
    }

    /// This PC's side: the player, the multiplayer ROM and the emulator running it.
    pub(super) fn render_game_card(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        card(theme)
            .p_5()
            .gap_4()
            .child(card_header(theme, "Game", Some(GAME_MEANING)))
            .child(self.you_fields(theme, cx))
            .child(self.game_fields(theme, cx))
            .into_any_element()
    }

    /// What starting the game would change in the emulator now, if the panel can start it:
    /// read from the player's settings, with whether they type the chat in the game.
    pub(super) fn emulator_changes(&self) -> Option<Result<Vec<Change>, String>> {
        let launcher = self.play.launcher.as_ref()?;
        let typing = self.preferences.chat_key.is_some() || self.preferences.map_key.is_some();
        Some(launcher.changes(typing).map_err(|error| error.to_string()))
    }

    /// Reads again what starting the game changes in the emulator, if the list is open.
    pub(in crate::app) fn refresh_emulator_changes(&mut self) {
        if self.play.changes.is_some() {
            self.play.changes = self.emulator_changes();
        }
    }

    /// Shows what starting the game changes in the emulator, or hides it again.
    fn toggle_emulator_changes(&mut self, cx: &mut Context<Self>) {
        self.play.changes = match self.play.changes {
            Some(_) => None,
            None => self.emulator_changes(),
        };
        cx.notify();
    }

    /// That the panel changes some of the emulator's settings for a game it starts, and, if
    /// the player asks, each change with its reason. They are the player's own emulator's
    /// settings, so nothing is done to them unsaid.
    fn render_emulator_changes(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let is_open = self.play.changes.is_some();
        let toggle = Button::new(
            "emulator-changes",
            if is_open { "Hide" } else { "Show what changes" },
        )
        .small()
        .tone(Tone::Quiet)
        .icon(if is_open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        })
        .tooltip("The emulator settings the panel changes for a game it starts, and why")
        .on_click(cx.listener(|this, _, _, cx| this.toggle_emulator_changes(cx)));
        let listed: Vec<AnyElement> = match &self.play.changes {
            None => Vec::new(),
            Some(Err(why)) => vec![
                hint(
                    theme,
                    &format!("The emulator's settings could not be read: {why}"),
                )
                .into_any_element(),
            ],
            Some(Ok(changes)) => changes
                .iter()
                .map(|change| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(div().text_size(scaled(13.)).child(change.what.clone()))
                        .child(hint(theme, change.why))
                        .into_any_element()
                })
                .collect(),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            // One under the other: beside the button, in a row, the text ran off the card's
            // edge where it should have wrapped.
            .child(hint(
                theme,
                "For a game it starts, the panel changes a few of the emulator's settings so \
                 the session keeps in step. Only for that run: your own settings file is never \
                 changed, and games you start from Parallel Launcher are as ever.",
            ))
            .child(div().flex().child(toggle))
            .children(listed)
    }

    /// The player as others see them: their name and their Mario's colors.
    pub(in crate::app) fn you_fields(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.render_name_field(theme))
            .child(self.render_outfits(theme, cx))
    }

    /// Which version of B3313 the player's game is, and what that decides. Said where the
    /// files are chosen, as two patches of one name can be different versions.
    fn version_hint(&self) -> String {
        let built = self.preferences.rom.as_deref();
        match built.and_then(game_setup::built_at) {
            Some(game) => format!(
                "Your game is B3313 {}. Everyone in a session plays the same version of \
                 B3313; to play another, choose its patch.",
                game.name
            ),
            None => format!(
                "The patch decides which version of B3313 you play, and everyone in a \
                 session plays the same one. These will do: {}.",
                game_setup::game_names()
            ),
        }
    }

    /// The game's three files and the emulator that runs it.
    pub(in crate::app) fn game_fields(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let emulators: AnyElement = match self.play.emulators.as_slice() {
            [] if self.play.launcher.is_some() => {
                hint(theme, "Not running. Join starts the game for you.").into_any_element()
            }
            [] => hint(theme, START_IT_YOURSELF.1).into_any_element(),
            [pid] => div()
                .flex()
                .items_center()
                .gap_2()
                .child(dot(theme.success))
                .child(format!("RetroArch is running (process {pid})"))
                .into_any_element(),
            several => div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(hint(theme, "Several are running; which one has the game?"))
                .children(several.iter().map(|pid| {
                    let pid = *pid;
                    Button::new(
                        SharedString::from(format!("emulator-{pid}")),
                        format!("Process {pid}"),
                    )
                    .small()
                    .tone(if self.play.chosen == Some(pid) {
                        Tone::Primary
                    } else {
                        Tone::Secondary
                    })
                    .tooltip("Joins with this RetroArch")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.play.chosen = Some(pid);
                        cx.notify();
                    }))
                }))
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.game_file_row(theme, GameFile::Sm64Rom, cx))
            .child(self.game_file_row(theme, GameFile::B3313Patch, cx))
            .child(self.game_file_row(theme, GameFile::OwnRom, cx))
            .child(hint(theme, &self.version_hint()))
            .child(self.game_file_row(theme, GameFile::Recomp, cx))
            .when(self.preferences.recomp.is_some(), |fields| {
                fields.child(hint(theme, RECOMP_MEANING))
            })
            .when(self.preferences.recomp.is_none(), |fields| {
                fields.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(label(theme, "Emulator"))
                        .child(emulators)
                        .when(self.play.launcher.is_some(), |emulator| {
                            emulator.child(self.render_emulator_changes(theme, cx))
                        }),
                )
            })
    }
}

/// Why Join cannot go ahead with what is to run the game, if it cannot: of the `RetroArch`
/// `running`, the one `picked`, else Parallel Launcher's, found or not (`launcher`), to start
/// one. A player who chose the recompiled game (`recomp`) plays that, started by the session
/// whatever `RetroArch` runs, so none of these keep them from joining.
pub(super) fn emulator_blocker(
    recomp: bool,
    running: &[u32],
    picked: Option<u32>,
    launcher: bool,
) -> Option<&'static str> {
    if recomp {
        None
    } else if running.is_empty() && !launcher {
        Some(START_IT_YOURSELF.0)
    } else if !running.is_empty() && picked.is_none() {
        Some("Choose which RetroArch to join with")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::emulator_blocker;

    #[test]
    fn join_needs_a_retroarch_or_parallel_launcher_unless_the_recompiled_game_is_chosen() {
        // The emulator: the one RetroArch running, the one picked of several, or Parallel
        // Launcher's to start with none running.
        assert_eq!(emulator_blocker(false, &[7], Some(7), false), None);
        assert_eq!(emulator_blocker(false, &[7, 8], Some(8), false), None);
        assert_eq!(emulator_blocker(false, &[], None, true), None);
        assert!(emulator_blocker(false, &[], None, false).is_some());
        assert!(emulator_blocker(false, &[7, 8], None, true).is_some());
        // The recompiled game is started by the session, with or without RetroArch running
        // and Parallel Launcher installed.
        assert_eq!(emulator_blocker(true, &[], None, false), None);
        assert_eq!(emulator_blocker(true, &[7, 8], None, false), None);
    }
}
