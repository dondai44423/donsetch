"""Prime rusty_v8's native download cache from an existing Linux x64 build."""

import hashlib
import os
import platform
import sys
import tempfile
import tomllib
from pathlib import Path

# Uncompressed release archive for the pinned v8 crate. The Cargo cache
# filename identifies the upstream asset, whose reader accepts gzip or raw.
VERSION = "158.1.0"
SHA256 = "5ca01bfadbdfe887340ce138c97ec59b2f1efa2c554509e8027c990086dd7c97"
KEY = "v158_1_0_librusty_v8_release_x86_64_unknown_linux_gnu_a_gz"


def seed():
    if (sys.platform, platform.machine()) != ("linux", "x86_64"):
        sys.exit("This cache seed is for Linux x86_64 builds.")
    with open("Cargo.lock", "rb") as lock:
        versions = [p["version"] for p in tomllib.load(lock)["package"] if p["name"] == "v8"]
    if versions != [VERSION]:
        sys.exit("The V8 pin changed. Verify the new library before seeding.")
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    dest = home / ".rusty_v8" / KEY
    if dest.exists():
        print(f"V8 {VERSION} already has a local cache entry.")
        return
    sources = [Path("target") / profile / "gn_out/obj/librusty_v8.a"
               for profile in ("fast", "dist-thin", "release")]
    sources.append(Path.home() / ".cache/donsetch-build/librusty_v8.a")
    dest.parent.mkdir(parents=True, exist_ok=True)
    for source in sources:
        if not source.is_file():
            continue
        with source.open("rb") as lib, tempfile.NamedTemporaryFile(dir=dest.parent) as temp:
            digest = hashlib.sha256()
            while block := lib.read(1024 * 1024):
                digest.update(block)
                temp.write(block)
            if digest.hexdigest() != SHA256:
                print(f"Skipping {source}, checksum differs from V8 {VERSION}.", file=sys.stderr)
                continue
            temp.flush()
            # Install atomically and never replace another build's entry.
            os.link(temp.name, dest)
        print(f"Cached V8 {VERSION} from {source} for future builds.")
        return
    sys.exit("No matching V8 library. Run a product build first.")


if __name__ == "__main__":
    seed()
