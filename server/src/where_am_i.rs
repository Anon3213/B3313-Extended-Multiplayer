//! "Where am I?", a game a session plays (`crate::mode`), as the host starts it with
//! `/whereami`: in each round everyone is shown a place, taken back to where the game began,
//! and then finds their own way to the place they were shown.
//!
//! A round has four phases. While everyone looks, each player's own bridge takes them to the
//! round's place, as a `/warp` to its level and area would; then each is taken back to the
//! game's start; then they seek, warps held off, and the first three whose own state the server
//! has in the place's level and area score 3, 2 and 1. Someone must have been seen back at the
//! start since looking for an arrival to count, so a player who was not taken back, as one
//! paused then or who stopped the trip, scores nothing for standing still or for stepping out
//! of the place and in again. The trip back stays asked through the seeking, for a game that
//! could not take it at once. A round ends when everyone in a level has arrived or its time is
//! up, with a hint at half time, and the game rests a few seconds before the next.
//!
//! The places are those a warp of a player's bridge has taken them to (`Arrivals`, kept with
//! the stars in `crate::stars::StarRecord`, so from session to session): a warp can take
//! everyone there, which a place a player walked into need not allow, as an area entered only
//! by a painting whose warp node has no object there. A round's place is never the start, nor
//! an area anyone is in as it begins. The server names only a level and an area; the bridge
//! picks the warp node and refuses a place it knows stops its game (`bridge/src/travel.rs`,
//! `check_place`), which the server cannot tell: such a player is told the place's level only,
//! as the half-time hint tells it, and seeks from where they are.
//!
//! What a changed bridge could do. Nothing is hidden: the place is named to every bridge for the
//! trip there. A bridge changed to warp during the seeking, or to stay at the place instead of
//! going back, would arrive first; the server counts no arrival from one never seen back at
//! the start, but cannot tell a warp from a walk. One changed to say a warp took it where it
//! walked adds a place that may have no way in for a warp, where a round shows nobody the place.

use crate::mode::{
    Entrants, Game, Going, Present, Said, choose, clock, listed, packed, seconds_up,
};
use b3313_protocol::secure::Token;
use b3313_protocol::{
    MAX_PHASE_SECONDS, Mode, PlayerId, RoundPhase, Rule, Rules, WhereAmI as Told, Whereabouts,
};
use std::time::{Duration, Instant};

/// How many rounds unless the host says, and the most a host may ask.
const DEFAULT_ROUNDS: u8 = 3;
const MOST_ROUNDS: u8 = 10;
/// How long everyone looks at the place unless the host says, and the least and most.
const DEFAULT_LOOK: Duration = Duration::from_secs(15);
const LOOK_TIMES: (Duration, Duration) = (Duration::from_secs(5), Duration::from_secs(60));
/// How long a round's seeking lasts unless the host says, and the least and most.
const DEFAULT_SEEK: Duration = Duration::from_mins(4);
const SEEK_TIMES: (Duration, Duration) = (Duration::from_mins(1), Duration::from_mins(15));
/// How long the trip back to the start is given before the seeking begins: a warp takes a
/// second or two, and one from a menu a few more.
const BACK_TIME: Duration = Duration::from_secs(5);
/// How long the game rests between rounds.
const REST_TIME: Duration = Duration::from_secs(5);
/// The points of the first, second and third to arrive.
const POINTS: [u32; 3] = [3, 2, 1];

/// A `/whereami`: how many rounds, how long everyone looks, and how long each round's seeking
/// lasts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub rounds: u8,
    pub look: Duration,
    pub seek: Duration,
}

