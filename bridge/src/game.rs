//! The game's own state, outside the mailbox: Mario, the camera, the level and its areas with
//! their warps, the objects it runs, its floors, its picture, and the variables a warp is
//! started with. For bots (`bots`) and the bridge's travel (`travel`), which see and move the
//! local Mario, and the minimap, which draws the floors.
//!
//! Every place here is the game's own, kept where vanilla Super Mario 64 keeps it, and the same
//! in every version of B3313 this program plays: the test scripts read and write them in all
//! three (`scripts/game_state.py`), and `TrollEngine/trollfinity.asm` names them. What the game
//! keeps behind a pointer is read only once the pointer is checked to be into RAM.

mod surfaces;
#[cfg(test)]
mod tests;
mod things;
mod warps;

pub use surfaces::{Surface, floor_under, safe_floor_under, standing_place, static_surfaces};
pub use things::{StarGrab, TakenStar, Thing, ThingKind, star_grab, things};
pub use warps::{Area, InstantWarp, WarpNode, areas, start_level, warp};

use crate::ram::{N64Ram, ProcessMemory};
use std::io;

/// `gMarioStates[0]`, the local Mario, and the places in it that are read here.
const MARIO_STATE: u32 = 0x8033_B170;
const MARIO_STATE_SIZE: usize = 0xB0;
const MARIO_ACTION: usize = 0x0C;
const MARIO_ACTION_ADDRESS: u32 = MARIO_STATE + 0x0C;
const MARIO_FACE_YAW: usize = 0x2E;
const MARIO_POS: usize = 0x3C;
const MARIO_POS_ADDRESS: u32 = MARIO_STATE + 0x3C;
const MARIO_VEL: usize = 0x48;
const MARIO_FORWARD_VEL: usize = 0x54;
/// The surface he stands on or is over, a pointer, and its height where he is.
const MARIO_FLOOR: usize = 0x68;
const MARIO_FLOOR_HEIGHT: usize = 0x70;
/// `usedObj`: the object Mario last used, which a star he touches is as he takes it.
const MARIO_USED_OBJECT: u32 = MARIO_STATE + 0x80;
const MARIO_AREA: usize = 0x90;
const MARIO_COINS: usize = 0xA8;
const MARIO_STARS: usize = 0xAA;
/// The word that holds his keys, his lives and his health, in that order.
const MARIO_KEYS_WORD: u32 = MARIO_STATE + 0xAC;
const MARIO_LIVES: usize = 0xAD;
const MARIO_HEALTH: usize = 0xAE;
/// A full power meter: eight wedges of 0x100, and the part of one the game starts him with.
pub const FULL_HEALTH: i16 = 0x880;
/// `gMarioObject`, a pointer to the object that is the local Mario.
const MARIO_OBJECT_POINTER: u32 = 0x8036_1158;
/// `struct Camera`: its `yaw` is the half-word after two bytes of modes. It is the angle from
/// what the camera looks at to the camera, which the game turns the stick by.
const AREA_CAMERA: u32 = 0x24;
const CAMERA_YAW_WORD: u32 = 0x00;
/// `gCurrLevelNum`, an s16 in the upper half of its word, and `gCurrAreaIndex`, an s16 in the
/// lower half of its.
const LEVEL_WORD: u32 = 0x8032_DDF8;
const AREA_WORD: u32 = 0x8033_BAC8;
/// `gAreas`, which B3313 points at a table of its own with room for sixteen areas, from area
/// 0; and `gCurrentArea`, the one loaded.
const AREAS_POINTER: u32 = 0x8032_DDC8;
const CURRENT_AREA_POINTER: u32 = 0x8032_DDCC;
pub const AREA_SLOTS: u8 = 16;
const AREA_SIZE: u32 = 0x3C;
/// In `struct Area`: the scene, which only an area the level has has, and the warp nodes.
const AREA_SCENE: u32 = 0x04;
const AREA_WARP_NODES: u32 = 0x14;
/// In `struct Area`: its instant warps, four of `{u8 id, area; s16 displacement[3]}`, one for
/// each of the surface types from `SURFACE_INSTANT_WARP_1B` on, or no address.
const AREA_INSTANT_WARPS: u32 = 0x1C;
const INSTANT_WARP_SIZE: usize = 8;
const INSTANT_WARPS: usize = 4;
const FIRST_INSTANT_WARP_SURFACE: i16 = 0x1B;
/// In `struct Area`: the objects the level places in it (`objectSpawnInfos`), a list.
const AREA_PLACED_OBJECTS: u32 = 0x20;
/// `struct SpawnInfo`, one placed object: its behavior parameters, whose second byte names
/// the warp node it is for, its behavior, as the segmented address the level script gave, and
/// the next one.
const PLACED_PARAMETERS: u32 = 0x10;
const PLACED_BEHAVIOR: u32 = 0x14;
const PLACED_NEXT: u32 = 0x1C;
/// No area places more objects than this; a list longer is not one the game made.
const PLACED_MOST: usize = 1024;
/// `sWarpBhvSpawnTable`: the behaviors, as segmented addresses, of the objects Mario arrives
/// by, a door, a pipe or a place in the air. `load_obj_warp_nodes` gives a node its object
/// from these alone; the same place in every version found so far.
const ARRIVAL_BEHAVIORS: u32 = 0x8032_DDFC;
const ARRIVAL_BEHAVIOR_COUNT: usize = 20;
/// `struct ObjectWarpNode`: the node, `{id, destLevel, destArea, destNode}`, its object, and
/// the next node.
const WARP_NODE_SIZE: usize = 12;
/// `WARP_CHECKPOINT`, which a level script adds to a node's level.
const WARP_CHECKPOINT: u8 = 0x80;
/// No area has more nodes than this; a list longer is not one the game made.
const WARP_NODES_MOST: usize = 64;
/// An object's `oPosX`, `oPosY` and `oPosZ`, and its `activeFlags`, of which bit 0 is in use.
const OBJECT_POS: u32 = 0xA0;
const OBJECT_ACTIVE_FLAGS_WORD: u32 = 0x74;
/// An object's `oFaceAngleYaw`, an angle kept in a word; its `oInteractType`, what Mario can
/// do with it; its `oBehParams`; and its behavior, the script's address in RAM.
const OBJECT_FACE_YAW: u32 = 0xD4;
const OBJECT_INTERACTION: u32 = 0x130;
const OBJECT_PARAMETERS: u32 = 0x188;
const OBJECT_BEHAVIOR: u32 = 0x20C;
/// The object pool, where every object the game runs lives.
const OBJECT_POOL: u32 = 0x8033_D488;
const OBJECT_SIZE: u32 = 0x260;
pub(crate) const OBJECT_POOL_SLOTS: u32 = 240;
/// `sSegmentTable`, where each segment is loaded, as an address without its top bit; the
/// segment of the game's behavior scripts; and more than the scripts in it take.
const SEGMENT_TABLE: u32 = 0x8033_B400;
const BEHAVIOR_SEGMENT: u32 = 0x13;
const BEHAVIOR_SEGMENT_SIZE: u32 = 0x0001_0000;
/// `oInteractType`'s bits (`interaction.h`): what touching an object does.
const INTERACT_GRABBABLE: u32 = 1 << 1;
const INTERACT_DOOR: u32 = 1 << 2;
const INTERACT_COIN: u32 = 1 << 4;
const INTERACT_CAP: u32 = 1 << 5;
const INTERACT_POLE: u32 = 1 << 6;
const INTERACT_BREAKABLE: u32 = 1 << 9;
const INTERACT_WARP_DOOR: u32 = 1 << 11;
const INTERACT_STAR_OR_KEY: u32 = 1 << 12;
const INTERACT_WARP: u32 = 1 << 13;
const INTERACT_CANNON_BASE: u32 = 1 << 14;
const INTERACT_TEXT: u32 = 1 << 23;
const INTERACT_BBH_ENTRANCE: u32 = 1 << 27;
/// Those that hurt Mario, push him or are fought: damage, a Koopa, strong wind, an enemy
/// bounced on, a bully, a flame, Mr. Blizzard, one hit from below, a tornado, a whirlpool, a
/// clam or Bubba, a Snufit's bullet and a shock.
const INTERACT_HAZARDS: u32 = 1 << 3
    | 1 << 7
    | 1 << 10
    | 1 << 15
    | 1 << 17
    | 1 << 18
    | 1 << 20
    | 1 << 21
    | 1 << 22
    | 1 << 24
    | 1 << 25
    | 1 << 26
    | 1 << 28
    | 1 << 29;
