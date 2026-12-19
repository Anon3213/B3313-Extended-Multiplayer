#!/usr/bin/env python3
"""Build the download players get: the panel, the bridge, the server and the licenses, for
the system this runs on.

Usage: release.py
       release.py server-licenses <file> <target>

Builds both workspaces in release mode, in C:/b3313-release or /var/tmp/b3313-release (see
RELEASE_DIR), and writes, under dist/, on Windows:

    B3313-Extended-Multiplayer-<version>-windows-x64.zip
    B3313-Extended-Multiplayer-<version>-windows-x64.zip.sha256

and on Linux, with the panel's desktop entry, its icon and install.sh, which adds them to the
player's desktop:

    B3313-Extended-Multiplayer-<version>-linux-x64.tar.gz
    B3313-Extended-Multiplayer-<version>-linux-x64.tar.gz.sha256

The version is the panel's, in panel/Cargo.toml. Neither holds a ROM: the panel and the bridge
carry only this project's own patches (run make_patch.py first if a ROM changed) and build the
game on the player's PC.

The second form writes the license texts of the crates the server alone is built from, and of
the C library it is linked with, for the Linux server's downloads, which GitHub builds
(.github/workflows/release.yml).
"""

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import zipfile
from collections.abc import Mapping
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
DIST = ROOT / "dist"
_ON_WINDOWS = sys.platform == "win32"
# What a release is built for: the system it is built on.
_PLATFORM = "x86_64-pc-windows-msvc" if _ON_WINDOWS else "x86_64-unknown-linux-gnu"
# The programs released from each workspace, which alone are built: a release answers for the
# crates in those.
_TOOLS = ("b3313-server", "b3313-bridge")
_PANEL = ("b3313-panel",)
_METADATA = ("cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform")
_LICENSE_FILES = ("LICENSE*", "LICENCE*", "COPYING*", "NOTICE*", "UNLICENSE*")


# Where a release is built, with everything the build touches: a folder outside the builder's
# home, whose path, which begins with its owner's name, would otherwise be in what is
# released. A program records where its sources were, and the linker writes into the panel's
# .pdb the folder it ran in, where its object files and the toolchain's libraries were, where
# the crates with C in them were compiled from, and its temporary file. So the release folder
# has its own copy of the sources (src), build output (target), toolchain (rustup), crates
# (cargo) and temporary files (tmp). B3313_RELEASE_DIR names another folder. On Linux, one in
# /var/tmp, which outlasts a restart; even a GitHub runner's checkout is in its home.
_DEFAULT_RELEASE_DIR = "C:/b3313-release" if _ON_WINDOWS else "/var/tmp/b3313-release"
RELEASE_DIR = Path(os.environ.get("B3313_RELEASE_DIR", _DEFAULT_RELEASE_DIR))
SOURCES = RELEASE_DIR / "src"


def _target_dir(workspace: Path) -> Path:
    """Where a workspace's release is built: apart from everyday builds, and one for each
    workspace, which are built with different dependencies."""
    return RELEASE_DIR / "target" / workspace.name


# What the builder's own environment could say that changes what rustup, cargo and rustc
# make: a release is built as the repository's files say and no other way.
_BUILD_SETTINGS = frozenset(
    {
        "RUSTFLAGS",
        "RUSTDOCFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_ENCODED_RUSTDOCFLAGS",
        "CARGO_INCREMENTAL",
        "RUSTC",
        "RUSTDOC",
        "RUSTUP_TOOLCHAIN",
    }
)
_BUILD_SETTING_PREFIXES = (
    "RUSTC_",
    "CARGO_PROFILE_",
    "CARGO_BUILD_",
    "CARGO_TARGET_",
    "CARGO_UNSTABLE_",
)


def without_build_settings(environment: Mapping[str, str]) -> dict[str, str]:
    """`environment` with nothing in it that changes how a release is built. Names are
    compared in capitals, as Windows compares them."""
    return {
        name: value
        for name, value in environment.items()
        if name.upper() not in _BUILD_SETTINGS
        and not name.upper().startswith(_BUILD_SETTING_PREFIXES)
    }


def _build_environment() -> dict[str, str]:
    """The environment a release is built in: every folder the build uses is the release
    folder's own. rustup fetches the toolchain there, and cargo the crates, the first time.

    The copy of the sources is no git checkout, so the panel's build is told the commit its
    crash reports name."""
    temporary = RELEASE_DIR / "tmp"
    temporary.mkdir(parents=True, exist_ok=True)
    commit = subprocess.run(
        ("git", "rev-parse", "--short=10", "HEAD"),
        cwd=ROOT,
        check=True,
        stdout=subprocess.PIPE,
        encoding="utf-8",
    ).stdout.strip()
    # Built from the staged files, which that commit lacks: its crash reports say so.
    if git_differs(ROOT, "--cached"):
        commit += "+staged"
    return {
        **without_build_settings(os.environ),
        "B3313_COMMIT": commit,
        "RUSTUP_HOME": str(RELEASE_DIR / "rustup"),
        "CARGO_HOME": str(RELEASE_DIR / "cargo"),
        "TMP": str(temporary),
        "TEMP": str(temporary),
        "TMPDIR": str(temporary),
    }


