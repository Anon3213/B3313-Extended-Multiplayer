//! A race to one star, a game a session plays (`crate::mode`), as the host starts it with
//! `/race`: everyone races to collect the same star, which the server chose among those it
//! knows (`crate::stars`), and the first to collect it wins. Its time is limited; once it is
//! up nobody wins, and where the star was is told.
//!
//! The star is never named outright, only hinted at, the same for everyone in the chat: its
//! level as the race begins, its area at a third of the time, and at two thirds and five
//! sixths how many racers are in its area and how near the nearest is. The minimap shows
//! nothing of it: a mark there would be the star's place outright, which the hints are not.
//!
//! A win is the server's to judge, not a bridge's to claim: a player's bridge reports that
//! their Mario took a star, by its level, area and parameters (`bridge/src/stars.rs`), and it
//! counts only if the server's own latest state of that player, which came within the last
//! second, has them in the star's area and within reach of where the star was. A changed
//! bridge can still claim the star from beside it without taking it: it must first find it,
//! with the hints everyone has, and reach it, which with warps it ignores costs it nothing
//! once it reads the star objects of the area it is in.
//!
//! While it runs warps are held off for everyone, as `/warp` or `/goto` would decide it.

use crate::mode::{Collected, Game, Going, Judged, Present, Said, clock, seconds_up};
use crate::stars::{KnownStar, Pool};
use b3313_protocol::secure::Token;
use b3313_protocol::{MAX_PHASE_SECONDS, Mode, PlayerId, Race as Told, Rule, Rules};
use std::time::{Duration, Instant};

/// How long a race lasts unless the host says, and the least and most a host may give: B3313's
/// levels are large and its ways to them hidden, so a star across the castle takes minutes.
pub const DEFAULT_LENGTH: Duration = Duration::from_mins(10);
const LENGTHS: (Duration, Duration) = (Duration::from_mins(2), Duration::from_mins(30));
/// The word after `/race` that asks for a star nobody has collected.
const NEW_WORD: &str = "new";
/// How near the race's star the server must have a player, side to side and up or down, for
/// their word that they took it to count. Mario takes a star whose hitbox he touches, some 120
/// units side to side and 200 up or down from it; the state the server holds is up to a send
/// slot older than the word, and a Mario falling after a grab in the air drops some 200 units
/// in that time. So these are generous for one who took it, and far less than the size of
/// an area for one who did not.
pub const STAR_REACH: f32 = 300.0;
pub const STAR_HEIGHT: f32 = 600.0;
/// When the hints after the first are given, in sixths of the race's time: the area at a
/// third; how near the racers are at two thirds and at five sixths.
const HINTS_AT: [u32; 3] = [2, 4, 5];
/// The most tokens kept of those told of the race: each joining adds one.
const TOKENS_KEPT: usize = 64;

/// A `/race`: how long it lasts, and which stars it may be for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub length: Duration,
    pub pool: Pool,
}

impl Start {
    /// Reads what follows `/race`: a length in minutes, as `10m`, and `new` for a star nobody
    /// has collected, in either order.
    ///
    /// # Errors
    /// Fails, with a line for whoever typed it, on a length out of its range or given twice,
    /// or on any other word.
    pub fn parse(words: &str) -> Result<Self, String> {
        let mut length = None;
        let mut pool = Pool::Collected;
        for word in words.split_whitespace() {
            let lower = word.to_ascii_lowercase();
            if lower == NEW_WORD {
                pool = Pool::Uncollected;
                continue;
            }
            let digits = lower
                .strip_suffix('m')
                .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
            let Some(digits) = digits else {
                return Err(format!(
                    "/race takes a length, as 10m, and new for a star nobody has collected: \
                     not {word}."
                ));
            };
            let minutes = digits.parse::<u64>().unwrap_or(u64::MAX);
            if length
                .replace(Duration::from_secs(minutes.saturating_mul(60)))
                .is_some()
            {
                return Err("/race takes one length.".to_owned());
            }
        }
        let length = length.unwrap_or(DEFAULT_LENGTH);
        if !(LENGTHS.0..=LENGTHS.1).contains(&length) {
            return Err(format!(
                "A race is {} to {} minutes long, as 10m.",
                LENGTHS.0.as_secs() / 60,
                LENGTHS.1.as_secs() / 60
            ));
        }
        Ok(Self { length, pool })
    }
}