/// `sRenderedFramebuffer`, which of the game's three framebuffers it last finished drawing, a
/// u16 in the upper half of its word; and `gPhysicalFramebuffers`, where each is, as an
/// address without its top bit.
const RENDERED_FRAMEBUFFER_WORD: u32 = 0x8032_D5D8;
const FRAMEBUFFER_POINTERS: u32 = 0x8033_B050;
const FRAMEBUFFERS: u32 = 3;
/// The game's picture: 320 by 240 pixels of 16 bits, five each of red, green and blue.
pub const FRAME_WIDTH: usize = 320;
pub const FRAME_HEIGHT: usize = 240;
/// `sWarpDest`: `{u8 type, levelNum, areaIdx, nodeId; u32 arg}`.
const WARP_DEST: u32 = 0x8033_B248;
const WARP_TYPE_NOT_WARPING: u8 = 0;
const WARP_TYPE_CHANGE_LEVEL: u8 = 1;
/// The level the game starts afresh when no warp is under way (`D_80339EE0` in the engine's
/// names), an s16 in the upper half of its word; `sDelayedWarpOp`, the lower half, is left as
/// it is.
const LEVEL_TO_START_WORD: u32 = 0x8033_B250;
/// `sCurrPlayMode`, an s16 in the upper half of its word, and the mode that acts on a warp.
const PLAY_MODE_WORD: u32 = 0x8033_B238;
const PLAY_MODE_CHANGE_LEVEL: u16 = 4;
/// The mode of a game paused, its pause menu up.
const PLAY_MODE_PAUSED: u16 = 2;
/// The node a painting enters a course by, which most of B3313's areas have.
pub const PAINTING_ENTRY_NODE: u8 = 0x0A;
/// Mario's action flags: in the air, and in water; and the bits that say which group of
/// actions his is in.
/// Mario's actions as he takes a star or a key, by `sm64.h`: falling after the grab, and the
/// dance that sends him out of the level. Both were seen as A2AE's Mario took a star in
/// 10-1 (`HANDOFF.md`); the dance that leaves him in the level and the one in water are
/// vanilla's and were not seen.
const STAR_GRAB_ACTIONS: [u32; 4] = [
    0x0000_1904, // ACT_FALL_AFTER_STAR_GRAB
    0x0000_1302, // ACT_STAR_DANCE_EXIT
    0x0000_1307, // ACT_STAR_DANCE_NO_EXIT
    0x0000_3303, // ACT_STAR_DANCE_WATER
];
const ACTION_AIR: u32 = 0x0000_0800;
const ACTION_SWIMMING: u32 = 0x0000_2000;
const ACTION_GROUP_MASK: u32 = 0x0000_01C0;
/// `sSurfacePool`, a pointer to the surfaces the game collides with, and `gNumStaticSurfaces`,
/// how many of them, from the first, are the loaded area's own: the rest are objects', made
/// again each frame. B3313 keeps the pool in the expansion pak's half of RAM.
const SURFACE_POOL_POINTER: u32 = 0x8038_EE9C;
const STATIC_SURFACES: u32 = 0x8036_1178;
/// `struct Surface`, 0x30 bytes, which the versions lay out in two orders.
const SURFACE_SIZE: usize = 0x30;
/// More surfaces than any area has: 6-1 has 3,175. A count above it is not one the game made.
const STATIC_SURFACES_MOST: u32 = 20_000;
/// How many surfaces, from the first, are looked at to tell the order: each must have a normal
/// of length 1 in it.
const SURFACES_TOLD_BY: usize = 32;

