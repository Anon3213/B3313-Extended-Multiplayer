#!/usr/bin/env python3
"""Run every lint and test baseline, stopping at the first failure.

Usage: uv run --no-sync python scripts/check.py
"""

import subprocess
import sys
from pathlib import Path

_ROOT = Path(__file__).resolve().parent.parent

_PANEL = ("--manifest-path", "panel/Cargo.toml")

# `--locked` so that a lock file left behind its manifests fails here, as the release's build
# would after the tag is pushed, instead of being quietly rewritten.
_COMMANDS = (
    ("cargo", "fmt", "--check"),
    ("cargo", "clippy", "--locked", "--all-targets", "--", "-D", "warnings"),
    ("cargo", "nextest", "run", "--locked"),
    ("cargo", "deny", "check"),
    # The control panel is a workspace of its own, with its own dependency policy.
    ("cargo", "fmt", "--check", *_PANEL),
    ("cargo", "clippy", "--locked", "--all-targets", *_PANEL, "--", "-D", "warnings"),
    ("cargo", "nextest", "run", "--locked", *_PANEL),
    ("cargo", "deny", *_PANEL, "check"),
    # Every script, those git is told to ignore too, as pyright and pytest check them: ruff
    # alone would leave out what .git/info/exclude names.
    ("uv", "run", "--no-sync", "ruff", "check", "--no-respect-gitignore", "scripts", "tests"),
    (
        "uv",
        "run",
        "--no-sync",
        "ruff",
        "format",
        "--check",
        "--no-respect-gitignore",
        "scripts",
        "tests",
    ),
    ("uv", "run", "--no-sync", "pyright"),
    ("uv", "run", "--no-sync", "pytest", "-q"),
)


def main() -> None:
    for command in _COMMANDS:
        print(f"== {' '.join(command)}", flush=True)
        if subprocess.run(command, check=False, cwd=_ROOT).returncode:
            sys.exit(f"Failed: {' '.join(command)}")
    print("All checks passed.")


if __name__ == "__main__":
    main()
