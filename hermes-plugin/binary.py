"""Binary discovery, SHA-256 verified release install, and bounded update helpers for DonSeTch.

Pure Python standard library — zero third-party dependencies.
Supports Linux (x86_64, ARM64), macOS (ARM64, x86_64), and Windows (x86_64, ARM64 via x64).
"""

from __future__ import annotations

import hashlib
import json
import logging
import os
import platform
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import urllib.error
import urllib.request
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Any, Callable, Optional

logger = logging.getLogger("donsetch.binary")

REPO = "dondai44423/donsetch"
RELEASES_ATOM = f"https://github.com/{REPO}/releases.atom"
RELEASES_API = f"https://api.github.com/repos/{REPO}/releases/latest"
RELEASES_DOWNLOAD = f"https://github.com/{REPO}/releases/download"
USER_AGENT = "donsetch-hermes-plugin"

_install_lock = threading.Lock()
_SEMVER_RE = re.compile(r"^v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$")
_DISPLACED_RE = re.compile(r"\.old-\d+-\d+$")


def is_windows() -> bool:
    return os.name == "nt" or sys.platform.startswith("win")


def exe_name() -> str:
    return "donsetch.exe" if is_windows() else "donsetch"


def platform_asset_name() -> Optional[str]:
    """Return the official GitHub Release archive name for this OS/CPU, or None."""
    sys_name = platform.system().lower()
    machine = platform.machine().lower()
    if sys_name == "linux":
        if machine in ("x86_64", "amd64"):
            return "donsetch-linux-x64.tar.gz"
        if machine in ("aarch64", "arm64"):
            return "donsetch-linux-arm64.tar.gz"
    elif sys_name == "darwin":
        if machine in ("arm64", "aarch64"):
            return "donsetch-darwin-arm64.tar.gz"
        if machine in ("x86_64", "amd64"):
            return "donsetch-darwin-x64.tar.gz"
    elif sys_name == "windows" or is_windows():
        if machine in ("x86_64", "amd64", "arm64", "aarch64"):
            return "donsetch-win32-x64.tar.gz"
    return None


def parse_semver(version: str) -> Optional[tuple[int, int, int, str]]:
    """Parse ``[v]MAJOR.MINOR.PATCH[-prerelease]`` into a comparable tuple, or None."""
    m = _SEMVER_RE.match((version or "").strip())
    if not m:
        return None
    return (int(m.group(1)), int(m.group(2)), int(m.group(3)), m.group(4) or "")


def normalize_tag(version_or_tag: str) -> str:
    """Return a GitHub release tag (``vX.Y.Z``) for a version string."""
    cleaned = (version_or_tag or "").strip()
    if not cleaned:
        return ""
    return cleaned if cleaned.startswith("v") else f"v{cleaned}"


def version_lt(a: str, b: str) -> bool:
    """True when semver ``a`` is strictly older than semver ``b`` (fail-safe False)."""
    pa = parse_semver(a)
    pb = parse_semver(b)
    if pa is None or pb is None:
        return False
    if pa[:3] != pb[:3]:
        return pa[:3] < pb[:3]
    # Same major.minor.patch: prerelease < stable; compare prerelease identifiers if both present.
    pre_a, pre_b = pa[3], pb[3]
    if pre_a == pre_b:
        return False
    if not pre_a:
        return False
    if not pre_b:
        return True
    return pre_a < pre_b


def _is_executable_file(path: Path) -> bool:
    if not path.is_file():
        return False
    if is_windows():
        return True
    return os.access(path, os.X_OK)


def managed_bin_dir(data_dir: Path) -> Path:
    return data_dir / "bin"


def managed_binary_path(data_dir: Path) -> Path:
    return managed_bin_dir(data_dir) / exe_name()


