#!/bin/sh
# Shared local build budget. Keep the desktop responsive and propagate
# job limits into nested CMake and make invocations. Override with BG_JOBS
# or restrict CPUs with BG_CORES (taskset syntax).
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
runner=$(cd "$root" && python3 scripts/build_runner.py)
if [ -n "$runner" ]; then
    cd "$root"
    exec "$runner" sh scripts/budget.sh "$@"
fi
if [ -f "$root/scripts/guard.sh" ] && git -C "$root" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    sh "$root/scripts/guard.sh" --prune-stale >&2
fi

nproc_now=$(nproc 2>/dev/null || echo 4)
# Every thread: 32 GB no longer needs the 7.6 GB-era half-core cap, and
# profile.codegen-units still caps each rustc's own LLVM fan-out. `nice` and
# `ionice` put the live session first, so an interactive task preempts the
# build instead of waiting behind it.
core_jobs=$nproc_now
[ "$core_jobs" -lt 1 ] && core_jobs=1

# MemAvailable is the kernel's own estimate of what we can take without
# pushing the session into swap; read it rather than trusting total RAM.
avail_mb=$(awk '/^MemAvailable:/{printf "%d", $2/1024}' /proc/meminfo 2>/dev/null || echo 0)
case "$avail_mb" in
    ''|*[!0-9]*) avail_mb=0 ;;
esac
default_jobs=$core_jobs
# ~700 MB per dependency compile with opt-level 1 (measured on
# this tree). Only cap by RAM when /proc/meminfo reported MemAvailable (Linux);
# on macOS and Windows Git Bash keep the core count instead of throttling to 1.
if [ "$avail_mb" -gt 0 ]; then
    mem_jobs=1
    if [ "$avail_mb" -gt 1000 ]; then
        mem_jobs=$(( (avail_mb - 1000) / 700 ))
    fi
    [ "$mem_jobs" -lt 1 ] && mem_jobs=1
    [ "$mem_jobs" -lt "$default_jobs" ] && default_jobs=$mem_jobs
fi

cores="${BG_CORES:-}"
jobs="${BG_JOBS:-$default_jobs}"

export CARGO_BUILD_JOBS="$jobs"
export CMAKE_BUILD_PARALLEL_LEVEL="$jobs"
export MAKEFLAGS="-j$jobs"
export NUM_JOBS="$jobs"
# nasm/cmake read this one too when a build script hardcodes its own -j.
export CARGO_MAKEFLAGS="-j$jobs"

# sccache, when installed: the same source compiled for another profile,
# feature set or branch becomes a cache hit instead of work. rustc goes
# through RUSTC_WRAPPER; the C/C++ compilers go through CC/CXX, which is
# where the real money is (BoringSSL's C++ build is the single most
# expensive thing in this graph, and every profile flip used to re-pay
# it). The cache lives under target/ so it travels with the artifacts.
# Incremental units are not cached (by design) : this buys the deps.
# GitHub outage escape hatch: when releases/download 504s, build.sh's pinned
# prebuilts fall back to the API asset URL on their own, but the v8 crate has no
# fallback of its own. RELEASE_MIRROR=http://127.0.0.1:18777/v8 (from
# scripts/release-mirror.py) points every v8 build at a local mirror of the same
# pinned archive. Unset in normal use.
if [ -n "${RELEASE_MIRROR:-}" ]; then
    export RUSTY_V8_MIRROR="$RELEASE_MIRROR"
fi
if command -v sccache >/dev/null 2>&1; then
    export RUSTC_WRAPPER="${RUSTC_WRAPPER:-sccache}"
    export CC="${CC:-sccache cc}"
    export CXX="${CXX:-sccache c++}"
    export SCCACHE_DIR="${SCCACHE_DIR:-$PWD/target/sccache}"
    export SCCACHE_CACHE_SIZE="${SCCACHE_CACHE_SIZE:-10G}"
    # Cross targets keep their own C compiler: the generic CC above is a
    # host compiler, and a host toolchain compiles the target's generated
    # config macros (e.g. oniguruma's `gid_t int` from a mingw-flavored
    # config.h) against host headers, which stops compiling the moment
    # the sccache hits that used to mask it go cold. The value must be a
    # plain compiler name: boringssl's cmake build hands it straight to
    # CMAKE_C_COMPILER and cannot take a wrapper, so the cross toolchain
    # itself is not sccached here.
    if command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1; then
        export CC_x86_64_pc_windows_gnu="${CC_x86_64_pc_windows_gnu:-x86_64-w64-mingw32-gcc}"
    fi
    if command -v x86_64-w64-mingw32-g++ >/dev/null 2>&1; then
        export CXX_x86_64_pc_windows_gnu="${CXX_x86_64_pc_windows_gnu:-x86_64-w64-mingw32-g++}"
    fi
fi

if [ -n "$cores" ]; then
    set -- taskset -c "$cores" "$@"
fi
if command -v ionice >/dev/null 2>&1; then
    set -- ionice -c3 "$@"
fi
if command -v nice >/dev/null 2>&1; then
    set -- nice -n 19 "$@"
fi
exec "$@"
