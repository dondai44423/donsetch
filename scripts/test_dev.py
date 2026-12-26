"""Guard the fast path against silently selecting the wrong test binary."""

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from build_runner import build_runner

import changes
import retry_ci
import release_assets as release
import runs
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
    def test_mac_availability_cannot_block_a_merge_or_the_first_publication(self):
        ci = (Path(__file__).resolve().parents[1] / ".github/workflows/ci.yml").read_text()
        def job(name):
            return ci.split(f"\n  {name}:\n", 1)[1].split("\n  # ──", 1)[0]
        for name in ("gate", "publish"):
            needs = next(line.strip() for line in job(name).splitlines() if "needs:" in line)
            self.assertEqual(needs, "needs: [plan, lint, npm, test, build]")
        self.assertNotIn("macos-", job("build").split("\n  mac:\n")[0])
        self.assertIn("needs: [plan, publish, mac]", job("publish-mac"))
        # Exercise the actual shell that emits the matrix, including the
        # release case where all other platform checks are enabled.
        matrix = ci.split("          tests='[", 1)[1].split("          {\n", 1)[0]
        for event in ("pull_request", "push", "schedule", "workflow_dispatch"):
            script = "tests='[" + matrix + '\n echo "$tests"'
            tests = json.loads(subprocess.check_output(["bash", "-eu", "-c", script],
                               env={**os.environ, "platforms": "true", "EVENT": event}))
            names = {t["name"] for t in tests}
            self.assertTrue({"linux-x86_64", "windows-x86_64"} <= names)
            self.assertEqual("macos-arm64" in names, event in ("schedule", "workflow_dispatch"))

    def test_unrelated_readmes_do_not_turn_a_docs_push_into_a_full_build(self):
        readmes = {"crates/fetch/README.md", "docs/architecture.md", "npm/README.md"}
        for dirty, expected in [(readmes, {"README.md"}), (readmes | {"src/main.rs"}, None)]:
            with self.subTest(dirty=dirty), mock.patch.object(changes, "git", return_value=b"abc\n"), \
                 mock.patch.object(changes, "known", return_value=True), \
                 mock.patch.object(changes, "changed", side_effect=[dirty, {"README.md"}]), \
                 mock.patch("sys.stdin", ["refs/heads/master abc refs/heads/master def\n"]):
                self.assertEqual(changes.push_paths(), expected)
        self.assertFalse(classify(readmes))
        self.assertIn("platform", classify({"crates/fetch/src/README.md"}))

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


class TestRunnerRecovery(unittest.TestCase):
    def setUp(self):
        self.run = {"id": 42, "head_sha": "abc", "head_branch": "master", "run_attempt": 2,
                    "path": ".github/workflows/ci.yml", "event": "push",
                    "status": "completed", "conclusion": "failure"}
        self.mac = {"id": 10, "name": "build (darwin-arm64)", "runner_id": 0,
                    "conclusion": "cancelled", "steps": []}
        self.gate = {"name": "gate", "conclusion": "failure", "steps": [
            {"name": "Require every planned job to succeed", "conclusion": "failure"}]}
        self.jobs = [self.mac, self.gate, {"name": "lint", "conclusion": "success"}]
        self.notes = [{"annotation_level": "failure", "message":
                       "The job was not acquired by Runner of type hosted even after multiple attempts"}]

    def test_one_request_for_the_same_run_and_only_failed_jobs(self):
        data = {"actions/runs/42": self.run,
                "actions/runs/42/attempts/2/jobs?per_page=100": {"total_count": 3, "jobs": self.jobs},
                "check-runs/10/annotations": self.notes,
                "branches/master": {"commit": {"sha": "abc"}}}
        with mock.patch.dict(os.environ, GITHUB_REPOSITORY="owner/project"), \
             mock.patch.object(retry_ci, "get", side_effect=data.__getitem__), \
             mock.patch.object(subprocess, "run") as post:
            retry_ci.retry(self.run)
            post.assert_called_once_with(["gh", "api", "--method", "POST",
                                          "repos/owner/project/actions/runs/42/rerun-failed-jobs"],
                                         check=True)
            post.reset_mock()
            retry_ci.retry({**self.run, "run_attempt": 1})
            data["branches/master"]["commit"]["sha"] = "newer"
            retry_ci.retry(self.run)
            post.assert_not_called()

    def test_unassigned_mac_can_finish_after_the_release_and_a_newer_push(self):
        run = {**self.run, "conclusion": "cancelled"}
        jobs = [self.mac, {"name": "publish", "conclusion": "success"},
                {"name": "gate", "conclusion": "success"}]
        data = {"actions/runs/42": run,
                "actions/runs/42/attempts/2/jobs?per_page=100": {"total_count": 3, "jobs": jobs},
                "check-runs/10/annotations": self.notes}
        with mock.patch.dict(os.environ, GITHUB_REPOSITORY="owner/project"), \
             mock.patch.object(retry_ci, "get", side_effect=data.__getitem__), \
             mock.patch.object(subprocess, "run") as post:
            retry_ci.retry(run)
            post.assert_called_once()

    def test_never_retry_a_real_failure_or_an_ordinary_cancellation(self):
        with mock.patch.object(retry_ci, "get", return_value=self.notes) as get:
            for jobs in ([self.gate], [{**self.mac, "runner_id": 7}],
                         [{**self.mac, "steps": [{"name": "Set up job"}]}],
                         [*self.jobs, {"name": "test", "conclusion": "failure"}],
                         [self.mac, {**self.gate, "steps": [{"name": "Checkout", "conclusion": "failure"}]}]):
                with self.subTest(jobs=jobs):
                    self.assertFalse(retry_ci.unassigned_jobs(jobs))
            get.return_value = [{"annotation_level": "failure", "message": "Cancelled by user"}]
            self.assertFalse(retry_ci.unassigned_jobs(self.jobs))

    def test_stop_after_the_last_attempt_and_ignore_superseded_pull_requests(self):
        run = {**self.run, "event": "pull_request", "head_branch": "fix/one",
               "head_repository": {"owner": {"login": "dev"}}, "run_attempt": retry_ci.MAX_ATTEMPTS}
        data = {"actions/runs/42": run,
                f"actions/runs/42/attempts/{retry_ci.MAX_ATTEMPTS}/jobs?per_page=100":
                    {"total_count": 3, "jobs": self.jobs},
                "check-runs/10/annotations": self.notes,
                "pulls?state=open&base=master&head=dev%3Afix%2Fone": [{"head": {"sha": "abc"}}]}
        with mock.patch.object(retry_ci, "get", side_effect=data.__getitem__), \
             mock.patch.object(subprocess, "run") as post:
            with self.assertRaisesRegex(SystemExit, "exhausted"):
                retry_ci.retry(run)
            self.assertFalse(retry_ci.current_head({**run, "head_sha": "old"}))
            post.assert_not_called()