def is_managed_binary(binary_path: Path, data_dir: Path) -> bool:
    """True when ``binary_path`` lives inside this plugin's own ``data_dir/bin`` directory."""
    try:
        return binary_path.resolve().parent == managed_bin_dir(data_dir).resolve()
    except OSError:
        return binary_path.parent == managed_bin_dir(data_dir)


def has_explicit_binary_override(configured_path: str = "") -> bool:
    """True when the user pinned a binary via ``binary_path`` config or ``DONSETCH_BINARY``."""
    return bool((configured_path or "").strip() or os.environ.get("DONSETCH_BINARY", "").strip())


def _candidate_paths(data_dir: Optional[Path], configured_path: str = "") -> list[Path]:
    """Return ordered candidate locations for an existing donsetch binary."""
    candidates: list[Path] = []
    name = exe_name()

    if configured_path and configured_path.strip():
        candidates.append(Path(configured_path.strip()).expanduser())

    env_bin = os.environ.get("DONSETCH_BINARY", "").strip()
    if env_bin:
        candidates.append(Path(env_bin).expanduser())

    if data_dir is not None:
        candidates.append(managed_binary_path(data_dir))

    on_path = shutil.which(name) or shutil.which("donsetch")
    if on_path:
        candidates.append(Path(on_path))

    home = Path.home()
    if is_windows():
        appdata = os.environ.get("APPDATA", "")
        localappdata = os.environ.get("LOCALAPPDATA", "")
        if appdata:
            candidates.append(Path(appdata) / "npm" / "node_modules" / "donsetch" / "binaries" / name)
        if localappdata:
            npm_cache = Path(localappdata) / "donsetch" / "npm"
            if npm_cache.is_dir():
                for found in sorted(npm_cache.glob(f"*/*/{name}"), reverse=True):
                    candidates.append(found)
        candidates.append(home / ".cargo" / "bin" / name)
    else:
        candidates.extend([
            home / ".local" / "lib" / "node_modules" / "donsetch" / "binaries" / name,
            home / ".local" / "bin" / name,
            home / ".cargo" / "bin" / name,
            Path("/opt/homebrew/bin") / name,
            Path("/usr/local/bin") / name,
            Path("/usr/local/lib/node_modules/donsetch/binaries") / name,
        ])
        cache_roots = [home / ".cache" / "donsetch" / "npm"]
        if sys.platform == "darwin":
            cache_roots.insert(0, home / "Library" / "Caches" / "donsetch" / "npm")
        for cache_root in cache_roots:
            if cache_root.is_dir():
                for found in sorted(cache_root.glob(f"*/*/{name}"), reverse=True):
                    candidates.append(found)

    return candidates


def find_binary(data_dir: Optional[Path] = None, configured_path: str = "") -> Optional[Path]:
    """Return the first usable donsetch binary on this machine, or None (no network)."""
    seen: set[str] = set()
    for candidate in _candidate_paths(data_dir, configured_path):
        key = str(candidate)
        if key in seen:
            continue
        seen.add(key)
        try:
            if _is_executable_file(candidate):
                return candidate
        except OSError:
            continue
    return None


def binary_fingerprint(path: Path) -> Optional[str]:
    """Cheap version/change stamp for schema and sync cache invalidation."""
    try:
        st = path.stat()
        return f"{path.resolve()}:{st.st_size}:{st.st_mtime_ns}"
    except OSError:
        return None


def read_version(binary_path: Path, timeout: float = 10.0) -> str:
    """Return the installed donsetch version string (e.g. '5.7.14'), or ''."""
    try:
        proc = subprocess.run(
            [str(binary_path), "--version"],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=timeout,
            check=False,
        )
        out = (proc.stdout or proc.stderr or "").strip()
        for token in out.split():
            cleaned = token.lstrip("v")
            parts = cleaned.split(".")
            if len(parts) >= 2 and all(p.isdigit() for p in parts[:2]):
                return cleaned
        return out.splitlines()[0].strip() if out else ""
    except (OSError, subprocess.SubprocessError):
        return ""


