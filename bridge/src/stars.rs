//! Stars this game comes to know of, for the server, which keeps them as the stars a race may
//! be for and judges a race's win by them (`b3313_protocol::stars`): each its Mario takes, and
//! the star objects of each area it loads. Read from the game alone (`game::star_grab`,
//! `game::things`); nothing is written.
//!
//! A star is reported only from a place the game is surely in: where it published its Mario
//! while he runs, if the level and area it keeps agree. While an area loads those change one
//! after the other, as travel found (`assist`), and a star read then could be put in the wrong
//! area.

use crate::game::{self, StarGrab, ThingKind};
use crate::ram::{N64Ram, ProcessMemory};
use b3313_protocol::{Position, Sighting, Star};
use std::io;
use std::time::{Duration, Instant};

/// How long after an area is reached its star objects are looked for: those it places are
/// there from its first frame, and one that comes later, as a box's or a boss's, is no star
/// the area places.
pub(crate) const LOOK_AFTER: Duration = Duration::from_secs(1);
/// The most star objects reported of one visit to an area: a level has few in each, and a
/// bridge reports none past this, whatever the pool holds.
pub(crate) const MOST_SEEN_IN_AN_AREA: usize = 16;

/// One visit to an area: which, by the game's count of areas loaded, since when the game has
/// surely been in it, and whether its stars have been looked for.
#[derive(Clone, Copy, Debug)]
struct Visit {
    place: (i16, u8),
    load: u32,
    since: Instant,
    looked: bool,
}

/// What a game showed of stars, from one look to the next.
#[derive(Debug, Default)]
pub(crate) struct StarWatch {
    /// Whether Mario was taking a star at the last look and it was reported: a grab lasts some
    /// seconds, and is reported once.
    reported_grab: bool,
    visit: Option<Visit>,
}

impl StarWatch {
    /// Looks at the game once, and returns the stars to report: one Mario takes now, and the
    /// star objects of an area reached a moment ago. `published` is the level and area the
    /// game published its Mario in, if he runs; `area_loads` is its count of areas loaded.
    ///
    /// # Errors
    /// Fails if the game's memory cannot be read.
    pub(crate) fn look<M: ProcessMemory>(
        &mut self,
        ram: &N64Ram<'_, M>,
        published: Option<(i16, u8)>,
        area_loads: u32,
        now: Instant,
    ) -> io::Result<Vec<(Sighting, Star)>> {
        let current = game::place(ram)?;
        let surely = published.filter(|&place| place == current);
        let mut found = Vec::new();
        match game::star_grab(ram)? {
            StarGrab::None => self.reported_grab = false,
            // Not reported from a place not sure: looked at again next time, while the grab
            // lasts and the star's slot is still its own.
            StarGrab::Taking(taken) if !self.reported_grab => {
                let star =
                    surely.and_then(|place| star_at(place, taken.parameters, taken.position));
                if let Some(star) = star {
                    found.push((Sighting::Collected, star));
                    self.reported_grab = true;
                }
            }
            StarGrab::Taking(_) | StarGrab::Unknown => {}
        }
        let Some(place) = surely else {
            return Ok(found);
        };
        let visit = match self.visit {
            Some(visit) if (visit.place, visit.load) == (place, area_loads) => visit,
            _ => Visit {
                place,
                load: area_loads,
                since: now,
                looked: false,
            },
        };
        let is_due = !visit.looked && now.saturating_duration_since(visit.since) >= LOOK_AFTER;
        self.visit = Some(Visit {
            looked: visit.looked || is_due,
            ..visit
        });
        if is_due {
            let things = game::things(ram)?.into_iter();
            let stars = things.filter(|thing| thing.kind() == ThingKind::Star);
            let stars = stars.filter_map(|thing| star_at(place, thing.parameters, thing.position));
            let seen = stars.take(MOST_SEEN_IN_AN_AREA);
            found.extend(seen.map(|star| (Sighting::Seen, star)));
        }
        Ok(found)
    }
}

/// A star of `place` with `parameters` at `position`, if that is a place.
fn star_at(place: (i16, u8), parameters: u32, position: [f32; 3]) -> Option<Star> {
    let (level, area) = place;
    Some(Star {
        level,
        area,
        parameters,
        position: Position::new(position)?,
    })
}

#[cfg(test)]
mod tests {
    use super::{LOOK_AFTER, MOST_SEEN_IN_AN_AREA, StarWatch};
    use crate::game::testing::{BASE, RAM_BYTES, clear_object, put_mario, put_place, put_star};
    use crate::ram::N64Ram;
    use crate::ram::testing::FakeProcess;
    use b3313_protocol::{Position, Sighting, Star};
    use std::io;
    use std::time::{Duration, Instant};

    /// The star the probe of a running A2AE game found in level 10's first area.
    const PARAMETERS: u32 = 0x7800_012A;
    const AT: [f32; 3] = [-1200.0, 300.0, 4500.0];
    const FALLING_AFTER_A_GRAB: u32 = 0x0000_1904;
    const DANCING: u32 = 0x0000_1302;
    const WALKING: u32 = 0x0400_0440;
    const HERE: (i16, u8) = (10, 1);

    fn star(sighting: Sighting) -> (Sighting, Star) {
        let position = Position::new(AT).unwrap_or_else(|| unreachable!("a place"));
        let star = Star {
            level: HERE.0,
            area: HERE.1,
            parameters: PARAMETERS,
            position,
        };
        (sighting, star)
    }

