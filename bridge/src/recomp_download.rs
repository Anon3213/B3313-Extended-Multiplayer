//! The recompiled game's download: the program pack of a release of B3313 Recompiled (its own
//! repository's GitHub releases), pinned here by address, size and SHA-256, so that a player
//! gets the program by one click and nothing but that file is ever unpacked. A newer bridge pins
//! a newer release.
//!
//! Windows only, as the program is. Windows' own `curl.exe` fetches the pack and its own
//! `tar.exe` unpacks it (both in `System32` since Windows 10 1803), so the bridge takes no HTTP,
//! TLS or zip crate for it.

use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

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
}

/// The release this bridge downloads.
pub const RELEASE: Release = Release {
    version: "0.1.0",
    url: "https://github.com/Anon3213/B3313-Recompiled/releases/download/v0.1.0/\
          B3313Recompiled-0.1.0-windows-x64.zip",
    size: 16_795_607,
    sha256: "6117db150751aa87257c56be97b0c3f6b6594a6572659fc8c7b85a0b5a032918",
    folder: "B3313Recompiled-0.1.0-windows-x64",
};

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

    /// Downloads this release, checks it, unpacks it under the panel's folder and returns the
    /// program, or returns it at once if it is unpacked already. `progress` is kept at the bytes
    /// downloaded so far, for the panel to show. The player's own files of an earlier release
    /// (its saves and settings) are copied into this one, where it has none of its own yet.
    ///
    /// # Errors
    /// Fails, in the player's words, if the download fails or is not the release's file, or if
    /// it cannot be unpacked.
    pub fn install(&self, panel_folder: &Path, progress: &AtomicU64) -> Result<PathBuf, String> {
        if let Some(program) = self.installed(panel_folder) {
            return Ok(program);
        }
        let releases = Self::shelf(panel_folder);
        std::fs::create_dir_all(&releases).map_err(|error| {
            format!("Could not make the folder {}: {error}.", releases.display())
        })?;
        let zip = releases.join(format!("{}.zip", self.folder));
        self.download(&zip, progress)?;
        let unpacked = self.unpack(&zip, panel_folder);
        // The zip is of no more use once unpacked, nor is a file that failed its check.
        let _ = std::fs::remove_file(&zip);
        unpacked
    }

    /// Fetches the pack into `zip` and checks it, removing whatever fails the check.
    fn download(&self, zip: &Path, progress: &AtomicU64) -> Result<(), String> {
        let part = zip.with_extension("part");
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
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(error) => return failed(format!("Could not follow the download: {error}.")),
            }
            let got = std::fs::metadata(&part).map_or(0, |file| file.len());
            progress.store(got, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(200));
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
    /// over, and marks it whole.
    fn unpack(&self, zip: &Path, panel_folder: &Path) -> Result<PathBuf, String> {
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
        carry_player_files(&releases, &home);
        std::fs::write(self.marker(panel_folder), self.sha256)
            .map_err(|error| format!("Could not mark it unpacked: {error}."))?;
        Ok(program)
    }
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

/// Copies into `home` the player's files of every other release unpacked on `shelf`: the files
/// in its folder that its own list of files does not name, as the program writes its saves and
/// settings beside itself. A file `home` has already is left as it is.
fn carry_player_files(shelf: &Path, home: &Path) {
    let Ok(entries) = std::fs::read_dir(shelf) else {
        return;
    };
    for other in entries.filter_map(|entry| Some(entry.ok()?.path())) {
        if other == home || !other.join(SUMS).is_file() {
            continue;
        }
        let Ok(sums) = std::fs::read_to_string(other.join(SUMS)) else {
            continue;
        };
        // Each line is "<hash> *<path>".
        let own: HashSet<&str> = sums
            .lines()
            .filter_map(|line| line.split_once(" *").map(|(_, path)| path))
            .chain([SUMS])
            .collect();
        copy_files_not_named(&other, &other, home, &own);
    }
}

fn copy_files_not_named(root: &Path, folder: &Path, home: &Path, own: &HashSet<&str>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for path in entries.filter_map(|entry| Some(entry.ok()?.path())) {
        if path.is_dir() {
            copy_files_not_named(root, &path, home, own);
            continue;
        }
        let Ok(relative) = path.strip_prefix(root) else {
            continue;
        };
        let named = relative.to_string_lossy().replace('\\', "/");
        let to = home.join(relative);
        if own.contains(named.as_str()) || to.exists() {
            continue;
        }
        if let Some(parent) = to.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::copy(&path, &to);
    }
}

#[cfg(test)]
mod tests {
    use super::{RELEASE, Release, carry_player_files, hex};
    use sha2::{Digest, Sha256};
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU64;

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
        std::fs::write(new.join("SHA256SUMS.txt"), "00 *B3313LiveRecompiled.exe\n")?;
        std::fs::write(new.join("graphics.json"), b"new settings")?;
        carry_player_files(&shelf, &new);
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

        let program = RELEASE.unpack(&zip, &panel)?;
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
