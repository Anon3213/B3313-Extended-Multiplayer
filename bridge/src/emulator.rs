//! Starts the game in the `RetroArch` that Parallel Launcher installed, with the player's own
//! settings and controls, so joining needs no second program opened by hand: for the panel's
//! Play page and `b3313-bridge play` alike.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// How many copies of each game's save are kept, one made at each join.
const BACKUPS_KEPT: usize = 30;

/// One thing the panel changes in the emulator for a game it starts: what, in the player's
/// words, why, and the settings that do it, each with the value it is given.
///
/// The player is shown these, as they are their emulator's settings and not the panel's: the
/// same list is what `Install::start` writes, so what is shown is what is done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub what: String,
    pub why: &'static str,
    settings: Vec<(String, String)>,
}

/// A setting given the value that binds a hotkey to no key.
const NO_KEY: &str = "nul";

/// A change made whatever the player's settings are: what, why, and each setting with its
/// value.
type FixedChange = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

/// The changes every game the panel starts is given, as what, why and the settings. Each of
/// these would break a session, or mislead the player about one. They are laid over the
/// player's `RetroArch` settings for the one run, and `config_save_on_exit` keeps them out of
/// the player's own settings file.
const FIXED_CHANGES: [FixedChange; 6] = [
    (
        "Sound is on, and the game keeps time by it.",
        "The emulator paces a game by its sound: with sound off the game runs at over twice \
         its speed. You can still turn it down or mute it in the emulator's menu (F1).",
        &[("audio_enable", "true"), ("audio_sync", "true")],
    ),
    (
        "Run-ahead, preemptive frames and rewind are off, and no saved state is loaded as the \
         game starts.",
        "Each would put your game at a moment the other players' games are not at.",
        &[
            ("run_ahead_enabled", "false"),
            ("preemptive_frames_enable", "false"),
            ("rewind_enable", "false"),
            ("savestate_auto_load", "false"),
        ],
    ),
    (
        "The hotkeys for loading a state, rewinding, stepping a frame, fast forward, slow \
         motion, run-ahead and preemptive frames do nothing, on the keyboard, a controller or \
         the mouse.",
        "For the same reason: a game that jumps in time or runs at another speed falls out \
         of step with the others.",
        // Each hotkey has a key, and a controller's button and stick and a mouse's button,
        // which Parallel Launcher's own controller hotkeys are kept in.
        &[
            ("input_load_state", NO_KEY),
            ("input_load_state_btn", NO_KEY),
            ("input_load_state_axis", NO_KEY),
            ("input_load_state_mbtn", NO_KEY),
            ("input_rewind", NO_KEY),
            ("input_rewind_btn", NO_KEY),
            ("input_rewind_axis", NO_KEY),
            ("input_rewind_mbtn", NO_KEY),
            ("input_frame_advance", NO_KEY),
            ("input_frame_advance_btn", NO_KEY),
            ("input_frame_advance_axis", NO_KEY),
            ("input_frame_advance_mbtn", NO_KEY),
            ("input_toggle_fast_forward", NO_KEY),
            ("input_toggle_fast_forward_btn", NO_KEY),
            ("input_toggle_fast_forward_axis", NO_KEY),
            ("input_toggle_fast_forward_mbtn", NO_KEY),
            ("input_hold_fast_forward", NO_KEY),
            ("input_hold_fast_forward_btn", NO_KEY),
            ("input_hold_fast_forward_axis", NO_KEY),
            ("input_hold_fast_forward_mbtn", NO_KEY),
            ("input_toggle_slowmotion", NO_KEY),
            ("input_toggle_slowmotion_btn", NO_KEY),
            ("input_toggle_slowmotion_axis", NO_KEY),
            ("input_toggle_slowmotion_mbtn", NO_KEY),
            ("input_hold_slowmotion", NO_KEY),
            ("input_hold_slowmotion_btn", NO_KEY),
            ("input_hold_slowmotion_axis", NO_KEY),
            ("input_hold_slowmotion_mbtn", NO_KEY),
            ("input_runahead_toggle", NO_KEY),
            ("input_runahead_toggle_btn", NO_KEY),
            ("input_runahead_toggle_axis", NO_KEY),
            ("input_runahead_toggle_mbtn", NO_KEY),
            ("input_preempt_toggle", NO_KEY),
            ("input_preempt_toggle_btn", NO_KEY),
            ("input_preempt_toggle_axis", NO_KEY),
            ("input_preempt_toggle_mbtn", NO_KEY),
        ],
    ),
    (
        "The key that closes the emulator must be pressed twice.",
        "With Parallel Launcher's settings that key is Escape, which also closes a line of \
         chat you are typing in the game: one press would close the game with it.",
        &[("quit_press_twice", "true")],
    ),
    (
        "The emulator takes no commands over the network.",
        "It would take them from any PC on your network, and the panel does not need them.",
        &[("network_cmd_enable", "false")],
    ),
    (
        "The emulator does not save its settings as it closes.",
        "So none of these changes reaches your own settings.",
        &[("config_save_on_exit", "false")],
    ),
];

/// What a bot's game is given besides what every game is, as what, why and the settings. A
/// bot's game runs beside the player's own, behind it, and no person plays it.
const BOT_CHANGES: [FixedChange; 4] = [
    (
        "It opens in a window 640 by 480, not full screen.",
        "Full screen, or at the size your own game's window was last left, it would cover your \
         own game and everything else on that screen.",
        // The size a window is given back, as the emulator keeps it, here fixed: the size
        // from the picture would be the core's, as large as 2880 by 2160.
        &[
            ("video_fullscreen", "false"),
            ("video_window_save_positions", "true"),
            ("video_windowed_position_width", "640"),
            ("video_windowed_position_height", "480"),
            ("video_windowed_position_x", "40"),
            ("video_windowed_position_y", "40"),
        ],
    ),
    (
        "Its sound is muted.",
        "Several games make a din, and none of a bot's is yours to hear.",
        &[("audio_mute_enable", "true")],
    ),
    (
        "It reads no controller.",
        "The emulator reads a controller with its window behind others, so yours would move \
         the bot's Mario as well as your own.",
        // The game's controller is the sixteenth plugged in, which no PC has. A joypad driver
        // of "null" does not do it: RetroArch 1.22 has none on Windows and takes dinput.
        &[("input_player1_joypad_index", "15")],
    ),
    (
        "It goes on running while its window is behind others.",
        "A bot's game is always behind something, and one that paused there would stand still \
         in the session.",
        &[("pause_nonactive", "false")],
    ),
];

/// What a bot's game is changed in, for the player to be told, in the player's words.
pub fn bot_changes() -> impl Iterator<Item = &'static str> {
    BOT_CHANGES
        .iter()
        .map(|&(what, _, _)| what)
        .chain([BOT_PICTURE.0, BOT_SAVE.0])
}