    /// A grab is told once, from its first look, though it lasts some seconds through two
    /// actions; a star already had is taken the same way, as the game shows no difference in
    /// Mario. The next grab is told again.
    #[test]
    fn a_grab_is_told_once_from_marios_action_and_the_star_he_used() -> io::Result<()> {
        let process = FakeProcess::new(BASE, RAM_BYTES);
        let ram = N64Ram::new(&process, BASE);
        put_place(&ram, HERE.0, HERE.1)?;
        let object = put_star(&ram, 30, (PARAMETERS, AT), true)?;
        let mut watch = StarWatch::default();
        let start = Instant::now();
        // Walking about: nothing, though the star is Mario's last used object.
        put_mario(&ram, WALKING, object)?;
        assert_eq!(watch.look(&ram, Some(HERE), 1, start)?, []);
        // He touches it: the game marks it for deletion at once, and its slot is still read.
        put_star(&ram, 30, (PARAMETERS, AT), false)?;
        put_mario(&ram, FALLING_AFTER_A_GRAB, object)?;
        let at = |seconds: f32| start + Duration::from_secs_f32(seconds);
        assert_eq!(
            watch.look(&ram, Some(HERE), 1, at(0.1))?,
            [star(Sighting::Collected)]
        );
        assert_eq!(watch.look(&ram, Some(HERE), 1, at(0.2))?, []);
        put_mario(&ram, DANCING, object)?;
        assert_eq!(watch.look(&ram, Some(HERE), 1, at(1.0))?, []);
        // Taken again, as a star already had is.
        put_mario(&ram, WALKING, object)?;
        watch.look(&ram, Some(HERE), 1, at(5.0))?;
        put_mario(&ram, DANCING, object)?;
        assert_eq!(
            watch.look(&ram, Some(HERE), 1, at(5.1))?,
            [star(Sighting::Collected)]
        );
        Ok(())
    }

    /// Once the game has given a taken star's slot to another object, its parameters and
    /// interaction are another's: a grab first looked at then is told as nothing.
    #[test]
    fn a_grab_looked_at_after_its_star_is_gone_is_not_told() -> io::Result<()> {
        let process = FakeProcess::new(BASE, RAM_BYTES);
        let ram = N64Ram::new(&process, BASE);
        put_place(&ram, HERE.0, HERE.1)?;
        let object = put_star(&ram, 30, (PARAMETERS, AT), false)?;
        clear_object(&ram, 30)?;
        put_mario(&ram, DANCING, object)?;
        let mut watch = StarWatch::default();
        assert_eq!(watch.look(&ram, Some(HERE), 1, Instant::now())?, []);
        // Nor is anything that is no object of the pool.
        put_mario(&ram, DANCING, 0x8000_0400)?;
        assert_eq!(watch.look(&ram, Some(HERE), 1, Instant::now())?, []);
        Ok(())
    }

    /// While an area loads, the game's level and area and the place it published its Mario in
    /// do not agree, or it publishes none: a grab is not put in either place then, and is told
    /// once they agree, while the star's slot is still its own.
    #[test]
    fn nothing_is_told_from_a_place_the_game_is_not_surely_in() -> io::Result<()> {
        let process = FakeProcess::new(BASE, RAM_BYTES);
        let ram = N64Ram::new(&process, BASE);
        put_place(&ram, HERE.0, 2)?;
        let object = put_star(&ram, 30, (PARAMETERS, AT), false)?;
        put_mario(&ram, FALLING_AFTER_A_GRAB, object)?;
        let mut watch = StarWatch::default();
        let start = Instant::now();
        assert_eq!(watch.look(&ram, Some(HERE), 1, start)?, []);
        put_place(&ram, HERE.0, HERE.1)?;
        assert_eq!(watch.look(&ram, None, 1, start)?, [], "Mario not running");
        assert_eq!(
            watch.look(&ram, Some(HERE), 1, start)?,
            [star(Sighting::Collected)]
        );
        Ok(())
    }

    /// The star objects of an area are told once a visit, a moment after it is surely
    /// reached, and no more of them than an area may have; another visit tells them again.
    #[test]
    fn the_stars_of_an_area_are_told_once_a_visit_and_bounded() -> io::Result<()> {
        let process = FakeProcess::new(BASE, RAM_BYTES);
        let ram = N64Ram::new(&process, BASE);
        put_place(&ram, HERE.0, HERE.1)?;
        put_star(&ram, 30, (PARAMETERS, AT), true)?;
        let mut watch = StarWatch::default();
        let start = Instant::now();
        let seen = |watch: &mut StarWatch, load: u32, seconds: f32| {
            let now = start + Duration::from_secs_f32(seconds);
            watch.look(&ram, Some(HERE), load, now)
        };
        assert_eq!(
            seen(&mut watch, 4, 0.0)?,
            [],
            "not yet: the area has just loaded"
        );
        let after = LOOK_AFTER.as_secs_f32();
        assert_eq!(seen(&mut watch, 4, after)?, [star(Sighting::Seen)]);
        assert_eq!(seen(&mut watch, 4, after + 5.0)?, [], "told already");
        // Loaded again: another visit, whose stars are told again.
        assert_eq!(seen(&mut watch, 5, after + 6.0)?, []);
        assert_eq!(
            seen(&mut watch, 5, 2.0 * after + 6.0)?,
            [star(Sighting::Seen)]
        );

        // An area with more star objects than any has: no more than the most are told.
        for slot in 40..80 {
            let parameters = PARAMETERS + slot;
            put_star(&ram, slot, (parameters, AT), true)?;
        }
        seen(&mut watch, 6, 10.0)?;
        let told = seen(&mut watch, 6, 10.0 + after)?;
        assert_eq!(told.len(), MOST_SEEN_IN_AN_AREA);
        assert!(told.iter().all(|(sighting, _)| *sighting == Sighting::Seen));
        Ok(())
    }
}
