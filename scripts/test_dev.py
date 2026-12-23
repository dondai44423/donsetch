"""Guard the fast path against silently selecting the wrong test binary."""

import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from build_runner import build_runner

import changes
import ship
from changes import classify
from dev import UNITS, select


class RunnerPolicy(unittest.TestCase):
    def test_lost_or_replaced_runner_cannot_enable_local_execution(self):
        with tempfile.TemporaryDirectory() as tmp, \
             mock.patch.object(Path, "home", return_value=Path(tmp)), \
             mock.patch.object(subprocess, "check_output", return_value="") as config:
            self.assertEqual(build_runner(), "")
            pin = Path(tmp) / ".config/build-runners/donsetch"
            pin.parent.mkdir(parents=True)
            pin.write_text("/missing/build-runner")
            for setting in ("", "/another/runner", "/missing/build-runner"):
                config.return_value = setting
                with self.subTest(setting=setting), self.assertRaisesRegex(SystemExit, "Remote build required"):
                    build_runner()


class TestRouting(unittest.TestCase):
    def test_fast_path_requires_a_whole_component_and_core_features(self):
        for unit in UNITS:
            with self.subTest(unit=unit):
                path = "src/" + unit.replace("::", "/") + ".rs"
                self.assertEqual(select(path, False), select(unit, False))
                self.assertIn("donsetch-units", select(unit + "::tests", False))
                self.assertIn("donsetch", select(unit + "_other", False))
                self.assertIn("donsetch", select(unit.split("::")[0], False))
                full = select(path, True)
                self.assertIn("donsetch", full)
                self.assertIn("ocr,http", full)

    def test_distinct_cargo_targets_and_test_names(self):
        for path, target, name in [
            ("src/main.rs", ["--bin", "donsetch"], None),
            ("src/mcp/server/mod.rs", ["donsetch", "--lib"], "mcp::server"),
            ("tests/it/fetch_views.rs", ["--test", "it"], "fetch_views"),
            ("crates/fetch/src/cache_tests.rs", ["donsetch-fetch", "--lib"], "cache_tests"),
        ]:
            with self.subTest(path=path):
                args = select(path, False)
                for flag in target:
                    self.assertIn(flag, args)
                if name:
                    self.assertIn(f"test({name})", args)
                else:
                    self.assertNotIn("-E", args)
                self.assertEqual(args[args.index("--no-tests") + 1], "fail")

    def test_feature_only_paths(self):
        for path in ("src/mcp/http.rs", "src/pdf/ocr.rs", "tests/it/mcp_http_stop.rs"):
            self.assertIn("ocr,http", select(path, False))

    def test_bad_scope_cannot_expand_to_all_tests(self):
        for scope in ("", "src/missing.rs", "a) | all() | test(b", "src/../src/lib.rs"):
            with self.subTest(scope=scope), self.assertRaises(ValueError):
                select(scope, False)
        with self.assertRaises(ValueError):
            select("crates/fetch/src/cache_tests.rs", True)


class TestWorkflow(unittest.TestCase):
    def test_pre_push_sends_one_selection_and_propagates_server_failure(self):
        with mock.patch.object(changes, "push_paths", return_value={"src/lib.rs", "npm/install.js"}), \
             mock.patch.object(changes, "build_runner", return_value="/build runner"), \
             mock.patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 37)) as run:
            with self.assertRaises(SystemExit) as error:
                changes.main(["push"])
            self.assertEqual(error.exception.code, 37)
            run.assert_called_once_with(["/build runner", "python3", "scripts/changes.py",
                                         "run", "all", "npm-test"])

    def test_precise_package_and_docs_scope(self):
        self.assertEqual(classify(["README.md", "docs/setup.md", "npm/README.md"]), set())
        self.assertEqual(classify(["npm/install.js", "docs/setup.md"]), {"npm-test"})
        self.assertEqual(classify(["tests/hermes_plugin_test.py"]), {"hermes-test"})
        self.assertEqual(classify(["hermes-plugin/client.py", "npm/bin/donsetch.js"]),
                         {"hermes-test", "npm-test"})

    def test_mixed_and_unknown_inputs_never_bypass_rust(self):
        for path in ("src/search/coverage.rs", "README.md.rs", "docs/fixtures.bin",
                     "docs/one.md\nsrc/a.rs", "new-file", "Justfile"):
            with self.subTest(path=path):
                self.assertIn("all", classify(["npm/install.js", path]))
        for path in ("crates/fetch/src/lib.rs", "src/pdf/ocr.rs", "src/fetch/browser/lane.rs", "Cargo.lock",
                     "rust-toolchain.toml", ".github/workflows/ci.yml"):
            with self.subTest(path=path):
                self.assertEqual(classify([path]), {"all", "platform"})