/// Where a bot's game keeps its save, as what and why. The settings that do it name a folder
/// (`bot_save_change`).
const BOT_SAVE: (&str, &str) = (
    "It keeps its save in a folder of the panel's, apart from yours.",
    "Saved where your games' saves are, a bot's would sit among them under a name like your \
     game's.",
);

/// The change that has a bot's game keep its save in `folder`.
fn bot_save_change(folder: &Path) -> Change {
    let (what, why) = BOT_SAVE;
    Change {
        what: what.to_owned(),
        why,
        settings: save_settings(folder),
    }
}

/// Where the bot's game of `rom`, its own copy of the player's ROM, keeps its save: beside the
/// bot games' copies, in the panel's folder (`bot_games::rom_copy`).
fn bot_saves(rom: &Path) -> PathBuf {
    rom.with_file_name("saves")
}

/// The change that says where the bot's game of `rom` keeps its save, its folder made: a
/// server's, begun empty, with `server_save`, as for the player's game; else the bot games'.
fn bot_save(rom: &Path, server_save: bool) -> io::Result<Change> {
    if let Some(folder) = self::begin_save(rom, server_save)? {
        return Ok(save_change(Some(&folder)));
    }
    let folder = bot_saves(rom);
    std::fs::create_dir_all(&folder)?;
    Ok(bot_save_change(&folder))
}

/// What a bot's game draws its picture at, and why: as what and why, then the core's options
/// that do it, laid over a copy of the player's own (`bot_core_options`), which the game is
/// pointed at (`core_options_path`).
const BOT_PICTURE: (&str, &str, [(&str, &str); 2]) = (
    "It draws its picture at 640 by 480.",
    "Parallel Launcher draws a game at up to 2880 by 2160, which several bot games would ask of \
     your graphics card at once.",
    [
        ("parallel-n64-screensize", "640x480"),
        ("parallel-n64-parallel-rdp-upscaling", "1x"),
    ],
);

/// The player's core options, `theirs`, as a bot's game is given them: as they are but for
/// what `BOT_PICTURE` sets.
fn bot_core_options(theirs: &str) -> String {
    let (_, _, options) = BOT_PICTURE;
    let mut file = String::new();
    for line in theirs.lines() {
        let name = line.split_once('=').map(|(name, _)| name.trim());
        if !options.iter().any(|&(option, _)| Some(option) == name) {
            // Writing to a String cannot fail.
            let _ = writeln!(file, "{line}");
        }
    }
    for (option, value) in options {
        let _ = writeln!(file, "{option} = \"{value}\"");
    }
    file
}

/// The change that points a bot's game at its own core options, kept at `path`.
fn bot_picture_change(path: &Path) -> Change {
    let (what, why, _) = BOT_PICTURE;
    Change {
        what: what.to_owned(),
        why,
        settings: vec![("core_options_path".to_owned(), path.display().to_string())],
    }
}

/// Keeps other programs from taking the keyboard's focus from this one while `held`, as a bot
/// game's emulator does as its window opens (`win32_set_window` calls `SetForegroundWindow`),
/// which Windows allows a program started by the one in front. It does nothing unless the
/// panel is in front, and a click or the Alt key anywhere ends it.
#[cfg(windows)]
pub fn hold_focus(held: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        LSFW_LOCK, LSFW_UNLOCK, LockSetForegroundWindow,
    };
    let code = if held { LSFW_LOCK } else { LSFW_UNLOCK };
    // SAFETY: takes no pointers. It fails, changing nothing, when the panel is not in front.
    let _ = unsafe { LockSetForegroundWindow(code) };
}

/// Nothing on Linux, where a window manager keeps a new window from taking the focus.
#[cfg(target_os = "linux")]
pub const fn hold_focus(_held: bool) {}

/// The keys a line of chat is typed with, as `RetroArch`'s settings name them, besides the
/// letters, which are their own names: the marks and the space of a keyboard's main part, its
/// digits, and the number pad, and the keys that scroll the chat and bring back lines sent.
const TYPING_KEYS: [&str; 28] = [
    "space",
    "backspace",
    "enter",
    "tilde",
    "backquote",
    "minus",
    "equals",
    "leftbracket",
    "rightbracket",
    "backslash",
    "semicolon",
    "quote",
    "comma",
    "period",
    "slash",
    "add",
    "subtract",
    "multiply",
    "divide",
    "kp_plus",
    "kp_minus",
    "kp_period",
    "kp_enter",
    "kp_equals",
    "pageup",
    "pagedown",
    "up",
    "down",
];

/// Whether `key`, as `RetroArch`'s settings name one, is a key a line of chat is typed with.
fn is_typing_key(key: &str) -> bool {
    let is_letter = key.len() == 1 && key.chars().all(|letter| letter.is_ascii_lowercase());
    let is_digit = ["num", "keypad"].iter().any(|kind| {
        key.strip_prefix(kind)
            .is_some_and(|digit| digit.len() == 1 && digit.chars().all(|d| d.is_ascii_digit()))
    });
    is_letter || is_digit || TYPING_KEYS.contains(&key)
}

/// The hotkey left on Escape, which a line of chat is also closed with: the emulator's exit,
/// which `quit_press_twice` keeps from acting on one press. Any other hotkey on Escape, as the
/// menu or pause, would act on the press that closes the line.
const EXIT_HOTKEY: &str = "input_exit_emulator";

/// Every hotkey `settings` has on a key that a line of chat is typed with, as the setting's
/// name and the key. The player types the chat in the game's own window, and the emulator
/// sees those keys too: with its usual settings a "p" would pause it and a "~" reset the game.
/// The keys bound to the controller are not among them, which the game itself ignores while a
/// line is typed.
fn typing_hotkeys(settings: &str) -> Vec<(&str, &str)> {
    settings
        .lines()
        .filter_map(|line| {
            let (name, value) = line.split_once('=')?;
            let (name, key) = (name.trim(), value.trim().trim_matches('"'));
            let is_hotkey = name.starts_with("input_")
                && !name.starts_with("input_player")
                // The key that must be held for any hotkey to act: without it, they all
                // act by themselves.
                && name != "input_enable_hotkey"
                // A gamepad's button or stick, or a mouse's button, by its number; or which
                // driver reads them, as `input_driver = "x"`, X11's, on Linux.
                && !["_btn", "_axis", "_mbtn", "_driver"]
                    .iter()
                    .any(|kind| name.ends_with(kind));
            let is_typed = is_typing_key(key) || key == "escape" && name != EXIT_HOTKEY;
            (is_hotkey && is_typed).then_some((name, key))
        })
        .collect()
}

