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