/// The local Mario as the game has him now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mario {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub forward_speed: f32,
    /// The way he faces, in the game's angle units: 0 is toward +Z, 0x4000 toward +X.
    pub yaw: i16,
    pub action: u32,
    /// In 256ths of a wedge of his power meter: 0x880 is full.
    pub health: i16,
    pub coins: i16,
    pub stars: i16,
    pub lives: i8,
    /// The camera's angle, as the game turns the stick by: from what it looks at to itself.
    /// None while the game has no camera to tell of.
    pub camera_yaw: Option<i16>,
    /// The floor he stands on or is over; None while the game has found none.
    pub floor: Option<Floor>,
}

/// The floor under Mario.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Floor {
    /// Its height where he is.
    pub height: f32,
    /// Its surface type, as `surface_terrains.h` numbers them: 0 is plain ground.
    pub surface: i16,
}

impl Floor {
    /// What the floor does to Mario, in a word or two, for the kinds a bot must know of.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self.surface {
            0x01 => "lava",
            0x0A => "death plane",
            0x1B..=0x1E => "instant warp",
            0x21..=0x27 | 0x2D => "quicksand",
            0x2F | 0x32 | 0xFD => "warp",
            0x38 => "wind over a pit",
            0x13 | 0x14 | 0x2A | 0x2E | 0x35 | 0x36 => "slippery",
            _ => "ground",
        }
    }

    /// Whether Mario dies for being over it: a death plane kills him well above it, and
    /// lethal quicksand as he lands.
    #[must_use]
    pub const fn is_deadly(&self) -> bool {
        matches!(self.surface, 0x0A | 0x23 | 0x2D | 0x38)
    }
}