/// The change that turns `hotkeys` off, naming each as the player's settings do, with its
/// key: "pause toggle (p)". None if there are none to turn off.
fn typing_change(hotkeys: &[(&str, &str)]) -> Option<Change> {
    if hotkeys.is_empty() {
        return None;
    }
    let named: Vec<String> = hotkeys
        .iter()
        .map(|(name, key)| {
            let hotkey = name.trim_start_matches("input_").replace('_', " ");
            format!("{hotkey} ({key})")
        })
        .collect();
    Some(Change {
        what: format!(
            "These hotkeys of yours, on keys a line of chat is typed with, do nothing: {}.",
            named.join(", ")
        ),
        why: "The chat is typed, or the minimap shown and hidden, with keys in the game's \
              window, and the emulator would act on those keys as you pressed them. Turn both \
              off, under Preferences or with b3313-bridge's --chat-key off --map-key off, to \
              keep them.",
        settings: hotkeys
            .iter()
            .map(|&(name, _)| (name.to_owned(), NO_KEY.to_owned()))
            .collect(),
    })
}

/// What is said of the save a game is started with on a server that keeps the save its
/// players play: what, and why. The settings that do it name a folder, and are made only for
/// such a game (`save_change`).
const SERVER_SAVE: (&str, &str) = (
    "On a server that keeps the save its players play, the game is started with a save of that \
     server's, kept in a folder of the panel's and begun empty, and the game is closed when \
     you leave the session.",
    "Your own save is then never opened: nothing the server's players got is added to it, and \
     nothing is taken from it. The server fills its save in as you join, and what you get \
     there is the server's to keep, so there is nothing to play on with once you have left.",
);

/// The change that has a game keep its save in `folder`, in place of the player's own, or
/// that says so of no game in particular, with no settings.
fn save_change(folder: Option<&Path>) -> Change {
    let (what, why) = SERVER_SAVE;
    Change {
        what: what.to_owned(),
        why,
        settings: folder.map_or_else(Vec::new, save_settings),
    }
}

/// The settings that have a game keep its save in `folder`: straight into it, under the ROM's
/// name, as `clear_saves` looks for it; not beside the ROM, nor in a folder of the core's or
/// the content's name.
fn save_settings(folder: &Path) -> Vec<(String, String)> {
    let lines = [
        ("savefile_directory", folder.display().to_string()),
        ("savefiles_in_content_dir", "false".to_owned()),
        ("sort_savefiles_enable", "false".to_owned()),
        ("sort_savefiles_by_content_enable", "false".to_owned()),
    ];
    lines.map(|(name, value)| (name.to_owned(), value)).into()
}

/// The folder a game of `rom` started now keeps its save in, if it is started for a server
/// that keeps the save its players play: the panel's, with the saves of any game of this ROM
/// before removed from it. None for a game that plays the player's own save, where the
/// emulator keeps it.
fn begin_save(rom: &Path, server_save: bool) -> io::Result<Option<PathBuf>> {
    if !server_save {
        return Ok(None);
    }
    let folder = server_saves(rom);
    clear_saves(&folder, rom)?;
    Ok(Some(folder))
}

/// Where the panel keeps the saves of games started for servers that keep their own: one
/// folder for all, as each such save is begun empty every time (`clear_saves`).
#[must_use]
pub fn server_saves(rom: &Path) -> PathBuf {
    panel_file(rom, "server-save")
}

/// Removes the saves of `rom` from `folder`, which is made if it is not there, so that a
/// game started with it begins with an empty save. A server that keeps the save its players
/// play gives a game all there is of it as the game joins; anything left here from a game
/// before, of this server as it was or of another, would be played as if it were the
/// server's. Only files named after the ROM, as the emulator names a game's saves, are
/// touched.
fn clear_saves(folder: &Path, rom: &Path) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let Some(game) = rom.file_stem() else {
        return Ok(());
    };
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.file_stem() == Some(game) && path.is_file() {
            std::fs::remove_file(path)?;
        }
    }
    Ok(())
}

/// `fixed` as the changes they are.
fn fixed_changes(fixed: &'static [FixedChange]) -> impl Iterator<Item = Change> {
    fixed.iter().map(|&(what, why, lines)| Change {
        what: what.to_owned(),
        why,
        settings: lines
            .iter()
            .map(|&(name, value)| (name.to_owned(), value.to_owned()))
            .collect(),
    })
}

/// What the panel changes in the emulator for a bot's game, given the player's own
/// `settings`: what it changes for every game, and that nobody plays this one. Nobody types
/// in it, so the player's hotkeys are left as they are.
fn bot_changes_to(settings: &str) -> Vec<Change> {
    let mut changes = changes_to(settings, false);
    changes.extend(fixed_changes(&BOT_CHANGES));
    changes
}

/// What the panel changes in the emulator for a game it starts, given the player's own
/// `settings`; `typing` says the player types the chat in the game.
fn changes_to(settings: &str, typing: bool) -> Vec<Change> {
    let fixed = fixed_changes(&FIXED_CHANGES);
    // Not those turned off whatever key they are on, which are said once already.
    let is_fixed = |name: &str| {
        let mut fixed = FIXED_CHANGES.iter().flat_map(|&(_, _, lines)| lines);
        fixed.any(|&(fixed, _)| fixed == name)
    };
    let mut hotkeys = typing_hotkeys(settings);
    hotkeys.retain(|&(name, _)| !is_fixed(name));
    let typed = typing.then(|| typing_change(&hotkeys)).flatten();
    fixed.chain(typed).collect()
}

/// `changes` as the settings file that makes them, laid over the player's own.
fn overrides(changes: &[Change]) -> String {
    let mut file = String::new();
    for (name, value) in changes.iter().flat_map(|change| &change.settings) {
        // Writing to a String cannot fail.
        let _ = writeln!(file, "{name} = \"{value}\"");
    }
    file
}

/// Parallel Launcher's `RetroArch`: the program, the settings the launcher keeps for it, and
/// its Nintendo 64 core.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Install {
    program: PathBuf,
    /// What the program is given before `RetroArch`'s own arguments: for one in a Flatpak,
    /// `flatpak`'s, to run it. Nothing for a program that is `RetroArch` itself.
    before: Vec<OsString>,
    settings: PathBuf,
    core: PathBuf,
}

impl Install {
    /// The install under Parallel Launcher's data folder, if all of it is there.
    #[cfg(windows)]
    fn under(data: &Path) -> Option<Self> {
        Self {
            program: data.join("retroarch").join("retroarch.exe"),
            before: Vec::new(),
            settings: data.join("retroarch.cfg"),
            core: data
                .join("retro-data")
                .join("cores")
                .join("parallel_n64_next_libretro.dll"),
        }
        .if_whole()
    }

    /// The install under Parallel Launcher's data folder, if all of it is there: `RetroArch` as
    /// the launcher downloads it, an `AppImage`.
    #[cfg(target_os = "linux")]
    fn under(data: &Path) -> Option<Self> {
        Self {
            program: data
                .join("appimage")
                .join("RetroArch-Linux-x86_64.AppImage"),
            before: Vec::new(),
            settings: data.join("retroarch.cfg"),
            core: data
                .join("retro-data")
                .join("cores")
                .join("parallel_n64_next_libretro.so"),
        }
        .if_whole()
    }

