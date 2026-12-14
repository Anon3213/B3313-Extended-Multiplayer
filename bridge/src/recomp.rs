//! The recompiled game: the multiplayer ROM made a native program by `N64Recomp`, which a player
//! may play in place of Parallel Launcher's emulator. It is built apart from this repository,
//! for the multiplayer ROMs of one release of this one, and plays those ROMs alone. It keeps the console's RAM in
//! one block, as `RetroArch` does, so a session reads and writes it the same way; what differs
//! is how it is started and where it keeps its save.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The recompiled game's programs, by the names they are built with: recompiled ahead of time
/// from the multiplayer ROM, or at load time from the ROM it is given.
#[cfg(windows)]
const PROGRAMS: [&str; 2] = ["B3313MultiplayerRecompiled.exe", "B3313LiveRecompiled.exe"];
#[cfg(not(windows))]
const PROGRAMS: [&str; 2] = ["B3313MultiplayerRecompiled", "B3313LiveRecompiled"];

/// Whether process `pid` is the recompiled game, however it was started: it draws on the
/// graphics card alone, and so keeps no picture of the game in the console's memory.
pub(crate) fn runs_as(pid: u32) -> bool {
    PROGRAMS.iter().any(|program| {
        crate::process::find_processes(program).is_ok_and(|found| found.contains(&pid))
    })
}

/// The folder its save copies are kept in, under the panel's, beside the emulator's, which are
/// named after their ROMs.
const BACKUPS: &str = "B3313 Recompiled";

/// The folder of Lua mods, in the folder the program runs from.
pub(crate) const MODS: &str = "lua-mods";

/// How long the program takes at most to refuse a ROM and end: it checks the ROM's hash before
/// it opens its window.
const REFUSES_WITHIN: Duration = Duration::from_secs(3);
/// The variable that names the player's Super Mario 64 ROM to the game, which reads the letters
/// it draws the chat in from it.
pub const SM64_ROM_VARIABLE: &str = "B3313_SM64_ROM";

/// The recompiled game, by the program the player chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recomp {
    program: PathBuf,
}

impl Recomp {
    #[must_use]
    pub const fn new(program: PathBuf) -> Self {
        Self { program }
    }

    /// The program, as the player chose it.
    #[must_use]
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// The folder it runs from, where it finds its `assets` and, beside `portable.txt`, keeps
    /// its `saves`: its own folder, or the one above for a program left where it was built.
    fn folder(&self) -> PathBuf {
        // A path's parent is empty past its first folder, and the empty path is no folder: it
        // would look in the working directory.
        let named = |folder: &&Path| !folder.as_os_str().is_empty();
        let own = self
            .program
            .parent()
            .filter(named)
            .unwrap_or_else(|| Path::new("."));
        [Some(own), own.parent().filter(named)]
            .into_iter()
            .flatten()
            .find(|folder| folder.join("assets").is_dir())
            .unwrap_or(own)
            .to_path_buf()
    }

