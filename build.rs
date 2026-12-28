// Build script: PDFium acquisition + linking.
//
// PDFium is the one heavy vendored primitive (Chrome's own PDF engine,
// BSD-licensed).
//
// **Linux/macOS**: statically link prebuilt static archives from
// kognitos/pdfium-static (a fork of bblanchon/pdfium-binaries producing
// .a instead of shared libs). The archives bundle Chromium's
// namespace-mangled libc++, so there is no host C++ runtime conflict.
//
// **Windows**: use the shared library (pdfium.dll) from
// bblanchon/pdfium-binaries. PDFium's static .lib is built with /MT
// (static CRT), but Rust's MSVC target uses /MD (dynamic CRT). Mixing
// /MT and /MD in one binary is undefined behavior on MSVC — the linker
// emits LNK2005 multiply-defined symbols for C++ CRT internals
// (std::_Raise_handler, std::ctype<char>::id, etc.) that exist in
// libcpmt.lib but not msvcprt.lib. The DLL sidesteps this entirely:
// pdfium.dll has its own CRT baked in, no conflict with the host.
//
// If vendor/pdfium/lib does not contain the library for the target,
// we download and unpack the pinned release with curl/tar. The SHA-256
// of the downloaded tarball is verified against a pinned map and is
// required — builds refuse to download when no pinned hash exists.

// The package lint denies raw stderr prints so a failed diagnostic write
// can never abort the shipped process (src/diag.rs, #364). A build script
// cannot reach the library's `diag!`, and it is not that process: its
// stderr is cargo's own progress channel, and a failed write there fails
// the build loudly rather than aborting a live session.
#![allow(clippy::print_stderr)]

use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Pinned PDFium release for static archives (Linux/macOS).
/// Source: kognitos/pdfium-static (fork of bblanchon/pdfium-binaries).
const PDFIUM_STATIC_TAG: &str = "chromium/7809";

/// Pinned PDFium release for the Windows shared library (DLL).
/// Source: bblanchon/pdfium-binaries. This is the closest release to
/// 7809 that bblanchon provides. The FFI surface is identical — both
/// are Chromium 149-era PDFium builds.
const PDFIUM_SHARED_TAG: &str = "chromium/7802";

/// sha256 of the pinned tarball per platform "os-arch".
/// Verified on download and required; builds fail before any network download if no entry exists.
/// Entries are release-asset digests for the exact pinned artifacts: static
/// Linux/macOS assets from kognitos/pdfium-static chromium/7809, and shared
/// Android/Windows assets from bblanchon/pdfium-binaries chromium/7802.
/// They were cross-checked against each release's attestation metadata; a
/// sidecar checksum file from the same release is not authorization.
const KNOWN_HASHES: &[(&str, &str)] = &[
    (
        "linux-x64",
        "13908bb2d40a6e017c4c5a6a7baecc6efd7b1c30392c8a79e80072d2b48b18eb",
    ),
    (
        "linux-arm64",
        "abe1c3d5b168ec2baaafc7a8fcddfda1a09417f39199c7993fd28d34d3a7f70e",
    ),
    (
        "mac-x64",
        "c097fd17a07826bb36617dda0cd02bd7829c0f2087f33e927124df21dc5cef06",
    ),
    (
        "mac-arm64",
        "08556377b5d33b2fef7c6bfec66e01b9b23007c10533ab0404fe54538cbb2837",
    ),
    (
        "win-x64",
        "487156c28d81bd162107ca0ba85849cbfbb0127be4210a7cfec6def66802082d",
    ),
    (
        "win-arm64",
        "15d679b0baf8bb470c9fae155c0abc4ab752017b38f4cc71940314af565c53e2",
    ),
    (
        "android-x64",
        "596cbe4fd6cbb118a9f0576fa96f2c0f4476f7a85779e7f32d64888a6e4f1ddd",
    ),
    (
        "android-arm64",
        "4e510dd0757af1439107c23577fafdc854fac9c403a5a5b20f78ebf87097672c",
    ),
];

