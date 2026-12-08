//! The game's own state, outside the mailbox: Mario, the camera, the level and its areas with
//! their warps, the objects it runs, its floors, its picture, and the variables a warp is
//! started with. For bots (`bots`) and the bridge's travel (`travel`), which see and move the
//! local Mario, and the minimap, which draws the floors.
//!
//! Every place here is the game's own, kept where vanilla Super Mario 64 keeps it, and the same
//! in every version of B3313 this program plays: the test scripts read and write them in all
//! three (`scripts/game_state.py`), and `TrollEngine/trollfinity.asm` names them. What the game
//! keeps behind a pointer is read only once the pointer is checked to be into RAM.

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
const OBJECT_POOL_SLOTS: u32 = 240;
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

/// Where `struct Surface` keeps the corners and the normal. Read from running games: A2AE's
/// engine has the order of `TrollEngine/DecompHeaders/include/types.h`, and the 1.0.2 ROMs,
/// both, vanilla's; in each, every normal of an area had a length of 1 in its order and none
/// in the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SurfaceOrder {
    /// The corners `[x, y, z]` one after another at 0x0A, the normal at 0x1C.
    Vanilla,
    /// The corners' heights at 0x06, x at 0x20 and z at 0x26, the normal at 0x10.
    Regrouped,
}

impl SurfaceOrder {
    fn normal_at(self) -> usize {
        match self {
            Self::Vanilla => 0x1C,
            Self::Regrouped => 0x10,
        }
    }

    fn read(self, surface: &[u8]) -> Surface {
        let at = |field: usize| f32::from(half(surface, field));
        let corner = |index: usize| match self {
            Self::Vanilla => {
                let first = 0x0A + 6 * index;
                [at(first), at(first + 2), at(first + 4)]
            }
            Self::Regrouped => [
                at(0x20 + 2 * index),
                at(0x06 + 2 * index),
                at(0x26 + 2 * index),
            ],
        };
        Surface {
            corners: [corner(0), corner(1), corner(2)],
            normal_y: float(surface, self.normal_at() + 4),
            // The type is the half-word a surface begins with, in either order.
            kind: half(surface, 0),
        }
    }

    /// Whether `surface`'s normal has a length of 1 when read in this order.
    fn fits(self, surface: &[u8]) -> bool {
        let normal = self.normal_at();
        let length = [0, 4, 8]
            .map(|axis| float(surface, normal + axis))
            .iter()
            .map(|value| value * value)
            .sum::<f32>();
        (length - 1.0).abs() < 0.01
    }

    /// The order the first of `surfaces` are in, or None if neither fits them all.
    fn of(surfaces: &[[u8; SURFACE_SIZE]]) -> Option<Self> {
        let sample = surfaces.get(..SURFACES_TOLD_BY).unwrap_or(surfaces);
        [Self::Vanilla, Self::Regrouped]
            .into_iter()
            .find(|order| sample.iter().all(|surface| order.fits(surface)))
    }
}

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

/// One triangle of the loaded area that Mario collides with: a floor, a wall or a ceiling, as
/// the up part of its normal tells.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surface {
    /// Its corners, as `[x, y, z]`.
    pub corners: [[f32; 3]; 3],
    /// How much it faces up: 1 for a level floor, about 0 for a wall, below 0 for a ceiling.
    pub normal_y: f32,
    /// Its surface type, as `surface_terrains.h` numbers them: 0 is plain ground.
    pub kind: i16,
}

/// A surface that faces up more than this is a floor, as the game itself sorts them.
const FLOOR_NORMAL: f32 = 0.01;
/// How far above a point a floor may be and still be the floor under it, as in the game's own
/// search for one.
const FLOOR_REACH_ABOVE: f32 = 78.0;

/// The floor under `point` among `surfaces`, an area's own: the highest that is not above
/// it. None over nothing at all, where the game would have Mario die. The floors that objects
/// carry, as a lift does, are not among an area's own.
#[must_use]
pub fn floor_under(surfaces: &[Surface], point: [f32; 3]) -> Option<Floor> {
    let [x, y, z] = point;
    surfaces
        .iter()
        .filter(|surface| surface.normal_y > FLOOR_NORMAL)
        .filter_map(|surface| {
            Some(Floor {
                height: height_at(surface, x, z)?,
                surface: surface.kind,
            })
        })
        .filter(|floor| floor.height <= y + FLOOR_REACH_ABOVE)
        .max_by(|one, other| one.height.total_cmp(&other.height))
}

/// The floor under `point` that Mario can be put over and live: none over nothing, and none
/// over a floor that kills.
#[must_use]
pub fn safe_floor_under(surfaces: &[Surface], point: [f32; 3]) -> Option<Floor> {
    floor_under(surfaces, point).filter(|floor| !floor.is_deadly())
}

/// How far in front of something Mario is put to be beside it, and how far above its own
/// place a floor may be and still be the one it is on.
const BESIDE: f32 = 200.0;
const BESIDE_REACH: f32 = 100.0;

/// Where Mario can stand beside something at `at` that faces `facing`: on the floor in front
/// of it, or else behind it, or else on its very spot, the first of those that has a floor
/// he can live on. Something that faces no way, as the place he arrives by a warp, has only
/// its spot. None if there is no such floor at all.
#[must_use]
pub fn standing_place(surfaces: &[Surface], at: [f32; 3], facing: Option<i16>) -> Option<[f32; 3]> {
    let beside = |sign: f32| {
        let angle = f32::from(facing?) * std::f32::consts::TAU / 65536.0;
        let ahead = sign * BESIDE;
        Some([
            at[0] + ahead * angle.sin(),
            at[1],
            at[2] + ahead * angle.cos(),
        ])
    };
    [beside(1.0), beside(-1.0), Some(at)]
        .into_iter()
        .flatten()
        .find_map(|[x, y, z]| {
            let floor = safe_floor_under(surfaces, [x, y + BESIDE_REACH, z])?;
            Some([x, floor.height, z])
        })
}

