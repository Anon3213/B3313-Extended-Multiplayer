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
mod tests;
