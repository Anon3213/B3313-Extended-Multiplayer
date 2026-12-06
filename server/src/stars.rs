//! The stars a server knows of, for each game: those its players' bridges reported collecting,
//! and the star objects they saw in areas they loaded (`b3313_protocol::stars`). A race to one
//! star (`crate::race`) is for one of them. The record also keeps the places a warp of a
//! player's bridge took them to (`Packet::Reached`), where "Where am I?" (`crate::where_am_i`)
//! may take its rounds: a place a player walked into may have no way in for a warp, as an
//! area entered only by a painting whose warp node has no object there.
//!
//! **What the server can know.** A star is known only as a bridge reports it: by level, area,
//! behavior parameters and place, from the moment a bridge of this version first reports it.
//! A kept save says which stars were collected only as bits of B3313's own numbering, which the
//! server cannot turn into a place, so the stars a save had before this record began are not
//! in it. A star a box or a boss gives is no object as an area loads, and is known only once
//! someone collects it.
//!
//! **What it costs a changed bridge.** A report is taken only from a player whose game runs
//! and whom the server last had in that star's level and area, and for a star collected,
//! within reach of where it says the star was (`Session::take_star`). A changed bridge can
//! still report stars that are not there, in the area it stands in: a race for one would have
//! nobody win and end when its time is up. A place is taken only once the server has the
//! player's own state in it, so a changed bridge can add only a place its Mario stands in,
//! though not by a warp: a round there takes nobody to it. The record holds a bounded number
//! of each, so it cannot be made to grow without end; once full, a new star takes the place of
//! the one seen longest ago and never collected (`StarRecord::take`), so stars made up do not
//! keep real ones out for good. The server's owner empties the record alone with `reset stars`,
//! and with the shared progress with `reset`.
//!
//! It is kept where the shared progress is (`Config::progress_folder`), as a file of its own
//! beside each game's save, written whole the way the save is; under `progress = forget` it is
//! kept only while the server runs. A file that cannot be read is said in the log and left as
//! it is, and the record begins empty and is kept only until the server stops.

use b3313_protocol::{Sighting, Star, game};
use std::fmt::Write as _;
use std::path::Path;

/// The most stars the record holds of one game, and of one area: far more than B3313 has,
/// and few enough that a bridge reporting stars that are not there fills nothing for long.
pub(crate) const MOST_STARS: usize = 1024;
const MOST_IN_AN_AREA: usize = 32;
/// The most places the record holds of one game: a bound, as for the stars, which a game of
/// "Where am I?" is not likely to want more than.
const MOST_PLACES: usize = 300;

/// A star the server knows of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KnownStar {
    pub level: i16,
    pub area: u8,
    pub parameters: u32,
    /// Where it was: where it was first collected, or else where it was first seen.
    pub position: [f32; 3],
    /// Whether a player was seen to collect it since the record began.
    pub collected: bool,
}

impl KnownStar {
    /// Whether this is the star `star` reports: the same level, area and parameters, which
    /// tell an area's stars apart.
    #[must_use]
    pub fn is(&self, star: &Star) -> bool {
        (self.level, self.area, self.parameters) == (star.level, star.area, star.parameters)
    }

    /// The level and area, as the players' list shows them: `9-2`.
    #[must_use]
    pub fn place(&self) -> String {
        format!("{}-{}", self.level, self.area)
    }
}

/// Which of the stars known a race may be for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pool {
    /// Those a player collected: whatever gates them has been opened, as shared progress only
    /// grows.
    Collected,
    /// Those seen and never collected: riskier, as one may be behind something nobody opened.
    Uncollected,
}

/// The stars known of one game, the places its players' games were taken to by a warp, and a
/// number raised whenever either changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StarRecord {
    stars: Vec<KnownStar>,
    /// Each level and area a warp of a player's bridge arrived in, finding its own way in
    /// (`Packet::Reached`): where "Where am I?" may take its rounds, as a warp can take
    /// everyone there.
    places: Vec<(i16, u8)>,
    version: u64,
}

