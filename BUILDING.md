# Building B3313 Extended Multiplayer

There are two halves: the programs (Rust, built on Windows or Linux) and the multiplayer ROM
(C and assembly, built on Linux or under WSL). Most changes touch only the programs, which
carry the ROM as a ready-made patch.

## The programs

You need Rust (the version in `rust-toolchain.toml`), [uv](https://docs.astral.sh/uv/) 0.13.10
or newer, which fetches the Python that `.python-version` names, `cargo-nextest` and
`cargo-deny`. On Linux, the panel also needs the libraries GPUI draws with;
on Debian and Ubuntu:

```bash
sudo apt-get install build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libfontconfig-dev libfreetype-dev libxcb1-dev libx11-xcb-dev xvfb
```

(`xvfb` is for the X11 tests below.)

```bash
uv sync
```

```bash
uv run --no-sync python scripts/check.py
```

`check.py` runs every lint and test, for the scripts first and then the Rust workspaces, on
either system, and fails if `uv.lock` or a `Cargo.lock` is behind what it locks, as the
release's build would. Without `clang` it skips one check, of the mailbox's layout. The panel is a workspace of its own, built from its folder, so that its
`.cargo/config.toml` applies as it does to the release:

```bash
cd panel
cargo run
```

The bridge's keyboard and mouse on Linux are read through X11; their tests need an X server,
as under `xvfb-run`:

```bash
xvfb-run -a cargo nextest run -p b3313-bridge --run-ignored only \
  -E 'test(keys_pressed_in_the_games_window) | test(the_pointer_over_the_games_window)'
```

`nettools/tests/simulation.rs` plays whole sessions on a bad network, each decided by a seed: a
failure names it, and `B3313_SIM_SEED` runs it again. The property tests keep what failed them
in `proptest-regressions/`, to be committed with the fix.

What reads bytes from others has fuzz targets (`bundle`, `packet`, `json`, `patch` and `router`)
in `fuzz/`, a workspace of its own, which runs on Linux:

```bash
cd fuzz
cargo run --release --bin bundle
```

The Deep checks workflow runs each for five minutes a week, beside thousands of simulated
sessions from new seeds.

## The ROMs

Only needed to change the code that runs inside the game, `TrollEngine/Multiplayer/`. There
is one multiplayer ROM for each version of B3313 the mod plays, listed in
`scripts/game_versions.py`, and all are built the same way: the multiplayer code is added to
the game's ROM, and the game's own code is left as it is.

1. Fetch Troll Engine, B3313's engine, whose compiler, assembler and headers the build uses.
   This repository does not contain it:

   ```bash
   python scripts/engine.py setup
   ```

   Then build its tools once, on Linux or in WSL (`build-essential` is all it needs), from
   `TrollEngine/`:

   ```bash
   make tools
   ```

2. Put your own Super Mario 64 (USA) ROM and the B3313 patches somewhere outside git's reach
   (`ROM/` and every `.bps` are ignored), and make each version's ROM. The script tells which
   version a patch is by the ROM it makes:

   ```bash
   python scripts/setup_base_rom.py <a B3313 .bps> <your Super Mario 64 ROM>
   ```

3. Build every version's multiplayer ROM, or only those you name. On Windows this runs the
   build in WSL, in your default distribution unless `B3313_WSL_DISTRO` names the one that
   has the tools:

   ```bash
   uv run --no-sync python scripts/build_game.py
   ```

4. Make the patches the panel and `b3313-bridge setup` carry (in `bridge/assets`) from the
   new ROMs, and commit them:

   ```bash
   uv run --no-sync python scripts/make_patch.py
   ```

   Once every version's patch is made, it also writes `sources.sha256`, the code the patches
   were made from: a test fails while `TrollEngine/Multiplayer/` differs from it, so that no
   release carries patches older than the code. A change that leaves the built ROMs as they
   were (a comment, say) needs only `make_patch.py --sources`.

### Another version of B3313

Most versions of B3313 were built from engine sources nobody published, so where a version
keeps the engine functions and variables the multiplayer code uses is read out of its ROM.
To add a version:

1. Give it a row in `scripts/game_versions.py`, with a number no version has had, and make
   its ROM as in step 2 above.
2. Build Troll Engine's objects at one or more commits near the version's date: check each
   commit out somewhere, and run `make objs` there. A function the version changed after one
   commit may still match another, so several commits find more.
3. Read the addresses out of the ROM, which writes the version's file in
   `TrollEngine/Multiplayer/versions/`:

   ```bash
   uv run --no-sync python scripts/find_engine_symbols.py <version> Bee/<version>.z64 <tree>...
   ```

   It stops rather than guess. If the version loads the engine differently, or a function
   the hooks rely on is not as expected, it says which, and that part needs work by hand.
4. Build it and make its patch, as above, then give the panel and `b3313-bridge` its row
   (`GAMES` in the bridge's `game_setup` module) and the bridge and server its name (the
   protocol crate's `game` module). Tests fail while those two differ from `scripts/game_versions.py`.

The build checks each instruction it changes against the ROM first, and stops if the ROM
holds something else there.

The font for names and chat is drawn in `TrollEngine/Multiplayer/font.txt`. After changing it,
run `uv run --no-sync python scripts/make_font.py` and commit `font.bin` with it; add
`--preview font.png` to see sample text in the font without building a ROM.

The mailbox the game and the bridge share is laid out in `TrollEngine/Multiplayer/mailbox.h`
and nowhere else. After changing it, run `uv run --no-sync python scripts/make_layout.py` and
commit `bridge/src/layout.rs` with it, which the bridge takes every address from; a test
fails while it is out of date, and another while a member is not where the note beside it says.

The programs' icons are drawn by `scripts/make_icons.py`, from shapes in the script itself.
After changing it, run `uv run --no-sync python scripts/make_icons.py` and commit what it
writes in `icons/`; `--preview icons.png` draws them all into one picture to look at first.

Never commit a ROM, a B3313 patch, or an engine file.

## Releasing

Set the version in `panel/Cargo.toml`, build the panel once so that `panel/Cargo.lock` has it
too, and say what changed under a heading `## <version>` in `CHANGELOG.md`. Commit those, as
a release is built from what git has and as its lock files say, then:

```bash
uv run --no-sync python scripts/release.py
```

It writes the players' download for the system it runs on, and its SHA-256, under `dist/`:
the zip on Windows, and on Linux a `.tar.gz` with the panel's desktop entry, its icon and
`panel/linux/install.sh`, which adds them to a player's desktop. Pushing a tag `v<version>`
has GitHub check first that `panel/Cargo.toml` is that version and that `CHANGELOG.md` has
its heading, then run the checks on that commit and, only if they pass, build both, the
Linux one on the oldest Ubuntu it has so that it runs on older distributions too, and the
Linux servers, for x64 and ARM64. Once every build has succeeded, a last job, the only one
allowed to write to the repository, attaches them all to a draft release, whose text is that
version's part of the changelog. The Linux servers are linked statically with musl, by
Rust's own linker, so they run on any distribution; each carries `server/linux/`, the systemd
service and its installer.

A release is built from the files git has, committed or staged, in a folder of its own,
`C:\b3313-release` or `/var/tmp/b3313-release` unless `B3313_RELEASE_DIR` names another, with
a Rust toolchain and crates fetched there the first time. It builds only the programs it
releases, and leaves out of their build whatever in your environment would change how Rust
builds them, such as `RUSTFLAGS`. What is released records where it was built, and a path in
your home folder begins with your name; the script makes no archive if a file in it names
that folder.

## As is

The project is released as it is, with no promise that it will be maintained or that changes
sent to it will be looked at. You are free to build on it under the BSD Zero Clause License;
see `LICENSE.txt` and `NOTICE.md`.
