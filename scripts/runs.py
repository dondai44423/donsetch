"""Take one snapshot for this commit, even on busy days with unrelated PRs."""

import json
import subprocess
from concurrent.futures import ThreadPoolExecutor

from retry_ci import MAX_ATTEMPTS


def output(*command):
    return subprocess.check_output(command, text=True).strip()


def report(commit):
    result = json.loads(output(
        "gh", "run", "list", "--commit", commit, "--limit", "100",
        "--json", "workflowName,displayTitle,event,databaseId,conclusion,status,url,attempt",
    ))
    wanted = {"CI": "push", "npm publish": "workflow_dispatch", "macOS checksums": "workflow_dispatch",
              "Docker publish (GHCR)": "workflow_dispatch"}
    latest = {}
    for run in result:
        name = run["workflowName"]
        if name == "npm publish" and run["displayTitle"].startswith("macOS checksums"):
            name = "macOS checksums"
        if run["event"] == wanted.get(name):
            latest.setdefault(name, run)
    if not latest:
        return ["No push run for this commit yet."]
    lines = []
    for name in wanted:
        if name not in latest:
            continue
        run = latest[name]
        state = run["conclusion"] or run["status"]
        attempt = run["attempt"]
        suffix = f" (attempt {attempt})" if attempt > 1 else ""
        lines.append(f"{name}  {state}{suffix}  {run['url']}")
        if state not in ("success", "skipped"):
            job_id = str(run["databaseId"])
            jobs = json.loads(output("gh", "run", "view", job_id, "--json", "jobs"))["jobs"]
            for job in jobs:
                if job["name"] == "publish" and job["conclusion"] == "success":
                    lines.append("  GitHub release published. Remaining Mac jobs run independently.")
                if job["conclusion"] in ("success", "skipped"):
                    continue
                step = next((s["name"] for s in (job.get("steps") or [])
                             if s["conclusion"] == "failure" or s["status"] == "in_progress"), "")
                lines.append(f"  {job['name']}  {job['conclusion'] or job['status']}  {step}".rstrip())
            if state in ("failure", "cancelled"):
                if name == "CI" and attempt < MAX_ATTEMPTS and any(
                    job["conclusion"] == "cancelled" and not job.get("steps") for job in jobs
                ):
                    lines.append("  CI checks for runner timeouts and retries isolated capacity failures automatically.")
                else:
                    lines.append(f"  Retry transient failures with gh run rerun {job_id} --failed")
    return lines


def main():
    commit = output("git", "rev-parse", "HEAD")
    print(f"Commit {commit[:10]}", flush=True)
    if output("git", "status", "--porcelain"):
        print("Uncommitted changes are outside this run.")
    with ThreadPoolExecutor(max_workers=3) as pool:
        runs = pool.submit(report, commit)
        release = pool.submit(output, "gh", "release", "view", "--json", "tagName", "--jq", ".tagName")
        npm = pool.submit(output, "curl", "-fsS", "--max-time", "10",
                          "https://registry.npmjs.org/donsetch/latest")
        for line in runs.result():
            print(line)
        print(f"Latest published   GitHub {release.result()}   npm {json.loads(npm.result())['version']}")


if __name__ == "__main__":
    main()