impl Start {
    /// Reads what follows `/whereami`: a number of rounds as `5 rounds`, the time to look in
    /// seconds as `20s`, and the time to seek in minutes as `3m`, in any order.
    ///
    /// # Errors
    /// Fails, with a line for whoever typed it, on a setting out of its range, given twice, or
    /// anything else.
    pub fn parse(words: &str) -> Result<Self, String> {
        let (mut rounds, mut look, mut seek) = (None, None, None);
        let mut words = words.split_whitespace().peekable();
        while let Some(word) = words.next() {
            let lower = word.to_ascii_lowercase();
            let unit = |unit: char| lower.strip_suffix(unit).and_then(number_of);
            let (slot, what, value) = if let Some(number) = number_of(&lower) {
                let next = words.next().map(str::to_ascii_lowercase);
                if !matches!(next.as_deref(), Some("round" | "rounds")) {
                    return Err(USAGE.to_owned());
                }
                (&mut rounds, "number of rounds", number)
            } else if let Some(seconds) = unit('s') {
                (&mut look, "time to look", seconds)
            } else if let Some(minutes) = unit('m') {
                (&mut seek, "time to seek", minutes.saturating_mul(60))
            } else {
                return Err(USAGE.to_owned());
            };
            if slot.replace(value).is_some() {
                return Err(format!("/whereami takes one {what}."));
            }
        }
        let rounds = rounds.map_or(Some(DEFAULT_ROUNDS), |rounds| {
            u8::try_from(rounds)
                .ok()
                .filter(|r| (1..=MOST_ROUNDS).contains(r))
        });
        let rounds = rounds.ok_or_else(|| format!("A game has 1 to {MOST_ROUNDS} rounds."))?;
        let look = look.map_or(DEFAULT_LOOK, Duration::from_secs);
        if !(LOOK_TIMES.0..=LOOK_TIMES.1).contains(&look) {
            return Err(format!(
                "The time to look is {} to {} seconds, as 15s.",
                LOOK_TIMES.0.as_secs(),
                LOOK_TIMES.1.as_secs()
            ));
        }
        let seek = seek.map_or(DEFAULT_SEEK, Duration::from_secs);
        if !(SEEK_TIMES.0..=SEEK_TIMES.1).contains(&seek) {
            return Err(format!(
                "The time to seek is {} to {} minutes, as 4m.",
                SEEK_TIMES.0.as_secs() / 60,
                SEEK_TIMES.1.as_secs() / 60
            ));
        }
        Ok(Self { rounds, look, seek })
    }
}

const USAGE: &str = "Usage: /whereami [3 rounds] [15s] [4m].";

/// The number `word` is, if it is digits alone; one too large to hold is the most there is.
fn number_of(word: &str) -> Option<u64> {
    let is_number = !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_digit());
    is_number.then(|| word.parse().unwrap_or(u64::MAX))
}

/// How long a bridge's word that a warp took its player somewhere waits for the server to have
/// the player's own state there: it is sent as the game arrives, and the state from there may
/// come a send or two after it.
const ARRIVAL_CONFIRMED_WITHIN: Duration = Duration::from_secs(3);

/// The places players' bridges said a warp took them to (`Packet::Reached`), each waiting for
/// the server's own state of that player to have them there: only then is it a place a round
/// may go to (`crate::stars::StarRecord::reached`).
#[derive(Debug, Default)]
pub(crate) struct Arrivals {
    waiting: Vec<(PlayerId, (i16, u8), Instant)>,
}

impl Arrivals {
    /// `player`'s bridge says a warp took them to `place` at `now`; a word before it of
    /// theirs is passed over, so a bridge waits on one place at a time.
    pub(crate) fn claim(&mut self, player: PlayerId, place: (i16, u8), now: Instant) {
        self.waiting.retain(|&(waiting, ..)| waiting != player);
        if place.0 > 1 {
            let until = now + ARRIVAL_CONFIRMED_WITHIN;
            self.waiting.push((player, place, until));
        }
    }

    /// The places waited on that the server has the player in now, by `place_of`, each taken
    /// from those waiting; those waited on too long are given up.
    pub(crate) fn confirmed(
        &mut self,
        place_of: impl Fn(PlayerId) -> Option<(i16, u8)>,
        now: Instant,
    ) -> Vec<(i16, u8)> {
        let mut confirmed = Vec::new();
        self.waiting.retain(|&(player, place, until)| {
            if place_of(player) == Some(place) {
                confirmed.push(place);
                return false;
            }
            now < until
        });
        confirmed
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }
}

