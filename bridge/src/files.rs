//! The folder the panel and the command-line bridge keep their files in, and writing a file there
//! so that a crash never leaves half of one.

use std::io::Write as _;
use std::path::{Path, PathBuf};

/// `%APPDATA%\B3313 Extended Multiplayer`: the panel's preferences, the games it builds, save
/// backups and bot games' copies. None where there is no such folder.
#[must_use]
pub fn folder() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(base).join("B3313 Extended Multiplayer"))
}

/// Writes `text` as the whole of the file at `path`, which keeps what it had until all of
/// `text` is on the disk: a crash or a power cut half way leaves the old file, not half a new
/// one. It is written beside the file under a name of this project's own, then moved into place.
///
/// # Errors
/// Fails if the file cannot be written or put in place.
pub fn replace_file(path: &Path, text: &str) -> std::io::Result<()> {
    replace_file_bytes(path, text.as_bytes())
}

/// As `replace_file`, for a file that is not text.
///
/// # Errors
/// Fails if the file cannot be written or put in place.
pub fn replace_file_bytes(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let mut beside = path.as_os_str().to_owned();
    beside.push(".b3313-saving");
    let beside = PathBuf::from(beside);
    let written = std::fs::File::create(&beside).and_then(|mut file| {
        file.write_all(contents)?;
        file.sync_all()
    });
    written
        .and_then(|()| std::fs::rename(&beside, path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&beside);
        })
}
