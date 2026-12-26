"""Package and verify the release. A trusted workflow signs the version,
source commit, SSH tag key, exact archives and installed file digests together.
"""
import base64
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.error
import urllib.request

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
MAC_MANIFEST = "checksums-darwin.json"
MAC_SBOM = "donsetch-darwin.cdx.json"
MACS = {p for p in PLATFORMS if p.startswith("darwin-")}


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


def select_assets(dest):
    """Only a Mac still building can be absent from the first publication."""
    ready = []
    for p in PLATFORMS:
        path = dest / archive_name(p)
        sidecar = path.with_suffix(".gz.sha256")
        if p in MACS and not path.exists() and not sidecar.exists():
            continue
        check(path.is_file() and sidecar.is_file(), f"missing release files for {p}")
        check(sidecar.read_text().strip() == f"{sha(path)}  {path.name}", f"bad checksum for {p}")
        ready.append(p)
    return ready


def manifest(version, public_key, supplement=False):
    import tomllib
    dest = Path("artifacts")
    selected = select_assets(dest) if not supplement else mac_artifacts(version, dest)
    assets = {archive_name(p): inspect(p, dest / archive_name(p)) for p in selected}
    missing = sorted(archive_name(p) for p in MACS if p not in selected)
    sbom = MAC_SBOM if supplement else SBOM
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
    write(dest / sbom, {"bomFormat": "CycloneDX", "specVersion": "1.5", "version": 1,
                        "metadata": {"component": {"type": "application", "name": "donsetch",
                                                   "version": version}}, "components": components})
    pins = {"version": version, "commit": run("git", "rev-parse", "HEAD"),
            "sbom": sha(dest / sbom), "assets": assets}
    if not supplement:
        pins["tagKey"] = Path(public_key).read_text().strip()
        if missing:
            pins["deferred"] = missing
        if os.getenv("GITHUB_OUTPUT"):
            with open(os.environ["GITHUB_OUTPUT"], "a") as output:
                print(f"deferred={'true' if missing else 'false'}", file=output)
    write(dest / (MAC_MANIFEST if supplement else MANIFEST), pins)


def mac_artifacts(version, dest):
    """Fetch only the missing Mac archives, from this exact release run."""
    dest.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        base = verify("v" + version, "index", Path(tmp))
    check(base["commit"] == run("git", "rev-parse", "HEAD"), "release commit changed")
    selected = deferred_platforms(base)
    check(selected, "release has no outstanding Mac archives")
    for platform in selected:
        subprocess.run(["gh", "run", "download", os.environ["GITHUB_RUN_ID"],
                        "-n", f"donsetch-{platform}", "-D", dest], check=True)
        filename = archive_name(platform)
        check((dest / (filename + ".sha256")).read_text().strip() ==
              f"{sha(dest / filename)}  {filename}", f"bad checksum for {platform}")
    return selected


def deferred_platforms(base):
    names = base.get("deferred", [])
    missing = [p for p in PLATFORMS if archive_name(p) in names]
    check(isinstance(names, list) and len(names) == len(missing) and set(missing) <= MACS
          and set(base["assets"]) == {archive_name(p) for p in PLATFORMS if p not in missing},
          "unexpected release platform set")
    return missing


def upload_mac(tag):
    """A partial upload can be resumed. Never replace a published file."""
    validate_tag(tag)
    dest = Path("artifacts")
    files = [MAC_MANIFEST, MAC_SBOM]
    for name in json.loads((dest / MAC_MANIFEST).read_text())["assets"]:
        check(name in {archive_name(p) for p in MACS}, "unexpected Mac archive")
        files += [name, name + ".sha256"]
    assets = json.loads(run("gh", "api", f"repos/{REPO}/releases/tags/{tag}"))["assets"]
    existing = {a["name"]: a["digest"] for a in assets}
    pending = []
    for name in files:
        if name in existing:
            check(existing[name] == "sha256:" + sha(dest / name), f"conflict for {name}")
        else:
            pending.append(dest / name)
    if pending:
        subprocess.run(["gh", "release", "upload", tag, *pending], check=True)


