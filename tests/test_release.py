import shutil
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest
from release import license_texts, linked_crates, names_home, remove_earlier_archives


def _package(name: str) -> dict[str, Any]:
    return {"id": name, "name": name}


def _node(name: str, **dependencies: str | None) -> dict[str, Any]:
    """A crate in cargo's metadata, with what it depends on and how: None is an ordinary
    dependency, and "dev" one of its tests only."""
    deps = [{"pkg": pkg, "dep_kinds": [{"kind": kind}]} for pkg, kind in dependencies.items()]
    return {"id": name, "deps": deps}


METADATA: dict[str, Any] = {
    "packages": [_package(name) for name in ("server", "tools", "net", "codec", "mock", "cc")],
    "resolve": {
        "nodes": [
            _node("server", net=None, mock="dev"),
            _node("tools", mock=None),
            _node("net", codec=None, cc="build"),
            _node("codec"),
            _node("mock"),
            _node("cc"),
        ]
    },
}


def test_a_program_answers_for_what_it_is_built_from_and_not_for_its_tests() -> None:
    # "mock" is in the workspace's lock file for the server's tests and for a program that is
    # not released: the server's download does not hold it.
    assert linked_crates(METADATA, ("server",)) == {"server", "net", "codec", "cc"}


def test_a_program_the_workspace_lacks_stops_the_release() -> None:
    with pytest.raises(SystemExit, match="renamed"):
        linked_crates(METADATA, ("server", "renamed"))


def test_a_file_that_names_the_builders_home_folder_is_found(tmp_path: Path) -> None:
    # What is released records paths of the PC it was built on; one in the builder's home
    # folder begins with their name, in whichever way a program wrote it down.
    home = str(Path.home())
    written = {
        "as it is": home.encode(),
        "with the other slashes": home.replace("\\", "/").encode(),
        "in capitals": home.upper().encode(),
        "as Windows keeps text": home.encode("utf-16-le"),
        "as Rust's Debug or JSON writes it": home.replace("\\", "\\\\").encode(),
    }
    drive, colon, rest = home.replace("\\", "/").partition(":")
    if colon:
        written["as Git Bash writes it"] = f"/{drive.lower()}{rest}".encode()
        written["as WSL writes it"] = f"/mnt/{drive.lower()}{rest}".encode()
    for how, contents in written.items():
        file = tmp_path / "program.exe"
        file.write_bytes(b"\x00before " + contents + b" after\x00")
        assert names_home(file), how
    clean = tmp_path / "clean.exe"
    clean.write_bytes(b"C:\\b3313-release\\src\\panel")
    assert not names_home(clean)


@pytest.mark.skipif(
    not (shutil.which("cc") and shutil.which("objcopy")) or sys.platform == "win32",
    reason="needs a Linux C compiler and objcopy",
)
def test_the_home_folder_is_found_in_compressed_debug_sections(tmp_path: Path) -> None:
    # As the Linux panel keeps its file and line tables, compressed. The home folder is named
    # only in the macros' strings, which -g3 keeps, as many as make that section worth
    # compressing: objcopy leaves as it is a section that compressing would not make smaller.
    home = str(Path.home())
    defines = "".join(f'#define FOLDER_{n} "{home}/{n}"\n' for n in range(500))
    (tmp_path / "main.c").write_text(defines + "int main(void) { return 0; }\n")
    program = tmp_path / "program"
    subprocess.run(("cc", "-g3", "main.c", "-o", str(program)), cwd=tmp_path, check=True)
    compress = ("objcopy", "--compress-debug-sections=zlib", str(program))
    subprocess.run(compress, check=True)
    assert home.encode() not in program.read_bytes()
    assert names_home(program)


def test_a_link_to_a_license_is_not_its_text(tmp_path: Path) -> None:
    (tmp_path / "LICENSE-MIT").write_text("Permission is hereby granted\nfree of charge\n")
    # What a symlink in a crate's package arrives as on Windows.
    (tmp_path / "LICENSE-APACHE").write_text("../LICENSE-APACHE")
    (tmp_path / "README.md").write_text("not a license")
    assert license_texts(tmp_path) == ["Permission is hereby granted\nfree of charge"]


def test_a_new_run_takes_away_its_releases_earlier_archives_and_no_others(tmp_path: Path) -> None:
    name = "B3313-Extended-Multiplayer-1.2.3-windows-x64"
    earlier = [f"{name}.zip", f"{name}.zip.sha256", f"{name}.tar.gz", f"{name}.tar.gz.sha256"]
    another_version = "B3313-Extended-Multiplayer-1.2.2-windows-x64.zip"
    for file in [*earlier, another_version]:
        (tmp_path / file).write_text("built before")
    # The folder the release is gathered in, which the build makes afresh itself.
    (tmp_path / name).mkdir()

    remove_earlier_archives(tmp_path, name)

    assert sorted(file.name for file in tmp_path.iterdir()) == sorted([another_version, name])
