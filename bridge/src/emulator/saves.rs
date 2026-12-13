//! Where a game the panel starts keeps its save, and the copies of the player's saves made
//! before each join.

use super::changes::{Change, bot_save_change, save_change};
use super::{Install, panel_file};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// How many copies of each game's save are kept, one made at each join.
pub(super) const BACKUPS_KEPT: usize = 30;

/// Where the bot's game of `rom`, its own copy of the player's ROM, keeps its save: beside the
/// bot games' copies, in the panel's folder (`bot_games::rom_copy`).
fn bot_saves(rom: &Path) -> PathBuf {
    rom.with_file_name("saves")
}

/// The change that says where the bot's game of `rom` keeps its save, its folder made: a
/// server's, begun empty, with `server_save`, as for the player's game; else the bot games'.
pub(super) fn bot_save(rom: &Path, server_save: bool) -> io::Result<Change> {
    if let Some(folder) = self::begin_save(rom, server_save)? {
        return Ok(save_change(Some(&folder)));
    }
    let folder = bot_saves(rom);
    std::fs::create_dir_all(&folder)?;
    Ok(bot_save_change(&folder))
}

/// The folder a game of `rom` started now keeps its save in, if it is started for a server
/// that keeps the save its players play: the panel's, with the saves of any game of this ROM
/// before removed from it. None for a game that plays the player's own save, where the
/// emulator keeps it.
pub(super) fn begin_save(rom: &Path, server_save: bool) -> io::Result<Option<PathBuf>> {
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
pub(super) fn clear_saves(folder: &Path, rom: &Path) -> io::Result<()> {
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

impl Install {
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