impl Mario {
    #[must_use]
    pub const fn is_in_air(&self) -> bool {
        self.action & ACTION_AIR != 0
    }

    #[must_use]
    pub const fn is_swimming(&self) -> bool {
        self.action & ACTION_SWIMMING != 0
    }

    /// Which of the game's groups of actions his is in, by the name `sm64.h` gives the group:
    /// what he is doing, roughly, without the few hundred actions' own names. A cutscene is
    /// any action the game plays out by itself: reading a sign, a door opening, dying.
    #[must_use]
    pub const fn group(&self) -> &'static str {
        match self.action & ACTION_GROUP_MASK {
            0x000 => "stationary",
            0x040 => "moving",
            0x080 => "airborne",
            0x0C0 => "submerged",
            0x100 => "cutscene",
            0x140 => "automatic",
            _ => "object",
        }
    }
}

/// `value` as the address of `length` bytes of RAM, which begin at a word, or None. A pointer
/// the game left is read from only through this: one that is garbage, as between two areas,
/// is nothing there, where a read past RAM's end would be an error and end the session's turn.
const fn ram_range(value: u32, length: u32) -> Option<u32> {
    if value.is_multiple_of(4) && crate::ram::ram_offset(value, length).is_some() {
        Some(value)
    } else {
        None
    }
}

/// `value` as an address into RAM that a word may be read at, or None.
const fn ram_pointer(value: u32) -> Option<u32> {
    ram_range(value, 4)
}

/// The bytes a record reaching `last`, a word's offset, has: as far as that word's end.
const fn through(last: u32) -> u32 {
    last + 4
}