def validate_tag(tag):
    check(re.fullmatch(r"v\d+\.\d+\.\d+(?:-[a-zA-Z0-9.-]+)?", tag), "expected a version tag")


def verify(tag, mode, dest):
    validate_tag(tag)
    dest.mkdir(exist_ok=True, parents=True)
    ref = f"refs/tags/{tag}"
    commit = run("git", "rev-parse", f"{ref}^{{commit}}")
    verify_args = ["gh", "attestation", "verify", "--repo", REPO, "--signer-workflow",
                   f"{REPO}/.github/workflows/ci.yml", "--source-ref", "refs/heads/master",
                   "--source-digest", commit]
    def download(names):
        subprocess.run(["gh", "release", "download", tag, "-R", REPO, "-D", dest,
                        *(arg for name in names for arg in ("-p", name))], check=True)

    def catalog(name, sbom):
        download([name, sbom])
        # Newly published provenance can take a few seconds to propagate.
        for attempt in range(5):
            result = subprocess.run([*verify_args, dest / name])
            if result.returncode == 0:
                break
            if attempt == 4:
                result.check_returncode()
            time.sleep(6)
        pins = json.loads((dest / name).read_text())
        check(pins["version"] == tag[1:] and pins["commit"] == commit, "wrong release identity")
        check(sha(dest / sbom) == pins["sbom"], "SBOM digest mismatch")
        return pins

    pins = catalog(MANIFEST, SBOM)
    missing = deferred_platforms(pins)
    with tempfile.TemporaryDirectory() as tmp:
        signers = Path(tmp).absolute() / "signers"
        signers.write_text(f"release {pins['tagKey']}\n")
        subprocess.run(["git", "-c", f"gpg.ssh.allowedSignersFile={signers}",
                        "verify-tag", ref], check=True)
    if mode == "index":
        return pins
    selected = [p for p in PLATFORMS if p not in missing]
    if mode == "docker":
        selected = [p for p in selected if p.startswith("linux-")]
    if mode == "darwin" or (missing and mode == "verify"):
        check(missing, "no deferred Mac builds in this release")
        extra = catalog(MAC_MANIFEST, MAC_SBOM)
        check(set(extra["assets"]) == {archive_name(p) for p in missing}, "wrong Mac platform set")
        if mode == "darwin":
            pins, selected = extra, missing
        else:
            pins["assets"].update(extra["assets"])
            selected += missing
    download([archive_name(p) for p in selected])
    for platform in selected:
        name = archive_name(platform)
        path = dest / name
        pin = pins["assets"][name]
        check(sha(path) == pin["sha256"], f"digest mismatch: {name}")
        check(inspect(platform, path) == pin, f"payload mismatch: {name}")
        if mode in ("verify", "darwin", "primary"):
            subprocess.run([*verify_args, path], check=True)
    if mode in ("npm", "darwin"):
        pkg = Path("npm/package.json")
        meta = json.loads(pkg.read_text())
        check(meta["version"] == tag[1:] and run("git", "rev-parse", "HEAD") == commit,
              "package checkout does not match the verified tag")
        if mode == "darwin":
            # Metadata only. No install scripts, binary entry points or latest tag.
            meta = {k: meta[k] for k in ("name", "version", "repository", "license")}
            meta.update(version=tag[1:] + "-darwin.0", files=[],
                        description="Verified DonSeTch macOS release checksums")
        meta["donsetchRelease"] = pins
        write(pkg, meta)
    return pins