    /// Starts it playing `rom`, with what it prints written to `log` and the variables
    /// `environment` set, and returns its process ID.
    ///
    /// # Errors
    /// Fails if it cannot be started, or ends at once, as it does for any ROM but the one it
    /// was made from: the error then says the last thing it printed.
    pub fn start(&self, rom: &Path, log: &Path, environment: &[(&str, String)]) -> io::Result<u32> {
        // It runs from a folder of its own, where a path relative to this one's would lead
        // elsewhere: both are given whole.
        let program = Self::new(std::path::absolute(&self.program)?);
        let rom = std::path::absolute(rom)?;
        if let Some(folder) = log.parent().filter(|folder| !folder.as_os_str().is_empty()) {
            std::fs::create_dir_all(folder)?;
        }
        let output = File::create(log)?;
        let mut command = Command::new(&program.program);
        command
            .arg("--rom")
            .arg(&rom)
            .current_dir(program.folder())
            .envs(environment.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null())
            .stdout(output.try_clone()?)
            .stderr(output);
        no_console(&mut command);
        let mut child = command.spawn()?;
        let until = Instant::now() + REFUSES_WITHIN;
        while Instant::now() < until {
            if let Some(status) = child.try_wait()? {
                let printed = std::fs::read_to_string(log).unwrap_or_default();
                let last = printed
                    .lines()
                    .rev()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .unwrap_or("nothing");
                return Err(io::Error::other(format!(
                    "the recompiled game ended at once ({status}), saying: {last}"
                )));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let pid = child.id();
        // Waited for, so that it leaves nothing behind once it ends.
        std::thread::spawn(move || child.wait());
        Ok(pid)
    }

    /// The folder it runs Lua mods from, since its release 0.3.0: `lua-mods` in the folder it
    /// runs from, there or not. The name is the program's own (`lua_modlist.cpp` there).
    #[must_use]
    pub fn mods_folder(&self) -> PathBuf {
        self.folder().join(MODS)
    }

    /// The folder it keeps its saves in: beside `portable.txt` in the folder it runs from, as a
    /// release has it, or else in its own folder of the user's, as one built by hand keeps
    /// them. None where there is no such folder.
    fn save_folder(&self) -> Option<PathBuf> {
        let folder = self.folder();
        let data = if folder.join("portable.txt").is_file() {
            folder
        } else {
            data_folder()?
        };
        Some(data.join("saves"))
    }

    /// The save files it keeps, one for each game it was made for.
    ///
    /// # Errors
    /// Fails if its save folder is there but cannot be read.
    fn saves(&self) -> io::Result<Vec<PathBuf>> {
        let Some(folder) = self.save_folder() else {
            return Ok(Vec::new());
        };
        match std::fs::read_dir(folder) {
            Ok(entries) => Ok(entries
                .filter_map(|entry| Some(entry.ok()?.path()))
                .filter(|path| path.extension().is_some_and(|kind| kind == "bin"))
                .filter(|path| path.is_file())
                .collect()),
            // Not played yet.
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    /// Copies its saves into a new folder, in a folder of its own under `backups`, as
    /// `Install::back_up_saves` does the emulator's, and returns how many there were.
    ///
    /// # Errors
    /// Fails if a save is there but cannot be copied.
    pub fn back_up_saves(&self, backups: &Path) -> io::Result<usize> {
        crate::emulator::back_up(&self.saves()?, &backups.join(BACKUPS))
    }
}

/// The name the program keeps its data under where it has no `portable.txt`.
const PROGRAM_ID: &str = "B3313Recompiled";

/// Where the program keeps its data without `portable.txt`, as its runtime decides
/// (`get_app_folder_path` in `RecompFrontend`): under the user's local application data.
#[cfg(windows)]
fn data_folder() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").filter(|folder| !folder.is_empty())?;
    Some(PathBuf::from(local).join(PROGRAM_ID))
}

/// Where the program keeps its data without `portable.txt`, as its runtime decides: the folder
/// `APP_FOLDER_PATH` names, or else `~/.config/<its name>`.
#[cfg(not(windows))]
fn data_folder() -> Option<PathBuf> {
    let named =
        |name| std::env::var_os(name).filter(|value: &std::ffi::OsString| !value.is_empty());
    if let Some(folder) = named("APP_FOLDER_PATH") {
        return Some(PathBuf::from(folder));
    }
    Some(
        PathBuf::from(named("HOME")?)
            .join(".config")
            .join(PROGRAM_ID),
    )
}

/// Starts the program with no console window of its own, which a program built as a console
/// one would open when started from the panel.
#[cfg(windows)]
pub(crate) fn no_console(command: &mut Command) {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
const fn no_console(_: &mut Command) {}

#[cfg(test)]
mod tests {
    use super::Recomp;
    use std::path::{Path, PathBuf};

    fn scratch(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("b3313-recomp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        folder
    }

    /// A program beside its assets runs from its own folder, and one left in its build folder
    /// from the folder above, which holds them.
    #[test]
    fn it_runs_from_the_folder_with_its_assets() -> std::io::Result<()> {
        let release = scratch("release");
        std::fs::create_dir_all(release.join("assets"))?;
        let program = Recomp::new(release.join("Game.exe"));
        assert_eq!(program.folder(), release);

        let checkout = scratch("checkout");
        std::fs::create_dir_all(checkout.join("assets"))?;
        std::fs::create_dir_all(checkout.join("build"))?;
        let built = Recomp::new(checkout.join("build").join("Game.exe"));
        assert_eq!(built.folder(), checkout);
        // Its mods are looked for where it runs, not beside the program.
        assert_eq!(built.mods_folder(), checkout.join("lua-mods"));

        let bare = Recomp::new(Path::new("elsewhere").join("Game.exe"));
        assert_eq!(bare.folder(), Path::new("elsewhere"));
        std::fs::remove_dir_all(release)?;
        std::fs::remove_dir_all(checkout)
    }

    /// Its saves are the `.bin` files of its save folder, and none before it has played; they
    /// are copied aside into a folder of its own.
    #[test]
    fn its_saves_are_found_beside_its_assets() -> std::io::Result<()> {
        let folder = scratch("saves");
        std::fs::create_dir_all(folder.join("assets"))?;
        // A release keeps its data beside itself, as `portable.txt` tells it.
        std::fs::write(folder.join("portable.txt"), "")?;
        let program = Recomp::new(folder.join("Game.exe"));
        assert_eq!(program.saves()?, Vec::<PathBuf>::new());
        std::fs::create_dir_all(folder.join("saves"))?;
        std::fs::write(folder.join("saves").join("b3313.a2ae.mp.bin"), [1, 2, 3])?;
        std::fs::write(folder.join("saves").join("b3313.a2ae.mp.bin.bak"), [1])?;
        assert_eq!(
            program.saves()?,
            [folder.join("saves").join("b3313.a2ae.mp.bin")]
        );
        let backups = folder.join("backups");
        assert_eq!(program.back_up_saves(&backups)?, 1);
        assert!(backups.join(super::BACKUPS).is_dir());
        std::fs::remove_dir_all(folder)
    }

    /// One built by hand, with no `portable.txt`, keeps its saves in the user's own folder
    /// for it, not beside itself.
    #[test]
    fn without_portable_txt_its_saves_are_in_the_users_folder() -> std::io::Result<()> {
        let folder = scratch("not-portable");
        std::fs::create_dir_all(folder.join("assets"))?;
        std::fs::create_dir_all(folder.join("saves"))?;
        let program = Recomp::new(folder.join("Game.exe"));
        let kept = program.save_folder();
        std::fs::remove_dir_all(&folder)?;
        let Some(kept) = kept else {
            unreachable!("this PC has a folder for programs' data");
        };
        assert_ne!(kept, folder.join("saves"));
        assert!(
            kept.ends_with(Path::new(super::PROGRAM_ID).join("saves")),
            "{kept:?}"
        );
        Ok(())
    }

    /// The ROM and the program are given whole, as it runs from a folder of its own, and its
    /// log is written into a folder made for it. The variables given reach it.
    #[test]
    fn a_rom_named_from_here_is_found_from_where_it_runs() -> std::io::Result<()> {
        let folder = scratch("relative");
        std::fs::create_dir_all(folder.join("assets"))?;
        // A program that prints the ROM it was given and a variable, and ends.
        #[cfg(windows)]
        let program = {
            let program = folder.join("Game.bat");
            std::fs::write(&program, "@echo %~2 %B3313_TEST_LINK%\r\n")?;
            program
        };
        #[cfg(not(windows))]
        let program = {
            use std::os::unix::fs::PermissionsExt as _;
            let program = folder.join("Game");
            std::fs::write(&program, "#!/bin/sh\necho \"$2 $B3313_TEST_LINK\"\n")?;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
            program
        };
        let log = folder.join("not made yet").join("recomp.log");
        let environment = [("B3313_TEST_LINK", "linked".to_owned())];
        let started = Recomp::new(program).start(Path::new("the-rom.z64"), &log, &environment);
        let whole = std::env::current_dir()?.join("the-rom.z64");
        std::fs::remove_dir_all(&folder)?;
        let Err(ended) = started else {
            unreachable!("the program ends at once");
        };
        let said = ended.to_string();
        assert!(said.contains("ended at once"), "{said}");
        let printed = format!("{} linked", whole.display());
        assert!(said.ends_with(&printed), "{said}");
        Ok(())
    }

    /// A program that ends at once, as the recompiled game does for a ROM it was not made
    /// from, is not taken for a game started, and what it printed is said.
    #[test]
    fn a_program_that_ends_at_once_is_reported_with_what_it_said() {
        // Each ends at once: cmd at the end of its empty input, echo once it has printed.
        #[cfg(windows)]
        let program = PathBuf::from(r"C:\Windows\System32\cmd.exe");
        #[cfg(not(windows))]
        let program = PathBuf::from("/bin/echo");
        let folder = scratch("ends");
        let _ = std::fs::create_dir_all(&folder);
        let log = folder.join("recomp.log");
        let started = Recomp::new(program).start(Path::new("the-rom.z64"), &log, &[]);
        assert!(
            matches!(&started, Err(error) if error.to_string().contains("ended at once")),
            "{started:?}"
        );
        let _ = std::fs::remove_dir_all(folder);
    }
}