def _http_get_bytes(url: str, timeout: float = 60.0) -> bytes:
    if not url.startswith("https://"):
        raise ValueError(f"Refusing non-HTTPS URL: {url}")
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.read()


def _parse_latest_tag_from_atom(atom_xml: str) -> Optional[str]:
    """Extract the newest stable release tag (``vX.Y.Z``) from GitHub's releases.atom feed."""
    try:
        root = ET.fromstring(atom_xml)
    except ET.ParseError:
        return None
    ns = "{http://www.w3.org/2005/Atom}"
    for entry in root.findall(f"{ns}entry"):
        candidates: list[str] = []
        link = entry.find(f"{ns}link")
        if link is not None:
            href = str(link.attrib.get("href") or "")
            if "/releases/tag/" in href:
                candidates.append(href.rsplit("/releases/tag/", 1)[-1].split("?", 1)[0].strip())
        title = entry.find(f"{ns}title")
        if title is not None and title.text:
            candidates.append(title.text.strip().split()[0])
        for cand in candidates:
            parsed = parse_semver(cand)
            if parsed is not None and not parsed[3]:
                return normalize_tag(cand)
    return None


def _fetch_latest_tag(timeout: float = 15.0) -> str:
    """Resolve the latest stable GitHub Release tag without hitting GitHub API rate limits."""
    try:
        atom_raw = _http_get_bytes(RELEASES_ATOM, timeout=timeout)
        tag = _parse_latest_tag_from_atom(atom_raw.decode("utf-8", errors="replace"))
        if tag:
            return tag
    except Exception as exc:
        logger.debug("releases.atom lookup failed, falling back to Releases API: %s", exc)

    raw = _http_get_bytes(RELEASES_API, timeout=timeout)
    data = json.loads(raw.decode("utf-8"))
    tag = str(data.get("tag_name") or "").strip()
    if not tag:
        raise RuntimeError("GitHub Releases API returned no tag_name for donsetch")
    return tag


def _parse_sha256_for_asset(sums_text: str, asset_name: str) -> Optional[str]:
    """Parse a per-asset ``.sha256`` file or multi-line ``SHA256SUMS.txt`` manifest."""
    for line in sums_text.splitlines():
        parts = line.strip().split()
        if not parts:
            continue
        digest = parts[0].strip().lower()
        if len(digest) != 64 or not all(c in "0123456789abcdef" for c in digest):
            continue
        if len(parts) == 1:
            return digest
        filename = parts[1].lstrip("*").strip()
        if filename == asset_name or Path(filename).name == asset_name:
            return digest
    return None


def _fetch_expected_sha256(base_url: str, asset: str, release_tag: str) -> str:
    """Fetch and parse the release SHA-256 digest for ``asset``."""
    per_asset_url = f"{base_url}/{asset}.sha256"
    try:
        sums_raw = _http_get_bytes(per_asset_url, timeout=20.0)
        expected = _parse_sha256_for_asset(sums_raw.decode("utf-8", errors="replace"), asset)
        if expected:
            return expected
    except urllib.error.HTTPError as exc:
        code = exc.code
        exc.close()
        if code != 404:
            raise

    # Legacy/mirror fallback if a release only ships a combined SHA256SUMS.txt manifest.
    sums_raw = _http_get_bytes(f"{base_url}/SHA256SUMS.txt", timeout=20.0)
    expected = _parse_sha256_for_asset(sums_raw.decode("utf-8", errors="replace"), asset)
    if not expected:
        raise RuntimeError(f"Checksum manifest for {release_tag} does not list {asset}")
    return expected


