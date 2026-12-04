//! A race to one star, a game a session plays (`crate::mode`), as the host starts it with
//! `/race`: everyone races to collect the same star, which the server chose among those it
//! knows (`crate::stars`), and the first to collect it wins. Its time is limited; once it is
//! up nobody wins, and where the star was is told.
//!
//! With `many`, as other mods' series of short hunts have it, a star won does not end the
//! race: whoever took it scores, and another star is drawn, never one won already in the race.
//! When the time is up the most stars wins, shared on a tie.
//!
//! The star is never named outright, only hinted at, the same for everyone in the chat: its
//! level as the race begins, its area at a third of the time, and at two thirds and five
//! sixths how many racers are in its area and how near the nearest is. A star of a series is
//! hinted at on a clock of its own from when it was drawn, as it may take minutes or the whole
//! race: its level at once, its area after `SERIES_AREA_AFTER`, and how near the racers are
//! every `SERIES_NEAR_EVERY` after that. The minimap shows nothing of it: a mark there would be
//! the star's place outright, which the hints are not.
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

use crate::mode::{
    Collected, Game, Going, Judged, Present, Said, choose, clock, listed, packed, seconds_up,
};
use crate::stars::{KnownStar, Pool};
use b3313_protocol::secure::Token;
use b3313_protocol::{MAX_PHASE_SECONDS, Mode, PlayerId, Race as Told, Rule, Rules, Whereabouts};
use std::time::{Duration, Instant};

/// How long a race lasts unless the host says, and the least and most a host may give: B3313's
/// levels are large and its ways to them hidden, so a star across the castle takes minutes.
pub const DEFAULT_LENGTH: Duration = Duration::from_mins(10);
const LENGTHS: (Duration, Duration) = (Duration::from_mins(2), Duration::from_mins(30));
/// The word after `/race` that asks for a star nobody has collected.
const NEW_WORD: &str = "new";
/// The word after `/race` that asks for a series of stars.
const MANY_WORD: &str = "many";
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
/// When a star of a series has its area hinted, after it was drawn, and how often after that
/// how near the racers are: a star in B3313 takes minutes to find, and a hint more often than
/// this would find it for them.
const SERIES_AREA_AFTER: Duration = Duration::from_mins(2);
const SERIES_NEAR_EVERY: Duration = Duration::from_mins(2);
/// The most tokens kept of those told of the race: each joining adds one.
const TOKENS_KEPT: usize = 64;

/// Whether a Mario at `at` is within reach of a star at `star`, by `STAR_REACH` and
/// `STAR_HEIGHT`, the two being in the same area. A place that is not a number is in reach of
/// nothing.
pub(crate) fn is_within_reach(star: [f32; 3], at: &Whereabouts) -> bool {
    let [x, y, z] = star;
    let [at_x, at_y, at_z] = at.position;
    (at_x - x).hypot(at_z - z) <= STAR_REACH && (at_y - y).abs() <= STAR_HEIGHT
}

/// A `/race`: how long it lasts, which stars it may be for, and whether a star won draws
/// another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub length: Duration,
    pub pool: Pool,
    pub series: bool,
}

