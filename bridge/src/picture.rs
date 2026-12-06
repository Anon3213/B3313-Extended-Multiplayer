//! The game's picture as a PNG or a JPEG file in base64, for a bot that asks to see the game
//! (`bots`).
//!
//! The picture is the game's own framebuffer, read from its memory like everything else
//! (`game::frame`), so nothing here looks at a window. PNG needs a compressor, and the bridge
//! keeps its dependencies few, so the one here is its own: deflate with the fixed codes and
//! matches found by a hash of three bytes, which brings a frame of the game from 230 KB to
//! some 20. The JPEG encoder is the bridge's own too (`jpeg`). Both only ever write what the
//! bridge read, and read nothing from outside.

mod jpeg;

/// How a picture is written as a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Every pixel as it was: plain pictures are small, busy ones large.
    Png,
    /// A JPEG of this quality, from 1 to 100: a busy picture far smaller than as a PNG, each
    /// pixel near what it was.
    Jpeg(u8),
}

impl Format {
    /// The format's name, as a bot asks for it and is told it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg(_) => "jpeg",
        }
    }

    /// A picture of `width` by `height` pixels as a file of this format. `rgb` holds each
    /// pixel's red, green and blue from the top left, row by row.
    #[must_use]
    pub fn file(self, width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
        match self {
            Self::Png => png(width, height, rgb),
            Self::Jpeg(quality) => {
                let side = |pixels: u32| u16::try_from(pixels).unwrap_or(u16::MAX);
                jpeg::jpeg(side(width), side(height), rgb, quality)
            }
        }
    }
}

/// The longest and the shortest run deflate copies from earlier in the data, and how far
/// back it may reach.
const MATCH_MOST: usize = 258;
const MATCH_LEAST: usize = 3;
const WINDOW: usize = 32 * 1024;
/// How many earlier places with the same three bytes are tried for the longest match, and a
/// match long enough to take without trying more: a picture made larger repeats each pixel,
/// and has long matches at most places, each of which would otherwise be tried in full.
const TRIES_MOST: usize = 32;
const MATCH_NICE: usize = 64;
const HASH_BITS: u32 = 15;
/// No earlier place: the end of a chain.
const NONE: u32 = u32::MAX;

/// Deflate's lengths and distances: where each code's range begins, and how many more bits
/// say where in the range (RFC 1951, 3.2.5). Lengths are codes 257 on.
#[rustfmt::skip]
const LENGTHS: [(u16, u32); 29] = [
    (3, 0), (4, 0), (5, 0), (6, 0), (7, 0), (8, 0), (9, 0), (10, 0), (11, 1), (13, 1),
    (15, 1), (17, 1), (19, 2), (23, 2), (27, 2), (31, 2), (35, 3), (43, 3), (51, 3), (59, 3),
    (67, 4), (83, 4), (99, 4), (115, 4), (131, 5), (163, 5), (195, 5), (227, 5), (258, 0),
];
#[rustfmt::skip]
const DISTANCES: [(u16, u32); 30] = [
    (1, 0), (2, 0), (3, 0), (4, 0), (5, 1), (7, 1), (9, 2), (13, 2), (17, 3), (25, 3),
    (33, 4), (49, 4), (65, 5), (97, 5), (129, 6), (193, 6), (257, 7), (385, 7), (513, 8),
    (769, 8), (1025, 9), (1537, 9), (2049, 10), (3073, 10), (4097, 11), (6145, 11),
    (8193, 12), (12289, 12), (16385, 13), (24577, 13),
];
const END_OF_BLOCK: u32 = 256;
const FIRST_LENGTH_CODE: u32 = 257;

/// Bits written one after another, the first in each byte's lowest place, as deflate has them.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    held: u32,
    count: u32,
}

impl Bits {
    /// Writes the lowest `count` bits of `value`, lowest first: at most 16 at once.
    fn put(&mut self, value: u32, count: u32) {
        self.held |= value << self.count;
        self.count += count;
        while self.count >= 8 {
            let [low, ..] = self.held.to_le_bytes();
            self.bytes.push(low);
            self.held >>= 8;
            self.count -= 8;
        }
    }

    /// Writes a Huffman code of `count` bits, which goes highest bit first.
    fn code(&mut self, code: u32, count: u32) {
        self.put(code.reverse_bits() >> (32 - count), count);
    }

    /// A literal byte, the end of the block or a length's code, in the fixed codes.
    fn symbol(&mut self, symbol: u32) {
        match symbol {
            0..=143 => self.code(0x30 + symbol, 8),
            144..=255 => self.code(0x190 + symbol - 144, 9),
            256..=279 => self.code(symbol - 256, 7),
            _ => self.code(0xC0 + symbol - 280, 8),
        }
    }