def _safe_extract_tar(archive_path: Path, dest_dir: Path) -> None:
    """Extract a .tar.gz safely, rejecting path traversal and symlinks escaping dest_dir."""
    dest_resolved = dest_dir.resolve()
    with tarfile.open(archive_path, "r:gz") as tf:
        for member in tf.getmembers():
            if member.issym() or member.islnk():
                continue
            target = (dest_dir / member.name).resolve()
            if target != dest_resolved and dest_resolved not in target.parents:
                raise RuntimeError(f"Refusing archive member outside destination: {member.name}")
            if member.isdir():
                target.mkdir(parents=True, exist_ok=True)
            elif member.isfile():
                target.parent.mkdir(parents=True, exist_ok=True)
                src = tf.extractfile(member)
                if src is not None:
                    with src, open(target, "wb") as dst:
                        shutil.copyfileobj(src, dst)
                    if not is_windows() and (member.mode & 0o111):
                        os.chmod(target, stat.S_IRWXU | stat.S_IRGRP | stat.S_IXGRP | stat.S_IROTH | stat.S_IXOTH)


def _sweep_displaced(bin_dir: Path) -> None:
    """Delete unlocked ``*.old-<pid>-<nanos>`` files left over from Windows in-use swaps."""
    try:
        for entry in bin_dir.iterdir():
            if entry.is_file() and _DISPLACED_RE.search(entry.name):
                try:
                    entry.unlink()
                except OSError:
                    pass
    except OSError:
        pass


def _bladebro_is_newer(live_path: Path, staged_path: Path) -> bool:
    """True when an existing Bladebro companion in ``bin_dir`` is strictly newer than the bundled copy."""
    if not live_path.is_file() or not staged_path.is_file():
        return False
    env = {**os.environ, "BLADE_NO_UPDATE_CHECK": "1"}
    try:
        live_proc = subprocess.run(
            [str(live_path), "--version"],
            capture_output=True, text=True, encoding="utf-8", errors="replace",
            timeout=2.0, check=False, env=env,
        )
        staged_proc = subprocess.run(
            [str(staged_path), "--version"],
            capture_output=True, text=True, encoding="utf-8", errors="replace",
            timeout=2.0, check=False, env=env,
        )
    except (OSError, subprocess.SubprocessError):
        return False
    if live_proc.returncode != 0 or staged_proc.returncode != 0:
        return False
    live_ver = _first_semver_token(live_proc.stdout or live_proc.stderr or "")
    staged_ver = _first_semver_token(staged_proc.stdout or staged_proc.stderr or "")
    return bool(live_ver and staged_ver and version_lt(staged_ver, live_ver))


def _first_semver_token(text: str) -> str:
    for token in (text or "").split():
        cleaned = token.lstrip("v").strip("(),;:")
        if parse_semver(cleaned) is not None:
            return cleaned
    return ""


def _replace_file_safe(src: Path, dest: Path) -> None:
    """Atomically replace ``dest`` with ``src``, displacing locked Windows executables/DLLs."""
    tmp_dest = dest.parent / f".{dest.name}.new"
    try:
        shutil.copy2(src, tmp_dest)
        try:
            os.replace(tmp_dest, dest)
        except PermissionError:
            if not is_windows() or not dest.exists():
                raise
            aside = dest.with_name(f"{dest.name}.old-{os.getpid()}-{time.time_ns()}")
            os.replace(dest, aside)
            os.replace(tmp_dest, dest)
    except Exception:
        try:
            tmp_dest.unlink(missing_ok=True)
        except OSError:
            pass
        raise


