"""Run the real PDF child on the release host before packaging (#532)."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def check_pdf(directory):
    binary = directory.resolve() / ("donsetch.exe" if os.name == "nt" else "donsetch")
    fixture = Path(__file__).resolve().parents[1] / "tests/fixtures/worker.pdf"
    with tempfile.TemporaryDirectory() as cache:
        env = dict(os.environ, DONSETCH_CACHE_DIR=cache, DONSETCH_NO_CONFIG_FILE="1",
                   DONSETCH_NO_UPDATE_CHECK="1", DONSETCH_FETCH__OCR="false")
        env.pop("DONSETCH_CONFIG", None)
        result = subprocess.run([binary, "__pdf-worker"], input=fixture.read_bytes(),
                                stdout=subprocess.PIPE, env=env, timeout=20, check=True)
    doc = json.loads(result.stdout).get("Ok", {})
    if doc.get("page_count") != 1 or not any(
        "The PDF worker read this sentence." in block.get("Para", {}).get("md", "")
        for block in doc.get("blocks", [])
    ):
        raise SystemExit("PDF worker did not extract the fixture text")
    print("PDF worker extracted the expected sentence from one page")


if __name__ == "__main__":
    check_pdf(Path(sys.argv[1]))