impl StarRecord {
    /// Takes a star a bridge reported, and says whether the record changed. A star collected
    /// is known as collected from then on, at the place it was first collected; one seen adds
    /// only a star not known.
    ///
    /// Past what the record holds, of the area or of the game, a new star takes the place of
    /// the one seen longest ago and never collected there: stars a changed bridge made up are
    /// seen once, and real ones again each time someone loads their area, which moves them
    /// last. A star collected is never given up; with no other there, the new one is not taken.
    pub fn take(&mut self, sighting: Sighting, star: &Star) -> bool {
        let position = star.position.get();
        if let Some(at) = self.stars.iter().position(|known| known.is(star)) {
            let Some(known) = self.stars.get_mut(at) else {
                return false;
            };
            let is_news = sighting == Sighting::Collected && !known.collected;
            if is_news {
                known.collected = true;
                known.position = position;
                self.version += 1;
            } else if !known.collected {
                // Seen again: kept the longest of those never collected. Only the order, which
                // the file need not have, so no news.
                let seen = self.stars.remove(at);
                self.stars.push(seen);
            }
            return is_news;
        }
        let of_area = |known: &KnownStar| (known.level, known.area) == (star.level, star.area);
        let in_area = self.stars.iter().filter(|known| of_area(known)).count();
        let room = if in_area >= MOST_IN_AN_AREA {
            self.give_up_oldest_seen(of_area)
        } else if self.stars.len() >= MOST_STARS {
            self.give_up_oldest_seen(|_| true)
        } else {
            true
        };
        if !room {
            return false;
        }
        self.stars.push(KnownStar {
            level: star.level,
            area: star.area,
            parameters: star.parameters,
            position,
            collected: sighting == Sighting::Collected,
        });
        self.version += 1;
        true
    }

    /// Gives up the star seen longest ago and never collected of those `among` takes, and says
    /// whether there was one.
    fn give_up_oldest_seen(&mut self, among: impl Fn(&KnownStar) -> bool) -> bool {
        let oldest = (self.stars.iter()).position(|known| !known.collected && among(known));
        oldest.map(|at| self.stars.remove(at)).is_some()
    }

    /// Forgets every star and place, as the server's owner asked, and says whether there was
    /// any.
    pub fn clear(&mut self) -> bool {
        if self.is_empty() {
            return false;
        }
        self.stars.clear();
        self.places.clear();
        self.version += 1;
        true
    }

    /// The star known that `star` reports, if one is.
    #[must_use]
    pub fn known(&self, star: &Star) -> Option<&KnownStar> {
        self.stars.iter().find(|known| known.is(star))
    }

    /// Every star known.
    #[must_use]
    pub fn stars(&self) -> &[KnownStar] {
        &self.stars
    }

    /// Takes a place a warp took a player to, past the menus, and says whether the record
    /// changed. A place past what the record holds is not taken.
    pub fn reached(&mut self, place: (i16, u8)) -> bool {
        let is_news =
            place.0 > 1 && !self.places.contains(&place) && self.places.len() < MOST_PLACES;
        if is_news {
            self.places.push(place);
            self.version += 1;
        }
        is_news
    }

    /// The places a warp took a player to, in the order first reached.
    pub fn places(&self) -> impl Iterator<Item = (i16, u8)> + '_ {
        self.places.iter().copied()
    }

    /// The stars a race may be for, of `pool`.
    #[must_use]
    pub fn pool(&self, pool: Pool) -> Vec<KnownStar> {
        let wanted = pool == Pool::Collected;
        (self.stars.iter())
            .filter(|star| star.collected == wanted)
            .copied()
            .collect()
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.stars.is_empty() && self.places.is_empty()
    }
}

/// The name of the file a game's stars are kept in, beside its save.
#[must_use]
pub fn record_file_name(game: u8) -> String {
    format!("stars-{}.txt", game::word(game))
}

/// The first line that is not a comment, which says the file's format: only this program's
/// is read. The first format, of stars alone, is read too; a server of before reads neither
/// this one's nor its places, and leaves the file as it is.
const FORMAT: &str = "b3313-stars 2";
const FIRST_FORMAT: &str = "b3313-stars 1";
const STAR_WORD: &str = "star";
const PLACE_WORD: &str = "place";
const COLLECTED: &str = "collected";
const SEEN: &str = "seen";

