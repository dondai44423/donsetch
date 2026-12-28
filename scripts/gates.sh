#!/bin/sh
# Payload gates: what a shipped binary must prove before it is packaged.
# The release pipeline runs this on all five platforms; `just gates` runs it
# locally against a dist-thin build. One script, one definition: the checks used
# to live twice (YAML and here) and had drifted apart.
#
# Compile success has shipped dead payloads before (v3.3.0: the ONNX archive was
# silently absent from win32-x64 and darwin-arm64), so these read the real bytes:
# the binary is big enough to hold what it claims, the ONNX runtime ships beside
# it, `doctor` PROBES that runtime instead of printing a constant, the binary
# reports the Cargo.toml version, and on Linux it asks for no glibc newer than
# the 2.35 baseline and runs on a CPU without AVX.
#
# Usage: scripts/gates.sh <platform> <dir>
#   platform: linux-x64 | linux-arm64 | darwin-arm64 | darwin-x64 | win32-x64
#   dir:      the directory holding the built binary (repo-relative or absolute)

set -eu

platform="${1:?platform}"
dir="${2:?binary dir}"
root="$(cd "$(dirname "$0")/.." && pwd)"

fail() { echo "gates FAIL: $*"; exit 1; }

# A payload probe must never use or delete the operator's state. Doctor and the
# non-AVX probe share this disposable cache, cleared between CPUs.
gate_state=$(mktemp -d "${TMPDIR:-/tmp}/donsetch-gates.XXXXXX")
trap 'rm -rf "$gate_state"' EXIT HUP INT TERM
export DONSETCH_CACHE_DIR="$gate_state/cache"
export DONSETCH_NO_CONFIG_FILE=1
export DONSETCH_NO_UPDATE_CHECK=1
unset DONSETCH_CONFIG
export XDG_CONFIG_HOME="$gate_state/config"
export XDG_DATA_HOME="$gate_state/data"
export XDG_STATE_HOME="$gate_state/state"

