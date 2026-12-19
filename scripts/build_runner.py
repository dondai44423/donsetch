"""Resolve the build host before any recipe or direct workflow starts."""

import os
from pathlib import Path
import subprocess


def build_runner():
    runner = ""
    if Path(".git").exists():
        runner = subprocess.check_output(
            ["git", "config", "--local", "--default", "", "--get", "build.runner"],
            text=True,
        ).strip()

    # Independent of Git so losing the checkout setting, including in a
    # fresh clone, cannot silently start a build on a protected machine.
    policy = Path.home() / ".config/build-runners/donsetch"
    try:
        required = policy.read_text().strip()
    except FileNotFoundError:
        return runner
    if not required or runner != required or not Path(required).is_absolute():
        raise SystemExit(f"Remote build required. Git build.runner must match {policy}. "
                         "Stop here and restore the server setup.")
    if not Path(runner).is_file() or not os.access(runner, os.X_OK):
        raise SystemExit(f"Remote build required. Cannot execute {runner}.")
    return runner


if __name__ == "__main__":
    print(build_runner())