    /// A run of `length` bytes copied from `distance` back.
    fn copy(&mut self, length: usize, distance: usize) {
        let (code, past, extra) = range_of(&LENGTHS, length);
        self.symbol(FIRST_LENGTH_CODE + code);
        self.put(past, extra);
        let (code, past, extra) = range_of(&DISTANCES, distance);
        self.code(code, 5);
        self.put(past, extra);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.count > 0 {
            self.put(0, 8 - self.count);
        }
        self.bytes
    }
}

/// The code whose range `value` is in, how far into the range it is, and how many bits say so.
fn range_of(ranges: &[(u16, u32)], value: usize) -> (u32, u32, u32) {
    let value = u32::try_from(value).unwrap_or(u32::MAX);
    let code = ranges
        .iter()
        .rposition(|&(first, _)| u32::from(first) <= value)
        .unwrap_or_default();
    let (first, extra) = ranges.get(code).copied().unwrap_or_default();
    (
        u32::try_from(code).unwrap_or_default(),
        value - u32::from(first),
        extra,
    )
}

/// The earlier places in the data that begin with the same three bytes, by a hash of them:
/// the last such place for each hash, and for each place the one before it. Only places
/// within the window are ever followed, so `before` holds a window's worth, each place at its
/// remainder: a place's entry is written over only by one a window later, which is past it.
struct Seen {
    last: Vec<u32>,
    before: Vec<u32>,
}

impl Seen {
    fn new() -> Self {
        Self {
            last: vec![NONE; 1 << HASH_BITS],
            before: vec![NONE; WINDOW],
        }
    }

    /// Where in `before` the place `at` is kept.
    const fn slot(at: usize) -> usize {
        at & (WINDOW - 1)
    }

    fn hash(data: &[u8], at: usize) -> Option<usize> {
        let &[first, second, third] = data.get(at..at + MATCH_LEAST)?.as_array()?;
        let three = u32::from_be_bytes([0, first, second, third]);
        usize::try_from(three.wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)).ok()
    }

    /// Notes that the data has the three bytes at `at` there.
    fn note(&mut self, data: &[u8], at: usize) {
        let (Some(hash), Ok(place)) = (Self::hash(data, at), u32::try_from(at)) else {
            return;
        };
        let slot = Self::slot(at);
        if let (Some(last), Some(before)) = (self.last.get_mut(hash), self.before.get_mut(slot)) {
            *before = std::mem::replace(last, place);
        }
    }

    /// The longest run at `at` that an earlier place within the window also begins, and how
    /// far back that place is; a length of 0 if none is worth a copy.
    fn longest(&self, data: &[u8], at: usize) -> (usize, usize) {
        let ahead = data.get(at..).unwrap_or_default();
        let mut best = (0, 0);
        let mut place = Self::hash(data, at).and_then(|hash| self.last.get(hash).copied());
        for _ in 0..TRIES_MOST {
            let Some(earlier) = place
                .filter(|&place| place != NONE)
                .and_then(|place| usize::try_from(place).ok())
                .filter(|&earlier| at - earlier <= WINDOW)
            else {
                break;
            };
            let same = data
                .get(earlier..)
                .unwrap_or_default()
                .iter()
                .zip(ahead)
                .take(MATCH_MOST)
                .take_while(|(one, other)| one == other)
                .count();
            if same > best.0 {
                best = (same, at - earlier);
                if same >= MATCH_NICE {
                    break;
                }
            }
            // Within the window, so its entry is still its own.
            place = self.before.get(Self::slot(earlier)).copied();
        }
        if best.0 >= MATCH_LEAST { best } else { (0, 0) }
    }
}

/// `data` compressed as one deflate block with the fixed codes.
fn deflate(data: &[u8]) -> Vec<u8> {
    let mut out = Bits::default();
    // The last block, of the fixed codes.
    out.put(1, 1);
    out.put(1, 2);
    let mut seen = Seen::new();
    let mut at = 0;
    while let Some(&byte) = data.get(at) {
        let (length, distance) = seen.longest(data, at);
        let taken = if length == 0 {
            out.symbol(u32::from(byte));
            1
        } else {
            out.copy(length, distance);
            length
        };
        for place in at..at + taken {
            seen.note(data, place);
        }
        at += taken;
    }
    out.symbol(END_OF_BLOCK);
    out.finish()
}

