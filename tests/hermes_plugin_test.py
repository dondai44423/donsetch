"""Offline unit & regression tests for the native Hermes Agent plugin (`hermes-plugin/`)."""

from __future__ import annotations

import hashlib
import importlib.util
import io
import json
import os
import sys
import tarfile
import tempfile
import unittest
import urllib.error
from pathlib import Path
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parent.parent
PLUGIN_DIR = REPO_ROOT / "hermes-plugin"


def _load_plugin_pkg():
    pkg_name = "donsetch_hermes_plugin_testpkg"
    if pkg_name in sys.modules:
        return sys.modules[pkg_name]
    spec = importlib.util.spec_from_file_location(
        pkg_name,
        PLUGIN_DIR / "__init__.py",
        submodule_search_locations=[str(PLUGIN_DIR)],
    )
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    sys.modules[pkg_name] = mod
    spec.loader.exec_module(mod)
    return mod


plugin = _load_plugin_pkg()
binary = sys.modules["donsetch_hermes_plugin_testpkg.binary"]
client_mod = sys.modules["donsetch_hermes_plugin_testpkg.client"]


def _make_fake_release_tarball(version: str, asset_name: str) -> tuple[bytes, str]:
    """Build an in-memory .tar.gz containing an executable fake `donsetch` printing `version`."""
    buf = io.BytesIO()
    exe = binary.exe_name()
    script = f"#!/bin/sh\necho 'DonSeTch {version}'\n".encode("utf-8")
    with tarfile.open(fileobj=buf, mode="w:gz") as tf:
        info = tarfile.TarInfo(name=exe)
        info.size = len(script)
        info.mode = 0o755
        tf.addfile(info, io.BytesIO(script))
    tar_bytes = buf.getvalue()
    digest = hashlib.sha256(tar_bytes).hexdigest()
    sha_text = json.dumps({"name":"donsetch","version":version,"donsetchRelease":{
        "version":version,"assets":{asset_name:{"sha256":digest}}}})
    return tar_bytes, sha_text


class _MemState:
    def __init__(self, data_dir: Path) -> None:
        self.data_dir = str(data_dir)
        self._store: dict = {}

    def get(self, key: str, default=None):
        return self._store.get(key, default)

    def set(self, key: str, value) -> None:
        self._store[key] = value


