//! The folder the panel and the command-line bridge keep their files in, and writing a file there
//! so that a crash never leaves half of one.

use std::path::{Path, PathBuf};

/// `%APPDATA%\B3313 Extended Multiplayer`: the panel's preferences, the games it builds, save
/// backups and bot games' copies. None where there is no such folder.
#[cfg(windows)]
#[must_use]
pub fn folder() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(base).join("B3313 Extended Multiplayer"))
}

/// `$XDG_DATA_HOME/b3313-extended-multiplayer`, which is `~/.local/share/...` unless the user
/// says otherwise: the panel's preferences, the games it builds, save backups and bot games'
/// copies, together, as on Windows, in the folder Linux keeps programs' data in. None without a
/// home folder.
#[cfg(not(windows))]
#[must_use]
pub fn folder() -> Option<PathBuf> {
    Some(data_home()?.join("b3313-extended-multiplayer"))
}

/// The folder Linux keeps programs' data in: `$XDG_DATA_HOME`, or else `~/.local/share`, as
/// the XDG base directory standard has it. None without either.
#[cfg(not(windows))]
#[must_use]
pub fn data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            Some(
                PathBuf::from(std::env::var_os("HOME")?)
                    .join(".local")
                    .join("share"),
            )
        })
}

/// Reads a file of settings as text. What is not UTF-8 in it becomes the replacement
/// character, where reading it as text would refuse the whole file: one edited by hand and
/// saved in another encoding still has its settings, for every program that reads it.
///
/// # Errors
/// Fails if the file cannot be read.
pub fn read_settings(path: &Path) -> std::io::Result<String> {
    Ok(String::from_utf8_lossy(&std::fs::read(path)?).into_owned())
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

/// As `replace_file`, for a file that is not text; the server's ban file is written the same way.
pub use b3313_server::saving::replace_file_bytes;

#[cfg(test)]
mod tests {
    use super::read_settings;

    #[test]
    fn settings_saved_in_another_encoding_are_still_read() -> std::io::Result<()> {
        let name = format!("b3313-settings-encoding-{}.conf", std::process::id());
        let path = std::env::temp_dir().join(name);
        // A comment with an accent as Windows' own encoding writes it, which is not UTF-8.
        std::fs::write(&path, b"# pr\xE9f\xE9rences\nname = Luigi\n")?;
        let text = read_settings(&path);
        let _ = std::fs::remove_file(&path);
        assert!(text?.lines().any(|line| line == "name = Luigi"));
        Ok(())
    }
}
