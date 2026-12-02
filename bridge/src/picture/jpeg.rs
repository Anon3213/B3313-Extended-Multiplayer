//! The game's picture as a baseline JPEG file, which keeps a busy picture far smaller than a
//! PNG for a bot whose client takes only so much (`crate::mcp`). The bridge keeps its
//! dependencies few, so the encoder is its own, the plainest a reader takes: sequential DCT,
//! the standard's own example tables for quantizing and for Huffman codes (ITU T.81, Annex
//! K), and color halved each way, as a camera's are. A pixel's color then spans two of the
//! game's, which a model reading the picture never misses: what it reads is in the brightness.

/// The order the coefficients of a block are written in, zigzag from the top left: the place
/// in the block, row by row, of each in turn.
#[rustfmt::skip]
const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5,
    12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51,
    58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// How coarsely each coefficient of a block of brightness and of color is kept at quality
/// 50, row by row (Annex K.1); other qualities scale these.
#[rustfmt::skip]
const BRIGHTNESS_STEPS: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61,
    12, 12, 14, 19, 26, 58, 60, 55,
    14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62,
    18, 22, 37, 56, 68, 109, 103, 77,
    24, 35, 55, 64, 81, 104, 113, 92,
    49, 64, 78, 87, 103, 121, 120, 101,
    72, 92, 95, 98, 112, 100, 103, 99,
];
#[rustfmt::skip]
const COLOR_STEPS: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99,
    18, 21, 26, 66, 99, 99, 99, 99,
    24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
];

/// A Huffman table as the file states it: how many codes there are of each length from 1 to
/// 16 bits, and the symbols they stand for, shortest code first (Annex K.3).
struct Table {
    counts: [u8; 16],
    symbols: &'static [u8],
}

const BRIGHTNESS_DC: Table = Table {
    counts: [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0],
    symbols: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
};
const COLOR_DC: Table = Table {
    counts: [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0],
    symbols: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
};
#[rustfmt::skip]
const BRIGHTNESS_AC: Table = Table {
    counts: [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7D],
    symbols: &[
        0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51,
        0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1,
        0x15, 0x52, 0xD1, 0xF0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0A, 0x16, 0x17, 0x18,
        0x19, 0x1A, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39,
        0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57,
        0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x73, 0x74, 0x75,
        0x76, 0x77, 0x78, 0x79, 0x7A, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x92,
        0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7,
        0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3,
        0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8,
        0xD9, 0xDA, 0xE1, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1, 0xF2,
        0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA,
    ],
};
#[rustfmt::skip]
const COLOR_AC: Table = Table {
    counts: [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77],
    symbols: &[
        0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07,
        0x61, 0x71, 0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xA1, 0xB1, 0xC1, 0x09,
        0x23, 0x33, 0x52, 0xF0, 0x15, 0x62, 0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34, 0xE1, 0x25,
        0xF1, 0x17, 0x18, 0x19, 0x1A, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x35, 0x36, 0x37, 0x38,
        0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x53, 0x54, 0x55, 0x56,
        0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x73, 0x74,
        0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
        0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5,
        0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA,
        0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6,
        0xD7, 0xD8, 0xD9, 0xDA, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF2,
        0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA,
    ],
};

/// The AC symbols that end a block's coefficients and that skip sixteen zeros.
const END_OF_BLOCK: u8 = 0x00;
const SIXTEEN_ZEROS: u8 = 0xF0;
/// The largest coefficient the tables have a size for: eleven bits a DC difference, ten an AC
/// coefficient. A DC within this differs from the last by at most eleven bits.
const COEFFICIENT_MOST: i32 = 1023;

/// The side of a block, and of the square of pixels each block of color covers, halved each
/// way.
const BLOCK: usize = 8;
const MCU: usize = 2 * BLOCK;

/// A table's code for each symbol: its bits and how many there are, none for a symbol the
/// table lacks.
struct Codes([(u16, u8); 256]);

impl Codes {
    /// The codes the file's table stands for: each length's codes counted up from one past
    /// the last code of the length before, doubled (Annex C).
    fn of(table: &Table) -> Self {
        let mut codes = [(0, 0); 256];
        let mut symbols = table.symbols.iter();
        let mut code: u16 = 0;
        for (length, &count) in (1..=16).zip(&table.counts) {
            for _ in 0..count {
                if let Some(slot) = symbols
                    .next()
                    .and_then(|&symbol| codes.get_mut(usize::from(symbol)))
                {
                    *slot = (code, length);
                }
                code = code.wrapping_add(1);
            }
            code <<= 1;
        }
        Self(codes)
    }

    fn get(&self, symbol: u8) -> (u16, u8) {
        // Every symbol a block can need is in the standard's tables, as a test checks.
        self.0.get(usize::from(symbol)).copied().unwrap_or_default()
    }
}

/// Bits written one after another, the first in each byte's highest place, with a zero byte
/// after every 0xFF so that none reads as a marker.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    held: u32,
    count: u32,
}

