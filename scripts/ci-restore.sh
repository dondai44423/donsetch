#!/usr/bin/env bash
# Only a clean checkout with matching Git trees can reuse path dependencies.
set -euo pipefail
vendor=$(git rev-parse HEAD:crates/fetch/vendor)
compiler=$(rustc -vV | sed -n 's/^commit-hash: \(.*\)/\1/p')
prefix="v1-$LANE-$vendor-${compiler:0:8}-"
[[ -n "$compiler" && "$RESTORED_KEY" == "$prefix"* && "$EXPECTED_KEY" == "$prefix"* ]] || {
    echo 'cache does not match the lane, compiler or native sources' >&2
    exit 1
}
paths=(crates/fetch/vendor)
if [[ "$LANE" == build-* || "$LANE" == test-windows-* || "$LANE" == test-macos-* ]]; then
    if [[ "$RESTORED_KEY" == "$EXPECTED_KEY" && "$RESTORED_KEY" == *-"$(git rev-parse HEAD:crates/fetch)" ]]; then
        paths=(crates/fetch)
    else
        # A dependency or fetch change keeps only the common dependencies.
        profile=fast
        if [[ "$LANE" == build-* ]]; then profile=dist-thin; fi
        cargo clean -p donsetch-fetch --profile "$profile"
    fi
fi
git diff --exit-code HEAD -- "${paths[@]}"
git ls-files -z -- "${paths[@]}" | xargs -0 touch -t 200001010000
