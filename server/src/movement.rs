//! Checks how players move, against generous limits, and flags the unusual for the server's owner.
//!
//! Each state is timed by the sender's sequence number, one per `TICK_INTERVAL`, like the bridge's
//! interpolation, so delays on the way do not inflate speeds. Only moves within one level and area
//! count; a change of either is a warp, not movement. Coming back to a place within a few
//! seconds, by the server's clock, is measured from the player's last state there, so that a
//! quick step through another area is no way past the jumps; nor is a quick step through many,
//! as each place past the few kept costs a jump while those are recent.
//!
//! The limits are guesses kept generous rather than measurements: speeds above `flag_speed` are
//! only logged, and the one thing refused is jumping more often than `jumps_per_minute`. Refusing a
//! jump holds the player where they were for everyone else until their jumps come back under the
//! limit; it delays a teleport cheat rather than preventing it, so the flags are what let those
//! who moderate act.

use crate::Config;
use crate::limits::LogLimit;
use b3313_protocol::{TICK_INTERVAL, Whereabouts};
use std::collections::VecDeque;
use std::fmt;
use std::time::{Duration, Instant};

/// Jumps are counted over this window.
const JUMP_WINDOW: Duration = Duration::from_secs(60);

/// What to make of one state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    Normal,
    /// Faster than `flag_speed`, in units per second, but passed on.
    Unusual {
        speed: f32,
    },
    /// A jump of `distance` units beyond the player's allowance; not passed on. Infinite for
    /// a place no game could be in.
    Refused {
        distance: f32,
    },
    /// A state in a place not kept, one more than `PLACES_KEPT` left within `RETURN_WINDOW`,
    /// beyond the player's allowance of jumps; not passed on. No distance measures it: the
    /// places it came from are all others.
    TooManyPlaces,
}

impl Verdict {
    /// Whether the state was refused, and is not passed on.
    #[must_use]
    pub const fn is_refused(self) -> bool {
        matches!(self, Self::Refused { .. } | Self::TooManyPlaces)
    }
}

/// One player's movement over one reporting period.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MovementReport {
    /// The highest speed seen, in units per second, not counting jumps.
    pub fastest: f32,
    /// Jumps allowed, and the longest of them.
    pub jumps: u32,
    pub longest_jump: f32,
    /// States flagged as unusually fast, and jumps refused.
    pub unusual: u32,
    pub refused: u32,
}

impl fmt::Display for MovementReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "moved at most {:.0} units/s", self.fastest)?;
        if self.jumps > 0 {
            let (jumps, longest) = (self.jumps, self.longest_jump);
            write!(f, "; {jumps} jumps, the longest {longest:.0} units")?;
        }
        if self.unusual > 0 || self.refused > 0 {
            let (unusual, refused) = (self.unusual, self.refused);
            let flags = format!("{unusual} states too fast, {refused} jumps refused");
            write!(f, "; UNUSUAL: {flags}")?;
        }
        Ok(())
    }
}

/// How many places left within `RETURN_WINDOW` a player's last state in each is kept for:
/// more than anyone passes through in that time, and few enough that a stream of made-up
/// places keeps nothing much. A new place that would push out one of them costs a jump.
const PLACES_KEPT: usize = 8;
/// How long after leaving a place a return to it is measured from where the player left it.
/// By the server's own clock: a sender's sequence numbers, which it may skip ahead, would let
/// it call any return a late one.
const RETURN_WINDOW: Duration = Duration::from_secs(5);

/// A player's last state passed on in one place.
#[derive(Clone, Copy, Debug)]
struct Left {
    sequence: u32,
    /// When it came.
    at: Instant,
    whereabouts: Whereabouts,
}

#[derive(Clone, Debug, Default)]
pub struct Movement {
    /// The last state passed on in each of the places the player was in within the last
    /// `RETURN_WINDOW`, the latest last. The next state in a place is measured from the one
    /// kept for it, so that a step through another area does not reset it.
    places: VecDeque<Left>,
    /// When recent jumps were allowed.
    jumps: VecDeque<Instant>,
    flags: LogLimit,
    report: MovementReport,
}