    /// This install, if each of its files is there.
    fn if_whole(self) -> Option<Self> {
        [&self.program, &self.settings, &self.core]
            .iter()
            .all(|path| path.is_file())
            .then_some(self)
    }

    /// This PC's install, if Parallel Launcher is installed and has run a game once, which is
    /// when it writes `RetroArch`'s settings.
    #[cfg(windows)]
    #[must_use]
    pub fn find() -> Option<Self> {
        let local = std::env::var_os("LOCALAPPDATA")?;
        Self::under(&PathBuf::from(local).join("parallel-launcher").join("data"))
    }

    /// This PC's install, if Parallel Launcher is installed and has run a game once, which is
    /// when it writes `RetroArch`'s settings: from its packages, which keep their data under
    /// `$XDG_DATA_HOME`, or else from Flathub, whose `RetroArch` runs in the Flatpak's sandbox
    /// and is started through `flatpak`.
    #[cfg(target_os = "linux")]
    #[must_use]
    pub fn find() -> Option<Self> {
        let packaged =
            crate::files::data_home().and_then(|data| Self::under(&data.join("parallel-launcher")));
        packaged.or_else(|| Self::in_flatpak(&PathBuf::from(std::env::var_os("HOME")?)))
    }

    /// Parallel Launcher from Flathub, if it is installed and has run a game once. The paths
    /// are the same inside its sandbox as outside, which shares the home folder.
    #[cfg(target_os = "linux")]
    fn in_flatpak(home: &Path) -> Option<Self> {
        const APP: &str = "ca.parallel_launcher.ParallelLauncher";
        let data = home
            .join(".var")
            .join("app")
            .join(APP)
            .join("data")
            .join("parallel-launcher");
        let program = std::env::var_os("PATH")
            .into_iter()
            .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
            .map(|folder| folder.join("flatpak"))
            .find(|program| program.is_file())?;
        let mut before: Vec<OsString> = vec!["run".into(), "--command=retroarch".into()];
        if wayland_with_x11() {
            // As for an AppImage (`XWAYLAND`), told to the sandbox, which gives no X11 to an
            // app that may use Wayland.
            before.extend(["--nosocket=wayland".into(), "--socket=x11".into()]);
        }
        before.push(APP.into());
        Self {
            program,
            before,
            settings: data.join("retroarch.cfg"),
            core: data
                .join("retro-data")
                .join("cores")
                .join("parallel_n64_next_libretro.so"),
        }
        .if_whole()
    }

    /// What the program is started with to run `rom`, `overrides` laid over its settings.
    fn arguments(&self, rom: &Path, overrides: &Path) -> Vec<OsString> {
        let mut arguments = self.before.clone();
        arguments.extend([
            "-c".into(),
            self.settings.clone().into(),
            "--appendconfig".into(),
            overrides.into(),
            "-L".into(),
            self.core.clone().into(),
            rom.into(),
        ]);
        arguments
    }

    /// What starting a game changes in the emulator, for the player to be shown: for that
    /// run only, and never in their own settings file. `typing` says the player types the
    /// chat in the game.
    ///
    /// # Errors
    /// Fails if the player's settings cannot be read.
    pub fn changes(&self, typing: bool) -> io::Result<Vec<Change>> {
        self.changes_with(typing, None)
    }

    /// What starting a game changes, the game keeping its save in `save` if a folder is
    /// given, in place of the player's own. With none, what is done about a server's save is
    /// still said, as the player is shown these before any server is asked.
    fn changes_with(&self, typing: bool, save: Option<&Path>) -> io::Result<Vec<Change>> {
        let mut changes = changes_to(&self.read_settings()?, typing);
        changes.extend(window_change());
        changes.push(save_change(save));
        Ok(changes)
    }

    /// The player's settings as text. A byte that is no text, as in a path typed in another
    /// encoding, is no reason to refuse to join: only the lines read here matter.
    fn read_settings(&self) -> io::Result<String> {
        Ok(String::from_utf8_lossy(&std::fs::read(&self.settings)?).into_owned())
    }

    /// Starts `rom` and returns the emulator's process ID. The game is left running when the
    /// panel closes, as one started from Parallel Launcher is. `typing` says the player will
    /// type the chat in the game, so the emulator's hotkeys on typing keys are turned off.
    ///
    /// With `server_save`, the game is started for a server that keeps the save its players
    /// play: with a save in the panel's own folder, begun empty, in place of the player's.
    ///
    /// # Errors
    /// Fails if the player's settings cannot be read, the settings laid over them cannot be
    /// written, the saves of a game before cannot be removed, or `RetroArch` cannot be
    /// started.
    pub fn start(&self, rom: &Path, typing: bool, server_save: bool) -> io::Result<u32> {
        let save = self::begin_save(rom, server_save)?;
        let changes = self.changes_with(typing, save.as_deref())?;
        self.launch(rom, &changes, "game.retroarch.cfg")
    }

    /// Starts `rom` as a bot's game (`bot_changes_to`) and returns the emulator's process ID.
    /// Each bot's game has a ROM of its own, and its settings a file named after it, as
    /// several start at once. `server_save` is as for `start`: a bot's save is its ROM's too.
    /// Otherwise its save is kept in the bot games' own folder (`bot_saves`).
    ///
    /// # Errors
    /// As `start`, or if the bot games' save folder cannot be made.
    pub fn start_bot(&self, rom: &Path, server_save: bool) -> io::Result<u32> {
        let save_change = bot_save(rom, server_save)?;
        let settings = self.read_settings()?;
        let name = rom.file_stem().unwrap_or_default().to_string_lossy();
        // The player's core options, which a game reads from beside the emulator's settings
        // unless those name another file; none yet is none to copy.
        let theirs = match core_options_named(&settings) {
            Some(path) => PathBuf::from(path),
            None => self.settings.with_file_name("retroarch-core-options.cfg"),
        };
        let theirs = match std::fs::read(&theirs) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error),
        };
        let core_options = panel_file(rom, &format!("{name}.core-options.cfg"));
        write_creating_folder(&core_options, &bot_core_options(&theirs))?;
        let mut changes = bot_changes_to(&settings);
        changes.push(bot_picture_change(&core_options));
        changes.push(save_change);
        self.launch(rom, &changes, &format!("{name}.retroarch.cfg"))
    }

    /// Starts `rom` with `changes` laid over the player's settings, from a file of that name.
    fn launch(&self, rom: &Path, changes: &[Change], file: &str) -> io::Result<u32> {
        let overrides = panel_file(rom, file);
        write_creating_folder(&overrides, &self::overrides(changes))?;
        let mut command = Command::new(&self.program);
        command.args(self.arguments(rom, &overrides));
        spawn(command)
    }

    /// Copies `rom`'s save files into a new folder, named by the time, in the folder under
    /// `backups` named after the ROM, and returns how many there were. A session adds what
    /// anyone in it gets to the player's own save for good, so each join keeps the save as it
    /// was before.
    ///
    /// # Errors
    /// Fails if a save is there but cannot be copied.
    pub fn back_up_saves(&self, rom: &Path, backups: &Path) -> io::Result<usize> {
        let settings = self.read_settings()?;
        let (Some(saves), Some(game)) = (save_directory(&settings), rom.file_stem()) else {
            return Ok(0);
        };
        // Each game's copies apart: kept together, a join of one game after another's would
        // copy it again each time, and thirty joins of one would push the other's out.
        let backups = backups.join(game);
        // The emulator names each save after the ROM: its name, then the kind of save.
        let of_this_game = |path: &PathBuf| path.file_stem() == Some(game) && path.is_file();
        let found: Vec<PathBuf> = match std::fs::read_dir(saves) {
            Ok(entries) => entries
                .filter_map(|entry| Some(entry.ok()?.path()))
                .filter(of_this_game)
                .collect(),
            // No save folder yet: the game has not been played.
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        back_up(&found, &backups)
    }
}