/// What a `/race` is told when the server knows no star it may be for.
pub const NO_STAR_COLLECTED: &str =
    "No star collected here is known yet: play and collect some, then /race again.";
pub const NO_STAR_UNCOLLECTED: &str =
    "No star seen here and never collected is known: explore areas with stars first.";

/// A race under way.
#[derive(Debug)]
pub(crate) struct Race {
    star: KnownStar,
    began: Instant,
    length: Duration,
    /// The hints given so far, in order, for whoever joins.
    hints: Vec<String>,
    /// The next of `HINTS_AT`.
    next_hint: usize,
    /// The tokens of those told of the race: whoever is listed with another joined since.
    told: Vec<Token>,
}

/// Whether `star` is in the area `whereabouts` is in.
fn is_in_area_of(star: &KnownStar, present: &Present) -> bool {
    let at = present.whereabouts.as_ref();
    at.is_some_and(|at| (at.level, at.area) == (star.level, star.area))
}

/// A distance as the chat says it: about so many hundred units, a hundred at the least.
fn about(distance: f32) -> String {
    let hundreds = (distance / 100.0).round().max(1.0);
    format!("{:.0}", hundreds * 100.0)
}

impl Race {
    /// A race begun at `now` as `start` asks, by the players on `roll`, for a star of `pool`
    /// chosen by `random`: one in an area nobody stands in, if there is one, so that nobody
    /// begins beside it. What everyone is told goes into `said`.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, while nobody is listed, or if the server knows
    /// no star of the pool asked for.
    pub(crate) fn new(
        start: &Start,
        pool: &[KnownStar],
        roll: &[Present],
        (random, now): (u64, Instant),
        said: &mut Said,
    ) -> Result<Self, String> {
        if roll.is_empty() {
            return Err("Nobody is in the session to race.".to_owned());
        }
        let far: Vec<&KnownStar> = (pool.iter())
            .filter(|star| !roll.iter().any(|present| is_in_area_of(star, present)))
            .collect();
        let choices: Vec<&KnownStar> = if far.is_empty() {
            pool.iter().collect()
        } else {
            far
        };
        let count = u64::try_from(choices.len()).unwrap_or(u64::MAX).max(1);
        let index = usize::try_from(random % count).unwrap_or(0);
        let chosen = choices.get(index).or(choices.first()).copied();
        let star = *chosen.ok_or_else(|| match start.pool {
            Pool::Collected => NO_STAR_COLLECTED.to_owned(),
            Pool::Uncollected => NO_STAR_UNCOLLECTED.to_owned(),
        })?;
        let first = format!("Hint: the star waits somewhere in level {}.", star.level);
        said.all(format!(
            "Race! The first to collect one star wins. {} min; warps are off.",
            start.length.as_secs() / 60
        ));
        said.all(first.clone());
        Ok(Self {
            star,
            began: now,
            length: start.length,
            hints: vec![first],
            next_hint: 0,
            told: roll.iter().map(|present| present.token).collect(),
        })
    }

    fn ends_at(&self) -> Instant {
        self.began + self.length
    }

    /// Where the star was, as the race's end tells it.
    fn reveal(&self) -> String {
        let [x, y, z] = self.star.position;
        format!(
            "The star was in {}, at {x:.0}, {y:.0}, {z:.0}.",
            self.star.place()
        )
    }

