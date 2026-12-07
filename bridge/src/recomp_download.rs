//! The recompiled game's download: the program pack of a release of B3313 Recompiled (its own
//! repository's GitHub releases), pinned here by address, size and SHA-256, so that a player
//! gets the program by one click and nothing but that file is ever unpacked. A newer bridge pins
//! a newer release.
//!
//! Windows only, as the program is. Windows' own `curl.exe` fetches the pack and its own
//! `tar.exe` unpacks it (both in `System32` since Windows 10 1803), so the bridge takes no HTTP,
//! TLS or zip crate for it.

use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// A release's program pack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Release {
    /// Its version, as the program shows it.
    pub version: &'static str,
    /// Where it is downloaded from: an HTTPS address, as no other is ever followed.
    url: &'static str,
    /// Its size in bytes, which the download may not pass.
    pub size: u64,
    /// The SHA-256 of the whole zip, in lowercase hex.
    sha256: &'static str,
    /// The one folder the zip holds, with the program in it.
    folder: &'static str,
    /// The games it plays, as `b3313_protocol::game` numbers them: each is made from one
    /// version's multiplayer ROM, and plays no other.
    plays: &'static [u8],
}

/// The release this bridge downloads.
pub const RELEASE: Release = Release {
    version: "0.2.0",
    url: "https://github.com/Anon3213/B3313-Recompiled/releases/download/v0.2.0/\
          B3313Recompiled-0.2.0-windows-x64.zip",
    size: 16_977_428,
    sha256: "a4954f44c834f0cce7d8c8bb3c28006971fac0a7e197b2543f8a2e4f2ffe00f6",
    folder: "B3313Recompiled-0.2.0-windows-x64",
    // All three versions, each as the multiplayer ROM this program's patches make.
    plays: &[1, 2, 3],
};

/// How long curl may take to reach the server, and the slowest download it goes on with for a
/// minute: a download that stalls ends, and is said to have failed, where it would wait for
/// good.
const CONNECT_SECONDS: &str = "30";
const SLOWEST_BYTES_A_SECOND: &str = "1024";
const SLOW_SECONDS: &str = "60";

/// The program in a pack's folder.
const PROGRAM: &str = "B3313LiveRecompiled.exe";
/// The list of a pack's own files, which every pack holds: anything else in its folder is the
/// player's.
const SUMS: &str = "SHA256SUMS.txt";
/// Written beside a pack's folder once all of it is unpacked, holding the zip's SHA-256: a folder
/// left half unpacked has none, and is unpacked again.
const UNPACKED: &str = "unpacked";

impl Release {
    /// The folder releases are unpacked in, under the panel's folder.
    fn shelf(panel_folder: &Path) -> PathBuf {
        panel_folder.join("recomp")
    }

    /// This release's own folder, as the zip unpacks it.
    fn home(&self, panel_folder: &Path) -> PathBuf {
        Self::shelf(panel_folder).join(self.folder)
    }

    /// The marker written once this release is unpacked whole.
    fn marker(&self, panel_folder: &Path) -> PathBuf {
        Self::shelf(panel_folder).join(format!("{}.{UNPACKED}", self.folder))
    }

    /// The program, if this release is unpacked whole under the panel's folder.
    #[must_use]
    pub fn installed(&self, panel_folder: &Path) -> Option<PathBuf> {
        let marked = std::fs::read_to_string(self.marker(panel_folder)).ok()?;
        let program = self.home(panel_folder).join(PROGRAM);
        (marked.trim() == self.sha256 && program.is_file()).then_some(program)
    }

    /// Whether `program` is the program of another release downloaded under the panel's folder,
    /// an earlier one, which this release is to take the place of. By its path alone, as the
    /// panel asks each time it draws the choice.
    #[must_use]
    pub fn replaces(&self, program: &Path, panel_folder: &Path) -> bool {
        program.starts_with(Self::shelf(panel_folder))
            && !program.starts_with(self.home(panel_folder))
    }

    /// Whether this release plays the game numbered `game`, as `b3313_protocol::game` numbers
    /// them.
    #[must_use]
    pub fn plays(&self, game: u8) -> bool {
        self.plays.contains(&game)
    }