/// The CRC-32 PNG checks its chunks with, over `parts` one after another.
fn crc32(parts: &[&[u8]]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in parts.iter().copied().flatten() {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                crc >> 1 ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// The Adler-32 a zlib stream ends with.
fn adler32(data: &[u8]) -> u32 {
    const MODULUS: u32 = 65521;
    let (mut low, mut high) = (1, 0);
    // As many bytes as can be added before the sums must be brought back under the modulus.
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            low += u32::from(byte);
            high += low;
        }
        low %= MODULUS;
        high %= MODULUS;
    }
    high << 16 | low
}

/// `data` as a zlib stream: a header, the deflate data and the check of what it holds.
fn zlib(data: &[u8]) -> Vec<u8> {
    // Deflate with a 32 KB window, and no dictionary; the two bytes are a multiple of 31.
    let mut stream = vec![0x78, 0x01];
    stream.extend(deflate(data));
    stream.extend(adler32(data).to_be_bytes());
    stream
}

/// A picture of `width` by `height` pixels as a PNG file. `rgb` holds each pixel's red, green
/// and blue from the top left, row by row; a last row cut short is left out.
#[must_use]
pub fn png(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let row_bytes = usize::try_from(width)
        .unwrap_or(usize::MAX)
        .saturating_mul(3);
    // Each row begins with its filter, none here: a frame of the game compresses no better
    // with one.
    let mut rows = Vec::with_capacity(rgb.len() + rgb.len() / row_bytes.max(1));
    for row in rgb.chunks_exact(row_bytes.max(1)) {
        rows.push(0);
        rows.extend(row);
    }
    let mut header = Vec::new();
    header.extend(width.to_be_bytes());
    header.extend(height.to_be_bytes());
    // Eight bits a channel, red, green and blue; deflate, the usual filters, not interlaced.
    header.extend([8, 2, 0, 0, 0]);
    let mut file = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
    for (kind, data) in [
        (b"IHDR", header),
        (b"IDAT", zlib(&rows)),
        (b"IEND", Vec::new()),
    ] {
        file.extend(u32::try_from(data.len()).unwrap_or(u32::MAX).to_be_bytes());
        file.extend(kind);
        file.extend(&data);
        file.extend(crc32(&[kind.as_slice(), data.as_slice()]).to_be_bytes());
    }
    file
}

/// A picture `scale` times as wide and as high, each pixel repeated: the game's own picture
/// is small, and a model that looks at it sees more of one made larger.
#[must_use]
pub fn enlarged(width: usize, rgb: &[u8], scale: usize) -> Vec<u8> {
    let mut larger = Vec::with_capacity(rgb.len() * scale * scale);
    for row in rgb.chunks_exact((width * 3).max(1)) {
        let wide: Vec<u8> = row
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|pixel| std::iter::repeat_n(*pixel, scale).flatten())
            .collect();
        for _ in 0..scale {
            larger.extend(&wide);
        }
    }
    larger
}

/// A picture with only the top `bits` bits of each color kept, from 1 to 8, the rest filled
/// by repeating them, so that white stays white: fewer colors, which compress far better
/// where the picture is busy.
#[must_use]
pub fn coarser(rgb: &[u8], bits: u8) -> Vec<u8> {
    let bits = u32::from(bits.clamp(1, 8));
    let coarse = |color: u8| {
        let kept = u32::from(color) >> (8 - bits);
        // The kept bits, repeated down the byte: 0b101 of three becomes 0b1011_0110.
        let mut filled = 0;
        let mut out = 0;
        while filled < 8 {
            out |= kept << 8 >> (filled + bits);
            filled += bits;
        }
        u8::try_from(out & 0xFF).unwrap_or(color)
    };
    rgb.iter().map(|&color| coarse(color)).collect()
}

