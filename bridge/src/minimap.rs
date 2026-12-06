//! The minimap the game shows in the lower right corner: the walls and floors around Mario,
//! seen from above, and a mark for each player, for finding one another when near. The bridge
//! draws the whole picture and the game only shows it (`TrollEngine/Multiplayer/map.c`), as
//! the game has almost no room left for code.
//!
//! The map turns with the camera: up is the way the camera looks, which is the way the stick
//! pushed up walks Mario. Another player in the same area is an arrow where they are, or a dot
//! at the map's edge if they are beyond it; one in another area of the level is a dot at the
//! door, pipe or other warp of this area that leads there, if one does. Areas have their own
//! coordinates, so where in it they are cannot be drawn.
//!
//! Each player is drawn in the color of their cap. The picture has sixteen colors, ten of them
//! left for players, and sixteen players may wear sixteen outfits: the outfits on the map are
//! given those ten anew each time it is drawn, the tracked player's first, and whoever is left
//! over is drawn in a gray that is no outfit's.
//!
//! A place a player marked (`/ping`) is a ring that grows from it over and over, in their
//! color, as no player's mark moves; at the edge, an arrow the way to it; in another area, at
//! the warp toward it. It takes a color only after every player on the map has one.

use crate::game::Surface;
use crate::layout::len;
use b3313_protocol::Outfit;
use std::f32::consts::TAU;

/// The picture's side, in pixels, and its colors.
const SIDE: usize = len::MAP_SIDE;
const COLORS: usize = len::MAP_COLORS;
const PIXEL_BYTES: usize = SIDE * SIDE / 2;
/// How much of the game's world a pixel covers: 3,200 units across the map, Mario being 160
/// tall.
const UNITS_PER_PIXEL: f32 = 50.0;
/// Walls are drawn that reach into this band about Mario's feet, and floors that reach into
/// the second: the floor he is on and those just below, not the storey above.
const WALLS_BELOW: f32 = 100.0;
const WALLS_ABOVE: f32 = 300.0;
const FLOORS_BELOW: f32 = 600.0;
const FLOORS_ABOVE: f32 = 120.0;
/// A surface facing up less than this either way is a wall, as the game itself sorts them.
const WALL_NORMAL: f32 = 0.01;
/// A mark at the map's edge stands this far in from it, so its outline shows whole.
const EDGE_INSET: f32 = 3.0;

/// How far from a tracked player their ring is, in pixels: out past their arrow's outline.
const RING_RADIUS: f32 = 6.0;
/// A ping's ring grows from the first of these to the second over each pulse, and starts
/// again: a mark that moves, unlike any player's.
const PING_RING_LEAST: f32 = 2.0;
const PING_RING_MOST: f32 = 7.0;

/// The palette's places. Players' colors take what follows `FIRST_PLAYER`; players past the
/// last are drawn in `SHARED`, a gray no outfit has.
const BACKDROP: u8 = 0;
const FLOOR: u8 = 1;
const WALL: u8 = 2;
const FRAME: u8 = 3;
const OUTLINE: u8 = 4;
const YOU: u8 = 5;
const FIRST_PLAYER: u8 = 6;
const SHARED: u8 = FRAME;
const _: () = assert!(
    FIRST_PLAYER == 6,
    "COLORS_FIXED has a color for each place before it"
);
const COLORS_FIXED: [[u8; 3]; 6] = [
    [20, 22, 30],
    [70, 76, 96],
    [235, 235, 235],
    [150, 150, 160],
    [0, 0, 0],
    [255, 255, 255],
];

/// The game's 16-bit color: five bits each of red, green and blue, and a bit of alpha, here
/// always set: every pixel of the map is drawn.
fn color(rgb: [u8; 3]) -> u16 {
    let [red, green, blue] = rgb.map(|channel| u16::from(channel >> 3));
    red << 11 | green << 6 | blue << 1 | 1
}

/// An angle in the game's units, 0x10000 to a turn, in radians.
fn radians(angle: i16) -> f32 {
    f32::from(angle) * TAU / 65536.0
}

/// The picture's side and half of it as lengths on it, and its last pixel's column or row.
const SIDE_LENGTH: f32 = 64.0;
const _: () = assert!(SIDE == 64, "SIDE_LENGTH and LAST are SIDE's");
const HALF: f32 = SIDE_LENGTH / 2.0;
const LAST: i32 = 63;

/// The column or row of the pixel a place on the picture is in, which may be off it.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a float's cast saturates, which puts a place far off the picture at a pixel off it \
              too, and every pixel is checked to be on it before it is drawn; there is no \
              checked conversion from a float"
)]
fn pixel_of(place: f32) -> i32 {
    place.floor() as i32
}

/// The left or top edge of the pixel in `pixel`'s column or row, as a place on the picture.
fn place_of(pixel: i32) -> f32 {
    i16::try_from(pixel).map_or(f32::NAN, f32::from)
}

/// One wall, as a line seen from above, and the heights it spans.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Wall {
    ends: [[f32; 2]; 2],
    low: f32,
    high: f32,
}

/// One floor triangle, seen from above, and the heights it spans.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Floor {
    corners: [[f32; 2]; 3],
    low: f32,
    high: f32,
}

/// The walls and floors of the loaded area, from its surfaces.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Terrain {
    walls: Vec<Wall>,
    floors: Vec<Floor>,
}

impl Terrain {
    /// Sorts the area's surfaces into walls and floors; ceilings are left out. A wall is drawn
    /// as the longest of its triangle's sides seen from above, which for an upright wall is
    /// the whole of it.
    #[must_use]
    pub fn of(surfaces: &[Surface]) -> Self {
        let mut terrain = Self::default();
        for surface in surfaces {
            let (low, high) = span(surface.corners.map(|[_, y, _]| y));
            let flat = surface.corners.map(|[x, _, z]| [x, z]);
            if surface.normal_y.abs() <= WALL_NORMAL {
                let [first, second, third] = flat;
                let longest = [[first, second], [second, third], [third, first]]
                    .into_iter()
                    .max_by(|one, other| length(*one).total_cmp(&length(*other)));
                if let Some(ends) = longest {
                    terrain.walls.push(Wall { ends, low, high });
                }
            } else if surface.normal_y > WALL_NORMAL {
                terrain.floors.push(Floor {
                    corners: flat,
                    low,
                    high,
                });
            }
        }
        terrain
    }
}

