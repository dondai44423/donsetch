"""Choose development checks and CI jobs from the same change set."""

import json
import os
import re
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

from build_runner import build_runner

DOC = re.compile(
    r"(?:docs/.*\.md|(?:README|CHANGELOG|SECURITY|CONTRIBUTING|AGENTS|CLAUDE)\.md"
    r"|(?:npm|hermes-plugin|crates/fetch|bench/improve|assets/readme|fuzz)/README\.md"
    r"|LICENSE|\.github/(?:ISSUE_TEMPLATE/.*|FUNDING\.yml|CODEOWNERS|PULL_REQUEST_TEMPLATE\.md|dependabot\.yml))"
)
PLATFORM = re.compile(
    r"(?:src/(?:mcp|profile|pdf|browser|fetch/browser|cli)/|src/(?:paths|onnx|handles|cpu|persona|state_probe|egress/proxy)\."
    r"|crates/|build\.rs|Cargo\.(?:toml|lock)|rust-toolchain\.toml|scripts/|\.github/)"
)


def classify(paths):
    # Record both sides of renames. An unknown path must get Rust checks.
    checks = set()
    for path in paths:
        if DOC.fullmatch(path):
            continue
        if path.startswith("npm/"):
            checks.add("npm-test")
        elif path.startswith("hermes-plugin/") or path == "tests/hermes_plugin_test.py":
            checks.add("hermes-test")
        else:
            checks.add("all")
            if PLATFORM.match(path):
                checks.add("platform")
    return checks


def git(*args):
    return subprocess.check_output(["git", *args])


def changed(base, *end):
    raw = git("diff", "--name-only", "-z", "--no-renames", base, *end, "--")
    if not end:
        raw += git("ls-files", "-z", "--others", "--exclude-standard")
    return set(os.fsdecode(raw).split("\0")) - {""}


def push_paths():
    # Unrelated documentation edits don't change the code sent to the builder.
    head = git("rev-parse", "HEAD").decode().strip()
    if classify(changed("HEAD")):
        return None
    paths = set()
    for line in sys.stdin:
        _, local, _, base = line.split()
        if local != head or not known(base):
            return None
        paths.update(changed(base, local))
    return paths or None


def known(base):
    return bool(base.strip("0")) and subprocess.run(
        ["git", "cat-file", "-e", base + "^{commit}"], stderr=subprocess.DEVNULL
    ).returncode == 0


def check_gate(needs):
    # A hosted runner can abandon a job before a single step starts.
    # Accept only the exact results requested by the plan.
    if needs.get("plan", {}).get("result") != "success":
        raise SystemExit("CI plan did not succeed")
    plan = needs["plan"]["outputs"]
    expected = {"plan": "success"}
    for job, flag in (("lint", "rust"), ("test", "rust"), ("npm", "code"), ("build", "build")):
        if plan.get(flag) not in ("true", "false"):
            raise SystemExit(f"Missing or invalid CI plan output {flag}")
        expected[job] = "success" if plan[flag] == "true" else "skipped"
    actual = {job: data.get("result") for job, data in needs.items()}
    if actual != expected:
        raise SystemExit(f"CI results {actual} do not match the plan {expected}")


def main(args):
    if args == ["gate"]:
        check_gate(json.loads(os.environ["NEEDS"]))
        return
    if args[0] == "run":
        return run_checks(args[1:])
    if args[0] == "ci":
        _, base, commit = args
        checks = classify(changed(base, commit)) if known(base) else {"platform", "all"}
        if "all" in checks:
            print("platform" if "platform" in checks or "npm-test" in checks else "rust")
        else:
            print("packages" if checks else "docs")
        return
    if args == ["push"]:
        paths = push_paths()
    elif args == ["ready"]:
        paths = None
        if known("origin/master"):
            base = git("merge-base", "origin/master", "HEAD").decode().strip()
            paths = changed(base)
    else:
        raise SystemExit("expected ready, push, gate or ci BASE COMMIT")

    checks = classify(paths) if paths is not None else {"all"}
    if not checks:
        print("No code changes. No build needed.")
        return
    # Only one recipe owns Cargo. Installer and plugin tests have independent
    # fixtures, so a release doesn't pay for all three suites in sequence.
    recipes = [name for name in ("all", "npm-test", "hermes-test") if name in checks]
    # Resolve refs here, including the pre-push input. Send one snapshot for
    # the selected checks so package tests can overlap the Rust build.
    runner = build_runner()
    if runner:
        sys.exit(subprocess.run([runner, "python3", "scripts/changes.py", "run", *recipes]).returncode)
    run_checks(recipes)


def run_checks(recipes):
    if not recipes or set(recipes) - {"all", "npm-test", "hermes-test"}:
        sys.exit("expected one or more check recipes")
    with ThreadPoolExecutor(max_workers=len(recipes)) as pool:
        results = list(pool.map(subprocess.run, (["just", name] for name in recipes)))
    for result in results:
        if result.returncode:
            raise SystemExit(result.returncode)


if __name__ == "__main__":
    main(sys.argv[1:])
