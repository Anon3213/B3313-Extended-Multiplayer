//! The world a session's games generate their levels from, and which of them a game takes.

/// The used part of the game's `struct MpWorld`, through its trackers.
pub const WORLD_INPUTS_SIZE: usize = 0x124;

/// Everything the game reads to generate a level, in its byte layout.
pub type WorldInputs = [u8; WORLD_INPUTS_SIZE];

/// Where a world has what decides whether a game takes it. The bridge holds these to the game's
/// own layout as it is built.
pub const WORLD_VALID_AT: usize = 0;
pub const WORLD_HOUR_AT: usize = 0xA;
pub const WORLD_MINUTE_AT: usize = 0xB;
pub const WORLD_SECOND_AT: usize = 0xC;
pub const WORLD_TRACKERS_AT: usize = 0x10;

/// Whether a game would generate its levels from `world`: the same checks as the game's own,
/// `read_session_world` in `TrollEngine/Multiplayer/world.c`. A game given any other world
/// passes over it and generates its own, unlike everyone else's.
#[must_use]
pub fn is_usable_world(world: &WorldInputs) -> bool {
    let is_below = |at: usize, end: u8| world.get(at).is_some_and(|&value| value < end);
    let trackers = world.get(WORLD_TRACKERS_AT..).unwrap_or_default();
    world.get(WORLD_VALID_AT).is_some_and(|&valid| valid != 0)
        && is_below(WORLD_HOUR_AT, 24)
        && is_below(WORLD_MINUTE_AT, 60)
        && is_below(WORLD_SECOND_AT, 60)
        && trackers
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&tracker| f32::from_be_bytes(tracker).is_finite())
}

#[cfg(test)]
mod tests {
    use super::{WORLD_INPUTS_SIZE, WorldInputs, is_usable_world};

    /// A world as a game offers one, at the last second of a day.
    fn sound() -> WorldInputs {
        let mut world = [0; WORLD_INPUTS_SIZE];
        world[0] = 1;
        world[0xA..0xD].copy_from_slice(&[23, 59, 59]);
        world
    }

    #[test]
    fn a_world_is_usable_only_if_the_game_would_take_it() {
        assert!(is_usable_world(&sound()));
        let last_tracker = WORLD_INPUTS_SIZE - 4;
        let nan = f32::NAN.to_be_bytes();
        let endless = f32::NEG_INFINITY.to_be_bytes();
        let broken: [(&str, usize, &[u8]); 6] = [
            ("not marked as one", 0, &[0]),
            ("an hour past the day's last", 0xA, &[24]),
            ("a minute past the hour's last", 0xB, &[60]),
            ("a second past the minute's last", 0xC, &[60]),
            ("a first tracker that is no number", 0x10, &nan),
            ("an endless last tracker", last_tracker, &endless),
        ];
        for (what, at, bytes) in broken {
            let mut world = sound();
            for (byte, &broken) in world.iter_mut().skip(at).zip(bytes) {
                *byte = broken;
            }
            assert!(!is_usable_world(&world), "{what}");
        }
    }
}