def git_differs(folder: Path, *options: str) -> bool:
    """Whether `git diff --quiet` with `options` finds changes in `folder`'s repository. Its
    exit code is 1 for changes and 0 for none; anything else is git failing, which is raised
    rather than taken for changes."""
    command = ("git", "diff", "--quiet", *options)
    code = subprocess.run(command, cwd=folder, check=False).returncode
    if code not in (0, 1):
        raise subprocess.CalledProcessError(code, command)
    return code == 1


def _copy_sources() -> None:
    """Puts the files git tracks, as they are committed or staged, into the release folder:
    a release is built from those, and not from whatever else is in the working folder."""
    if git_differs(ROOT):
        print("Changes not staged are left out of the release: git add them first.", flush=True)
    if SOURCES.exists():
        shutil.rmtree(SOURCES)
    export = ("git", "checkout-index", "--all", f"--prefix={SOURCES.as_posix()}/")
    subprocess.run(export, cwd=ROOT, check=True)


def _readable_bytes(file: Path) -> bytes:
    """`file`'s bytes, and for a Linux program those of its debug sections decompressed: the
    panel keeps its file and line tables, the paths it was built from among them, compressed
    (panel/.cargo/config.toml), where no search of the file's bytes would find them."""
    contents = file.read_bytes()
    if not contents.startswith(b"\x7fELF"):
        return contents
    with tempfile.TemporaryDirectory() as folder:
        plain = Path(folder) / file.name
        decompress = ("objcopy", "--decompress-debug-sections", str(file), str(plain))
        subprocess.run(decompress, check=True)
        return plain.read_bytes()


def names_home(file: Path) -> bool:
    """Whether `file` holds the path of the builder's home folder, in either way of writing
    a path and in either of the encodings a program keeps text in."""
    home = str(Path.home())
    # Lowered as bytes on both sides, which changes only plain letters: lowering the name as
    # text would change an accented capital too, which the file's bytes still have.
    contents = _readable_bytes(file).lower()
    forward = home.replace("\\", "/")
    # Also with each backslash doubled, as Rust's Debug and JSON write a path, and as Git Bash
    # and WSL name a Windows drive.
    spellings = {home, forward, home.replace("\\", "\\\\")}
    drive, colon, rest = forward.partition(":")
    if colon:
        spellings |= {f"/{drive}{rest}", f"/mnt/{drive}{rest}"}
    return any(
        spelling.encode(encoding).lower() in contents
        for spelling in spellings
        for encoding in ("utf-8", "utf-16-le")
    )


def linked_crates(metadata: dict[str, Any], programs: tuple[str, ...]) -> set[str]:
    """The ids of the packages `programs` are built from, in cargo's metadata: everything
    they depend on and what builds that, but nothing only tests use."""
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    names = {package["id"]: package["name"] for package in metadata["packages"]}
    pending = [id_ for id_ in nodes if names[id_] in programs]
    missing = set(programs) - {names[id_] for id_ in pending}
    if missing:
        raise SystemExit(f"No such program in the workspace: {sorted(missing)}")
    found: set[str] = set()
    while pending:
        id_ = pending.pop()
        if id_ in found:
            continue
        found.add(id_)
        pending += [
            dependency["pkg"]
            for dependency in nodes[id_]["deps"]
            if any(kind["kind"] != "dev" for kind in dependency["dep_kinds"])
        ]
    return found


def license_texts(folder: Path) -> list[str]:
    """The license texts a crate's package holds. A crate that keeps its licenses in the
    folder above ships links to them, which arrive as files holding only a path: no text.
    Named in any case, on every system, as Windows finds them: a Linux release's list must be
    the same."""
    texts: list[str] = []
    for pattern in _LICENSE_FILES:
        for file in sorted(folder.glob(pattern, case_sensitive=False)):
            if file.is_file():
                text = file.read_text(encoding="utf-8", errors="replace").strip()
                is_link = text.startswith("../") and "\n" not in text
                if text and not is_link:
                    texts.append(text)
    return texts