fn length([[ax, az], [bx, bz]]: [[f32; 2]; 2]) -> f32 {
    (bx - ax).hypot(bz - az)
}

/// The least and the greatest of three values.
fn span(values: [f32; 3]) -> (f32, f32) {
    let low = values.iter().copied().fold(f32::INFINITY, f32::min);
    let high = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    (low, high)
}

/// Where the map is centered and which way it is turned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// Mario's position, the map's center.
    pub center: [f32; 3],
    /// Up on the map, in the game's angle units: 0 is toward +Z, 0x4000 toward +X.
    pub up: i16,
}

impl View {
    /// The view for Mario at `position`, turned so that up is the way the camera looks; with
    /// no camera to tell of, up is +Z. The camera's yaw is from what it looks at to itself, so
    /// it looks the opposite way.
    #[must_use]
    pub fn new(position: [f32; 3], camera_yaw: Option<i16>) -> Self {
        Self {
            center: position,
            up: camera_yaw.map_or(0, |yaw| yaw.wrapping_add(i16::MIN)),
        }
    }

    /// Up and right on the map as directions in the world, each `[x, z]`. In the game, +X is
    /// to the left of one looking toward +Z.
    fn axes(&self) -> ([f32; 2], [f32; 2]) {
        let (sin, cos) = radians(self.up).sin_cos();
        ([sin, cos], [-cos, sin])
    }

    /// The world's point `[x, z]` on the picture, as `[column, row]` from its top left corner,
    /// in pixels: Mario is at the middle.
    fn place(&self, [x, z]: [f32; 2]) -> [f32; 2] {
        let (up, right) = self.axes();
        let (dx, dz) = (x - self.center[0], z - self.center[2]);
        [
            HALF + (dx * right[0] + dz * right[1]) / UNITS_PER_PIXEL,
            HALF - (dx * up[0] + dz * up[1]) / UNITS_PER_PIXEL,
        ]
    }

    /// The way `yaw` faces on the picture, as a step of one pixel `[column, row]`.
    fn facing(&self, yaw: i16) -> [f32; 2] {
        let (up, right) = self.axes();
        let (sin, cos) = radians(yaw).sin_cos();
        [
            sin * right[0] + cos * right[1],
            -(sin * up[0] + cos * up[1]),
        ]
    }

    /// Whether the band of heights from `low` to `high` reaches the band about Mario's feet
    /// from `below` under them to `above` over them.
    fn reaches(&self, low: f32, high: f32, below: f32, above: f32) -> bool {
        high >= self.center[1] - below && low <= self.center[1] + above
    }
}

/// What a mark on the map stands for. A player `tracked` (`/track`) is marked out: ringed
/// where the picture has them, or an arrow at its edge pointing the way to them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    /// The local Mario, at the middle, facing `yaw`.
    You { yaw: i16 },
    /// Another player in this area: an arrow where they are, or a dot at the edge if that is
    /// beyond it.
    Player {
        position: [f32; 3],
        yaw: i16,
        outfit: Outfit,
        tracked: bool,
    },
    /// Another player in another area of the level, through the warp at `position`: a dot.
    Through {
        position: [f32; 3],
        outfit: Outfit,
        tracked: bool,
    },
    /// A place a player wearing `outfit` marked (`/ping`), at `position` in this area or at
    /// the warp toward their area: a ring that grows from a point, `pulse` of the way through
    /// its growing (from 0 to 1), or an arrow at the edge pointing the way to it. It is given
    /// a palette place only once every player has one, so it never takes a player's color.
    Ping {
        position: [f32; 3],
        outfit: Outfit,
        pulse: f32,
    },
}

/// Another player's mark as it goes on the picture.
struct Placed {
    at: [f32; 2],
    /// Whether it was beyond the picture and is at its edge, on the way to them.
    beyond: bool,
    /// The way they face on the picture, for a player in this area; none for a warp's dot.
    facing: Option<[f32; 2]>,
    outfit: Outfit,
    tracked: bool,
    /// How far through its pulse a ping is; none for a player.
    ping: Option<f32>,
}

impl Placed {
    fn of(mark: &Mark, view: &View) -> Option<Self> {
        let flat = |[x, _, z]: [f32; 3]| [x, z];
        let (position, facing, outfit, tracked, ping) = match *mark {
            Mark::You { .. } => return None,
            Mark::Player {
                position,
                yaw,
                outfit,
                tracked,
            } => (position, Some(view.facing(yaw)), outfit, tracked, None),
            Mark::Through {
                position,
                outfit,
                tracked,
            } => (position, None, outfit, tracked, None),
            Mark::Ping {
                position,
                outfit,
                pulse,
            } => (position, None, outfit, false, Some(pulse)),
        };
        let (at, beyond) = on_picture(view.place(flat(position)));
        Some(Self {
            at,
            beyond,
            facing,
            outfit,
            tracked,
            ping,
        })
    }

    /// Which marks are given a palette place of their own first: the tracked player, then
    /// those near enough to be arrows, then the dots, and pings last, which wear their
    /// player's place if that player is on the picture.
    fn precedence(&self) -> u8 {
        match (
            self.tracked,
            self.facing.is_some() && !self.beyond,
            self.ping,
        ) {
            (_, _, Some(_)) => 3,
            (true, _, None) => 0,
            (false, true, None) => 1,
            (false, false, None) => 2,
        }
    }
}