/// The height of `surface` at `x` and `z`, if they are over it, seen from above: its corners'
/// heights, weighed by how near each is.
fn height_at(surface: &Surface, x: f32, z: f32) -> Option<f32> {
    let [[x1, y1, z1], [x2, y2, z2], [x3, y3, z3]] = surface.corners;
    let whole = (z2 - z3) * (x1 - x3) + (x3 - x2) * (z1 - z3);
    if whole == 0.0 {
        return None;
    }
    let first = ((z2 - z3) * (x - x3) + (x3 - x2) * (z - z3)) / whole;
    let second = ((z3 - z1) * (x - x3) + (x1 - x3) * (z - z3)) / whole;
    let third = 1.0 - first - second;
    (first >= 0.0 && second >= 0.0 && third >= 0.0).then_some(first * y1 + second * y2 + third * y3)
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

/// What Mario can do with an object, as far as a bot need tell them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThingKind {
    Door,
    Warp,
    Star,
    Sign,
    Coin,
    Pole,
    Cannon,
    Cap,
    Grabbable,
    Breakable,
    Hazard,
    Other,
}

impl ThingKind {
    pub const ALL: [Self; 12] = [
        Self::Door,
        Self::Warp,
        Self::Star,
        Self::Sign,
        Self::Coin,
        Self::Pole,
        Self::Cannon,
        Self::Cap,
        Self::Grabbable,
        Self::Breakable,
        Self::Hazard,
        Self::Other,
    ];

    /// The kind's name, as a bot is told it and asks by it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Door => "door",
            Self::Warp => "warp",
            Self::Star => "star",
            Self::Sign => "sign",
            Self::Coin => "coin",
            Self::Pole => "pole",
            Self::Cannon => "cannon",
            Self::Cap => "cap",
            Self::Grabbable => "grabbable",
            Self::Breakable => "breakable",
            Self::Hazard => "hazard",
            Self::Other => "other",
        }
    }
}

/// One object the game runs now, in the area loaded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thing {
    /// Its place in the object pool, which names it for as long as it lives.
    pub slot: u8,
    /// Its behavior, the same for every object of its kind: the script's address in the
    /// behaviors' segment, as `0x13000AFC`, or in RAM for one B3313 keeps outside it.
    pub behavior: u32,
    /// What Mario can do with it (`oInteractType`).
    pub interaction: u32,
    pub position: [f32; 3],
    /// The way it faces, in the game's angle units.
    pub yaw: i16,
    /// Its behavior parameters, whose second byte names the warp node a door or a warp
    /// leaves by.
    pub parameters: u32,
}

impl Thing {
    /// What it is to Mario. An object may be more than one thing; the first of these it is
    /// counts, the ways out before the rest.
    #[must_use]
    pub fn kind(&self) -> ThingKind {
        const KINDS: [(u32, ThingKind); 11] = [
            (INTERACT_WARP_DOOR | INTERACT_DOOR, ThingKind::Door),
            (INTERACT_WARP | INTERACT_BBH_ENTRANCE, ThingKind::Warp),
            (INTERACT_STAR_OR_KEY, ThingKind::Star),
            (INTERACT_TEXT, ThingKind::Sign),
            (INTERACT_COIN, ThingKind::Coin),
            (INTERACT_POLE, ThingKind::Pole),
            (INTERACT_CANNON_BASE, ThingKind::Cannon),
            (INTERACT_CAP, ThingKind::Cap),
            (INTERACT_GRABBABLE, ThingKind::Grabbable),
            (INTERACT_BREAKABLE, ThingKind::Breakable),
            (INTERACT_HAZARDS, ThingKind::Hazard),
        ];
        KINDS
            .iter()
            .find(|(bits, _)| self.interaction & bits != 0)
            .map_or(ThingKind::Other, |(_, kind)| *kind)
    }

