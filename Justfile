# Edit loop and CI use fast. Shipping and nightly timing tests use dist-thin.
# Keep the routing instructions in CONTRIBUTING.md.
budget := worker + "sh scripts/budget.sh"
feat := "--features ocr,http"
scoped := "cargo nextest run --locked --cargo-profile fast --no-tests fail --status-level slow"

# Show the shortest path when called without arguments.
default:
    @echo {{quote(if executor == "" { "Builds run here." } else { "Builds and tests run through " + executor + ". Edit here. Use just on <command> for probes." })}}
    @echo 'just dev <module-or-file>  |  just dev-full <module-or-file> for OCR/HTTP'
    @echo 'just t <filter> across product targets  |  just ready before handoff  |  just --list'

# Resolve the runner once. A protected machine must never fall back to local builds.
executor := `python3 scripts/build_runner.py`
worker := if executor == "" { "" } else { quote(executor) + " " }

# Run a probe or a one-off command beside the build artifacts.
[positional-arguments]
on +command:
    @{{worker}}"$@"

# Run one test target. Accept a module, a test name or a repository-relative path.
dev scope:
    @{{worker}}python3 scripts/dev.py {{quote(scope)}}

# Same routing with the full product and OCR/HTTP features.
dev-full scope:
    @{{worker}}python3 scripts/dev.py {{quote(scope)}} --full

# Run only changes to the fast-loop tooling, without compiling Rust.
dev-test:
    {{worker}}python3 -m unittest discover -s scripts -p test_dev.py

# One handoff when not pushing. The push hook selects checks on its own.
ready:
    @python3 scripts/changes.py ready

# Once after a Linux x64 product build, share verified V8 across target trees.
seed-v8:
    @{{worker}}python3 scripts/seed-v8.py

# Reclaim generated artifacts only above the storage ceiling.
guard:
	@{{worker}}sh scripts/guard.sh

# Remove disposable compiler caches on the build host.
clean-bloat:
	@{{worker}}sh scripts/guard.sh --force

# Show build storage and old incremental files.
space:
    @{{worker}}just _space