/// The palette place each of `others` is drawn in, as their cap's color, which this sets in
/// `palette`. Each outfit on the map takes a place while any are left, in `precedence`, so
/// players wearing the same share one. Past the last, a player is drawn in `SHARED`: in
/// another outfit's color they would be taken for whoever wears it.
fn inks(others: &[Placed], palette: &mut [u16; COLORS]) -> Vec<u8> {
    let mut order: Vec<(usize, &Placed)> = others.iter().enumerate().collect();
    order.sort_by_key(|(_, other)| other.precedence());
    let mut given: Vec<Outfit> = Vec::new();
    let mut inks = vec![SHARED; others.len()];
    for (index, other) in order {
        let place = match given.iter().position(|&outfit| outfit == other.outfit) {
            Some(known) => Some(known),
            None if usize::from(FIRST_PLAYER) + given.len() < COLORS => {
                given.push(other.outfit);
                Some(given.len() - 1)
            }
            None => None,
        };
        let ink = place
            .and_then(|place| u8::try_from(usize::from(FIRST_PLAYER) + place).ok())
            .unwrap_or(SHARED);
        if ink != SHARED
            && let Some(color_there) = palette.get_mut(usize::from(ink))
        {
            *color_there = color(other.outfit.cap());
        }
        if let Some(slot) = inks.get_mut(index) {
            *slot = ink;
        }
    }
    inks
}

/// The way from the picture's middle out to `at`, as a step of one pixel.
fn outward(at: [f32; 2]) -> [f32; 2] {
    let (dx, dy) = (at[0] - HALF, at[1] - HALF);
    let length = dx.hypot(dy);
    if length > 0.0 {
        [dx / length, dy / length]
    } else {
        [0.0, -1.0]
    }
}

/// The picture the game shows, in its own formats: two pixels a byte, the left one high, row
/// by row from the top, and the palette's colors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub pixels: [u8; PIXEL_BYTES],
    pub palette: [u16; COLORS],
}

impl Picture {
    /// The pixels and then the palette, as they lie in the game's memory (`struct MpMap`).
    #[must_use]
    pub fn bytes(&self) -> Vec<u8> {
        let mut bytes = self.pixels.to_vec();
        for color in self.palette {
            bytes.extend(color.to_be_bytes());
        }
        bytes
    }
}

/// The picture being drawn: a palette place for each pixel.
struct Canvas([u8; SIDE * SIDE]);

impl Canvas {
    fn set(&mut self, column: i32, row: i32, ink: u8) {
        let (Ok(column), Ok(row)) = (usize::try_from(column), usize::try_from(row)) else {
            return;
        };
        if column < SIDE
            && let Some(pixel) = self.0.get_mut(row * SIDE + column)
        {
            *pixel = ink;
        }
    }

    fn get(&self, column: i32, row: i32) -> Option<u8> {
        let column = usize::try_from(column)
            .ok()
            .filter(|&column| column < SIDE)?;
        let row = usize::try_from(row).ok()?;
        self.0.get(row * SIDE + column).copied()
    }

    /// Fills the pixels whose centers are inside the triangle `corners`, in either winding,
    /// and returns which, as `[column, row]`: for a mark, which is outlined after.
    fn triangle(&mut self, corners: [[f32; 2]; 3], ink: u8) -> Vec<[i32; 2]> {
        let mut filled = Vec::new();
        self.fill_triangle(corners, ink, |pixel| filled.push(pixel));
        filled
    }

    /// Fills the triangle as `triangle` does, telling `each` of every pixel filled. Floors,
    /// hundreds of them twenty times a second, keep no list of their pixels.
    fn fill_triangle(&mut self, corners: [[f32; 2]; 3], ink: u8, mut each: impl FnMut([i32; 2])) {
        let [a, b, c] = corners;
        let edge = |p: [f32; 2], q: [f32; 2], r: [f32; 2]| {
            (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
        };
        let area = edge(a, b, c);
        if area == 0.0 || !area.is_finite() {
            return;
        }
        // The pixels the triangle's box covers, on the picture.
        let pixels = |values: [f32; 3]| {
            let (low, high) = span(values);
            (
                pixel_of(low.clamp(0.0, SIDE_LENGTH)),
                pixel_of(high.clamp(0.0, SIDE_LENGTH).ceil()),
            )
        };
        let (left, right) = pixels(corners.map(|[column, _]| column));
        let (top, bottom) = pixels(corners.map(|[_, row]| row));
        for row in top..bottom {
            for column in left..right {
                let center = [place_of(column) + 0.5, place_of(row) + 0.5];
                let inside = [edge(a, b, center), edge(b, c, center), edge(c, a, center)]
                    .iter()
                    .all(|&side| side * area >= 0.0);
                if inside {
                    self.set(column, row, ink);
                    each([column, row]);
                }
            }
        }
    }

    /// Draws the line from `from` to `to`, the part of it on the picture.
    fn line(&mut self, from: [f32; 2], to: [f32; 2], ink: u8) {
        let Some((from, to)) = clip(from, to) else {
            return;
        };
        let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
        // A clipped line is at most the picture's diagonal long, so the steps are few.
        let steps = dx.abs().max(dy.abs()).ceil().max(1.0);
        for step in 0..=pixel_of(steps) {
            let along = place_of(step) / steps;
            self.set(
                pixel_of(from[0] + dx * along),
                pixel_of(from[1] + dy * along),
                ink,
            );
        }
    }

    /// Outlines `filled`: every pixel beside one of them, not itself among them.
    fn outline(&mut self, filled: &[[i32; 2]]) {
        for &[column, row] in filled {
            for (dc, dr) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                let (c, r) = (column + dc, row + dr);
                if !filled.contains(&[c, r]) && self.get(c, r).is_some() {
                    self.set(c, r, OUTLINE);
                }
            }
        }
    }