/// Copies the save files `found` into a new folder under `backups`, named by the time, and
/// returns how many there were, for whichever program plays the game.
///
/// # Errors
/// Fails if a save cannot be copied.
pub(crate) fn back_up(found: &[PathBuf], backups: &Path) -> io::Result<usize> {
    if found.is_empty() {
        return Ok(0);
    }
    // Joining again with the saves as they were, as after a mistyped password, makes no new
    // backup: thirty such tries would otherwise push out every one from before.
    if newest_backup_holds(backups, found) {
        return Ok(found.len());
    }
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let folder = backups.join(seconds.to_string());
    std::fs::create_dir_all(&folder)?;
    for save in found {
        if let Some(name) = save.file_name() {
            std::fs::copy(save, folder.join(name))?;
        }
    }
    forget_old_backups(backups);
    Ok(found.len())
}

/// Starts the emulator and returns its process ID. Its process is kept (`Started`), so that
/// `close` ends that process and no other that has its number since.
#[cfg(windows)]
fn spawn(mut command: Command) -> io::Result<u32> {
    let child = command.spawn()?;
    let pid = child.id();
    Started::keep(pid, child);
    Ok(pid)
}

/// Starts the emulator and returns its process ID: that of the `RetroArch` it comes to run,
/// which is the program started only once an `AppImage` has mounted itself, and another process
/// for one in a Flatpak.
///
/// It runs in a process group of its own, so the Ctrl+C that ends `b3313-bridge` in a terminal
/// leaves the game running, as a game started from Parallel Launcher is left; and it lets any
/// of the player's own programs read its memory, as on Windows, where Linux would let only this
/// one (`allow_reading`).
#[cfg(target_os = "linux")]
fn spawn(mut command: Command) -> io::Result<u32> {
    use std::os::unix::process::CommandExt as _;
    if wayland_with_x11() {
        // Under XWayland (`XWAYLAND`): `RetroArch` takes a Wayland desktop where it finds
        // one, and finds none by this name.
        command.env("WAYLAND_DISPLAY", "b3313-under-xwayland");
    }
    // What it prints is its own, as on Windows, where it has no console: not the terminal's
    // that `b3313-bridge` runs in.
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    command.process_group(0);
    // SAFETY: the closure runs in the new process between fork and exec, where only calls safe
    // in a signal handler may be made: `allow_reading` makes one system call, and touches no
    // memory.
    unsafe {
        command.pre_exec(|| {
            allow_reading();
            Ok(())
        })
    };
    let mut child = command.spawn()?;
    let started = child.id();
    // Waited for, so that it does not stay in the process list as a zombie once it ends.
    std::thread::spawn(move || child.wait());
    let pid = crate::process::emulator_started_by(started);
    // The process it runs as, kept by when it started, as it may not be this one's child.
    if let Some(since) = started_at(pid) {
        Started::keep(pid, since);
    }
    Ok(pid)
}

/// Lets any program of the same user read and write this process's memory, as Windows lets
/// any: under Yama's usual `ptrace_scope` of 1, Linux lets only its parent, and a panel opened
/// again, or `b3313-bridge` run beside the panel, could not join a game already running. It
/// lasts through `exec`. A system without Yama, or where it is stricter, refuses this, and the
/// game starts all the same.
#[cfg(target_os = "linux")]
fn allow_reading() {
    // SAFETY: takes no pointers: the arguments are plain numbers.
    let _ = unsafe { libc::prctl(libc::PR_SET_PTRACER, libc::PR_SET_PTRACER_ANY, 0, 0, 0) };
}

/// Whether the desktop is a Wayland one that also has X11, through `XWayland`, as GNOME's and
/// KDE's have.
#[cfg(target_os = "linux")]
fn wayland_with_x11() -> bool {
    let is_set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    is_set("WAYLAND_DISPLAY") && is_set("DISPLAY")
}

/// How a game the panel starts is changed on a Wayland desktop, in the player's words: there
/// the emulator is started as an X11 window, through `XWayland`. No setting does it.
#[cfg(target_os = "linux")]
const XWAYLAND: (&str, &str) = (
    "It opens as an X11 window, through XWayland.",
    "Wayland lets no program read the keys typed into another's window. Through XWayland, the \
     bridge can read the keys the chat is typed with in the game's window, and the mouse over \
     it, as on Windows and X11 desktops.",
);

/// The change made in how the game's window is opened on this desktop, if any.
fn window_change() -> Option<Change> {
    #[cfg(target_os = "linux")]
    if wayland_with_x11() {
        let (what, why) = XWAYLAND;
        return Some(Change {
            what: what.to_owned(),
            why,
            settings: Vec::new(),
        });
    }
    None
}

/// Closes the emulator this program started as process `pid`, as a bot's game is closed when
/// its bot games are stopped. Nothing is done to a process this program did not start, or one
/// that has ended: the player may have closed it, and another program, their own game even,
/// have its number now.
///
/// # Errors
/// Fails if the emulator cannot be closed.
pub fn close(pid: u32) -> io::Result<()> {
    match Started::take(pid) {
        // Ended at once: nobody plays a bot's game, and what it saved is the session's.
        Some(started) => started.end(),
        None => Ok(()),
    }
}

/// An emulator this program started, by its process ID, with what tells it from any process
/// given that number after it ends: on Windows its process, held open, which keeps the number
/// its own; on Linux when it started, as it may be no child of this one (`spawn`).
#[derive(Debug)]
struct Started {
    pid: u32,
    proof: Proof,
}

#[cfg(windows)]
type Proof = std::process::Child;
#[cfg(target_os = "linux")]
type Proof = u64;

/// The emulators started and not closed yet.
static STARTED: std::sync::Mutex<Vec<Started>> = std::sync::Mutex::new(Vec::new());

