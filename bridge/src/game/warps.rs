//! The loaded level's areas and their ways out, warp nodes and instant warps, and the game's
//! own variables that start a level or a warp.

use super::surfaces::instant_warp_floors;
use super::things::is_live_object;
use super::{
    AREA_INSTANT_WARPS, AREA_PLACED_OBJECTS, AREA_SCENE, AREA_SIZE, AREA_SLOTS, AREA_WARP_NODES,
    AREAS_POINTER, ARRIVAL_BEHAVIOR_COUNT, ARRIVAL_BEHAVIORS, CURRENT_AREA_POINTER,
    INSTANT_WARP_SIZE, INSTANT_WARPS, LEVEL_TO_START_WORD, OBJECT_POS, PLACED_BEHAVIOR,
    PLACED_MOST, PLACED_NEXT, PLACED_PARAMETERS, PLAY_MODE_CHANGE_LEVEL, PLAY_MODE_WORD,
    WARP_CHECKPOINT, WARP_DEST, WARP_NODE_SIZE, WARP_NODES_MOST, WARP_TYPE_CHANGE_LEVEL,
    WARP_TYPE_NOT_WARPING, float, half, ram_range, through, word,
};
use crate::ram::{N64Ram, ProcessMemory};
use std::io;

/// One way out of an area, as the level has it: a warp node, and where it leads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WarpNode {
    pub id: u8,
    pub to_level: u8,
    pub to_area: u8,
    pub to_node: u8,
    /// Where its object is, for a node of the area loaded now: where Mario arrives by it, and,
    /// for a door or a pipe, what takes him on. None for the other areas, whose objects are
    /// not loaded, and for a node with no object.
    pub position: Option<[f32; 3]>,
    /// Whether Mario can arrive by it. The game reads a node's object unchecked as he does
    /// (`init_mario_after_warp`), and one without stops it. For the area loaded now, whether
    /// it has its object; for another, whether the level places one there for it, of a kind
    /// the game arrives by, which is how a node comes to have one when its area loads.
    pub arrives: bool,
}

/// A floor that takes Mario to another area of the level the moment he stands on it, with no
/// warp node: the game moves him by `shift` and changes the area around him.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InstantWarp {
    pub to_area: u8,
    pub shift: [i16; 3],
    /// The middle of its floor, for the area loaded now; None for the other areas, whose
    /// floors are not loaded, and for a warp the area has no floor for.
    pub position: Option<[f32; 3]>,
}

/// One area of the level loaded now, with its warp nodes and its instant warps.
#[derive(Clone, Debug, PartialEq)]
pub struct Area {
    pub index: u8,
    pub nodes: Vec<WarpNode>,
    pub instant: Vec<InstantWarp>,
}

/// Every area of the level loaded now, with its warp nodes; where the nodes of the area loaded
/// now have their objects.
///
/// # Errors
/// Fails if the game's memory cannot be read.
pub fn areas<M: ProcessMemory>(ram: &N64Ram<'_, M>) -> io::Result<Vec<Area>> {
    let table = ram.read_u32(AREAS_POINTER)?;
    let Some(table) = ram_range(table, u32::from(AREA_SLOTS) * AREA_SIZE) else {
        return Ok(Vec::new());
    };
    let current = ram.read_u32(CURRENT_AREA_POINTER)?;
    let mut behaviors = [0; 4 * ARRIVAL_BEHAVIOR_COUNT];
    ram.read(ARRIVAL_BEHAVIORS, &mut behaviors)?;
    let behaviors: Vec<u32> = (0..behaviors.len())
        .step_by(4)
        .map(|at| word(&behaviors, at))
        .collect();
    let mut areas = Vec::new();
    for index in 0..AREA_SLOTS {
        let area = table + u32::from(index) * AREA_SIZE;
        if ram.read_u32(area + AREA_SCENE)? == 0 {
            continue;
        }
        let placed = placed_arrivals(ram, ram.read_u32(area + AREA_PLACED_OBJECTS)?, &behaviors)?;
        let first = ram.read_u32(area + AREA_WARP_NODES)?;
        let nodes = warp_nodes(ram, first, area == current, &placed)?;
        let instant = instant_warps(
            ram,
            ram.read_u32(area + AREA_INSTANT_WARPS)?,
            area == current,
        )?;
        areas.push(Area {
            index,
            nodes,
            instant,
        });
    }
    Ok(areas)
}

/// An area's instant warps, from the four at `first`: those the level set, which have an id.
/// The loaded area's are placed at their floors, which are read only if it has any.
fn instant_warps<M: ProcessMemory>(
    ram: &N64Ram<'_, M>,
    first: u32,
    is_loaded: bool,
) -> io::Result<Vec<InstantWarp>> {
    let mut records = [0; INSTANT_WARP_SIZE * INSTANT_WARPS];
    let length = u32::try_from(records.len()).unwrap_or(u32::MAX);
    let Some(first) = ram_range(first, length) else {
        return Ok(Vec::new());
    };
    ram.read(first, &mut records)?;
    let records = records.as_chunks::<INSTANT_WARP_SIZE>().0;
    let is_set = |record: &[u8; INSTANT_WARP_SIZE]| record.first().is_some_and(|&id| id != 0);
    let floors = if is_loaded && records.iter().any(is_set) {
        instant_warp_floors(ram)?
    } else {
        [None; INSTANT_WARPS]
    };
    Ok(records
        .iter()
        .zip(floors)
        .filter(|(record, _)| is_set(record))
        .map(|(record, position)| InstantWarp {
            to_area: record.get(1).copied().unwrap_or_default(),
            shift: [half(record, 2), half(record, 4), half(record, 6)],
            position,
        })
        .collect())
}

