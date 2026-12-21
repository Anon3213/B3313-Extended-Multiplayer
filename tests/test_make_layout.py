import os
import re
import shutil
import subprocess
from pathlib import Path

import pytest
from make_layout import (
    HEADER,
    PYTHON,
    RUST,
    read_layout,
    render_checks,
    render_python,
    render_rust,
)

# What the header takes from the engine, which is not kept here: the N64's own types.
_ENGINE_TYPES = """\
typedef unsigned char u8;
typedef signed char s8;
typedef unsigned short u16;
typedef short s16;
typedef unsigned int u32;
typedef int s32;
typedef float f32;
typedef f32 Vec3f[3];
typedef s16 Vec3s[3];
"""

_HEADER = """\
#define MP_MAILBOX_ADDR 0x807C0200
#define MP_ROWS 8 // A note.
#define MP_NO_LEVEL (-1)
#define MP_FONT_ADDR MP_MAILBOX_ADDR

struct MpChat {
    /*0x000*/ u32 count;
    /*0x004*/ u8 shown;
    /*0x005*/ u8 pad[3];
    /*0x008*/ u8 rows[MP_ROWS][52];
    /*0x1A8*/ u8 localName[20];
    /*0x1BC*/ u8 reserved2[4];
};

typedef char MpChatSizeCheck[sizeof(struct MpChat) == 0x1C0 ? 1 : -1];
"""


def test_the_numbers_the_header_states_are_read_and_nothing_else() -> None:
    # Plain numbers only: not one made of another name, nor the room kept between parts.
    assert read_layout(_HEADER) == {
        "MAILBOX_ADDR": 0x807C0200,
        "ROWS": 8,
        "NO_LEVEL": -1,
        "CHAT_COUNT_OFFSET": 0,
        "CHAT_SHOWN_OFFSET": 4,
        "CHAT_ROWS_OFFSET": 8,
        "CHAT_LOCAL_NAME_OFFSET": 0x1A8,
        "CHAT_SIZE": 0x1C0,
    }


def test_a_name_the_header_gives_twice_is_refused() -> None:
    twice = "#define MP_CHAT_SIZE 4\n" + _HEADER
    with pytest.raises(ValueError, match="CHAT_SIZE twice"):
        read_layout(twice)


def test_each_number_is_written_for_the_bridge_in_the_types_it_uses() -> None:
    layout = {"MAILBOX_ADDR": 0x807C0200, "ROWS": 8, "CHAT_SIZE": 0x1C0, "NO_LEVEL": -1}
    rust = render_rust(layout)

    assert "pub const MAILBOX_ADDR: u32 = 0x807C_0200;\n" in rust
    assert "    pub const CHAT_SIZE: usize = 0x1C0;\n" in rust
    # Only what fits a byte is offered as one.
    assert "    pub const ROWS: u8 = 8;\n" in rust
    assert "CHAT_SIZE: u8" not in rust
    assert "MAILBOX_ADDR: u8" not in rust
    # A level's stand-in has a level's type, and is no length or byte.
    assert rust.count("NO_LEVEL") == 1
    assert "pub const NO_LEVEL: i16 = -1;\n" in rust
    assert "NO_LEVEL = -1\n" in render_python(layout)


def _compile_checks(header: str, checks: str, folder: Path) -> subprocess.CompletedProcess[str]:
    """Has Clang, laying structs out as for the N64, hold the members of `header` to `checks`."""
    clang = shutil.which("clang")
    if clang is None:
        # GitHub's runners all have it: there the check must not go missing unseen.
        assert "CI" not in os.environ, "no clang to check the mailbox's offsets with"
        pytest.skip("clang is not installed")
    (folder / "PR").mkdir()
    (folder / "PR" / "ultratypes.h").write_text(_ENGINE_TYPES, encoding="utf-8")
    (folder / "types.h").write_text("", encoding="utf-8")
    (folder / "mailbox.h").write_text(header, encoding="utf-8")
    source = folder / "checks.c"
    source.write_text(checks, encoding="utf-8")
    command = [clang, "--target=mips-unknown-elf", "-fsyntax-only", f"-I{folder}", str(source)]
    return subprocess.run(command, capture_output=True, text=True, check=False)


def test_every_member_is_where_its_note_says(tmp_path: Path) -> None:
    # The notes are what the bridge reads and writes by.
    header = HEADER.read_text(encoding="utf-8")
    checks = render_checks(header)
    # Most of the header's members, or a pattern that read none would pass.
    assert checks.count("_Static_assert") > 100

    compiled = _compile_checks(header, checks, tmp_path)
    assert compiled.returncode == 0, compiled.stderr


def test_two_members_of_a_size_that_change_places_are_found(tmp_path: Path) -> None:
    # Which no struct's size shows, as the header's own checks compare.
    header = HEADER.read_text(encoding="utf-8")
    swapped = header.replace("u8 rtcHour;", "u8 rtcOther;")
    swapped = swapped.replace("u8 rtcMinute;", "u8 rtcHour;").replace("rtcOther;", "rtcMinute;")

    compiled = _compile_checks(swapped, render_checks(header), tmp_path)
    assert compiled.returncode != 0
    assert "MpWorld.rtcHour" in compiled.stderr
    assert "MpWorld.valid" not in compiled.stderr


def test_the_segments_are_assembled_for_the_addresses_they_are_loaded_at() -> None:
    # The header's addresses are where the game's loader puts the two segments, and the
    # assembler's labels where their code is made to run: with one changed and not the other
    # the ROM builds, and the game never starts.
    layout = read_layout(HEADER.read_text(encoding="utf-8"))
    segment = HEADER.with_name("segment.asm").read_text(encoding="utf-8")
    labels = dict(
        re.findall(r"^\.definelabel (mpseg2?_(?:start|end)), (0x[0-9A-F]+)$", segment, re.M)
    )

    assert {name: int(address, 16) for name, address in labels.items()} == {
        "mpseg_start": layout["CODE_ADDR"],
        "mpseg_end": layout["CODE_END"],
        "mpseg2_start": layout["CODE2_ADDR"],
        "mpseg2_end": layout["CODE2_END"],
    }


def test_the_layout_files_are_the_ones_the_header_gives() -> None:
    # A header changed without running make_layout.py has the bridge read and write the
    # game's RAM by the old layout.
    layout = read_layout(HEADER.read_text(encoding="utf-8"))

    assert RUST.read_text(encoding="utf-8") == render_rust(layout), "run scripts/make_layout.py"
    # The Python file is for tools outside this repository, and is checked where it is.
    if PYTHON.exists():
        assert PYTHON.read_text(encoding="utf-8") == render_python(layout), "run make_layout.py"
    # And it found the layout: a header it could not read would agree with two empty files.
    assert layout["MAILBOX_VERSION"] > 0
    assert layout["MAILBOX_PAD_IN_OFFSET"] + layout["PAD_IN_SIZE"] == layout["MAILBOX_SIZE"]