    /// Why `program`, if it is this release's own under the panel's folder, cannot play the
    /// game numbered `game`, in the player's words; None if it can. A program the player chose
    /// themself is not judged, nor a game this program does not know (0): the program says
    /// itself which ROM it plays.
    #[must_use]
    pub fn refuses(&self, program: &Path, panel_folder: &Path, game: u8) -> Option<String> {
        let own = self.home(panel_folder).join(PROGRAM);
        // A program of another name is told apart without asking the file system, which
        // takes a while, as the panel asks each time it draws. Only a link of another name to
        // this release's program is missed, and the program itself then refuses the ROM.
        let is_named_as_own = program
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(PROGRAM));
        if game == 0 || self.plays(game) || !is_named_as_own || !same_file(program, &own) {
            return None;
        }
        let plays: Vec<String> = self
            .plays
            .iter()
            .map(|&game| b3313_protocol::game::describe(game))
            .collect();
        Some(format!(
            "B3313 Recompiled {} plays {} only, not {}. Join with Parallel Launcher's emulator: \
             choose it in place of the recompiled game on the Play page, or leave out --recomp.",
            self.version,
            plays.join(" and "),
            b3313_protocol::game::describe(game)
        ))
    }

    /// Downloads this release, checks it, unpacks it under the panel's folder and returns the
    /// program, or returns it at once if it is unpacked already. `progress` is kept at the bytes
    /// downloaded so far, for the panel to show. The player's own files of an earlier release
    /// (its saves and settings) are copied into this one, where it has none of its own yet.
    ///
    /// # Errors
    /// Fails, in the player's words, if the download fails or is not the release's file, or if
    /// it cannot be unpacked.
    pub fn install(&self, panel_folder: &Path, progress: &AtomicU64) -> Result<PathBuf, String> {
        self.install_from(panel_folder, progress, None, &AtomicBool::new(false))
    }

    /// As `install`, with the player's files carried over from the release `last_used` is
    /// the program of, the one they played last, if it is an earlier release under the panel's
    /// folder; and with the download stopped once `cancel` is set.
    ///
    /// Only the download heeds `cancel`: once it is in, the release is checked, unpacked and
    /// marked whole, as stopping half way would leave the player's files half carried. So the
    /// result says what came of it whatever `cancel` holds: the program means this release is
    /// installed, and an error that it is not.
    ///
    /// # Errors
    /// As `install`, and if the download was stopped, or the player's files could not all be
    /// carried over: the release is then not taken for unpacked, and is unpacked again at the
    /// next try.
    pub fn install_from(
        &self,
        panel_folder: &Path,
        progress: &AtomicU64,
        last_used: Option<&Path>,
        cancel: &AtomicBool,
    ) -> Result<PathBuf, String> {
        if let Some(program) = self.installed(panel_folder) {
            return Ok(program);
        }
        let releases = Self::shelf(panel_folder);
        std::fs::create_dir_all(&releases).map_err(|error| {
            format!("Could not make the folder {}: {error}.", releases.display())
        })?;
        let zip = releases.join(format!("{}.zip", self.folder));
        self.download(&zip, progress, cancel)?;
        let unpacked = self.unpack(&zip, panel_folder, last_used);
        // The zip is of no more use once unpacked, nor is a file that failed its check.
        let _ = std::fs::remove_file(&zip);
        unpacked
    }

    /// Fetches the pack into `zip` and checks it, removing whatever fails the check.
    fn download(
        &self,
        zip: &Path,
        progress: &AtomicU64,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        remove_parts(zip);
        let part = part_for(zip);
        let failed = |what: String| {
            let _ = std::fs::remove_file(&part);
            Err(what)
        };
        let mut command = Command::new(system_program("curl.exe"));
        command
            // HTTPS alone, through redirects too, and never more than the release's size.
            .args(["--fail", "--location", "--silent", "--show-error"])
            .args(["--proto", "=https", "--proto-redir", "=https"])
            .arg("--max-filesize")
            .arg(self.size.to_string())
            .args(["--connect-timeout", CONNECT_SECONDS])
            .args(["--speed-limit", SLOWEST_BYTES_A_SECOND])
            .args(["--speed-time", SLOW_SECONDS])
            .arg("--output")
            .arg(&part)
            .arg(self.url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        crate::recomp::no_console(&mut command);
        let mut child = command
            .spawn()
            .map_err(|error| format!("Could not start Windows' curl to download it: {error}."))?;
        let status = match follow(&mut child, &part, progress, cancel) {
            Ok(status) => status,
            Err(problem) => return failed(problem),
        };
        if !status.success() {
            let said = child
                .stderr
                .take()
                .and_then(|mut stderr| {
                    let mut text = String::new();
                    io::Read::read_to_string(&mut stderr, &mut text).ok()?;
                    Some(text.trim().to_owned())
                })
                .unwrap_or_default();
            return failed(format!("The download failed: {said}"));
        }
        let data = match std::fs::read(&part) {
            Ok(data) => data,
            Err(error) => return failed(format!("Could not read the download: {error}.")),
        };
        progress.store(length(&data), Ordering::Relaxed);
        if let Err(problem) = self.check(&data) {
            return failed(problem);
        }
        std::fs::rename(&part, zip)
            .map_err(|error| format!("Could not keep the download: {error}."))
    }

    /// Whether `data` is this release's pack.
    fn check(&self, data: &[u8]) -> Result<(), String> {
        let sha256 = hex(&Sha256::digest(data));
        if length(data) == self.size && sha256 == self.sha256 {
            Ok(())
        } else {
            Err(format!(
                "The download is not B3313 Recompiled {}'s file ({} bytes, SHA-256 {sha256}), so \
                 it was thrown away.",
                self.version,
                data.len()
            ))
        }
    }

    /// Unpacks the checked `zip` into the shelf, carries the player's files of earlier releases
    /// over, from the one `last_used` is the program of if it is one, and marks it whole.
    fn unpack(
        &self,
        zip: &Path,
        panel_folder: &Path,
        last_used: Option<&Path>,
    ) -> Result<PathBuf, String> {
        let releases = Self::shelf(panel_folder);
        let mut command = Command::new(system_program("tar.exe"));
        command
            .arg("-xf")
            .arg(zip)
            .arg("-C")
            .arg(&releases)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        crate::recomp::no_console(&mut command);
        let output = command
            .output()
            .map_err(|error| format!("Could not start Windows' tar to unpack it: {error}."))?;
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr);
            return Err(format!("Could not unpack it: {}", said.trim()));
        }
        let home = self.home(panel_folder);
        let program = home.join(PROGRAM);
        if !program.is_file() {
            return Err(format!("The download holds no {PROGRAM}."));
        }
        // Not marked unpacked unless all of the player's files came over: the next try carries
        // what is still missing.
        carry_player_files(&releases, &home, last_used)?;
        std::fs::write(self.marker(panel_folder), self.sha256)
            .map_err(|error| format!("Could not mark it unpacked: {error}."))?;
        Ok(program)
    }
}

