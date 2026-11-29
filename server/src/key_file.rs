//! The key file: a server's long-term key, made the first time the server runs and read back
//! every time after, so that it stays the same server to the players who know it.
//!
//! It is apart from the settings file because settings are shown and sent to other people, and
//! whoever has this file can pose as the server.

use b3313_protocol::secure::ServerKey;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The name of the key file kept beside a settings file that names no other, or in the panel's
/// folder for a server the panel or `b3313-bridge host` runs.
pub const DEFAULT_NAME: &str = "server.key";

const HEADER: &str = "# This server's key. Keep it to stay the same server to your players, \
copy it to move the\n# server to another PC, and show it to nobody: whoever has it can pose \
as this server.\n# Delete it to become a new server; players then need a new join code.\n";

/// Where the key of a server whose settings are in `config` is kept, if they name no place.
/// An empty path, for a server with no settings file, gives the folder it is run from.
#[must_use]
pub fn beside(config: &Path) -> PathBuf {
    config.with_file_name(DEFAULT_NAME)
}

/// Reads a key file: the key on a line of its own; blank lines and `#` comments are skipped.
fn parse(text: &str) -> Result<ServerKey, String> {
    let mut lines = crate::config::without_mark(text)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    match (lines.next(), lines.next()) {
        (Some(key), None) => ServerKey::from_private_text(key).map_err(|error| error.to_string()),
        _ => Err("it should hold one key on one line".to_owned()),
    }
}

/// Makes the file at `path` with a new key in it, failing if something is already there:
/// a key is never written over.
///
/// The file is written whole under another name first and then linked in place, as a file
/// left half written, by a crash or a full disk, would stop every later start: it holds no
/// key, and is never replaced.
fn create(path: &Path) -> io::Result<ServerKey> {
    let key = ServerKey::generate().map_err(io::Error::other)?;
    let text = format!("{HEADER}{}\n", key.private_text());
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.new", std::process::id()));
    let temporary = PathBuf::from(temporary);
    // One left by a run that was cut off, with this run's number where a container gives every
    // run the same, must not stop this one.
    let _ = std::fs::remove_file(&temporary);
    write_new(&temporary, |file| file.write_all(text.as_bytes()))?;
    // Fails if a file is there, which is never written over.
    let linked = std::fs::hard_link(&temporary, path);
    let _ = std::fs::remove_file(&temporary);
    match linked {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Err(error),
        // A file system without links, as a memory stick's may be: written in place.
        Err(_) => write_new(path, |file| file.write_all(text.as_bytes()))?,
    }
    Ok(key)
}

/// Makes the file at `path`, failing if something is already there, and has `write` fill it;
/// the file is removed again if that fails.
fn write_new(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Its owner's alone to read, from the moment it exists.
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    let written = write(&mut file).and_then(|()| file.sync_all());
    if written.is_err() {
        drop(file);
        let _ = std::fs::remove_file(path);
    }
    written
}

/// The key kept in the file at `path`, or None if there is no such file yet.
///
/// # Errors
/// Fails, with a message naming the file, if it cannot be read or holds something that is not
/// a key.
pub fn read(path: &Path) -> Result<Option<ServerKey>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text)
            .map(Some)
            .map_err(|error| format!("{} is not a server's key file: {error}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("cannot read {}: {error}", path.display())),
    }
}

/// The key kept in the file at `path`, which is made, with a new key and the folder it is in,
/// if it is not there.
///
/// # Errors
/// Fails, with a message naming the file, if it cannot be read or made, or holds something
/// that is not a key. A file that is there and unreadable is never replaced: that would make
/// this another server without its owner having asked.
pub fn load_or_create(path: &Path) -> Result<ServerKey, String> {
    if let Some(key) = read(path)? {
        return Ok(key);
    }
    let made = |error: io::Error| {
        format!(
            "could not keep this server's key in {}: {error}",
            path.display()
        )
    };
    if let Some(folder) = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
    {
        std::fs::create_dir_all(folder).map_err(made)?;
    }
    create(path).map_err(made)
}

#[cfg(test)]
mod tests {
    use super::{beside, load_or_create, read, write_new};
    use std::io::{self, Write as _};
    use std::path::{Path, PathBuf};

    #[test]
    fn a_key_is_made_in_a_folder_not_there_yet_and_read_without_making_one() -> Result<(), String> {
        let folder = std::env::temp_dir().join(format!("b3313-key-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let path = folder.join("server.key");
        assert_eq!(read(&path).map(|key| key.is_some()), Ok(false));
        assert!(!folder.exists(), "reading makes nothing");
        let made = load_or_create(&path)?;
        let kept = read(&path)?.map(|key| key.public());
        // And nothing else beside it, such as what it was written to first.
        let files: Vec<_> = std::fs::read_dir(&folder)
            .map_err(|error| error.to_string())?
            .filter_map(|entry| Some(entry.ok()?.file_name()))
            .collect();
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(kept, Some(made.public()));
        assert_eq!(files, ["server.key"]);
        Ok(())
    }

    /// A file that could not be written whole, as on a full disk, holds no key, and would
    /// stop every later start were it left.
    #[test]
    fn a_key_file_that_could_not_be_written_whole_is_not_left() {
        let file = Scratch::new("unwritten");
        let full = write_new(&file.0, |file| {
            file.write_all(b"# half")?;
            Err(io::Error::other("the disk is full"))
        });
        assert!(full.is_err());
        assert!(!file.0.exists(), "left half written");
    }

    /// A file in the temporary folder, removed when the test ends.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let file = format!("b3313-key-{name}-{}.key", std::process::id());
            let scratch = Self(std::env::temp_dir().join(file));
            let _ = std::fs::remove_file(&scratch.0);
            scratch
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn a_server_keeps_the_key_it_made_the_first_time() -> Result<(), String> {
        let file = Scratch::new("kept");
        let first = load_or_create(&file.0)?;
        let again = load_or_create(&file.0)?;
        assert_eq!(again.public(), first.public());

        // Another file is another server.
        let other = Scratch::new("other");
        assert_ne!(load_or_create(&other.0)?.public(), first.public());
        Ok(())
    }

    #[test]
    fn a_damaged_key_file_stops_the_server_and_is_left_as_it_was() -> Result<(), String> {
        let file = Scratch::new("damaged");
        let damaged = "# a key was here\nnot a key\n";
        std::fs::write(&file.0, damaged).map_err(|error| error.to_string())?;
        let refused = load_or_create(&file.0);
        assert!(refused.is_err_and(|message| message.contains("b3313-key-damaged")));
        let kept = std::fs::read_to_string(&file.0).map_err(|error| error.to_string())?;
        assert_eq!(kept, damaged, "written over");
        Ok(())
    }

    #[test]
    fn the_key_is_kept_beside_the_settings_unless_they_say_where() {
        let config = Path::new("servers").join("friday.conf");
        assert_eq!(beside(&config), Path::new("servers").join("server.key"));
        assert_eq!(beside(Path::new("friday.conf")), Path::new("server.key"));
        assert_eq!(beside(Path::new("")), Path::new("server.key"));
    }
}