impl Movement {
    /// Judges a state sent under `sequence`, which must be newer than any judged before.
    pub fn check(
        &mut self,
        sequence: u32,
        here: Whereabouts,
        now: Instant,
        limits: &Config,
    ) -> Verdict {
        // No game is anywhere so, and nothing could be measured from it.
        if !here.position.iter().all(|value| value.is_finite()) {
            self.report.refused += 1;
            return Verdict::Refused {
                distance: f32::INFINITY,
            };
        }
        // Measured from the last state there: `distance_to` gives none for another place. A
        // place left is measured from only for a moment after: a player back by another door,
        // or at a level's start after a death, would otherwise spend a jump on it, and a
        // refused one stay refused.
        let latest = self.places.len().saturating_sub(1);
        let measured = self.places.iter().enumerate().find_map(|(index, kept)| {
            let distance = kept.whereabouts.distance_to(&here)?;
            if index != latest && now.saturating_duration_since(kept.at) > RETURN_WINDOW {
                return None;
            }
            // Speed by the sender's sequence numbers, so delays on the way do not inflate it.
            let intervals = sequence.wrapping_sub(kept.sequence).max(1);
            let intervals = f32::from(u16::try_from(intervals).unwrap_or(u16::MAX));
            let seconds = TICK_INTERVAL.as_secs_f32() * intervals;
            Some((distance, distance / seconds))
        });
        // The first state in a place, as after a warp to one not kept, sets where the next
        // there is measured from; but one that would push out a place left within the window,
        // as a stream of made-up places would to make the next jump a first state, is a jump.
        let Some((distance, speed)) = measured else {
            if self.would_forget_a_recent_place(here, now) && !self.take_jump(now, limits) {
                self.report.refused += 1;
                return Verdict::TooManyPlaces;
            }
            self.pass(sequence, here, now);
            return Verdict::Normal;
        };
        if distance > limits.jump_distance {
            if !self.take_jump(now, limits) {
                self.report.refused += 1;
                return Verdict::Refused { distance };
            }
            self.report.longest_jump = self.report.longest_jump.max(distance);
            self.pass(sequence, here, now);
            return Verdict::Normal;
        }
        self.pass(sequence, here, now);
        self.report.fastest = self.report.fastest.max(speed);
        if speed > limits.flag_speed {
            self.report.unusual += 1;
            return Verdict::Unusual { speed };
        }
        Verdict::Normal
    }

    /// Spends one of the jumps the player is allowed a minute, and says whether one was left.
    fn take_jump(&mut self, now: Instant, limits: &Config) -> bool {
        while self
            .jumps
            .front()
            .is_some_and(|&jump| now.saturating_duration_since(jump) >= JUMP_WINDOW)
        {
            self.jumps.pop_front();
        }
        let allowance = usize::try_from(limits.jumps_per_minute).unwrap_or(usize::MAX);
        if self.jumps.len() >= allowance {
            return false;
        }
        self.jumps.push_back(now);
        self.report.jumps += 1;
        true
    }

    /// Whether keeping a state in `here`, a place not measured from, would push out a place
    /// left within `RETURN_WINDOW`: whether `PLACES_KEPT` of them are kept already.
    fn would_forget_a_recent_place(&self, here: Whereabouts, now: Instant) -> bool {
        let place = (here.level, here.area);
        let recent = self.places.iter().filter(|kept| {
            let elsewhere = (kept.whereabouts.level, kept.whereabouts.area) != place;
            elsewhere && now.saturating_duration_since(kept.at) <= RETURN_WINDOW
        });
        recent.count() >= PLACES_KEPT
    }

    /// Keeps a state passed on as the last in its place, and forgets the places left longer
    /// ago than `RETURN_WINDOW`, which nothing is measured from.
    fn pass(&mut self, sequence: u32, here: Whereabouts, now: Instant) {
        let place = (here.level, here.area);
        self.places.retain(|kept| {
            let elsewhere = (kept.whereabouts.level, kept.whereabouts.area) != place;
            elsewhere && now.saturating_duration_since(kept.at) <= RETURN_WINDOW
        });
        if self.places.len() >= PLACES_KEPT {
            self.places.pop_front();
        }
        self.places.push_back(Left {
            sequence,
            at: now,
            whereabouts: here,
        });
    }