    /// The warp node Mario leaves by when he goes through it or into it, if it takes him
    /// anywhere: the game reads it from the object as he does (`level_trigger_warp`).
    #[must_use]
    pub const fn exit_node(&self) -> Option<u8> {
        if self.interaction & (INTERACT_WARP_DOOR | INTERACT_WARP | INTERACT_BBH_ENTRANCE) == 0 {
            return None;
        }
        let [_, node, ..] = self.parameters.to_be_bytes();
        Some(node)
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

/// The loaded area's own surfaces: its floors, walls and ceilings, without those of objects.
/// None if the pool or its count is not one the game made, as between two areas may be, or
/// its surfaces are in neither order a version keeps them in.
///
/// # Errors
/// Fails if the game's memory cannot be read.
pub fn static_surfaces<M: ProcessMemory>(ram: &N64Ram<'_, M>) -> io::Result<Option<Vec<Surface>>> {
    Ok(surface_records(ram)?.map(|(order, pool)| {
        let records = pool.as_chunks::<SURFACE_SIZE>().0;
        records.iter().map(|surface| order.read(surface)).collect()
    }))
}

/// The middle of the loaded area's floors of each instant warp's surface type, for those it
/// has floors of.
fn instant_warp_floors<M: ProcessMemory>(
    ram: &N64Ram<'_, M>,
) -> io::Result<[Option<[f32; 3]>; INSTANT_WARPS]> {
    let mut sums = [([0.0_f32; 3], 0.0_f32); INSTANT_WARPS];
    if let Some((order, pool)) = surface_records(ram)? {
        for record in pool.as_chunks::<SURFACE_SIZE>().0 {
            let past_first = i32::from(half(record, 0)) - i32::from(FIRST_INSTANT_WARP_SURFACE);
            let index = usize::try_from(past_first).ok();
            let Some((sum, corners)) = index.and_then(|index| sums.get_mut(index)) else {
                continue;
            };
            for corner in order.read(record).corners {
                for (total, value) in sum.iter_mut().zip(corner) {
                    *total += value;
                }
                *corners += 1.0;
            }
        }
    }
    Ok(sums.map(|(sum, corners)| (corners > 0.0).then(|| sum.map(|total| total / corners))))
}

/// The loaded area's own surfaces as the game keeps them, and the order they are in. None as
/// `static_surfaces` says.
fn surface_records<M: ProcessMemory>(
    ram: &N64Ram<'_, M>,
) -> io::Result<Option<(SurfaceOrder, Vec<u8>)>> {
    let count = ram.read_u32(STATIC_SURFACES)?;
    let pool = ram.read_u32(SURFACE_POOL_POINTER)?;
    let bytes = (count <= STATIC_SURFACES_MOST)
        .then(|| u32::try_from(SURFACE_SIZE).ok()?.checked_mul(count))
        .flatten();
    let Some((pool, bytes)) = bytes.and_then(|bytes| Some((ram_range(pool, bytes)?, bytes))) else {
        return Ok(None);
    };
    let mut pool_bytes = vec![0; usize::try_from(bytes).unwrap_or_default()];
    ram.read(pool, &mut pool_bytes)?;
    let order = SurfaceOrder::of(pool_bytes.as_chunks::<SURFACE_SIZE>().0);
    Ok(order.map(|order| (order, pool_bytes)))
}

/// Whether `object` is the address of one of the pool's objects, in use or not.
fn is_pool_object(object: u32) -> bool {
    let pool_end = OBJECT_POOL + OBJECT_POOL_SLOTS * OBJECT_SIZE;
    (OBJECT_POOL..pool_end).contains(&object) && (object - OBJECT_POOL).is_multiple_of(OBJECT_SIZE)
}

/// Whether `object` is an object of the pool that is in use.
fn is_live_object<M: ProcessMemory>(ram: &N64Ram<'_, M>, object: u32) -> io::Result<bool> {
    if !is_pool_object(object) {
        return Ok(false);
    }
    // `activeFlags` is the s16 in the upper half of its word.
    Ok(ram.read_u32(object + OBJECT_ACTIVE_FLAGS_WORD)? & 0x0001_0000 != 0)
}

/// A star, or a key, that Mario is taking, as its object was.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TakenStar {
    pub parameters: u32,
    pub position: [f32; 3],
}

/// What Mario does with a star now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StarGrab {
    /// He is taking none: his action is not one of a star's grab.
    None,
    /// He is taking this one.
    Taking(TakenStar),
    /// His action is a star's grab, but the object he used is not one: none of the pool's, or
    /// no star's or key's, as once the game has given its slot to another object.
    Unknown,
}

