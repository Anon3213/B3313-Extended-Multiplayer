//! Shared progress: what every player got during the session, which every game adds to its save.
//!
//! The server cannot see a game, so it cannot check that a star was really collected. It limits
//! how fast each player may add progress instead, and logs every addition with who made it, so the
//! server's owner, the host or a moderator can kick or ban a player who hands everyone stars.

use crate::limits::Bucket;
use b3313_protocol::{PROGRESS_SIZE, Progress};
use std::hash::{BuildHasher as _, Hasher as _, RandomState};
use std::path::Path;
use std::time::{Duration, Instant};

/// Progress a player may add at once: a star, then its door, say, and a switch, with room to spare.
const ALLOWANCE: u32 = 8;
/// And one more after this long, beyond that.
const REFILL_INTERVAL: Duration = Duration::from_secs(15);

/// How much progress one player may still add.
#[derive(Clone, Copy, Debug)]
pub struct Allowance(Bucket);

impl Allowance {
    #[must_use]
    pub fn new(now: Instant) -> Self {
        Self(Bucket::full(f64::from(ALLOWANCE), now))
    }

    /// Takes as much of `count` as there is, as each new star, key, switch or door costs one,
    /// and says how much that was.
    fn take(&mut self, count: u32, now: Instant) -> u32 {
        let rate = REFILL_INTERVAL.as_secs_f64().recip();
        self.0.take_up_to(count, rate, f64::from(ALLOWANCE), now)
    }
}

/// What came of a player's report of their progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing the session lacked.
    Known,
    /// This much new progress, now the session's.
    Added(u32),
    /// This much, while the player's allowance has nothing left; the session did not take it.
    Refused(u32),
}

/// The session's progress: everything each player got during it.
#[derive(Debug, Default)]
pub struct SessionProgress {
    progress: Progress,
    /// Raised whenever the progress grows, so each player is sent it once more.
    version: u64,
}

impl SessionProgress {
    /// A session that begins with what an earlier one's players got, as a kept save has it.
    #[must_use]
    pub fn kept(progress: Progress) -> Self {
        Self {
            // Counted as news if there is any, so that whoever joins is sent it.
            version: u64::from(!progress.is_empty()),
            progress,
        }
    }

    /// Takes a player's report of what their game got during the session: as much of it as
    /// their allowance has room for. The bridge reports the rest again, so it is taken as the
    /// allowance comes back, and none of it is refused for good.
    pub fn receive(
        &mut self,
        report: &Progress,
        allowance: &mut Allowance,
        now: Instant,
    ) -> Outcome {
        let new = report.without(&self.progress);
        if new.is_empty() {
            return Outcome::Known;
        }
        let taken = allowance.take(new.count(), now);
        if taken == 0 {
            return Outcome::Refused(new.count());
        }
        self.progress.add(&new.first(taken));
        self.version += 1;
        Outcome::Added(taken)
    }

    #[must_use]
    pub const fn progress(&self) -> &Progress {
        &self.progress
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }
}

/// The name of the file a game's session progress is kept in, in the folder a server keeps
/// them in: one a game, by the game's word.
#[must_use]
pub fn kept_file_name(game: u8) -> String {
    format!("progress-{}.save", b3313_protocol::game::word(game))
}

/// A session's save as a server keeps it in a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeptSave {
    /// The save's number, which no save of this server had before and which is another once
    /// the save has been emptied. A server that owns the save its players play asks that
    /// their games were started with the save of this number (`b3313_protocol::Terms`), so
    /// that a game still holding what an emptied save had is not let back in with it. Never 0.
    pub number: u64,
    pub progress: Progress,
}

impl KeptSave {
    /// A save with nothing in it yet, under a new number: drawn at random, so that a server
    /// set up anew never comes to a number a player's game was once started with.
    #[must_use]
    pub fn empty() -> Self {
        // The standard library's randomly keyed hasher, new to every call, as for the
        // gate's cookies; any bit set keeps it from 0, which is no save's number.
        let number = RandomState::new().build_hasher().finish() | 1;
        Self {
            number,
            progress: Progress::default(),
        }
    }
}