/// What the game keeps of each entrant.
#[derive(Debug, Default)]
struct Standing {
    points: u32,
    /// Whether they have been seen back at the game's start since looking at the round's place.
    /// Only that counts as having left it: a player who stepped out of the place and in again,
    /// as one paused while the others were taken back, has found nothing.
    been_back: bool,
    /// Whether they arrived at the round's place this round.
    arrived: bool,
}

/// Where a game of "Where am I?" stands.
#[derive(Debug)]
pub(crate) struct WhereAmI {
    entrants: Entrants<Standing>,
    start: Start,
    /// Where the game began, which everyone is taken back to.
    home: (i16, u8),
    /// The places a round may be at, and those rounds were at.
    places: Vec<(i16, u8)>,
    used: Vec<(i16, u8)>,
    random: u64,
    round: u8,
    phase: RoundPhase,
    /// The round's place.
    target: (i16, u8),
    trip: u8,
    phase_ends: Instant,
    seek_began: Instant,
    hinted: bool,
    /// How many arrived this round.
    arrived: usize,
    version: u64,
}

fn place_of(roll: &[Present], player: Option<PlayerId>) -> Option<Whereabouts> {
    let present = roll.iter().find(|present| Some(present.player) == player)?;
    present.whereabouts
}

impl WhereAmI {
    /// A game begun at `now` as `start` asks, by the players on `roll`, from `home`, with its
    /// rounds at places drawn by `random` from `places`. What everyone is told goes into
    /// `said`.
    ///
    /// # Errors
    /// Fails, with a line for whoever asked, if no player has a Mario in a level, or if no
    /// place is known that nobody stands in.
    pub(crate) fn new(
        start: &Start,
        roll: &[Present],
        (home, places): ((i16, u8), Vec<(i16, u8)>),
        (random, now): (u64, Instant),
        said: &mut Said,
    ) -> Result<Self, String> {
        if roll.iter().all(|present| present.whereabouts.is_none()) {
            return Err("\"Where am I?\" needs a player in a level.".to_owned());
        }
        let mut entrants = Entrants::default();
        for present in roll {
            entrants.enter(present, Standing::default());
        }
        let places: Vec<(i16, u8)> = places.into_iter().filter(|&place| place != home).collect();
        let mut game = Self {
            entrants,
            start: start.clone(),
            home,
            places,
            used: Vec::new(),
            random,
            round: 0,
            phase: RoundPhase::Rest,
            target: home,
            trip: u8::try_from(random % 256).unwrap_or(0),
            phase_ends: now,
            seek_began: now,
            hinted: false,
            arrived: 0,
            version: 0,
        };
        if !game.next_round(roll, now, said) {
            return Err(
                "No place is known that a warp has reached and nobody stands in: /warp to a \
                 few places first."
                    .to_owned(),
            );
        }
        said.everyone.insert(
            0,
            format!(
                "Where am I? {} rounds: look at a place, go back, then find your way there. \
                 Warps are off.",
                start.rounds
            ),
        );
        Ok(game)
    }

    /// Begins the next round, at a place drawn among those nobody on `roll` stands in, those
    /// not yet used first: whether there was one.
    fn next_round(&mut self, roll: &[Present], now: Instant, said: &mut Said) -> bool {
        let taken: Vec<(i16, u8)> = (roll.iter())
            .filter_map(|present| present.whereabouts)
            .map(|at| (at.level, at.area))
            .collect();
        let free: Vec<(i16, u8)> = (self.places.iter().copied())
            .filter(|place| !taken.contains(place))
            .collect();
        let fresh: Vec<(i16, u8)> = (free.iter().copied())
            .filter(|place| !self.used.contains(place))
            .collect();
        let pool = if fresh.is_empty() { free } else { fresh };
        self.random = self.random.wrapping_add(1);
        let Some(&target) = choose(self.random, pool.len(), 1)
            .first()
            .and_then(|&index| pool.get(index))
        else {
            return false;
        };
        self.round += 1;
        self.target = target;
        self.used.push(target);
        self.arrived = 0;
        self.hinted = false;
        for entrant in self.entrants.iter_mut() {
            entrant.part.been_back = false;
            entrant.part.arrived = false;
        }
        self.enter(RoundPhase::Look, now);
        said.all(format!(
            "Round {} of {}: look around! You go back in {} s.",
            self.round,
            self.start.rounds,
            self.start.look.as_secs()
        ));
        true
    }

