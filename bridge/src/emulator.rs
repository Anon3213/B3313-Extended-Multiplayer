//! Starts the game in the `RetroArch` that Parallel Launcher installed, with the player's own
//! settings and controls, so joining needs no second program opened by hand: for the panel's
//! Play page and `b3313-bridge play` alike.

mod changes;
mod saves;
mod started;
#[cfg(test)]
mod tests;

pub use changes::{Change, bot_changes};
pub(crate) use saves::back_up;
pub use saves::server_saves;
pub use started::close;

use changes::{
    bot_changes_to, bot_core_options, bot_picture_change, changes_to, overrides, save_change,
    window_change,
};
use saves::{begin_save, bot_save};
use started::spawn;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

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

/// Whether the desktop is a Wayland one that also has X11, through `XWayland`, as GNOME's and
/// KDE's have.
#[cfg(target_os = "linux")]
fn wayland_with_x11() -> bool {
    let is_set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    is_set("WAYLAND_DISPLAY") && is_set("DISPLAY")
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