/// Reads a game's record of stars, or none if there is no such file yet.
///
/// # Errors
/// Fails, with a line for the server's owner, if the file is there and cannot be read or is
/// not a record of stars of this program's: it is then left as it is.
pub fn read_record(path: &Path) -> Result<Option<StarRecord>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    let not_a_record = |line: usize| {
        format!(
            "{} is not a record of stars this program reads (line {line})",
            path.display()
        )
    };
    let mut lines = (1..)
        .zip(text.lines().map(str::trim))
        .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'));
    let has_places = match lines.next() {
        Some((_, FORMAT)) => true,
        Some((_, FIRST_FORMAT)) => false,
        Some((number, _)) => return Err(not_a_record(number)),
        None => return Err(not_a_record(1)),
    };
    let mut record = StarRecord::default();
    for (number, line) in lines {
        if has_places && let Some(place) = parse_place(line) {
            if !record.reached(place) {
                return Err(not_a_record(number));
            }
            continue;
        }
        let star = parse_star(line).ok_or_else(|| not_a_record(number))?;
        let is_new = !record.stars.iter().any(|known| {
            (known.level, known.area, known.parameters) == (star.level, star.area, star.parameters)
        });
        if !is_new || record.stars.len() >= MOST_STARS {
            return Err(not_a_record(number));
        }
        record.stars.push(star);
    }
    Ok(Some(record))
}

/// A line `place <level> <area>`.
fn parse_place(line: &str) -> Option<(i16, u8)> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let [PLACE_WORD, level, area] = words.as_slice() else {
        return None;
    };
    Some((level.parse().ok()?, area.parse().ok()?))
}

/// A line `star <level> <area> <parameters in hex> <x> <y> <z> collected|seen`.
fn parse_star(line: &str) -> Option<KnownStar> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let [STAR_WORD, level, area, parameters, x, y, z, standing] = words.as_slice() else {
        return None;
    };
    let along = |word: &str| word.parse::<f32>().ok().filter(|value| value.is_finite());
    Some(KnownStar {
        level: level.parse().ok()?,
        area: area.parse().ok()?,
        parameters: u32::from_str_radix(parameters, 16).ok()?,
        position: [along(x)?, along(y)?, along(z)?],
        collected: match *standing {
            COLLECTED => true,
            SEEN => false,
            _ => return None,
        },
    })
}

