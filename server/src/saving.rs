//! Writing a file so that a crash never leaves half of one: the server's ban file here, and the
//! panel's and the bridge's files through `b3313_bridge::files`.

use std::io::Write as _;
use std::path::{Path, PathBuf};

/// Writes `contents` as the whole of the file at `path`, which keeps what it had until all of
/// `contents` is on the disk: a crash or a power cut half way leaves the old file, not half a
/// new one. It is written beside the file under a name of this project's own, then moved into
/// place.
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