def third_party_licenses(
    workspaces: tuple[tuple[Path, tuple[str, ...]], ...],
    platform: str,
    environment: dict[str, str] | None = None,
) -> str:
    """Every crate the named programs of each workspace are built from, for `platform`, with
    the license texts its authors ship.

    A text shared by many crates is printed once, under all of their names.
    """
    crates: dict[str, tuple[str, Path]] = {}
    for workspace, programs in workspaces:
        metadata = json.loads(
            subprocess.run(
                (*_METADATA, platform),
                cwd=workspace,
                check=True,
                stdout=subprocess.PIPE,
                encoding="utf-8",
                env=environment,
            ).stdout
        )
        linked = linked_crates(metadata, programs)
        for package in metadata["packages"]:
            # Crates from a registry; this project's own are under LICENSE.txt.
            if package["id"] in linked and package["source"]:
                name = f"{package['name']} {package['version']}"
                crates[name] = (
                    package.get("license") or "see its files",
                    Path(package["manifest_path"]).parent,
                )

    users: dict[str, list[str]] = {}
    without_text: list[str] = []
    for name, (_, folder) in sorted(crates.items()):
        texts = license_texts(folder)
        if not texts:
            without_text.append(name)
        for text in texts:
            users.setdefault(text, []).append(name)

    lines = [
        "Third-party software in B3313 Extended Multiplayer",
        "",
        "The programs are built from the Rust crates below, each under the license named.",
        "The license texts their authors ship follow the list. Each crate's source, as it",
        "was built, is at https://crates.io/crates/<name>/<version>.",
        "",
    ]
    lines += [f"{name}: {license_}" for name, (license_, _) in sorted(crates.items())]
    if without_text:
        lines += [
            "",
            "The packages of these crates hold no license text of their own. Each is under",
            "the license named for it above, whose text is at https://spdx.org/licenses/:",
            "",
            ", ".join(without_text),
        ]
    for text, names in users.items():
        lines += ["", "=" * 78, "Applies to: " + ", ".join(names), "=" * 78, "", text]
    return "\n".join(lines) + "\n" + RUST_NOTICE


# Every program is linked with Rust's standard library, which is no crate of a registry and so
# is in no list `cargo metadata` gives. It is under the MIT license or the Apache License 2.0,
# at the user's choice; this is the MIT license as the Rust project ships it (LICENSE-MIT).
RUST_NOTICE = """
==============================================================================
Applies to: the Rust standard library, linked into every program
==============================================================================

Used under the MIT license, one of the two the Rust project offers it under.
The notices of what the standard library is itself built from are in
COPYRIGHT-library.html, which every release of Rust ships in share/doc/rust.

Copyright (c) The Rust Project Contributors

Permission is hereby granted, free of charge, to any
person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the
Software without restriction, including without
limitation the rights to use, copy, modify, merge,
publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software
is furnished to do so, subject to the following
conditions:

The above copyright notice and this permission notice
shall be included in all copies or substantial portions
of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF
ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED
TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A
PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT
SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR
IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
DEALINGS IN THE SOFTWARE.
"""


# The Linux server is linked statically with musl, from Rust's toolchain, so that it runs on
# any distribution: its copy of musl is in the program, and its notice goes with it.
MUSL_NOTICE = """
==============================================================================
Applies to: musl libc, linked into the Linux server
==============================================================================

musl as a whole is licensed under the following standard MIT license:

Copyright © 2005-2020 Rich Felker, et al.

Permission is hereby granted, free of charge, to any person obtaining
a copy of this software and associated documentation files (the
"Software"), to deal in the Software without restriction, including
without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to
permit persons to whom the Software is furnished to do so, subject to
the following conditions:

The above copyright notice and this permission notice shall be
included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT,
TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE
SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
"""


def _write_text(file: Path, text: str) -> None:
    file.write_text(text, encoding="utf-8", newline="\n")


def release_files(tools: Path, app: Path, sources: Path, windows: bool) -> dict[Path, str]:
    """What a release holds, from where, under what name: the programs, built in `tools` and
    `app`, and what goes with them on Windows or Linux, then what goes in every release, from
    the copy of the sources."""
    panel = sources / "panel"
    if windows:
        programs = {
            # The crash reporter reads the .pdb by the name the program was built with.
            app / "b3313-panel.exe": "B3313 Extended Multiplayer.exe",
            app / "b3313_panel.pdb": "b3313_panel.pdb",
            tools / "b3313-server.exe": "b3313-server.exe",
            tools / "b3313-bridge.exe": "b3313-bridge.exe",
        }
    else:
        programs = {
            app / "b3313-panel": "b3313-panel",
            tools / "b3313-server": "b3313-server",
            tools / "b3313-bridge": "b3313-bridge",
            panel / "linux" / "install.sh": "install.sh",
            panel / "linux" / "b3313-panel.desktop": "b3313-panel.desktop",
            sources / "icons" / "panel.png": "b3313-panel.png",
        }
    return programs | {
        sources / "server" / "server.example.conf": "server.example.conf",
        sources / "README.md": "README.md",
        sources / "HOSTING.md": "HOSTING.md",
        sources / "BOTS.md": "BOTS.md",
        sources / "CHANGELOG.md": "CHANGELOG.md",
        sources / "LICENSE.txt": "LICENSE.txt",
        sources / "NOTICE.md": "NOTICE.md",
        panel / "assets" / "icons" / "LICENSE": "LUCIDE-LICENSE.txt",
    }