impl Bits {
    /// Writes the lowest `count` bits of `value`, highest first: at most 16 at once.
    fn put(&mut self, value: u32, count: u8) {
        let count = u32::from(count);
        self.held = self.held << count | value & ((1 << count) - 1);
        self.count += count;
        while self.count >= 8 {
            self.count -= 8;
            let [.., byte] = (self.held >> self.count).to_be_bytes();
            self.bytes.push(byte);
            if byte == 0xFF {
                self.bytes.push(0);
            }
        }
        self.held &= (1 << self.count) - 1;
    }

    /// Ends the data on a whole byte, filled with ones.
    fn finish(mut self) -> Vec<u8> {
        if self.count > 0 {
            let fill = u8::try_from(8 - self.count).unwrap_or_default();
            self.put(0xFF, fill);
        }
        self.bytes
    }
}

/// How many bits a coefficient's size says it takes, and the bits written for it: the value
/// itself if above 0, else one less than it, both kept to that many bits (F.1.2.1).
fn size_and_bits(value: i32) -> (u8, u32) {
    let size = u8::try_from(32 - value.unsigned_abs().leading_zeros()).unwrap_or_default();
    let bits = if value < 0 { value - 1 } else { value };
    (size, bits.cast_unsigned())
}

/// The steps a coefficient is divided by at `quality`, from 1 to 100, scaled from the
/// standard's as the Independent JPEG Group's library scales them, so that a quality means
/// what it does elsewhere.
fn steps(base: &[u8; 64], quality: u8) -> [u16; 64] {
    let quality = u32::from(quality.clamp(1, 100));
    let percent = if quality < 50 {
        5000 / quality
    } else {
        200 - quality * 2
    };
    base.map(|step| {
        let scaled = (u32::from(step) * percent + 50) / 100;
        u16::try_from(scaled.clamp(1, 255)).unwrap_or(255)
    })
}

/// The nearest whole number to `value`.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a float's cast saturates and every value here is a coefficient or a color, far \
              inside i32; there is no checked conversion from a float"
)]
fn rounded(value: f32) -> i32 {
    value.round() as i32
}

/// The cosines the DCT weighs a block by: `[frequency][place]`, with the standard's scale of
/// one half, and of one over the square root of two more for the first frequency, folded in.
fn cosines() -> [[f32; BLOCK]; BLOCK] {
    let mut table = [[0.0; BLOCK]; BLOCK];
    for (frequency, row) in (0_u16..).zip(&mut table) {
        let scale = if frequency == 0 {
            std::f32::consts::FRAC_1_SQRT_2 / 2.0
        } else {
            0.5
        };
        for (place, weight) in (0_u16..).zip(row) {
            let angle = f32::from((2 * place + 1) * frequency) * std::f32::consts::PI / 16.0;
            *weight = scale * angle.cos();
        }
    }
    table
}

/// One of the picture's three planes, brightness or a color, each pixel a value about 0 that
/// a byte's 0 to 255 is -128 to 127 of; `width` by however many rows it has.
struct Plane {
    width: usize,
    values: Vec<f32>,
}

impl Plane {
    fn at(&self, x: usize, y: usize) -> f32 {
        self.values
            .get(y * self.width + x)
            .copied()
            .unwrap_or_default()
    }

    /// The block whose top left is at `x`, `y`, row by row.
    fn block(&self, x: usize, y: usize) -> [f32; 64] {
        let mut block = [0.0; 64];
        for (place, value) in block.iter_mut().enumerate() {
            *value = self.at(x + place % BLOCK, y + place / BLOCK);
        }
        block
    }

    /// The plane at half its width and height, each value the mean of the four it covers.
    fn halved(&self, height: usize) -> Self {
        let width = self.width / 2;
        let mut values = Vec::with_capacity(width * height / 2);
        for y in (0..height).step_by(2) {
            for x in (0..self.width).step_by(2) {
                let four =
                    self.at(x, y) + self.at(x + 1, y) + self.at(x, y + 1) + self.at(x + 1, y + 1);
                values.push(four / 4.0);
            }
        }
        Self { width, values }
    }
}

/// The picture's brightness and its two colors (JFIF's YCbCr), at sizes made up to whole
/// squares of `MCU` by repeating the last column and row.
fn planes(width: usize, height: usize, rgb: &[u8], padded: (usize, usize)) -> [Plane; 3] {
    let (padded_width, padded_height) = padded;
    let mut planes = [(); 3].map(|()| Plane {
        width: padded_width,
        values: Vec::with_capacity(padded_width * padded_height),
    });
    for y in 0..padded_height {
        for x in 0..padded_width {
            let place =
                (y.min(height.saturating_sub(1)) * width + x.min(width.saturating_sub(1))) * 3;
            let pixel = rgb.get(place..place + 3).unwrap_or(&[0, 0, 0]);
            let [red, green, blue] =
                [0, 1, 2].map(|at| f32::from(pixel.get(at).copied().unwrap_or_default()));
            let [brightness, blueness, redness] = &mut planes;
            brightness
                .values
                .push(0.299 * red + 0.587 * green + 0.114 * blue - 128.0);
            blueness
                .values
                .push(-0.168_736 * red - 0.331_264 * green + 0.5 * blue);
            redness
                .values
                .push(0.5 * red - 0.418_688 * green - 0.081_312 * blue);
        }
    }
    planes
}

