#!/usr/bin/env bash
# Retry only a failed dependency download. A compiler diagnostic should
# reach the contributor immediately. Never retry a failing test or gate.
set -euo pipefail
log=$(mktemp)
trap 'rm -f "$log"' EXIT

if "$@" 2>&1 | tee "$log"; then
    exit 0
else
    status=$?
fi
if ! grep -Eiq 'download failed|failed to download|failed to fetch|could not resolve host|connection (reset|timed out)|HTTP (429|5[0-9][0-9])|curl: \((6|7|18|22|28|35|52|56)\)' "$log"; then
    exit "$status"
fi
echo '::warning::dependency download failed, retrying once in 15 seconds'
sleep 15
"$@"
