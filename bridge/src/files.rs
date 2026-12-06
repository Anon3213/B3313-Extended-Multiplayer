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

/// Copies the file at `from` to `to`, which keeps what it had until the whole copy is on the
/// disk, as `replace_file` writes: a copy cut short, by a crash or a program closed half way,
/// is never left at `to` to be taken for whole.
///
/// # Errors
/// Fails if the file cannot be copied or put in place.
pub fn copy_file(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut beside = to.as_os_str().to_owned();
    beside.push(".b3313-copying");
    let beside = PathBuf::from(beside);
    std::fs::copy(from, &beside)
        // Opened to write, as Windows flushes no file opened only to read.
        .and_then(|_| {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&beside)?
                .sync_all()
        })
        .and_then(|()| std::fs::rename(&beside, to))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&beside);
        })
}

#[cfg(test)]
mod tests {
    use super::{copy_file, read_settings};

    #[test]
    fn a_copy_is_put_in_place_whole_or_not_at_all() -> std::io::Result<()> {
        let folder = std::env::temp_dir().join(format!("b3313-copy-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder)?;
        let (from, to) = (folder.join("from.z64"), folder.join("to.z64"));
        std::fs::write(&from, b"the whole game")?;
        std::fs::write(&to, b"what was there")?;
        copy_file(&from, &to)?;
        assert_eq!(std::fs::read(&to)?, b"the whole game");
        // A copy that fails leaves what was there, and nothing of its own beside it.
        let failed = copy_file(&folder.join("no such file"), &to);
        let left: Vec<_> = std::fs::read_dir(&folder)?
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .collect();
        let kept = std::fs::read(&to)?;
        std::fs::remove_dir_all(&folder)?;
        assert!(failed.is_err());
        assert_eq!(kept, b"the whole game");
        assert_eq!(left.len(), 2, "{left:?}");
        Ok(())
    }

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
