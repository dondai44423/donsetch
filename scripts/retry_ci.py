"""Resume a failed CI run only when GitHub never assigned a hosted runner."""

import json
import os
import subprocess
from pathlib import Path
from urllib.parse import quote

MAX_ATTEMPTS = 5
NO_RUNNER = "The job was not acquired by Runner of type hosted"
GATE_STEP = "Require every planned job to succeed"


def get(path):
    repo = os.environ["GITHUB_REPOSITORY"]
    return json.loads(subprocess.check_output(["gh", "api", f"repos/{repo}/{path}"]))


def current_head(run):
    branch = run["head_branch"]
    if run["event"] == "pull_request":
        source = run.get("head_repository")
        if not source:
            return False
        head = quote(f"{source['owner']['login']}:{branch}", safe="")
        return any(pr["head"]["sha"] == run["head_sha"]
                   for pr in get(f"pulls?state=open&base=master&head={head}"))
    if run["event"] in ("push", "schedule", "workflow_dispatch") and branch:
        return get(f"branches/{quote(branch, safe='')}")["commit"]["sha"] == run["head_sha"]
    return False


def unassigned_jobs(jobs):
    """The aggregate gate also fails when a required matrix job never starts."""
    missing = []
    for job in jobs:
        outcome = job["conclusion"]
        if outcome in ("success", "skipped"):
            continue
        if job["name"] == "gate" and outcome == "failure":
            failed = [s["name"] for s in job["steps"] if s["conclusion"] == "failure"]
            if failed == [GATE_STEP]:
                continue
        if outcome != "cancelled" or job["steps"] or job["runner_id"] != 0:
            return []
        notes = get(f"check-runs/{job['id']}/annotations")
        if not any(n["annotation_level"] == "failure" and n["message"].startswith(NO_RUNNER)
                   for n in notes):
            return []
        missing.append(job["id"])
    return missing


def retry(event):
    run_id = event["id"]
    path = f"actions/runs/{run_id}"
    run = get(path)
    if (run["path"] != ".github/workflows/ci.yml" or run["status"] != "completed"
            or run["conclusion"] not in ("failure", "cancelled") or run["head_sha"] != event["head_sha"]
            or run["run_attempt"] != event["run_attempt"]):
        print("Run was replaced or is no longer a failed CI attempt.")
        return
    attempt = run["run_attempt"]
    result = get(f"{path}/attempts/{attempt}/jobs?per_page=100")
    if len(result["jobs"]) != result["total_count"]:
        raise SystemExit("Incomplete job list. Refusing to retry.")
    missing = unassigned_jobs(result["jobs"])
    # A release still owes its Mac archives after master moves on. Retry
    # only its unassigned jobs, never the successful publisher.
    published = run["event"] == "push" and run["head_branch"] == "master" and any(
        job["name"] == "publish" and job["conclusion"] == "success" for job in result["jobs"]
    )
    if not missing or not (published or current_head(run)):
        print("No isolated runner allocation failure on a current revision.")
        return
    if attempt >= MAX_ATTEMPTS:
        raise SystemExit(f"CI run {run_id} exhausted {MAX_ATTEMPTS} attempts. Check runner capacity.")
    print(f"Runner unavailable for jobs {missing}. Requesting attempt {attempt + 1} of {MAX_ATTEMPTS}.")
    subprocess.run(["gh", "api", "--method", "POST",
                    f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}/rerun-failed-jobs"], check=True)


if __name__ == "__main__":
    retry(json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_bytes())["workflow_run"])