/// The warp nodes an area's placed objects, from `first`, are for: the second byte of the
/// parameters of each whose behavior is one of `behaviors`, those Mario arrives by.
fn placed_arrivals<M: ProcessMemory>(
    ram: &N64Ram<'_, M>,
    first: u32,
    behaviors: &[u32],
) -> io::Result<Vec<u8>> {
    // A placed object's record as far as its last field read here.
    let placed = |value| ram_range(value, through(PLACED_NEXT));
    let mut nodes = Vec::new();
    let mut next = placed(first);
    let mut looked_at = 0;
    while let Some(at) = next
        && looked_at < PLACED_MOST
    {
        looked_at += 1;
        if behaviors.contains(&ram.read_u32(at + PLACED_BEHAVIOR)?) {
            let [_, node, ..] = ram.read_u32(at + PLACED_PARAMETERS)?.to_be_bytes();
            nodes.push(node);
        }
        next = placed(ram.read_u32(at + PLACED_NEXT)?);
    }
    Ok(nodes)
}

fn warp_nodes<M: ProcessMemory>(
    ram: &N64Ram<'_, M>,
    first: u32,
    is_loaded: bool,
    placed: &[u8],
) -> io::Result<Vec<WarpNode>> {
    let node = |value| ram_range(value, u32::try_from(WARP_NODE_SIZE).unwrap_or(u32::MAX));
    let mut nodes = Vec::new();
    let mut next = node(first);
    while let Some(at) = next
        && nodes.len() < WARP_NODES_MOST
    {
        let mut record = [0; WARP_NODE_SIZE];
        ram.read(at, &mut record)?;
        let [id, to_level, to_area, to_node, ..] = record;
        // A node's level carries the flag of a checkpoint in its top bit.
        let to_level = to_level & !WARP_CHECKPOINT;
        let object = word(&record, 4);
        let position = if is_loaded && is_live_object(ram, object)? {
            let mut pos = [0; 12];
            ram.read(object + OBJECT_POS, &mut pos)?;
            Some([float(&pos, 0), float(&pos, 4), float(&pos, 8)])
        } else {
            None
        };
        nodes.push(WarpNode {
            id,
            to_level,
            to_area,
            to_node,
            position,
            arrives: if is_loaded {
                position.is_some()
            } else {
                placed.contains(&id)
            },
        });
        next = node(word(&record, 8));
    }
    Ok(nodes)
}

/// Writes the upper half of the word at `address`, and only that: the game keeps another
/// variable in the lower half, which it may change meanwhile.
fn write_upper_half<M: ProcessMemory>(
    ram: &N64Ram<'_, M>,
    address: u32,
    value: u16,
) -> io::Result<()> {
    ram.write_in_word(address, &value.to_be_bytes())
}

/// Has the game start `level` afresh, as it starts one from the file select: Mario where the
/// level's script puts him, in the area it names. No warp node is needed, which a level the
/// game has not loaded cannot be asked about.
///
/// # Errors
/// Fails if the game's memory cannot be written.
pub fn start_level<M: ProcessMemory>(ram: &N64Ram<'_, M>, level: i16) -> io::Result<()> {
    ram.write(WARP_DEST, &[WARP_TYPE_NOT_WARPING, 0, 0, 0, 0, 0, 0, 0])?;
    write_upper_half(ram, LEVEL_TO_START_WORD, level.cast_unsigned())?;
    write_upper_half(ram, PLAY_MODE_WORD, PLAY_MODE_CHANGE_LEVEL)
}

/// Has the game take Mario to warp node `node` of `area` of `level`, which must be a node that
/// area has: one it lacks stops the game.
///
/// The play mode is written first. A frame that begins in the normal mode with a warp already
/// set (`warp_area`, the first thing it does) puts Mario at that node of the area he is in, as
/// for a warp within it: where the area lacks the node the game stops, and where it has it the
/// warp is used up there and the mode written next waits for one that never comes, the game
/// held between areas. In the change of level's mode with no warp set, a frame only waits.
///
/// # Errors
/// Fails if the game's memory cannot be written.
pub fn warp<M: ProcessMemory>(
    ram: &N64Ram<'_, M>,
    level: u8,
    area: u8,
    node: u8,
) -> io::Result<()> {
    write_upper_half(ram, PLAY_MODE_WORD, PLAY_MODE_CHANGE_LEVEL)?;
    ram.write(
        WARP_DEST,
        &[WARP_TYPE_CHANGE_LEVEL, level, area, node, 0, 0, 0, 0],
    )
}
