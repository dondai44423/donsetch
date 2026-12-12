"""Binary discovery, SHA-256 verified release install, and update helpers for DonSeTch.

Pure Python standard library — zero third-party dependencies.
Supports Linux (x86_64, ARM64), macOS (ARM64, x86_64), and Windows (x86_64, ARM64 via x64).
"""

from __future__ import annotations

import hashlib
import json
import logging
import os
import platform
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import threading
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any, Callable, Optional

logger = logging.getLogger("donsetch.binary")

REPO = "dondai44423/donsetch"
RELEASES_API = f"https://api.github.com/repos/{REPO}/releases/latest"
RELEASES_DOWNLOAD = f"https://github.com/{REPO}/releases/download"
USER_AGENT = "donsetch-hermes-plugin"

_install_lock = threading.Lock()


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
    """Cheap version/change stamp for schema cache invalidation."""
    try:
        st = path.stat()
        return f"{path.resolve()}:{st.st_size}:{st.st_mtime_ns}"
    except OSError:
        return None


def read_version(binary_path: Path, timeout: float = 10.0) -> str:
    """Return the installed donsetch version string (e.g. '5.7.12'), or ''."""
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


def _fetch_latest_tag(timeout: float = 15.0) -> str:
    raw = _http_get_bytes(RELEASES_API, timeout=timeout)
    data = json.loads(raw.decode("utf-8"))
    tag = str(data.get("tag_name") or "").strip()
    if not tag:
        raise RuntimeError("GitHub Releases API returned no tag_name for donsetch")
    return tag


def _parse_sha256_for_asset(sums_text: str, asset_name: str) -> Optional[str]:
    for line in sums_text.splitlines():
        parts = line.strip().split()
        if len(parts) >= 2:
            digest = parts[0].strip().lower()
            filename = parts[1].lstrip("*").strip()
            if filename == asset_name and len(digest) == 64:
                return digest
    return None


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


def install_latest_binary(
    data_dir: Path,
    *,
    tag: Optional[str] = None,
    log_fn: Optional[Callable[[str], None]] = None,
) -> Path:
    """Download, SHA-256 verify, and install the official donsetch release into data_dir/bin."""
    asset = platform_asset_name()
    if not asset:
        raise RuntimeError(
            f"No prebuilt DonSeTch binary for {platform.system()}/{platform.machine()}. "
            "Install from source (cargo install) or set binary_path in plugin config."
        )

    with _install_lock:
        release_tag = tag or _fetch_latest_tag()
        base_url = f"{RELEASES_DOWNLOAD}/{release_tag}"
        if log_fn:
            log_fn(f"Downloading DonSeTch {release_tag} ({asset})...")

        sums_raw = _http_get_bytes(f"{base_url}/SHA256SUMS.txt", timeout=20.0)
        expected_sha = _parse_sha256_for_asset(sums_raw.decode("utf-8", errors="replace"), asset)
        if not expected_sha:
            raise RuntimeError(f"SHA256SUMS.txt for {release_tag} does not list {asset}")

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
                    tmp_dest = bin_dir / f".{item.name}.new"
                    shutil.copy2(item, tmp_dest)
                    os.replace(tmp_dest, dest)

        installed = managed_binary_path(data_dir)
        if not _is_executable_file(installed):
            raise RuntimeError(f"Installed binary is not executable: {installed}")
        return installed


def ensure_binary(
    data_dir: Path,
    *,
    configured_path: str = "",
    auto_install: bool = True,
) -> Path:
    """Locate donsetch or auto-install it into data_dir/bin when auto_install is enabled."""
    existing = find_binary(data_dir, configured_path)
    if existing is not None:
        return existing
    if not auto_install:
        raise FileNotFoundError(
            "donsetch binary not found and auto_install is disabled. "
            "Run `npm install -g donsetch` (or `/donsetch install`) or set `binary_path`."
        )
    return install_latest_binary(data_dir)


def update_binary(
    data_dir: Path,
    *,
    configured_path: str = "",
    auto_install: bool = True,
) -> dict[str, Any]:
    """Update the active donsetch binary using donsetch's built-in verified updater.

    Returns a structured status dict: {ok, updated, before, after, path, message}.
    """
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
        installed = install_latest_binary(data_dir)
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
