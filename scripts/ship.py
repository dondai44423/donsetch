"""Prepare one release commit and push the accumulated changes once."""

import re
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

from build_runner import build_runner

MANIFESTS = {
    "Cargo.toml": 'version = "{}"',
    "npm/package.json": '  "version": "{}",',
    "hermes-plugin/plugin.yaml": 'version: "{}"',
}


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def preflight(version):
    number = r"(?:0|[1-9][0-9]*)"
    ident = rf"(?:{number}|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
    if not re.fullmatch(rf"{number}\.{number}\.{number}(?:-{ident}(?:\.{ident})*)?", version):
        sys.exit("ship: expected a version such as 5.7.16 or 5.7.16-beta.1")
    if git("branch", "--show-current") != "master":
        sys.exit("ship: only master triggers a release")
    if git("status", "--porcelain"):
        sys.exit("ship: commit or stash pending changes first")
    notes = Path("CHANGELOG.md").read_text(encoding="utf-8")
    if not any(line.startswith(f"## [{version}] - ") for line in notes.splitlines()):
        sys.exit(f"ship: CHANGELOG.md has no [{version}] section yet")
    tag = f"refs/tags/v{version}"
    master = "refs/heads/master"
    refs = {}
    for line in git("ls-remote", "--refs", "origin", master, tag).splitlines():
        sha, ref = line.split()
        refs[ref] = sha
    if tag in refs:
        sys.exit(f"ship: v{version} is already tagged")
    if master not in refs or subprocess.run(
        ["git", "merge-base", "--is-ancestor", refs[master], "HEAD"]
    ).returncode:
        sys.exit("ship: sync origin/master before bumping the version")
    return refs[master]


def bump(version):
    old = tomllib.loads(Path("Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    if version == old:
        return
    # Check the three inputs before changing any. A failed offline resolution
    # must not leave a half-bumped workspace or unrelated dependency changes.
    before = {Path(name): Path(name).read_bytes() for name in (*MANIFESTS, "Cargo.lock")}
    after = {}
    for name, template in MANIFESTS.items():
        path = Path(name)
        original = before[path]
        line = template.format(old).encode()
        if original.splitlines().count(line) != 1:
            sys.exit(f"ship: expected exactly one version {old} in {name}")
        after[path] = re.sub(rb"(?m)^" + re.escape(line) + rb"(?=\r?$)",
                             template.format(version).encode(), original)
    lock = Path("Cargo.lock")
    expected = tomllib.loads(before[lock].decode())
    product = next(p for p in expected["package"] if p["name"] == "donsetch")
    product["version"] = version
    runner = build_runner()
    try:
        for path, contents in after.items():
            path.write_bytes(contents)
        command = ["cargo", "update", "--offline", "-p", "donsetch", "--precise", version]
        if runner:
            # Only the build host is guaranteed to have the current registry.
            # Read back the lock from the same job before another sync can run.
            updated = subprocess.check_output(
                [runner, "sh", "-ec", '"$@" >&2; cat Cargo.lock', "release", *command]
            )
        else:
            subprocess.run(command, check=True)
            updated = lock.read_bytes()
        if tomllib.loads(updated.decode()) != expected:
            sys.exit("ship: unexpected lockfile changes, resolve dependencies separately")
        if runner:
            if lock.read_bytes() != before[lock]:
                sys.exit("ship: Cargo.lock changed during release preparation")
            # Replace only after a complete write. Leave any concurrent edit alone.
            with tempfile.TemporaryDirectory(dir=lock.parent) as temp:
                candidate = Path(temp) / lock.name
                candidate.write_bytes(updated)
                candidate.replace(lock)
    except BaseException:
        for path, contents in before.items():
            if (path == lock and not runner) or (path != lock and path.read_bytes() == after[path]):
                path.write_bytes(contents)
        raise
    git("add", "--", *MANIFESTS, "Cargo.lock")
    git("commit", "-qm", f"chore(release): {version}")


def main(version):
    base = preflight(version)
    bump(version)
    if git("rev-parse", "HEAD") == base:
        sys.exit("ship: this commit is already on master. Check the existing run with just runs.")
    # A failed push leaves the local commit ready for a normal retry.
    subprocess.run(["git", "push", "-q", "origin", "HEAD"], check=True)
    print(f"v{version} pushed. Linux and Windows must pass before publication. Mac builds can follow.")
    print("Check publication with just runs. A queued Mac does not hold up the release.")


if __name__ == "__main__":
    try:
        main(sys.argv[1])
    except subprocess.CalledProcessError as exc:
        sys.exit(exc.returncode)