fn main() {
    // Declare the custom cfg so rustc doesn't warn about it.
    println!("cargo::rustc-check-cfg=cfg(linux_like)");

    let os = env::var("CARGO_CFG_TARGET_OS").expect("no target os");
    let arch = env::var("CARGO_CFG_TARGET_ARCH").expect("no target arch");
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("no manifest dir"));
    // `vendor/pdfium` holds whatever archive the last host build downloaded, so a
    // cross build (an aarch64 binary from an x86_64 machine) would link the
    // host's objects and fail with "incompatible with aarch64linux". The override
    // gives that target its own directory, fetched and verified like the default.
    println!("cargo:rerun-if-env-changed=DONSETCH_PDFIUM_DIR");
    let vendored = env::var_os("DONSETCH_PDFIUM_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("vendor").join("pdfium"));
    let libdir = vendored.join("lib");

    let is_windows = os == "windows";
    let is_android = os == "android";
    // Windows and Android use shared libraries (DLL / .so) from
    // bblanchon/pdfium-binaries. Linux/macOS use static archives from
    // kognitos/pdfium-static. Android's bionic libc cannot link the
    // glibc-targeted static archives (issue #16).
    let is_shared = is_windows || is_android;

    // Windows: pdfium.lib is an import library for pdfium.dll.
    // Android: libpdfium.so is a shared library.
    // Linux/macOS: libpdfium.a is a full static archive.
    let pdfium_name = if is_shared {
        if is_windows {
            "pdfium.lib"
        } else {
            "libpdfium.so"
        }
    } else {
        "libpdfium.a"
    };

    if !libdir.join(pdfium_name).exists() {
        fetch_pdfium(&os, &arch, &vendored);
    }

    println!("cargo:rustc-link-search=native={}", libdir.display());

    if is_shared {
        // Link against the shared library. On Windows this links
        // against the import library; pdfium.dll is resolved at
        // runtime. On Android, libpdfium.so is linked directly.
        println!("cargo:rustc-link-lib=dylib=pdfium");
        if is_windows {
            for l in ["gdi32", "user32", "advapi32", "comdlg32", "shell32"] {
                println!("cargo:rustc-link-lib=dylib={}", l);
            }
        } else if is_android {
            // PDFium's Android .so links against libc++_shared.so
            // (NDK C++ runtime). Termux ships libc++_shared.so in
            // $PREFIX/lib; the linker finds it via the search path.
            println!("cargo:rustc-link-lib=dylib=c++_shared");
            println!("cargo:rustc-link-lib=dylib=log");
        }

        // Copy the shared library to the output directory so tests
        // and the binary can find it at runtime without requiring it
        // in PATH (Windows) or LD_LIBRARY_PATH (Android).
        let bindir = vendored.join("bin");
        let shared_lib = if is_windows {
            bindir.join("pdfium.dll")
        } else {
            bindir.join("libpdfium.so")
        };
        if shared_lib.exists() {
            let out_dir = env::var("OUT_DIR").expect("no OUT_DIR");
            let out_path = PathBuf::from(&out_dir);
            let profile_dir = out_path
                .ancestors()
                .nth(3)
                .expect("cannot find profile dir from OUT_DIR");
            let dest_name = if is_windows {
                "pdfium.dll"
            } else {
                "libpdfium.so"
            };
            for dest in [
                profile_dir.join(dest_name),
                profile_dir.join("deps").join(dest_name),
            ] {
                if !dest.exists() {
                    let _ = fs::copy(&shared_lib, &dest);
                }
            }
        }
    } else {
        match os.as_str() {
            "linux" => {
                // Static PDFium (Chromium 149) and embedded V8 (158+) both
                // statically link Abseil (`absl::container_internal::*`) and
                // ICU (`icu_78::*`) from different Chromium milestones.
                // Relink `libpdfium.a` + its bundled `libc++.a` / `libc++abi.a`
                // into a single isolated archive exporting ONLY the C API
                // symbols declared in `src/pdf/sys.rs`, so PDFium and V8 never
                // collide or violate C++ ODR at link or runtime.
                let out_dir = PathBuf::from(env::var("OUT_DIR").expect("no OUT_DIR"));
                if isolate_linux_pdfium(&manifest, &libdir, &out_dir) {
                    println!("cargo:rustc-link-search=native={}", out_dir.display());
                    println!("cargo:rustc-link-lib=static=pdfium_isolated");
                } else {
                    println!("cargo:rustc-link-lib=static=pdfium");
                    println!("cargo:rustc-link-lib=static=c++");
                    println!("cargo:rustc-link-lib=static=c++abi");
                }
                println!("cargo:rustc-link-lib=dylib=pthread");
                println!("cargo:rustc-link-lib=dylib=dl");
                println!("cargo:rustc-link-lib=dylib=m");
            }
            "macos" => {
                // Static PDFium (Chromium 149) and embedded V8 (158+) both
                // statically bundle Abseil (`absl::container_internal::*`) and
                // ICU (`icu_78::*`) from different Chromium milestones. Apple's
                // linker emits duplicate-symbol warnings and mixes both ABIs in
                // the final binary unless PDFium's internal symbols are localized
                // to the C API declared in `src/pdf/sys.rs`.
                let out_dir = PathBuf::from(env::var("OUT_DIR").expect("no OUT_DIR"));
                if isolate_macos_pdfium(&manifest, &libdir, &out_dir, &arch) {
                    println!("cargo:rustc-link-search=native={}", out_dir.display());
                    println!("cargo:rustc-link-lib=static=pdfium_isolated");
                } else {
                    println!("cargo:rustc-link-lib=static=pdfium");
                }
                println!("cargo:rustc-link-lib=dylib=c++");
                for f in ["CoreGraphics", "CoreFoundation", "CoreText", "AppKit"] {
                    println!("cargo:rustc-link-lib=framework={}", f);
                }
            }
            other => panic!("pdfium: unsupported target os {other}"),
        }
    }

    // Android shares the Linux code paths (process groups, /proc,
    // prctl, known Chrome paths, headless fallback). Emit a cfg so
    // the source uses #[cfg(linux_like)] instead of repeating
    // #[cfg(any(target_os = "linux", target_os = "android"))] everywhere.
    if os == "linux" || os == "android" {
        println!("cargo:rustc-cfg=linux_like");
    }

    // Force re-run when the vendor lib dir is missing or changes.
    // On a fresh CI checkout, vendor/pdfium/lib doesn't exist, so cargo
    // always re-runs this build script and triggers the download.
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=vendor/pdfium/lib");
    // The version resource is derived from these two files alone, so a version
    // bump or a rename must re-run this script or the exe keeps a stale one.
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=src/display_name.rs");

    // ── Linker selection (Linux) ──────────────────────────────
    //
    // The PDFium static archives are produced by LLVM/Clang with CREL
    // (compact relocation) sections. A linker that does not know CREL does not
    // always say so: GNU ld before 2.44 and lld before 20 skip the unknown
    // section type, the link succeeds, and every relocation in those objects is
    // silently left unapplied. libc++'s `iostream` init is one: its
    // `.init_array` slot stays zero, so the binary calls a null constructor
    // before `main` and dies with SIGSEGV at address 0 (linux-aarch64 CI,
    // 2026-11-07, where apt's lld 18 was the linker). Newer GNU ld (2.44+)
    // rejects CREL outright; aarch64 GNU ld also skips LLVM members as
    // "architecture: UNKNOWN".
    //
    // So the link must be done by an lld of LLVM 20 or later. The toolchain's
    // own `rust-lld` is always as new as rustc's LLVM and needs no install, so it
    // is preferred; `ld.lld` from PATH is the fallback when it is at least that new.
    // Both are handed to the compiler driver (`-fuse-ld=lld` plus `-B` for where
    // the driver finds `ld.lld`), so an older `ld.lld` earlier in PATH cannot win.
    if os == "linux" || os == "android" {
        match crel_capable_lld() {
            Some(dir) => {
                println!("cargo:rustc-link-arg=-fuse-ld=lld");
                if let Some(dir) = dir {
                    println!("cargo:rustc-link-arg=-B{}", dir.display());
                }
            }
            None if user_chose_a_linker() => {}
            None => println!(
                "cargo:warning=donsetch: no lld of LLVM 20 or later found. The PDFium \
                 static archives use CREL relocations, which an older linker skips \
                 without an error, producing a binary that crashes before main. \
                 Use a Rust toolchain that ships rust-lld, install lld 20+, or name \
                 a CREL-capable linker (mold 2.38+) in RUSTFLAGS."
            ),
        }
    }

    // ── Windows main-thread stack size ────────────────────────
    //
    // On Windows the main thread's stack size comes from the PE header,
    // which defaults to 1MB. Linux gives 8MB. donsetch runs its whole
    // future tree on the main thread via tokio's block_on, and the
    // fetch_tool state machine does not fit in 1MB unoptimized — a debug
    // build dies with 0xc00000fd (STATUS_STACK_OVERFLOW) inside __chkstk
    // before entering the function body, with no usable backtrace since
    // a stack overflow is not a panic. Release only fits because
    // optimization shrinks the frame, which is luck, not headroom.
    //
    // Ask the linker for Linux's 8MB so the ceiling stops being
    // profile-dependent. Transparent to the user, like the LLD flag above.
    if is_windows {
        let abi = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
        if abi == "gnu" {
            // MinGW: GNU ld spelling.
            println!("cargo:rustc-link-arg=-Wl,--stack,8388608");
        } else {
            // MSVC link.exe: 8 MiB stack + standard PE hardening (ASLR,
            // high-entropy 64-bit ASLR, DEP/NX). Do NOT enable /GUARD:CF or
            // /CETCOMPAT: embedded V8 (`rusty_v8`) ships with
            // `v8_enable_cet_shadow_stack = false` and performs dynamic JIT
            // stack/deopt transitions that fault on CET-enabled Windows CPUs.
            println!("cargo:rustc-link-arg=/STACK:8388608");
            println!("cargo:rustc-link-arg-bin=donsetch=/DYNAMICBASE");
            println!("cargo:rustc-link-arg-bin=donsetch=/NXCOMPAT");
            if arch == "x86_64" || arch == "aarch64" {
                println!("cargo:rustc-link-arg-bin=donsetch=/HIGHENTROPYVA");
            }
        }
    }

    // ── Windows version resource & application manifest ──────
    // Full VS_VERSION_INFO + asInvoker RT_MANIFEST compiled directly via rc.exe
    // so Explorer, Task Manager, and Windows Defender see standard PE identity.
    stamp_version_resource(&os, &arch);

    // ── aarch64 + ONNX note ──────────────────────────────────
    //
    // ONNX Runtime is now dynamically loaded (ort load-dynamic).
    // The C++ global constructor deadlock that affected aarch64
    // with static linking no longer occurs at process start.
    // ONNX is dlopen'd at runtime only when OCR is used.
    // The aarch64 ONNX prebuilt is not available from pyke, so
    // aarch64 builds simply lack OCR (reported at runtime).

    // ── ONNX Runtime shared library (dynamic loading) ────────
    //
    // ONNX Runtime's prebuilt static archive contains unguarded
    // AVX instructions in C++ global constructors. Statically linking
    // it causes SIGILL at process start on non-AVX CPUs (pre-2011
    // Intel, QEMU default, Docker VMs without AVX passthrough).
    //
    // With ort's `load-dynamic` feature, ONNX is NOT statically
    // linked. Instead, we build a shared library (.so/.dylib/.dll)
    // from the prebuilt static archive at build time, and dlopen it
    // at runtime after an AVX check. Non-AVX CPUs get a working binary
    // (minus OCR) instead of SIGILL.
    let has_onnx = env::var_os("CARGO_FEATURE_OCR").is_some();
    if has_onnx {
        if let Some(info) = onnx_target_info(&os, &arch) {
            // Every ONNX target fetches Microsoft's shared library
            // for dynamic loading and places it beside the binary
            // (dev builds included, #298 review; macOS since #316).
            fetch_onnx_prebuilt(info, &manifest);
        } else {
            // Anything without a pinned prebuilt (aarch64 Linux's
            // loader deadlocks; Android is unsupported): the
            // features compile and report unavailable at runtime.
            eprintln!("donsetch build: OCR enabled, no pinned ONNX prebuilt for {os}-{arch}");
        }
    }

    // ── Compile-time metadata for `donsetch -v` ────────────────
    // Captured here so the binary self-reports its build identity.

    // Git resolves linked worktrees and packed refs; watching .git alone
    // misses commits on an existing branch and caches an old build identity.
    let branch = Command::new("git")
        .args(["symbolic-ref", "-q", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok());
    for name in ["HEAD", "packed-refs"]
        .into_iter()
        .chain(branch.as_deref().map(str::trim))
    {
        if let Ok(out) = Command::new("git")
            .args(["rev-parse", "--git-path", name])
            .output()
            && out.status.success()
            && let Ok(path) = String::from_utf8(out.stdout)
        {
            let path = Path::new(path.trim());
            // Cargo treats a missing watched file as perpetually changed.
            // A packed branch watches its existing parent for a new loose ref.
            let watched = if name == "packed-refs" {
                path.exists().then_some(path)
            } else {
                path.ancestors().find(|parent| parent.exists())
            };
            if let Some(watched) = watched {
                println!("cargo:rerun-if-changed={}", watched.display());
            }
        }
    }
    let hash = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .filter(|hash| !hash.trim().is_empty());
    println!(
        "cargo:rustc-env=DONSETCH_GIT_HASH={}",
        hash.as_deref().map(str::trim).unwrap_or("unknown")
    );

    // PDFium variant string.
    let pdfium_tag = if is_shared {
        PDFIUM_SHARED_TAG
    } else {
        PDFIUM_STATIC_TAG
    };
    let pdfium_kind = if is_shared { "shared" } else { "static" };
    println!("cargo:rustc-env=DONSETCH_PDFIUM={pdfium_kind}, {pdfium_tag}");

    // Target triple.
    let triple = match (os.as_str(), arch.as_str()) {
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("android", "aarch64") => "aarch64-linux-android",
        ("android", "x86_64") => "x86_64-linux-android",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        _ => "unknown",
    };
    println!("cargo:rustc-env=DONSETCH_TARGET={triple}");

    // Enabled feature flags.
    //
    // Read from the environment rather than a hand-written list: Cargo sets
    // CARGO_FEATURE_<NAME> for every enabled feature of this package, so a
    // feature added to Cargo.toml shows up in `--version` without touching
    // this code. The old hardcoded pair is why `http` was never reported.
    //
    // The name is recovered by lowercasing, which cannot distinguish a
    // feature spelled with `-` from one spelled with `_` (Cargo maps both to
    // `_`). Every feature here is a single word; a hyphenated one would be
    // displayed with an underscore.
    //
    // Names are restricted to the characters Cargo can produce here. The value
    // of a `cargo:rustc-env=` line runs to the end of the line and has no
    // escape syntax, so a name carrying a newline would inject a second
    // directive; `vars_os` is used because `vars` panics on an environment
    // holding any non-UTF-8 entry, feature-related or not.
    let mut feats: Vec<String> = env::vars_os()
        .filter_map(|(k, _)| {
            let name = k.to_str()?.strip_prefix("CARGO_FEATURE_")?;
            // `default` is a feature like any other and Cargo exports it, but
            // it is empty here: it would only report whether
            // --no-default-features was passed. Any member it ever gains is
            // listed on its own.
            if name == "DEFAULT" {
                return None;
            }
            (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
                .then(|| name.to_ascii_lowercase())
        })
        .collect();
    // Deterministic order: env iteration order is not guaranteed.
    feats.sort();
    let feats_display = if feats.is_empty() {
        "(none)".to_string()
    } else {
        feats.join(", ")
    };
    println!("cargo:rustc-env=DONSETCH_FEATURES={feats_display}");
}

fn target_pair(os: &str, arch: &str) -> &'static str {
    match (os, arch) {
        ("linux", "x86_64") => "linux-x64",
        ("linux", "aarch64") => "linux-arm64",
        // Android uses bblanchon's shared library (.so), NOT the
        // kognitos static archive (.a). The static archive is
        // glibc-targeted and cannot link on bionic (issue #16).
        ("android", "x86_64") => "android-x64",
        ("android", "aarch64") => "android-arm64",
        ("macos", "x86_64") => "mac-x64",
        ("macos", "aarch64") => "mac-arm64",
        ("windows", "x86_64") => "win-x64",
        ("windows", "aarch64") => "win-arm64",
        (o, a) => panic!("pdfium: unsupported target pair {o}-{a}"),
    }
}

/// The oldest LLVM whose lld reads CREL relocations without an experimental flag.
const LLD_WITH_CREL: u32 = 20;

/// `Some(None)`: the `ld.lld` the driver already finds is new enough.
/// `Some(Some(dir))`: pass `-B<dir>` so the driver finds the `ld.lld` in `dir`.
/// `None`: no lld that reads CREL.
fn crel_capable_lld() -> Option<Option<PathBuf>> {
    // The toolchain's own lld, as new as rustc's LLVM.
    if let Some(dir) = toolchain_lld_dir()
        && lld_major(&dir.join("ld.lld")).is_some_and(|major| major >= LLD_WITH_CREL)
    {
        return Some(Some(dir));
    }
    // Otherwise the newest `ld.lld` on PATH, if it is new enough.
    let path = env::var_os("PATH")?;
    let mut best: Option<(u32, PathBuf)> = None;
    let mut first: Option<PathBuf> = None;
    for dir in env::split_paths(&path) {
        let candidate = dir.join("ld.lld");
        if let Some(major) = lld_major(&candidate) {
            first.get_or_insert_with(|| dir.clone());
            if best.as_ref().is_none_or(|(have, _)| major > *have) {
                best = Some((major, dir));
            }
        }
    }
    let (major, dir) = best?;
    if major < LLD_WITH_CREL {
        return None;
    }
    // The first `ld.lld` in PATH is the one the driver would pick on its own.
    Some((first.as_ref() != Some(&dir)).then_some(dir))
}

/// `<sysroot>` and `<sysroot>/lib/rustlib/<host>/bin` from the active `rustc`.
fn toolchain_paths() -> Option<(PathBuf, PathBuf)> {
    let rustc = env::var_os("RUSTC")?;
    let host = env::var("HOST").ok()?;
    let out = Command::new(rustc)
        .args(["--print", "sysroot"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let sysroot = PathBuf::from(String::from_utf8(out.stdout).ok()?.trim());
    let bin = sysroot.join("lib").join("rustlib").join(host).join("bin");
    Some((sysroot, bin))
}

/// `<sysroot>/lib/rustlib/<host>/bin/gcc-ld`: the directory where the toolchain
/// keeps an `ld.lld` for a compiler driver to find through `-B`.
fn toolchain_lld_dir() -> Option<PathBuf> {
    let (_, bin) = toolchain_paths()?;
    let dir = bin.join("gcc-ld");
    dir.join("ld.lld").is_file().then_some(dir)
}

/// Parse every `pub fn <name>(` inside `unsafe extern "C" { ... }` in `src/pdf/sys.rs`.
fn pdfium_ffi_symbols(sys_rs: &Path) -> Vec<String> {
    let text = fs::read_to_string(sys_rs).expect("read src/pdf/sys.rs");
    let Some(start) = text.find("unsafe extern \"C\"") else {
        panic!("src/pdf/sys.rs missing `unsafe extern \"C\"` block");
    };
    let mut syms = Vec::new();
    for line in text[start..].lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("pub fn ") {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() && !syms.contains(&name) {
                syms.push(name);
            }
        }
    }
    syms.sort();
    assert!(
        !syms.is_empty(),
        "found zero PDFium FFI symbols in src/pdf/sys.rs"
    );
    syms
}

fn prepend_ld_library_path(cmd: &mut Command, lib_dir: &Path) {
    let mut paths = vec![lib_dir.to_path_buf()];
    if let Some(existing) = env::var_os("LD_LIBRARY_PATH") {
        paths.extend(env::split_paths(&existing));
    }
    if let Ok(joined) = env::join_paths(paths) {
        cmd.env("LD_LIBRARY_PATH", joined);
    }
}

fn file_stamp(path: &Path) -> String {
    match fs::metadata(path) {
        Ok(m) => {
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            format!("{}:{}:{mtime}", path.display(), m.len())
        }
        Err(_) => format!("{}:missing", path.display()),
    }
}

/// Merge `libpdfium.a`, `libc++.a`, and `libc++abi.a` on Linux into one
/// relocatable object and localize every symbol except the PDFium C API from
/// `src/pdf/sys.rs`. Keeps PDFium's Abseil/ICU/libc++ strictly internal so it
/// never collides with embedded V8 (`deno_core` / `v8 158+`).
fn isolate_linux_pdfium(manifest: &Path, libdir: &Path, out_dir: &Path) -> bool {
    let sys_rs = manifest.join("src").join("pdf").join("sys.rs");
    println!("cargo:rerun-if-changed={}", sys_rs.display());

    let pdfium_a = libdir.join("libpdfium.a");
    let cxx_a = libdir.join("libc++.a");
    let cxxabi_a = libdir.join("libc++abi.a");
    if !pdfium_a.is_file() || !cxx_a.is_file() || !cxxabi_a.is_file() {
        return false;
    }

    let syms = pdfium_ffi_symbols(&sys_rs);
    let archive_path = out_dir.join("libpdfium_isolated.a");
    let stamp_path = out_dir.join("libpdfium_isolated.stamp");
    let stamp = format!(
        "v1\n{}\n{}\n{}\n{}\n",
        file_stamp(&pdfium_a),
        file_stamp(&cxx_a),
        file_stamp(&cxxabi_a),
        syms.join(",")
    );
    if archive_path.is_file()
        && fs::read_to_string(&stamp_path).ok().as_deref() == Some(stamp.as_str())
    {
        return true;
    }

    let (sysroot_lib, lld_path, lld_needs_flavor, objcopy_path) = match toolchain_paths() {
        Some((sysroot, bin)) => {
            let rust_lld = bin.join("rust-lld");
            let rust_objcopy = bin.join("rust-objcopy");
            if rust_lld.is_file() && rust_objcopy.is_file() {
                (Some(sysroot.join("lib")), rust_lld, true, rust_objcopy)
            } else {
                (
                    None,
                    PathBuf::from("ld.lld"),
                    false,
                    PathBuf::from("llvm-objcopy"),
                )
            }
        }
        None => (
            None,
            PathBuf::from("ld.lld"),
            false,
            PathBuf::from("llvm-objcopy"),
        ),
    };

    let merged_o = out_dir.join("pdfium_merged.o");
    let isolated_o = out_dir.join("pdfium_isolated.o");
    let exports_txt = out_dir.join("pdfium_exports.txt");
    let archive_tmp = out_dir.join("libpdfium_isolated.a.tmp");
    let _ = fs::remove_file(&merged_o);
    let _ = fs::remove_file(&isolated_o);
    let _ = fs::remove_file(&archive_tmp);

    fs::write(&exports_txt, format!("{}\n", syms.join("\n"))).expect("write pdfium_exports.txt");

    // 1. Relocatable partial link pulling only objects reachable from our FFI symbols.
    let mut link = Command::new(&lld_path);
    if let Some(lib) = &sysroot_lib {
        prepend_ld_library_path(&mut link, lib);
    }
    if lld_needs_flavor {
        link.args(["-flavor", "gnu"]);
    }
    link.args(["-r", "-o"]).arg(&merged_o);
    for sym in &syms {
        link.arg("-u").arg(sym);
    }
    link.arg(&pdfium_a).arg(&cxx_a).arg(&cxxabi_a);
    let out = link.output().expect("run rust-lld -r for PDFium isolation");
    if !out.status.success() {
        panic!(
            "donsetch build: rust-lld -r failed isolating PDFium:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 2. Localize every internal symbol (Abseil, ICU, libc++) while keeping the C API global,
    //    and drop `.llvm_addrsig` so even older GNU `ar` (Ubuntu 22.04) indexes the object cleanly.
    let mut copy = Command::new(&objcopy_path);
    if let Some(lib) = &sysroot_lib {
        prepend_ld_library_path(&mut copy, lib);
    }
    copy.arg(format!("--keep-global-symbols={}", exports_txt.display()))
        .arg("--remove-section=.llvm_addrsig")
        .arg(&merged_o)
        .arg(&isolated_o);
    let out = copy
        .output()
        .expect("run rust-objcopy for PDFium isolation");
    let _ = fs::remove_file(&merged_o);
    if !out.status.success() {
        panic!(
            "donsetch build: rust-objcopy failed isolating PDFium:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 3. Archive into `libpdfium_isolated.a` (try `ar`, fallback `llvm-ar`).
    let mut archived = false;
    let mut last_err = String::new();
    for archiver in ["ar", "llvm-ar"] {
        if let Ok(out) = Command::new(archiver)
            .args(["rcs"])
            .arg(&archive_tmp)
            .arg(&isolated_o)
            .output()
        {
            if out.status.success() {
                archived = true;
                break;
            }
            last_err = String::from_utf8_lossy(&out.stderr).into_owned();
        }
    }
    let _ = fs::remove_file(&isolated_o);
    if !archived {
        let _ = fs::remove_file(&archive_tmp);
        panic!("donsetch build: failed to archive libpdfium_isolated.a: {last_err}");
    }

    fs::rename(&archive_tmp, &archive_path).expect("rename libpdfium_isolated.a");
    let _ = fs::write(&stamp_path, stamp);
    true
}

/// Relink `libpdfium.a` on macOS into a single relocatable Mach-O object whose
/// only external symbols are the C API functions declared in `src/pdf/sys.rs`.
/// Prevents Chromium 149 PDFium's bundled Abseil and ICU (`icu_78::*`) from
/// colliding with embedded V8 (`deno_core` / `v8 158+`).
fn isolate_macos_pdfium(manifest: &Path, libdir: &Path, out_dir: &Path, arch: &str) -> bool {
    if !env::var("HOST").is_ok_and(|h| h.contains("apple-darwin")) {
        return false;
    }

    let macho_arch = match arch {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        _ => return false,
    };

    let sys_rs = manifest.join("src").join("pdf").join("sys.rs");
    println!("cargo:rerun-if-changed={}", sys_rs.display());

    let pdfium_a = libdir.join("libpdfium.a");
    if !pdfium_a.is_file() {
        return false;
    }

    let default_min = if macho_arch == "arm64" {
        "11.0"
    } else {
        "10.12"
    };
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    let min_ver = env::var("MACOSX_DEPLOYMENT_TARGET")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_min.to_string());
    let sdk_ver = Command::new("xcrun")
        .args(["--show-sdk-version"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| min_ver.clone());

    // Mach-O C symbols carry a leading underscore.
    let syms: Vec<String> = pdfium_ffi_symbols(&sys_rs)
        .into_iter()
        .map(|s| format!("_{s}"))
        .collect();
    let archive_path = out_dir.join("libpdfium_isolated.a");
    let stamp_path = out_dir.join("libpdfium_isolated.stamp");
    let stamp = format!(
        "v2-macos\n{macho_arch}\n{min_ver}\n{sdk_ver}\n{}\n{}\n",
        file_stamp(&pdfium_a),
        syms.join(",")
    );
    if archive_path.is_file()
        && fs::read_to_string(&stamp_path).ok().as_deref() == Some(stamp.as_str())
    {
        return true;
    }

    let isolated_o = out_dir.join("pdfium_isolated.o");
    let exports_txt = out_dir.join("pdfium_exports.txt");
    let archive_tmp = out_dir.join("libpdfium_isolated.a.tmp");
    let _ = fs::remove_file(&isolated_o);
    let _ = fs::remove_file(&archive_tmp);

    fs::write(&exports_txt, format!("{}\n", syms.join("\n"))).expect("write pdfium_exports.txt");

    // 1. Relocatable link pulling only archive members reachable from our FFI
    //    symbols and localizing every other defined symbol (Abseil, ICU, etc.).
    //    Apple's arm64 linker requires `-platform_version` even for `-r`, and
    //    emitting it on x86_64 avoids `no platform load command found` warnings.
    let mut link = Command::new("ld");
    link.args([
        "-r",
        "-arch",
        macho_arch,
        "-platform_version",
        "macos",
        &min_ver,
        &sdk_ver,
        "-exported_symbols_list",
    ])
    .arg(&exports_txt)
    .arg("-o")
    .arg(&isolated_o);
    for sym in &syms {
        link.arg("-u").arg(sym);
    }
    link.arg(&pdfium_a);
    let out = link.output().expect("run ld -r for macOS PDFium isolation");
    if !out.status.success() {
        panic!(
            "donsetch build: ld -r failed isolating macOS PDFium:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 2. Archive into `libpdfium_isolated.a`.
    let mut archived = false;
    let mut last_err = String::new();
    for archiver in ["ar", "llvm-ar"] {
        if let Ok(out) = Command::new(archiver)
            .args(["rcs"])
            .arg(&archive_tmp)
            .arg(&isolated_o)
            .output()
        {
            if out.status.success() {
                archived = true;
                break;
            }
            last_err = String::from_utf8_lossy(&out.stderr).into_owned();
        }
    }
    let _ = fs::remove_file(&isolated_o);
    if !archived {
        let _ = fs::remove_file(&archive_tmp);
        panic!("donsetch build: failed to archive macOS libpdfium_isolated.a: {last_err}");
    }

    fs::rename(&archive_tmp, &archive_path).expect("rename libpdfium_isolated.a");
    let _ = fs::write(&stamp_path, stamp);
    true
}

/// The LLVM major version of the lld at `path`, from "LLD 22.1.8 (...)" (a distro
/// prefixes its name: "Debian LLD 18.1.3 (...)").
fn lld_major(path: &Path) -> Option<u32> {
    let out = Command::new(path).arg("--version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut words = text.split_whitespace().skip_while(|word| *word != "LLD");
    words.next()?;
    words.next()?.split('.').next()?.parse().ok()
}

/// True when RUSTFLAGS already names a linker or a `-fuse-ld`, which is the
/// user's decision (this repo's own mold config is one).
fn user_chose_a_linker() -> bool {
    env::var("CARGO_ENCODED_RUSTFLAGS")
        .map(|flags| flags.contains("fuse-ld") || flags.contains("linker="))
        .unwrap_or(false)
}

/// Download one pinned release asset to `dest`, returning whether it landed.
///
/// GitHub's `releases/download` transfer path answers 504 under load while the
/// same asset is healthy through the REST API (measured 2026-11-08: every
/// platform leg of the v5.1.0 release failed on that 504). So: the plain path
/// first, then the authenticated API asset URL. Both land in `dest` and every
/// caller verifies a pinned sha256 afterwards, so the fallback cannot change
/// what a build ends up using.
fn download_release_asset(dest: &Path, url: &str) -> bool {
    let try_curl = |target: &str| {
        Command::new("curl")
            .args([
                "-fSL",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--retry",
                "3",
                "-o",
            ])
            .arg(dest)
            .arg(target)
            .status()
            .map(|s| s.success())
            .unwrap_or_else(|e| panic!("download: failed to spawn curl ({e}) — install curl"))
    };
    if try_curl(url) {
        return true;
    }
    // https://github.com/<owner>/<repo>/releases/download/<tag>/<name>
    let Some(rest) = url.strip_prefix("https://github.com/") else {
        return false;
    };
    let Some(name) = rest.rsplit('/').next() else {
        return false;
    };
    let parts: Vec<&str> = rest.split('/').collect();
    let Some(&tag) = parts.get(4) else {
        return false;
    };
    let (Some(owner), Some(repo)) = (parts.first(), parts.get(1)) else {
        return false;
    };
    // The tag segment is URL-encoded: pdfium-static tags a release
    // `chromium/7809`, and a raw slash in the path answers 404, which then
    // reads as "no such asset" when the asset is right there.
    let tag = tag.replace('/', "%2F");
    let api = Command::new("gh")
        .args([
            "api",
            &format!("repos/{owner}/{repo}/releases/tags/{tag}"),
            "--jq",
            &format!(".assets[]|select(.name==\"{name}\")|.url"),
        ])
        .output();
    let Ok(out) = api else { return false };
    let asset_url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || asset_url.is_empty() {
        eprintln!("download: no API asset URL for {name} ({url})");
        return false;
    }
    eprintln!("download: retrying {name} through the API asset URL");
    Command::new("curl")
        .args([
            "-fSL",
            "--retry",
            "3",
            "-H",
            "Accept: application/octet-stream",
            "-o",
        ])
        .arg(dest)
        .arg(&asset_url)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Download the pinned PDFium release into `vendored` when missing.
///
/// Linux/macOS: static archive from kognitos/pdfium-static.
/// Windows: shared library (DLL + import lib) from bblanchon/pdfium-binaries.
///
/// Fails the build loudly rather than silently proceeding.
fn fetch_pdfium(os: &str, arch: &str, vendored: &Path) {
    let pair = target_pair(os, arch);
    let is_windows = os == "windows";
    let is_android = os == "android";
    let is_shared = is_windows || is_android;

    // Shared library (Windows DLL, Android .so): bblanchon/pdfium-binaries.
    // Static archive (Linux/macOS): kognitos/pdfium-static.
    let (url, tgz_name) = if is_shared {
        let tag = PDFIUM_SHARED_TAG;
        (
            format!(
                "https://github.com/bblanchon/pdfium-binaries/releases/download/{tag}/pdfium-{pair}.tgz"
            ),
            format!("pdfium-{pair}.tgz"),
        )
    } else {
        (
            format!(
                "https://github.com/kognitos/pdfium-static/releases/download/{PDFIUM_STATIC_TAG}/pdfium-{pair}-static.tgz"
            ),
            format!("pdfium-{pair}-static.tgz"),
        )
    };

    let pinned_hash = KNOWN_HASHES
        .iter()
        .find(|(p, _)| *p == pair)
        .map(|(_, h)| *h)
        .unwrap_or_else(|| {
            panic!(
                "pdfium: no pinned sha256 for {pair} — refusing unverified download. \
                Build from source with a vendored pdfium, or add an audited hash to KNOWN_HASHES in build.rs"
            )
        });

    let tgz = vendored.join(&tgz_name);
    let _ = fs::create_dir_all(vendored);

    // Same rule as ONNX: a stale or partial tarball is deleted, never reused.
    let _ = fs::remove_file(&tgz);
    eprintln!("donsetch build: fetching pdfium {pair} from {url}");
    if !download_release_asset(&tgz, &url) {
        panic!("pdfium: download failed for {url}");
    }

    let mut f = fs::File::open(&tgz).expect("pdfium: cannot open downloaded tarball");
    let mut buf = Vec::with_capacity(8 * 1024 * 1024);
    f.read_to_end(&mut buf)
        .expect("pdfium: cannot read tarball");
    let got = sha256_hex(&buf);
    assert_eq!(
        got, pinned_hash,
        "pdfium: sha256 mismatch for {pair} (expected {pinned_hash}, got {got})"
    );

    let status = Command::new("tar")
        .arg("xzf")
        .arg(&tgz)
        .arg("-C")
        .arg(vendored)
        .status()
        .unwrap_or_else(|e| {
            panic!("pdfium: failed to spawn tar ({e}) — install tar: apt install tar")
        });
    if !status.success() {
        panic!("pdfium: tar extraction failed for {tgz:?}");
    }
    let _ = fs::remove_file(&tgz);

    // bblanchon names the Windows import library pdfium.dll.lib, but
    // the MSVC linker (via cargo:rustc-link-lib=dylib=pdfium) looks for
    // pdfium.lib. Rename so the linker finds it.
    if is_windows {
        let old = vendored.join("lib").join("pdfium.dll.lib");
        let new = vendored.join("lib").join("pdfium.lib");
        if old.exists() && !new.exists() {
            let _ = fs::rename(&old, &new);
        }
    }
}

/// Pinned ONNX Runtime tarball info per platform.
/// Source: microsoft/onnxruntime official GitHub releases: v1.24.2 for
/// Linux/Windows (the prebuilt shared library; built against older
/// glibc than the pyke archive relink we used before, GLIBC_2.27 max
/// required vs 2.38, and free of `__isoc23_*`/2.38-only imports, so
/// OCR work on every distro from Ubuntu 18.04 onward), and
/// v1.23.2 for macOS (#316: the last Developer-ID-signed macOS build;
/// 1.24.2+ mac tarballs are ad-hoc signed and raise the minimum to
/// macOS 14, while 1.23.2 asks 13.4). SHA256 pins verified at download.
struct OnnxTarget {
    url: &'static str,
    sha256: &'static str,
    /// Path of the real shared library inside the GitHub release archive.
    inner_lib: &'static str,
    /// Official Microsoft NuGet `.nupkg` carrying the identical signed binary
    /// (`microsoft/onnxruntime` on GitHub returned 404 across CI on 2026-11-18).
    nuget_url: &'static str,
    /// Inclusive byte range (`start-end`) of the raw DEFLATE stream for
    /// `nuget_inner_lib` inside the immutable `.nupkg` (5–11 MB vs 124 MB).
    nuget_range: &'static str,
    /// Entry path inside the `.nupkg` zip if a proxy ignores `Range`.
    nuget_inner_lib: &'static str,
    /// Pinned SHA-256 of the extracted shared library itself (identical across
    /// Microsoft's NuGet `.nupkg` and GitHub release archives).
    lib_sha256: &'static str,
    /// File name we ship it as, next to the binary.
    shared_name: &'static str,
    /// How Microsoft packaged this target's GitHub release.
    archive: OnnxArchive,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OnnxArchive {
    /// `.tgz` (Linux/macOS): a gzip'd tar.
    Tgz,
    /// `.zip` (Windows).
    Zip,
}

/// Return ONNX target info if a prebuilt is available for this platform.
/// Every ONNX target uses runtime dlopen of the official prebuilt: Linux
/// x86_64 and Windows x64 since #298, both macOS arches since #316.
/// Linux aarch64 is deliberately absent (the official aarch64 prebuilt
/// deadlocks in the loader; see the NOTE in the match below).
fn onnx_target_info(os: &str, arch: &str) -> Option<OnnxTarget> {
    const NUGET_1242: &str = "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.24.2/microsoft.ml.onnxruntime.1.24.2.nupkg";
    const NUGET_1232: &str = "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.23.2/microsoft.ml.onnxruntime.1.23.2.nupkg";

    match (os, arch) {
        ("linux", "x86_64") => Some(OnnxTarget {
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.24.2/onnxruntime-linux-x64-1.24.2.tgz",
            sha256: "43725474ba5663642e17684717946693850e2005efbd724ac72da278fead25e6",
            inner_lib: "onnxruntime-linux-x64-1.24.2/lib/libonnxruntime.so.1.24.2",
            nuget_url: NUGET_1242,
            nuget_range: "96401271-104317083",
            nuget_inner_lib: "runtimes/linux-x64/native/libonnxruntime.so",
            lib_sha256: "ffc84d48e845cf0b562ba4ea5ca32aaafc0d4069019fef4f63095b307d0270ad",
            shared_name: "libonnxruntime.so",
            archive: OnnxArchive::Tgz,
        }),
        // Windows x64: the same release, Microsoft's CPU-only build
        // (no DirectML import). Loaded at runtime like the Linux .so
        // (#277, #298); the exe no longer links ONNX statically.
        ("windows", "x86_64") => Some(OnnxTarget {
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.24.2/onnxruntime-win-x64-1.24.2.zip",
            sha256: "8e3e9c826375352e29cb2614fe44f3d7a4b0ff7b8028ad7a456af9d949a7e8b0",
            inner_lib: "onnxruntime-win-x64-1.24.2/lib/onnxruntime.dll",
            nuget_url: NUGET_1242,
            nuget_range: "119169064-124414267",
            nuget_inner_lib: "runtimes/win-x64/native/onnxruntime.dll",
            lib_sha256: "114947d633e6844ce3c4b51ef6678f776628571d08a5763859c61642c8dcca9c",
            shared_name: "onnxruntime.dll",
            archive: OnnxArchive::Zip,
        }),
        // macOS (#316), both arches: Microsoft's last signed mac
        // builds. 1.24.2+ mac tarballs exist but are ad-hoc signed
        // only and raise the minimum to macOS 14; 1.23.2 is the last
        // Developer-ID-signed release and asks 13.4 (verified in
        // review: CMS blob, Microsoft Corporation UBF8T346G9). The
        // crate's api-23 floor serves it, the GetApi table is
        // append-only.
        ("macos", "aarch64") => Some(OnnxTarget {
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.23.2/onnxruntime-osx-arm64-1.23.2.tgz",
            sha256: "b4d513ab2b26f088c66891dbbc1408166708773d7cc4163de7bdca0e9bbb7856",
            inner_lib: "onnxruntime-osx-arm64-1.23.2/lib/libonnxruntime.1.23.2.dylib",
            nuget_url: NUGET_1232,
            nuget_range: "90931007-100752057",
            nuget_inner_lib: "runtimes/osx-arm64/native/libonnxruntime.dylib",
            lib_sha256: "d306d2bc768540766c7ed8a1e0ff05d2870c77a934ebeee4a7bafa1b732ef299",
            shared_name: "libonnxruntime.dylib",
            archive: OnnxArchive::Tgz,
        }),
        ("macos", "x86_64") => Some(OnnxTarget {
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.23.2/onnxruntime-osx-x86_64-1.23.2.tgz",
            sha256: "d10359e16347b57d9959f7e80a225a5b4a66ed7d7e007274a15cae86836485a6",
            inner_lib: "onnxruntime-osx-x86_64-1.23.2/lib/libonnxruntime.1.23.2.dylib",
            nuget_url: NUGET_1232,
            nuget_range: "100752132-112250237",
            nuget_inner_lib: "runtimes/osx-x64/native/libonnxruntime.dylib",
            lib_sha256: "8c9c78de65ea3786f987c0d980e9c1b13a3a5fbc6b3e2965ba05b450e6e4c054",
            shared_name: "libonnxruntime.dylib",
            archive: OnnxArchive::Tgz,
        }),
        // NOTE: onnxruntime-linux-aarch64-1.24.2 exists but dlopen'ing
        // it from this binary deadlocks inside the loader on native
        // aarch64 (proven by the CI payload probe timing out at its
        // exact 15s guard in the v3.4.2 arm64 experiment). Same
        // family as pykeio/ort #579. ARM64 therefore ships without
        // OCR (doctor reports "not compiled"; the honest
        // guard message explains it where relevant).
        _ => None,
    }
}

/// Acquire the pinned ONNX Runtime shared library bytes, trying:
///   1. Official Microsoft NuGet `.nupkg` byte-range slice (5–11 MB DEFLATE),
///   2. Full Microsoft NuGet `.nupkg` zip download if a proxy strips `Range`,
///   3. Official `microsoft/onnxruntime` GitHub Releases archive.
///
/// Every path verifies `info.lib_sha256` on the extracted library.
fn acquire_onnx_lib_bytes(info: &OnnxTarget, vendored: &Path) -> Vec<u8> {
    let slice_path = vendored.join("onnx.nuget.slice");
    let _ = fs::remove_file(&slice_path);

    // 1. Fast byte-range fetch of just the target's compressed ZIP entry from NuGet.
    eprintln!(
        "donsetch build: fetching ONNX Runtime ({}) from {}",
        info.shared_name, info.nuget_url
    );
    let range_ok = Command::new("curl")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--retry",
            "3",
            "-r",
            info.nuget_range,
            "-o",
        ])
        .arg(&slice_path)
        .arg(info.nuget_url)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    if range_ok && let Ok(raw) = fs::read(&slice_path) {
        let _ = fs::remove_file(&slice_path);
        let decoded = if raw.starts_with(b"PK\x03\x04") {
            extract_zip_entry(&raw, info.nuget_inner_lib)
        } else {
            let mut out = Vec::with_capacity(24 * 1024 * 1024);
            flate2::read::DeflateDecoder::new(&raw[..])
                .read_to_end(&mut out)
                .ok()
                .map(|_| out)
        };
        if let Some(entry) = decoded
            && sha256_hex(&entry) == info.lib_sha256
        {
            return entry;
        }
        eprintln!(
            "donsetch build: NuGet range slice did not match expected digest; trying full package"
        );
    }
    let _ = fs::remove_file(&slice_path);

    // 2. Full NuGet `.nupkg` fallback (when an intermediate proxy strips Range).
    let nupkg_path = vendored.join("onnx.nupkg");
    let _ = fs::remove_file(&nupkg_path);
    let full_ok = Command::new("curl")
        .args([
            "-fSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--retry",
            "3",
            "-o",
        ])
        .arg(&nupkg_path)
        .arg(info.nuget_url)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    if full_ok && let Ok(raw) = fs::read(&nupkg_path) {
        let _ = fs::remove_file(&nupkg_path);
        if let Some(entry) = extract_zip_entry(&raw, info.nuget_inner_lib)
            && sha256_hex(&entry) == info.lib_sha256
        {
            return entry;
        }
    }
    let _ = fs::remove_file(&nupkg_path);

    // 3. GitHub Releases fallback (`microsoft/onnxruntime`).
    let tarball = vendored.join(match info.archive {
        OnnxArchive::Tgz => "onnx.tgz",
        OnnxArchive::Zip => "onnx.zip",
    });
    let _ = fs::remove_file(&tarball);
    eprintln!(
        "donsetch build: falling back to GitHub release {}",
        info.url
    );
    if !download_release_asset(&tarball, info.url) {
        panic!(
            "ONNX: download failed from both NuGet ({}) and GitHub ({})",
            info.nuget_url, info.url
        );
    }

    let mut f = fs::File::open(&tarball).expect("ONNX: cannot open tarball");
    let mut buf = Vec::with_capacity(16 * 1024 * 1024);
    f.read_to_end(&mut buf).expect("ONNX: cannot read tarball");
    let _ = fs::remove_file(&tarball);
    let got = sha256_hex(&buf);
    assert_eq!(
        got, info.sha256,
        "ONNX: archive sha256 mismatch (expected {}, got {})",
        info.sha256, got
    );

    match info.archive {
        OnnxArchive::Tgz => extract_tarball_entry(&buf, info.inner_lib),
        OnnxArchive::Zip => extract_zip_entry(&buf, info.inner_lib),
    }
    .unwrap_or_else(|| panic!("ONNX: {} not found in archive", info.inner_lib))
}

/// Download the official ONNX Runtime prebuilt, verify its SHA256, and
/// copy it next to the binary for runtime dlopen. Used on every ONNX
/// target (Linux x86_64 and Windows x64 since #298; both macOS arches
/// since #316): the ort-sys static relink is gone, so builds no longer
/// need a working C toolchain or pay a 110MB static extraction.
fn fetch_onnx_prebuilt(info: OnnxTarget, manifest: &Path) {
    let vendored = manifest.join("vendor").join("onnx");
    let _ = fs::create_dir_all(&vendored);
    let shared_path = vendored.join(info.shared_name);

    // If the shared library already exists, skip the download. The
    // vendored dir is cleaned on `cargo clean`.
    if shared_path.exists() {
        eprintln!(
            "donsetch build: ONNX shared lib already present at {}",
            shared_path.display()
        );
        copy_onnx_shared_lib(&shared_path);
        return;
    }

    let entry = acquire_onnx_lib_bytes(&info, &vendored);
    let got_lib = sha256_hex(&entry);
    assert_eq!(
        got_lib, info.lib_sha256,
        "ONNX: extracted shared lib sha256 mismatch (expected {}, got {})",
        info.lib_sha256, got_lib
    );
    fs::write(&shared_path, &entry).expect("ONNX: cannot write shared lib");

    // 4. Sanity: the file must be a plausible shared library of its
    // platform's format (ELF .so, PE DLL, Mach-O dylib).
    assert!(
        entry.len() > 10 * 1024 * 1024,
        "ONNX: extracted lib is implausibly small ({} bytes)",
        entry.len()
    );
    let magic_ok = match info.shared_name {
        "onnxruntime.dll" => &entry[..2] == b"MZ",
        // Little-endian 64-bit thin Mach-O in practice (`cf fa ed
        // fe`, both macOS dylibs checked); the other byte orders and
        // the fat magics match too rather than failing a valid
        // library over packaging drift.
        "libonnxruntime.dylib" => matches!(
            &entry[..4],
            [0xcf, 0xfa, 0xed, 0xfe]
                | [0xfe, 0xed, 0xfa, 0xcf]
                | [0xce, 0xfa, 0xed, 0xfe]
                | [0xfe, 0xed, 0xfa, 0xce]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0xbe, 0xba, 0xfe, 0xca]
        ),
        _ => &entry[..4] == b"\x7fELF",
    };
    assert!(magic_ok, "ONNX: extracted file is not a shared library");

    // 5. Copy to output directories.
    copy_onnx_shared_lib(&shared_path);
}

/// Extract one entry from a zip archive (Microsoft's Windows release).
fn extract_zip_entry(data: &[u8], wanted: &str) -> Option<Vec<u8>> {
    let cursor = std::io::Cursor::new(data);
    let mut archive = zip::ZipArchive::new(cursor).ok()?;
    let mut file = archive.by_name(wanted).ok()?;
    let mut out = Vec::with_capacity(file.size() as usize);
    file.read_to_end(&mut out).ok()?;
    Some(out)
}

/// Extract one entry from a gzip-compressed tar archive (plain
/// gzip, unlike the removed pyke LZMA2 custom format).
fn extract_tarball_entry(data: &[u8], wanted: &str) -> Option<Vec<u8>> {
    use flate2::read::GzDecoder;
    let mut tar_bytes = Vec::new();
    GzDecoder::new(data).read_to_end(&mut tar_bytes).ok()?;
    extract_tar_entry(&tar_bytes, wanted)
}

/// Copy the ONNX shared library to all locations where the binary
/// and tests can find it at runtime.
fn copy_onnx_shared_lib(shared_path: &Path) {
    let out_dir = env::var("OUT_DIR").expect("no OUT_DIR");
    let out_path = PathBuf::from(&out_dir);
    let profile_dir = out_path
        .ancestors()
        .nth(3)
        .expect("cannot find profile dir from OUT_DIR");
    let dest_name = shared_path.file_name().unwrap();
    for dest in [
        profile_dir.join(dest_name),
        profile_dir.join("deps").join(dest_name),
        profile_dir.join("examples").join(dest_name),
        out_path.join(dest_name),
    ] {
        if !dest.exists() {
            let _ = fs::copy(shared_path, &dest);
        }
    }
}

fn extract_tar_entry(data: &[u8], name: &str) -> Option<Vec<u8>> {
    let mut pos = 0;
    while pos + 512 <= data.len() {
        let header = &data[pos..pos + 512];
        // End-of-archive: two zero blocks.
        if header.iter().all(|&b| b == 0) {
            break;
        }
        // File name: bytes 0-99, null-terminated. Microsoft's macOS
        // tarballs store GNU-style `./`-prefixed member names; the
        // wanted paths are written without them.
        let entry_name = header.split(|&b| b == 0).next().unwrap_or(&[]);
        let entry_name = String::from_utf8_lossy(entry_name);
        let entry_name = entry_name.trim_start_matches("./");
        // File size: bytes 124-135, octal string.
        let size_str = header[124..136]
            .split(|&b| b == 0 || b == b' ')
            .next()
            .unwrap_or(&[]);
        let size_str = std::str::from_utf8(size_str).unwrap_or("");
        let size = usize::from_str_radix(size_str.trim(), 8).unwrap_or(0);
        // Data starts at pos + 512.
        let data_start = pos + 512;
        let data_end = data_start + size;
        if data_end > data.len() {
            break;
        }
        if entry_name == name {
            return Some(data[data_start..data_end].to_vec());
        }
        // Next entry: data padded to 512-byte boundary.
        let padded = (size + 511) & !511;
        pos = data_start + padded;
    }
    None
}

/// Build a shared library from a static archive using the system linker.
/// Only called on Linux x86_64 (see onnx_target_info).
/// Uses --whole-archive + --allow-multiple-definition to handle
/// duplicate protobuf symbols in the ONNX archive, and -z noexecstack
/// to clear the executable stack flag (ONNX assembly objects lack
/// .note.GNU-stack, which defaults to execstack on Linux).
fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(data);
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

// Shared with the crate: see src/display_name.rs. Item position: include!
// cannot expand items inside a function body.
include!("src/display_name.rs");

/// Compile and link a standard Win32 `VS_VERSION_INFO` resource (US-English
/// `040904b0` with `CompanyName`, `OriginalFilename`, `InternalName`,
/// `ProductName`, 4-part `FileVersion`) and an `RT_MANIFEST` (`asInvoker`,
/// Windows 10/11 `supportedOS`, `longPathAware`) into `donsetch.exe` on
/// Windows MSVC builds.
///
/// Shipping complete PE version metadata and a standard execution-level
/// manifest avoids unsigned-stripped-binary heuristics in antivirus scanners.
/// Fails loudly in CI when `rc.exe` / `llvm-rc.exe` is unavailable so a
/// manifest-less binary can never be shipped silently.
fn stamp_version_resource(os: &str, arch: &str) {
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");
    if os != "windows" {
        return;
    }
    let abi = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if abi != "msvc" {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR set by cargo"));
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let major: u16 = env::var("CARGO_PKG_VERSION_MAJOR")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let minor: u16 = env::var("CARGO_PKG_VERSION_MINOR")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let patch: u16 = env::var("CARGO_PKG_VERSION_PATCH")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let ver_comma = format!("{major},{minor},{patch},0");
    let ver_quad = format!("{major}.{minor}.{patch}.0");

    let numeric = format!("{major}.{minor}.{patch}");
    let suffix = version.strip_prefix(&numeric).unwrap_or_default();
    let file_flags = if !suffix.is_empty()
        && (suffix.to_ascii_lowercase().contains("rc")
            || suffix.to_ascii_lowercase().contains("beta")
            || suffix.to_ascii_lowercase().contains("alpha"))
    {
        "0x2L" // VS_FF_PRERELEASE
    } else {
        "0x0L"
    };

    let manifest_arch = match arch {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "x86",
        _ => "*",
    };

    let description = env::var("CARGO_PKG_DESCRIPTION")
        .ok()
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| "Web fetch, search and crawl for AI agents.".to_string());
    let file_desc = format!("{DISPLAY_NAME} - {}", description.trim_end_matches('.'));
    let rc_escape = |s: &str| s.replace('"', "\"\"");
    let xml_escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };

    let manifest = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="{ver_quad}" processorArchitecture="{manifest_arch}" name="DonSeTch.CLI" type="win32"/>
  <description>{}</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>
</assembly>
"#,
        xml_escape(&file_desc)
    );

    let license = env::var("CARGO_PKG_LICENSE")
        .ok()
        .filter(|l| !l.trim().is_empty())
        .unwrap_or_else(|| "AGPL-3.0-only".to_string());
    let copyright = format!("Copyright (c) {DISPLAY_NAME} Contributors ({license})");

    let rc = format!(
        r#"1 VERSIONINFO
FILEVERSION {ver_comma}
PRODUCTVERSION {ver_comma}
FILEFLAGSMASK 0x3fL
FILEFLAGS {file_flags}
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "{company}"
            VALUE "FileDescription", "{file_desc}"
            VALUE "FileVersion", "{ver_quad}"
            VALUE "InternalName", "donsetch"
            VALUE "LegalCopyright", "{copyright}"
            VALUE "OriginalFilename", "donsetch.exe"
            VALUE "ProductName", "{company}"
            VALUE "ProductVersion", "{product_ver}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END

1 24 "donsetch.manifest"
"#,
        company = rc_escape(DISPLAY_NAME),
        file_desc = rc_escape(&file_desc),
        copyright = rc_escape(&copyright),
        product_ver = rc_escape(&version),
    );

    let manifest_path = out_dir.join("donsetch.manifest");
    let rc_path = out_dir.join("donsetch.rc");
    let res_path = out_dir.join("donsetch.res");
    fs::write(&manifest_path, manifest).expect("write donsetch.manifest");
    fs::write(&rc_path, rc).expect("write donsetch.rc");

    let Some(rc_exe) = find_windows_rc(arch) else {
        if env::var_os("CI").is_some() {
            panic!(
                "rc.exe / llvm-rc.exe not found on Windows MSVC CI runner — cannot embed PE version metadata and manifest"
            );
        }
        println!("cargo:warning=rc.exe not found; skipping Windows PE VERSIONINFO and manifest");
        return;
    };

    let status = Command::new(&rc_exe)
        .current_dir(&out_dir)
        .args(["/nologo", "/fo", "donsetch.res", "donsetch.rc"])
        .status()
        .expect("invoke rc.exe");
    assert!(
        status.success() && res_path.is_file(),
        "rc.exe ({}) failed with {status}",
        rc_exe.display()
    );
    // Suppress link.exe's auto-generated manifest so our compiled RT_MANIFEST
    // inside donsetch.res never collides with CVT1100 or emits a sidecar file.
    println!("cargo:rustc-link-arg-bin=donsetch=/MANIFEST:NO");
    println!("cargo:rustc-link-arg-bin=donsetch={}", res_path.display());
}

fn find_windows_rc(arch: &str) -> Option<PathBuf> {
    for candidate in ["rc.exe", "llvm-rc.exe"] {
        if Command::new(candidate)
            .arg("/?")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok()
        {
            return Some(PathBuf::from(candidate));
        }
    }
    let sdk_arch = match arch {
        "aarch64" => "arm64",
        "x86" => "x86",
        _ => "x64",
    };
    let mut kits = Vec::new();
    if let Ok(sdk) = env::var("WindowsSdkDir") {
        kits.push(PathBuf::from(sdk).join("bin"));
    }
    if let Ok(pf86) = env::var("ProgramFiles(x86)") {
        kits.push(PathBuf::from(pf86).join(r"Windows Kits\10\bin"));
    }
    kits.push(PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin"));

    for bin_root in kits {
        if let Some(found) = newest_sdk_rc(&bin_root, sdk_arch) {
            return Some(found);
        }
    }
    None
}

fn newest_sdk_rc(bin_root: &Path, arch: &str) -> Option<PathBuf> {
    let mut versions: Vec<PathBuf> = fs::read_dir(bin_root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    for dir in versions.into_iter().rev() {
        let candidate = dir.join(arch).join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let direct = bin_root.join(arch).join("rc.exe");
    direct.is_file().then_some(direct)
}