def _archive(folder: Path, name: str) -> Path:
    """`folder` packed as players on this system unpack a download: a zip on Windows, and on
    Linux a .tar.gz, which keeps the programs runnable."""
    if _ON_WINDOWS:
        archive = DIST / f"{name}.zip"
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as zipped:
            for file in sorted(folder.iterdir()):
                zipped.write(file, f"{name}/{file.name}")
        return archive
    archive = DIST / f"{name}.tar.gz"
    runnable = {"b3313-panel", "b3313-bridge", "b3313-server", "install.sh"}

    def plain(entry: tarfile.TarInfo) -> tarfile.TarInfo:
        # Owned by nobody in particular: the builder's name is no player's business.
        entry.uid = entry.gid = 0
        entry.uname = entry.gname = ""
        # The programs runnable and the rest not, whatever the folder built in says: a
        # Windows drive under WSL says every file is runnable.
        is_runnable = entry.isdir() or Path(entry.name).name in runnable
        entry.mode = 0o755 if is_runnable else 0o644
        return entry

    with tarfile.open(archive, "w:gz", compresslevel=9) as packed:
        packed.add(folder, name, filter=plain)
    return archive


def remove_earlier_archives(dist: Path, name: str) -> None:
    """Takes out of `dist` what an earlier run made of the release `name`, before this run
    builds it again: a run that fails or is refused then leaves no archive that looks like its
    own."""
    for archive in (f"{name}.zip", f"{name}.tar.gz"):
        (dist / archive).unlink(missing_ok=True)
        (dist / f"{archive}.sha256").unlink(missing_ok=True)


def build_release() -> None:
    environment = _build_environment()
    _copy_sources()
    panel = SOURCES / "panel"
    with (panel / "Cargo.toml").open("rb") as manifest:
        version = tomllib.load(manifest)["package"]["version"]
    system = "windows" if _ON_WINDOWS else "linux"
    name = f"B3313-Extended-Multiplayer-{version}-{system}-x64"
    remove_earlier_archives(DIST, name)

    # The toolchain rust-toolchain.toml names, into the release folder if it is not there,
    # named here, as a rustup older than 1.28 (Ubuntu's) installs nothing unnamed. Nothing
    # else: left to itself, rustup would update itself too, for the whole PC, and fetch the
    # documentation, which no build reads. The components the file names, rustup adds when
    # cargo first runs.
    with (SOURCES / "rust-toolchain.toml").open("rb") as pinned:
        channel = tomllib.load(pinned)["toolchain"]["channel"]
    install = ("rustup", "toolchain", "install", channel, "--no-self-update", "--profile=minimal")
    subprocess.run(install, cwd=SOURCES, check=True, env=environment)
    built = ((SOURCES, _TOOLS), (panel, _PANEL))
    for workspace, programs in built:
        # --locked: a release is of the crates the lock file names, which were checked. Only
        # the programs released, and not the test tools beside them in the workspace.
        target = str(_target_dir(workspace))
        packages = [argument for program in programs for argument in ("--package", program)]
        build = ("cargo", "build", "--release", "--locked", "--target-dir", target, *packages)
        subprocess.run(build, cwd=workspace, check=True, env=environment)

    folder = DIST / name
    if folder.exists():
        shutil.rmtree(folder)
    folder.mkdir(parents=True)
    tools, app = (_target_dir(workspace) / "release" for workspace, _ in built)
    # Everything is from the release folder's copy of the sources, as the programs are.
    for source, target in release_files(tools, app, SOURCES, _ON_WINDOWS).items():
        # With its permissions, so the programs and install.sh stay runnable.
        shutil.copy2(source, folder / target)
    licenses = third_party_licenses(built, _PLATFORM, environment)
    _write_text(folder / "THIRD-PARTY-LICENSES.txt", licenses)
    named = [file.name for file in sorted(folder.iterdir()) if names_home(file)]
    if named:
        raise SystemExit(f"Not released: the builder's home folder is named in {named}")

    archive = _archive(folder, name)
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    _write_text(archive.with_name(archive.name + ".sha256"), f"{digest}  {archive.name}\n")
    print(f"{archive} ({archive.stat().st_size / 1e6:.1f} MB)\nSHA-256 {digest}")


def main() -> None:
    if len(sys.argv) == 4 and sys.argv[1] == "server-licenses":
        _, _, file, target = sys.argv
        licenses = third_party_licenses(((ROOT, ("b3313-server",)),), target)
        _write_text(Path(file), licenses + MUSL_NOTICE)
    elif len(sys.argv) == 1:
        build_release()
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main()
