use super::changes::{BOT_CHANGES, typing_hotkeys};
use super::saves::{BACKUPS_KEPT, clear_saves};
use super::{Install, bot_changes_to, changes_to, overrides};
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
    assert_eq!(super::bot_changes().count(), BOT_CHANGES.len() + 2);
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
fn a_game_for_a_servers_save_begins_with_none_of_its_own_left_from_before() -> std::io::Result<()> {
    let work = scratch("server-save");
    let folder = work.join("made").join("server-save");
    let rom = Path::new("C:/games/game.z64");
    // The folder is made, and a game that never ran there has nothing to remove.
    clear_saves(&folder, rom)?;
    assert!(folder.is_dir());

    for name in ["game.srm", "game.eep", "bot game.srm", "notes.txt"] {
        std::fs::write(folder.join(name), b"from before")?;
    }
    std::fs::create_dir_all(folder.join("game"))?;
    clear_saves(&folder, rom)?;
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
    let settings = include_str!("../../../tests/data/typing_hotkeys.cfg");
    let expected = include_str!("../../../tests/data/typing_hotkeys.expected");

    let found: Vec<&str> = typing_hotkeys(settings)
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
