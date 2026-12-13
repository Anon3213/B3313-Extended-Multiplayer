//! The objects the game runs: what each is to Mario, and the star he is taking, if any.

use super::{
    BEHAVIOR_SEGMENT, BEHAVIOR_SEGMENT_SIZE, INTERACT_BBH_ENTRANCE, INTERACT_BREAKABLE,
    INTERACT_CANNON_BASE, INTERACT_CAP, INTERACT_COIN, INTERACT_DOOR, INTERACT_GRABBABLE,
    INTERACT_HAZARDS, INTERACT_POLE, INTERACT_STAR_OR_KEY, INTERACT_TEXT, INTERACT_WARP,
    INTERACT_WARP_DOOR, MARIO_ACTION_ADDRESS, MARIO_OBJECT_POINTER, MARIO_USED_OBJECT,
    OBJECT_ACTIVE_FLAGS_WORD, OBJECT_BEHAVIOR, OBJECT_FACE_YAW, OBJECT_INTERACTION,
    OBJECT_PARAMETERS, OBJECT_POOL, OBJECT_POOL_SLOTS, OBJECT_POS, OBJECT_SIZE, SEGMENT_TABLE,
    STAR_GRAB_ACTIONS, float, word,
};
use crate::ram::{N64Ram, ProcessMemory};
use std::io;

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

/// Whether `object` is the address of one of the pool's objects, in use or not.
fn is_pool_object(object: u32) -> bool {
    let pool_end = OBJECT_POOL + OBJECT_POOL_SLOTS * OBJECT_SIZE;
    (OBJECT_POOL..pool_end).contains(&object) && (object - OBJECT_POOL).is_multiple_of(OBJECT_SIZE)
}

/// Whether `object` is an object of the pool that is in use.
pub(super) fn is_live_object<M: ProcessMemory>(
    ram: &N64Ram<'_, M>,
    object: u32,
) -> io::Result<bool> {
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