/// The list of emulators started, which nothing can leave half changed.
fn started_list() -> std::sync::MutexGuard<'static, Vec<Started>> {
    STARTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Started {
    /// Keeps the emulator started as `pid`, forgetting those that have ended since.
    fn keep(pid: u32, proof: Proof) {
        let mut list = started_list();
        list.retain_mut(Self::is_running);
        list.push(Self { pid, proof });
    }

    /// The emulator started as `pid`, taken from the list, if it is there.
    fn take(pid: u32) -> Option<Self> {
        let mut list = started_list();
        let at = list.iter().position(|started| started.pid == pid)?;
        Some(list.swap_remove(at))
    }

    #[cfg(windows)]
    fn is_running(&mut self) -> bool {
        matches!(self.proof.try_wait(), Ok(None))
    }

    /// Ends it, through the process held open, which no other can be.
    #[cfg(windows)]
    fn end(mut self) -> io::Result<()> {
        if !self.is_running() {
            return Ok(());
        }
        self.proof.kill()
    }

    #[cfg(target_os = "linux")]
    fn is_running(&mut self) -> bool {
        started_at(self.pid) == Some(self.proof)
    }

    /// Ends it, if the process of its number is still the one that started when it did.
    #[cfg(target_os = "linux")]
    fn end(mut self) -> io::Result<()> {
        if !self.is_running() {
            return Ok(());
        }
        let pid = libc::pid_t::try_from(self.pid)
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: takes no pointers: the arguments are plain numbers.
        let ended = unsafe { libc::kill(pid, libc::SIGKILL) };
        let error = io::Error::last_os_error();
        // One that ended since the look above is closed already.
        if ended == 0 || error.raw_os_error() == Some(libc::ESRCH) {
            Ok(())
        } else {
            Err(error)
        }
    }
}

/// When process `pid` started, in the system's ticks since it booted, from its
/// `/proc/<pid>/stat`: the field that follows the name in parentheses, and nineteen more.
/// None if there is no such process.
#[cfg(target_os = "linux")]
fn started_at(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, after_name) = stat.rsplit_once(')')?;
    after_name.split_ascii_whitespace().nth(19)?.parse().ok()
}

/// Where the panel keeps a file named `file` that a game it starts reads: among the panel's own
/// files, not in a folder of the player's that a ROM they chose may be in; beside `rom` only
/// where the panel has no folder.
fn panel_file(rom: &Path, file: &str) -> PathBuf {
    crate::files::folder().map_or_else(|| rom.with_file_name(file), |folder| folder.join(file))
}

fn write_creating_folder(path: &Path, text: &str) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(path, text)
}

/// The core options file the emulator's settings name, if they name one:
/// `core_options_path = "..."`.
fn core_options_named(settings: &str) -> Option<&str> {
    settings.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        let path = value.trim().trim_matches('"');
        (key.trim() == "core_options_path" && !path.is_empty()).then_some(path)
    })
}

/// The folder `RetroArch` keeps saves in, from its settings: `savefile_directory = "..."`.
fn save_directory(settings: &str) -> Option<&Path> {
    settings.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        let folder = value.trim().trim_matches('"');
        (key.trim() == "savefile_directory" && !folder.is_empty()).then(|| Path::new(folder))
    })
}

/// The backups in `backups`, oldest first: the folders this module named, by the second they
/// were made.
fn backup_folders(backups: &Path) -> Vec<(u64, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(backups) else {
        return Vec::new();
    };
    let mut made: Vec<(u64, PathBuf)> = entries
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let seconds = path.file_name()?.to_str()?.parse().ok()?;
            Some((seconds, path))
        })
        .collect();
    made.sort_unstable();
    made
}

/// Whether the newest backup holds `saves`, and nothing else, as they are now.
fn newest_backup_holds(backups: &Path, saves: &[PathBuf]) -> bool {
    let Some((_, newest)) = backup_folders(backups).pop() else {
        return false;
    };
    let held = std::fs::read_dir(&newest).map_or(0, Iterator::count);
    held == saves.len()
        && saves.iter().all(|save| {
            let kept = save
                .file_name()
                .map(|name| std::fs::read(newest.join(name)));
            matches!((kept, std::fs::read(save)), (Some(Ok(kept)), Ok(now)) if kept == now)
        })
}

/// Removes all but the newest `BACKUPS_KEPT` backups, so joining daily for years does not fill
/// the disk. Only folders this module named, by the second they were made, are touched.
fn forget_old_backups(backups: &Path) {
    let made = backup_folders(backups);
    let extra = made.len().saturating_sub(BACKUPS_KEPT);
    for (_, folder) in made.into_iter().take(extra) {
        // One that cannot be removed now is tried again at the next join.
        let _ = std::fs::remove_dir_all(folder);
    }
}

#[cfg(test)]
mod tests {
    use super::{BACKUPS_KEPT, Install, bot_changes_to, changes_to, overrides};
    use std::path::{Path, PathBuf};

    #[test]
    fn what_the_player_is_shown_is_what_the_emulator_is_given() {
        let theirs = "input_pause_toggle = \"p\"\ninput_menu_toggle = \"f1\"\n\
                      input_enable_hotkey = \"space\"\n";
        let changes = changes_to(theirs, true);
        let written = overrides(&changes);

        // Every change says what it is and why, and its settings are all that is written.
        assert!(
            changes
                .iter()
                .all(|change| !change.what.is_empty() && !change.why.is_empty())
        );
        let settings: usize = changes.iter().map(|change| change.settings.len()).sum();
        assert_eq!(written.lines().count(), settings);
        // What keeps a session in step, and what keeps it all out of their own settings.
        for needed in [
            "audio_enable = \"true\"",
            "rewind_enable = \"false\"",
            "input_load_state = \"nul\"",
            "input_toggle_fast_forward_btn = \"nul\"",
            "config_save_on_exit = \"false\"",
        ] {
            assert!(written.contains(needed), "{needed} is missing");
        }
        // Their own hotkey on a typing key is named to them with its key, and turned off.
        let named = changes.iter().any(|c| c.what.contains("pause toggle (p)"));
        assert!(named);
        assert!(written.contains("input_pause_toggle = \"nul\""));
        // But not the key they hold for a hotkey to act, without which all would act alone.
        assert!(!written.contains("input_enable_hotkey"));

        // One the panel turns off on any key is said, and written, once.
        let both = changes_to("input_rewind = \"backspace\"\n", true);
        assert_eq!(overrides(&both).matches("input_rewind = ").count(), 1);
        assert!(both.iter().all(|c| !c.what.contains("rewind (backspace)")));

        // With the chat typed in the panel, their hotkeys are left as they are.
        let untyped = changes_to(theirs, false);
        assert_eq!(untyped.len() + 1, changes.len());
        assert!(!overrides(&untyped).contains("input_pause_toggle"));
    }