_space:
    @df -h .
    @for d in target fuzz/target "$SCCACHE_DIR"; do if [ -d "$d" ]; then du -shx "$d"; fi; done
    @if [ -d target ]; then du -shx target/*/ | sort -rh | head -8; fi
    @sh scripts/guard.sh --report

# Check storage, test budgets, formatting, compilation and Clippy.
all:
    @{{worker}}just _all

_all: guard budget-static dev-test fmt-check check lint

# Check all targets using the lockfile.
lockgate: check-all

# Format the editing checkout.
fmt:
    cargo fmt --all

# Check formatting without changing sources.
fmt-check:
    {{worker}}cargo fmt --all -- --check

# Run Clippy on all targets with OCR and HTTP.
lint:
    {{budget}} cargo clippy --locked --profile fast --workspace --all-targets {{feat}} -- -Dwarnings

# Windows cross-check from Linux: type-checks every cfg(windows) path
# with the full feature set, the exact breakage a Linux-only change
# ships to Windows CI. No linkage, so no MSVC/mingw runtime is
# exercised; three env crumbs make the deps graph cross-buildable:
#   ASM_NASM        BoringSSL links crypto against Threads::Threads;
#                   CMake 3.28 leaks -pthread into the NASM command
#                   line, and nasm reads it as -p thread (pre-include
#                   file "thread"). The wrapper strips the flag.
#   BINDGEN_…       libclang parsing the mingw headers needs GCC's
#                   private include dir (mm_malloc.h lives there).
#   ORT_SKIP_DOWNLOAD  pyke ships no ONNX prebuilts for windows-gnu;
#                   ort-sys then defers its error to link time, which
#                   a check never reaches.
# Prereqs (Debian/Ubuntu): mingw-w64 nasm cmake libclang-dev
# pkg-config, plus `rustup target add x86_64-pc-windows-gnu`.
win-check:
    @{{worker}}just _win-check

_win-check: win-check-core win-check-full

_win-check-prereqs:
    @command -v x86_64-w64-mingw32-gcc >/dev/null || { echo "win-check: missing cross toolchain — sudo apt install mingw-w64 nasm cmake libclang-dev pkg-config && rustup target add x86_64-pc-windows-gnu"; exit 1; }
    @rustup target list --installed --toolchain "$(rustup show active-toolchain | head -1 | cut -d ' ' -f1)" | grep -q '^x86_64-pc-windows-gnu$' || { echo "win-check: missing rustup target — rustup target add x86_64-pc-windows-gnu"; exit 1; }

win-check-full:
    @{{worker}}just _win-check-full

_win-check-full: _win-check-prereqs
    V8_VER="$(python3 -c 'import tomllib; pkgs=tomllib.load(open("Cargo.lock","rb"))["package"]; print(next(p["version"] for p in pkgs if p["name"]=="v8"))')" && \
    printf '!<arch>\n' > /tmp/donsetch-empty-v8.a && \
    RUSTY_V8_SRC_BINDING_URL="https://github.com/denoland/rusty_v8/releases/download/v${V8_VER}/src_binding_release_x86_64-pc-windows-msvc.rs" \
    RUSTY_V8_ARCHIVE="/tmp/donsetch-empty-v8.a" \
    ASM_NASM="{{justfile_directory()}}/scripts/nasm-no-pthread.sh" \
    BINDGEN_EXTRA_CLANG_ARGS_x86_64_pc_windows_gnu="-I$(x86_64-w64-mingw32-gcc -print-file-name=include) -D__CLANG_MAX_ALIGN_T_DEFINED" \
    CMAKE_TOOLCHAIN_FILE="{{justfile_directory()}}/scripts/mingw-cross-toolchain.cmake" \
    ORT_SKIP_DOWNLOAD=1 \
    {{budget}} cargo clippy --target x86_64-pc-windows-gnu --all-targets {{feat}} -- -Dwarnings

# The no-features half of the matrix: a feature-gated `use` can satisfy a
# cfg(windows) path that the core build then lacks, so full-feature green
# does not imply core green.
win-check-core:
    @{{worker}}just _win-check-core

_win-check-core: _win-check-prereqs
    V8_VER="$(python3 -c 'import tomllib; pkgs=tomllib.load(open("Cargo.lock","rb"))["package"]; print(next(p["version"] for p in pkgs if p["name"]=="v8"))')" && \
    printf '!<arch>\n' > /tmp/donsetch-empty-v8.a && \
    RUSTY_V8_SRC_BINDING_URL="https://github.com/denoland/rusty_v8/releases/download/v${V8_VER}/src_binding_release_x86_64-pc-windows-msvc.rs" \
    RUSTY_V8_ARCHIVE="/tmp/donsetch-empty-v8.a" \
    ASM_NASM="{{justfile_directory()}}/scripts/nasm-no-pthread.sh" \
    BINDGEN_EXTRA_CLANG_ARGS_x86_64_pc_windows_gnu="-I$(x86_64-w64-mingw32-gcc -print-file-name=include) -D__CLANG_MAX_ALIGN_T_DEFINED" \
    CMAKE_TOOLCHAIN_FILE="{{justfile_directory()}}/scripts/mingw-cross-toolchain.cmake" \
    {{budget}} cargo clippy --target x86_64-pc-windows-gnu --no-default-features --all-targets -- -Dwarnings

# Heavy by nature: soak holds the process for minutes, corpus and
# landmark runs parse whole fixture trees, the live ones need the
# network. They are worth running, they are just not worth running on
# every edit; CI runs them in the heavy lane.
# The heavy set: real but expensive, so it never runs per edit. The PDF
# corpus tests and the timing-ceiling test are excluded by nextest's
# default-filter too; this expression is the explicit heavy lane.
heavy_expr := "test(soak) | test(corpus) | test(landmark) | test(pdf::tests::progit_book) | test(pdf::tests::smoke_scanned_detection) | test(pdf::tests::pdf_spec_loads) | test(search::tests::stealth_v3_preflight_batch_obeys_a_global_ceiling)"

# Run the default workspace suite with OCR and HTTP.
test:
    {{budget}} cargo nextest run --locked --cargo-profile fast {{feat}} --workspace --tests

# Run matching product tests without optional features.
t expression:
    {{budget}} {{scoped}} --tests -E {{quote("test(" + expression + ")")}}

# Run matching product tests with OCR and HTTP.
tf expression:
    {{budget}} {{scoped}} --tests {{feat}} -E {{quote("test(" + expression + ")")}}

# Run matching tests including the slow set.
th expression:
    {{budget}} {{scoped}} --tests {{feat}} --ignore-default-filter -E {{quote("test(" + expression + ")")}}

# Run and measure the full default suite against its budgets.
budget:
    #!/usr/bin/env bash
    set -euo pipefail
    {{budget}} env NEXTEST_EXPERIMENTAL_LIBTEST_JSON=1 cargo nextest run --locked --cargo-profile fast {{feat}} --workspace --tests --message-format libtest-json-plus > /var/tmp/donsetch-nextest.json
    python3 scripts/test_budget.py --json /var/tmp/donsetch-nextest.json

# Tighten the local budget file from a successful run.
ratchet: budget
    python3 scripts/test_budget.py --json /var/tmp/donsetch-nextest.json --ratchet

# Fixtures and the budget file only: seconds, no build. Runs in `just all`.
budget-static:
    {{worker}}python3 scripts/test_budget.py --static

# Run matching ignored native browser tests with disposable profiles.
t-native expression:
    {{budget}} {{scoped}} --tests {{feat}} --run-ignored only -E {{quote("test(" + expression + ")")}}

# Run matching tests with release optimizations.
tdist expression:
    {{budget}} cargo nextest run --locked --cargo-profile dist-thin --tests {{feat}} -E {{quote("test(" + expression + ")")}}

# Run the npm wrapper and installer tests.
npm-test:
    {{worker}}node --test --test-timeout=90000 npm/tests/*.test.js

# Native Hermes Agent plugin offline unit & regression suite (stdlib unittest).
hermes-test:
    {{worker}}python3 -W error -m unittest -v tests/hermes_plugin_test.py

# The heavy set on the shipped profile: soak, corpus, landmarks, live probes.
heavy:
    {{budget}} cargo nextest run --locked --cargo-profile dist-thin --tests {{feat}} --ignore-default-filter -E '{{heavy_expr}}' --no-fail-fast

# The binary for live smokes (fast profile: seconds, real behavior).
bin:
    {{budget}} cargo build --locked --profile fast {{feat}}

# The shipped-shape binary for parity smokes and the payload gates.
bin-dist:
    {{budget}} cargo build --locked --profile dist-thin {{feat}}

# Type-check the core workspace without optional features.
check:
    {{budget}} cargo check --locked --profile fast --workspace --no-default-features

# Explicit all-target type check with OCR and HTTP.
check-all:
    {{budget}} cargo check --locked --profile fast --workspace --all-targets {{feat}}

# Report real wall time, including cold builds, and propagate failures.
loop-report scope="crawl::frontier":
    #!/usr/bin/env bash
    set -euo pipefail
    TIMEFORMAT='%3R s elapsed'
    time just dev {{quote(scope)}}
    time just dev {{quote(scope)}}

# Live smoke: payload, normal site, walled site, search.
smoke:
    @{{worker}}just _smoke

_smoke: bin
    target/fast/donsetch doctor 2>&1 | rg -i 'ONNX|Status' | head -4
    target/fast/donsetch fetch https://en.wikipedia.org/wiki/Markdown --json 2>/dev/null | head -c 120
    echo
    target/fast/donsetch search "linux kernel" --json 2>/dev/null | head -c 120
    echo

# Benchmark search on the build host. Pass --out bench/results/name.json to save results there.
[positional-arguments]
bench *args:
    @{{worker}}just _bench "$@"

[positional-arguments]
_bench *args: bin-dist
    target/dist-thin/donsetch search-bench --set all "$@"

# Sample one search per query type for development.
[positional-arguments]
bench-smoke *args:
    @{{worker}}just _bench-smoke "$@"

[positional-arguments]
_bench-smoke *args: bin-dist
    target/dist-thin/donsetch search-bench --set all --smoke "$@"

# Train from server benchmark files and update weights only if validation passes.
[positional-arguments]
rank-train +artifacts:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ -z {{quote(executor)}} ]]; then exec just _rank-train "$@"; fi
    # Training changes one source file. Only return it after a successful
    # run and refuse to overwrite a local edit made during training.
    weights=src/search/rank_weights.rs
    before=$(git hash-object "$weights")
    result=$(mktemp)
    trap 'rm -f "$result"' EXIT
    {{worker}}sh -ec 'just _rank-train "$@" >&2; cat src/search/rank_weights.rs' train "$@" > "$result"
    grep -q 'BEGIN GENERATED' "$result"
    grep -q 'END GENERATED' "$result"
    if [[ "$before" != "$(git hash-object "$weights")" ]]; then
        echo "rank-train: local weights changed during training" >&2
        exit 1
    fi
    cat "$result" > "$weights"

[positional-arguments]
_rank-train +artifacts: bin
    #!/usr/bin/env bash
    set -euo pipefail
    dump=target/rank-features.jsonl
    rm -f "$dump"
    for a in "$@"; do
        target/fast/donsetch search-bench --set all --replay "$a" --features-out "$dump" >/dev/null
    done
    python3 scripts/train_rank.py --features "$dump"

# Run a 30-second burst on one fuzz target.
fuzz target:
    @{{worker}}just _fuzz {{quote(target)}}

_fuzz target:
    cd fuzz && sh ../scripts/budget.sh cargo fuzz run {{quote(target)}} -s none -- -max_total_time=30

# Ship the committed fixes and version together in a single push to master.
ship version:
    @python3 scripts/ship.py {{quote(version)}}

# Verify the signed first publication, including any Mac builds ready at launch.
verify-primary tag:
    python3 scripts/release_assets.py primary {{quote(tag)}}

# Verify all five archives, including any Mac builds published later.
verify-release tag:
    python3 scripts/release_assets.py verify {{quote(tag)}}

# Publish a signed npm artifact from a failed release run with local npm auth.
recover-npm tag run_id:
    python3 scripts/release_assets.py recover-npm {{quote(tag)}} {{quote(run_id)}}

# Compare a staged platform rebuild against its verified archive.
compare-release tag platform:
    python3 scripts/release_assets.py repack {{quote(tag)}} {{quote(platform)}}

# One snapshot of jobs and publications for this commit or a fetched release tag.
runs tag="":
    @python3 scripts/runs.py {{quote(tag)}}
