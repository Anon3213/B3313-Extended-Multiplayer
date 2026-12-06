//! The recompiled game: the multiplayer ROM made a native program by `N64Recomp`, which a player
//! may play in place of Parallel Launcher's emulator. It is built apart from this repository,
//! from one version's multiplayer ROM, and plays that ROM alone. It keeps the console's RAM in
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

/// How long the program takes at most to refuse a ROM and end: it checks the ROM's hash before
/// it opens its window.
const REFUSES_WITHIN: Duration = Duration::from_secs(3);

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

    /// Starts it playing `rom`, with what it prints written to `log`, and returns its process
    /// ID.
    ///
    /// # Errors
    /// Fails if it cannot be started, or ends at once, as it does for any ROM but the one it
    /// was made from: the error then says the last thing it printed.
    pub fn start(&self, rom: &Path, log: &Path) -> io::Result<u32> {
        let output = File::create(log)?;
        let mut command = Command::new(&self.program);
        command
            .arg("--rom")
            .arg(rom)
            .current_dir(self.folder())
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

    /// The save files it keeps, one for each game it was made for.
    ///
    /// # Errors
    /// Fails if its save folder is there but cannot be read.
    fn saves(&self) -> io::Result<Vec<PathBuf>> {
        match std::fs::read_dir(self.folder().join("saves")) {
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

        let bare = Recomp::new(Path::new("elsewhere").join("Game.exe"));
        assert_eq!(bare.folder(), Path::new("elsewhere"));
        std::fs::remove_dir_all(release)?;
        std::fs::remove_dir_all(checkout)
    }

    /// Its saves are the `.bin` files of its save folder, and none before it has played.
    #[test]
    fn its_saves_are_found_beside_its_assets() -> std::io::Result<()> {
        let folder = scratch("saves");
        std::fs::create_dir_all(folder.join("assets"))?;
        let program = Recomp::new(folder.join("Game.exe"));
        assert_eq!(program.saves()?, Vec::<PathBuf>::new());
        std::fs::create_dir_all(folder.join("saves"))?;
        std::fs::write(folder.join("saves").join("b3313.a2ae.mp.bin"), [1, 2, 3])?;
        std::fs::write(folder.join("saves").join("b3313.a2ae.mp.bin.bak"), [1])?;
        assert_eq!(
            program.saves()?,
            [folder.join("saves").join("b3313.a2ae.mp.bin")]
        );
        std::fs::remove_dir_all(folder)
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
        let started = Recomp::new(program).start(Path::new("the-rom.z64"), &log);
        assert!(
            matches!(&started, Err(error) if error.to_string().contains("ended at once")),
            "{started:?}"
        );
        let _ = std::fs::remove_dir_all(folder);
    }
}