    #[test]
    fn a_bots_game_is_windowed_muted_reads_no_controller_and_runs_behind_other_windows() {
        let theirs = "input_pause_toggle = \"p\"\n";
        let written = overrides(&bot_changes_to(theirs));
        for needed in [
            "audio_mute_enable = \"true\"",
            "input_player1_joypad_index = \"15\"",
            "pause_nonactive = \"false\"",
            "video_fullscreen = \"false\"",
            // What every game is given, so the bot's stays in step too.
            "audio_sync = \"true\"",
            "config_save_on_exit = \"false\"",
        ] {
            assert!(written.contains(needed), "{needed} is missing");
        }
        // Nobody types in it, so the player's hotkeys stay as they are.
        assert!(!written.contains("input_pause_toggle"));
        // Said to the player: each of those, the picture's size and where it saves.
        assert_eq!(super::bot_changes().count(), super::BOT_CHANGES.len() + 2);
    }

    #[test]
    fn a_bots_game_saves_in_a_folder_of_the_bot_games_and_not_the_players() -> std::io::Result<()> {
        let work = scratch("bot-saves");
        let rom = work.join("bot-games").join("game-bot1.z64");
        let change = super::bot_save(&rom, false)?;
        let saves = work.join("bot-games").join("saves");
        let made = saves.is_dir();
        std::fs::remove_dir_all(&work)?;
        assert!(made, "the folder is made for the emulator to save in");
        let written = overrides(std::slice::from_ref(&change));
        assert!(
            written.contains(&format!("savefile_directory = \"{}\"", saves.display())),
            "{written}"
        );
        assert!(written.contains("sort_savefiles_enable = \"false\""));
        // What the player is shown of it is among what a bot's game is changed in.
        assert!(super::bot_changes().any(|what| what == change.what));
        Ok(())
    }

    #[test]
    fn a_bots_game_draws_smaller_with_the_players_other_core_options() {
        let theirs = "parallel-n64-gfxplugin = \"gliden64\"\n\
                      parallel-n64-screensize = \"2880x2160\"\n\
                      parallel-n64-parallel-rdp-upscaling = \"8x\"\n";
        let options = super::bot_core_options(theirs);
        assert!(options.contains("parallel-n64-gfxplugin = \"gliden64\""));
        assert!(options.contains("parallel-n64-screensize = \"640x480\""));
        assert!(options.contains("parallel-n64-parallel-rdp-upscaling = \"1x\""));
        assert!(!options.contains("2880x2160") && !options.contains("8x"));
        // With none of the player's own, the size is still set.
        assert!(super::bot_core_options("").contains("640x480"));
        // And the game is pointed at them.
        let change = super::bot_picture_change(Path::new(r"C:\panel\bot1.core-options.cfg"));
        assert_eq!(
            overrides(&[change]),
            "core_options_path = \"C:\\panel\\bot1.core-options.cfg\"\n"
        );
        assert_eq!(
            super::core_options_named("core_options_path = \"\"\n"),
            None
        );
        assert_eq!(
            super::core_options_named("core_options_path = \"D:\\o.cfg\"\n"),
            Some("D:\\o.cfg")
        );
    }

    #[test]
    fn a_game_for_a_servers_save_keeps_it_in_the_panels_folder_and_any_other_where_it_was() {
        // What is said of it is said whichever game it is, as the player reads the changes
        // before a server is asked; only a game for a server's save is given the settings.
        let said = super::save_change(None);
        assert!(!said.what.is_empty() && !said.why.is_empty());
        assert_eq!(overrides(std::slice::from_ref(&said)), "");

        let kept = super::save_change(Some(Path::new(r"C:\panel\server-save")));
        assert_eq!((&kept.what, kept.why), (&said.what, said.why));
        let written = overrides(&[kept]);
        for needed in [
            "savefile_directory = \"C:\\panel\\server-save\"",
            // Straight into that folder, wherever the player's own settings sort saves.
            "savefiles_in_content_dir = \"false\"",
            "sort_savefiles_enable = \"false\"",
            "sort_savefiles_by_content_enable = \"false\"",
        ] {
            assert!(written.contains(needed), "{needed} is missing");
        }
    }

    #[test]
    fn a_game_for_a_servers_save_begins_with_none_of_its_own_left_from_before()
    -> std::io::Result<()> {
        let work = scratch("server-save");
        let folder = work.join("made").join("server-save");
        let rom = Path::new("C:/games/game.z64");
        // The folder is made, and a game that never ran there has nothing to remove.
        super::clear_saves(&folder, rom)?;
        assert!(folder.is_dir());

        for name in ["game.srm", "game.eep", "bot game.srm", "notes.txt"] {
            std::fs::write(folder.join(name), b"from before")?;
        }
        std::fs::create_dir_all(folder.join("game"))?;
        super::clear_saves(&folder, rom)?;
        let mut left: Vec<String> = std::fs::read_dir(&folder)?
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .collect();
        left.sort();
        let _ = std::fs::remove_dir_all(&work);
        // Its own saves are gone; another game's, as a bot's beside it, and anything that is
        // no save of this ROM's are left.
        assert_eq!(left, ["bot game.srm", "game", "notes.txt"]);
        Ok(())
    }

    /// A sample of an emulator's settings with the hotkeys it is to name, kept as files so
    /// that another program holding the same rule can be tested against the same two.
    #[test]
    fn the_typing_hotkeys_of_a_sample_of_settings_are_the_ones_expected() {
        let settings = include_str!("../../tests/data/typing_hotkeys.cfg");
        let expected = include_str!("../../tests/data/typing_hotkeys.expected");

        let found: Vec<&str> = super::typing_hotkeys(settings)
            .into_iter()
            .map(|(name, _)| name)
            .collect();

        assert_eq!(found, expected.lines().collect::<Vec<_>>());
    }

