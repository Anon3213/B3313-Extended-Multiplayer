//! The loaded area's own surfaces, as the game keeps them in either order a version lays them
//! out in, and the floors among them: what is under a point, and where Mario can stand.

use super::{
    FIRST_INSTANT_WARP_SURFACE, Floor, INSTANT_WARPS, STATIC_SURFACES, STATIC_SURFACES_MOST,
    SURFACE_POOL_POINTER, SURFACE_SIZE, SURFACES_TOLD_BY, float, half, ram_range,
};
use crate::ram::{N64Ram, ProcessMemory};
use std::io;

/// Where `struct Surface` keeps the corners and the normal. Read from running games: A2AE's
/// engine has the order of `TrollEngine/DecompHeaders/include/types.h`, and the 1.0.2 ROMs,
/// both, vanilla's; in each, every normal of an area had a length of 1 in its order and none
/// in the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SurfaceOrder {
    /// The corners `[x, y, z]` one after another at 0x0A, the normal at 0x1C.
    Vanilla,
    /// The corners' heights at 0x06, x at 0x20 and z at 0x26, the normal at 0x10.
    Regrouped,
}

impl SurfaceOrder {
    pub(super) fn normal_at(self) -> usize {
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
pub(super) fn instant_warp_floors<M: ProcessMemory>(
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
