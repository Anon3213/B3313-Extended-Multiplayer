#!/usr/bin/env python3
"""Run every lint and test baseline, stopping at the first failure.

Usage: uv run --no-sync python scripts/check.py
"""

import subprocess
import sys
from pathlib import Path

_ROOT = Path(__file__).resolve().parent.parent
_PANEL = _ROOT / "panel"
_FUZZ = _ROOT / "fuzz"
_RUFF = ("uv", "run", "--no-sync", "ruff")
_SCRIPTS = ("--no-respect-gitignore", "scripts", "tests")

# Each command with the folder it runs in. The Python checks first, as they take seconds and
# the Rust ones minutes. `--locked` so that a lock file left behind its manifests fails here,
# as the release's build would after the tag is pushed, instead of being quietly rewritten.
_COMMANDS = (
    (_ROOT, ("uv", "lock", "--check")),
    # Every script, those git is told to ignore too, as pyright and pytest check them: ruff
    # alone would leave out what .git/info/exclude names.
    (_ROOT, (*_RUFF, "check", *_SCRIPTS)),
    (_ROOT, (*_RUFF, "format", "--check", *_SCRIPTS)),
    (_ROOT, ("uv", "run", "--no-sync", "pyright")),
    (_ROOT, ("uv", "run", "--no-sync", "pytest", "-q")),
    (_ROOT, ("cargo", "fmt", "--check")),
    (_ROOT, ("cargo", "clippy", "--locked", "--all-targets", "--", "-D", "warnings")),
    (_ROOT, ("cargo", "nextest", "run", "--locked")),
    (_ROOT, ("cargo", "deny", "check")),
    # The control panel is a workspace of its own, with its own dependency policy, checked
    # from its folder, as it is released, so that its .cargo/config.toml applies.
    (_PANEL, ("cargo", "fmt", "--check")),
    (_PANEL, ("cargo", "clippy", "--locked", "--all-targets", "--", "-D", "warnings")),
    (_PANEL, ("cargo", "nextest", "run", "--locked")),
    (_PANEL, ("cargo", "deny", "check")),
    # The fuzz targets, another: that they still build, on Windows too, though only Linux can
    # run them, as the Deep checks workflow does once a week.
    (_FUZZ, ("cargo", "fmt", "--check")),
    (_FUZZ, ("cargo", "clippy", "--locked", "--all-targets", "--", "-D", "warnings")),
    (_FUZZ, ("cargo", "deny", "check")),
)


def main() -> None:
    for folder, command in _COMMANDS:
        shown = " ".join(command)
        if folder != _ROOT:
            shown += f"  (in {folder.relative_to(_ROOT).as_posix()})"
        print(f"== {shown}", flush=True)
        if subprocess.run(command, check=False, cwd=folder).returncode:
            sys.exit(f"Failed: {shown}")
    print("All checks passed.")


if __name__ == "__main__":
    main()