    /// An arrow at `at` pointing along `facing`, a step of one pixel. About five pixels long
    /// and four wide, so that two players 300 units apart are two arrows and not one blob; a
    /// smaller one no longer shows which way it points at every angle.
    fn arrow(&mut self, at: [f32; 2], facing: [f32; 2], ink: u8) {
        let [fx, fy] = facing;
        let [px, py] = [-fy, fx];
        let point = |ahead: f32, aside: f32| {
            [
                at[0] + fx * ahead + px * aside,
                at[1] + fy * ahead + py * aside,
            ]
        };
        let mut filled = self.triangle([point(3.0, 0.0), point(-2.0, 2.0), point(-2.0, -2.0)], ink);
        // However it is turned, the pixel it stands on is part of it.
        let middle = [pixel_of(at[0]), pixel_of(at[1])];
        if !filled.contains(&middle) {
            self.set(middle[0], middle[1], ink);
            filled.push(middle);
        }
        self.outline(&filled);
    }

    /// A dot at `at`, three pixels across.
    fn dot(&mut self, at: [f32; 2], ink: u8) {
        let [column, row] = [pixel_of(at[0]), pixel_of(at[1])];
        let mut filled = Vec::new();
        for (dc, dr) in [
            (-1, 0),
            (0, 0),
            (1, 0),
            (0, -1),
            (0, 1),
            (-1, -1),
            (1, -1),
            (-1, 1),
            (1, 1),
        ] {
            self.set(column + dc, row + dr, ink);
            filled.push([column + dc, row + dr]);
        }
        self.outline(&filled);
    }

    /// A ring `radius` about `at`, a pixel wide, outlined.
    fn ring(&mut self, at: [f32; 2], radius: f32, ink: u8) {
        let [column, row] = [pixel_of(at[0]), pixel_of(at[1])];
        let reach = pixel_of(radius) + 2;
        let mut filled = Vec::new();
        for r in row - reach..=row + reach {
            for c in column - reach..=column + reach {
                let distance = (place_of(c) + 0.5 - at[0]).hypot(place_of(r) + 0.5 - at[1]);
                if (distance - radius).abs() < 0.5 {
                    self.set(c, r, ink);
                    filled.push([c, r]);
                }
            }
        }
        self.outline(&filled);
    }

    /// Another player's mark: an arrow where they are in this area, or a dot at a warp toward
    /// them or at the edge on the way to them. A tracked player is ringed, or, beyond the
    /// edge, an arrow there pointing the way to them.
    fn player(&mut self, other: &Placed, ink: u8) {
        if (other.tracked || other.ping.is_some()) && other.beyond {
            self.arrow(other.at, outward(other.at), ink);
            return;
        }
        if let Some(pulse) = other.ping {
            self.ping(other.at, pulse, ink);
            return;
        }
        if other.tracked {
            self.ring(other.at, RING_RADIUS, ink);
        }
        match other.facing {
            Some(facing) if !other.beyond => self.arrow(other.at, facing, ink),
            _ => self.dot(other.at, ink),
        }
    }

    /// A ping at `at`: the pixel it marks, outlined, and a ring about it `pulse` of the way
    /// from its least to its widest.
    fn ping(&mut self, at: [f32; 2], pulse: f32, ink: u8) {
        let grown = PING_RING_LEAST + (PING_RING_MOST - PING_RING_LEAST) * pulse.clamp(0.0, 1.0);
        self.ring(at, grown, ink);
        let [column, row] = [pixel_of(at[0]), pixel_of(at[1])];
        self.set(column, row, ink);
        // Outlined where the ring, small at first, does not touch it.
        for (dc, dr) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            let (c, r) = (column + dc, row + dr);
            if self.get(c, r).is_some_and(|there| there != ink) {
                self.set(c, r, OUTLINE);
            }
        }
    }

    fn frame(&mut self) {
        for i in 0..=LAST {
            for (column, row) in [(i, 0), (i, LAST), (0, i), (LAST, i)] {
                self.set(column, row, FRAME);
            }
        }
    }

    fn packed(&self) -> [u8; PIXEL_BYTES] {
        let mut pixels = [0; PIXEL_BYTES];
        for (byte, pair) in pixels.iter_mut().zip(self.0.as_chunks::<2>().0) {
            *byte = pair[0] << 4 | (pair[1] & 0x0F);
        }
        pixels
    }
}

/// The part of the line from `from` to `to` inside the picture, or None if none is
/// (Liang and Barsky's clipping).
fn clip(from: [f32; 2], to: [f32; 2]) -> Option<([f32; 2], [f32; 2])> {
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    let side = SIDE_LENGTH;
    let (mut enter, mut leave) = (0.0_f32, 1.0_f32);
    for (p, q) in [
        (-dx, from[0]),
        (dx, side - from[0]),
        (-dy, from[1]),
        (dy, side - from[1]),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                enter = enter.max(t);
            } else {
                leave = leave.min(t);
            }
        }
    }
    (enter <= leave && enter.is_finite() && leave.is_finite()).then(|| {
        (
            [from[0] + dx * enter, from[1] + dy * enter],
            [from[0] + dx * leave, from[1] + dy * leave],
        )
    })
}

/// Where a mark at `place` on the picture goes: there if it is on it, else at the edge on the
/// way to it from the middle. Returns whether it was moved to the edge.
fn on_picture(place: [f32; 2]) -> ([f32; 2], bool) {
    let (dx, dy) = (place[0] - HALF, place[1] - HALF);
    let reach = HALF - EDGE_INSET;
    let farthest = dx.abs().max(dy.abs());
    if farthest <= reach || !farthest.is_finite() {
        (place, false)
    } else {
        let scale = reach / farthest;
        ([HALF + dx * scale, HALF + dy * scale], true)
    }
}