def install_latest_binary(
    data_dir: Path,
    *,
    tag: Optional[str] = None,
    log_fn: Optional[Callable[[str], None]] = None,
    before_replace: Optional[Callable[[], None]] = None,
) -> Path:
    """Download, SHA-256 verify, and install the official donsetch release into ``data_dir/bin``."""
    asset = platform_asset_name()
    if not asset:
        raise RuntimeError(
            f"No prebuilt DonSeTch binary for {platform.system()}/{platform.machine()}. "
            "Install from source (cargo install) or set binary_path in plugin config."
        )

    with _install_lock:
        release_tag = normalize_tag(tag) if tag else _fetch_latest_tag()
        base_url = f"{RELEASES_DOWNLOAD}/{release_tag}"
        if log_fn:
            log_fn(f"Downloading DonSeTch {release_tag} ({asset})...")

        expected_sha = _fetch_expected_sha256(base_url, asset, release_tag)
        archive_bytes = _http_get_bytes(f"{base_url}/{asset}", timeout=180.0)
        actual_sha = hashlib.sha256(archive_bytes).hexdigest().lower()
        if actual_sha != expected_sha:
            raise RuntimeError(
                f"SHA-256 verification failed for {asset}: expected {expected_sha}, got {actual_sha}"
            )

        bin_dir = managed_bin_dir(data_dir)
        bin_dir.parent.mkdir(parents=True, exist_ok=True)

        with tempfile.TemporaryDirectory(prefix="donsetch-install-", dir=str(bin_dir.parent)) as tmp:
            tmp_path = Path(tmp)
            archive_path = tmp_path / asset
            archive_path.write_bytes(archive_bytes)
            stage_dir = tmp_path / "extracted"
            stage_dir.mkdir(parents=True, exist_ok=True)
            _safe_extract_tar(archive_path, stage_dir)

            target_exe = exe_name()
            found_bin = stage_dir / target_exe
            if not found_bin.is_file():
                matches = list(stage_dir.rglob(target_exe))
                if not matches:
                    raise RuntimeError(f"Archive {asset} did not contain {target_exe}")
                extract_root = matches[0].parent
            else:
                extract_root = stage_dir

            if not is_windows():
                for candidate in extract_root.iterdir():
                    if candidate.is_file() and candidate.name in (target_exe, "bladebro"):
                        os.chmod(candidate, 0o755)

            # Stop any active daemon right before swapping binaries (never before network
            # download/checksum verification succeeds, so 404/network errors leave it running).
            if before_replace is not None:
                try:
                    before_replace()
                except Exception:
                    pass

            # Swap files into bin_dir atomically per file so runtime libs (Bladebro, DLLs, dylibs)
            # land right beside donsetch.
            bin_dir.mkdir(parents=True, exist_ok=True)
            for item in extract_root.iterdir():
                dest = bin_dir / item.name
                if item.is_dir():
                    if dest.exists():
                        shutil.rmtree(dest)
                    shutil.copytree(item, dest)
                else:
                    if item.name in ("bladebro", "bladebro.exe") and _bladebro_is_newer(dest, item):
                        continue
                    _replace_file_safe(item, dest)
            _sweep_displaced(bin_dir)

        installed = managed_binary_path(data_dir)
        if not _is_executable_file(installed):
            raise RuntimeError(f"Installed binary is not executable: {installed}")
        return installed


def ensure_binary(
    data_dir: Path,
    *,
    configured_path: str = "",
    auto_install: bool = True,
    target_version: str = "",
    sync_with_plugin: bool = True,
) -> Path:
    """Locate donsetch or auto-install it into ``data_dir/bin`` when ``auto_install`` is enabled.

    When ``sync_with_plugin`` is True and ``target_version`` is a valid semver, initial install
    downloads the exact release tag matching the plugin version (falling back to latest only if
    that tag has not been published yet, e.g. from an unreleased local checkout).
    """
    existing = find_binary(data_dir, configured_path)
    if existing is not None:
        return existing
    if not auto_install:
        raise FileNotFoundError(
            "donsetch binary not found and auto_install is disabled. "
            "Run `npm install -g donsetch` (or `/donsetch install`) or set `binary_path`."
        )
    if sync_with_plugin and parse_semver(target_version):
        try:
            return install_latest_binary(data_dir, tag=normalize_tag(target_version))
        except urllib.error.HTTPError as exc:
            code = exc.code
            exc.close()
            if code != 404:
                raise
            logger.debug(
                "Release tag v%s not published yet; falling back to latest release",
                target_version,
            )
    return install_latest_binary(data_dir)