/// Waits for the download `child` to end, keeping `progress` at the size of `part` meanwhile,
/// and ends it, and says so, once `cancel` is set.
fn follow(
    child: &mut Child,
    part: &Path,
    progress: &AtomicU64,
    cancel: &AtomicBool,
) -> Result<ExitStatus, String> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(error) => return Err(format!("Could not follow the download: {error}.")),
        }
        if cancel.load(Ordering::Relaxed) {
            // Waited for, so that the part it was writing can be removed.
            let _ = child.kill();
            let _ = child.wait();
            return Err("The download was stopped.".to_owned());
        }
        let got = std::fs::metadata(part).map_or(0, |file| file.len());
        progress.store(got, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// What a download of `zip` is written to until it is checked: a name of this run's own, as a
/// curl of an earlier run may still be writing to its own part, as when the panel closed during
/// a download, and two writing one file would make it neither's.
fn part_for(zip: &Path) -> PathBuf {
    static RUNS: AtomicU64 = AtomicU64::new(0);
    let run = RUNS.fetch_add(1, Ordering::Relaxed);
    zip.with_extension(format!("{}-{run}.part", std::process::id()))
}

/// Removes the parts earlier downloads of `zip` left, each `part_for` named. One a curl still
/// writes cannot be removed on Windows, and is left for a later try.
fn remove_parts(zip: &Path) {
    let (Some(folder), Some(stem)) = (zip.parent(), zip.file_stem()) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let stem = stem.to_string_lossy();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // ".part" alone after the stem too, as earlier versions named the part.
        let is_part = name.strip_prefix(stem.as_ref()).is_some_and(|rest| {
            let ending = rest.get(rest.len().saturating_sub(".part".len())..);
            rest.starts_with('.') && ending.is_some_and(|end| end.eq_ignore_ascii_case(".part"))
        });
        if is_part {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Whether `one` and `other` name the same file, however each is written.
fn same_file(one: &Path, other: &Path) -> bool {
    let whole = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    one == other || whole(one) == whole(other)
}

/// A program of Windows' own, by its path in `System32`, never found through `PATH`.
fn system_program(name: &str) -> PathBuf {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(windows).join("System32").join(name)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// A file's length in bytes as a size is kept.
fn length(data: &[u8]) -> u64 {
    u64::try_from(data.len()).unwrap_or(u64::MAX)
}

/// Copies into `home` the player's files of the releases unpacked before it on `shelf`: the
/// files in a release's folder that its own list of files does not name, as the program writes
/// its saves and settings beside itself. They are taken from the release `last_used` is the
/// program of, the one the player played last, if it is one of them; else each from whichever
/// release has it newest, as the player may have gone back to an older one. A file of `home`'s
/// own pack, or one `home` has as new already, is left as it is: this is called only before
/// `home` is marked unpacked, so nobody has played in it yet.
///
/// The ROMs the program stores beside itself are left behind: they are large, and it stores the
/// ROM it is given again.
///
/// # Errors
/// Fails, in the player's words, if a release's folder cannot be read or a file copied.
fn carry_player_files(shelf: &Path, home: &Path, last_used: Option<&Path>) -> Result<(), String> {
    let entries = std::fs::read_dir(shelf)
        .map_err(|error| format!("Could not look in {}: {error}.", shelf.display()))?;
    let mut releases: Vec<PathBuf> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|other| !same_file(other, home) && other.join(SUMS).is_file())
        .collect();
    // In one order whatever the system lists them in, for files equally new in two.
    releases.sort();
    let played_last = last_used
        .and_then(Path::parent)
        .and_then(|folder| releases.iter().find(|other| same_file(other, folder)));
    if let Some(played_last) = played_last {
        releases = vec![played_last.clone()];
    }
    let mut newest: BTreeMap<PathBuf, (SystemTime, PathBuf)> = BTreeMap::new();
    let mut problems = Vec::new();
    for release in &releases {
        let sums = match std::fs::read_to_string(release.join(SUMS)) {
            Ok(sums) => sums,
            Err(error) => {
                problems.push(format!("{}: {error}", release.join(SUMS).display()));
                continue;
            }
        };
        let own = files_named(&sums);
        for (relative, path) in files_not_named(release, &own, &mut problems) {
            let modified = std::fs::metadata(&path)
                .and_then(|file| file.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            let newer = newest
                .get(&relative)
                .is_none_or(|(kept, _)| modified > *kept);
            if newer {
                newest.insert(relative, (modified, path));
            }
        }
    }
    // The new release's own files stay as its pack has them.
    let home_sums = std::fs::read_to_string(home.join(SUMS)).unwrap_or_default();
    let home_own = files_named(&home_sums);
    for (relative, (modified, path)) in newest {
        if home_own.contains(relative.to_string_lossy().replace('\\', "/").as_str()) {
            continue;
        }
        // A copy an earlier try made is replaced if the file changed since, as the player
        // plays on in the earlier release until this one is whole.
        let to = home.join(&relative);
        let is_as_new = std::fs::metadata(&to)
            .and_then(|file| file.modified())
            .is_ok_and(|kept| kept >= modified);
        if is_as_new {
            continue;
        }
        let copied = to
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| crate::files::copy_file(&path, &to));
        if let Err(error) = copied {
            problems.push(format!("{}: {error}", path.display()));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Could not copy your saves and settings from the earlier release into this one ({}). \
             Nothing was lost: try again.",
            problems.join("; ")
        ))
    }
}

/// The paths a release's list of its own files, `sums`, names, with the list itself. Each line
/// is "<hash> *<path>".
fn files_named(sums: &str) -> HashSet<&str> {
    sums.lines()
        .filter_map(|line| line.split_once(" *").map(|(_, path)| path))
        .chain([SUMS])
        .collect()
}

/// The files in `release`'s folder that `own`, its list of its own files, does not name, and
/// that are no stored ROM, each as its path from the folder and its whole path. What cannot be
/// read is added to `problems`.
fn files_not_named(
    release: &Path,
    own: &HashSet<&str>,
    problems: &mut Vec<String>,
) -> Vec<(PathBuf, PathBuf)> {
    let mut found = Vec::new();
    let mut folders = vec![release.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) => {
                problems.push(format!("{}: {error}", folder.display()));
                continue;
            }
        };
        for entry in entries {
            let path = match entry {
                Ok(entry) => entry.path(),
                Err(error) => {
                    problems.push(format!("{}: {error}", folder.display()));
                    continue;
                }
            };
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let Ok(relative) = path.strip_prefix(release) else {
                continue;
            };
            let named = relative.to_string_lossy().replace('\\', "/");
            let is_rom = path
                .extension()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("z64"));
            if !own.contains(named.as_str()) && !is_rom {
                found.push((relative.to_path_buf(), path.clone()));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::{RELEASE, Release, carry_player_files, hex};
    use sha2::{Digest, Sha256};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use std::time::{Duration, SystemTime};

    /// An earlier release's folder on `shelf`, with its list of its own files, its program,
    /// and `files` of the player's, each written with its text and made `age` seconds ago.
    fn earlier_release(
        shelf: &Path,
        version: &str,
        files: &[(&str, &str)],
        age: u64,
    ) -> std::io::Result<PathBuf> {
        let folder = shelf.join(format!("B3313Recompiled-{version}-windows-x64"));
        std::fs::create_dir_all(&folder)?;
        std::fs::write(
            folder.join("SHA256SUMS.txt"),
            "00 *B3313LiveRecompiled.exe\n",
        )?;
        std::fs::write(folder.join("B3313LiveRecompiled.exe"), version)?;
        let made = SystemTime::now() - Duration::from_secs(age);
        for (name, text) in files {
            let path = folder.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, text)?;
            std::fs::File::options()
                .write(true)
                .open(&path)?
                .set_modified(made)?;
        }
        Ok(folder)
    }

    const SAVE: &str = "saves/b3313.a2ae.mp.bin";

    /// With three releases before, the saves come from whichever has them newest, not from
    /// the first the system lists or the one of the highest version; a file only one has comes
    /// from that one, and the ROMs the program stored are left behind.
    #[test]
    fn the_newest_of_the_players_files_follow_a_new_release() -> std::io::Result<()> {
        let shelf = scratch("newest");
        let first = [
            (SAVE, "0.1.0's"),
            ("controls.json", "keys"),
            ("b3313.a2ae.mp.z64", "ROM"),
        ];
        earlier_release(&shelf, "0.1.0", &first, 300)?;
        earlier_release(&shelf, "0.2.0", &[(SAVE, "0.2.0's")], 100)?;
        earlier_release(&shelf, "0.10.0", &[(SAVE, "0.10.0's")], 200)?;
        let new = shelf.join("B3313Recompiled-0.11.0-windows-x64");
        std::fs::create_dir_all(&new)?;
        carry_player_files(&shelf, &new, None).map_err(std::io::Error::other)?;
        let save = std::fs::read_to_string(new.join(SAVE))?;
        let controls = std::fs::read_to_string(new.join("controls.json"))?;
        let rom_carried = new.join("b3313.a2ae.mp.z64").exists();
        std::fs::remove_dir_all(&shelf)?;
        assert_eq!(save, "0.2.0's");
        assert_eq!(controls, "keys");
        assert!(!rom_carried, "a stored ROM was copied");
        Ok(())
    }

    /// The release the player played last is the one their files come from, whatever is newer
    /// elsewhere.
    #[test]
    fn the_players_files_follow_from_the_release_they_played_last() -> std::io::Result<()> {
        let shelf = scratch("last-played");
        let played = earlier_release(&shelf, "0.1.0", &[(SAVE, "0.1.0's")], 300)?;
        let both = [(SAVE, "0.2.0's"), ("controls.json", "keys")];
        earlier_release(&shelf, "0.2.0", &both, 100)?;
        let new = shelf.join("B3313Recompiled-0.3.0-windows-x64");
        std::fs::create_dir_all(&new)?;
        let program = played.join("B3313LiveRecompiled.exe");
        carry_player_files(&shelf, &new, Some(&program)).map_err(std::io::Error::other)?;
        let save = std::fs::read_to_string(new.join(SAVE))?;
        let controls_carried = new.join("controls.json").exists();
        std::fs::remove_dir_all(&shelf)?;
        assert_eq!(save, "0.1.0's");
        assert!(
            !controls_carried,
            "a file of a release not played last came over"
        );
        Ok(())
    }

    /// A file that cannot be copied is said, and does not keep the others from coming over.
    #[test]
    fn a_file_that_cannot_be_carried_over_is_said() -> std::io::Result<()> {
        let shelf = scratch("carry-fails");
        let files = [(SAVE, "save"), ("controls.json", "keys")];
        earlier_release(&shelf, "0.1.0", &files, 100)?;
        let new = shelf.join("B3313Recompiled-0.2.0-windows-x64");
        std::fs::create_dir_all(&new)?;
        // A file where the saves' folder must go.
        std::fs::write(new.join("saves"), "in the way")?;
        let carried = carry_player_files(&shelf, &new, None);
        let controls = std::fs::read_to_string(new.join("controls.json"))?;
        std::fs::remove_dir_all(&shelf)?;
        assert!(
            carried
                .as_ref()
                .is_err_and(|why| why.contains("b3313.a2ae.mp.bin")),
            "{carried:?}"
        );
        assert_eq!(controls, "keys");
        Ok(())
    }

    /// A carry that failed part way, after which the player played on in the earlier release,
    /// carries the save as it is now at the next try, not the copy the failed one made.
    #[test]
    fn a_save_changed_after_a_failed_carry_comes_over_as_it_is_now() -> std::io::Result<()> {
        let shelf = scratch("carry-again");
        let files = [(SAVE, "before"), ("config/controls.json", "keys")];
        let old = earlier_release(&shelf, "0.1.0", &files, 100)?;
        let new = shelf.join("B3313Recompiled-0.2.0-windows-x64");
        std::fs::create_dir_all(&new)?;
        // A file where the settings' folder must go.
        std::fs::write(new.join("config"), "in the way")?;
        let first = carry_player_files(&shelf, &new, None);
        let copied = std::fs::read_to_string(new.join(SAVE))?;
        // Played on in the earlier release, then the way cleared and the install tried again.
        std::fs::write(old.join(SAVE), "after")?;
        // Later than the copy, which a system may have stamped with the time it was made.
        std::fs::File::options()
            .write(true)
            .open(old.join(SAVE))?
            .set_modified(SystemTime::now() + Duration::from_secs(60))?;
        std::fs::remove_file(new.join("config"))?;
        let second = carry_player_files(&shelf, &new, None);
        let save = std::fs::read_to_string(new.join(SAVE))?;
        std::fs::remove_dir_all(&shelf)?;
        assert!(first.is_err(), "{first:?}");
        assert_eq!(copied, "before");
        assert!(second.is_ok(), "{second:?}");
        assert_eq!(save, "after");
        Ok(())
    }

    /// A download writes to a part of its own, and removes those earlier downloads left, as
    /// one whose panel closed before it ended: never the release's other files.
    #[test]
    fn a_download_leaves_no_part_of_an_earlier_one() -> std::io::Result<()> {
        let shelf = scratch("parts");
        std::fs::create_dir_all(shelf.join(RELEASE.folder))?;
        let zip = shelf.join(format!("{}.zip", RELEASE.folder));
        let (one, other) = (super::part_for(&zip), super::part_for(&zip));
        let left = [one.clone(), shelf.join(format!("{}.part", RELEASE.folder))];
        for part in &left {
            std::fs::write(part, "half")?;
        }
        let marker = shelf.join(format!("{}.unpacked", RELEASE.folder));
        std::fs::write(&marker, "kept")?;
        super::remove_parts(&zip);
        let still_there: Vec<bool> = left.iter().map(|part| part.exists()).collect();
        let kept = marker.exists() && shelf.join(RELEASE.folder).is_dir();
        std::fs::remove_dir_all(&shelf)?;
        assert_ne!(one, other);
        assert_eq!(still_there, [false, false]);
        assert!(kept, "a file of the release's was removed");
        Ok(())
    }

    /// A release whose program is chosen refuses a game it does not play, in words; any other
    /// program, and a game not known, are left to the program to judge.
    #[test]
    fn the_downloaded_release_refuses_a_game_it_does_not_play() {
        let panel = Path::new("panel");
        // The pinned release may play every game, so the rule is tried on one that plays one.
        let (plays, other) = (1, 2);
        let release = Release {
            plays: &[1],
            ..RELEASE
        };
        let own = release.home(panel).join(super::PROGRAM);
        assert!(release.plays(plays) && !release.plays(other));
        assert_eq!(release.refuses(&own, panel, plays), None);
        let refusal = release.refuses(&own, panel, other).unwrap_or_default();
        assert!(refusal.contains(release.version), "{refusal}");
        assert!(refusal.contains("emulator"), "{refusal}");
        let by_hand = Path::new("built").join(super::PROGRAM);
        assert_eq!(release.refuses(&by_hand, panel, other), None);
        assert_eq!(release.refuses(&own, panel, 0), None);
    }

    /// Only the program of another release downloaded beside this one is one this release
    /// takes the place of: not its own, nor one the player keeps anywhere else.
    #[test]
    fn a_release_replaces_only_another_downloaded_release() {
        let panel = Path::new("panel");
        let shelf = panel.join("recomp");
        let earlier = shelf
            .join("B3313Recompiled-0.0.9-windows-x64")
            .join(super::PROGRAM);
        assert!(RELEASE.replaces(&earlier, panel));
        assert!(!RELEASE.replaces(&RELEASE.home(panel).join(super::PROGRAM), panel));
        let by_hand = Path::new("built").join(super::PROGRAM);
        assert!(!RELEASE.replaces(&by_hand, panel));
    }

    /// A download is ended once it is asked to stop, and says so.
    #[test]
    fn a_download_stops_when_asked() -> std::io::Result<()> {
        // A program that runs on, as a stalled download would.
        let mut child = std::process::Command::new(super::system_program("PING.EXE"))
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()?;
        let cancel = AtomicBool::new(true);
        let followed = super::follow(
            &mut child,
            Path::new("no part"),
            &AtomicU64::new(0),
            &cancel,
        );
        let ended = child.try_wait()?;
        assert!(followed.is_err_and(|why| why.contains("stopped")));
        assert!(ended.is_some(), "the download was left running");
        Ok(())
    }

    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "b3313-recomp-download-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        folder
    }

    /// The release pinned is fetched over HTTPS from B3313 Recompiled's own releases, and its
    /// folder is the one its name says.
    #[test]
    fn the_release_pinned_is_whole() {
        // Read as a value, not folded as a constant into each check.
        let pinned = std::hint::black_box(RELEASE);
        assert!(
            pinned
                .url
                .starts_with("https://github.com/Anon3213/B3313-Recompiled/releases/download/")
        );
        assert!(pinned.url.ends_with(&format!("/{}.zip", pinned.folder)));
        assert!(pinned.url.contains(&format!("/v{}/", pinned.version)));
        assert!(pinned.folder.contains(pinned.version));
        assert_eq!(pinned.sha256.len(), 64);
        assert!(
            pinned
                .sha256
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert_ne!(pinned.size, 0);
    }

    /// Only the pinned bytes pass the check.
    #[test]
    fn only_the_release_file_passes() {
        let data = b"a pack";
        let release = Release {
            sha256: "d55b179625eddb11f50e77ddd1bb9660f7373879e56123ffdc1e0a9d9ff30428",
            size: super::length(data),
            ..RELEASE
        };
        assert_eq!(hex(&Sha256::digest(data)), release.sha256);
        assert!(release.check(data).is_ok());
        assert!(release.check(b"a pack!").is_err());
        assert!(release.check(b"a pacK").is_err());
    }

    /// A release is installed only once its marker holds its SHA-256 and its program is there.
    #[test]
    fn a_half_unpacked_release_is_not_installed() -> std::io::Result<()> {
        let panel = scratch("installed");
        let home = Release::shelf(&panel).join(RELEASE.folder);
        std::fs::create_dir_all(&home)?;
        std::fs::write(home.join(super::PROGRAM), b"")?;
        assert_eq!(RELEASE.installed(&panel), None);
        std::fs::write(RELEASE.marker(&panel), "0".repeat(64))?;
        assert_eq!(RELEASE.installed(&panel), None);
        std::fs::write(RELEASE.marker(&panel), RELEASE.sha256)?;
        assert_eq!(RELEASE.installed(&panel), Some(home.join(super::PROGRAM)));
        std::fs::remove_dir_all(panel)
    }

    /// The player's saves and settings in an earlier release's folder are copied into a new
    /// one; the earlier pack's own files and what the new one has already are not.
    #[test]
    fn the_players_files_follow_a_new_release() -> std::io::Result<()> {
        let shelf = scratch("carry");
        let old = shelf.join("B3313Recompiled-0.0.9-windows-x64");
        let new = shelf.join("B3313Recompiled-0.1.0-windows-x64");
        std::fs::create_dir_all(old.join("saves"))?;
        std::fs::create_dir_all(old.join("assets"))?;
        std::fs::create_dir_all(&new)?;
        std::fs::write(
            old.join("SHA256SUMS.txt"),
            "00 *B3313LiveRecompiled.exe\n00 *assets/a.ttf\n",
        )?;
        std::fs::write(old.join("B3313LiveRecompiled.exe"), b"old program")?;
        std::fs::write(old.join("assets").join("a.ttf"), b"old font")?;
        std::fs::write(old.join("saves").join("b3313.a2ae.mp.bin"), b"save")?;
        std::fs::write(old.join("graphics.json"), b"old settings")?;
        std::fs::write(
            new.join("SHA256SUMS.txt"),
            "00 *B3313LiveRecompiled.exe\n00 *graphics.json\n",
        )?;
        // The new pack's own settings, older than the player's: still its own.
        std::fs::write(new.join("graphics.json"), b"new settings")?;
        std::fs::File::options()
            .write(true)
            .open(new.join("graphics.json"))?
            .set_modified(SystemTime::now() - Duration::from_secs(3600))?;
        carry_player_files(&shelf, &new, None).map_err(std::io::Error::other)?;
        assert_eq!(
            std::fs::read(new.join("saves").join("b3313.a2ae.mp.bin"))?,
            b"save"
        );
        assert_eq!(std::fs::read(new.join("graphics.json"))?, b"new settings");
        assert!(!new.join("B3313LiveRecompiled.exe").exists());
        assert!(!new.join("assets").exists());
        std::fs::remove_dir_all(shelf)
    }

    /// Windows' tar unpacks a pack's zip onto the shelf, after which the release is installed
    /// and the player's files of an earlier one are in it.
    #[test]
    fn a_pack_unpacks_and_is_installed() -> Result<(), String> {
        let work = scratch("unpack");
        let made = work.join("made").join(RELEASE.folder);
        let panel = work.join("panel");
        let old = Release::shelf(&panel).join("B3313Recompiled-0.0.9-windows-x64");
        for folder in [&made, &old.join("saves")] {
            std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
        }
        let write =
            |path: PathBuf, text: &str| std::fs::write(path, text).map_err(|e| e.to_string());
        write(made.join(super::PROGRAM), "program")?;
        write(made.join("SHA256SUMS.txt"), "00 *B3313LiveRecompiled.exe\n")?;
        write(old.join("SHA256SUMS.txt"), "00 *B3313LiveRecompiled.exe\n")?;
        write(old.join("saves").join("b3313.a2ae.mp.bin"), "save")?;
        let zip = work.join("pack.zip");
        let made_zip = std::process::Command::new(super::system_program("tar.exe"))
            .args(["-a", "-cf"])
            .arg(&zip)
            .arg("-C")
            .arg(work.join("made"))
            .arg(RELEASE.folder)
            .status()
            .map_err(|error| error.to_string())?;
        assert!(made_zip.success());

        let program = RELEASE.unpack(&zip, &panel, None)?;
        assert_eq!(RELEASE.installed(&panel), Some(program.clone()));
        assert_eq!(
            std::fs::read_to_string(&program).map_err(|e| e.to_string())?,
            "program"
        );
        let carried = program.with_file_name("saves").join("b3313.a2ae.mp.bin");
        assert_eq!(
            std::fs::read_to_string(carried).map_err(|e| e.to_string())?,
            "save"
        );
        std::fs::remove_dir_all(work).map_err(|error| error.to_string())
    }

    /// A release whose player's files could not all come over is not marked unpacked, so the
    /// next try carries them again.
    #[test]
    fn a_pack_whose_players_files_did_not_come_over_is_not_installed() -> Result<(), String> {
        let work = scratch("unpack-fails");
        let made = work.join("made").join(RELEASE.folder);
        let panel = work.join("panel");
        let shelf = Release::shelf(&panel);
        std::fs::create_dir_all(&made).map_err(|error| error.to_string())?;
        earlier_release(&shelf, "0.0.9", &[(SAVE, "save")], 100).map_err(|e| e.to_string())?;
        let write =
            |path: PathBuf, text: &str| std::fs::write(path, text).map_err(|e| e.to_string());
        write(made.join(super::PROGRAM), "program")?;
        write(made.join("SHA256SUMS.txt"), "00 *B3313LiveRecompiled.exe\n")?;
        // A file of the new release's where the saves' folder must go.
        write(made.join("saves"), "in the way")?;
        let zip = work.join("pack.zip");
        let made_zip = std::process::Command::new(super::system_program("tar.exe"))
            .args(["-a", "-cf"])
            .arg(&zip)
            .arg("-C")
            .arg(work.join("made"))
            .arg(RELEASE.folder)
            .status()
            .map_err(|error| error.to_string())?;
        assert!(made_zip.success());

        let unpacked = RELEASE.unpack(&zip, &panel, None);
        let installed = RELEASE.installed(&panel);
        std::fs::remove_dir_all(work).map_err(|error| error.to_string())?;
        assert!(unpacked.is_err(), "{unpacked:?}");
        assert_eq!(installed, None);
        Ok(())
    }

    /// Windows' curl and tar fetch and unpack a release whole, and a second install finds it
    /// installed. Run by hand, as it downloads the release: `cargo nextest run -p b3313-bridge
    /// recomp_download --run-ignored all`.
    #[test]
    #[ignore = "downloads the release from GitHub"]
    fn the_release_downloads_and_unpacks() -> Result<(), String> {
        let panel = scratch("live");
        let progress = AtomicU64::new(0);
        let program = RELEASE.install(&panel, &progress)?;
        assert!(program.is_file());
        assert_eq!(progress.into_inner(), RELEASE.size);
        assert_eq!(RELEASE.install(&panel, &AtomicU64::new(0))?, program);
        assert!(
            !Release::shelf(&panel)
                .join(format!("{}.zip", RELEASE.folder))
                .exists()
        );
        std::fs::remove_dir_all(panel).map_err(|error| error.to_string())
    }
}
