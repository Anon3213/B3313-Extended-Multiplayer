#!/usr/bin/env python3
"""Write the patches the bridge carries: what turns each version of B3313 into its multiplayer ROM.

Usage: make_patch.py [version]...    (default: every version in game_versions.py)
       make_patch.py --sources

For each version, reads Bee/<version>.z64 and Bee/<version>-multiplayer.z64 and writes
bridge/assets/<version>.bps and <version>.bps.sha256, the SHA-256 of the ROM the patch makes,
which the game setup checks after patching (bridge/src/game_setup.rs, for the panel and
b3313-bridge setup alike). Run it after every multiplayer ROM build that is to be released, and
commit the files: the programs and these ROMs must stay one version.

Once every version's patch is written, it also writes bridge/assets/sources.sha256, the
SHA-256 of the game code the ROMs were built from (TrollEngine/Multiplayer), which a test
compares with the code as it is, so that patches older than the code are not released. The
second form writes only that file.
"""

import hashlib
import struct
import subprocess
import sys
import zlib
from pathlib import Path

from game_versions import VERSIONS, GameVersion, by_key
from setup_base_rom import apply_bps, require_sha256

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "bridge" / "assets"
SOURCES_DIGEST = ASSETS / "sources.sha256"
GAME_CODE = "TrollEngine/Multiplayer"
_SOURCE_READ, _TARGET_READ = 0, 1


def _varint(value: int) -> bytes:
    """A number in BPS's encoding: seven bits a byte, the last byte marked."""
    out = bytearray()
    while True:
        low = value & 0x7F
        value >>= 7
        if value == 0:
            out.append(0x80 | low)
            return bytes(out)
        out.append(low)
        value -= 1


def _run_end(source: bytes, target: bytes, position: int, same: bool) -> int:
    """Where the run from `position` of bytes `same` in both, or not, ends. Equal stretches are
    passed over a block at a time, as a 96 MB ROM is mostly unchanged; past the end of
    `source`, every byte is new."""
    shared = min(len(source), len(target))
    end = position + 1
    if same:
        block = 4096
        while end + block <= shared and source[end : end + block] == target[end : end + block]:
            end += block
    while end < shared and (source[end] == target[end]) == same:
        end += 1
    return len(target) if not same and end >= shared else end


def make_bps(source: bytes, target: bytes) -> bytes:
    """A BPS patch from `source` to `target`, for files that differ in place.

    It only ever copies from the same offset or writes new bytes, which suits a ROM whose
    changes are overwritten code and an appended segment; moved data would be stored again.
    """
    patch = bytearray(b"BPS1" + _varint(len(source)) + _varint(len(target)) + _varint(0))
    shared = min(len(source), len(target))
    position = 0
    while position < len(target):
        same = position < shared and source[position] == target[position]
        end = _run_end(source, target, position, same)
        action = _SOURCE_READ if same else _TARGET_READ
        patch += _varint(((end - position - 1) << 2) | action)
        if not same:
            patch += target[position:end]
        position = end
    patch += struct.pack("<II", zlib.crc32(source), zlib.crc32(target))
    patch += struct.pack("<I", zlib.crc32(patch))
    return bytes(patch)


def write_patch(version: GameVersion) -> None:
    for path, maker in (
        (version.base_path, "setup_base_rom.py"),
        (version.multiplayer_path, "build_game.py"),
    ):
        if not path.exists():
            raise SystemExit(f"{path} is missing; make it with {maker}")
    base = version.base_path.read_bytes()
    require_sha256(base, version.base_sha256, f"The ROM of {version.name}")
    target = version.multiplayer_path.read_bytes()

    patch = make_bps(base, target)
    if apply_bps(patch, base) != target:
        raise SystemExit(f"The patch does not reproduce the multiplayer ROM of {version.name}")
    ASSETS.mkdir(exist_ok=True)
    (ASSETS / f"{version.key}.bps").write_bytes(patch)
    digest = hashlib.sha256(target).hexdigest()
    (ASSETS / f"{version.key}.bps.sha256").write_bytes(f"{digest}\n".encode())
    print(f"{version.name}: {len(patch)} bytes; the patched ROM's SHA-256 is {digest}")


def game_code_digest(repository: Path) -> str:
    """The SHA-256 of the files git tracks under GAME_CODE in `repository`, as they are in
    the working folder: each by its path and the id git gives its content, which is what git
    stores whatever line endings a checkout has."""

    def git(*arguments: str, given: str | None = None) -> str:
        return subprocess.run(
            ("git", *arguments),
            cwd=repository,
            check=True,
            input=given,
            stdout=subprocess.PIPE,
            encoding="utf-8",
        ).stdout

    paths = sorted(filter(None, git("ls-files", "-z", "--", GAME_CODE).split("\0")))
    if not paths:
        raise SystemExit(f"git tracks no file under {GAME_CODE}")
    ids = git("hash-object", "--stdin-paths", given="".join(f"{path}\n" for path in paths))
    digest = hashlib.sha256()
    for path, id_ in zip(paths, ids.split(), strict=True):
        digest.update(f"{path}\0{id_}\n".encode())
    return digest.hexdigest()


def write_sources_digest() -> None:
    digest = game_code_digest(ROOT)
    SOURCES_DIGEST.write_bytes(f"{digest}\n".encode())
    print(f"The patches are of the game code whose SHA-256 is {digest}")


def main() -> None:
    if sys.argv[1:] == ["--sources"]:
        write_sources_digest()
        return
    versions = [by_key(key) for key in sys.argv[1:]] or list(VERSIONS)
    for version in versions:
        write_patch(version)
    # Only when no version's patch is left older than the code.
    if {version.key for version in versions} == {version.key for version in VERSIONS}:
        write_sources_digest()
    else:
        print(f"{SOURCES_DIGEST.name} is left as it was: not every version's patch was made")


if __name__ == "__main__":
    main()