def sync_binary_to_plugin(
    data_dir: Path,
    plugin_version: str,
    *,
    configured_path: str = "",
    auto_install: bool = False,
    before_replace: Optional[Callable[[], None]] = None,
) -> dict[str, Any]:
    """Keep the plugin-managed donsetch binary aligned with ``plugin_version`` (bounded updates).

    - Never touches externally managed binaries (explicit ``binary_path``, ``DONSETCH_BINARY``,
      or system/npm/Homebrew installs outside ``data_dir/bin``).
    - Never downgrades a binary that is already at or newer than ``plugin_version``.
    - If the plugin's tag is not yet published on GitHub (HTTP 404), leaves the working binary
      untouched rather than jumping to an unrelated release.
    """
    target_ver = (plugin_version or "").strip().lstrip("v")
    if not parse_semver(target_ver):
        return {
            "ok": True,
            "updated": False,
            "skipped": True,
            "status": "invalid_version",
            "before": "",
            "after": "",
            "path": "",
            "message": f"Plugin version '{plugin_version}' is not a release semver; skipped bounded sync.",
        }

    if has_explicit_binary_override(configured_path):
        existing = find_binary(data_dir, configured_path)
        ver = read_version(existing) if existing else ""
        return {
            "ok": True,
            "updated": False,
            "skipped": True,
            "status": "external",
            "before": ver,
            "after": ver,
            "path": str(existing) if existing else "",
            "message": f"Using explicit binary override ({existing or configured_path}); bounded plugin sync skipped.",
        }

    existing = find_binary(data_dir, configured_path)
    if existing is None:
        if not auto_install:
            return {
                "ok": True,
                "updated": False,
                "skipped": True,
                "status": "missing",
                "before": "",
                "after": "",
                "path": "",
                "message": "donsetch binary not installed yet.",
            }
        try:
            try:
                installed = install_latest_binary(data_dir, tag=normalize_tag(target_ver))
            except urllib.error.HTTPError as exc:
                code = exc.code
                exc.close()
                if code != 404:
                    raise
                installed = install_latest_binary(data_dir)
        except Exception as exc:
            return {
                "ok": False,
                "updated": False,
                "skipped": False,
                "status": "error",
                "before": "",
                "after": "",
                "path": "",
                "message": f"Install failed: {exc}",
            }
        ver = read_version(installed)
        return {
            "ok": True,
            "updated": True,
            "skipped": False,
            "status": "installed",
            "before": "",
            "after": ver or target_ver,
            "path": str(installed),
            "message": f"Installed DonSeTch v{ver or target_ver} at {installed}",
        }

    before = read_version(existing)
    if not is_managed_binary(existing, data_dir):
        note = (
            f"External binary at {existing} is v{before or '?'} (plugin targets v{target_ver}); "
            "update via your package manager or run `/donsetch update`."
        )
        return {
            "ok": True,
            "updated": False,
            "skipped": True,
            "status": "external",
            "before": before,
            "after": before,
            "path": str(existing),
            "message": note,
        }

    if before and not version_lt(before, target_ver):
        status = "ahead" if version_lt(target_ver, before) else "up_to_date"
        return {
            "ok": True,
            "updated": False,
            "skipped": False,
            "status": status,
            "before": before,
            "after": before,
            "path": str(existing),
            "message": f"DonSeTch v{before} already satisfies plugin v{target_ver}.",
        }

    try:
        installed = install_latest_binary(
            data_dir,
            tag=normalize_tag(target_ver),
            before_replace=before_replace,
        )
        after = read_version(installed) or target_ver
        return {
            "ok": True,
            "updated": bool(after != before),
            "skipped": False,
            "status": "synced",
            "before": before,
            "after": after,
            "path": str(installed),
            "message": f"Synced plugin-managed DonSeTch binary v{before or '?'} -> v{after} (matched plugin v{target_ver}).",
        }
    except urllib.error.HTTPError as exc:
        code = exc.code
        exc.close()
        if code == 404:
            return {
                "ok": True,
                "updated": False,
                "skipped": True,
                "status": "tag_not_published",
                "before": before,
                "after": before,
                "path": str(existing),
                "message": f"Release tag v{target_ver} is not published yet; keeping DonSeTch v{before or '?'}.",
            }
        return {
            "ok": False,
            "updated": False,
            "skipped": False,
            "status": "error",
            "before": before,
            "after": before,
            "path": str(existing),
            "message": f"Bounded sync to v{target_ver} failed: {exc}",
        }
    except Exception as exc:
        return {
            "ok": False,
            "updated": False,
            "skipped": False,
            "status": "error",
            "before": before,
            "after": before,
            "path": str(existing),
            "message": f"Bounded sync to v{target_ver} failed: {exc}",
        }


