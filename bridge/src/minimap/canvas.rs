//! The picture as it is drawn: pixels set one palette place at a time, and the shapes the map
//! is made of, from walls and floors to each player's mark.

use super::{
    FRAME, LAST, OUTLINE, PING_RING_LEAST, PING_RING_MOST, PIXEL_BYTES, Placed, RING_RADIUS, SIDE,
    SIDE_LENGTH, outward, pixel_of, place_of, span,
};

/// The picture being drawn: a palette place for each pixel.
pub(super) struct Canvas(pub(super) [u8; SIDE * SIDE]);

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
    pub(super) fn fill_triangle(
        &mut self,
        corners: [[f32; 2]; 3],
        ink: u8,
        mut each: impl FnMut([i32; 2]),
    ) {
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
    pub(super) fn line(&mut self, from: [f32; 2], to: [f32; 2], ink: u8) {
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
    pub(super) fn arrow(&mut self, at: [f32; 2], facing: [f32; 2], ink: u8) {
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
    pub(super) fn player(&mut self, other: &Placed, ink: u8) {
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

    pub(super) fn frame(&mut self) {
        for i in 0..=LAST {
            for (column, row) in [(i, 0), (i, LAST), (0, i), (LAST, i)] {
                self.set(column, row, FRAME);
            }
        }
    }

    pub(super) fn packed(&self) -> [u8; PIXEL_BYTES] {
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