/// What a kept save says above its two lines.
fn kept_heading(game: u8) -> String {
    format!(
        "# B3313 Extended Multiplayer: what the players of {} got together on this server\n\
         # (stars, keys, switches and doors), which whoever joins is given, and the number of\n\
         # this save. The server writes this file; `reset` at its console empties it.\n",
        b3313_protocol::game::describe(game)
    )
}

const NUMBER_WORD: &str = "number ";
const PROGRESS_WORD: &str = "progress ";

/// Reads a kept save, or none if there is no such file yet.
///
/// # Errors
/// Fails, with a line for the server's owner, if the file is there and cannot be read or is
/// not a save: it is then left as it is, and nothing is written over it.
pub fn read_kept(path: &Path) -> Result<Option<KeptSave>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    let not_a_save = || format!("{} is not a save of shared progress", path.display());
    let line_of = |word: &str| {
        let mut lines = text.lines().map(str::trim);
        lines.find_map(|line| line.strip_prefix(word).map(str::trim))
    };
    let number = line_of(NUMBER_WORD)
        .and_then(|digits| u64::from_str_radix(digits, 16).ok())
        .filter(|number| *number != 0)
        .ok_or_else(not_a_save)?;
    let digits = line_of(PROGRESS_WORD).ok_or_else(not_a_save)?;
    let mut bytes = [0; PROGRESS_SIZE];
    if digits.len() != 2 * PROGRESS_SIZE || !digits.is_ascii() {
        return Err(not_a_save());
    }
    for (byte, pair) in bytes.iter_mut().zip(digits.as_bytes().chunks(2)) {
        let pair = std::str::from_utf8(pair).map_err(|_| not_a_save())?;
        *byte = u8::from_str_radix(pair, 16).map_err(|_| not_a_save())?;
    }
    let progress = Progress::from_bytes(bytes);
    Ok(Some(KeptSave { number, progress }))
}