def verify_npm_package(root, pins):
    version = pins["version"]
    archive = root / f"donsetch-{version}.tgz"
    bundle = root / "provenance.json"
    for file in (archive, bundle):
        check(file.is_file() and not file.is_symlink() and file.stat().st_size <= 8 << 20,
              f"invalid recovery file: {file.name}")
    subprocess.run(["gh", "attestation", "verify", archive, "--repo", REPO,
                    "--bundle", bundle, "--digest-alg", "sha512", "--deny-self-hosted-runners",
                    "--signer-workflow", f"{REPO}/.github/workflows/npm-publish.yml",
                    "--source-ref", "refs/heads/master", "--source-digest", pins["commit"]], check=True)
    with tarfile.open(archive, "r:gz") as package:
        member = package.getmember("package/package.json")
        check(member.isreg() and member.size <= 1 << 20, "invalid npm manifest")
        with package.extractfile(member) as stream:
            meta = json.load(stream)
    check(meta["name"] == "donsetch" and meta["version"] == version
          and meta["donsetchRelease"] == pins, "npm package does not match the signed release")
    return archive, bundle


def npm_metadata(version):
    url = f"https://registry.npmjs.org/donsetch/{version}"
    try:
        with urllib.request.urlopen(url, timeout=20) as response:
            return json.load(response)
    except urllib.error.HTTPError as error:
        if error.code != 404:
            raise
        return None


def confirm_npm(archive, pins):
    with archive.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha512").digest()
    integrity = "sha512-" + base64.b64encode(digest).decode("ascii")
    deadline = time.monotonic() + 600
    while time.monotonic() < deadline:
        meta = npm_metadata(pins["version"])
        if meta is not None:
            check(meta["dist"]["integrity"] == integrity and meta["donsetchRelease"] == pins,
                  "registry package differs from the verified artifact")
            if meta["dist"].get("attestations", {}).get("provenance", {}).get("predicateType"):
                return
        time.sleep(10)
    raise SystemExit("npm accepted the upload but the package or provenance is still missing")


def recover_npm(tag, run_id):
    """Publish the original CI package with local npm authentication, never rebuild it."""
    validate_tag(tag)
    check(re.fullmatch(r"[1-9][0-9]*", run_id), "expected a GitHub Actions run ID")
    version = tag[1:]
    check(npm_metadata(version) is None, f"donsetch@{version} is already published")
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        pins = verify(tag, "primary", root / "release")
        subprocess.run(["gh", "run", "download", run_id, "-R", REPO,
                        "-n", f"npm-recovery-{tag}", "-D", root / "package"], check=True)
        archive, bundle = verify_npm_package(root / "package", pins)
        prerelease = version.partition("-")[2]
        dist_tag = prerelease.split(".")[0] if prerelease else "latest"
        subprocess.run(["npm", "publish", archive, "--registry", "https://registry.npmjs.org/",
                        "--ignore-scripts",
                        "--access", "public", "--tag", dist_tag, "--provenance-file", bundle],
                       cwd=root, check=True)
        confirm_npm(archive, pins)
        print(f"Verified npm package and provenance for {tag}")


if __name__ == "__main__":
    op, value, *args = sys.argv[1:]
    if op == "pack":
        pack(value, Path("target/dist-thin"), Path.cwd())
    elif op == "manifest":
        manifest(value, *args)
    elif op == "manifest-mac":
        manifest(value, None, supplement=True)
    elif op == "upload-mac":
        upload_mac(value)
    elif op in ("npm", "docker", "darwin"):
        verify(value, op, Path(args[0]))
    elif op == "recover-npm":
        recover_npm(value, *args)
    elif op in ("verify", "primary", "repack"):
        with tempfile.TemporaryDirectory() as tmp:
            pins = verify(value, "primary" if op == "primary" else "verify", Path(tmp))
            if op == "repack":
                platform = args[0]
                pack(platform, Path("target/dist-thin"), Path(tmp))
                name = archive_name(platform)
                check(sha(Path(tmp) / name) == pins["assets"][name]["sha256"], "rebuild differs")
            print(f"Verified {value} at {pins['commit']} ({len(pins['assets'])} archives)")
            if op == "primary" and pins.get("deferred"):
                print("Excluded from this check (separate Mac delivery): " + ", ".join(pins["deferred"]))
    else:
        raise SystemExit("expected pack, manifest, manifest-mac, upload-mac, npm, docker, darwin, "
                         "primary, verify, recover-npm or repack")