fn float(bytes: &[u8], at: usize) -> f32 {
    bytes
        .get(at..at + 4)
        .and_then(|word| word.try_into().ok())
        .map_or(f32::NAN, f32::from_be_bytes)
}

fn half(bytes: &[u8], at: usize) -> i16 {
    bytes
        .get(at..at + 2)
        .and_then(|word| word.try_into().ok())
        .map_or(0, i16::from_be_bytes)
}

fn word(bytes: &[u8], at: usize) -> u32 {
    bytes
        .get(at..at + 4)
        .and_then(|word| word.try_into().ok())
        .map_or(0, u32::from_be_bytes)
}

/// The level and area the game is in. The level is not one until the game has loaded one.
///
/// # Errors
/// Fails if the game's memory cannot be read.
pub fn place<M: ProcessMemory>(ram: &N64Ram<'_, M>) -> io::Result<(i16, u8)> {
    let [level_high, level_low, ..] = ram.read_u32(LEVEL_WORD)?.to_be_bytes();
    let [.., area_high, area_low] = ram.read_u32(AREA_WORD)?.to_be_bytes();
    let area = i16::from_be_bytes([area_high, area_low]);
    Ok((
        i16::from_be_bytes([level_high, level_low]),
        u8::try_from(area).unwrap_or(u8::MAX),
    ))
}

/// Whether the game is paused, its pause menu up.
///
/// # Errors
/// Fails if the game's memory cannot be read.
pub fn is_paused<M: ProcessMemory>(ram: &N64Ram<'_, M>) -> io::Result<bool> {
    let [high, low, ..] = ram.read_u32(PLAY_MODE_WORD)?.to_be_bytes();
    Ok(u16::from_be_bytes([high, low]) == PLAY_MODE_PAUSED)
}

/// The local Mario.
///
/// # Errors
/// Fails if the game's memory cannot be read.
pub fn mario<M: ProcessMemory>(ram: &N64Ram<'_, M>) -> io::Result<Mario> {
    let mut state = [0; MARIO_STATE_SIZE];
    ram.read(MARIO_STATE, &mut state)?;
    let vector = |at: usize| {
        [
            float(&state, at),
            float(&state, at + 4),
            float(&state, at + 8),
        ]
    };
    let camera_yaw = match ram_range(word(&state, MARIO_AREA), through(AREA_CAMERA)) {
        Some(area) => camera_yaw(ram, area)?,
        None => None,
    };
    let floor = match ram_pointer(word(&state, MARIO_FLOOR)) {
        // A surface's type is the half-word it begins with, in either order a version keeps.
        Some(surface) => {
            let [high, low, ..] = ram.read_u32(surface)?.to_be_bytes();
            Some(Floor {
                height: float(&state, MARIO_FLOOR_HEIGHT),
                surface: i16::from_be_bytes([high, low]),
            })
        }
        None => None,
    };
    Ok(Mario {
        position: vector(MARIO_POS),
        velocity: vector(MARIO_VEL),
        forward_speed: float(&state, MARIO_FORWARD_VEL),
        yaw: half(&state, MARIO_FACE_YAW),
        action: word(&state, MARIO_ACTION),
        health: half(&state, MARIO_HEALTH),
        coins: half(&state, MARIO_COINS),
        stars: half(&state, MARIO_STARS),
        lives: state
            .get(MARIO_LIVES)
            .map_or(0, |&lives| i8::from_be_bytes([lives])),
        camera_yaw,
        floor,
    })
}

/// The local Mario's lives and health, as the game keeps them now: one read, as each state the
/// bridge sends carries them.
///
/// # Errors
/// Fails if the game's memory cannot be read.
pub fn lives_and_health<M: ProcessMemory>(ram: &N64Ram<'_, M>) -> io::Result<(i8, i16)> {
    let [_, lives, high, low] = ram.read_u32(MARIO_KEYS_WORD)?.to_be_bytes();
    Ok((i8::from_be_bytes([lives]), i16::from_be_bytes([high, low])))
}