/// Writes blocks of one plane after another, each against the DC of the last of its plane.
struct Writer {
    cosines: [[f32; BLOCK]; BLOCK],
    bits: Bits,
}

/// How one plane's blocks are written: its quantizing steps, its Huffman codes, and the DC of
/// its last block, which the next is written against.
struct Coding {
    steps: [u16; 64],
    dc: Codes,
    ac: Codes,
    last_dc: i32,
}

impl Writer {
    /// The block's coefficients, row by row of frequency, quantized by `steps`.
    fn quantized(&self, block: &[f32; 64], steps: &[u16; 64]) -> [i32; 64] {
        // Across each row first, then down each column of what that gave.
        let mut across = [0.0; 64];
        for (place, value) in across.iter_mut().enumerate() {
            let (row, frequency) = (place / BLOCK, place % BLOCK);
            let weights = self.cosines.get(frequency).copied().unwrap_or_default();
            let row = block
                .get(row * BLOCK..(row + 1) * BLOCK)
                .unwrap_or_default();
            *value = weights
                .iter()
                .zip(row)
                .map(|(weight, pixel)| weight * pixel)
                .sum();
        }
        let mut quantized = [0; 64];
        for (place, value) in quantized.iter_mut().enumerate() {
            let (down, frequency) = (place / BLOCK, place % BLOCK);
            let weights = self.cosines.get(down).copied().unwrap_or_default();
            let column = (0..BLOCK).map(|row| {
                across
                    .get(row * BLOCK + frequency)
                    .copied()
                    .unwrap_or_default()
            });
            let coefficient: f32 = weights
                .iter()
                .zip(column)
                .map(|(weight, value)| weight * value)
                .sum();
            let step = f32::from(steps.get(place).copied().unwrap_or(1));
            *value = rounded(coefficient / step).clamp(-COEFFICIENT_MOST, COEFFICIENT_MOST);
        }
        quantized
    }

    fn symbol(&mut self, codes: &Codes, symbol: u8) {
        let (code, length) = codes.get(symbol);
        self.bits.put(u32::from(code), length);
    }

    /// Writes one block: its DC as the difference from the last, then the AC coefficients in
    /// zigzag order as runs of zeros and the value that ends each.
    fn block(&mut self, block: &[f32; 64], coding: &mut Coding) {
        let quantized = self.quantized(block, &coding.steps);
        let ordered = ZIGZAG.map(|place| {
            quantized
                .get(usize::from(place))
                .copied()
                .unwrap_or_default()
        });
        let [dc, ac @ ..] = ordered;
        let (size, bits) = size_and_bits(dc - coding.last_dc);
        coding.last_dc = dc;
        self.symbol(&coding.dc, size);
        self.bits.put(bits, size);
        let mut zeros: u8 = 0;
        for value in ac {
            if value == 0 {
                zeros += 1;
                continue;
            }
            while zeros >= 16 {
                self.symbol(&coding.ac, SIXTEEN_ZEROS);
                zeros -= 16;
            }
            let (size, bits) = size_and_bits(value);
            self.symbol(&coding.ac, zeros << 4 | size);
            self.bits.put(bits, size);
            zeros = 0;
        }
        if zeros > 0 {
            self.symbol(&coding.ac, END_OF_BLOCK);
        }
    }
}

/// A marker's segment: the marker, then the length of what follows, counting itself.
fn segment(file: &mut Vec<u8>, marker: u8, data: &[u8]) {
    file.extend([0xFF, marker]);
    let length = u16::try_from(data.len() + 2).unwrap_or(u16::MAX);
    file.extend(length.to_be_bytes());
    file.extend(data);
}