class TestGate(unittest.TestCase):
    def test_only_planned_skips_can_pass(self):
        flags = {"code": "true", "rust": "true", "build": "false"}
        jobs = {
            "plan": {"result": "success", "outputs": flags},
            "npm": {"result": "success"}, "lint": {"result": "success"},
            "test": {"result": "success"}, "build": {"result": "skipped"},
        }
        changes.check_gate(jobs)
        for result in ("abandoned", "cancelled", "failure", "skipped", "unknown", None):
            with self.subTest(result=result), self.assertRaises(SystemExit):
                changes.check_gate({**jobs, "test": {"result": result}})
        with self.assertRaises(SystemExit):
            changes.check_gate({k: v for k, v in jobs.items() if k != "lint"})
        flags["build"] = "true"
        with self.assertRaises(SystemExit):
            changes.check_gate(jobs)
        jobs["build"]["result"] = "success"
        changes.check_gate(jobs)
        for key in flags:
            flags[key] = "false"
        for job in ("npm", "lint", "test", "build"):
            jobs[job]["result"] = "skipped"
        changes.check_gate(jobs)


class TestShip(unittest.TestCase):
    def test_failed_resolution_and_dependency_drift_restore_inputs(self):
        with tempfile.TemporaryDirectory() as tmp:
            old = Path.cwd()
            os.chdir(tmp)
            try:
                for name, line in ship.MANIFESTS.items():
                    path = Path(name)
                    path.parent.mkdir(exist_ok=True)
                    path.write_text(line.format("1.0.0") + "\n")
                Path("Cargo.toml").write_text('[package]\nversion = "1.0.0"\n')
                lock = Path("Cargo.lock")
                lock.write_text('[[package]]\nname = "donsetch"\nversion = "1.0.0"\n')
                before = {Path(p): Path(p).read_bytes() for p in [*ship.MANIFESTS, lock]}

                def drift(*args, **kwargs):
                    lock.write_text(lock.read_text().replace("1.0.0", "1.0.1") + 'extra = true\n')

                for effect, error in [(subprocess.CalledProcessError(1, "cargo"),
                                       subprocess.CalledProcessError), (drift, SystemExit)]:
                    with mock.patch.object(subprocess, "run", side_effect=effect):
                        with self.assertRaises(error):
                            ship.bump("1.0.1")
                    self.assertEqual(before, {p: p.read_bytes() for p in before})
                # A remote job returns bytes. A failed or dirty response must
                # leave the original files intact and never create a commit.
                valid = before[lock].replace(b"1.0.0", b"1.0.1")
                with mock.patch.object(ship, "build_runner", return_value="/runner"), \
                     mock.patch.object(ship, "git") as git, \
                     mock.patch.object(subprocess, "check_output") as remote:
                    remote.return_value = valid + b"unexpected = true\n"
                    with self.assertRaises(SystemExit):
                        ship.bump("1.0.1")
                    self.assertEqual(before, {p: p.read_bytes() for p in before})
                    git.assert_not_called()
                    remote.return_value = valid
                    ship.bump("1.0.1")
                    self.assertEqual(lock.read_bytes(), valid)
                    self.assertEqual(remote.call_args.args[0][0], "/runner")
                    git.assert_called_with("commit", "-qm", "chore(release): 1.0.1")
            finally:
                os.chdir(old)