    #[test]
    fn hotkeys_on_typing_keys_are_turned_off_and_nothing_else_is() {
        // As Parallel Launcher writes them, and a few a player might add.
        let theirs = "input_pause_toggle = \"p\"\n\
                      input_reset = \"tilde\"\n\
                      input_volume_up = \"add\"\n\
                      input_state_slot_increase = \"num7\"\n\
                      input_menu_toggle = \"f1\"\n\
                      input_exit_emulator = \"escape\"\n\
                      input_close_content = \"escape\"\n\
                      input_toggle_fullscreen = \"f11\"\n\
                      input_screenshot = \"nul\"\n\
                      input_player1_a = \"x\"\n\
                      input_player1_start = \"enter\"\n\
                      input_exit_emulator_btn = \"5\"\n\
                      input_max_users = \"8\"\n\
                      input_driver = \"dinput\"\n\
                      video_driver = \"d\"\n";
        let off: String = overrides(&changes_to(theirs, true))
            .lines()
            .filter(|line| !overrides(&changes_to("", true)).contains(line))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            off,
            "input_pause_toggle = \"nul\"\n\
             input_reset = \"nul\"\n\
             input_volume_up = \"nul\"\n\
             input_state_slot_increase = \"nul\"\n\
             input_close_content = \"nul\""
        );
    }

    #[test]
    fn the_game_starts_with_the_players_settings_and_ours_over_them() {
        let mut install = Install {
            program: PathBuf::from("retroarch.exe"),
            before: Vec::new(),
            settings: PathBuf::from("their.cfg"),
            core: PathBuf::from("core.dll"),
        };
        let given = |install: &Install| -> Vec<String> {
            let arguments = install.arguments(Path::new("game.z64"), Path::new("ours.cfg"));
            arguments
                .iter()
                .filter_map(|a| a.to_str())
                .map(str::to_owned)
                .collect()
        };
        // `RetroArch` reads `--appendconfig` after `-c`, so ours win; the ROM comes last.
        let own = [
            "-c",
            "their.cfg",
            "--appendconfig",
            "ours.cfg",
            "-L",
            "core.dll",
            "game.z64",
        ];
        assert_eq!(given(&install), own);
        // A program that runs `RetroArch`, as `flatpak` does, takes its own arguments first.
        install.before = vec!["run".into(), "app".into()];
        assert_eq!(
            given(&install).get(..2),
            Some(["run", "app"].map(str::to_owned).as_slice())
        );
        assert_eq!(
            given(&install).get(2..),
            Some(own.map(str::to_owned).as_slice())
        );
    }

    /// A folder of this test's own, empty, under the system's temporary one.
    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("b3313-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let _ = std::fs::create_dir_all(&folder);
        folder
    }

    #[test]
    fn joining_copies_this_games_saves_aside_and_no_others() -> std::io::Result<()> {
        let work = scratch("saves");
        let saves = work.join("saves");
        std::fs::create_dir_all(&saves)?;
        std::fs::write(saves.join("game.srm"), b"progress")?;
        std::fs::write(saves.join("game.eep"), b"more")?;
        std::fs::write(saves.join("another game.srm"), b"not ours")?;
        let settings = work.join("their.cfg");
        std::fs::write(
            &settings,
            format!(
                "audio_enable = \"true\"\nsavefile_directory = \"{}\"\n",
                saves.display()
            ),
        )?;
        let install = Install {
            program: PathBuf::from("retroarch.exe"),
            before: Vec::new(),
            settings,
            core: PathBuf::from("core.dll"),
        };
        let all_backups = work.join("backups");
        // This game's are kept apart, in a folder of its name.
        let backups = all_backups.join("game");
        // Older backups than are kept: only the newest stay, and nothing else there is touched.
        for old in 1..=BACKUPS_KEPT {
            std::fs::create_dir_all(backups.join(old.to_string()))?;
        }
        std::fs::create_dir_all(backups.join("the player's own folder"))?;
        // Copies made before each game had a folder are never removed.
        std::fs::create_dir_all(all_backups.join("1"))?;

        assert_eq!(
            install.back_up_saves(Path::new("C:/games/game.z64"), &all_backups)?,
            2
        );

        let made: Vec<PathBuf> = std::fs::read_dir(&backups)?
            .filter_map(|entry| Some(entry.ok()?.path()))
            .collect();
        assert_eq!(made.len(), BACKUPS_KEPT + 1);
        assert!(!backups.join("1").exists());
        assert!(backups.join("2").exists());
        assert!(backups.join("the player's own folder").exists());
        assert!(all_backups.join("1").exists());
        let copied = made.iter().find(|folder| folder.join("game.srm").exists());
        let Some(copied) = copied else {
            unreachable!("the save was not copied");
        };
        assert_eq!(std::fs::read(copied.join("game.srm"))?, b"progress");
        assert!(copied.join("game.eep").exists());
        assert!(!copied.join("another game.srm").exists());
        // Joining again, as after a mistyped password, with the saves as they were: the newest
        // backup, made a while ago, has them, and older ones are not pushed out by copies of it.
        let seconds: u64 = copied
            .file_name()
            .and_then(|name| name.to_str()?.parse().ok())
            .unwrap_or_default();
        let earlier = backups.join((seconds - 10).to_string());
        std::fs::rename(copied, &earlier)?;
        assert_eq!(
            install.back_up_saves(Path::new("C:/games/game.z64"), &all_backups)?,
            2
        );
        assert!(backups.join("2").exists());
        assert_eq!(std::fs::read_dir(&backups)?.count(), BACKUPS_KEPT + 1);
        // Another game's join between two of this one's neither copies this one again nor
        // pushes its copies out.
        assert_eq!(
            install.back_up_saves(Path::new("C:/games/another game.z64"), &all_backups)?,
            1
        );
        assert_eq!(
            install.back_up_saves(Path::new("C:/games/game.z64"), &all_backups)?,
            2
        );
        assert_eq!(std::fs::read_dir(&backups)?.count(), BACKUPS_KEPT + 1);
        assert_eq!(
            std::fs::read_dir(all_backups.join("another game"))?.count(),
            1
        );
        // Changed since, they are backed up again.
        std::fs::write(saves.join("game.srm"), b"further")?;
        install.back_up_saves(Path::new("C:/games/game.z64"), &all_backups)?;
        assert!(!backups.join("2").exists());
        assert!(earlier.exists());
        assert!(all_backups.join("another game").exists());
        // A game never played has nothing to copy, and that is no failure.
        assert_eq!(
            install.back_up_saves(Path::new("unplayed.z64"), &all_backups)?,
            0
        );
        std::fs::remove_dir_all(work)
    }

    /// A program that waits half a minute, as an emulator would run on.
    fn waiting() -> std::process::Command {
        #[cfg(windows)]
        let mut command = {
            let mut command = std::process::Command::new(r"C:\Windows\System32\PING.EXE");
            command.args(["-n", "30", "127.0.0.1"]);
            command
        };
        #[cfg(not(windows))]
        let mut command = {
            let mut command = std::process::Command::new("sleep");
            command.arg("30");
            command
        };
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null());
        command
    }

    #[test]
    fn closing_ends_only_an_emulator_this_program_started() -> std::io::Result<()> {
        use crate::ram::ProcessMemory as _;
        // A program that only has the number, as one given it after the emulator ended would:
        // it is left running.
        let mut other = waiting().spawn()?;
        super::close(other.id())?;
        let left_running = other.try_wait()?.is_none();
        other.kill()?;
        other.wait()?;
        assert!(left_running, "a program this one did not start was ended");

        // One started as the emulator is, which is ended.
        let pid = super::spawn(waiting())?;
        let process = crate::process::Process::open(pid)?;
        super::close(pid)?;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !process.has_exited() {
            assert!(std::time::Instant::now() < until, "it was not ended");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // Closed, it is forgotten: its number is nothing to close again.
        super::close(pid)
    }

    #[test]
    fn an_install_missing_a_part_is_no_install() {
        // A folder that holds none of `RetroArch`.
        assert_eq!(
            Install::under(&std::env::temp_dir().join("b3313-no-such-launcher")),
            None
        );
    }
}