/// A picture of `width` by `height` pixels as a baseline JPEG file of `quality`, from 1 to
/// 100. `rgb` holds each pixel's red, green and blue from the top left, row by row; a pixel
/// it lacks is black. Each side is at most 65535.
#[must_use]
pub fn jpeg(width: u16, height: u16, rgb: &[u8], quality: u8) -> Vec<u8> {
    let (columns, rows) = (usize::from(width), usize::from(height));
    let padded = (columns.next_multiple_of(MCU), rows.next_multiple_of(MCU));
    let [brightness, blueness, redness] = planes(columns, rows, rgb, padded);
    let colors = [blueness.halved(padded.1), redness.halved(padded.1)];

    let brightness_steps = steps(&BRIGHTNESS_STEPS, quality);
    let color_steps = steps(&COLOR_STEPS, quality);
    let mut file = vec![0xFF, 0xD8];
    // JFIF 1.01, which says the planes are YCbCr, with square pixels.
    segment(&mut file, 0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    let mut tables = Vec::new();
    for (id, steps) in [(0, &brightness_steps), (1, &color_steps)] {
        tables.push(id);
        tables.extend(ZIGZAG.map(|place| {
            let step = steps.get(usize::from(place)).copied().unwrap_or(1);
            u8::try_from(step).unwrap_or(u8::MAX)
        }));
    }
    segment(&mut file, 0xDB, &tables);
    // Eight bits a sample; brightness at full size, the two colors at half each way.
    let mut frame = vec![8];
    frame.extend(height.to_be_bytes());
    frame.extend(width.to_be_bytes());
    frame.extend([3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    segment(&mut file, 0xC0, &frame);
    let mut huffman = Vec::new();
    for (class_and_id, table) in [
        (0x00, &BRIGHTNESS_DC),
        (0x10, &BRIGHTNESS_AC),
        (0x01, &COLOR_DC),
        (0x11, &COLOR_AC),
    ] {
        huffman.push(class_and_id);
        huffman.extend(table.counts);
        huffman.extend(table.symbols);
    }
    segment(&mut file, 0xC4, &huffman);
    // All three planes, each with its tables, every coefficient, nothing successive.
    segment(&mut file, 0xDA, &[3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);

    let coding = |steps, dc, ac| Coding {
        steps,
        dc: Codes::of(dc),
        ac: Codes::of(ac),
        last_dc: 0,
    };
    let mut brightness_coding = coding(brightness_steps, &BRIGHTNESS_DC, &BRIGHTNESS_AC);
    let mut color_codings = [
        coding(color_steps, &COLOR_DC, &COLOR_AC),
        coding(color_steps, &COLOR_DC, &COLOR_AC),
    ];
    let mut writer = Writer {
        cosines: cosines(),
        bits: Bits::default(),
    };
    // Each square of `MCU` in turn: its four blocks of brightness, then one of each color.
    for top in (0..padded.1).step_by(MCU) {
        for left in (0..padded.0).step_by(MCU) {
            for (x, y) in [(0, 0), (BLOCK, 0), (0, BLOCK), (BLOCK, BLOCK)] {
                writer.block(&brightness.block(left + x, top + y), &mut brightness_coding);
            }
            for (plane, coding) in colors.iter().zip(&mut color_codings) {
                writer.block(&plane.block(left / 2, top / 2), coding);
            }
        }
    }
    file.extend(writer.bits.finish());
    file.extend([0xFF, 0xD9]);
    file
}

#[cfg(test)]
mod tests {
    use super::{BRIGHTNESS_AC, BRIGHTNESS_DC, COLOR_AC, COLOR_DC, Codes, jpeg};
    use std::collections::HashMap;
    use std::f64::consts::{FRAC_1_SQRT_2, PI};

    /// The order coefficients come in, found by walking the block's diagonals from the top
    /// left, up the even ones and down the odd: apart from the encoder's table.
    fn zigzag() -> Vec<usize> {
        let mut order = Vec::new();
        for sum in 0..15_usize {
            let mut diagonal: Vec<usize> = (0..8)
                .filter_map(|row| {
                    let column = sum.checked_sub(row)?;
                    (column < 8).then_some(row * 8 + column)
                })
                .collect();
            if sum % 2 == 0 {
                diagonal.reverse();
            }
            order.extend(diagonal);
        }
        order
    }

    fn float(number: usize) -> f64 {
        u32::try_from(number).map_or(f64::NAN, f64::from)
    }

    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the value is clamped to a byte's range first; there is no checked conversion \
                  from a float"
    )]
    fn byte(value: f64) -> u8 {
        value.round().clamp(0.0, 255.0) as u8
    }

    /// A Huffman table's symbols by their codes' length and bits.
    type CodeMap = HashMap<(u8, u16), u8>;

    /// A Huffman table's codes, as the file states them.
    fn huffman(counts: &[u8], symbols: &[u8]) -> CodeMap {
        let mut table = HashMap::new();
        let mut symbols = symbols.iter();
        let mut code: u16 = 0;
        for (length, &count) in (1..=16_u8).zip(counts) {
            for _ in 0..count {
                if let Some(&symbol) = symbols.next() {
                    table.insert((length, code), symbol);
                }
                code += 1;
            }
            code <<= 1;
        }
        table
    }

    /// The bits of the coded data, highest first, with the zero after each 0xFF taken out.
    struct Reader {
        bytes: Vec<u8>,
        at: usize,
    }

    impl Reader {
        /// The coded data at the start of `file`, up to the marker that ends it: and how many
        /// of the file's bytes it took.
        fn of(file: &[u8]) -> Result<(Self, usize), String> {
            let mut bytes = Vec::new();
            let mut at = 0;
            loop {
                let byte = *file.get(at).ok_or("the coded data has no end")?;
                if byte != 0xFF {
                    bytes.push(byte);
                    at += 1;
                    continue;
                }
                match file.get(at + 1) {
                    Some(0) => {
                        bytes.push(0xFF);
                        at += 2;
                    }
                    Some(_) => return Ok((Self { bytes, at: 0 }, at)),
                    None => return Err("the coded data ends in 0xFF".to_owned()),
                }
            }
        }

        fn bit(&mut self) -> Result<u16, String> {
            let byte = self.bytes.get(self.at / 8).ok_or("ran out of coded data")?;
            let bit = u16::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
            Ok(bit)
        }

        fn symbol(&mut self, table: &CodeMap) -> Result<u8, String> {
            let mut code = 0;
            for length in 1..=16 {
                code = code << 1 | self.bit()?;
                if let Some(&symbol) = table.get(&(length, code)) {
                    return Ok(symbol);
                }
            }
            Err("a code no table has".to_owned())
        }

        /// A coefficient of `size` bits: those of one below 0 are one less than it (F.2.2.1).
        fn value(&mut self, size: u8) -> Result<i32, String> {
            let mut bits = 0;
            for _ in 0..size {
                bits = bits << 1 | i32::from(self.bit()?);
            }
            Ok(if size > 0 && bits < 1 << (size - 1) {
                bits - (1 << size) + 1
            } else {
                bits
            })
        }
    }

    /// A block's pixels from its coefficients, row by row of each.
    fn inverse(coefficients: &[f64; 64]) -> [f64; 64] {
        let scale = |frequency: usize| if frequency == 0 { FRAC_1_SQRT_2 } else { 1.0 };
        let mut pixels = [0.0; 64];
        for (place, pixel) in pixels.iter_mut().enumerate() {
            let (y, x) = (place / 8, place % 8);
            let mut sum = 0.0;
            for (frequency, coefficient) in coefficients.iter().enumerate() {
                let (down, across) = (frequency / 8, frequency % 8);
                sum += scale(across)
                    * scale(down)
                    * coefficient
                    * (float((2 * x + 1) * across) * PI / 16.0).cos()
                    * (float((2 * y + 1) * down) * PI / 16.0).cos();
            }
            *pixel = sum / 4.0 + 128.0;
        }
        pixels
    }

    /// A plane of samples, `width` across.
    struct Plane {
        width: usize,
        samples: Vec<f64>,
    }

    impl Plane {
        fn at(&self, x: usize, y: usize) -> f64 {
            self.samples
                .get(y * self.width + x)
                .copied()
                .unwrap_or(f64::NAN)
        }
    }

    /// A plane of the frame: its id, how many blocks across and down it has in each square
    /// the planes are coded in, and its quantizing table's id.
    struct Component {
        id: u8,
        across: usize,
        down: usize,
        steps: u8,
    }

    /// What a baseline JPEG file holds, read as any viewer reads one, written apart from
    /// the encoder.
    struct Decoded {
        width: usize,
        height: usize,
        /// The markers in the order they come, after the start of the image.
        markers: Vec<u8>,
        /// The quantizing tables by id, row by row.
        steps: HashMap<u8, Vec<u16>>,
        /// Each plane's id and blocks across and down a square.
        sampling: Vec<(u8, usize, usize)>,
        brightness: Vec<u8>,
        rgb: Vec<u8>,
    }

    /// The frame's size and planes.
    fn frame(data: &[u8]) -> Result<(usize, usize, Vec<Component>), String> {
        let [8, high, low, wide, narrow, count, rest @ ..] = data else {
            return Err("not a frame of 8 bits a sample".to_owned());
        };
        let components = rest
            .as_chunks::<3>()
            .0
            .iter()
            .take(usize::from(*count))
            .map(|&[id, sampling, steps]| Component {
                id,
                across: usize::from(sampling >> 4),
                down: usize::from(sampling & 15),
                steps,
            })
            .collect::<Vec<_>>();
        if components.len() != usize::from(*count) {
            return Err("a plane cut short".to_owned());
        }
        Ok((
            usize::from(u16::from_be_bytes([*wide, *narrow])),
            usize::from(u16::from_be_bytes([*high, *low])),
            components,
        ))
    }

    /// What the file said before its scan: the coefficients' order, and the quantizing and
    /// the Huffman tables by id.
    struct Known<'a> {
        order: &'a [usize],
        steps: &'a HashMap<u8, Vec<u16>>,
        tables: &'a HashMap<u8, CodeMap>,
    }

    /// Reads one block's coefficients, its DC against `prediction`, which it updates, each
    /// multiplied back by its `steps`.
    fn block(
        reader: &mut Reader,
        codes: (&CodeMap, &CodeMap),
        prediction: &mut i32,
        steps: &[u16],
        order: &[usize],
    ) -> Result<[f64; 64], String> {
        let (dc, ac) = codes;
        let step = |place: usize| steps.get(place).map_or(f64::NAN, |&step| f64::from(step));
        let mut coefficients = [0.0; 64];
        let size = reader.symbol(dc)?;
        *prediction += reader.value(size)?;
        if let Some(first) = coefficients.first_mut() {
            *first = f64::from(*prediction) * step(0);
        }
        let mut k = 1;
        while k < 64 {
            let symbol = reader.symbol(ac)?;
            let (run, size) = (symbol >> 4, symbol & 15);
            if size == 0 {
                if run == 15 {
                    k += 16;
                    continue;
                }
                break;
            }
            k += usize::from(run);
            let &place = order.get(k).ok_or("past the block")?;
            let value = f64::from(reader.value(size)?);
            *coefficients.get_mut(place).ok_or("no place")? = value * step(place);
            k += 1;
        }
        Ok(coefficients)
    }

    /// Reads the scan whose header is `data` and whose coded data begins `rest`: each plane
    /// of the frame, and how many bytes of `rest` the coded data took.
    fn scan(
        data: &[u8],
        rest: &[u8],
        frame: &(usize, usize, Vec<Component>),
        known: &Known<'_>,
    ) -> Result<(Vec<Plane>, usize), String> {
        let (width, height, components) = frame;
        let (&count, chosen) = data.split_first().ok_or("an empty scan")?;
        // Each plane's tables: DC, then AC.
        let mut coding = HashMap::new();
        for &[id, which] in chosen.as_chunks::<2>().0.iter().take(usize::from(count)) {
            coding.insert(id, (which >> 4, 0x10 | which & 15));
        }
        let most_across = components.iter().map(|c| c.across).max().unwrap_or(1);
        let most_down = components.iter().map(|c| c.down).max().unwrap_or(1);
        let squares_across = width.div_ceil(8 * most_across);
        let squares_down = height.div_ceil(8 * most_down);
        let mut planes: Vec<Plane> = components
            .iter()
            .map(|component| {
                let blocks = squares_across * component.across * squares_down * component.down;
                Plane {
                    width: squares_across * component.across * 8,
                    samples: vec![0.0; blocks * 64],
                }
            })
            .collect();
        let (mut reader, used) = Reader::of(rest)?;
        let mut predictions = vec![0; components.len()];
        for square_down in 0..squares_down {
            for square_across in 0..squares_across {
                let planes = components.iter().zip(&mut planes).zip(&mut predictions);
                for ((component, plane), prediction) in planes {
                    let &(dc, ac) = coding.get(&component.id).ok_or("no tables")?;
                    let dc = known.tables.get(&dc).ok_or("no DC table")?;
                    let ac = known.tables.get(&ac).ok_or("no AC table")?;
                    let steps = known.steps.get(&component.steps).ok_or("no steps")?;
                    for down in 0..component.down {
                        for across in 0..component.across {
                            let coefficients =
                                block(&mut reader, (dc, ac), prediction, steps, known.order)?;
                            let left = (square_across * component.across + across) * 8;
                            let top = (square_down * component.down + down) * 8;
                            for (place, pixel) in inverse(&coefficients).into_iter().enumerate() {
                                let index = (top + place / 8) * plane.width + left + place % 8;
                                *plane.samples.get_mut(index).ok_or("off the plane")? = pixel;
                            }
                        }
                    }
                }
            }
        }
        // What is left is the last byte's filling, all ones.
        let left = reader.bytes.len() * 8 - reader.at;
        if left >= 8 || (0..left).any(|_| reader.bit() != Ok(1)) {
            return Err(format!("{left} bits left over, or not ones"));
        }
        Ok((planes, used))
    }

    fn decode(file: &[u8]) -> Result<Decoded, String> {
        if file.get(..2) != Some(&[0xFF, 0xD8][..]) {
            return Err("no start of image".to_owned());
        }
        let order = zigzag();
        let mut steps = HashMap::new();
        let mut tables = HashMap::new();
        let mut frame_seen = None;
        let mut planes: Vec<Plane> = Vec::new();
        let mut markers = Vec::new();
        let mut at = 2;
        loop {
            let (Some(0xFF), Some(&marker)) = (file.get(at), file.get(at + 1)) else {
                return Err(format!("no marker at {at}"));
            };
            markers.push(marker);
            if marker == 0xD9 {
                break;
            }
            let length = file.get(at + 2..at + 4).ok_or("no length")?;
            let length = usize::from(u16::from_be_bytes([
                *length.first().ok_or("no length")?,
                *length.get(1).ok_or("no length")?,
            ]));
            let data = file
                .get(at + 4..at + 2 + length)
                .ok_or("a segment cut short")?;
            at += 2 + length;
            match marker {
                0xDB => {
                    for table in data.chunks(65) {
                        let (&id, values) = table.split_first().ok_or("an empty table")?;
                        if id >> 4 != 0 || values.len() != 64 {
                            return Err("not a table of 64 bytes".to_owned());
                        }
                        let mut natural = vec![0; 64];
                        for (&place, &value) in order.iter().zip(values) {
                            *natural.get_mut(place).ok_or("no place")? = u16::from(value);
                        }
                        steps.insert(id, natural);
                    }
                }
                0xC4 => {
                    let mut rest = data;
                    while let Some((&which, after)) = rest.split_first() {
                        let counts = after.get(..16).ok_or("no counts")?;
                        let total = counts
                            .iter()
                            .map(|&count| usize::from(count))
                            .sum::<usize>();
                        let symbols = after.get(16..16 + total).ok_or("no symbols")?;
                        tables.insert(which, huffman(counts, symbols));
                        rest = after.get(16 + total..).unwrap_or_default();
                    }
                }
                0xC0 => frame_seen = Some(frame(data)?),
                0xDA => {
                    let frame = frame_seen.as_ref().ok_or("no frame")?;
                    let known = Known {
                        order: &order,
                        steps: &steps,
                        tables: &tables,
                    };
                    let rest = file.get(at..).unwrap_or_default();
                    let (scanned, used) = scan(data, rest, frame, &known)?;
                    planes = scanned;
                    at += used;
                }
                _ => {}
            }
        }
        let frame = frame_seen.ok_or("no frame")?;
        let (brightness, rgb) = pixels(&frame, &planes);
        let (width, height, components) = frame;
        Ok(Decoded {
            width,
            height,
            markers,
            steps,
            sampling: components
                .iter()
                .map(|c| (c.id, c.across, c.down))
                .collect(),
            brightness,
            rgb,
        })
    }

    /// The frame's pixels from its planes, each color sample spread over the pixels it
    /// covers: their brightness, and their red, green and blue (JFIF's conversion).
    fn pixels(frame: &(usize, usize, Vec<Component>), planes: &[Plane]) -> (Vec<u8>, Vec<u8>) {
        let (width, height, components) = frame;
        let most_across = components.iter().map(|c| c.across).max().unwrap_or(1);
        let most_down = components.iter().map(|c| c.down).max().unwrap_or(1);
        let sample = |index: usize, x: usize, y: usize| {
            let component = components.get(index);
            let (across, down) = component.map_or((1, 1), |c| (c.across, c.down));
            planes.get(index).map_or(f64::NAN, |plane| {
                plane.at(x * across / most_across, y * down / most_down)
            })
        };
        let mut brightness = Vec::new();
        let mut rgb = Vec::new();
        for y in 0..*height {
            for x in 0..*width {
                let luma = sample(0, x, y);
                let (blue, red) = (sample(1, x, y) - 128.0, sample(2, x, y) - 128.0);
                brightness.push(byte(luma));
                rgb.extend([
                    byte(luma + 1.402 * red),
                    byte(luma - 0.344_136 * blue - 0.714_136 * red),
                    byte(luma + 1.772 * blue),
                ]);
            }
        }
        (brightness, rgb)
    }

    /// Bytes with no pattern to them, the same each time.
    fn noise(length: usize) -> Vec<u8> {
        let mut state = 0x1234_5678_u32;
        (0..length)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let [top, ..] = state.to_be_bytes();
                top
            })
            .collect()
    }

    /// The largest and the mean difference between two pictures' bytes.
    fn differences(one: &[u8], other: &[u8]) -> (u8, f64) {
        let apart: Vec<u8> = one.iter().zip(other).map(|(a, b)| a.abs_diff(*b)).collect();
        let sum: u32 = apart.iter().map(|&apart| u32::from(apart)).sum();
        let most = apart.iter().copied().max().unwrap_or_default();
        (most, f64::from(sum) / float(apart.len().max(1)))
    }

    #[test]
    fn the_file_says_its_size_its_planes_and_the_standards_steps() -> Result<(), String> {
        // A size no whole number of squares of 16, which the file states as it is.
        let file = jpeg(17, 9, &[90; 17 * 9 * 3], 50);
        assert_eq!(file.last_chunk(), Some(&[0xFF, 0xD9]));
        let decoded = decode(&file)?;
        assert_eq!((decoded.width, decoded.height), (17, 9));
        // JFIF's header, the tables, the frame, the codes, the scan and the end.
        assert_eq!(decoded.markers, [0xE0, 0xDB, 0xC0, 0xC4, 0xDA, 0xD9]);
        assert_eq!(file.get(6..11), Some(&b"JFIF\0"[..]));
        // Brightness at full size, the two colors at half each way.
        assert_eq!(decoded.sampling, [(1, 2, 2), (2, 1, 1), (3, 1, 1)]);
        // Quality 50 is the standard's own example table (T.81, Table K.1), row by row.
        let brightness = decoded.steps.get(&0).ok_or("no brightness table")?;
        assert_eq!(
            brightness.get(..8),
            Some(&[16, 11, 10, 16, 24, 40, 51, 61][..])
        );
        assert_eq!(brightness.get(8..10), Some(&[12, 12][..]));
        assert_eq!(brightness.last(), Some(&99));
        let color = decoded.steps.get(&1).ok_or("no color table")?;
        assert_eq!(color.get(..5), Some(&[17, 18, 24, 47, 99][..]));
        // Quality 100 keeps every coefficient to the nearest whole; 25 doubles 50's steps.
        let finest = decode(&jpeg(8, 8, &[0; 192], 100))?;
        assert!(finest.steps.values().flatten().all(|&step| step == 1));
        let coarse = decode(&jpeg(8, 8, &[0; 192], 25))?;
        assert_eq!(
            coarse.steps.get(&0).and_then(|steps| steps.first()),
            Some(&32)
        );
        Ok(())
    }

    #[test]
    fn a_flat_picture_reads_back_as_its_color() -> Result<(), String> {
        for color in [
            [0, 0, 0],
            [255, 255, 255],
            [128, 128, 128],
            [200, 40, 90],
            [255, 0, 0],
        ] {
            let rgb = color.repeat(23 * 19);
            let decoded = decode(&jpeg(23, 19, &rgb, 90))?;
            assert_eq!(decoded.rgb.len(), rgb.len());
            let (most, _) = differences(&decoded.rgb, &rgb);
            assert!(most <= 2, "{color:?} read back {most} off");
        }
        Ok(())
    }

    #[test]
    fn a_picture_reads_back_with_its_colors_where_they_were() -> Result<(), String> {
        // Red grows to the right, green downward, and blue is on in squares of eight.
        let mut rgb = Vec::new();
        for y in 0..48_u8 {
            for x in 0..64_u8 {
                let blue = if (x / 8 + y / 8) % 2 == 0 { 220 } else { 30 };
                rgb.extend([x * 4, y * 5, blue]);
            }
        }
        let fine = decode(&jpeg(64, 48, &rgb, 95))?;
        // Color halved each way is one color for two pixels of red that differ by 4, and so
        // some 2 off either way, which is most of what is lost at this quality.
        let (most, mean) = differences(&fine.rgb, &rgb);
        assert!(
            most <= 12 && mean < 3.0,
            "{most} at most, {mean} on average"
        );
        let pixel = |x: usize, y: usize| fine.rgb.get((y * 64 + x) * 3..(y * 64 + x) * 3 + 3);
        assert!(
            pixel(60, 2)
                .zip(pixel(3, 2))
                .is_some_and(|(right, left)| right > left)
        );
        assert!(
            pixel(2, 44)
                .zip(pixel(2, 3))
                .is_some_and(|(low, high)| low.get(1) > high.get(1))
        );
        // A lower quality reads back further from it, and makes a smaller file.
        let rough = jpeg(64, 48, &rgb, 20);
        let (_, rough_mean) = differences(&decode(&rough)?.rgb, &rgb);
        assert!(rough_mean > mean, "{rough_mean} against {mean}");
        assert!(rough.len() < jpeg(64, 48, &rgb, 95).len());
        Ok(())
    }

    #[test]
    fn a_busy_picture_keeps_its_brightness_at_full_quality() -> Result<(), String> {
        let rgb = noise(48 * 32 * 3);
        let file = jpeg(48, 32, &rgb, 100);
        // Coded data so busy has bytes of 0xFF, each followed by a zero so as not to be a
        // marker: the decoder takes any other for the end of the data.
        assert!(file.windows(2).any(|two| two == [0xFF, 0]));
        let decoded = decode(&file)?;
        // The brightness the file was made from, by JFIF's weights; the color is halved each
        // way, and noise has nothing of it left to keep.
        let brightness: Vec<u8> = rgb
            .as_chunks::<3>()
            .0
            .iter()
            .map(|&[red, green, blue]| {
                byte(0.299 * f64::from(red) + 0.587 * f64::from(green) + 0.114 * f64::from(blue))
            })
            .collect();
        let (most, mean) = differences(&decoded.brightness, &brightness);
        assert!(most <= 3 && mean < 1.0, "{most} at most, {mean} on average");
        assert!(jpeg(48, 32, &rgb, 50).len() < file.len() / 2);
        Ok(())
    }

    #[test]
    fn every_symbol_a_block_needs_has_a_code() {
        // DC differences of 0 to 11 bits; AC runs of 0 to 15 zeros before a value of 1 to
        // 10 bits, sixteen zeros, and the end of the block.
        for table in [&BRIGHTNESS_DC, &COLOR_DC] {
            let codes = Codes::of(table);
            assert!((0..=11).all(|size| codes.get(size).1 > 0));
        }
        for table in [&BRIGHTNESS_AC, &COLOR_AC] {
            let codes = Codes::of(table);
            let runs = (0..16).flat_map(|run| (1..=10).map(move |size| run << 4 | size));
            for symbol in runs.chain([0x00, 0xF0]) {
                assert!(codes.get(symbol).1 > 0, "{symbol:#04x}");
            }
        }
    }
}