/// Fills the local Mario's power meter, and gives him `lives` lives if a number is given. One
/// already dying goes on dying: the game has left his health behind by then.
///
/// # Errors
/// Fails if the game's memory cannot be read or written.
pub fn heal<M: ProcessMemory>(ram: &N64Ram<'_, M>, lives: Option<i8>) -> io::Result<()> {
    // The word's first byte is the keys Mario holds, which the game may change meanwhile:
    // only the lives and the health are written.
    if let Some(lives) = lives {
        ram.write_in_word(MARIO_KEYS_WORD + 1, &lives.to_be_bytes())?;
    }
    ram.write_in_word(MARIO_KEYS_WORD + 2, &FULL_HEALTH.to_be_bytes())
}

fn camera_yaw<M: ProcessMemory>(ram: &N64Ram<'_, M>, area: u32) -> io::Result<Option<i16>> {
    let camera = ram.read_u32(area + AREA_CAMERA)?;
    let Some(camera) = ram_range(camera, through(CAMERA_YAW_WORD)) else {
        return Ok(None);
    };
    let [.., high, low] = ram.read_u32(camera + CAMERA_YAW_WORD)?.to_be_bytes();
    Ok(Some(i16::from_be_bytes([high, low])))
}

/// The picture the game last finished drawing, as its pixels' red, green and blue from the
/// top left, `FRAME_WIDTH` by `FRAME_HEIGHT`. None if the game names no framebuffer, or the
/// one it names is all black: an emulator whose renderer draws only on the graphics card
/// leaves the game's own framebuffers empty, and the game's own picture is black for a moment
/// as it fades between two areas.
///
/// # Errors
/// Fails if the game's memory cannot be read.
pub fn frame<M: ProcessMemory>(ram: &N64Ram<'_, M>) -> io::Result<Option<Vec<u8>>> {
    let [high, low, ..] = ram.read_u32(RENDERED_FRAMEBUFFER_WORD)?.to_be_bytes();
    let index = u32::from(u16::from_be_bytes([high, low]));
    if index >= FRAMEBUFFERS {
        return Ok(None);
    }
    let mut pixels = vec![0; FRAME_WIDTH * FRAME_HEIGHT * 2];
    let buffer = ram.read_u32(FRAMEBUFFER_POINTERS + 4 * index)? | 0x8000_0000;
    let size = u32::try_from(pixels.len()).unwrap_or(u32::MAX);
    let Some(buffer) = ram_range(buffer, size) else {
        return Ok(None);
    };
    ram.read(buffer, &mut pixels)?;
    if pixels.iter().all(|&byte| byte == 0) {
        return Ok(None);
    }
    // Five bits of each color, spread over eight by repeating their top three below them.
    let full = |five: u16| {
        let five = u8::try_from(five & 0x1F).unwrap_or_default();
        five << 3 | five >> 2
    };
    Ok(Some(
        pixels
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|pixel| {
                let pixel = u16::from_be_bytes(*pixel);
                [full(pixel >> 11), full(pixel >> 6), full(pixel >> 1)]
            })
            .collect(),
    ))
}

/// A place the game can hold a Mario at: a number, and within `FARTHEST` of the origin, along
/// every axis. The game makes whole numbers of a Mario's place, as for a name tag's on its
/// screen, and on its processor a float too large for that conversion stops the game. Another
/// player's place is their own bridge's word, which may be anything, so none is given to the
/// game but as one of these.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GamePosition([f32; 3]);

impl GamePosition {
    /// Super Mario 64's levels end at 8192 units, and B3313's scaled ones not many times
    /// farther, so this is far beyond any level.
    const FARTHEST: f32 = 1.0e6;

