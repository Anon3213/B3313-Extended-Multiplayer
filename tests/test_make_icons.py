import struct
import zlib

from make_icons import (
    GROUP,
    ICONS,
    MAGENTA,
    PROGRAMS,
    SIZES,
    TEAL,
    build,
    ico,
    pictures,
    png,
    render,
    res,
)

_PNG = b"\x89PNG\r\n\x1a\n"


def _shown(picture: bytes) -> bytes:
    """What a picture shows: a PNG's header and its rows, decompressed, as one build of zlib
    compresses them otherwise than another; a bitmap as it is."""
    if not picture.startswith(_PNG):
        return picture
    chunks: dict[bytes, bytes] = {}
    at = len(_PNG)
    while at < len(picture):
        (length,) = struct.unpack_from(">I", picture, at)
        chunks[picture[at + 4 : at + 8]] = picture[at + 8 : at + 8 + length]
        at += 12 + length
    return chunks[b"IHDR"] + zlib.decompress(chunks[b"IDAT"])


def _ico_pictures(file: bytes) -> list[bytes]:
    (count,) = struct.unpack_from("<H", file, 4)
    entries = (struct.unpack_from("<II", file, 6 + 16 * index + 8) for index in range(count))
    return [file[start : start + length] for length, start in entries]


def _res_pictures(file: bytes) -> list[bytes]:
    found: list[bytes] = []
    at = 0
    while at < len(file):
        length, _ = struct.unpack_from("<II", file, at)
        kind = struct.unpack_from("<H", file, at + 10)[0]
        if kind == 3:
            found.append(file[at + 32 : at + 32 + length])
        at += 32 + length + -length % 4
    return found


def test_the_icons_the_programs_are_built_with_are_the_ones_drawn() -> None:
    # The files are built from the drawing and both are committed: a change to the drawing
    # that was not built would leave the programs with the old icon. They are compared by what
    # they show, as zlib's output differs between its builds, Windows' Python's and Linux's.
    for program, eyes in PROGRAMS.items():
        drawn = [_shown(data) for _, data in pictures(eyes)]
        for kind, read in (("ico", _ico_pictures), ("res", _res_pictures)):
            kept = read((ICONS / f"{program}.{kind}").read_bytes())
            assert [_shown(picture) for picture in kept] == drawn, "run scripts/make_icons.py"
    largest = png(render(max(SIZES), PROGRAMS["panel"]))
    assert _shown((ICONS / "panel.png").read_bytes()) == _shown(largest)
    assert {path.name for path in build()} == {
        f"{program}.{kind}" for program in PROGRAMS for kind in ("ico", "res")
    } | {"panel.png"}
    # The Linux desktop's icon: the largest picture, as a PNG.
    assert struct.unpack_from(">II", largest, 16) == (max(SIZES), max(SIZES))


def test_each_pair_of_eyes_has_its_programs_color_on_a_tile_with_clear_corners() -> None:
    def at(program: str, x: int, y: int) -> tuple[int, int, int, int]:
        return render(64, PROGRAMS[program])[y][x]

    # The middle of an eye of the upper pair, and of the lower.
    upper, lower = (17, 25), (48, 42)
    assert at("panel", *upper) == (*TEAL, 255)
    assert at("panel", *lower) == (*MAGENTA, 255)
    assert at("bridge", *lower) == (*TEAL, 255)
    assert at("server", *upper) == (*MAGENTA, 255)
    # Dark between the eyes, and nothing at all outside the tile's rounded corner.
    red, green, blue, opacity = at("panel", 32, 10)
    assert max(red, green, blue) < 0x20 and opacity == 255
    assert at("panel", 0, 0)[3] == 0
    assert at("panel", 63, 63)[3] == 0


def test_an_edge_is_smoothed_and_never_brighter_or_more_solid_than_whole() -> None:
    image = render(16, PROGRAMS["panel"])
    opacities = {pixel[3] for row in image for pixel in row}
    # Clear, solid, and the part-covered pixels of the rounded corners between.
    assert {0, 255} < opacities
    assert all(0 <= part <= 255 for row in image for pixel in row for part in pixel)


def test_an_ico_lists_every_size_and_where_its_picture_is() -> None:
    images = pictures(PROGRAMS["panel"])
    file = ico(images)
    reserved, kind, count = struct.unpack_from("<HHH", file)
    assert (reserved, kind, count) == (0, 1, len(SIZES))
    for index, (size, data) in enumerate(images):
        width, height, _, _, planes, bits, length, start = struct.unpack_from(
            "<BBBBHHII", file, 6 + 16 * index
        )
        # A byte cannot say 256, so 0 does.
        assert (width, height) == (size % 256, size % 256)
        assert (planes, bits) == (1, 32)
        assert file[start : start + length] == data
    assert sum(len(data) for _, data in images) + 6 + 16 * len(images) == len(file)


def test_the_largest_picture_is_a_png_and_the_others_bitmaps_with_their_masks() -> None:
    for size, data in pictures(PROGRAMS["server"]):
        if size == max(SIZES):
            assert data.startswith(_PNG)
            assert struct.unpack_from(">II", data, 16) == (size, size)
            continue
        header, width, height, planes, bits = struct.unpack_from("<IiiHH", data)
        # Twice the height, which counts the mask after the pixels.
        assert (header, width, height, planes, bits) == (40, size, size * 2, 1, 32)
        mask_row = (size + 31) // 32 * 4
        assert len(data) == 40 + size * size * 4 + size * mask_row
        # The bottom row's first pixel is in the tile's corner: clear, and so masked out.
        assert data[40 + 3] == 0
        assert data[40 + size * size * 4] & 0x80


def test_a_res_holds_each_picture_under_a_number_and_one_group_that_lists_them() -> None:
    images = pictures(PROGRAMS["bridge"])
    file = res(images)
    resources: list[tuple[int, int, bytes]] = []
    at = 0
    while at < len(file):
        length, header = struct.unpack_from("<II", file, at)
        marks = struct.unpack_from("<HHHH", file, at + 8)
        # Named by numbers, which a mark of 0xFFFF before each says.
        assert header == 32 and marks[0] == marks[2] == 0xFFFF
        resources.append((marks[1], marks[3], file[at + 32 : at + 32 + length]))
        at += 32 + length + -length % 4
    assert at == len(file)

    # Every .res file begins with an empty resource.
    assert resources[0] == (0, 0, b"")
    icons = resources[1:-1]
    assert [(kind, number) for kind, number, _ in icons] == [
        (3, number) for number in range(1, len(SIZES) + 1)
    ]
    assert [data for _, _, data in icons] == [data for _, data in images]

    kind, number, group = resources[-1]
    assert (kind, number) == (14, GROUP)
    assert struct.unpack_from("<HHH", group) == (0, 1, len(SIZES))
    for index, (size, data) in enumerate(images):
        width, _, _, _, _, bits, length, listed = struct.unpack_from(
            "<BBBBHHIH", group, 6 + 14 * index
        )
        assert (width, bits, length, listed) == (size % 256, 32, len(data), index + 1)