/// Writes a game's record of stars at `path`, whole or not at all, making the folder it is in
/// if that is not there.
///
/// # Errors
/// Fails if the file cannot be written or put in place.
pub fn write_record(path: &Path, game: u8, record: &StarRecord) -> std::io::Result<()> {
    let mut text = format!(
        "# B3313 Extended Multiplayer: the stars the players of {} collected or saw on this\n\
         # server, which a race may be for, and the places a warp took them to, which \"Where\n\
         # am I?\" may go to. The server writes this file; `reset stars` at its console empties\n\
         # it, and `reset` empties it with the shared progress beside it.\n{FORMAT}\n",
        game::describe(game)
    );
    // Writing to a String cannot fail; a float's own text reads back as the same float.
    for star in &record.stars {
        let [x, y, z] = star.position;
        let standing = if star.collected { COLLECTED } else { SEEN };
        let _ = writeln!(
            text,
            "{STAR_WORD} {} {} {:08x} {x} {y} {z} {standing}",
            star.level, star.area, star.parameters
        );
    }
    for (level, area) in &record.places {
        let _ = writeln!(text, "{PLACE_WORD} {level} {area}");
    }
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    crate::saving::replace_file_bytes(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::{MOST_IN_AN_AREA, Pool, StarRecord, read_record, record_file_name, write_record};
    use b3313_protocol::{Position, Sighting, Star};

    fn star(level: i16, area: u8, parameters: u32, x: f32) -> Star {
        Star {
            level,
            area,
            parameters,
            position: Position::new([x, -0.5, 7.25]).unwrap_or_else(|| unreachable!("a place")),
        }
    }

    /// A file of this test run's own, removed when dropped.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let file = format!("b3313-stars-{}-{name}", std::process::id());
            Self(std::env::temp_dir().join(file))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// A star seen adds one not known; collected, it is collected from then on, where it was
    /// first collected; each pool is the stars of its kind; and nothing repeated changes
    /// anything.
    #[test]
    fn the_record_gains_what_is_new_and_each_pool_is_its_own() {
        let mut record = StarRecord::default();
        assert!(record.take(Sighting::Seen, &star(10, 1, 0x7800_012A, 1.0)));
        assert!(!record.take(Sighting::Seen, &star(10, 1, 0x7800_012A, 2.0)));
        assert!(record.take(Sighting::Seen, &star(10, 2, 0x7800_012A, 3.0)));
        assert_eq!(record.pool(Pool::Collected), []);
        assert_eq!(record.pool(Pool::Uncollected).len(), 2);
        let before = record.version();
        let first = star(10, 1, 0x7800_012A, 4.0);
        assert!(record.take(Sighting::Collected, &first));
        assert!(!record.take(Sighting::Collected, &star(10, 1, 0x7800_012A, 6.0)));
        assert!(!record.take(Sighting::Seen, &star(10, 1, 0x7800_012A, 5.0)));
        assert_eq!(record.version(), before + 1);
        let collected = record.pool(Pool::Collected);
        assert_eq!(collected.len(), 1);
        assert!(collected.iter().all(|known| {
            Position::new(known.position) == Some(first.position) && known.place() == "10-1"
        }));
        assert_eq!(record.pool(Pool::Uncollected).len(), 1);
    }

    /// An area holds no more than it may, so a bridge reporting stars that are not there
    /// fills nothing for long.
    #[test]
    fn the_record_holds_no_more_than_an_area_may_have() {
        let mut record = StarRecord::default();
        let count = u32::try_from(MOST_IN_AN_AREA).unwrap_or(u32::MAX);
        for parameters in 0..count + 5 {
            record.take(Sighting::Seen, &star(9, 1, parameters, 0.0));
        }
        assert_eq!(record.pool(Pool::Uncollected).len(), MOST_IN_AN_AREA);
        assert!(
            record.take(Sighting::Collected, &star(9, 2, 1, 0.0)),
            "another area's"
        );
    }

    /// Full, an area takes a new star in place of the one seen longest ago and never
    /// collected, so stars made up keep no real one out for good; a star seen again is kept
    /// the longest, and one collected is never given up.
    #[test]
    fn a_full_record_gives_up_the_star_seen_longest_ago_for_a_new_one() {
        let mut record = StarRecord::default();
        let most = u32::try_from(MOST_IN_AN_AREA).unwrap_or(u32::MAX);
        record.take(Sighting::Collected, &star(9, 1, 0, 0.0));
        for parameters in 1..most {
            record.take(Sighting::Seen, &star(9, 1, parameters, 0.0));
        }
        // The first seen is seen again, as when someone loads the area.
        record.take(Sighting::Seen, &star(9, 1, 1, 0.0));
        let before = record.version();
        assert!(record.take(Sighting::Seen, &star(9, 1, 1000, 0.0)));
        assert!(record.version() > before);
        let known = |parameters| record.known(&star(9, 1, parameters, 0.0)).copied();
        assert!(known(2).is_none(), "seen longest ago");
        assert!(known(1).is_some(), "seen again since");
        assert!(known(0).is_some_and(|star| star.collected));
        assert!(known(1000).is_some());
        assert_eq!(record.pool(Pool::Uncollected).len(), MOST_IN_AN_AREA - 1);

        // An area all collected gives nothing up.
        let mut collected = StarRecord::default();
        for parameters in 0..most {
            collected.take(Sighting::Collected, &star(9, 2, parameters, 0.0));
        }
        assert!(!collected.take(Sighting::Seen, &star(9, 2, 1000, 0.0)));
        assert_eq!(collected.pool(Pool::Collected).len(), MOST_IN_AN_AREA);
    }

    /// The whole record, of more areas than it holds, gives up the oldest seen anywhere.
    #[test]
    fn a_full_record_of_a_game_takes_a_new_area_in_place_of_the_oldest_seen() {
        let mut record = StarRecord::default();
        let areas = super::MOST_STARS / MOST_IN_AN_AREA;
        let most = u32::try_from(MOST_IN_AN_AREA).unwrap_or(u32::MAX);
        for area in 0..u8::try_from(areas).unwrap_or(u8::MAX) {
            for parameters in 0..most {
                record.take(Sighting::Seen, &star(9, area, parameters, 0.0));
            }
        }
        assert_eq!(record.pool(Pool::Uncollected).len(), super::MOST_STARS);
        assert!(record.take(Sighting::Collected, &star(10, 1, 0, 0.0)));
        assert!(record.known(&star(9, 0, 0, 0.0)).is_none());
        assert!(record.clear());
        assert!(record.is_empty() && !record.clear());
    }

    #[test]
    fn a_record_reads_back_as_written_and_a_missing_one_is_none() -> Result<(), String> {
        let scratch = Scratch::new("round-trip");
        assert_eq!(read_record(&scratch.0)?, None);
        let mut record = StarRecord::default();
        record.take(Sighting::Collected, &star(10, 1, 0x7800_012A, -1200.125));
        record.take(Sighting::Seen, &star(-1, 255, u32::MAX, 0.1));
        record.reached((9, 2));
        record.reached((i16::MAX, u8::MAX));
        write_record(&scratch.0, 1, &record).map_err(|error| error.to_string())?;
        let read = read_record(&scratch.0)?.ok_or("not read")?;
        for pool in [Pool::Collected, Pool::Uncollected] {
            assert_eq!(read.pool(pool), record.pool(pool), "{pool:?}");
        }
        assert_eq!(
            read.places().collect::<Vec<_>>(),
            [(9, 2), (i16::MAX, u8::MAX)]
        );
        // A record of the first format, of stars alone, is read as before.
        let first = "b3313-stars 1\nstar 10 1 7800012a 1 2 3 collected\n";
        std::fs::write(&scratch.0, first).map_err(|error| error.to_string())?;
        let read = read_record(&scratch.0)?.ok_or("not read")?;
        assert_eq!(read.pool(Pool::Collected).len(), 1);
        assert_eq!(read.places().count(), 0);
        Ok(())
    }

    /// A place is taken once, past the menus, and only so many; each new one changes the
    /// record's version.
    #[test]
    fn the_record_takes_each_place_reached_once_and_only_past_the_menus() {
        let mut record = StarRecord::default();
        assert!(record.reached((9, 2)));
        assert!(!record.reached((9, 2)), "again");
        assert!(!record.reached((1, 0)), "the title screen");
        assert_eq!(record.version(), 1);
        for level in 2..400 {
            record.reached((level, 1));
        }
        assert_eq!(record.places().count(), super::MOST_PLACES);
        assert!(!record.is_empty());
    }

    #[test]
    fn a_file_that_is_no_record_is_refused_and_left_alone() -> Result<(), String> {
        let scratch = Scratch::new("damaged");
        let good = "star 10 1 7800012a 1 2 3 collected";
        for damaged in [
            String::new(),
            "# only a comment\n".to_owned(),
            format!("b3313-stars 3\n{good}\n"),
            format!("{good}\n"),
            // Places only in the second format, past the menus, each once, whole.
            format!("b3313-stars 1\n{good}\nplace 9 2\n"),
            "b3313-stars 2\nplace 1 0\n".to_owned(),
            "b3313-stars 2\nplace 9 2\nplace 9 2\n".to_owned(),
            "b3313-stars 2\nplace 9\n".to_owned(),
            "b3313-stars 2\nplace 9 256\n".to_owned(),
            format!("b3313-stars 1\n{good} extra\n"),
            format!("b3313-stars 1\n{}\n", good.replace("collected", "taken")),
            format!("b3313-stars 1\n{}\n", good.replace(" 1 2 3", " 1 NaN 3")),
            format!("b3313-stars 1\n{}\n", good.replace("7800012a", "zz")),
            format!("b3313-stars 1\n{good}\n{good}\n"),
        ] {
            std::fs::write(&scratch.0, &damaged).map_err(|error| error.to_string())?;
            let read = read_record(&scratch.0);
            assert!(
                read.as_ref()
                    .is_err_and(|why| why.contains("not a record of stars")),
                "{damaged:?}: {read:?}"
            );
            let left = std::fs::read_to_string(&scratch.0).map_err(|error| error.to_string())?;
            assert_eq!(left, damaged);
        }
        // An empty record is one.
        std::fs::write(&scratch.0, "# a comment\nb3313-stars 1\n").map_err(|e| e.to_string())?;
        assert_eq!(read_record(&scratch.0)?, Some(StarRecord::default()));
        assert_ne!(record_file_name(1), record_file_name(2));
        Ok(())
    }
}
