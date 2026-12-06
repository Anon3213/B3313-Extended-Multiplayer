import subprocess
from pathlib import Path

import pytest
from make_patch import GAME_CODE, ROOT, SOURCES_DIGEST, game_code_digest, make_bps
from setup_base_rom import apply_bps

SOURCE = bytes(range(200)) * 3


@pytest.mark.parametrize(
    "target",
    [
        SOURCE,
        SOURCE[:100] + b"changed" + SOURCE[107:],
        SOURCE + b"an appended segment",
        SOURCE[:50],
        b"\xff" + SOURCE[1:-1] + b"\xff",
        b"",
    ],
    ids=["same", "changed inside", "longer", "shorter", "changed at both ends", "empty"],
)
def test_a_patch_turns_the_source_into_the_target(target: bytes) -> None:
    assert apply_bps(make_bps(SOURCE, target), SOURCE) == target


def test_a_patch_stores_only_what_changed() -> None:
    target = SOURCE[:300] + b"\x00" * 8 + SOURCE[308:]
    # The header, two copies, eight new bytes and three checksums: far under the file's size.
    assert len(make_bps(SOURCE, target)) < 40


def test_the_patches_were_made_from_the_game_code_as_it_is() -> None:
    # The panel builds the game from the patches alone: patches older than the game code would
    # ship a game without its changes, beside programs that expect them.
    assert SOURCES_DIGEST.read_text() == f"{game_code_digest(ROOT)}\n", (
        f"{GAME_CODE} changed since the patches were made: build the ROMs again "
        "(build_game.py), then run make_patch.py and commit bridge/assets. If the change "
        "leaves the built ROMs as they were, as a comment does, make_patch.py --sources "
        "is enough"
    )


def _repository(folder: Path, files: dict[str, str]) -> Path:
    subprocess.run(("git", "init", "-q", str(folder)), check=True)
    for name, text in files.items():
        file = folder / GAME_CODE / name
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_bytes(text.encode())
    subprocess.run(("git", "add", "."), cwd=folder, check=True)
    return folder


def test_the_game_codes_digest_follows_each_tracked_files_path_and_content(
    tmp_path: Path,
) -> None:
    code = {"world.c": "int a;\n", "versions/a2ae.asm": ".org 0\n"}
    first = game_code_digest(_repository(tmp_path / "first", code))
    assert game_code_digest(_repository(tmp_path / "same", code)) == first
    changed = game_code_digest(_repository(tmp_path / "changed", code | {"world.c": "int b;\n"}))
    renamed = {"people.c" if name == "world.c" else name: text for name, text in code.items()}
    moved = game_code_digest(_repository(tmp_path / "moved", renamed))
    assert len({first, changed, moved}) == 3

    # A file git does not track, such as a build's output, is not the game code.
    untracked = tmp_path / "first" / GAME_CODE / "world.o"
    untracked.write_bytes(b"\x7fELF")
    assert game_code_digest(tmp_path / "first") == first
    # An edit not yet staged is: the ROM is built from the working folder.
    (tmp_path / "first" / GAME_CODE / "world.c").write_bytes(b"int c;\n")
    assert game_code_digest(tmp_path / "first") != first