    /// Enters `phase` at `now`, a new trip with it where everyone is taken somewhere.
    fn enter(&mut self, phase: RoundPhase, now: Instant) {
        self.phase = phase;
        self.phase_ends = now
            + match phase {
                RoundPhase::Look => self.start.look,
                RoundPhase::Back => BACK_TIME,
                RoundPhase::Seek => self.start.seek,
                RoundPhase::Rest => REST_TIME,
            };
        if matches!(phase, RoundPhase::Look | RoundPhase::Back) {
            self.trip = self.trip.wrapping_add(1);
        }
        self.version += 1;
    }

    /// Follows the players on `roll`: their names, who is gone for good, and who joined.
    fn follow_roll(
        &mut self,
        roll: &[Present],
        may_come_back: &dyn Fn(Token) -> bool,
        said: &mut Said,
    ) {
        self.entrants.follow(roll);
        for gone in self.entrants.drop_gone(may_come_back) {
            said.all(format!("{} is out of the game: they left.", gone.name));
        }
        for present in self.entrants.newcomers(roll) {
            self.entrants.enter(present, Standing::default());
            said.all(format!("{} joins \"Where am I?\".", present.name));
        }
    }

    /// Scores whoever arrived at the round's place having been back at the start since looking.
    fn note_arrivals(&mut self, roll: &[Present], now: Instant, said: &mut Said) {
        let (target, home) = (self.target, self.home);
        let took = clock(now.saturating_duration_since(self.seek_began));
        for entrant in self.entrants.iter_mut() {
            let Some(at) = place_of(roll, entrant.player) else {
                continue;
            };
            let place = (at.level, at.area);
            if place == home {
                entrant.part.been_back = true;
            }
            if place != target
                || self.phase != RoundPhase::Seek
                || !entrant.part.been_back
                || entrant.part.arrived
            {
                continue;
            }
            entrant.part.arrived = true;
            let points = POINTS.get(self.arrived).copied().unwrap_or(0);
            self.arrived += 1;
            entrant.part.points += points;
            let name = &entrant.name;
            said.all(match points {
                0 => format!("{name} found the place too, in {took}."),
                1 => format!("{name} found the place in {took}: 1 point!"),
                points => format!("{name} found the place in {took}: {points} points!"),
            });
        }
    }

    /// Whether everyone on `roll` with a Mario in a level has arrived this round: one at a
    /// menu, or whose game stopped, is not waited for.
    fn all_arrived(&self, roll: &[Present]) -> bool {
        let playing: Vec<&Standing> = (self.entrants.iter())
            .filter(|entrant| place_of(roll, entrant.player).is_some())
            .map(|entrant| &entrant.part)
            .collect();
        !playing.is_empty() && playing.iter().all(|part| part.arrived)
    }

    /// Ends the round's seeking, and says how it stood, `everyone` having arrived or not:
    /// whether the game goes on to another.
    fn end_round(&mut self, everyone: bool, now: Instant, said: &mut Said) -> Going {
        let (level, area) = self.target;
        said.all(if everyone {
            format!("Everyone found {level}-{area}.")
        } else {
            format!("Time is up: the place was {level}-{area}.")
        });
        if self.round >= self.start.rounds {
            self.finish("That was the last round!", said);
            return Going::Over;
        }
        said.everyone.extend(packed("Points:", &self.scores()));
        self.enter(RoundPhase::Rest, now);
        Going::On
    }

    /// Each entrant's points, most first.
    fn scores(&self) -> Vec<String> {
        let mut scores: Vec<(&str, u32)> = (self.entrants.iter())
            .map(|entrant| (entrant.name.as_str(), entrant.part.points))
            .collect();
        scores.sort_by_key(|&(_, points)| std::cmp::Reverse(points));
        (scores.iter())
            .map(|(name, points)| format!("{name} {points}"))
            .collect()
    }

