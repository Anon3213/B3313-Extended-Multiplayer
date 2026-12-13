//! The levels and areas a warp may go to, in each version of B3313.

use crate::game;
use std::ops::RangeInclusive;

/// The level numbers the game's table of levels has room for.
pub const LEVELS: RangeInclusive<i16> = 1..=38;
/// The level numbers of that range that are no level Mario plays in, with what each is.
/// Warped to, the game stopped at each of these, or at 25, Super Mario 64's ending, would end
/// the game: found by warping a game to every number in turn (`logs/level_probe.py`,
/// 2026-11-27), 1 to 3 in A2AE and 1.0.2, the rest in A2AE. Levels 6 to 31 were not each tried
/// that way; 6, 9 and 26 were warped to in play.
const MENUS: [(i16, &str); 8] = [
    (1, "the title screen"),
    (2, "a screen that stops the game"),
    (3, "a screen that stops the game"),
    (25, "the game's ending"),
    (32, "a screen that stops the game"),
    (35, "a screen that stops the game"),
    (37, "a screen that stops the game"),
    (38, "a screen that stops the game"),
];

/// The levels a warp may go to in the game numbered `game`: those of `LEVELS` that are not
/// `MENUS`, and that the game can start (`STARTS_NOWHERE`).
#[must_use]
pub fn warp_levels(game: u8) -> Vec<i16> {
    LEVELS
        .filter(|level| MENUS.iter().all(|(menu, _)| menu != level))
        .filter(|&level| cannot_start(game, level).is_none())
        .collect()
}

/// Whether a level and area are ones a warp may name.
pub(crate) fn check_place(level: i16, area: Option<u8>) -> Result<(), String> {
    if !LEVELS.contains(&level) {
        return Err(format!(
            "There is no level {level}: levels go from {} to {}.",
            LEVELS.start(),
            LEVELS.end()
        ));
    }
    if let Some((_, menu)) = MENUS.iter().find(|(menu, _)| *menu == level) {
        return Err(format!("Level {level} is {menu}, not a level to play in."));
    }
    if area.is_some_and(|area| area >= game::AREA_SLOTS) {
        return Err(format!(
            "There is no such area: areas go from 0 to {}.",
            game::AREA_SLOTS - 1
        ));
    }
    Ok(())
}

/// The levels a version of B3313 cannot start afresh, by the version's number: started as the
/// file select starts a level, the game stops, as the level's script has Mario begin in an
/// area the level lacks (`load_mario_area` reads the area unchecked). Found by the level
/// sweep, and each with one game alone: 11 in the A2 Anniversary Edition, which the 1.0.2
/// versions start well, and 14 in both of those, which it starts well. Such a level is still
/// reached in play, by its painting.
const STARTS_NOWHERE: [(u8, i16); 3] = [(1, 11), (2, 14), (3, 14)];

/// The areas that stop a version of B3313 when Mario arrives in them, by the version's
/// number, level and area. Area 7 of level 15 stops 1.0.2 hotfix 3 as it draws an object whose
/// animation is no animation, with one game alone, arriving by the paintings' node; the same
/// warp is well in the version with the Unabandoned team's changes, and in the A2 Anniversary
/// Edition. Area 7 of level 8 stops every version, alone too: its sound thread runs into what
/// is no code. And two areas of the 1.0.2 versions stop the game as Mario arrives by B3313's
/// own design, which a warp need not walk a player into: 17-11, where a 1-up that stops the
/// game comes to him, and 30-10, which stops it with every register reading `0x33133313`.
/// All found by the level sweep and seen again with one game alone and nothing pressed.
const STOPPING_AREAS: [(u8, i16, u8); 8] = [
    (1, 8, 7),
    (2, 8, 7),
    (3, 8, 7),
    (2, 15, 7),
    (2, 17, 11),
    (3, 17, 11),
    (2, 30, 10),
    (3, 30, 10),
];

/// Why area `area` of level `level` cannot be warped to in the game numbered `game`, if it
/// cannot.
pub(super) fn cannot_enter(game: u8, level: i16, area: u8) -> Option<String> {
    STOPPING_AREAS
        .contains(&(game, level, area))
        .then(|| format!("Area {area} of level {level} stops the game in this version of B3313."))
}

/// Why level `level` cannot be warped into from another level in the game numbered `game`, if
/// it cannot.
pub(super) fn cannot_start(game: u8, level: i16) -> Option<String> {
    STARTS_NOWHERE.contains(&(game, level)).then(|| {
        format!(
            "Level {level} cannot be warped into in this version of B3313: starting it stops \
             the game. Go in by its painting."
        )
    })
}