    #[must_use]
    pub fn new(position: [f32; 3]) -> Option<Self> {
        // What is not a number is within nothing.
        let is_within = |along: &f32| along.abs() <= Self::FARTHEST;
        position.iter().all(is_within).then_some(Self(position))
    }

    #[must_use]
    pub const fn get(self) -> [f32; 3] {
        self.0
    }
}

/// Puts the local Mario at `position`, from where he falls to the floor below it.
///
/// # Errors
/// Fails if the game's memory cannot be written.
pub fn teleport<M: ProcessMemory>(ram: &N64Ram<'_, M>, position: GamePosition) -> io::Result<()> {
    let mut bytes = [0; 12];
    for (slot, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(position.get()) {
        slot.copy_from_slice(&value.to_be_bytes());
    }
    ram.write(MARIO_POS_ADDRESS, &bytes)
}

/// The game's state as the tests of what reads it set it up in a fake process.
#[cfg(test)]
pub(crate) mod testing {
    use super::{
        AREA_WORD, INTERACT_STAR_OR_KEY, LEVEL_WORD, MARIO_ACTION_ADDRESS, MARIO_USED_OBJECT,
        OBJECT_ACTIVE_FLAGS_WORD, OBJECT_INTERACTION, OBJECT_PARAMETERS, OBJECT_POOL, OBJECT_POS,
        OBJECT_SIZE,
    };
    use crate::ram::N64Ram;
    use crate::ram::testing::FakeProcess;
    use std::io;

    /// Where the fake's RAM begins in its process, and how much of it there is: all of it.
    pub const BASE: usize = 0x1000;
    pub const RAM_BYTES: usize = 0x0080_0000;

    pub fn write(ram: &N64Ram<'_, FakeProcess>, address: u32, value: u32) -> io::Result<()> {
        ram.write(address, &value.to_be_bytes())
    }

    /// The level and area the game keeps, as it changes them while an area loads.
    pub fn put_place(ram: &N64Ram<'_, FakeProcess>, level: i16, area: u8) -> io::Result<()> {
        let [high, low] = level.to_be_bytes();
        write(ram, LEVEL_WORD, u32::from_be_bytes([high, low, 0, 0]))?;
        write(ram, AREA_WORD, u32::from(area))
    }

    /// The pool's object in `slot` as a star with `parameters` at `position`, in use or, as
    /// once Mario has taken it, not.
    pub fn put_star(
        ram: &N64Ram<'_, FakeProcess>,
        slot: u32,
        (parameters, position): (u32, [f32; 3]),
        in_use: bool,
    ) -> io::Result<u32> {
        let object = OBJECT_POOL + slot * OBJECT_SIZE;
        write(
            ram,
            object + OBJECT_ACTIVE_FLAGS_WORD,
            u32::from(in_use) << 16,
        )?;
        write(ram, object + OBJECT_INTERACTION, INTERACT_STAR_OR_KEY)?;
        write(ram, object + OBJECT_PARAMETERS, parameters)?;
        let place: Vec<u8> = position
            .iter()
            .flat_map(|along| along.to_be_bytes())
            .collect();
        ram.write(object + OBJECT_POS, &place)?;
        Ok(object)
    }

    /// The object in `slot` given over to something that is no star, as the game does with a
    /// taken star's slot after a while.
    pub fn clear_object(ram: &N64Ram<'_, FakeProcess>, slot: u32) -> io::Result<()> {
        let object = OBJECT_POOL + slot * OBJECT_SIZE;
        write(ram, object + OBJECT_INTERACTION, 0)?;
        write(ram, object + OBJECT_PARAMETERS, 0)
    }

    /// Mario doing `action`, having last used `used`.
    pub fn put_mario(ram: &N64Ram<'_, FakeProcess>, action: u32, used: u32) -> io::Result<()> {
        write(ram, MARIO_ACTION_ADDRESS, action)?;
        write(ram, MARIO_USED_OBJECT, used)
    }
}
