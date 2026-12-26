"""Take one snapshot for this commit, even on busy days with unrelated PRs."""

import json
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

from release_assets import validate_tag
from retry_ci import MAX_ATTEMPTS


def output(*command):
    return subprocess.check_output(command, text=True).strip()


def report(commit, tag=""):
    fields = "workflowName,displayTitle,event,databaseId,conclusion,status,url,attempt"

    def find(flag, value):
        return json.loads(output("gh", "run", "list", flag, value, "--limit", "100", "--json", fields))

    with ThreadPoolExecutor(max_workers=2) as pool:
        main = pool.submit(find, "--commit", commit)
        if tag:
            npm = pool.submit(find, "--workflow", "npm-publish.yml")
        result = main.result()
    if tag:
        # A delayed Mac publish can dispatch from a newer master commit.
        titles = {f"npm publish {tag}", f"macOS checksums {tag}"}
        result = [r for r in npm.result() if r["displayTitle"] in titles] + [
            r for r in result if r["workflowName"] != "npm publish"
            or r["displayTitle"] in titles or r["displayTitle"] == "npm publish"
        ]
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

    def jobs_for(run_id):
        path = f"repos/{{owner}}/{{repo}}/actions/runs/{run_id}/jobs?per_page=100"
        return json.loads(output("gh", "api", path))["jobs"]

    with ThreadPoolExecutor(max_workers=len(wanted)) as pool:
        details = {name: pool.submit(jobs_for, run["databaseId"]) for name, run in latest.items()
                   if run["conclusion"] not in ("success", "skipped")}
    lines = []
    for name in wanted:
        if name not in latest:
            continue
        run = latest[name]
        state = run["conclusion"] or run["status"]
        attempt = run["attempt"]
        suffix = f" (attempt {attempt})" if attempt > 1 else ""
        summary = f"{name}  {state}{suffix}  {run['url']}"
        if name in details:
            job_id = str(run["databaseId"])
            jobs = details[name].result()
            if name == "CI" and any(j["name"] == "publish" and j["conclusion"] == "success" for j in jobs):
                summary = f"GitHub release published  (CI {state}{suffix})  {run['url']}"
            lines.append(summary)
            for job in jobs:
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
        else:
            lines.append(summary)
    return lines


def main(tag=""):
    if tag:
        validate_tag(tag)
    commit = output("git", "rev-parse", f"refs/tags/{tag}^{{commit}}" if tag else "HEAD")
    print(f"Commit {commit[:10]}", flush=True)
    if not tag and output("git", "status", "--porcelain"):
        print("Uncommitted changes are outside this run.")
    with ThreadPoolExecutor(max_workers=3) as pool:
        runs = pool.submit(report, commit, tag)
        release = pool.submit(output, "gh", "release", "view", "--json", "tagName", "--jq", ".tagName")
        npm = pool.submit(output, "curl", "-fsS", "--max-time", "10",
                          "https://registry.npmjs.org/donsetch/latest")
        for line in runs.result():
            print(line)
        print(f"Latest published   GitHub {release.result()}   npm {json.loads(npm.result())['version']}")


if __name__ == "__main__":
    main(*sys.argv[1:])