    /// Says how the game ended: the totals, and who won.
    fn finish(&self, headline: &str, said: &mut Said) {
        said.all(headline);
        said.everyone.extend(packed("Points:", &self.scores()));
        let most = self
            .entrants
            .iter()
            .map(|e| e.part.points)
            .max()
            .unwrap_or(0);
        if most == 0 {
            said.all("Nobody scored.");
            return;
        }
        let winners: Vec<String> = (self.entrants.iter())
            .filter(|entrant| entrant.part.points == most)
            .map(|entrant| entrant.name.clone())
            .collect();
        said.all(match winners.as_slice() {
            [one] => format!("{one} wins with {most} points!"),
            many => format!("{} share the win with {most} points each!", listed(many)),
        });
    }
}

impl Game for WhereAmI {
    fn tick(
        &mut self,
        roll: &[Present],
        may_come_back: &dyn Fn(Token) -> bool,
        now: Instant,
        said: &mut Said,
    ) -> Going {
        self.follow_roll(roll, may_come_back, said);
        if self.entrants.iter().all(|entrant| entrant.player.is_none()) {
            self.finish("Nobody is left: the game is over.", said);
            return Going::Over;
        }
        self.note_arrivals(roll, now, said);
        match self.phase {
            RoundPhase::Look if now >= self.phase_ends => {
                said.all("Back to the start: then find your way to the place.");
                // Only being back from here on counts: a player still on their way there, or
                // whose trip there failed, was at the start before seeing it.
                for entrant in self.entrants.iter_mut() {
                    entrant.part.been_back = false;
                }
                self.enter(RoundPhase::Back, now);
            }
            RoundPhase::Back if now >= self.phase_ends => {
                self.seek_began = now;
                self.enter(RoundPhase::Seek, now);
                said.all(format!(
                    "Find it! {} min. 3 points for the first there, 2 for the second, 1 for \
                     the third.",
                    self.start.seek.as_secs() / 60
                ));
            }
            RoundPhase::Seek if now >= self.phase_ends || self.all_arrived(roll) => {
                let everyone = self.all_arrived(roll);
                return self.end_round(everyone, now, said);
            }
            RoundPhase::Seek => {
                let half = self.seek_began + self.start.seek / 2;
                if !self.hinted && now >= half {
                    self.hinted = true;
                    said.all(format!("Hint: the place is in level {}.", self.target.0));
                }
            }
            RoundPhase::Rest if now >= self.phase_ends => {
                if !self.next_round(roll, now, said) {
                    self.finish(
                        "No place is left that nobody stands in: the game is over.",
                        said,
                    );
                    return Going::Over;
                }
            }
            RoundPhase::Look | RoundPhase::Back | RoundPhase::Rest => {}
        }
        Going::On
    }

    fn came_back(&mut self, player: PlayerId, shown: Token, given: Token) {
        self.entrants.came_back(player, shown, given);
    }

    fn lost(&mut self, player: PlayerId) {
        self.entrants.lost(player);
    }

    fn stop(&mut self, by: &str, _now: Instant, said: &mut Said) {
        self.finish(&format!("{by} ended \"Where am I?\"."), said);
    }

    fn told(&self, now: Instant) -> Mode {
        let left = self.phase_ends.saturating_duration_since(now);
        let seconds = u16::try_from(seconds_up(left)).unwrap_or(MAX_PHASE_SECONDS);
        // The trip home stays asked through the seeking, under the same number: a bridge that
        // took it does not take it again, and one whose game was paused or between areas
        // while the others went back takes it late, as the player scores only once back.
        let place = match self.phase {
            RoundPhase::Look => Some(self.target),
            RoundPhase::Back | RoundPhase::Seek => Some(self.home),
            RoundPhase::Rest => None,
        };
        Mode::WhereAmI(Told {
            phase: self.phase,
            seconds_left: seconds.min(MAX_PHASE_SECONDS),
            trip: self.trip,
            place,
        })
    }

    fn version(&self) -> u64 {
        self.version
    }

    fn holds_off(&self) -> Rules {
        Rules::ALLOWED.with(Rule::Warps, false)
    }
}

#[cfg(test)]
mod tests;