/// `bytes` in base64, with its padding.
#[must_use]
pub fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let mut three = [0; 3];
        for (slot, byte) in three.iter_mut().zip(group) {
            *slot = *byte;
        }
        let [first, second, third] = three;
        let bits = u32::from_be_bytes([0, first, second, third]);
        for (place, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            let six = usize::try_from(bits >> shift & 0x3F).unwrap_or_default();
            let letter = LETTERS.get(six).copied().unwrap_or(b'=');
            // A group short of three bytes has letters for the bytes it has, and padding.
            text.push(if place <= group.len() {
                char::from(letter)
            } else {
                '='
            });
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::{adler32, base64, coarser, crc32, deflate, enlarged, png, zlib};

    /// Reads deflate data of one block in the fixed codes back: what any PNG reader does with
    /// what `deflate` wrote, written apart from it.
    fn inflate(data: &[u8]) -> Result<Vec<u8>, String> {
        struct Reader<'a> {
            data: &'a [u8],
            at: usize,
        }
        impl Reader<'_> {
            fn bit(&mut self) -> Result<u32, String> {
                let byte = self.data.get(self.at / 8).ok_or("ran out of data")?;
                let bit = u32::from(byte >> (self.at % 8) & 1);
                self.at += 1;
                Ok(bit)
            }
            /// A number, its lowest bit first.
            fn number(&mut self, bits: u32) -> Result<u32, String> {
                (0..bits).try_fold(0, |number, place| Ok(number | self.bit()? << place))
            }
            /// A code's bits, its highest bit first.
            fn code(&mut self, bits: u32) -> Result<u32, String> {
                (0..bits).try_fold(0, |code, _| Ok(code << 1 | self.bit()?))
            }
        }
        const LENGTH_FIRST: [u32; 29] = [
            3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99,
            115, 131, 163, 195, 227, 258,
        ];
        const DISTANCE_FIRST: [u32; 30] = [
            1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025,
            1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
        ];
        let mut reader = Reader { data, at: 0 };
        if reader.number(3)? != 0b011 {
            return Err("not one last block of the fixed codes".to_owned());
        }
        let mut out = Vec::new();
        loop {
            // The codes of 7 bits are 0 to 23; of 8, 48 to 199; of 9, 400 to 511.
            let mut code = reader.code(7)?;
            let symbol = if code <= 23 {
                code + 256
            } else {
                code = code << 1 | reader.bit()?;
                if (48..=191).contains(&code) {
                    code - 48
                } else if (192..=199).contains(&code) {
                    code - 192 + 280
                } else {
                    code = code << 1 | reader.bit()?;
                    code - 400 + 144
                }
            };
            match symbol {
                0..=255 => out.push(u8::try_from(symbol).map_err(|_| "no byte")?),
                256 => return Ok(out),
                _ => {
                    let index = usize::try_from(symbol - 257).map_err(|_| "no length")?;
                    let extra = match index {
                        0..=7 | 28 => 0,
                        _ => u32::try_from(index).map_err(|_| "no length")? / 4 - 1,
                    };
                    let first = LENGTH_FIRST.get(index).ok_or("no such length")?;
                    let length = first + reader.number(extra)?;
                    let index = usize::try_from(reader.code(5)?).map_err(|_| "no distance")?;
                    let extra = match index {
                        0..=3 => 0,
                        _ => u32::try_from(index).map_err(|_| "no distance")? / 2 - 1,
                    };
                    let first = DISTANCE_FIRST.get(index).ok_or("no such distance")?;
                    let distance = usize::try_from(first + reader.number(extra)?)
                        .map_err(|_| "no distance")?;
                    for _ in 0..length {
                        let from = out.len().checked_sub(distance).ok_or("copy from before")?;
                        out.push(*out.get(from).ok_or("copy from nowhere")?);
                    }
                }
            }
        }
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

    #[test]
    fn what_is_compressed_reads_back_as_it_was() -> Result<(), String> {
        let mut far = noise(1000);
        // The same thousand bytes again, farther back than the window reaches, and nearer.
        far.extend(vec![7; 40_000]);
        far.extend(noise(1000));
        far.extend(noise(1000));
        let cases: [Vec<u8>; 7] = [
            Vec::new(),
            b"a".to_vec(),
            b"abcabcabcabcabcabcabc, and abc again".to_vec(),
            // A run copies from one byte back, over itself, and for longer than one copy.
            vec![0; 1000],
            noise(5000),
            far,
            (0..=255).cycle().take(70_000).collect(),
        ];
        for case in &cases {
            let packed = deflate(case);
            assert_eq!(&inflate(&packed)?, case, "{} bytes", case.len());
        }
        // And smaller where there is something to save: the run, and the repeated noise.
        assert!(deflate(&[0; 1000]).len() < 20);
        let twice = [noise(3000), noise(3000)].concat();
        assert!(deflate(&twice).len() < deflate(&noise(3000)).len() + 100);
        Ok(())
    }

    /// How long a PNG of the game's picture takes the session's thread, at twice its size and
    /// at four times: printed, as the times are the PC's. Run with `--run-ignored all` when
    /// changing the compressor, in a release build for numbers worth comparing.
    #[test]
    #[ignore = "a measurement to read, not a check"]
    fn how_long_a_picture_takes() {
        const WIDTH: usize = 320;
        const HEIGHT: usize = 240;
        // A busy picture: noise where the game is detailed, runs of one color between.
        let colors = noise(WIDTH * HEIGHT * 3);
        let frame: Vec<u8> = colors
            .iter()
            .enumerate()
            .map(|(at, &color)| if at / 3 % 7 < 3 { color } else { 40 })
            .collect();
        for scale in [2, 4] {
            let started = std::time::Instant::now();
            let larger = enlarged(WIDTH, &frame, scale);
            let side = |pixels: usize| u32::try_from(pixels * scale).unwrap_or_default();
            let file = png(side(WIDTH), side(HEIGHT), &larger);
            println!(
                "{}x{}: {} KB in {:?}",
                side(WIDTH),
                side(HEIGHT),
                file.len() / 1024,
                started.elapsed()
            );
        }
    }

    #[test]
    fn the_checks_are_the_published_ones() {
        // The check values the CRC catalogue and Adler-32's description give.
        assert_eq!(crc32(&[&b"1234"[..], &b"56789"[..]]), 0xCBF4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
        // Past one chunk of sums, where the modulus is taken in between.
        assert_eq!(adler32(&[0xFF; 6000]), {
            let (mut low, mut high) = (1_u64, 0_u64);
            for _ in 0..6000 {
                low = (low + 0xFF) % 65521;
                high = (high + low) % 65521;
            }
            u32::try_from(high << 16 | low).unwrap_or_default()
        });
    }

    #[test]
    fn a_png_holds_its_size_and_its_rows_under_chunk_checks() -> Result<(), String> {
        // Two by two: red, green; blue, white.
        let rgb = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
        let file = png(2, 2, &rgb);
        assert_eq!(file.get(..8), Some(&b"\x89PNG\r\n\x1a\n"[..]));
        let mut chunks = Vec::new();
        let mut at = 8;
        while let Some(length) = file.get(at..at + 4) {
            let length = usize::try_from(u32::from_be_bytes(
                length.try_into().map_err(|_| "no length")?,
            ))
            .map_err(|_| "no length")?;
            let kind = file.get(at + 4..at + 8).ok_or("no kind")?;
            let data = file.get(at + 8..at + 8 + length).ok_or("no data")?;
            let check = file.get(at + 8 + length..at + 12 + length);
            assert_eq!(check, Some(&crc32(&[kind, data]).to_be_bytes()[..]));
            chunks.push((kind, data));
            at += 12 + length;
        }
        let kinds: Vec<&[u8]> = chunks.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(kinds, [b"IHDR", b"IDAT", b"IEND"]);
        let (_, header) = chunks.first().ok_or("no header")?;
        assert_eq!(*header, [0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0]);
        let (_, packed) = chunks.get(1).ok_or("no data")?;
        // A zlib stream: its two bytes of header, the rows, each after its filter, and
        // their check.
        let rows = [0, 255, 0, 0, 0, 255, 0, 0, 0, 0, 255, 255, 255, 255];
        assert_eq!(packed.get(..2), Some(&[0x78, 0x01][..]));
        assert_eq!(packed, &zlib(&rows));
        let body = packed.get(2..packed.len() - 4).ok_or("no body")?;
        assert_eq!(inflate(body)?, rows);
        assert_eq!(
            packed.get(packed.len() - 4..),
            Some(&adler32(&rows).to_be_bytes()[..])
        );
        Ok(())
    }

    #[test]
    fn a_picture_enlarged_repeats_each_pixel_across_and_down() {
        // Two pixels side by side, twice the size: each a square of four.
        let (a, b) = ([1, 2, 3], [4, 5, 6]);
        let row = [a, a, b, b].concat();
        assert_eq!(
            enlarged(2, &[a, b].concat(), 2),
            [row.clone(), row].concat()
        );
        assert_eq!(enlarged(2, &[a, b].concat(), 1), [a, b].concat());
    }

    #[test]
    fn coarser_colors_keep_their_top_bits_and_black_and_white() {
        // Four bits: each half of the byte is the top half.
        assert_eq!(
            coarser(&[0x00, 0xFF, 0x12, 0xAB], 4),
            [0x00, 0xFF, 0x11, 0xAA]
        );
        // Three: the top three, repeated down the byte.
        assert_eq!(
            coarser(&[0b1010_0000, 0xFF, 0x1F], 3),
            [0b1011_0110, 0xFF, 0]
        );
        assert_eq!(coarser(&[0x80, 0x7F], 1), [0xFF, 0x00]);
        // All eight is the picture as it was.
        assert_eq!(coarser(&[1, 2, 254], 8), [1, 2, 254]);
    }

    #[test]
    fn base64_is_the_standards() {
        // RFC 4648's own examples.
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()), coded);
        }
        assert_eq!(base64(&[0xFB, 0xFF, 0xFE]), "+//+");
    }
}