/// What Mario does with a star: in the actions of taking one, his `usedObj` is the star he
/// touched. The game marks the star for deletion at once, and then leaves its slot as it was
/// for about a second, until another object takes it (seen in A2AE): so its slot is read
/// whether or not it is in use, and its interaction says whether it is still the star.
///
/// # Errors
/// Fails if the game's memory cannot be read.
pub fn star_grab<M: ProcessMemory>(ram: &N64Ram<'_, M>) -> io::Result<StarGrab> {
    if !STAR_GRAB_ACTIONS.contains(&ram.read_u32(MARIO_ACTION_ADDRESS)?) {
        return Ok(StarGrab::None);
    }
    let used = ram.read_u32(MARIO_USED_OBJECT)?;
    if !is_pool_object(used) || ram.read_u32(used + OBJECT_INTERACTION)? & INTERACT_STAR_OR_KEY == 0
    {
        return Ok(StarGrab::Unknown);
    }
    let mut position = [0; 12];
    ram.read(used + OBJECT_POS, &mut position)?;
    Ok(StarGrab::Taking(TakenStar {
        parameters: ram.read_u32(used + OBJECT_PARAMETERS)?,
        position: [
            float(&position, 0),
            float(&position, 4),
            float(&position, 8),
        ],
    }))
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

/// Every object the game runs now but the players themselves: the local Mario and the other
/// players' Marios, which the multiplayer code draws, are left out.
///
/// # Errors
/// Fails if the game's memory cannot be read.
pub fn things<M: ProcessMemory>(ram: &N64Ram<'_, M>) -> io::Result<Vec<Thing>> {
    let mario = ram.read_u32(MARIO_OBJECT_POINTER)?;
    // The behaviors' segment is where the table says, as an address without its top bit.
    let segment = ram.read_u32(SEGMENT_TABLE + 4 * BEHAVIOR_SEGMENT)? | 0x8000_0000;
    let mut pool = vec![0; usize::try_from(OBJECT_POOL_SLOTS * OBJECT_SIZE).unwrap_or_default()];
    ram.read(OBJECT_POOL, &mut pool)?;
    let mut things = Vec::new();
    for slot in 0..OBJECT_POOL_SLOTS {
        let address = OBJECT_POOL + slot * OBJECT_SIZE;
        let field =
            |offset: u32| usize::try_from(slot * OBJECT_SIZE + offset).unwrap_or(usize::MAX);
        let behavior = word(&pool, field(OBJECT_BEHAVIOR));
        let is_in_use = word(&pool, field(OBJECT_ACTIVE_FLAGS_WORD)) & 0x0001_0000 != 0;
        let is_player = address == mario
            || (crate::layout::CODE_ADDR..crate::layout::CODE_END).contains(&behavior);
        if !is_in_use || is_player {
            continue;
        }
        let position = field(OBJECT_POS);
        // The angle is an s16 kept in a word: its lower half.
        let [.., yaw_high, yaw_low] = word(&pool, field(OBJECT_FACE_YAW)).to_be_bytes();
        things.push(Thing {
            slot: u8::try_from(slot).unwrap_or(u8::MAX),
            behavior: match behavior.checked_sub(segment) {
                Some(offset) if offset < BEHAVIOR_SEGMENT_SIZE => BEHAVIOR_SEGMENT << 24 | offset,
                _ => behavior,
            },
            interaction: word(&pool, field(OBJECT_INTERACTION)),
            position: [
                float(&pool, position),
                float(&pool, position + 4),
                float(&pool, position + 8),
            ],
            yaw: i16::from_be_bytes([yaw_high, yaw_low]),
            parameters: word(&pool, field(OBJECT_PARAMETERS)),
        });
    }
    Ok(things)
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

/// Puts the local Mario at `position`, from where he falls to the floor below it.
///
/// # Errors
/// Fails if the game's memory cannot be written.
pub fn teleport<M: ProcessMemory>(ram: &N64Ram<'_, M>, position: [f32; 3]) -> io::Result<()> {
    let mut bytes = [0; 12];
    for (slot, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(position) {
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

#[cfg(test)]
mod tests {
    use super::{
        AREA_INSTANT_WARPS, AREA_PLACED_OBJECTS, AREA_SCENE, AREA_SIZE, AREA_WARP_NODES, AREA_WORD,
        AREAS_POINTER, ARRIVAL_BEHAVIORS, CURRENT_AREA_POINTER, FRAME_HEIGHT, FRAME_WIDTH,
        FRAMEBUFFER_POINTERS, Floor, InstantWarp, LEVEL_TO_START_WORD, LEVEL_WORD,
        MARIO_OBJECT_POINTER, MARIO_STATE, OBJECT_ACTIVE_FLAGS_WORD, OBJECT_POOL, OBJECT_POS,
        OBJECT_SIZE, PLACED_BEHAVIOR, PLACED_NEXT, PLACED_PARAMETERS, PLAY_MODE_WORD,
        RENDERED_FRAMEBUFFER_WORD, SEGMENT_TABLE, STATIC_SURFACES, SURFACE_POOL_POINTER, Surface,
        SurfaceOrder, ThingKind, WARP_DEST, areas, floor_under, frame, heal, mario, place,
        safe_floor_under, standing_place, start_level, static_surfaces, teleport, things, warp,
    };
    use crate::ram::N64Ram;
    use crate::ram::testing::FakeProcess;
    use std::io;

    const BASE: usize = 0x1000;
    /// All of RAM, as `crate::ram::RAM_SIZE` is.
    const RAM_BYTES: usize = 0x0080_0000;

    fn write(ram: &N64Ram<'_, FakeProcess>, address: u32, value: u32) -> io::Result<()> {
        ram.write(address, &value.to_be_bytes())
    }

    #[test]
    fn the_place_is_read_from_the_halves_of_two_words() -> io::Result<()> {
        let process = FakeProcess::new(BASE, RAM_BYTES);
        let ram = N64Ram::new(&process, BASE);
        write(&ram, LEVEL_WORD, 0x0009_ABCD)?;
        write(&ram, AREA_WORD, 0x1234_0003)?;
        assert_eq!(place(&ram)?, (9, 3));
        Ok(())
    }

    #[test]
    fn mario_is_read_with_the_camera_his_area_has() -> io::Result<()> {
        let process = FakeProcess::new(BASE, RAM_BYTES);
        let ram = N64Ram::new(&process, BASE);
        let area = 0x8020_0000;
        let camera = 0x8020_1000;
        ram.write(
            MARIO_STATE + 0x3C,
            &[0x44, 0x7A, 0, 0, 0, 0, 0, 0, 0xC4, 0x7A, 0, 0],
        )?;
        write(&ram, MARIO_STATE + 0x0C, 0x0C00_0227)?;
        write(&ram, MARIO_STATE + 0x2C, 0x0000_4000)?;
        write(&ram, MARIO_STATE + 0x90, area)?;
        write(&ram, MARIO_STATE + 0xAC, 0x0004_0880)?;
        write(&ram, area + 0x24, camera)?;
        write(&ram, camera, 0x0101_8000)?;
        let mario = mario(&ram)?;
        assert_eq!(mario.position, [1000.0, 0.0, -1000.0]);
        assert_eq!((mario.yaw, mario.health, mario.lives), (0x4000, 0x880, 4));
        assert_eq!(mario.camera_yaw, Some(i16::MIN));
        assert!(!mario.is_in_air());
        // An area pointer that is no address in RAM is no camera, and is not followed.
        write(&ram, MARIO_STATE + 0x90, 0x1234_5678)?;
        assert_eq!(super::mario(&ram)?.camera_yaw, None);
        Ok(())
    }

    /// A pointer the game left that begins in RAM but whose record would run past its end, as
    /// garbage between two areas may, is nothing there: never a failed read, which would end
    /// the session's turn.
    #[test]
    fn a_record_that_would_run_past_the_end_of_ram_is_nothing_there() -> io::Result<()> {
        let process = FakeProcess::new(BASE, RAM_BYTES);
        let ram = N64Ram::new(&process, BASE);
        let last_word = 0x807F_FFFC;
        write(&ram, MARIO_STATE + 0x90, last_word)?;
        assert_eq!(mario(&ram)?.camera_yaw, None, "an area there has no camera");
        write(&ram, AREAS_POINTER, last_word)?;
        assert!(areas(&ram)?.is_empty(), "nor is a table of areas there");

        let table = 0x8030_0000;
        write(&ram, AREAS_POINTER, table)?;
        write(&ram, table + AREA_SCENE, 0x8040_0000)?;
        write(&ram, table + AREA_WARP_NODES, 0x8031_0000)?;
        ram.write(0x8031_0000, &[0x0A, 6, 1, 0x0B])?;
        write(&ram, 0x8031_0008, last_word)?;
        write(&ram, table + AREA_PLACED_OBJECTS, last_word)?;
        write(&ram, table + AREA_INSTANT_WARPS, last_word)?;
        let found = areas(&ram)?;
        let nodes = found.first().map_or(0, |area| area.nodes.len());
        assert_eq!(nodes, 1, "the node there is the last");
        assert!(found.first().is_some_and(|area| area.instant.is_empty()));

        let index = 0;
        write(&ram, RENDERED_FRAMEBUFFER_WORD, index)?;
        write(&ram, FRAMEBUFFER_POINTERS, 0x807F_0000)?;
        assert_eq!(frame(&ram)?, None, "a picture there would run past the end");
        Ok(())
    }

    #[test]
    fn the_areas_are_those_with_a_scene_and_only_the_loaded_one_places_its_nodes() -> io::Result<()>
    {
        let process = FakeProcess::new(BASE, RAM_BYTES);
        let ram = N64Ram::new(&process, BASE);
        let table = 0x8030_0000;
        write(&ram, AREAS_POINTER, table)?;
        let area = |index: u32| table + index * AREA_SIZE;
        for index in [1, 3] {
            write(&ram, area(index) + AREA_SCENE, 0x8040_0000)?;
        }
        // Area 1, loaded, has two nodes, the first with a live object; area 3 one.
        write(&ram, CURRENT_AREA_POINTER, area(1))?;
        let object = OBJECT_POOL + 5 * OBJECT_SIZE;
        write(&ram, object + OBJECT_ACTIVE_FLAGS_WORD, 0x0001_0000)?;
        ram.write(
            object + OBJECT_POS,
            &[0x42, 0xC8, 0, 0, 0, 0, 0, 0, 0x43, 0x48, 0, 0],
        )?;
        let (first, second, third) = (0x8031_0000, 0x8031_0010, 0x8031_0020);
        write(&ram, area(1) + AREA_WARP_NODES, first)?;
        ram.write(first, &[0x0A, 6, 1, 0x0B])?;
        write(&ram, first + 4, object)?;
        write(&ram, first + 8, second)?;
        ram.write(second, &[0xF0, 16, 1, 0x0A])?;
        // Area 3, not loaded, has two nodes. The level places three objects in it: a pipe for
        // the second node, a coin whose parameters happen to name the first, and a door for
        // a node the area lacks.
        let fourth = 0x8031_0030;
        write(&ram, area(3) + AREA_WARP_NODES, third)?;
        ram.write(third, &[0x0A, 9, 3, 0x0A])?;
        write(&ram, third + 4, object)?;
        write(&ram, third + 8, fourth)?;
        ram.write(fourth, &[0x03, 9, 1, 0x05])?;
        let (pipe, door, coin) = (0x1300_075C, 0x1300_0AFC, 0x1300_091C);
        write(&ram, ARRIVAL_BEHAVIORS, pipe)?;
        write(&ram, ARRIVAL_BEHAVIORS + 4, door)?;
        let objects = [
            (0x0003_0000, pipe),
            (0x000A_0000, coin),
            (0x0007_0000, door),
        ];
        let mut at = 0x8032_0000;
        write(&ram, area(3) + AREA_PLACED_OBJECTS, at)?;
        for (index, (parameters, behavior)) in objects.into_iter().enumerate() {
            write(&ram, at + PLACED_PARAMETERS, parameters)?;
            write(&ram, at + PLACED_BEHAVIOR, behavior)?;
            let next = if index + 1 < objects.len() {
                at + 0x20
            } else {
                0
            };
            write(&ram, at + PLACED_NEXT, next)?;
            at += 0x20;
        }

        let found = areas(&ram)?;
        let indexes: Vec<u8> = found.iter().map(|area| area.index).collect();
        assert_eq!(indexes, [1, 3]);
        let nodes = |index: usize| found.get(index).map_or(&[][..], |area| &area.nodes);
        let ends: Vec<(u8, u8, u8)> = nodes(0)
            .iter()
            .map(|node| (node.id, node.to_level, node.to_area))
            .collect();
        assert_eq!(ends, [(0x0A, 6, 1), (0xF0, 16, 1)]);
        let places: Vec<Option<[f32; 3]>> = nodes(0).iter().map(|node| node.position).collect();
        assert_eq!(places, [Some([100.0, 0.0, 200.0]), None]);
        // The same object, for an area not loaded, is no place of its.
        let elsewhere: Vec<Option<[f32; 3]>> = nodes(1).iter().map(|node| node.position).collect();
        assert_eq!(elsewhere, [None, None]);
        // Mario can arrive by a loaded area's node that has its object, and by another area's
        // that the level places an arrival for: not one a coin's parameters name.
        let arrives = |index| -> Vec<(u8, bool)> {
            let nodes = nodes(index).iter();
            nodes.map(|node| (node.id, node.arrives)).collect()
        };
        assert_eq!(arrives(0), [(0x0A, true), (0xF0, false)]);
        assert_eq!(arrives(1), [(0x0A, false), (0x03, true)]);
        Ok(())
    }

    /// A surface record in `order`, whole: RAM is written in whole words.
    fn surface_record(order: SurfaceOrder, corners: [[i16; 3]; 3], normal: [f32; 3]) -> Vec<u8> {
        let mut record = vec![0; 0x30];
        let mut put = |at: usize, bytes: &[u8]| {
            if let Some(field) = record.get_mut(at..at + bytes.len()) {
                field.copy_from_slice(bytes);
            }
        };
        for (index, [x, y, z]) in corners.into_iter().enumerate() {
            match order {
                SurfaceOrder::Vanilla => {
                    let first = 0x0A + 6 * index;
                    put(first, &x.to_be_bytes());
                    put(first + 2, &y.to_be_bytes());
                    put(first + 4, &z.to_be_bytes());
                }
                SurfaceOrder::Regrouped => {
                    put(0x20 + 2 * index, &x.to_be_bytes());
                    put(0x06 + 2 * index, &y.to_be_bytes());
                    put(0x26 + 2 * index, &z.to_be_bytes());
                }
            }
        }
        for (axis, value) in normal.into_iter().enumerate() {
            put(order.normal_at() + 4 * axis, &value.to_be_bytes());
        }
        record
    }

    #[test]
    fn the_static_surfaces_are_read_in_either_order_and_a_pool_in_neither_is_none() -> io::Result<()>
    {
        let process = FakeProcess::new(BASE, RAM_BYTES);
        let ram = N64Ram::new(&process, BASE);
        let pool = 0x8066_0000;
        write(&ram, SURFACE_POOL_POINTER, pool)?;
        write(&ram, STATIC_SURFACES, 2)?;
        // A wall, and a floor at height -79, as one under Mario in 6-1 was.
        let wall = [[0, 0, 0], [500, 0, 0], [500, 400, 0]];
        let floor = [[-951, -79, 677], [-1023, -79, 595], [-1023, -79, 761]];
        for order in [SurfaceOrder::Vanilla, SurfaceOrder::Regrouped] {
            let mut records = surface_record(order, wall, [0.0, 0.0, 1.0]);
            let mut death_plane = surface_record(order, floor, [0.0, 1.0, 0.0]);
            // Its type, which a surface begins with in either order.
            death_plane.splice(..2, [0x00, 0x0A]);
            records.extend(death_plane);
            ram.write(pool, &records)?;
            let surfaces = static_surfaces(&ram)?.unwrap_or_default();
            assert_eq!(surfaces.len(), 2, "{order:?}");
            assert_eq!(
                surfaces.get(1).copied(),
                Some(Surface {
                    corners: [
                        [-951.0, -79.0, 677.0],
                        [-1023.0, -79.0, 595.0],
                        [-1023.0, -79.0, 761.0]
                    ],
                    normal_y: 1.0,
                    kind: 0x0A,
                }),
                "{order:?}"
            );
        }
        // A normal of no length in either order is no surface the game made.
        ram.write(pool, &[0; 0x30])?;
        assert_eq!(static_surfaces(&ram)?, None);
        write(&ram, STATIC_SURFACES, 1_000_000)?;
        assert_eq!(static_surfaces(&ram)?, None);
        // A pool whose surfaces would run past the end of RAM is none either.
        write(&ram, STATIC_SURFACES, 2)?;
        write(&ram, SURFACE_POOL_POINTER, 0x807F_FFF0)?;
        assert_eq!(static_surfaces(&ram)?, None);
        Ok(())
    }

    #[test]
    fn a_warp_and_a_level_started_afresh_leave_the_words_they_share_as_they_were() -> io::Result<()>
    {
        let process = FakeProcess::new(BASE, RAM_BYTES);
        let ram = N64Ram::new(&process, BASE);
        write(&ram, PLAY_MODE_WORD, 0x0000_7777)?;
        write(&ram, LEVEL_TO_START_WORD, 0x0000_0005)?;
        process.written.take();
        warp(&ram, 9, 2, 0x0A)?;
        assert_eq!(ram.read_u32(WARP_DEST)?, 0x0109_020A);
        assert_eq!(ram.read_u32(PLAY_MODE_WORD)?, 0x0004_7777);
        // The mode before the warp, never the other way round: see `warp`.
        let words = process
            .written
            .take()
            .into_iter()
            .map(|offset| u32::try_from(offset & !3).map(|word| 0x8000_0000 | word))
            .collect::<Result<Vec<_>, _>>()
            .map_err(io::Error::other)?;
        assert_eq!(words, [PLAY_MODE_WORD, WARP_DEST]);

        start_level(&ram, 13)?;
        assert_eq!(ram.read_u32(WARP_DEST)?, 0);
        assert_eq!(ram.read_u32(LEVEL_TO_START_WORD)?, 0x000D_0005);

        teleport(&ram, [1.0, 2.0, 3.0])?;
        assert_eq!(super::mario(&ram)?.position, [1.0, 2.0, 3.0]);
        Ok(())
    }

    #[test]
    fn mario_is_told_the_floor_he_is_over_and_healing_fills_his_meter() -> io::Result<()> {
        let process = FakeProcess::new(BASE, RAM_BYTES);
        let ram = N64Ram::new(&process, BASE);
        assert_eq!(mario(&ram)?.floor, None, "no floor found yet");
        let lava = 0x8066_0030;
        write(&ram, lava, 0x0001_0000)?;
        write(&ram, MARIO_STATE + 0x68, lava)?;
        ram.write(MARIO_STATE + 0x70, &(-31.5_f32).to_be_bytes())?;
        let floor = mario(&ram)?.floor;
        assert_eq!(
            floor,
            Some(Floor {
                height: -31.5,
                surface: 1
            })
        );
        assert_eq!(floor.map(|floor| floor.kind()), Some("lava"));

        // Two keys, three lives and a wedge and a half of health.
        write(&ram, MARIO_STATE + 0xAC, 0x0203_0180)?;
        heal(&ram, None)?;
        assert_eq!(ram.read_u32(MARIO_STATE + 0xAC)?, 0x0203_0880);
        heal(&ram, Some(9))?;
        assert_eq!(ram.read_u32(MARIO_STATE + 0xAC)?, 0x0209_0880);
        Ok(())
    }

    #[test]
    fn things_are_the_objects_in_use_but_the_players() -> io::Result<()> {
        let process = FakeProcess::new(BASE, RAM_BYTES);
        let ram = N64Ram::new(&process, BASE);
        // The behaviors' segment is loaded at 0x80400000.
        write(&ram, SEGMENT_TABLE + 4 * 0x13, 0x0040_0000)?;
        let object = |slot: u32| OBJECT_POOL + slot * OBJECT_SIZE;
        let place = |slot: u32, behavior: u32, interaction: u32, parameters: u32| {
            write(&ram, object(slot) + OBJECT_ACTIVE_FLAGS_WORD, 0x0001_0000)?;
            write(&ram, object(slot) + 0x20C, behavior)?;
            write(&ram, object(slot) + 0x130, interaction)?;
            write(&ram, object(slot) + 0x188, parameters)
        };
        // A door that warps, by node 0x11, facing +X, and where it is.
        place(3, 0x8040_0AFC, 1 << 11, 0x0011_0000)?;
        write(&ram, object(3) + 0xD4, 0x0000_4000)?;
        ram.write(
            object(3) + OBJECT_POS,
            &[0x42, 0xC8, 0, 0, 0, 0, 0, 0, 0x43, 0x48, 0, 0],
        )?;
        // One no longer in use, though all else of it is still there.
        place(4, 0x8040_0AFC, 1 << 11, 0x0012_0000)?;
        write(&ram, object(4) + OBJECT_ACTIVE_FLAGS_WORD, 0)?;
        // The local Mario, and another player's, whose behavior is the multiplayer code's.
        place(5, 0x8040_2EC0, 0, 0)?;
        write(&ram, MARIO_OBJECT_POINTER, object(5))?;
        place(6, crate::layout::CODE_ADDR + 0x100, 0, 0)?;
        // A painting of B3313's own, whose behavior is outside the segment: a warp by node
        // 0x19. And a coin whose parameters happen to name a node.
        place(7, 0x8056_F800, 1 << 13, 0x4219_0100)?;
        place(8, 0x8040_091C, 1 << 4, 0x0011_0000)?;

        let found = things(&ram)?;
        let slots: Vec<u8> = found.iter().map(|thing| thing.slot).collect();
        assert_eq!(slots, [3, 7, 8]);
        let told: Vec<(u32, ThingKind, Option<u8>)> = found
            .iter()
            .map(|thing| (thing.behavior, thing.kind(), thing.exit_node()))
            .collect();
        assert_eq!(
            told,
            [
                (0x1300_0AFC, ThingKind::Door, Some(0x11)),
                (0x8056_F800, ThingKind::Warp, Some(0x19)),
                (0x1300_091C, ThingKind::Coin, None),
            ]
        );
        let door = found.first().map(|thing| (thing.position, thing.yaw));
        assert_eq!(door, Some(([100.0, 0.0, 200.0], 0x4000)));
        Ok(())
    }

    #[test]
    fn the_picture_is_the_framebuffer_the_game_last_finished() -> io::Result<()> {
        let process = FakeProcess::new(BASE, RAM_BYTES);
        let ram = N64Ram::new(&process, BASE);
        let buffers = [0x0038_F800, 0x003B_5000, 0x003D_A800];
        for (address, buffer) in (FRAMEBUFFER_POINTERS..).step_by(4).zip(buffers) {
            write(&ram, address, buffer)?;
        }
        // Nothing drawn anywhere: an emulator that keeps no picture in the game's memory.
        assert_eq!(frame(&ram)?, None);
        // The second was finished last: red, green, blue and a middle gray, five bits each.
        write(&ram, RENDERED_FRAMEBUFFER_WORD, 0x0001_0000)?;
        ram.write(
            0x803B_5000,
            &[0xF8, 0x01, 0x07, 0xC1, 0x00, 0x3F, 0x84, 0x21],
        )?;
        // And another picture in the first, which is not the one to show.
        ram.write(0x8038_F800, &[0xFF; 8])?;
        let pixels = frame(&ram)?.unwrap_or_default();
        assert_eq!(pixels.len(), FRAME_WIDTH * FRAME_HEIGHT * 3);
        assert_eq!(
            pixels.get(..12),
            Some(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 132, 132, 132][..])
        );
        // A number that is none of the three is no framebuffer.
        write(&ram, RENDERED_FRAMEBUFFER_WORD, 0x0003_0000)?;
        assert_eq!(frame(&ram)?, None);
        Ok(())
    }

    #[test]
    fn the_floor_under_a_point_is_the_highest_not_above_it() {
        let flat = |y: f32, kind: i16, reach: f32| Surface {
            corners: [[0.0, y, 0.0], [reach, y, 0.0], [0.0, y, reach]],
            normal_y: 1.0,
            kind,
        };
        let slope = Surface {
            corners: [
                [-100.0, 0.0, 0.0],
                [-200.0, 100.0, 0.0],
                [-100.0, 0.0, -100.0],
            ],
            normal_y: 0.7,
            kind: 0x13,
        };
        let wall = Surface {
            corners: [[0.0, 0.0, 0.0], [500.0, 0.0, 0.0], [500.0, 400.0, 0.0]],
            normal_y: 0.0,
            kind: 0,
        };
        // A room's floor with a storey above it, and a death plane far under a wider place.
        let surfaces = [
            flat(0.0, 0, 100.0),
            flat(500.0, 0, 100.0),
            flat(-1000.0, 0x0A, 5000.0),
            slope,
            wall,
        ];
        let under = |point| floor_under(&surfaces, point).map(|floor| floor.height);
        assert_eq!(under([10.0, 100.0, 10.0]), Some(0.0));
        // A floor a little above the point is still the one under it, as in the game.
        assert_eq!(under([10.0, 450.0, 10.0]), Some(500.0));
        assert_eq!(under([10.0, -50.0, 10.0]), Some(0.0));
        // Halfway up the slope, it is half as high.
        assert_eq!(under([-150.0, 300.0, -1.0]), Some(50.0));
        // Beside the room there is only the death plane, and beyond that nothing.
        let outside = floor_under(&surfaces, [1000.0, 0.0, 1000.0]);
        assert!(outside.is_some_and(|floor| floor.is_deadly()));
        assert_eq!(under([9000.0, 0.0, 9000.0]), None);
        assert_eq!(under([10.0, -2000.0, 10.0]), None, "under every floor");
    }

    #[test]
    fn beside_a_thing_is_in_front_of_it_or_else_behind_it_where_mario_can_live() {
        // A floor that narrows toward +Z and ends at 2000, and a death plane far under a
        // much wider place.
        let floor = Surface {
            corners: [[-2000.0, 0.0, 0.0], [2000.0, 0.0, 0.0], [0.0, 0.0, 2000.0]],
            normal_y: 1.0,
            kind: 0,
        };
        let pit = Surface {
            corners: [
                [-9000.0, -3000.0, -9000.0],
                [9000.0, -3000.0, -9000.0],
                [0.0, -3000.0, 9000.0],
            ],
            normal_y: 1.0,
            kind: 0x0A,
        };
        let surfaces = [floor, pit];
        let beside = |at, facing| standing_place(&surfaces, at, facing);
        // A painting 120 up a wall, facing +Z: in front of it, down on the floor.
        assert_eq!(
            beside([0.0, 120.0, 1000.0], Some(0)),
            Some([0.0, 0.0, 1200.0])
        );
        // One whose front is over the pit: behind it.
        assert_eq!(
            beside([0.0, 50.0, 1900.0], Some(0)),
            Some([0.0, 0.0, 1700.0])
        );
        // What faces no way has only its own spot.
        assert_eq!(
            beside([100.0, 30.0, 500.0], None),
            Some([100.0, 0.0, 500.0])
        );
        // Over the pit on every side, there is nowhere; nor is a point there safe.
        assert_eq!(beside([0.0, 0.0, 5000.0], Some(0)), None);
        assert_eq!(safe_floor_under(&surfaces, [0.0, 0.0, 5000.0]), None);
        assert!(safe_floor_under(&surfaces, [0.0, 0.0, 500.0]).is_some());
    }

    #[test]
    fn an_areas_instant_warps_are_those_set_and_the_loaded_areas_are_placed() -> io::Result<()> {
        let process = FakeProcess::new(BASE, RAM_BYTES);
        let ram = N64Ram::new(&process, BASE);
        let table = 0x8030_0000;
        write(&ram, AREAS_POINTER, table)?;
        let area = |index: u32| table + index * AREA_SIZE;
        // Areas 3 and 4 each have the second of the four warps set, to the other, and the
        // fourth is not set though it names an area.
        for (index, warps, to) in [(3, 0x8031_0000, 4), (4, 0x8031_0100, 3)] {
            write(&ram, area(index) + AREA_SCENE, 0x8040_0000)?;
            write(&ram, area(index) + AREA_INSTANT_WARPS, warps)?;
            ram.write(warps + 8, &[1, to, 0, 0, 0xFF, 0x38, 0, 0])?;
            ram.write(warps + 24, &[0, 9, 0, 0, 0, 0, 0, 0])?;
        }
        write(&ram, CURRENT_AREA_POINTER, area(3))?;
        // The loaded area's floors: one of the second warp's type, and plain ground.
        let pool = 0x8066_0000;
        write(&ram, SURFACE_POOL_POINTER, pool)?;
        write(&ram, STATIC_SURFACES, 2)?;
        let strip = [[300, 0, 0], [600, 0, 0], [300, 0, 300]];
        let mut records = surface_record(SurfaceOrder::Vanilla, strip, [0.0, 1.0, 0.0]);
        records.splice(..2, [0x00, 0x1C]);
        let ground = [[0, 0, 0], [100, 0, 0], [0, 0, 100]];
        records.extend(surface_record(
            SurfaceOrder::Vanilla,
            ground,
            [0.0, 1.0, 0.0],
        ));
        ram.write(pool, &records)?;

        let found = areas(&ram)?;
        let instant: Vec<Vec<InstantWarp>> =
            found.iter().map(|area| area.instant.clone()).collect();
        assert_eq!(
            instant,
            [
                vec![InstantWarp {
                    to_area: 4,
                    shift: [0, -200, 0],
                    position: Some([400.0, 0.0, 100.0]),
                }],
                // Not loaded: its floors are not there to place it by.
                vec![InstantWarp {
                    to_area: 3,
                    shift: [0, -200, 0],
                    position: None,
                }],
            ]
        );
        Ok(())
    }
}
