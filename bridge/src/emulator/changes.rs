//! What the panel changes in the emulator for a game it starts, each in the player's words
//! with the settings that do it: one list, which the Play page shows and the settings laid
//! over the player's are written from.

use std::fmt::Write as _;
use std::path::Path;

/// One thing the panel changes in the emulator for a game it starts: what, in the player's
/// words, why, and the settings that do it, each with the value it is given.
///
/// The player is shown these, as they are their emulator's settings and not the panel's: the
/// same list is what `Install::start` writes, so what is shown is what is done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub what: String,
    pub why: &'static str,
    pub(super) settings: Vec<(String, String)>,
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
pub(super) const BOT_CHANGES: [FixedChange; 4] = [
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
pub(super) fn bot_save_change(folder: &Path) -> Change {
    let (what, why) = BOT_SAVE;
    Change {
        what: what.to_owned(),
        why,
        settings: save_settings(folder),
    }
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
pub(super) fn bot_core_options(theirs: &str) -> String {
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
pub(super) fn bot_picture_change(path: &Path) -> Change {
    let (what, why, _) = BOT_PICTURE;
    Change {
        what: what.to_owned(),
        why,
        settings: vec![("core_options_path".to_owned(), path.display().to_string())],
    }
}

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
pub(super) fn typing_hotkeys(settings: &str) -> Vec<(&str, &str)> {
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
pub(super) fn save_change(folder: Option<&Path>) -> Change {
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
pub(super) fn bot_changes_to(settings: &str) -> Vec<Change> {
    let mut changes = changes_to(settings, false);
    changes.extend(fixed_changes(&BOT_CHANGES));
    changes
}

/// What the panel changes in the emulator for a game it starts, given the player's own
/// `settings`; `typing` says the player types the chat in the game.
pub(super) fn changes_to(settings: &str, typing: bool) -> Vec<Change> {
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
pub(super) fn overrides(changes: &[Change]) -> String {
    let mut file = String::new();
    for (name, value) in changes.iter().flat_map(|change| &change.settings) {
        // Writing to a String cannot fail.
        let _ = writeln!(file, "{name} = \"{value}\"");
    }
    file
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
pub(super) fn window_change() -> Option<Change> {
    #[cfg(target_os = "linux")]
    if super::wayland_with_x11() {
        let (what, why) = XWAYLAND;
        return Some(Change {
            what: what.to_owned(),
            why,
            settings: Vec::new(),
        });
    }
    None
}
