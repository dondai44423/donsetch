"""Package and verify the release. A trusted workflow signs the version,
source commit, SSH tag key, exact archives and installed file digests together.
"""
import gzip
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile
import time

REPO = "dondai44423/donsetch"
PLATFORMS = {
    "linux-arm64": "donsetch bladebro",
    "linux-x64": "donsetch bladebro libonnxruntime.so",
    "darwin-arm64": "donsetch bladebro libonnxruntime.dylib",
    "darwin-x64": "donsetch bladebro libonnxruntime.dylib",
    "win32-x64": "donsetch.exe bladebro.exe pdfium.dll onnxruntime.dll msvcp140.dll msvcp140_1.dll vcruntime140.dll vcruntime140_1.dll",
}
MANIFEST = "checksums.json"
SBOM = "donsetch.cdx.json"


def check(ok, message):
    if not ok:
        raise SystemExit(message)


def run(*args):
    return subprocess.check_output(args, text=True).strip()


def digest(file):
    h = hashlib.sha256()
    for chunk in iter(lambda: file.read(1024 * 1024), b""):
        h.update(chunk)
    return h.hexdigest()


def sha(path):
    with path.open("rb") as stream:
        return digest(stream)


def archive_name(platform):
    return f"donsetch-{platform}.tar.gz"


def pack(platform, root, dest):
    """Avoid runner-specific tar extensions, user IDs, paths and timestamps."""
    path = dest / archive_name(platform)
    with path.open("wb") as out, gzip.GzipFile(filename="", mode="wb", fileobj=out, mtime=0) as gz:
        with tarfile.open(fileobj=gz, mode="w", format=tarfile.USTAR_FORMAT) as tar:
            for name in sorted(PLATFORMS[platform].split()):
                file = root / name
                info = tarfile.TarInfo(name)
                info.size = file.stat().st_size
                info.mode = 0o755 if name.startswith(("donsetch", "bladebro")) else 0o644
                with file.open("rb") as stream:
                    tar.addfile(info, stream)
    path.with_suffix(".gz.sha256").write_text(f"{sha(path)}  {path.name}\n", encoding="ascii")


def inspect(platform, path):
    files = {}
    expected = set(PLATFORMS[platform].split())
    total = 0
    check(path.stat().st_size <= 256 << 20, "oversized archive")
    with tarfile.open(path, "r:gz") as archive:
        for member in archive:
            total += member.size
            check(member.name in expected and member.isreg() and total <= 512 << 20,
                  f"unexpected entry in {path.name}")
            expected.remove(member.name)
            with archive.extractfile(member) as stream:
                files[member.name] = digest(stream)
    check(not expected, f"missing entries in {path.name}: {expected}")
    return {"sha256": sha(path), "files": files}


def write(path, data):
    path.write_text(json.dumps(data, sort_keys=True, indent=2) + "\n", encoding="utf8")


def manifest(version, public_key):
    import tomllib
    dest = Path("artifacts")
    assets = {archive_name(p): inspect(p, dest / archive_name(p)) for p in PLATFORMS}
    packages = tomllib.loads(Path("Cargo.lock").read_text(encoding="utf8"))["package"]
    components = []
    for pkg in packages:
        item = {"type": "library", "name": pkg["name"], "version": pkg["version"]}
        if "checksum" in pkg:
            item["hashes"] = [{"alg": "SHA-256", "content": pkg["checksum"]}]
            item["purl"] = f"pkg:cargo/{pkg['name']}@{pkg['version']}"
        components.append(item)
    for archive, pin in assets.items():
        for name, h in pin["files"].items():
            components.append({"type": "file", "name": f"{archive}/{name}",
                               "hashes": [{"alg": "SHA-256", "content": h}]})
    write(dest / SBOM, {"bomFormat": "CycloneDX", "specVersion": "1.5", "version": 1,
                        "metadata": {"component": {"type": "application", "name": "donsetch",
                                                   "version": version}}, "components": components})
    write(dest / MANIFEST, {"version": version, "commit": run("git", "rev-parse", "HEAD"),
                            "tagKey": Path(public_key).read_text().strip(),
                            "sbom": sha(dest / SBOM), "assets": assets})


def verify(tag, mode, dest):
    check(re.fullmatch(r"v\d+\.\d+\.\d+(?:-[a-zA-Z0-9.-]+)?", tag), "expected a version tag")
    dest.mkdir(exist_ok=True, parents=True)
    ref = f"refs/tags/{tag}"
    commit = run("git", "rev-parse", f"{ref}^{{commit}}")
    verify_args = ["gh", "attestation", "verify", "--repo", REPO, "--signer-workflow",
                   f"{REPO}/.github/workflows/ci.yml", "--source-ref", "refs/heads/master",
                   "--source-digest", commit]
    selected = [p for p in PLATFORMS if mode != "docker" or p.startswith("linux-")]
    names = [MANIFEST, SBOM] + [archive_name(p) for p in selected]
    subprocess.run(["gh", "release", "download", tag, "-R", REPO, "-D", dest,
                    *(arg for name in names for arg in ("-p", name))], check=True)
    # Allow for propagation of the attestation just submitted by the release job.
    for attempt in range(5):
        result = subprocess.run([*verify_args, dest / MANIFEST])
        if result.returncode == 0:
            break
        if attempt == 4:
            result.check_returncode()
        time.sleep(6)
    pins = json.loads((dest / MANIFEST).read_text())
    check(pins["version"] == tag[1:] and pins["commit"] == commit, "wrong release identity")
    check(sha(dest / SBOM) == pins["sbom"], "SBOM digest mismatch")
    with tempfile.TemporaryDirectory() as tmp:
        signers = Path(tmp).absolute() / "signers"
        signers.write_text(f"release {pins['tagKey']}\n")
        subprocess.run(["git", "-c", f"gpg.ssh.allowedSignersFile={signers}",
                        "verify-tag", ref], check=True)
    for platform in selected:
        name = archive_name(platform)
        path = dest / name
        pin = pins["assets"][name]
        check(sha(path) == pin["sha256"], f"digest mismatch: {name}")
        check(inspect(platform, path) == pin, f"payload mismatch: {name}")
        if mode == "verify":
            subprocess.run([*verify_args, path], check=True)
    if mode == "npm":
        pkg = Path("npm/package.json")
        meta = json.loads(pkg.read_text())
        check(meta["version"] == tag[1:] and run("git", "rev-parse", "HEAD") == commit,
              "package checkout does not match the verified tag")
        meta["donsetchRelease"] = pins
        write(pkg, meta)
    return pins


if __name__ == "__main__":
    op, value, *args = sys.argv[1:]
    if op == "pack":
        pack(value, Path("target/dist-thin"), Path.cwd())
    elif op == "manifest":
        manifest(value, *args)
    elif op in ("npm", "docker"):
        verify(value, op, Path(args[0]))
    elif op in ("verify", "repack"):
        with tempfile.TemporaryDirectory() as tmp:
            pins = verify(value, "verify", Path(tmp))
            if op == "repack":
                platform = args[0]
                pack(platform, Path("target/dist-thin"), Path(tmp))
                name = archive_name(platform)
                check(sha(Path(tmp) / name) == pins["assets"][name]["sha256"], "rebuild differs")
            print(f"Verified {value} at {pins['commit']}")
    else:
        raise SystemExit("expected pack, manifest, npm, docker, verify or repack")