class HermesPluginTests(unittest.TestCase):
    def test_semver_and_version_lt(self) -> None:
        self.assertEqual(binary.parse_semver("5.7.14"), (5, 7, 14, ""))
        self.assertEqual(binary.parse_semver("v5.7.14-rc.1"), (5, 7, 14, "rc.1"))
        self.assertIsNone(binary.parse_semver("dev-snapshot"))

        self.assertTrue(binary.version_lt("5.7.12", "5.7.13"))
        self.assertTrue(binary.version_lt("5.7.14-rc.1", "5.7.14"))
        self.assertFalse(binary.version_lt("5.7.14", "5.7.14"))
        self.assertFalse(binary.version_lt("5.7.15", "5.7.14"))
        self.assertFalse(binary.version_lt("5.7.14", "5.7.14-rc.1"))
        self.assertFalse(binary.version_lt("dev", "5.7.14"))

    def test_releases_atom_parser_skips_prereleases(self) -> None:
        atom = """<?xml version="1.0" encoding="UTF-8"?>
        <feed xmlns="http://www.w3.org/2005/Atom">
          <entry>
            <title>v5.8.0-rc.1</title>
            <link href="https://github.com/dondai44423/donsetch/releases/tag/v5.8.0-rc.1"/>
          </entry>
          <entry>
            <title>v5.7.13</title>
            <link href="https://github.com/dondai44423/donsetch/releases/tag/v5.7.13"/>
          </entry>
        </feed>"""
        self.assertEqual(binary._parse_latest_tag_from_atom(atom), "v5.7.13")

    def test_per_asset_sha256_parsing_and_mismatch_rejection(self) -> None:
        asset = binary.platform_asset_name()
        assert asset is not None
        with mock.patch.object(binary, "_http_get_bytes", return_value=b"{}"):
            with self.assertRaisesRegex(RuntimeError, "Missing or invalid npm release pin"):
                binary._fetch_expected_sha256(asset, "v5.7.14")

        with tempfile.TemporaryDirectory() as td:
            data_dir = Path(td)
            tar_bytes, _ = _make_fake_release_tarball("5.7.14", asset)
            bad_sha = _make_fake_release_tarball("5.7.14", asset)[1].encode()
            tar_bytes += b"tampered"

            def fake_get(url: str, timeout: float = 60.0) -> bytes:
                if url == "https://registry.npmjs.org/donsetch/5.7.14":
                    return bad_sha
                if url.endswith(f"/{asset}"):
                    return tar_bytes
                raise AssertionError(f"Unexpected URL: {url}")

            with mock.patch.object(binary, "_http_get_bytes", side_effect=fake_get):
                with self.assertRaisesRegex(RuntimeError, "SHA-256 verification failed"):
                    binary.install_latest_binary(data_dir, tag="v5.7.14")

    def test_deferred_mac_pin_downloads_the_original_release(self) -> None:
        asset = "donsetch-darwin-x64.tar.gz"
        tar, text = _make_fake_release_tarball("5.7.14", asset)
        late = json.loads(text)
        late["version"] = "5.7.14-darwin.0"
        late["donsetchRelease"]["commit"] = "a" * 40
        base = {"name": "donsetch", "version": "5.7.14", "donsetchRelease": {
            "version": "5.7.14", "commit": "a" * 40, "deferred": [asset], "assets": {}}}
        registry = "https://registry.npmjs.org/donsetch/5.7.14"
        with (
            tempfile.TemporaryDirectory() as td,
            mock.patch.object(binary, "platform_asset_name", return_value=asset),
            mock.patch.object(binary, "_http_get_bytes", side_effect=[
                json.dumps(base).encode(), json.dumps(late).encode(), tar,
            ]) as get,
        ):
            binary.install_latest_binary(Path(td), tag="v5.7.14")
            self.assertEqual([call.args[0] for call in get.call_args_list], [
                registry, f"{registry}-darwin.0", f"{binary.RELEASES_DOWNLOAD}/v5.7.14/{asset}",
            ])

    def test_deferred_mac_pin_never_repairs_invalid_pins_or_switches_releases(self) -> None:
        mac = "donsetch-darwin-arm64.tar.gz"
        linux = "donsetch-linux-x64.tar.gz"
        base = {"version": "5.7.14", "commit": "a" * 40, "deferred": [mac], "assets": {}}

        def metadata(pins: dict, version: str = "5.7.14") -> bytes:
            return json.dumps({"name": "donsetch", "version": version, "donsetchRelease": pins}).encode()

        for asset, change in [
            (mac, {"assets": {mac: None}}), (mac, {"deferred": mac}),
            (mac, {"commit": "z" * 40}), (linux, {"deferred": [linux]}),
        ]:
            with self.subTest(change=change), mock.patch.object(
                binary, "_http_get_bytes", return_value=metadata({**base, **change})
            ) as get:
                with self.assertRaisesRegex(RuntimeError, "invalid npm release pin"):
                    binary._fetch_expected_sha256(asset, "v5.7.14")
                self.assertEqual(get.call_count, 1)

        late = {**base, "commit": "b" * 40, "assets": {mac: {"sha256": "1" * 64}}}
        with mock.patch.object(binary, "_http_get_bytes", side_effect=[
            metadata(base), metadata(late, "5.7.14-darwin.0"),
        ]):
            with self.assertRaisesRegex(RuntimeError, "invalid npm release pin"):
                binary._fetch_expected_sha256(mac, "v5.7.14")

        with (
            tempfile.TemporaryDirectory() as td,
            mock.patch.object(binary, "find_binary", return_value=None),
            mock.patch.object(binary, "platform_asset_name", return_value=mac),
            mock.patch.object(binary, "_http_get_bytes", side_effect=[
                metadata(base), urllib.error.HTTPError("https://registry.npmjs.org/", 404, "", {}, io.BytesIO()),
            ]) as get,
        ):
            with self.assertRaisesRegex(RuntimeError, "macOS build .* not published yet"):
                binary.ensure_binary(Path(td), target_version="5.7.14")
            self.assertEqual(get.call_count, 2)

    def test_ensure_binary_pins_to_plugin_tag_and_falls_back_on_404(self) -> None:
        asset = binary.platform_asset_name()
        assert asset is not None
        tar_bytes, sha_text = _make_fake_release_tarball("5.7.13", asset)
        seen_urls: list[str] = []

        def fake_get(url: str, timeout: float = 60.0) -> bytes:
            seen_urls.append(url)
            if url.endswith("/donsetch/5.7.14"):
                raise urllib.error.HTTPError(url, 404, "Not Found", {}, io.BytesIO(b""))
            if url.endswith("/releases.atom"):
                return (
                    '<feed xmlns="http://www.w3.org/2005/Atom">'
                    '<entry><title>v5.7.13</title></entry></feed>'
                ).encode("utf-8")
            if url.endswith("registry.npmjs.org/donsetch/5.7.13"):
                return sha_text.encode("utf-8")
            if url.endswith(f"/v5.7.13/{asset}"):
                return tar_bytes
            raise AssertionError(f"Unexpected URL: {url}")

        with tempfile.TemporaryDirectory() as td:
            data_dir = Path(td)
            with (
                mock.patch.object(binary, "find_binary", return_value=None),
                mock.patch.object(binary, "_http_get_bytes", side_effect=fake_get),
            ):
                installed = binary.ensure_binary(
                    data_dir,
                    auto_install=True,
                    target_version="5.7.14",
                    sync_with_plugin=True,
                )
            self.assertEqual(installed, binary.managed_binary_path(data_dir))
            self.assertEqual(binary.read_version(installed), "5.7.13")
            self.assertTrue(any(u.endswith("/donsetch/5.7.14") for u in seen_urls))
            self.assertTrue(any(u.endswith("registry.npmjs.org/donsetch/5.7.13") for u in seen_urls))

    def test_bounded_sync_upgrades_managed_binary_and_never_downgrades(self) -> None:
        asset = binary.platform_asset_name()
        assert asset is not None
        tar_14, sha_14 = _make_fake_release_tarball("5.7.14", asset)
        stopped = []

        with tempfile.TemporaryDirectory() as td:
            data_dir = Path(td)
            bin_dir = binary.managed_bin_dir(data_dir)
            bin_dir.mkdir(parents=True)
            managed = binary.managed_binary_path(data_dir)
            managed.write_text("#!/bin/sh\necho 'DonSeTch 5.7.12'\n", encoding="utf-8")
            managed.chmod(0o755)

            def fake_get(url: str, timeout: float = 60.0) -> bytes:
                if url.endswith("registry.npmjs.org/donsetch/5.7.14"):
                    return sha_14.encode("utf-8")
                if url.endswith(f"/v5.7.14/{asset}"):
                    return tar_14
                raise AssertionError(f"Unexpected URL: {url}")

            with (
                mock.patch.dict(os.environ, {"DONSETCH_BINARY": ""}, clear=False),
                mock.patch.object(binary, "_http_get_bytes", side_effect=fake_get),
            ):
                res = binary.sync_binary_to_plugin(
                    data_dir,
                    "5.7.14",
                    before_replace=lambda: stopped.append(True),
                )
            self.assertTrue(res["ok"])
            self.assertTrue(res["updated"])
            self.assertEqual(res["status"], "synced")
            self.assertEqual(res["before"], "5.7.12")
            self.assertEqual(res["after"], "5.7.14")
            self.assertEqual(len(stopped), 1)
            self.assertEqual(binary.read_version(managed), "5.7.14")

            # Same version: zero network calls.
            with (
                mock.patch.dict(os.environ, {"DONSETCH_BINARY": ""}, clear=False),
                mock.patch.object(binary, "_http_get_bytes", side_effect=AssertionError("must not fetch")),
            ):
                res_same = binary.sync_binary_to_plugin(data_dir, "5.7.14")
                self.assertEqual(res_same["status"], "up_to_date")
                self.assertFalse(res_same["updated"])

                # Older plugin version: never downgrades a newer binary.
                res_ahead = binary.sync_binary_to_plugin(data_dir, "5.7.13")
                self.assertEqual(res_ahead["status"], "ahead")
                self.assertFalse(res_ahead["updated"])

    def test_bounded_sync_keeps_existing_binary_on_404_and_never_touches_external(self) -> None:
        asset = binary.platform_asset_name()
        assert asset is not None

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            data_dir = root / "data"
            bin_dir = binary.managed_bin_dir(data_dir)
            bin_dir.mkdir(parents=True)
            managed = binary.managed_binary_path(data_dir)
            managed.write_text("#!/bin/sh\necho 'DonSeTch 5.7.13'\n", encoding="utf-8")
            managed.chmod(0o755)

            def fake_404(url: str, timeout: float = 60.0) -> bytes:
                raise urllib.error.HTTPError(url, 404, "Not Found", {}, io.BytesIO(b""))

            stopped_on_404: list[bool] = []
            with (
                mock.patch.dict(os.environ, {"DONSETCH_BINARY": ""}, clear=False),
                mock.patch.object(binary, "_http_get_bytes", side_effect=fake_404),
            ):
                res = binary.sync_binary_to_plugin(
                    data_dir,
                    "5.7.99",
                    before_replace=lambda: stopped_on_404.append(True),
                )
            self.assertTrue(res["ok"])
            self.assertFalse(res["updated"])
            self.assertEqual(res["status"], "tag_not_published")
            self.assertEqual(stopped_on_404, [])
            self.assertEqual(binary.read_version(managed), "5.7.13")

            # External binary override is never modified.
            ext = root / "external-donsetch"
            ext.write_text("#!/bin/sh\necho 'DonSeTch 5.7.10'\n", encoding="utf-8")
            ext.chmod(0o755)
            with mock.patch.object(binary, "_http_get_bytes", side_effect=AssertionError("must not fetch")):
                res_ext = binary.sync_binary_to_plugin(
                    data_dir, "5.7.14", configured_path=str(ext)
                )
            self.assertEqual(res_ext["status"], "external")
            self.assertFalse(res_ext["updated"])

    def test_default_policy_is_bounded_and_idle_task_skips_auto_update(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            data_dir = Path(td)
            state = _MemState(data_dir)
            cfg = {"sync_with_plugin": True, "auto_update": False}
            registered_idle: dict = {}

            class _FakeCtx:
                plugin_id = "donsetch"
                manifest = type("M", (), {"version": "5.7.14"})()

                def __init__(self) -> None:
                    self.state = state

                def get_config(self, key: str, default=None):
                    return cfg.get(key, default)

                def set_config(self, key: str, value) -> None:
                    cfg[key] = value

                def register_tool(self, **_kw) -> None:
                    pass

                def register_command(self, *_a, **_kw) -> None:
                    pass

                def register_cli_command(self, *_a, **_kw) -> None:
                    pass

                def register_idle_task(self, name: str, fn, **_kw) -> None:
                    registered_idle[name] = fn

                def on_unload(self, _fn) -> None:
                    pass

            with (
                mock.patch.object(plugin, "_ensure_starter_skill_once"),
                mock.patch.object(plugin, "_ensure_builtin_web_policy_once"),
                mock.patch.object(binary, "find_binary", return_value=None),
            ):
                plugin.register(_FakeCtx())

            self.assertIn("binary-update", registered_idle)
            with mock.patch.object(binary, "update_binary", side_effect=AssertionError("must not auto-update")):
                out = registered_idle["binary-update"](None)
            self.assertIn("skipped", out)

            # Command toggling bounded / on / off via _dispatch_command.
            c = client_mod.DonSeTchClient(
                data_dir,
                get_config=lambda k, d=None: cfg.get(k, d),
                plugin_version="5.7.14",
                state=state,
            )
            status_out = plugin._dispatch_command("status", c, state, lambda k, d=None: cfg.get(k, d))
            self.assertIn("bounded to plugin v5.7.14", status_out)
            self.assertIn("auto_update: off", status_out)

            plugin._dispatch_command(
                "auto-update on",
                c,
                state,
                lambda k, d=None: cfg.get(k, d),
                lambda k, v: cfg.__setitem__(k, v),
            )
            self.assertTrue(cfg["auto_update"])

            plugin._dispatch_command(
                "auto-update off",
                c,
                state,
                lambda k, d=None: cfg.get(k, d),
                lambda k, v: cfg.__setitem__(k, v),
            )
            self.assertFalse(cfg["auto_update"])
            self.assertFalse(cfg["sync_with_plugin"])

            plugin._dispatch_command(
                "auto-update bounded",
                c,
                state,
                lambda k, d=None: cfg.get(k, d),
                lambda k, v: cfg.__setitem__(k, v),
            )
            self.assertFalse(cfg["auto_update"])
            self.assertTrue(cfg["sync_with_plugin"])

    def test_needs_plugin_sync_uses_fingerprint_cache_on_steady_state(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            data_dir = Path(td)
            state = _MemState(data_dir)
            bin_dir = binary.managed_bin_dir(data_dir)
            bin_dir.mkdir(parents=True)
            managed = binary.managed_binary_path(data_dir)
            managed.write_text("#!/bin/sh\necho 'DonSeTch 5.7.14'\n", encoding="utf-8")
            managed.chmod(0o755)

            c = client_mod.DonSeTchClient(
                data_dir,
                get_config=lambda _k, d=None: d,
                plugin_version="5.7.14",
                state=state,
            )
            with mock.patch.dict(os.environ, {"DONSETCH_BINARY": ""}, clear=False):
                # First call reads version once and caches (plugin_version, fingerprint).
                self.assertFalse(c.needs_plugin_sync())
                # Second call must not even spawn `donsetch --version`.
                with mock.patch.object(binary, "read_version", side_effect=AssertionError("should use state cache")):
                    self.assertFalse(c.needs_plugin_sync())

    def test_windows_displaced_swap_and_sweep(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            d = Path(td)
            src = d / "src.bin"
            dest = d / "donsetch.exe"
            src.write_bytes(b"new-v2")
            dest.write_bytes(b"old-v1")

            real_replace = os.replace
            calls = {"n": 0}

            def flaky_replace(a, b):
                calls["n"] += 1
                if calls["n"] == 1:
                    raise PermissionError("WinError 5: Access is denied")
                return real_replace(a, b)

            with (
                mock.patch.object(binary, "is_windows", return_value=True),
                mock.patch.object(os, "replace", side_effect=flaky_replace),
            ):
                binary._replace_file_safe(src, dest)

            self.assertEqual(dest.read_bytes(), b"new-v2")
            displaced = list(d.glob("donsetch.exe.old-*"))
            self.assertEqual(len(displaced), 1)
            self.assertEqual(displaced[0].read_bytes(), b"old-v1")

            binary._sweep_displaced(d)
            self.assertEqual(list(d.glob("donsetch.exe.old-*")), [])

    def test_unsafe_redirect_and_archive_member_refused(self) -> None:
        with self.assertRaisesRegex(ValueError, "non-HTTPS"):
            binary._HttpsRedirect().redirect_request(None, None, 302, "", {}, "http://mirror.invalid/")
        with tempfile.TemporaryDirectory() as td:
            path = Path(td) / "bundle.tar.gz"
            with tarfile.open(path, "w:gz") as tf:
                tf.addfile(tarfile.TarInfo("../file"))
            with self.assertRaisesRegex(RuntimeError, "Unexpected release"):
                binary._safe_extract_tar(path, Path(td))

    def test_web_provider_handles_text_only_meta_errors_and_strips_meta_header(self) -> None:
        class _FakeClient:
            def __init__(self, responses):
                self._responses = list(responses)

            def call_tool_raw(self, _tool, _args):
                return self._responses.pop(0)

        # Classified fetch wall under mcp.text_only = true (no structuredContent, isError=False).
        client = _FakeClient([
            {
                "isError": False,
                "content": [
                    {
                        "type": "text",
                        "text": '[meta] {"ok":false,"verdict":"Challenge(Cloudflare)","error":"blocked"}\n\nblocked at https://wall.test',
                    }
                ],
            },
            {
                "isError": False,
                "content": [
                    {
                        "type": "text",
                        "text": '[meta] {"ok":true,"title":"Real Page","url":"https://ok.test/"}\n\n# Real Page\n\nBody text.',
                    }
                ],
            },
            {
                "isError": False,
                "content": [
                    {
                        "type": "text",
                        "text": '[meta] {"ok":false,"error":"all engines failed"}\n\nall engines failed',
                    }
                ],
            },
        ])
        provider = plugin.DonSeTchWebProvider(client)  # type: ignore[arg-type]
        extracted = provider.extract(["https://wall.test", "https://ok.test/"])
        self.assertIn("error", extracted[0])
        self.assertEqual(extracted[0]["content"], "")
        self.assertNotIn("error", extracted[1])
        self.assertEqual(extracted[1]["title"], "Real Page")
        self.assertTrue(extracted[1]["content"].startswith("# Real Page"))
        self.assertNotIn("[meta]", extracted[1]["content"])

        search_res = provider.search("test query")
        self.assertFalse(search_res["success"])
        self.assertIn("all engines failed", search_res["error"])

    def test_fallback_schemas_match_mcp_spec_parameters(self) -> None:
        fetch_props = client_mod.FALLBACK_SCHEMAS["donsetch_fetch"]["parameters"]["properties"]
        self.assertIn("url", fetch_props)
        self.assertNotIn("urls", fetch_props)
        crawl_props = client_mod.FALLBACK_SCHEMAS["donsetch_crawl"]["parameters"]["properties"]
        self.assertIn("job", crawl_props)
        self.assertIn("resume", crawl_props)
        self.assertNotIn("job_id", crawl_props)
        shot_props = client_mod.FALLBACK_SCHEMAS["donsetch_screenshot"]["parameters"]["properties"]
        self.assertNotIn("width", shot_props)
        self.assertNotIn("height", shot_props)
        self.assertGreater(
            client_mod.call_timeout_for("web_search", {"deadline_ms": 45000}, 120.0),
            45.0,
        )


if __name__ == "__main__":
    unittest.main()
