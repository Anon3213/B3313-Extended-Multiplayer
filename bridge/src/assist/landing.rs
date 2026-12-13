//! Where a bot's `teleport` puts Mario: only ever over a floor of the area's own that does not
//! kill him.

use super::NOT_IN_A_LEVEL;
use crate::bots::Target;
use crate::game;
use crate::ram::{N64Ram, ProcessMemory};
use crate::travel::Seen;
use std::io;

/// Where Mario is put for a bot's `teleport`, or why he cannot be. He is only ever put over a
/// floor of the area's own that does not kill him: the game takes a Mario over nothing at all
/// for one fallen out of the level. Beside an object or an exit is where
/// `game::standing_place` finds such a floor.
pub(super) fn landing<M: ProcessMemory>(
    target: Target,
    seen: &Seen<'_>,
    ram: &N64Ram<'_, M>,
) -> io::Result<Result<[f32; 3], String>> {
    if !seen.playing {
        return Ok(Err(NOT_IN_A_LEVEL.to_owned()));
    }
    let Some(surfaces) = game::static_surfaces(ram)? else {
        return Ok(Err(
            "The area's floors cannot be read now: ask again.".to_owned()
        ));
    };
    let (at, facing) = match target {
        Target::Point(point) => {
            let is_safe = point.iter().all(|along| along.is_finite())
                && game::safe_floor_under(&surfaces, point).is_some();
            return Ok(if is_safe {
                Ok(point)
            } else {
                Err(
                    "No floor of the area is under that point, or only one that kills: Mario \
                     would die there. A floor an object carries, as a lift, does not count."
                        .to_owned(),
                )
            });
        }
        Target::Object(slot) => {
            let things = game::things(ram)?;
            match things.iter().find(|thing| thing.slot == slot) {
                Some(thing) => (thing.position, Some(thing.yaw)),
                None => {
                    return Ok(Err(format!(
                        "There is no object {slot} now: ask for objects again."
                    )));
                }
            }
        }
        Target::Exit(node) => match exit_place(ram, seen.place.1, node)? {
            Some(place) => place,
            None => {
                return Ok(Err(format!(
                    "Exit {node} has no place in this area: map gives a pos for those that do."
                )));
            }
        },
    };
    Ok(game::standing_place(&surfaces, at, facing)
        .ok_or_else(|| "There is no floor to stand on beside it.".to_owned()))
}

/// Where the exit `node` of area `area`, the one loaded, is, and the way it faces: the object
/// Mario leaves by it through, or else where he arrives by it, which faces no way.
fn exit_place<M: ProcessMemory>(
    ram: &N64Ram<'_, M>,
    area: u8,
    node: u8,
) -> io::Result<Option<([f32; 3], Option<i16>)>> {
    let things = game::things(ram)?;
    if let Some(thing) = things.iter().find(|thing| thing.exit_node() == Some(node)) {
        return Ok(Some((thing.position, Some(thing.yaw))));
    }
    let areas = game::areas(ram)?;
    Ok(areas
        .iter()
        .find(|found| found.index == area)
        .and_then(|found| found.nodes.iter().find(|found| found.id == node))
        .and_then(|found| found.position)
        .map(|position| (position, None)))
}