class TestReleaseAssets(unittest.TestCase):
    def test_missing_macs_do_not_hold_back_a_complete_linux_and_windows_release(self):
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp)
            for name in set(" ".join(release.PLATFORMS.values()).split()):
                (dest / name).write_text(name)
            for platform in ["linux-x64", "linux-arm64"]:
                release.pack(platform, dest, dest)
            with self.assertRaisesRegex(SystemExit, "win32-x64"):
                release.select_assets(dest)
            for platform, missing in [("win32-x64", release.MACS), ("darwin-x64", {"darwin-arm64"}),
                                      ("darwin-arm64", set())]:
                release.pack(platform, dest, dest)
                ready = release.select_assets(dest)
                self.assertEqual(set(ready), set(release.PLATFORMS) - missing)
                assets = {release.archive_name(p): {} for p in ready}
                pins = {"assets": assets, "deferred": [release.archive_name(p) for p in missing]}
                self.assertEqual(set(release.deferred_platforms(pins)), missing)
            (dest / release.archive_name("darwin-arm64")).write_bytes(b"damaged")
            with self.assertRaisesRegex(SystemExit, "bad checksum"):
                release.select_assets(dest)
            del assets[release.archive_name("linux-arm64")]
            with self.assertRaisesRegex(SystemExit, "unexpected release platform"):
                release.deferred_platforms({"assets": assets, "deferred": [release.archive_name("linux-arm64")]})

    def test_resume_never_replaces_a_published_mac_archive(self):
        archive = release.archive_name("darwin-arm64")
        existing = {"assets": [{"name": archive, "digest": "sha256:" + "0" * 64}]}
        with mock.patch.object(release, "run", return_value=json.dumps(existing)), \
             mock.patch.object(Path, "read_text", return_value=json.dumps({"assets": {archive: {}}})), \
             mock.patch.object(release, "sha", return_value="1" * 64), \
             mock.patch.object(subprocess, "run") as upload:
            with self.assertRaisesRegex(SystemExit, "conflict"):
                release.upload_mac("v1.0.0")
            upload.assert_not_called()


class TestReleaseStatus(unittest.TestCase):
    def test_published_release_keeps_its_own_delayed_mac_run_after_master_moves(self):
        ci = {"workflowName": "CI", "event": "push", "databaseId": 1, "url": "ci-url",
              "status": "queued", "conclusion": "", "attempt": 1}
        npm = {**ci, "workflowName": "npm publish", "event": "workflow_dispatch", "conclusion": "success"}
        original = [ci, {**npm, "displayTitle": "npm publish v1.0.0", "url": "primary"}]
        later = [{**npm, "displayTitle": "macOS checksums v1.0.1", "url": "unrelated"},
                 {**npm, "displayTitle": "macOS checksums v1.0.0", "url": "late-mac"}]
        jobs = {"jobs": [{"name": "publish", "conclusion": "success"},
                         {"name": "build (darwin-x64)", "conclusion": "", "status": "queued"}]}

        def response(*args):
            if args[1] == "api":
                return json.dumps(jobs)
            return json.dumps(later if "--workflow" in args else original)

        with mock.patch.object(runs, "output", side_effect=response):
            report = "\n".join(runs.report("abc", "v1.0.0"))
        for expected in ("release published", "darwin-x64", "primary", "late-mac"):
            self.assertIn(expected, report)
        self.assertNotIn("unrelated", report)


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