case "$dir" in
    /*|[A-Za-z]:*) cd "$dir" ;;
    *) cd "$root/$dir" ;;
esac

BIN=donsetch
LIB=""
NEED=15000000
EXPECT="shared library present"
case "$platform" in
    linux-x64)    LIB=libonnxruntime.so ;;
    # PDF (core) is in; OCR is off: the official ONNX aarch64
    # prebuilt deadlocks at dlopen on native arm64.
    linux-arm64)  EXPECT="not compiled"; NEED=6000000 ;;
    darwin-arm64) LIB=libonnxruntime.dylib; NEED=12000000 ;;
    darwin-x64)   LIB=libonnxruntime.dylib; NEED=12000000 ;;
    win32-x64)    BIN=donsetch.exe; LIB=onnxruntime.dll; NEED=12000000 ;;
    *) fail "unknown platform $platform" ;;
esac

[ -f "$BIN" ] || fail "$BIN not in $(pwd)"

SIZE=$(wc -c < "$BIN")
[ "$SIZE" -ge "$NEED" ] || fail "$BIN is ${SIZE} bytes, expected >= ${NEED} (too small to hold the features it was built with)"

if [ -n "$LIB" ]; then
    [ -f "$LIB" ] || fail "$LIB missing beside the binary"
    [ "$(wc -c < "$LIB")" -ge 10000000 ] || fail "$LIB too small"
fi
if [ "$platform" = "win32-x64" ]; then
    [ -f pdfium.dll ] || fail "pdfium.dll missing beside the binary"
    # A runner has the VC runtime globally; a fresh user's PC may not.
    # Require app-local copies instead of letting that hide an incomplete zip.
    for dll in msvcp140.dll msvcp140_1.dll vcruntime140.dll vcruntime140_1.dll; do
        [ -s "$dll" ] || fail "$dll missing beside the binary"
    done
    # Issue #547: enforce Windows PE hygiene on the built executable —
    # embedded RT_VERSION + RT_MANIFEST (asInvoker + CompanyName + OriginalFilename),
    # ASLR + High-Entropy VA + DEP/NX DllCharacteristics, zero undocumented
    # NtResumeProcess imports, and zero Chromium credential-database string tables.
    if [ -n "${CI:-}" ] || [ "${GATES_WIN_PE:-}" = 1 ]; then
        command -v python3 >/dev/null 2>&1 || fail "python3 not installed; cannot verify Windows PE hygiene"
        python3 - "$BIN" <<'PY' || fail "Windows PE hygiene check failed on $BIN"
import struct, sys

data = open(sys.argv[1], "rb").read()
assert data[:2] == b"MZ", "not a PE file"
pe_off = struct.unpack_from("<I", data, 0x3C)[0]
assert data[pe_off:pe_off + 4] == b"PE\0\0", "missing PE header"
_, num_secs, _, _, _, opt_size, _ = struct.unpack_from("<HHIIIHH", data, pe_off + 4)
opt_off = pe_off + 24
magic = struct.unpack_from("<H", data, opt_off)[0]
assert magic == 0x20B, f"expected PE32+, got {magic:#x}"
dll_chars = struct.unpack_from("<H", data, opt_off + 70)[0]
dd_off = opt_off + 112
imp_rva, imp_size = struct.unpack_from("<II", data, dd_off + 1 * 8)
rsrc_rva, rsrc_size = struct.unpack_from("<II", data, dd_off + 2 * 8)

sec_off = opt_off + opt_size
secs = []
for i in range(num_secs):
    s = sec_off + i * 40
    vsize, vrva, rsize, rptr = struct.unpack_from("<IIII", data, s + 8)
    secs.append((vrva, rsize, rptr))

def rva_to_off(rva):
    for vrva, rsize, rptr in secs:
        if rptr and vrva <= rva < vrva + rsize:
            return rptr + (rva - vrva)
    return None

# 1. Require RT_VERSION (16) and RT_MANIFEST (24) in .rsrc.
assert rsrc_rva and rsrc_size, "missing .rsrc resource directory"
rsrc_base = rva_to_off(rsrc_rva)
assert rsrc_base is not None, "unmapped .rsrc"
rsrc_bytes = data[rsrc_base:rsrc_base + rsrc_size]

def walk_rsrc(off, depth=0):
    named, id_cnt = struct.unpack_from("<HH", rsrc_bytes, off + 12)
    out = {}
    for i in range(named + id_cnt):
        e = off + 16 + i * 8
        name_or_id, sub = struct.unpack_from("<II", rsrc_bytes, e)
        if sub & 0x80000000:
            out[name_or_id] = walk_rsrc(sub & 0x7FFFFFFF, depth + 1)
        else:
            d_rva, d_sz = struct.unpack_from("<II", rsrc_bytes, sub)
            d_off = rva_to_off(d_rva)
            out[name_or_id] = data[d_off:d_off + d_sz] if d_off is not None else b""
    return out

def first_leaf(node):
    if isinstance(node, bytes):
        return node
    for v in node.values():
        leaf = first_leaf(v)
        if leaf is not None:
            return leaf
    return None

tree = walk_rsrc(0)
assert 16 in tree, "missing RT_VERSION resource"
assert 24 in tree, "missing RT_MANIFEST resource"
ver_blob = first_leaf(tree[16]) or b""
man_blob = (first_leaf(tree[24]) or b"").decode("utf-8", errors="replace")
for needle in ("CompanyName", "DonSeTch", "OriginalFilename", "donsetch.exe", "InternalName"):
    assert needle.encode("utf-16le") in ver_blob, f"RT_VERSION missing {needle}"
assert 'level="asInvoker"' in man_blob, "RT_MANIFEST missing asInvoker"
assert "8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a" in man_blob, "RT_MANIFEST missing Win10/11 supportedOS"

# 2. Forbid undocumented ntdll process-resume/suspend static imports.
assert imp_rva and imp_size, "missing import table"
imp_off = rva_to_off(imp_rva)
assert imp_off is not None, "unmapped import table"
forbidden_imports = {b"NtResumeProcess", b"NtSuspendProcess"}
found_forbidden = []
cur = imp_off
while True:
    orig_thunk, _, _, name_rva, first_thunk = struct.unpack_from("<IIIII", data, cur)
    if orig_thunk == 0 and name_rva == 0:
        break
    thunk_rva = orig_thunk or first_thunk
    t_off = rva_to_off(thunk_rva)
    if t_off is not None:
        while True:
            entry = struct.unpack_from("<Q", data, t_off)[0]
            if entry == 0:
                break
            if not (entry & (1 << 63)):
                hint_off = rva_to_off(entry & 0x7FFFFFFF)
                if hint_off is not None:
                    end = data.index(b"\0", hint_off + 2)
                    sym = data[hint_off + 2:end]
                    if sym in forbidden_imports:
                        found_forbidden.append(sym.decode())
            t_off += 8
    cur += 20
assert not found_forbidden, f"forbidden ntdll imports present: {found_forbidden}"

# 3. Forbid Chromium credential-database string tables in release payload.
for bad in (b"Login Data\x00", b"Login Data-journal", b"Web Data-journal"):
    assert bad not in data, f"credential-store literal leaked into PE: {bad!r}"

# 4. Require ASLR (0x0040), High-Entropy VA (0x0020), and DEP/NX (0x0100).
need_chars = 0x0020 | 0x0040 | 0x0100
assert (dll_chars & need_chars) == need_chars, (
    f"missing PE hardening DllCharacteristics: got {dll_chars:#06x}, need {need_chars:#06x}"
)
print("gates: Windows PE hygiene ok (RT_VERSION, RT_MANIFEST asInvoker, ASLR/HEVA/NX, clean imports/strings)")
PY
    fi
fi
if [ -n "${CI:-}" ]; then
    BB=bladebro
    [ "$platform" = "win32-x64" ] && BB=bladebro.exe
    [ -f "$BB" ] || fail "$BB missing beside the binary"
    [ "$(wc -c < "$BB")" -ge 5000000 ] || fail "$BB too small"
    if [ "$platform" != "win32-x64" ]; then
        [ -x "$BB" ] || fail "$BB is not executable"
    fi
fi

# The binary reports the Cargo.toml version (and so the tag: a release commit
# carries both). A missed bump fails here instead of shipping assets that lie.
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
OUT=$(./"$BIN" --version 2>&1 || true)
[ -n "$OUT" ] || fail "binary produced no output"
echo "$OUT" | grep -q "$VERSION" || fail "binary does not report version $VERSION: $OUT"

# Doctor PROBES the ONNX runtime payload (and bundled Bladebro in CI).
DOCTOR_RC=0
DOCTOR=$(./"$BIN" doctor 2>&1) || DOCTOR_RC=$?
echo "$DOCTOR" | grep -q "ONNX Runtime.*${EXPECT}" || {
    echo "gates: doctor exited with code ${DOCTOR_RC}"
    if echo "$DOCTOR" | grep -qi onnx; then
        echo "$DOCTOR" | grep -i onnx || true
    else
        echo "gates: doctor output (last 40 lines):"
        printf '%s\n' "$DOCTOR" | tail -n 40
    fi
    fail "doctor did not report the expected ONNX state (${EXPECT})"
}
if [ -n "${CI:-}" ]; then
    echo "$DOCTOR" | grep -q "Browser tier (tier 2).*bladebro" || {
        echo "$DOCTOR" | grep -i -E "browser|bladebro" || printf '%s\n' "$DOCTOR" | tail -n 20
        fail "doctor did not detect bundled native bladebro beside the binary"
    }
fi

case "$platform" in
linux-*)
    # Issue #93: a newer builder leaks its glibc requirement into the artifact
    # and every 22.04 install refuses to start. objdump reads the real symbol
    # requirements of the built bytes. Only meaningful for a binary built on the
    # 22.04 baseline runner, so a developer's own build (a newer glibc) skips it.
    if [ -n "${CI:-}" ] || [ "${GATES_GLIBC:-}" = 1 ]; then
        command -v objdump >/dev/null 2>&1 || fail "objdump not installed (binutils)"
        MAXGLIBC=$(objdump -T "$BIN" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -V | tail -1)
        [ -n "$MAXGLIBC" ] || fail "no GLIBC versioned symbols found (objdump failed, or the binary is static)"
        TOP=$(printf '2.35\n%s\n' "$MAXGLIBC" | sort -V | tail -1)
        [ "$TOP" = "2.35" ] || fail "binary requires GLIBC_$MAXGLIBC, above the 2.35 baseline"
        echo "gates: glibc baseline ok (needs GLIBC_$MAXGLIBC <= 2.35)"
    else
        echo "gates: glibc baseline skipped (CI builds on the 22.04 baseline; GATES_GLIBC=1 forces it)"
    fi
    ;;
esac

if [ "$platform" = "linux-x64" ]; then
    # QEMU's qemu64 model has SSE2 and nothing newer: a SIGILL here means AVX
    # leaked into the base binary. The shipped ONNX runtime must also report
    # present on an SSE4.2-class CPU (Nehalem, #277).
    if command -v qemu-x86_64 >/dev/null 2>&1; then
        rm -f "$DONSETCH_CACHE_DIR/avx.json"
        QOUT=$(qemu-x86_64 -cpu qemu64 "./$BIN" --version 2>&1 || true)
        [ -n "$QOUT" ] || fail "binary crashed (SIGILL) on a non-AVX CPU (qemu64)"
        QDOC_RC=0
        QDOC=$(qemu-x86_64 -cpu Nehalem "./$BIN" doctor 2>&1) || QDOC_RC=$?
        echo "$QDOC" | grep -q "ONNX Runtime.*shared library present" || {
            echo "gates: qemu Nehalem doctor exited with code ${QDOC_RC}"
            if echo "$QDOC" | grep -qi onnx; then
                echo "$QDOC" | grep -i onnx || true
            else
                printf '%s\n' "$QDOC" | tail -n 40
            fi
            fail "doctor on a non-AVX CPU did not report the runtime present"
        }
        echo "gates: non-AVX CPU ok (qemu64, Nehalem)"
    elif [ -n "${CI:-}" ]; then
        fail "qemu-user is not installed; the non-AVX gate cannot run in CI"
    else
        echo "gates: qemu-x86_64 not installed, non-AVX gate skipped (CI always runs it)"
    fi
fi

echo "gates ok: $platform, ${SIZE} bytes, version ${VERSION}, ONNX probe: ${EXPECT}"