def update_binary(
    data_dir: Path,
    *,
    configured_path: str = "",
    auto_install: bool = True,
    target_version: str = "",
    before_replace: Optional[Callable[[], None]] = None,
) -> dict[str, Any]:
    """Update the active donsetch binary.

    When ``target_version`` is provided, performs a bounded sync to that exact plugin release
    tag. Otherwise updates to the latest published release via ``donsetch update --yes``.
    Returns a structured status dict: ``{ok, updated, before, after, path, message}``.
    """
    if target_version:
        return sync_binary_to_plugin(
            data_dir,
            target_version,
            configured_path=configured_path,
            auto_install=auto_install,
            before_replace=before_replace,
        )

    binary = find_binary(data_dir, configured_path)
    if binary is None:
        if not auto_install:
            return {
                "ok": False,
                "updated": False,
                "before": "",
                "after": "",
                "path": "",
                "message": "donsetch binary not installed; run `/donsetch install` first.",
            }
        try:
            installed = install_latest_binary(data_dir)
        except Exception as exc:
            return {
                "ok": False,
                "updated": False,
                "before": "",
                "after": "",
                "path": "",
                "message": f"Install failed: {exc}",
            }
        ver = read_version(installed)
        return {
            "ok": True,
            "updated": True,
            "before": "",
            "after": ver,
            "path": str(installed),
            "message": f"Installed DonSeTch {ver} at {installed}",
        }

    before = read_version(binary)
    writable = os.access(binary.parent, os.W_OK)

    if not writable:
        # Package-manager-owned binary (e.g. Homebrew or /usr/local/bin): check only.
        proc = subprocess.run(
            [str(binary), "update", "--check"],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=30,
            check=False,
        )
        msg = (proc.stdout or proc.stderr or "").strip() or f"DonSeTch {before} (managed externally)"
        return {
            "ok": proc.returncode == 0,
            "updated": False,
            "before": before,
            "after": before,
            "path": str(binary),
            "message": msg,
        }

    if before_replace is not None:
        try:
            before_replace()
        except Exception:
            pass

    try:
        proc = subprocess.run(
            [str(binary), "update", "--yes"],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=180,
            check=False,
        )
        after = read_version(binary)
        output = (proc.stdout or proc.stderr or "").strip()
        if proc.returncode == 0:
            changed = bool(after and after != before)
            return {
                "ok": True,
                "updated": changed,
                "before": before,
                "after": after or before,
                "path": str(binary),
                "message": output or (f"Updated {before} -> {after}" if changed else f"Already up to date ({before})"),
            }
        return {
            "ok": False,
            "updated": False,
            "before": before,
            "after": after or before,
            "path": str(binary),
            "message": output or f"donsetch update exited with code {proc.returncode}",
        }
    except (OSError, subprocess.SubprocessError) as exc:
        return {
            "ok": False,
            "updated": False,
            "before": before,
            "after": before,
            "path": str(binary),
            "message": f"Update failed: {exc}",
        }