/// Draws the map for `view` from `terrain` with `marks`, the local Mario's last, on top.
#[must_use]
pub fn draw(terrain: &Terrain, view: &View, marks: &[Mark]) -> Picture {
    let mut canvas = Canvas([BACKDROP; SIDE * SIDE]);
    // Seen turned, the picture's corners reach out to its half diagonal; this reaches past.
    let reach = SIDE_LENGTH * UNITS_PER_PIXEL;
    // Whether the box about these points reaches the map: a floor or wall far larger than it
    // can cover it with every corner beyond it.
    let near = |points: &[[f32; 2]]| {
        let reaches = |values: &mut dyn Iterator<Item = f32>, middle: f32| {
            let (low, high) = values
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), value| {
                    (low.min(value), high.max(value))
                });
            high > middle - reach && low < middle + reach
        };
        reaches(&mut points.iter().map(|[x, _]| *x), view.center[0])
            && reaches(&mut points.iter().map(|[_, z]| *z), view.center[2])
    };
    for floor in &terrain.floors {
        if view.reaches(floor.low, floor.high, FLOORS_BELOW, FLOORS_ABOVE) && near(&floor.corners) {
            canvas.fill_triangle(
                floor.corners.map(|corner| view.place(corner)),
                FLOOR,
                |_| {},
            );
        }
    }
    for wall in &terrain.walls {
        if view.reaches(wall.low, wall.high, WALLS_BELOW, WALLS_ABOVE) && near(&wall.ends) {
            canvas.line(view.place(wall.ends[0]), view.place(wall.ends[1]), WALL);
        }
    }
    canvas.frame();

    let mut palette = [0; COLORS];
    for (place, rgb) in palette.iter_mut().zip(COLORS_FIXED) {
        *place = color(rgb);
    }
    let others: Vec<Placed> = marks
        .iter()
        .filter_map(|mark| Placed::of(mark, view))
        .collect();
    let inks = inks(&others, &mut palette);
    // Pings under the players, the tracked player over the others, and the local Mario over
    // everyone.
    let mut drawn: Vec<(&Placed, u8)> = others.iter().zip(inks).collect();
    drawn.sort_by_key(|(other, _)| match (other.ping, other.tracked) {
        (Some(_), _) => 0,
        (None, false) => 1,
        (None, true) => 2,
    });
    for (other, ink) in drawn {
        canvas.player(other, ink);
    }
    for mark in marks {
        if let Mark::You { yaw } = *mark {
            canvas.arrow([HALF, HALF], view.facing(yaw), YOU);
        }
    }
    Picture {
        pixels: canvas.packed(),
        palette,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BACKDROP, FIRST_PLAYER, FLOOR, FRAME, HALF, Mark, OUTLINE, Picture, SIDE, Terrain,
        UNITS_PER_PIXEL, View, WALL, YOU, color, draw, pixel_of,
    };
    use crate::game::Surface;
    use b3313_protocol::Outfit;

    /// The palette place of the pixel at `[column, row]`.
    fn pixel(picture: &Picture, column: usize, row: usize) -> Option<u8> {
        let byte = picture.pixels.get(row * SIDE / 2 + column / 2)?;
        Some(if column.is_multiple_of(2) {
            byte >> 4
        } else {
            byte & 0x0F
        })
    }

    fn palette(picture: &Picture, ink: u8) -> Option<u16> {
        picture.palette.get(usize::from(ink)).copied()
    }

    fn wall(from: [f32; 2], to: [f32; 2], low: f32, high: f32) -> Surface {
        Surface {
            corners: [
                [from[0], low, from[1]],
                [to[0], low, to[1]],
                [to[0], high, to[1]],
            ],
            normal_y: 0.0,
            kind: 0,
        }
    }

    fn floor(corners: [[f32; 2]; 3], y: f32) -> Surface {
        Surface {
            corners: corners.map(|[x, z]| [x, y, z]),
            normal_y: 1.0,
            kind: 0,
        }
    }

    /// Up on the map is +Z: the camera stands on the -Z side, looking toward +Z.
    fn looking_north(center: [f32; 3]) -> View {
        View::new(center, Some(i16::MIN))
    }

    #[test]
    fn the_camera_looking_toward_plus_z_puts_plus_z_up_and_plus_x_left() {
        let view = looking_north([1000.0, 0.0, 1000.0]);
        let half = HALF;
        let near = |[column, row]: [f32; 2], [c, r]: [f32; 2]| {
            (column - c).abs() < 1e-3 && (row - r).abs() < 1e-3
        };
        assert!(near(
            view.place([1000.0, 1000.0 + 10.0 * UNITS_PER_PIXEL]),
            [half, half - 10.0]
        ));
        assert!(near(
            view.place([1000.0 + 10.0 * UNITS_PER_PIXEL, 1000.0]),
            [half - 10.0, half]
        ));
        // Facing the way the camera looks is up the picture.
        let [column, row] = view.facing(0);
        assert!(column.abs() < 1e-6 && (row + 1.0).abs() < 1e-6);
        // A camera turned a quarter of the way about turns the map with it.
        let east = View::new([0.0; 3], Some(i16::MIN + 0x4000));
        assert!(near(
            east.place([10.0 * UNITS_PER_PIXEL, 0.0]),
            [half, half - 10.0]
        ));
        // With no camera, up is +Z as well.
        assert_eq!(View::new([0.0; 3], None).up, 0);
    }

    #[test]
    fn walls_and_floors_are_sorted_from_the_surfaces_and_ceilings_left_out() {
        let ceiling = Surface {
            corners: [[0.0, 300.0, 0.0], [100.0, 300.0, 0.0], [0.0, 300.0, 100.0]],
            normal_y: -1.0,
            kind: 0,
        };
        let terrain = Terrain::of(&[
            wall([0.0, 0.0], [500.0, 0.0], 0.0, 400.0),
            floor([[0.0, 0.0], [100.0, 0.0], [0.0, 100.0]], 0.0),
            ceiling,
        ]);
        assert_eq!((terrain.walls.len(), terrain.floors.len()), (1, 1));
        // An upright wall's longest side seen from above is the whole wall.
        let ends = terrain.walls.first().map(|wall| wall.ends);
        assert_eq!(ends.map(super::length), Some(500.0));
    }

    #[test]
    fn a_wall_at_marios_height_is_drawn_and_one_a_storey_above_is_not() {
        let center = [0.0, 0.0, 0.0];
        let ahead = 10.0 * UNITS_PER_PIXEL;
        let terrain = Terrain::of(&[
            wall([-1000.0, ahead], [1000.0, ahead], 0.0, 400.0),
            wall([-1000.0, -ahead], [1000.0, -ahead], 1000.0, 1400.0),
        ]);
        let picture = draw(&terrain, &looking_north(center), &[]);
        let half = SIDE / 2;
        assert_eq!(pixel(&picture, half + 5, half - 10), Some(WALL));
        assert_eq!(pixel(&picture, half + 5, half + 10), Some(BACKDROP));
        assert_eq!(pixel(&picture, 0, 0), Some(FRAME));
    }

    #[test]
    fn the_floor_under_mario_is_filled_and_one_overhead_is_not() {
        let big = 5000.0;
        let terrain = Terrain::of(&[
            floor([[-big, -big], [big, -big], [-big, big]], 0.0),
            floor([[big, big], [big, -big], [-big, big]], 500.0),
        ]);
        let picture = draw(&terrain, &looking_north([0.0, 0.0, 0.0]), &[]);
        // With +X to the left, the first floor's half is the lower right and upper left of the
        // picture's diagonal; the second, overhead, is left as the backdrop.
        assert_eq!(pixel(&picture, 40, 40), Some(FLOOR));
        assert_eq!(pixel(&picture, 20, 20), Some(BACKDROP));
    }

    #[test]
    fn players_are_arrows_in_their_colors_and_those_beyond_are_dots_at_the_edge()
    -> Result<(), &'static str> {
        let view = looking_north([0.0, 0.0, 0.0]);
        let (Some(red), Some(green)) = (Outfit::named("red"), Outfit::named("green")) else {
            return Err("red and green are outfits");
        };
        let near = 15.0 * UNITS_PER_PIXEL;
        let picture = draw(
            &Terrain::default(),
            &view,
            &[
                player([0.0, 0.0, near], red, false),
                Mark::Through {
                    position: [0.0, 0.0, -100_000.0],
                    outfit: green,
                    tracked: false,
                },
                Mark::You { yaw: 0 },
            ],
        );
        let half = SIDE / 2;
        assert_eq!(pixel(&picture, half, half), Some(YOU));
        assert_eq!(pixel(&picture, half, half - 15), Some(FIRST_PLAYER));
        assert_eq!(palette(&picture, FIRST_PLAYER), Some(color(red.cap())));
        // Far behind: a dot at the bottom edge, in the next color, outlined.
        let bottom = SIDE - 4;
        assert_eq!(pixel(&picture, half, bottom), Some(FIRST_PLAYER + 1));
        assert_eq!(
            palette(&picture, FIRST_PLAYER + 1),
            Some(color(green.cap()))
        );
        assert_eq!(pixel(&picture, half, bottom + 3), Some(OUTLINE));
        Ok(())
    }

    /// The palette place of the pixel where the world's point `[x, z]` is drawn.
    fn ink_at(picture: &Picture, view: &View, [x, z]: [f32; 2]) -> Option<u8> {
        let [column, row] = view
            .place([x, z])
            .map(|place| usize::try_from(pixel_of(place)));
        pixel(picture, column.ok()?, row.ok()?)
    }

    fn player(position: [f32; 3], outfit: Outfit, tracked: bool) -> Mark {
        Mark::Player {
            position,
            yaw: 0,
            outfit,
            tracked,
        }
    }

    /// More outfits than the palette has places: whoever has none is drawn in a color that is
    /// no outfit's, never in another player's, and the tracked player and those near enough to
    /// be arrows are given theirs before the dots at the edge.
    #[test]
    fn players_past_the_palettes_places_share_a_color_that_is_nobodys_outfit() {
        let view = looking_north([0.0; 3]);
        let outfits: Vec<Outfit> = Outfit::all().collect();
        let caps: Vec<u16> = outfits.iter().map(|outfit| color(outfit.cap())).collect();
        // Twelve players on the picture, ten pixels apart, the tracked one listed last.
        let places: Vec<[f32; 2]> = (0..12_u8)
            .map(|i| {
                let column = f32::from(i % 6) * 10.0 - 25.0;
                let row = if i < 6 { -12.0 } else { 12.0 };
                [column * UNITS_PER_PIXEL, row * UNITS_PER_PIXEL]
            })
            .collect();
        let mut marks: Vec<Mark> = places
            .iter()
            .zip(&outfits)
            .enumerate()
            .map(|(i, (&[x, z], &outfit))| player([x, 0.0, z], outfit, i == 11))
            .collect();
        marks.push(Mark::You { yaw: 0 });
        let picture = draw(&Terrain::default(), &view, &marks);
        let mut own = 0;
        for (i, (&place, outfit)) in places.iter().zip(&outfits).enumerate() {
            let ink = ink_at(&picture, &view, place);
            let shown = ink.and_then(|ink| palette(&picture, ink));
            let is_own = shown == Some(color(outfit.cap()));
            if is_own {
                own += 1;
            } else {
                // Not another player's outfit, and not the local Mario's color either.
                assert!(
                    shown.is_some_and(|shown| !caps.contains(&shown)),
                    "player {i}"
                );
                assert_ne!(ink, Some(YOU), "player {i}");
            }
            if i == 11 {
                assert!(is_own, "the tracked player keeps their color");
            }
        }
        assert_eq!(
            own,
            16 - 6,
            "every place after the fixed ones holds an outfit"
        );

        // Ten dots at the edge first, then one player on the picture: the one on the picture
        // has their own color.
        let mut marks: Vec<Mark> = outfits
            .iter()
            .take(10)
            .map(|&outfit| player([0.0, 0.0, -100_000.0], outfit, false))
            .collect();
        let Some(&last) = outfits.get(10) else {
            unreachable!("there are sixteen outfits");
        };
        let near = [0.0, 15.0 * UNITS_PER_PIXEL];
        marks.push(player([near[0], 0.0, near[1]], last, false));
        let picture = draw(&Terrain::default(), &view, &marks);
        let ink = ink_at(&picture, &view, near);
        assert_eq!(
            ink.and_then(|ink| palette(&picture, ink)),
            Some(color(last.cap()))
        );
    }

    /// The pixels of `ink` in each row of the picture, from the top.
    fn ink_per_row(picture: &Picture, ink: u8) -> Vec<usize> {
        (0..SIDE)
            .map(|row| {
                (0..SIDE)
                    .filter(|&column| pixel(picture, column, row) == Some(ink))
                    .count()
            })
            .collect()
    }

    /// The pixels of `ink` in the first and the last row that has any, from the top.
    fn ends(rows: &[usize]) -> Option<(usize, usize)> {
        let mut drawn = rows.iter().copied().filter(|&count| count > 0);
        let first = drawn.next()?;
        Some((first, drawn.next_back().unwrap_or(first)))
    }

    #[test]
    fn a_tracked_player_beyond_the_edge_is_an_arrow_there_pointing_toward_them()
    -> Result<(), &'static str> {
        let view = looking_north([0.0; 3]);
        let red = Outfit::named("red").ok_or("red is an outfit")?;
        for (z, tip_up) in [(100_000.0, true), (-100_000.0, false)] {
            // Facing away from the way to them: the arrow is the way to them, not their own.
            let mark = Mark::Player {
                position: [0.0, 0.0, z],
                yaw: if tip_up { i16::MIN } else { 0 },
                outfit: red,
                tracked: true,
            };
            let picture = draw(&Terrain::default(), &view, &[mark]);
            assert_eq!(palette(&picture, FIRST_PLAYER), Some(color(red.cap())));
            let rows = ink_per_row(&picture, FIRST_PLAYER);
            let (top, bottom) = ends(&rows).ok_or("the arrow is drawn")?;
            // An arrow's tip is narrower than its back; a dot's rows are all as wide.
            assert_eq!(top < bottom, tip_up, "toward {z}: {rows:?}");
            let drawn_in: Vec<usize> = (0..SIDE)
                .filter(|&row| rows.get(row).is_some_and(|&count| count > 0))
                .collect();
            let near_edge = |row: usize| if tip_up { row < 8 } else { row > SIDE - 8 };
            assert!(drawn_in.iter().all(|&row| near_edge(row)), "{drawn_in:?}");

            // Not tracked, the same player is a dot.
            let untracked = Mark::Player {
                position: [0.0, 0.0, z],
                yaw: 0,
                outfit: red,
                tracked: false,
            };
            let picture = draw(&Terrain::default(), &view, &[untracked]);
            let (top, bottom) =
                ends(&ink_per_row(&picture, FIRST_PLAYER)).ok_or("the dot is drawn")?;
            assert_eq!(top, bottom);
        }
        Ok(())
    }

    /// The pixels of `ink` between `inner` and `outer` pixels from `at`, `[column, row]`, in
    /// the four directions about it.
    fn ink_around(
        picture: &Picture,
        at: [usize; 2],
        (inner, outer): (usize, usize),
        ink: u8,
    ) -> [bool; 4] {
        let [column, row] = at;
        let found = |step: &dyn Fn(usize) -> Option<(usize, usize)>| {
            (inner..=outer).any(|distance| {
                step(distance).is_some_and(|(c, r)| pixel(picture, c, r) == Some(ink))
            })
        };
        [
            found(&|d| Some((column, row.checked_sub(d)?))),
            found(&|d| Some((column, row + d))),
            found(&|d| Some((column.checked_sub(d)?, row))),
            found(&|d| Some((column + d, row))),
        ]
    }

    #[test]
    fn a_tracked_player_on_the_picture_and_a_warp_toward_one_are_ringed_in_their_color()
    -> Result<(), &'static str> {
        let view = looking_north([0.0; 3]);
        let green = Outfit::named("green").ok_or("green is an outfit")?;
        let half = SIDE / 2;
        let ahead = 15.0 * UNITS_PER_PIXEL;
        let beside = 12.0 * UNITS_PER_PIXEL;
        let at_player = [half, half - 15];
        let at_warp = [half - 12, half];
        let marks = |tracked: bool| {
            [
                player([0.0, 0.0, ahead], green, tracked),
                Mark::Through {
                    position: [beside, 0.0, 0.0],
                    outfit: green,
                    tracked,
                },
            ]
        };
        let ringed = draw(&Terrain::default(), &view, &marks(true));
        let plain = draw(&Terrain::default(), &view, &marks(false));
        // A ring some five to seven pixels out, past the arrow's and the dot's outlines.
        for at in [at_player, at_warp] {
            assert_eq!(
                ink_around(&ringed, at, (5, 7), FIRST_PLAYER),
                [true; 4],
                "{at:?}"
            );
            assert_eq!(
                ink_around(&plain, at, (5, 7), FIRST_PLAYER),
                [false; 4],
                "{at:?}"
            );
        }
        // The arrow and the dot are still there, in the tracked player's color.
        assert_eq!(pixel(&ringed, half, half - 15), Some(FIRST_PLAYER));
        assert_eq!(pixel(&ringed, half - 12, half), Some(FIRST_PLAYER));
        assert_eq!(palette(&ringed, FIRST_PLAYER), Some(color(green.cap())));
        Ok(())
    }

    fn ping(position: [f32; 3], outfit: Outfit, pulse: f32) -> Mark {
        Mark::Ping {
            position,
            outfit,
            pulse,
        }
    }

    #[test]
    fn a_ping_is_a_ring_that_grows_about_its_place_in_its_players_color() -> Result<(), &'static str>
    {
        let view = looking_north([0.0; 3]);
        let gold = Outfit::named("gold").ok_or("gold is an outfit")?;
        let half = SIDE / 2;
        let at = [half, half - 15];
        let place = [0.0, 0.0, 15.0 * UNITS_PER_PIXEL];
        let early = draw(&Terrain::default(), &view, &[ping(place, gold, 0.0)]);
        let late = draw(&Terrain::default(), &view, &[ping(place, gold, 1.0)]);
        assert_eq!(palette(&early, FIRST_PLAYER), Some(color(gold.cap())));
        // The place itself, and a ring close about it at first and wide at the last.
        for picture in [&early, &late] {
            assert_eq!(pixel(picture, at[0], at[1]), Some(FIRST_PLAYER));
        }
        // A pixel or two out, as the place is at a corner of its pixel.
        assert_eq!(ink_around(&early, at, (1, 3), FIRST_PLAYER), [true; 4]);
        assert_eq!(ink_around(&early, at, (5, 8), FIRST_PLAYER), [false; 4]);
        assert_eq!(ink_around(&late, at, (6, 8), FIRST_PLAYER), [true; 4]);
        assert_eq!(ink_around(&late, at, (2, 4), FIRST_PLAYER), [false; 4]);

        // Far off, an arrow at the edge the way to it, as for a tracked player.
        let far = draw(
            &Terrain::default(),
            &view,
            &[ping([0.0, 0.0, 100_000.0], gold, 0.5)],
        );
        let rows = ink_per_row(&far, FIRST_PLAYER);
        let (top, bottom) = ends(&rows).ok_or("the arrow is drawn")?;
        assert!(top < bottom, "{rows:?}");
        let drawn_in = (0..SIDE).filter(|&row| rows.get(row).is_some_and(|&count| count > 0));
        assert!(drawn_in.into_iter().all(|row| row < 8));
        Ok(())
    }

    /// A ping takes no palette place a player would have: it wears its player's if they are on
    /// the picture, a free one if any is left, and else the gray that is no outfit's.
    #[test]
    fn a_ping_never_takes_a_players_color() -> Result<(), &'static str> {
        let view = looking_north([0.0; 3]);
        let outfits: Vec<Outfit> = Outfit::all().collect();
        let (Some(&first), Some(&eleventh)) = (outfits.first(), outfits.get(10)) else {
            return Err("there are sixteen outfits");
        };
        // Ten players in ten outfits fill every place; the ping, listed first, is another's.
        let mut marks = vec![ping([0.0, 0.0, 0.0], eleventh, 0.0)];
        marks.extend(outfits.iter().take(10).enumerate().map(|(i, &outfit)| {
            let along = (f32::from(u8::try_from(i).unwrap_or(0)) - 5.0) * 5.0 * UNITS_PER_PIXEL;
            player([along, 0.0, 20.0 * UNITS_PER_PIXEL], outfit, false)
        }));
        let picture = draw(&Terrain::default(), &view, &marks);
        let caps: Vec<u16> = outfits
            .iter()
            .take(10)
            .map(|outfit| color(outfit.cap()))
            .collect();
        let mut held: Vec<u16> = (6..16).filter_map(|ink| palette(&picture, ink)).collect();
        held.sort_unstable();
        let mut wanted = caps.clone();
        wanted.sort_unstable();
        assert_eq!(held, wanted, "every place holds a player's color");
        let ping_ink = ink_at(&picture, &view, [0.0, 0.0]);
        assert_eq!(ping_ink, Some(super::SHARED));

        // A ping of a player on the picture wears that player's color.
        let marks = [
            ping([0.0, 0.0, 0.0], first, 0.0),
            player([0.0, 0.0, 20.0 * UNITS_PER_PIXEL], first, false),
        ];
        let picture = draw(&Terrain::default(), &view, &marks);
        let ping_ink = ink_at(&picture, &view, [0.0, 0.0]);
        let player_ink = ink_at(&picture, &view, [0.0, 20.0 * UNITS_PER_PIXEL]);
        assert_eq!(ping_ink, player_ink);
        assert_eq!(ping_ink, Some(FIRST_PLAYER));
        Ok(())
    }

    #[test]
    fn two_players_300_units_apart_are_two_arrows() -> Result<(), &'static str> {
        let view = looking_north([0.0, 0.0, 0.0]);
        let (Some(red), Some(green)) = (Outfit::named("red"), Outfit::named("green")) else {
            return Err("red and green are outfits");
        };
        let aside = 3.0 * UNITS_PER_PIXEL;
        let picture = draw(
            &Terrain::default(),
            &view,
            &[
                player([aside, 0.0, 0.0], red, false),
                player([-aside, 0.0, 0.0], green, false),
            ],
        );
        // Three pixels either side of the middle: the two columns between are neither's.
        let half = SIDE / 2;
        for row in half - 6..half + 6 {
            for column in [half - 1, half] {
                let ink = pixel(&picture, column, row);
                assert!(ink != Some(FIRST_PLAYER) && ink != Some(FIRST_PLAYER + 1));
            }
        }
        assert_eq!(pixel(&picture, half - 3, half), Some(FIRST_PLAYER));
        assert_eq!(pixel(&picture, half + 3, half), Some(FIRST_PLAYER + 1));
        Ok(())
    }

    #[test]
    fn the_picture_packs_two_pixels_a_byte_left_high_then_the_palette() {
        let picture = draw(&Terrain::default(), &looking_north([0.0; 3]), &[]);
        let bytes = picture.bytes();
        assert_eq!(bytes.len(), SIDE * SIDE / 2 + 32);
        // The frame's top row, then a row of backdrop inside it.
        assert_eq!(bytes.first(), Some(&(FRAME << 4 | FRAME)));
        assert_eq!(bytes.get(SIDE / 2 + 1), Some(&(BACKDROP << 4 | BACKDROP)));
        assert_eq!(color([255, 255, 255]), 0xFFFF);
        assert_eq!(color([0, 0, 0]), 0x0001);
    }
}
