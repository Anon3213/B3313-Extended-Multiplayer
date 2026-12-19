import shutil
import subprocess
import sys
import tomllib
from pathlib import Path
from typing import Any

import pytest
from release import (
    git_differs,
    license_texts,
    linked_crates,
    names_home,
    release_files,
    remove_earlier_archives,
    without_build_settings,
)

ROOT = Path(__file__).resolve().parent.parent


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


def test_a_license_is_found_whatever_the_case_of_its_name(tmp_path: Path) -> None:
    # As Windows finds them, so that the Linux release's list holds the same texts.
    (tmp_path / "license-mit").write_text("Permission is hereby granted")
    (tmp_path / "Copying").write_text("GNU General Public License")
    assert sorted(license_texts(tmp_path)) == [
        "GNU General Public License",
        "Permission is hereby granted",
    ]


def test_the_builders_own_build_settings_are_left_out_of_a_release() -> None:
    kept = {
        "PATH": "/usr/bin",
        "CARGO_HOME": "/var/tmp/b3313-release/cargo",
        "RUSTUP_HOME": "/var/tmp/b3313-release/rustup",
        "CARGO_HTTP_PROXY": "proxy:3128",
        "B3313_RELEASE_DIR": "/var/tmp/b3313-release",
    }
    changing = {
        "RUSTFLAGS": "-C target-cpu=native",
        "CARGO_ENCODED_RUSTFLAGS": "-Ctarget-cpu=native",
        "RUSTC_WRAPPER": "sccache",
        "RUSTC_BOOTSTRAP": "1",
        "RUSTUP_TOOLCHAIN": "nightly",
        "CARGO_PROFILE_RELEASE_LTO": "off",
        "CARGO_BUILD_TARGET": "i686-pc-windows-msvc",
        "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER": "lld-link",
        # As Windows, which compares names in any case, reads it.
        "RustFlags": "-C debuginfo=0",
    }
    assert without_build_settings(kept | changing) == kept


def _tracked_files() -> set[str]:
    listed = subprocess.run(
        ("git", "ls-files", "-z"), cwd=ROOT, check=True, stdout=subprocess.PIPE
    ).stdout
    return set(listed.decode("utf-8").split("\0"))


@pytest.mark.parametrize("windows", [True, False], ids=["windows", "linux"])
def test_every_file_a_release_takes_from_the_sources_is_tracked(
    tmp_path: Path, windows: bool
) -> None:
    # A release is built from the files git tracks; one it names that is not among them stops
    # the release only once its tag is pushed, and the Linux one only on Linux.
    built = tmp_path / "target"
    sources = [
        source.relative_to(ROOT).as_posix()
        for source in release_files(built, built, ROOT, windows)
        if not source.is_relative_to(built)
    ]
    assert sources
    assert sorted(set(sources) - _tracked_files()) == []


def test_the_panels_version_is_the_changelogs_newest_below_what_is_not_yet_released() -> None:
    # The release takes the draft's text from under "## <version>" and refuses a tag that is
    # not the panel's version: a version raised with no heading of its own, or a heading not
    # in the form the release looks for, would stop it only once its tag was pushed.
    with (ROOT / "panel" / "Cargo.toml").open("rb") as manifest:
        version = tomllib.load(manifest)["package"]["version"]
    changelog = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
    headings = [line for line in changelog.splitlines() if line.startswith("## ")]
    if headings[:1] == ["## Not yet released"]:
        headings = headings[1:]
    assert headings[:1] == [f"## {version}"], (
        f"panel/Cargo.toml is version {version}, so CHANGELOG.md's first heading must be "
        f"'## {version}', or '## Not yet released' followed by it"
    )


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


def test_changes_are_told_from_none_and_a_failed_git_from_both(tmp_path: Path) -> None:
    def git(*args: str) -> None:
        subprocess.run(("git", *args), cwd=tmp_path, check=True, capture_output=True)

    git("init", "--quiet")
    (tmp_path / "file.txt").write_text("committed\n", newline="\n")
    git("add", "file.txt")
    git("-c", "user.name=test", "-c", "user.email=test@invalid", "commit", "--quiet", "-m", "one")
    assert not git_differs(tmp_path)
    assert not git_differs(tmp_path, "--cached")

    (tmp_path / "file.txt").write_text("changed\n", newline="\n")
    assert git_differs(tmp_path)
    git("add", "file.txt")
    assert git_differs(tmp_path, "--cached")

    # Not a repository: git fails, which says nothing about changes either way.
    elsewhere = tmp_path / "plain"
    elsewhere.mkdir()
    (elsewhere / ".git").write_text("gitdir: nowhere\n")
    with pytest.raises(subprocess.CalledProcessError):
        git_differs(elsewhere)