    /// Whether a flag may be logged now; at most one per `LOG_INTERVAL`.
    pub fn may_flag(&mut self, now: Instant) -> bool {
        self.flags.allow(now)
    }

    /// Returns the report so far and starts a new one.
    pub fn take_report(&mut self) -> MovementReport {
        std::mem::take(&mut self.report)
    }
}

#[cfg(test)]
mod tests {
    use super::{JUMP_WINDOW, Movement, Verdict};
    use crate::Config;
    use crate::limits::LOG_INTERVAL as FLAG_INTERVAL;
    use b3313_protocol::{TICK_INTERVAL, Whereabouts};
    use std::time::Instant;

    fn at(x: f32, area: u8) -> Whereabouts {
        Whereabouts {
            level: 16,
            area,
            position: [x, 0.0, 0.0],
        }
    }

    /// Judges a state at `x` in area 1, sent under `sequence`.
    fn step(
        movement: &mut Movement,
        limits: &Config,
        sequence: u32,
        x: f32,
        now: Instant,
    ) -> Verdict {
        movement.check(sequence, at(x, 1), now, limits)
    }

    #[test]
    fn speed_is_timed_by_sequence_and_ordinary_running_is_normal() {
        let (limits, now) = (Config::default(), Instant::now());
        let mut movement = Movement::default();
        step(&mut movement, &limits, 1, 0.0, now);
        // 33 units in one interval, then 66 over two, one state lost on the way: the same speed.
        assert_eq!(step(&mut movement, &limits, 2, 33.0, now), Verdict::Normal);
        assert_eq!(step(&mut movement, &limits, 4, 99.0, now), Verdict::Normal);
        let report = movement.take_report();
        let speed = 33.0 / TICK_INTERVAL.as_secs_f32();
        assert!((report.fastest - speed).abs() < 1.0, "{report}");
    }

    #[test]
    fn unusual_speed_is_flagged_but_passed_on() {
        let (limits, now) = (Config::default(), Instant::now());
        let mut movement = Movement::default();
        step(&mut movement, &limits, 1, 0.0, now);
        // Under the jump distance in one interval, but well over the flag speed.
        let fast = limits.flag_speed * TICK_INTERVAL.as_secs_f32() * 1.5;
        let verdict = step(&mut movement, &limits, 2, fast, now);
        assert!(matches!(verdict, Verdict::Unusual { .. }), "{verdict:?}");
        assert_eq!(movement.take_report().unusual, 1);
    }

    #[test]
    fn jumps_beyond_the_allowance_are_refused_until_it_recovers() {
        let limits = Config {
            jumps_per_minute: 2,
            ..Config::default()
        };
        let start = Instant::now();
        let mut movement = Movement::default();
        step(&mut movement, &limits, 1, 0.0, start);
        let far = limits.jump_distance * 3.0;
        assert_eq!(step(&mut movement, &limits, 2, far, start), Verdict::Normal);
        assert_eq!(step(&mut movement, &limits, 3, 0.0, start), Verdict::Normal);
        let refused = step(&mut movement, &limits, 4, far, start);
        assert!(matches!(refused, Verdict::Refused { .. }), "{refused:?}");
        // Still measured from the last state passed on, so running on from there is refused too.
        let onward = step(&mut movement, &limits, 5, far + 33.0, start);
        assert!(matches!(onward, Verdict::Refused { .. }), "{onward:?}");

        let later = start + JUMP_WINDOW;
        assert_eq!(step(&mut movement, &limits, 6, far, later), Verdict::Normal);
        let report = movement.take_report();
        assert_eq!((report.jumps, report.refused), (3, 2));
    }