    /// The hint numbered `index` of `HINTS_AT`, as things stand on `roll`.
    fn hint(&self, index: usize, roll: &[Present]) -> String {
        if index == 0 {
            return format!(
                "Hint: it is in area {} of that level ({}).",
                self.star.area,
                self.star.place()
            );
        }
        let [x, y, z] = self.star.position;
        let near: Vec<f32> = (roll.iter())
            .filter(|present| is_in_area_of(&self.star, present))
            .filter_map(|present| present.whereabouts)
            .map(|at| {
                let [to_x, to_y, to_z] = at.position;
                (to_x - x).hypot(to_y - y).hypot(to_z - z)
            })
            .filter(|distance| distance.is_finite())
            .collect();
        let nearest = near.iter().copied().reduce(f32::min);
        match (near.len(), nearest) {
            (0, _) | (_, None) => "Hint: nobody is in its area yet.".to_owned(),
            (count, Some(nearest)) => format!(
                "Hint: {} in its area; the nearest is about {} units from it.",
                match count {
                    1 => "1 racer is".to_owned(),
                    count => format!("{count} racers are"),
                },
                about(nearest)
            ),
        }
    }

    /// Tells whoever is listed and was not told of the race that it is on, how long is left,
    /// and every hint so far: they race too.
    fn tell_joiners(&mut self, roll: &[Present], now: Instant, said: &mut Said) {
        for present in roll {
            if self.told.contains(&present.token) {
                continue;
            }
            if self.told.len() >= TOKENS_KEPT {
                self.told.remove(0);
            }
            self.told.push(present.token);
            let left = clock(self.ends_at().saturating_duration_since(now));
            said.one(
                present.player,
                format!("A race is on: the first to collect one star wins, {left} left."),
            );
            for hint in &self.hints {
                said.one(present.player, hint.clone());
            }
        }
    }
}

impl Game for Race {
    fn tick(
        &mut self,
        roll: &[Present],
        _may_come_back: &dyn Fn(Token) -> bool,
        now: Instant,
        said: &mut Said,
    ) -> Going {
        self.tell_joiners(roll, now, said);
        while let Some(&sixths) = HINTS_AT.get(self.next_hint) {
            if now < self.began + self.length * sixths / 6 {
                break;
            }
            let hint = self.hint(self.next_hint, roll);
            self.next_hint += 1;
            said.all(hint.clone());
            self.hints.push(hint);
        }
        if now < self.ends_at() {
            return Going::On;
        }
        said.all("Time is up: nobody collected the star.");
        said.all(self.reveal());
        Going::Over
    }

    fn came_back(&mut self, _player: PlayerId, shown: Token, given: Token) {
        if self.told.contains(&shown) && !self.told.contains(&given) {
            if self.told.len() >= TOKENS_KEPT {
                self.told.remove(0);
            }
            self.told.push(given);
        }
    }

    // Nothing is kept of a player who leaves: whoever comes back races on.
    fn lost(&mut self, _player: PlayerId) {}

    fn stop(&mut self, by: &str, _now: Instant, said: &mut Said) {
        said.all(format!("{by} ended the race."));
        said.all(self.reveal());
    }

    fn told(&self, now: Instant) -> Mode {
        let left = seconds_up(self.ends_at().saturating_duration_since(now));
        let seconds = u16::try_from(left).unwrap_or(MAX_PHASE_SECONDS);
        Mode::Race(Told {
            seconds_left: seconds.min(MAX_PHASE_SECONDS),
        })
    }

    // Who races, and the star, never change: the time left goes with each sending.
    fn version(&self) -> u64 {
        0
    }

    fn holds_off(&self) -> Rules {
        Rules::ALLOWED.with(Rule::Warps, false)
    }

    fn star_collected(
        &mut self,
        collected: &Collected<'_>,
        now: Instant,
        said: &mut Said,
    ) -> Judged {
        if !self.star.is(collected.star) {
            return Judged::Nothing;
        }
        let at = &collected.at;
        let [x, y, z] = self.star.position;
        let [at_x, at_y, at_z] = at.position;
        let is_there = (at.level, at.area) == (self.star.level, self.star.area)
            && (at_x - x).hypot(at_z - z) <= STAR_REACH
            && (at_y - y).abs() <= STAR_HEIGHT;
        if !is_there {
            return Judged::Refused;
        }
        let took = clock(now.saturating_duration_since(self.began));
        said.all(format!(
            "{} collected the star in {took} and wins the race!",
            collected.name
        ));
        said.all(self.reveal());
        Judged::Won
    }
}

#[cfg(test)]
mod tests;