/// Writes `save` as the kept save of `game`'s session at `path`, whole or not at all, making
/// the folder it is in if that is not there.
///
/// # Errors
/// Fails if the file cannot be written or put in place.
pub fn write_kept(path: &Path, game: u8, save: &KeptSave) -> std::io::Result<()> {
    use std::fmt::Write as _;
    let mut text = kept_heading(game);
    // Writing to a String cannot fail.
    let _ = write!(text, "{NUMBER_WORD}{:016x}\n{PROGRESS_WORD}", save.number);
    for byte in save.progress.bytes() {
        let _ = write!(text, "{byte:02x}");
    }
    text.push('\n');
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    crate::saving::replace_file_bytes(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::{
        ALLOWANCE, Allowance, KeptSave, Outcome, REFILL_INTERVAL, SessionProgress, kept_file_name,
        read_kept, write_kept,
    };
    use b3313_protocol::{PROGRESS_SIZE, Progress};
    use std::time::Instant;

    /// A file of this test run's own, removed when dropped.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let file = format!("b3313-progress-{}-{name}", std::process::id());
            Self(std::env::temp_dir().join(file))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn a_kept_save_reads_back_as_written_and_a_missing_one_is_no_progress() -> Result<(), String> {
        let scratch = Scratch::new("round-trip");
        assert_eq!(read_kept(&scratch.0)?, None);

        let got = KeptSave {
            number: 0x00AB_CDEF_0123_4567,
            progress: stars(37),
        };
        write_kept(&scratch.0, 2, &got).map_err(|error| error.to_string())?;
        assert_eq!(read_kept(&scratch.0)?, Some(got));
        // A session that begins with it sends it to whoever joins; an empty one has no news.
        assert_eq!(SessionProgress::kept(got.progress).version(), 1);
        assert_eq!(SessionProgress::kept(Progress::default()).version(), 0);
        Ok(())
    }

    #[test]
    fn a_new_save_is_empty_and_has_a_number_no_other_has() {
        let (first, second) = (KeptSave::empty(), KeptSave::empty());
        assert!(first.progress.is_empty() && second.progress.is_empty());
        assert_ne!(first.number, second.number);
        assert!(first.number != 0 && second.number != 0);
    }

    #[test]
    fn a_file_that_is_no_save_is_refused_and_left_alone() -> Result<(), String> {
        let scratch = Scratch::new("damaged");
        let progress = format!("progress {}\n", "00".repeat(PROGRESS_SIZE));
        for damaged in [
            "",
            "# only a comment\n",
            "abc\n",
            &"zz".repeat(PROGRESS_SIZE),
            // A save without its number, with no number's number, and without its progress.
            progress.as_str(),
            &format!("number 0\n{progress}"),
            "number 1f\n",
            &format!("number 1f\nprogress {}\n", "zz".repeat(PROGRESS_SIZE)),
        ] {
            std::fs::write(&scratch.0, damaged).map_err(|error| error.to_string())?;
            let read = read_kept(&scratch.0);
            assert!(
                read.as_ref().is_err_and(|why| why.contains("not a save")),
                "{damaged:?}: {read:?}"
            );
            let left = std::fs::read_to_string(&scratch.0).map_err(|error| error.to_string())?;
            assert_eq!(left, damaged);
        }
        Ok(())
    }

    #[test]
    fn each_game_keeps_its_save_in_a_file_of_its_own() {
        let names: Vec<String> = (0..=3).map(kept_file_name).collect();
        for (index, name) in names.iter().enumerate() {
            assert!(names.iter().skip(index + 1).all(|other| other != name));
        }
    }

    /// A report with the first `stars` stars of the star bytes.
    fn stars(stars: usize) -> Progress {
        let mut bytes = [0; PROGRESS_SIZE];
        for star in 0..stars {
            if let Some(byte) = bytes.get_mut(4 + star / 8) {
                *byte |= 1 << (star % 8);
            }
        }
        Progress::from_bytes(bytes)
    }

    /// One player's session, with their allowance, from `start`.
    struct Player {
        session: SessionProgress,
        allowance: Allowance,
        start: Instant,
    }

    impl Player {
        fn new() -> Self {
            let start = Instant::now();
            Self {
                session: SessionProgress::default(),
                allowance: Allowance::new(start),
                start,
            }
        }

        /// Reports the first `count` stars, `waited` refill intervals after the start.
        fn report(&mut self, count: usize, waited: u32) -> Outcome {
            let now = self.start + REFILL_INTERVAL * waited;
            self.session
                .receive(&stars(count), &mut self.allowance, now)
        }
    }

    #[test]
    fn new_progress_is_added_once_and_known_progress_is_not_news() {
        let mut player = Player::new();
        assert_eq!(player.report(2, 0), Outcome::Added(2));
        assert_eq!(player.session.version(), 1);
        assert_eq!(player.report(2, 0), Outcome::Known);
        assert_eq!(player.report(3, 0), Outcome::Added(1));
        assert_eq!(player.session.progress().count(), 3);
    }

    #[test]
    fn more_than_the_allowance_is_taken_only_as_it_refills() {
        let mut player = Player::new();
        // A report the allowance could never hold whole is still taken, a part at a time: a
        // player who got ahead of it must not be shut out for the rest of the session.
        assert_eq!(player.report(40, 0), Outcome::Added(ALLOWANCE));
        assert_eq!(player.session.progress().count(), ALLOWANCE);
        assert_eq!(player.report(40, 0), Outcome::Refused(40 - ALLOWANCE));

        assert_eq!(player.report(40, 3), Outcome::Added(3));
        assert_eq!(player.session.progress().count(), ALLOWANCE + 3);
    }
}