    #[test]
    fn a_change_of_area_is_neither_movement_nor_a_jump() {
        let (limits, now) = (Config::default(), Instant::now());
        let mut movement = Movement::default();
        movement.check(1, at(0.0, 1), now, &limits);
        let warped = movement.check(2, at(50_000.0, 2), now, &limits);
        assert_eq!(warped, Verdict::Normal);
        let walked = movement.check(3, at(50_033.0, 2), now, &limits);
        assert_eq!(walked, Verdict::Normal);
        assert_eq!(movement.take_report().jumps, 0);
    }

    /// A step through another area does not reset where a player is measured from: back where
    /// they were, a jump there is a jump.
    #[test]
    fn a_jump_by_way_of_another_area_still_counts() {
        let (limits, now) = (Config::default(), Instant::now());
        let mut movement = Movement::default();
        movement.check(1, at(0.0, 1), now, &limits);
        movement.check(2, at(0.0, 2), now, &limits);
        movement.check(3, at(50_000.0, 1), now, &limits);
        assert_eq!(movement.take_report().jumps, 1);

        // Sent as if much later, by sequence numbers skipped ahead: the server's clock says
        // it is not, and it is still a jump.
        movement.check(4, at(0.0, 2), now, &limits);
        assert_eq!(
            movement.check(10_000, at(0.0, 1), now, &limits),
            Verdict::Normal
        );
        assert_eq!(movement.take_report().jumps, 1);

        // Back much later, as by another door or after a death: a warp, not a jump.
        movement.check(10_001, at(0.0, 2), now, &limits);
        let later = now + super::RETURN_WINDOW + super::RETURN_WINDOW / 2;
        assert_eq!(
            movement.check(10_002, at(50_000.0, 1), later, &limits),
            Verdict::Normal
        );
        assert_eq!(movement.take_report().jumps, 0);
    }

    /// Nor is a step through more places than are kept: each place past them, while they
    /// were all left within the window, spends a jump, so the last jump still counts.
    #[test]
    fn a_jump_by_way_of_many_places_still_counts() {
        let limits = Config {
            jumps_per_minute: 3,
            ..Config::default()
        };
        let now = Instant::now();
        let mut movement = Movement::default();
        let place = |area: u8| at(0.0, area);
        movement.check(1, place(1), now, &limits);
        // Seven more places are no news: as many as are kept.
        for (sequence, area) in (2..).zip(2..=super::PLACES_KEPT) {
            let area = u8::try_from(area).unwrap_or(u8::MAX);
            assert_eq!(
                movement.check(sequence, place(area), now, &limits),
                Verdict::Normal
            );
        }
        assert_eq!(movement.take_report().jumps, 0);
        // Each past them spends a jump, until none is left.
        let verdicts: Vec<Verdict> = (20..25)
            .map(|area| movement.check(u32::from(area), place(area), now, &limits))
            .collect();
        let refused = |verdict: &&Verdict| **verdict == Verdict::TooManyPlaces;
        assert_eq!(verdicts.iter().filter(refused).count(), 2, "{verdicts:?}");
        assert_eq!(movement.take_report().jumps, 3);
        // An ordinary walk from one place to another, a few seconds apart, spends none.
        let mut walker = Movement::default();
        let mut later = now;
        for area in 1..20 {
            later += super::RETURN_WINDOW;
            walker.check(u32::from(area), place(area), later, &limits);
        }
        assert_eq!(walker.take_report().jumps, 0);
    }

    #[test]
    fn a_position_no_game_could_have_is_refused() {
        let (limits, now) = (Config::default(), Instant::now());
        let mut movement = Movement::default();
        movement.check(1, at(0.0, 1), now, &limits);
        let verdict = movement.check(2, at(f32::NAN, 1), now, &limits);
        assert!(matches!(verdict, Verdict::Refused { .. }), "{verdict:?}");
        let first = Movement::default().check(1, at(f32::INFINITY, 2), now, &limits);
        assert!(matches!(first, Verdict::Refused { .. }), "{first:?}");
    }

    #[test]
    fn flags_are_logged_at_most_every_two_seconds() {
        let start = Instant::now();
        let mut movement = Movement::default();
        assert!(movement.may_flag(start));
        assert!(!movement.may_flag(start + FLAG_INTERVAL / 2));
        assert!(movement.may_flag(start + FLAG_INTERVAL));
    }
}