impl Start {
    /// Reads what follows `/race`: a length in minutes, as `10m`, `new` for a star nobody
    /// has collected, and `many` for a series of them, in any order.
    ///
    /// # Errors
    /// Fails, with a line for whoever typed it, on a length out of its range or given twice,
    /// or on any other word.
    pub fn parse(words: &str) -> Result<Self, String> {
        let mut length = None;
        let mut pool = Pool::Collected;
        let mut series = false;
        for word in words.split_whitespace() {
            let lower = word.to_ascii_lowercase();
            if lower == NEW_WORD {
                pool = Pool::Uncollected;
                continue;
            }
            if lower == MANY_WORD {
                series = true;
                continue;
            }
            let digits = lower
                .strip_suffix('m')
                .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
            let Some(digits) = digits else {
                return Err(format!(
                    "/race takes a length, as 10m, new for a star nobody has collected, and \
                     many for one star after another: not {word}."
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
        Ok(Self {
            length,
            pool,
            series,
        })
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
    /// The star raced to now.
    star: KnownStar,
    began: Instant,
    length: Duration,
    /// When the star raced to now was drawn.
    drawn_at: Instant,
    /// The hints given of it so far, in order, for whoever joins.
    hints: Vec<String>,
    /// How many hints of it after the first were given.
    hints_given: u32,
    /// The tokens of those told of the race: whoever is listed with another joined since.
    told: Vec<Token>,
    /// For a series: the stars it may yet be for, and how many each racer took, by name, in
    /// the order they first scored.
    series: Option<Series>,
}

/// What a race of many stars keeps.
#[derive(Debug)]
struct Series {
    /// The stars not raced to yet.
    left: Vec<KnownStar>,
    /// How many stars each racer took, by the name the chat said.
    wins: Vec<(String, u32)>,
    /// A random number for the next draw, moved on by each.
    random: u64,
    /// The areas the racers stood in at the last tick, which the next star is drawn outside
    /// of where it can be.
    held: Vec<(i16, u8)>,
}

/// Whether `star` is in the area `whereabouts` is in.
fn is_in_area_of(star: &KnownStar, present: &Present) -> bool {
    let at = present.whereabouts.as_ref();
    at.is_some_and(|at| (at.level, at.area) == (star.level, star.area))
}

/// The level and area of each player on `roll` with a Mario in one.
fn places_held(roll: &[Present]) -> Vec<(i16, u8)> {
    let places = roll.iter().filter_map(|present| present.whereabouts);
    places.map(|at| (at.level, at.area)).collect()
}

/// A star of `pool` chosen by `random`: one in none of the areas `held`, if there is one, so
/// that nobody begins beside it.
fn draw(pool: &[KnownStar], held: &[(i16, u8)], random: u64) -> Option<KnownStar> {
    let far: Vec<&KnownStar> = (pool.iter())
        .filter(|star| !held.contains(&(star.level, star.area)))
        .collect();
    let choices: Vec<&KnownStar> = if far.is_empty() {
        pool.iter().collect()
    } else {
        far
    };
    let index = choose(random, choices.len(), 1).into_iter().next()?;
    choices.get(index).copied().copied()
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
        let held = places_held(roll);
        let star = draw(pool, &held, random).ok_or_else(|| match start.pool {
            Pool::Collected => NO_STAR_COLLECTED.to_owned(),
            Pool::Uncollected => NO_STAR_UNCOLLECTED.to_owned(),
        })?;
        let minutes = start.length.as_secs() / 60;
        let series = start.series.then(|| Series {
            left: pool
                .iter()
                .filter(|other| *other != &star)
                .copied()
                .collect(),
            wins: Vec::new(),
            random,
            held,
        });
        said.all(if series.is_some() {
            format!(
                "Race! Collect the most stars in {minutes} min, one after another; warps are off."
            )
        } else {
            format!("Race! The first to collect one star wins. {minutes} min; warps are off.")
        });
        let first = Self::level_hint(&star);
        said.all(first.clone());
        Ok(Self {
            star,
            began: now,
            length: start.length,
            drawn_at: now,
            hints: vec![first],
            hints_given: 0,
            told: roll.iter().map(|present| present.token).collect(),
            series,
        })
    }

    fn ends_at(&self) -> Instant {
        self.began + self.length
    }

    /// The first hint of a star, said as it is drawn.
    fn level_hint(star: &KnownStar) -> String {
        format!("Hint: the star waits somewhere in level {}.", star.level)
    }

    /// Where the star was, as the race's end tells it.
    fn reveal(&self) -> String {
        let [x, y, z] = self.star.position;
        format!(
            "The star was in {}, at {x:.0}, {y:.0}, {z:.0}.",
            self.star.place()
        )
    }

    /// When the hint after the first numbered `given` of the star raced to now is due: by
    /// shares of the race's time for one star, by its own clock for a series.
    fn hint_due(&self, given: u32) -> Option<Instant> {
        if self.series.is_some() {
            let after = SERIES_AREA_AFTER + SERIES_NEAR_EVERY * given;
            return Some(self.drawn_at + after);
        }
        let sixths = *HINTS_AT.get(usize::try_from(given).ok()?)?;
        Some(self.began + self.length * sixths / 6)
    }

    /// The hint after the first numbered `given`, as things stand on `roll`: the area, then
    /// how near the racers are.
    fn hint(&self, given: u32, roll: &[Present]) -> String {
        if given == 0 {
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
                if self.series.is_some() {
                    format!("A race is on: collect the most stars, one after another, {left} left.")
                } else {
                    format!("A race is on: the first to collect one star wins, {left} left.")
                },
            );
            for hint in &self.hints {
                said.one(present.player, hint.clone());
            }
        }
    }

    /// Says how a series stood: how many stars each racer took, most first, and who won.
    fn standings(&self, said: &mut Said) {
        let Some(series) = &self.series else {
            return;
        };
        let mut wins = series.wins.clone();
        wins.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
        let Some(&(_, most)) = wins.first() else {
            said.all("Nobody collected a star.");
            return;
        };
        let scores: Vec<String> = (wins.iter())
            .map(|(name, count)| format!("{name} {count}"))
            .collect();
        said.everyone.extend(packed("Stars:", &scores));
        let winners: Vec<String> = (wins.iter())
            .filter(|&&(_, count)| count == most)
            .map(|(name, _)| name.clone())
            .collect();
        let stars = if most == 1 { "star" } else { "stars" };
        said.all(match winners.as_slice() {
            [one] => format!("{one} wins the race with {most} {stars}!"),
            many => format!("{} share the win with {most} {stars} each!", listed(many)),
        });
    }

    /// A star of a series was won by `name`: they score, and the next is drawn, or the race
    /// ends if none is left.
    fn next_of_series(&mut self, name: &str, now: Instant, said: &mut Said) -> Judged {
        let revealed = self.reveal();
        let Some(series) = &mut self.series else {
            return Judged::Won;
        };
        let count = if let Some((_, count)) = series.wins.iter_mut().find(|(by, _)| by == name) {
            *count += 1;
            *count
        } else {
            series.wins.push((name.to_owned(), 1));
            1
        };
        let took = clock(now.saturating_duration_since(self.drawn_at));
        let stars = if count == 1 { "star" } else { "stars" };
        said.all(format!(
            "{name} collected the star in {took}: {count} {stars} so far!"
        ));
        said.all(revealed);
        series.random = series.random.wrapping_add(1);
        let next = draw(&series.left, &series.held, series.random);
        let Some(next) = next else {
            said.all("Every star known has been raced to: the race is over.");
            self.standings(said);
            return Judged::Won;
        };
        series.left.retain(|star| *star != next);
        self.star = next;
        self.drawn_at = now;
        self.hints_given = 0;
        let first = Self::level_hint(&next);
        said.all(format!("Next star! {first}"));
        self.hints = vec![first];
        Judged::Counted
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
        if let Some(series) = &mut self.series {
            series.held = places_held(roll);
        }
        while let Some(due) = self.hint_due(self.hints_given) {
            if now < due || due >= self.ends_at() {
                break;
            }
            let hint = self.hint(self.hints_given, roll);
            self.hints_given += 1;
            said.all(hint.clone());
            self.hints.push(hint);
        }
        if now < self.ends_at() {
            return Going::On;
        }
        if self.series.is_some() {
            said.all("Time is up!");
            said.all(self.reveal());
            self.standings(said);
        } else {
            said.all("Time is up: nobody collected the star.");
            said.all(self.reveal());
        }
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

    // Nothing is kept of a player who leaves: whoever comes back races on, and a series keeps
    // their stars by their name.
    fn lost(&mut self, _player: PlayerId) {}

    fn stop(&mut self, by: &str, _now: Instant, said: &mut Said) {
        said.all(format!("{by} ended the race."));
        said.all(self.reveal());
        self.standings(said);
    }

    fn told(&self, now: Instant) -> Mode {
        let left = seconds_up(self.ends_at().saturating_duration_since(now));
        let seconds = u16::try_from(left).unwrap_or(MAX_PHASE_SECONDS);
        Mode::Race(Told {
            seconds_left: seconds.min(MAX_PHASE_SECONDS),
        })
    }

    // Who races, and the star, are never sent: the time left goes with each sending.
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
        let is_there = (at.level, at.area) == (self.star.level, self.star.area)
            && is_within_reach(self.star.position, at);
        if !is_there {
            return Judged::Refused;
        }
        if self.series.is_some() {
            return self.next_of_series(&collected.name, now, said);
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
