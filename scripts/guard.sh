#!/bin/sh
# Storage guard: the build tree this repo owns stays under a hard ceiling,
# automatically.
#
# Frequent builds scan only the known incremental roots. At the ceiling,
# retire obsolete executables before evicting incremental work. The full
# scan also covers cross targets and nested review worktrees.
# GUARD_CAP_MB sets the ceiling and GUARD_KEEP_DAYS the retention window.
set -eu
cd "$(git rev-parse --show-toplevel)"

cap=${GUARD_CAP_MB:-55000}
keep_days=${GUARD_KEEP_DAYS:-3}
mode=ceiling
case "${1:-}" in
    --force) mode=force ;;
    # Keep incremental work across a break. At the ceiling the shorter
    # retention window still applies, before any active cache is touched.
    --prune-stale) mode=prune; keep_days=${GUARD_KEEP_DAYS:-14} ;;
    --report) mode=report ;;
    '') ;;
    *) echo "guard: unknown argument: $1" >&2 ; exit 2 ;;
esac

# Every target dir this tree owns. The workspace shares one; review worktrees
# under target/wt* are already inside `target`.
target_dirs() {
    for t in target fuzz/target; do
        if local_dir "$t"; then
            printf '%s\n' "$t"
        fi
    done
}

# Globs can descend through a symlink. Never follow one to reclaim space.
local_dir() {
    [ -d "$1" ] || return 1
    path=$1
    while [ "$path" != "${path%/*}" ]; do
        [ ! -L "$path" ] || return 1
        path=${path%/*}
    done
    [ ! -L "$path" ]
}

# The incremental caches, wherever they are. -prune stops the walk from
# descending into the very directories it is looking for.
incremental_dirs() {
    if [ "$mode" = prune ]; then
        for base in target/*/incremental target/*/*/incremental fuzz/target/*/incremental; do
            if local_dir "$base"; then printf '%s\n' "$base"; fi
        done
    elif [ -n "$(target_dirs)" ]; then
        find $(target_dirs) -type d -name incremental -prune
    fi
}

size_mb() {
    if [ -z "$(target_dirs)" ]; then echo 0; return; fi
    du -sm $(target_dirs) 2>/dev/null | awk '{s+=$1} END {print s+0}'
}

# Age, not size: the variant in use was modified seconds ago and can never
# be a candidate, which is also what makes this safe to run next to a build.
prune_stale() {
    pruned=0
    for base in $(incremental_dirs); do
        before=$(find "$base" -mindepth 1 -maxdepth 1 -type d 2>/dev/null | wc -l)
        find "$base" -mindepth 1 -maxdepth 1 -type d -mtime +"$keep_days" -exec rm -rf {} + 2>/dev/null || true
        after=$(find "$base" -mindepth 1 -maxdepth 1 -type d 2>/dev/null | wc -l)
        pruned=$(( pruned + before - after ))
    done
    if [ "$pruned" -gt 0 ]; then
        echo "guard: pruned $pruned incremental variant(s) untouched for ${keep_days}d"
    fi
}

report() {
    printf 'guard: build tree %sM, ceiling %sM\n' "$(size_mb)" "$cap"
    for base in $(incremental_dirs); do
        n=$(find "$base" -mindepth 1 -maxdepth 1 -type d 2>/dev/null | wc -l)
        mb=$(du -sm "$base" 2>/dev/null | cut -f1)
        stale=$(find "$base" -mindepth 1 -maxdepth 1 -type d -mtime +"$keep_days" 2>/dev/null | wc -l)
        printf 'guard:   %s: %s variants, %sM, %s stale (>%sd)\n' "$base" "$n" "${mb:-0}" "$stale" "$keep_days"
    done
}

case "$mode" in
    prune)
        prune_stale
        exit 0
        ;;
    report)
        report
        exit 0
        ;;
esac

sm=$(size_mb)
if [ "$mode" = ceiling ] && [ "$sm" -le "$cap" ]; then
    exit 0
fi

echo "guard: build tree ${sm}M (ceiling ${cap}M): reclaiming"

# Cargo hard-links the current binary to its hashed output. Only retire
# obsolete single-link executables with matching Cargo dep-info. Do not
# traverse the dependency graph or remove rlibs, native builds or symlinks.
for dir in target/fast/examples target/fast/deps target/dist-thin/deps; do
    local_dir "$dir" || continue
    find "$dir" -maxdepth 1 -type f -links 1 -mtime +"$keep_days" \
        -name '*-????????????????' -exec sh -ec '
            for file do
                case ${file##*-} in *[!0-9a-f]*) continue ;; esac
                case ${file%-*} in
                    target/fast/examples/*|*/deps/donsetch|*/deps/donsetch_fetch|*/deps/it) ;;
                    *) continue ;;
                esac
                if [ -x "$file" ] && [ -f "$file.d" ]; then rm -f -- "$file"; fi
            done
        ' sh {} +
done
if [ "$mode" = ceiling ] && [ "$(size_mb)" -le "$cap" ]; then
    echo "guard: below ceiling after retiring stale executables"
    exit 0
fi

prune_stale
if [ "$mode" = ceiling ] && [ "$(size_mb)" -le "$cap" ]; then exit 0; fi
rm -rf target/debug target/release target/dist fuzz/target target/x86_64-pc-windows-gnu

git worktree prune
for wt in $(git worktree list --porcelain | awk -v p="$PWD/target/wt" '/^worktree / && index($2, p) == 1 { print $2 }'); do
    [ -d "$wt" ] || continue
    st=$(git -C "$wt" status --porcelain 2>/dev/null) || {
        echo "guard: kept $wt (status failed)"
        continue
    }
    if [ -n "$st" ]; then
        echo "guard: kept DIRTY worktree $wt"
        continue
    fi
    if git worktree remove --force "$wt" 2>/dev/null; then
        echo "guard: removed clean worktree $wt"
    else
        echo "guard: could not remove $wt"
    fi
done

# Last resort, and the whole point of `just clean-bloat`: incremental caches
# regrow, everything else in the ladder has to be re-earned.
if [ "$mode" = force ] || [ "$(size_mb)" -gt "$cap" ]; then
    for base in $(incremental_dirs); do
        rm -rf "$base"
    done
fi

sm=$(size_mb)
if [ "$sm" -gt "$cap" ]; then
    echo "guard: build tree still ${sm}M, over the ${cap}M ceiling: inspect with: just space"
    exit 4
fi
echo "guard: build tree now ${sm}M"
