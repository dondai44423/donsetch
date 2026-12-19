#!/usr/bin/env python3
"""Choose one nextest build target before Cargo starts. Usage: just dev MODULE_OR_FILE."""

import argparse
import re
import subprocess
import sys
from pathlib import Path

# Only self-contained subtrees compiled from the same files by crates/units.
# Use full path components: "extract" must still include every extraction test.
UNITS = (
    "crawl::frontier", "search::lang", "fetch::pricing", "cli::mcp_setup::harnesses",
    "extract::amount", "extract::charset", "extract::language", "extract::math",
    "extract::metadata", "extract::nesting", "extract::quality",
)


def select(scope: str, full: bool) -> list[str]:
    package = "donsetch"
    target = ["--lib"]
    if scope.endswith(".rs"):
        path = Path(scope)
        if not path.is_file():
            raise ValueError(f"no source file {path}")
        parts = list(path.with_suffix("").parts)
        if not all(part.isidentifier() for part in parts):
            raise ValueError("use a repository-relative Rust source path")
        if parts[:2] == ["tests", "it"]:
            target = ["--test", "it"]
            parts = parts[2:]
        elif parts[:3] == ["crates", "fetch", "src"]:
            package = "donsetch-fetch"
            parts = parts[3:]
        elif parts[:1] == ["src"]:
            parts = parts[1:]
        else:
            raise ValueError("expected src/, crates/fetch/src/ or tests/it/")
        if not parts:
            raise ValueError("expected a module path")
        if parts == ["main"] and target == ["--lib"]:
            target = ["--bin", package]
            parts = []
        elif parts[-1] == "mod" or parts in (["lib"], ["main"]):
            parts.pop()
        # One product test file uses #[path] under a different module name.
        if parts == ["detect", "substance_tests"]:
            parts = ["detect", "substance", "tests"]
        scope = "::".join(parts)
    elif not re.fullmatch(r"\w+(?:::\w+)*", scope):
        raise ValueError("use a module like crawl::frontier or a relative .rs path")

    # Feature-only modules must not quietly select a different core test.
    if package == "donsetch":
        full = full or scope.split("::tests")[0] in ("mcp::http", "pdf::ocr", "mcp_http_stop")
        if target == ["--lib"] and not full and any(
            scope == unit or scope.startswith(unit + "::") for unit in UNITS
        ):
            package = "donsetch-units"

    args = ["cargo", "nextest", "run", "--cargo-profile", "fast", "--locked",
            "-p", package, *target, "--no-tests", "fail", "--status-level", "slow"]
    if full:
        if package != "donsetch":
            raise ValueError("the fetch crate has no ocr/http features, use just dev")
        args += ["--features", "ocr,http"]
    if scope:
        args += ["-E", f"test({scope})"]
    return args


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scope")
    parser.add_argument("--full", action="store_true")
    args = parser.parse_args()
    try:
        command = select(args.scope, args.full)
    except ValueError as exc:
        sys.exit(f"dev: {exc}")
    print(" ".join(command), flush=True)
    sys.exit(subprocess.run(["sh", "scripts/budget.sh", *command]).returncode)
