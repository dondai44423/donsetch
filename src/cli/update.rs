//! `donsetch -u` / `donsetch --update` : self-update from GitHub Releases.
//!
//! **No GitHub API** : uses the public releases.atom RSS feed for
//! version detection (served as a regular web page, no rate limits)
//! and direct release-asset URLs for the download. This keeps the
//! update path rate-limit-free even for anonymous, unauthenticated
//! use.
//!
//! Flow:
//!   1. Fetch `releases.atom`, parse the first `<entry><title>` tag.
//!   2. Compare with the current version (semver).
//!   3. A major version prints what it changes and asks first; `--yes`
//!      answers for an unattended run (`confirm_major_update`).
//!   4. Download the platform-correct tarball + SHA256 from
//!      `releases/download/v<tag>/donsetch-{platform}.tar.gz`.
//!   5. Verify SHA256.
//!   6. Extract (flate2 + tar).
//!   7. Replace the binary in place (atomic on Unix, rename-then-
//!      write on Windows). Also replaces pdfium.dll and onnxruntime.dll on Windows.
//!   8. Clean up temp files and old backups.

use std::path::Path;

use crate::DISPLAY_NAME;
use crate::cli;
use crate::cli::download;
use crate::fetch::client::Fetcher;
use crate::paths;
use crate::profile::BrowserProfile;

const REPO: &str = "dondai44423/donsetch";

pub fn help() {
    cli::init();
    cli::print_header(
        &format!("{DISPLAY_NAME} Update"),
        "self-update from GitHub Releases",
    );
    println!();
    println!(
        "  {} {}",
        cli::dim("Usage:"),
        cli::bold("donsetch update [--yes] [--check] [--force]")
    );
    println!(
        "         {}",
        cli::dim("aliases: donsetch -u  ·  donsetch --update")
    );
    println!();
    println!("  Options");
    cli::print_opt(
        "--check, -c",
        "Check whether a newer release is available without downloading",
    );
    cli::print_opt(
        "--force, -f",
        "Re-download and refresh the binary, Bladebro, and sibling runtimes in place",
    );
    cli::print_opt(
        "--yes, -y",
        "Confirm major-version upgrades in unattended scripts",
    );
    println!();
    println!(
        "  {}",
        cli::dim(
            "Downloads over 8 parallel range streams with automatic mirror failover, verifies\n  SHA-256 before unpacking, swaps atomically, and saves a backup for `donsetch rollback`.\n  Running MCP servers keep the old version until restarted; on Windows its files stay\n  beside the binary as `*.old-*` until a later update or rollback deletes them."
        )
    );
    println!();
    cli::print_nav(&[
        ("donsetch rollback", "revert to backup"),
        ("donsetch version", "build identity"),
    ]);
}

pub async fn run(args: &[String]) {
    crate::cli::args::Spec::new(
        "update",
        "donsetch update [--yes] [--check] [--force]",
        &["--yes", "-y", "--check", "-c", "--force", "-f"],
    )
    .reject(&args[2..]);
    let check_only = args[2..].iter().any(|a| a == "--check" || a == "-c");
    let force = args[2..].iter().any(|a| a == "--force" || a == "-f");

    cli::init();
    let current = env!("CARGO_PKG_VERSION");
    let arch_badge = platform_asset_name().unwrap_or(std::env::consts::ARCH);
    cli::print_header(&format!("{DISPLAY_NAME} Update"), arch_badge);
    println!();

    // ── Binary path (canonicalized so symlinks stay intact) ──

    let exe = match std::env::current_exe() {
        Ok(p) => std::fs::canonicalize(&p).unwrap_or(p),
        Err(e) => {
            cli::check_fail("binary path", &e.to_string(), "");
            std::process::exit(1);
        }
    };

    cli::print_kv("installed", &cli::bold(current));
    cli::print_kv("location", &cli::dim(&exe.display().to_string()));

    // ── Fetcher ──────────────────────────────────────────────

    let fetcher = match Fetcher::new(BrowserProfile::host_default()) {
        Ok(f) => f,
        Err(e) => {
            println!();
            cli::check_fail("fetcher init", &e.to_string(), "");
            std::process::exit(1);
        }
    };

    // ── Latest version (atom feed : no API, no rate limits) ──

    let spinner = cli::Spinner::new("Checking GitHub release feed\u{2026}");
    let checked = match fetch_feed(&fetcher).await {
        Ok(body) => check_feed(&body, current),
        Err(e) => Err(e),
    };
    let (latest, offer) = match checked {
        Ok(v) => v,
        Err(e) => {
            spinner.stop();
            println!();
            cli::check_fail(
                "release feed",
                &e,
                "Check your network connection or proxy configuration (`donsetch doctor`).",
            );
            std::process::exit(1);
        }
    };
    spinner.stop();

    match offer {
        Offer::UpToDate if !force => {
            cli::print_kv(
                "latest",
                &format!("{} {}", cli::green(&latest), cli::dim("(up to date)")),
            );
            println!();
            cli::check_pass("up to date", &format!("running latest release v{current}"));
            if !check_only {
                ensure_bladebro_companion().await;
            }
            println!();
            cli::print_footer();
            cli::print_nav(&[
                ("donsetch update --force", "reinstall current"),
                ("donsetch status", "system overview"),
            ]);
            return;
        }
        Offer::Ahead if !force => {
            cli::print_kv("latest", &latest);
            println!();
            cli::check_warn(
                "ahead of release",
                &format!("installed {current} is newer than published {latest}"),
            );
            println!();
            cli::print_footer();
            return;
        }
        Offer::Prerelease if !force => {
            cli::print_kv("latest", &format!("{latest} (prerelease)"));
            println!();
            cli::check_warn(
                "prerelease skipped",
                &format!("staying on stable {current}; pass --force only to reinstall"),
            );
            println!();
            cli::print_footer();
            return;
        }
        _ => {}
    }

    let target_version = match offer {
        Offer::Prerelease if force => current.to_string(),
        _ => latest.clone(),
    };

    if target_version == current {
        cli::print_kv(
            "target",
            &format!(
                "{} {}",
                cli::cyan(&target_version),
                cli::dim("(force refresh)")
            ),
        );
    } else {
        cli::print_kv(
            "available",
            &format!(
                "{} {} {}",
                cli::dim(current),
                cli::crimson("\u{2192}"),
                cli::green(&target_version)
            ),
        );
    }

    if check_only {
        println!();
        cli::check_warn(
            "update available",
            &format!("v{current} -> v{target_version} (run `donsetch update` to install)"),
        );
        println!();
        cli::print_footer();
        return;
    }

    // Acquire the update lock BEFORE cleaning up previous leftovers so a
    // concurrent `donsetch update` never deletes an active updater's workspace.
    let _update_lock = match acquire_update_lock() {
        Ok(f) => f,
        Err(e) => {
            println!();
            cli::check_fail("update lock", &e, "");
            std::process::exit(1);
        }
    };
    cleanup_previous(&exe);

    // ── Major-version guard ──────────────────────────────────
    if is_major_jump(current, &target_version)
        && !confirm_major_update(current, &target_version, args)
    {
        println!("  Update cancelled.");
        std::process::exit(1);
    }

    // ── Platform asset ───────────────────────────────────────

    let asset = match platform_asset_name() {
        Some(a) => a,
        None => {
            println!();
            cli::check_fail(
                "platform",
                &format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
                "Build from source: cargo install --path .",
            );
            std::process::exit(1);
        }
    };

    let tag = format!("v{target_version}");
    let base = format!("https://github.com/{REPO}/releases/download/{tag}");
    let tarball_url = format!("{base}/donsetch-{asset}.tar.gz");
    let sha256_url = format!("{base}/donsetch-{asset}.tar.gz.sha256");
    let asset_label = format!("donsetch-{asset}.tar.gz");

    cli::print_kv("package", &asset_label);
    cli::print_section("Pipeline");

    // ── 1. Checksum manifest first ───────────────────────────

    let sha_spin = cli::Spinner::new("Fetching SHA-256 manifest\u{2026}");
    let sha256_text = match fetcher.fetch(&sha256_url).await {
        Ok(out) if out.status == 200 => String::from_utf8_lossy(&out.body).to_string(),
        Ok(out) => {
            sha_spin.stop();
            cli::check_fail("checksum manifest", &format!("HTTP {}", out.status), "");
            std::process::exit(1);
        }
        Err(e) => {
            sha_spin.stop();
            cli::check_fail("checksum manifest", &e.to_string(), "");
            std::process::exit(1);
        }
    };
    sha_spin.stop();
    let expected = sha256_text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        cli::check_fail(
            "checksum manifest",
            "invalid SHA-256 manifest format",
            "Expected a 64-character hex digest",
        );
        std::process::exit(1);
    }
    let short_expected = format!("{}…{}", &expected[..8], &expected[expected.len() - 8..]);
    cli::check_pass("checksum manifest", &format!("sha256 · {short_expected}"));

    // ── 2. Download tarball (8-lane parallel ConduitBar) ─────

    let sources = vec![
        download::Source::Url {
            label: "GitHub release".into(),
            url: tarball_url.clone(),
        },
        download::Source::GithubAsset {
            repo: REPO.into(),
            tag: tag.clone(),
            name: asset_label.clone(),
        },
    ];
    let routes = download::configured_routes();
    let switched = std::cell::Cell::new(false);
    let bar = std::cell::RefCell::new(cli::ConduitBar::new(&format!(
        "downloading {asset_label}\u{2026}"
    )));
    let mut tarball = match download::download(
        &sources,
        &routes,
        &download::Policy::standard(),
        |p| bar.borrow_mut().update(&p),
        |n| {
            switched.set(true);
            bar.borrow_mut().warn(n);
        },
    )
    .await
    {
        Ok(bytes) => bytes,
        Err(e) => {
            bar.borrow_mut().finish();
            let hint = if e.contains("HTTP 404") {
                format!(
                    "No prebuilt binary for {} {}. Build from source: cargo install --path .",
                    std::env::consts::OS,
                    std::env::consts::ARCH
                )
            } else {
                String::new()
            };
            cli::check_fail("download", &e, &hint);
            std::process::exit(1);
        }
    };
    let mut dl_elapsed = bar.borrow_mut().finish();

    // Bytes spliced from two routes that disagree with the checksum are retried
    // in one uninterrupted pass from the primary source.
    if switched.get() && !expected.is_empty() && sha256_hex(&tarball) != expected {
        cli::check_warn(
            "route splice mismatch",
            "re-downloading in a single pass from primary source",
        );
        let patient = download::Policy {
            min_per_window: 0,
            ..download::Policy::standard()
        };
        let retry_bar = std::cell::RefCell::new(cli::ConduitBar::new(&format!(
            "re-downloading {asset_label}\u{2026}"
        )));
        tarball = match download::download(
            &sources[..1],
            &routes[..1],
            &patient,
            |p| retry_bar.borrow_mut().update(&p),
            |n| retry_bar.borrow_mut().warn(n),
        )
        .await
        {
            Ok(bytes) => bytes,
            Err(e) => {
                retry_bar.borrow_mut().finish();
                cli::check_fail("download", &e, "");
                std::process::exit(1);
            }
        };
        dl_elapsed = retry_bar.borrow_mut().finish();
    }

    let dl_secs = dl_elapsed.as_secs_f64().max(0.001);
    let rate_str = cli::format_bytes((tarball.len() as f64 / dl_secs) as u64);
    cli::check_pass(
        "downloaded",
        &format!(
            "{} in {:.1}s ({rate_str}/s)",
            cli::format_bytes(tarball.len() as u64),
            dl_secs
        ),
    );

    // ── 3. Verify SHA-256 ────────────────────────────────────

    let actual = sha256_hex(&tarball);
    if expected.is_empty() || expected != actual {
        let detail = if expected.is_empty() {
            "empty published digest".to_string()
        } else {
            format!("expected {expected}, got {actual}")
        };
        cli::check_fail("integrity check", "SHA-256 mismatch", &detail);
        std::process::exit(1);
    }
    cli::check_pass("integrity verified", "SHA-256 digest matches release");

    // ── 4. Extract archive ───────────────────────────────────

    let temp_dir = paths::cache_dir().join("update-tmp");
    if let Err(e) = prepare_temp_dir(&temp_dir) {
        cli::check_fail(
            "workspace",
            &e,
            "Check that the DonSeTch cache directory is writable.",
        );
        std::process::exit(1);
    }

    let ex_spin = cli::Spinner::new("Extracting runtime payload\u{2026}");
    let files = match extract_tarball(&tarball, &temp_dir) {
        Ok(f) => f,
        Err(e) => {
            ex_spin.stop();
            cli::check_fail("extract", &e, "");
            let _ = std::fs::remove_dir_all(&temp_dir);
            std::process::exit(1);
        }
    };
    ex_spin.stop();
    cli::check_pass(
        "extracted",
        &format!(
            "{} ({} file{})",
            files.join(", "),
            files.len(),
            if files.len() == 1 { "" } else { "s" }
        ),
    );

    // ── 5. Atomic binary + runtime replacement ───────────────

    match replace_binary(&exe, &temp_dir) {
        Ok(()) => {
            sync_npm_version_stamp(&exe, &target_version);
            clear_macos_quarantine(&exe);
            cli::check_pass(
                "installed in place",
                "backup saved (`donsetch rollback` ready)",
            );
            let bundled_bladebro = files.iter().any(|f| {
                let name = Path::new(f)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(f);
                name == "bladebro" || name == "bladebro.exe"
            });
            if bundled_bladebro {
                cli::check_pass(
                    "bladebro tier 2",
                    "bundled native binary installed beside donsetch",
                );
            } else {
                ensure_bladebro_companion().await;
            }
        }
        Err(e) => {
            let hint = if e.contains("Permission")
                || e.contains("denied")
                || e.contains("access")
                || e.contains("read-only")
            {
                permission_advice(&exe)
            } else {
                String::new()
            };
            cli::check_fail("replace binary", &e, &hint);
            let _ = std::fs::remove_dir_all(&temp_dir);
            std::process::exit(1);
        }
    }

    // ── Clean up & summary ───────────────────────────────────

    let _ = std::fs::remove_dir_all(&temp_dir);
    println!();
    cli::print_footer();
    println!(
        "  {} Updated {current} -> {target_version}",
        cli::icon_pass()
    );
    println!(
        "  {}",
        cli::dim(
            "Restart any running `donsetch mcp` server so active agent sessions pick up the new binary."
        )
    );
}

// ── Helpers ───────────────────────────────────────────────────

/// Ensure the native Bladebro companion is installed after an update (or on an
/// up-to-date `donsetch update` following a v5.6.x → v5.7.0 jump whose older
/// updater skipped the bundled sibling). Non-fatal when offline.
async fn ensure_bladebro_companion() {
    if crate::config::cfg().browser.tier == crate::config::BrowserTier::Off {
        return;
    }
    if crate::fetch::browser::find_installed_binary().is_some() {
        return;
    }
    match crate::fetch::browser::install::install_native(false, true).await {
        Ok(crate::fetch::browser::install::InstallOutcome::Installed { path, tag, .. }) => {
            cli::check_pass(
                "bladebro tier 2",
                &format!("installed native {tag} -> {}", path.display()),
            );
        }
        Ok(crate::fetch::browser::install::InstallOutcome::AlreadyInstalled { .. }) => {}
        Err(e) => {
            cli::check_warn(
                "bladebro tier 2",
                &format!("could not auto-install ({e}); run `donsetch browser install` to retry"),
            );
        }
    }
}

/// Map (OS, ARCH) to the release asset name suffix.
fn platform_asset_name() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("linux-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        ("macos", "x86_64") => Some("darwin-x64"),
        ("macos", "aarch64") => Some("darwin-arm64"),
        ("windows", "x86_64") => Some("win32-x64"),
        // No Windows ARM64 asset is built; run the x64 binary under emulation.
        ("windows", "aarch64") => Some("win32-x64"),
        _ => None,
    }
}

/// The repair advice for a permission failure on the binary's own
/// directory. An npm-installed copy lives under node_modules: sudo-ing
/// a file npm owns is the wrong repair (the next npm operation
/// overwrites it, and the prefix is root-owned on purpose), so those
/// installs are pointed at npm instead.
fn permission_advice(exe: &Path) -> String {
    if exe.to_string_lossy().contains("node_modules") {
        return "Update through npm instead: npm install -g donsetch@latest".to_string();
    }
    #[cfg(unix)]
    return "Try: sudo donsetch -u".to_string();
    #[cfg(windows)]
    return "Try running as administrator".to_string();
    #[cfg(not(any(unix, windows)))]
    return "Check write permissions on the binary's directory".to_string();
}

/// Fetch the releases.atom feed body, for [`check_feed`].
///
/// The atom feed is a regular GitHub web page (not an API call),
/// so it is NOT subject to the 60-req/hour API rate limit.
pub(crate) async fn fetch_feed(fetcher: &Fetcher) -> Result<String, String> {
    let url = format!("https://github.com/{REPO}/releases.atom");
    let out = fetcher.fetch(&url).await.map_err(|e| e.to_string())?;

    if out.status != 200 {
        return Err(format!("HTTP {} from releases feed", out.status));
    }

    Ok(String::from_utf8_lossy(&out.body).into_owned())
}

/// Does `latest` cross a major-version boundary above `current`?
fn is_major_jump(current: &str, latest: &str) -> bool {
    let (Ok(current), Ok(latest)) = (
        semver::Version::parse(current),
        semver::Version::parse(latest),
    ) else {
        return false;
    };
    latest.major > current.major
}

/// The warning a major update must pass before it installs.
///
/// Interactive installs answer a y/N prompt; a non-interactive one must
/// pass `--yes`, so a script cannot cross a major version by accident.
fn confirm_major_update(current: &str, latest: &str, args: &[String]) -> bool {
    use std::io::{IsTerminal, Write};

    println!();
    println!("  {} MAJOR UPDATE: {current} -> {latest}", cli::icon_warn());
    if current.starts_with("4.") && latest.starts_with("5.") {
        println!("  v5 replaces the v4 fetch architecture; this is not a patch:");
        println!("    - the fetch path becomes one binary with V8 in-process: no browser,");
        println!("      no rendering, no tiers. Identity and state are carried and measured;");
        println!("    - `donsetch login` and the session vault are gone. A login wall is");
        println!("      reported, never crossed. Authenticated browsing belongs to a browser");
        println!("      driver (bladebro), not to this fetcher;");
        println!("    - hard sites will answer differently: some v4 fetches become content,");
        println!("      some v4 workarounds become declared walls with evidence;");
        println!("    - v4 state is left in place and ignored by the new engine.");
    } else {
        println!("  A major version changes what the fetch path guarantees and can retire");
        println!("  commands you use. Read the release notes before installing.");
    }
    println!();
    if args.iter().skip(2).any(|a| a == "--yes" || a == "-y") {
        return true;
    }
    if !std::io::stdin().is_terminal() {
        println!("  Not a terminal: re-run with --yes to install this major update.");
        return false;
    }
    print!("  Continue? [y/N] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() {
        return false;
    }
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// What `donsetch update` does for an install offered a release by
/// [`check_feed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Offer {
    /// The offered release is the installed version: nothing to do.
    UpToDate,
    /// The installed version is newer than the offered release:
    /// nothing to do.
    Ahead,
    /// The offered release is a prerelease, newer than the install
    /// when both are semver, and the install is stable: `update` stays
    /// put. From [`check_feed`] this happens only when every entry in
    /// the feed is a prerelease.
    Prerelease,
    /// `update` installs the offered release. Also the verdict when
    /// either version is not semver, outside the `Prerelease` case.
    Newer,
}

/// The release a releases.atom `body` offers an install at `current`,
/// and what `update` does about it. A prerelease install is offered
/// the newest entry, a stable one the newest stable entry, or the
/// newest entry when the feed holds only prereleases (see
/// [`latest_in_feed`]). `update`, `version` and `status` all decide
/// here.
pub(crate) fn check_feed(body: &str, current: &str) -> Result<(String, Offer), String> {
    let latest = latest_in_feed(body, is_prerelease(current))?;
    let offer = offer(current, &latest);
    Ok((latest, offer))
}

/// What `update` does for an install at `current` offered `latest`.
fn offer(current: &str, latest: &str) -> Offer {
    let cur = semver::Version::parse(current).ok();
    let lat = semver::Version::parse(latest).ok();
    match (cur, lat) {
        (Some(c), Some(l)) if c == l => Offer::UpToDate,
        (Some(c), Some(l)) if c > l => Offer::Ahead,
        // The atom feed lists prereleases too. A stable install never
        // moves onto one; a prerelease install (a tester) follows them.
        _ if is_prerelease(latest) && !is_prerelease(current) => Offer::Prerelease,
        _ => Offer::Newer,
    }
}

/// The version a releases.atom body offers an install: its first
/// entry in feed order, skipping prereleases unless
/// `follow_prereleases`. A feed holding nothing but prereleases
/// yields the newest of them, so the caller can name what it is not
/// moving to.
///
/// Uses the `<id>` tag (not `<title>`) because release titles can
/// contain extra text (e.g. "v1.0.0 : Stable Release") that breaks
/// semver parsing. The `<id>` tag always ends with `/v<version>`.
pub(crate) fn latest_in_feed(body: &str, follow_prereleases: bool) -> Result<String, String> {
    let mut newest: Option<String> = None;
    // Everything before the first <entry> is the feed's own header,
    // which has an <id> of its own.
    for entry in body.split("<entry>").skip(1) {
        let entry = entry.split("</entry>").next().unwrap_or(entry);
        // The <id> tag always ends with /v<version> : clean, no
        // extra text.
        let id_tag = entry
            .find("<id>")
            .ok_or_else(|| "could not parse feed: no <id> in an entry".to_string())?;
        let content_start = id_tag + "<id>".len();
        let content_end = entry[content_start..]
            .find("</id>")
            .ok_or_else(|| "could not parse feed: no </id>".to_string())?
            + content_start;
        // <id> looks like: tag:github.com,2008:Repository/123/v1.0.0
        // Extract everything after the last '/'.
        let id_content = entry[content_start..content_end].trim();
        let tag = id_content.rsplit('/').next().unwrap_or(id_content);
        // Strip 'v' prefix (v0.5.0-beta.1 -> 0.5.0-beta.1).
        let version = tag.strip_prefix('v').unwrap_or(tag);
        if follow_prereleases || !is_prerelease(version) {
            return Ok(version.to_string());
        }
        newest.get_or_insert_with(|| version.to_string());
    }
    newest.ok_or_else(|| "no releases found in feed".to_string())
}

/// True when `version` carries a prerelease label (1.2.3-beta.1,
/// 1.2.3-rc.2, ...). The releases.atom feed lists every published
/// release including prereleases, so `-u` has to refuse to move a
/// stable install onto one.
fn is_prerelease(version: &str) -> bool {
    semver::Version::parse(version)
        .map(|v| !v.pre.is_empty())
        .unwrap_or(false)
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(data);
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// Cross-process lock so two `donsetch -u` runs cannot race the
/// shared extract workspace, the staging names, or the `.bak`
/// backups. An OS file lock on `update.lock` under the cache dir:
/// exclusive while the returned file is open, and released by the OS
/// when the holder exits, however it exits. The pid in the file only
/// names the holder in the refusal; a file left behind locks nothing.
fn acquire_update_lock() -> Result<std::fs::File, String> {
    acquire_update_lock_in(&paths::cache_dir())
}

fn acquire_update_lock_in(dir: &Path) -> Result<std::fs::File, String> {
    use std::io::{Read as _, Seek as _, Write as _};
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("cannot create cache dir {}: {e}", dir.display()))?;
    let lock_path = dir.join("update.lock");
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("cannot create update lock {}: {e}", lock_path.display()))?;
    match f.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            // Windows locks the bytes too, so the holder's pid may
            // not be readable there; the refusal stands without it.
            let mut raw = String::new();
            let _ = f.read_to_string(&mut raw);
            return Err(match raw.trim().parse::<u32>() {
                Ok(holder) => {
                    format!("another donsetch update is already running (pid {holder})")
                }
                Err(_) => "another donsetch update is already running".to_string(),
            });
        }
        // A filesystem that cannot lock (some network mounts): the
        // update goes on unserialized, as every update did before
        // this lock existed, rather than being refused for good.
        // Say so loudly: nothing else tells the user that two
        // updates can race here.
        Err(std::fs::TryLockError::Error(cause)) => {
            println!(
                "  {} {}",
                cli::icon_warn(),
                lock_unavailable_note(&lock_path, &cause)
            );
            println!(
                "    continuing without the update lock: a parallel update would not be detected."
            );
        }
    }
    let _ = f.set_len(0);
    let _ = f.rewind();
    let _ = writeln!(f, "{}", std::process::id());
    Ok(f)
}

/// The degraded-path warning line, split out so its wording is pinned
/// by a test without needing a filesystem that cannot lock. The
/// caller prints it and continues.
fn lock_unavailable_note(lock_path: &Path, cause: &std::io::Error) -> String {
    format!(
        "{} cannot be locked on this filesystem ({cause});",
        lock_path.display()
    )
}

/// Wipe and recreate the per-update extract workspace.
///
/// The old `create_dir_all(...).ok()` swallowed an unwritable cache
/// dir: extraction then failed with "unpack ...: No such file or
/// directory", which names neither the cache dir nor the real cause,
/// and the permission hint in `run` never matched. Propagate it.
fn prepare_temp_dir(temp_dir: &Path) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(temp_dir);
    std::fs::create_dir_all(temp_dir)
        .map_err(|e| format!("cannot create update workspace {}: {e}", temp_dir.display()))
}

/// Decompress gzip and extract the tar archive into `dest`.
/// Rejects non-regular/non-directory entries (symlinks, hardlinks, devices) and
/// bounds total decompressed bytes to guard against archive bombs.
fn extract_tarball(data: &[u8], dest: &Path) -> Result<Vec<String>, String> {
    const MAX_UNPACKED_BYTES: u64 = 512 * 1024 * 1024;
    let tar = std::io::Read::take(
        flate2::read::GzDecoder::new(std::io::Cursor::new(data)),
        MAX_UNPACKED_BYTES,
    );
    let mut archive = tar::Archive::new(tar);
    let mut files = Vec::new();

    for entry in archive.entries().map_err(|e| format!("entries: {e}"))? {
        let mut entry = entry.map_err(|e| format!("entry: {e}"))?;
        let path = entry.path().unwrap_or_default().display().to_string();
        let kind = entry.header().entry_type();
        if !matches!(kind, tar::EntryType::Regular | tar::EntryType::Directory) {
            return Err(format!("refusing unsafe archive entry ({kind:?}): {path}"));
        }
        let unpacked = entry
            .unpack_in(dest)
            .map_err(|e| format!("unpack {path}: {e}"))?;
        if !unpacked {
            return Err(format!("refusing unsafe archive path: {path}"));
        }
        files.push(path);
    }

    Ok(files)
}

/// Keep npm's `<binary>.version` stamp in step when `donsetch update` or
/// `donsetch rollback` swaps a binary inside an npm-managed directory.
pub(crate) fn sync_npm_version_stamp(exe: &Path, version: &str) {
    if version.trim().is_empty() {
        return;
    }
    let Some(name) = exe.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    let stamp = exe.with_file_name(format!("{name}.version"));
    if !stamp.exists() {
        return;
    }
    let tmp = exe.with_file_name(format!(".{name}.version.tmp"));
    if std::fs::write(&tmp, format!("{version}\n")).is_ok() {
        let _ = std::fs::rename(&tmp, &stamp);
    }
    let _ = std::fs::remove_file(&tmp);
}

/// Best-effort removal of `com.apple.quarantine` on macOS so Gatekeeper never
/// terminates a freshly unpacked binary or `.dylib` with SIGKILL.
pub(crate) fn clear_macos_quarantine(exe: &Path) {
    #[cfg(target_os = "macos")]
    {
        if let Some(dir) = exe.parent() {
            let _ = std::process::Command::new("xattr")
                .args(["-dr", "com.apple.quarantine"])
                .arg(dir)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = exe;
    }
}

/// Replace the running binary with the extracted one.
///
/// **Unix**: copy the new binary to a temp file in the same
/// directory, then `rename()` : an atomic replace. The running
/// process keeps the old inode open. A backup is saved as
/// `donsetch.bak`.
///
/// **Windows**: the running `.exe` is locked against deletion but
/// CAN be renamed. Rename to `.exe.bak`, write the new `.exe`.
/// Also replaces every `SIBLING_LIBS` file the tarball includes. The
/// `.bak` files always hold the version replaced last; see
/// `displace_backup` for an older one still in use.
#[allow(clippy::needless_borrows_for_generic_args)]
fn replace_binary(exe: &Path, temp_dir: &Path) -> Result<(), String> {
    let binary_name = if cfg!(windows) {
        "donsetch.exe"
    } else {
        "donsetch"
    };
    let new_binary = temp_dir.join(binary_name);

    if !new_binary.exists() {
        return Err(format!(
            "extracted binary not found: {}",
            new_binary.display()
        ));
    }

    let exe_dir = exe
        .parent()
        .ok_or_else(|| "cannot determine binary directory".to_string())?;

    // Borrow as &Path for fs operations : &Path is Copy, so it
    // won't move and won't trigger clippy::needless_borrows.

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        // Copy new binary to a temp file in the same dir (atomic rename target).
        let tmp = exe_dir.join(".donsetch.update.tmp");
        std::fs::copy(&new_binary, &tmp).map_err(|e| file_error("copy", &new_binary, &tmp, &e))?;

        // Set executable permission.
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("chmod {}: {e}", tmp.display()))?;

        // Stage the sibling runtime libs the tarball ships beside
        // the binary (Linux: libonnxruntime.so, which onnx.rs dlopens
        // from the exe dir first) BEFORE anything is renamed, so the
        // one realistic failure here -- disk full on a 22MB copy --
        // leaves the install untouched. Swapping only the binary left
        // the old runtime next to the new build: the .so that needed
        // GLIBC_2.38 stayed put through `-u` after the release that
        // replaced it, so OCR/rerank stayed dead for self-updaters
        // while `doctor` (a presence check) reported it fine. The
        // Windows branch below already does this for pdfium.dll.
        let mut staged_libs: Vec<&str> = Vec::new();
        for name in SIBLING_LIBS {
            let new_lib = temp_dir.join(name);
            if !new_lib.exists() {
                continue;
            }
            let lib_tmp = sibling_tmp(exe_dir, name);
            if let Err(e) = std::fs::copy(&new_lib, &lib_tmp) {
                let _ = std::fs::remove_file(&tmp);
                for staged in &staged_libs {
                    let _ = std::fs::remove_file(sibling_tmp(exe_dir, staged));
                }
                let _ = std::fs::remove_file(&lib_tmp);
                return Err(file_error("copy", &new_lib, &lib_tmp, &e));
            }
            if *name == "bladebro" {
                if let Err(e) =
                    std::fs::set_permissions(&lib_tmp, std::fs::Permissions::from_mode(0o755))
                {
                    let _ = std::fs::remove_file(&tmp);
                    for staged in &staged_libs {
                        let _ = std::fs::remove_file(sibling_tmp(exe_dir, staged));
                    }
                    let _ = std::fs::remove_file(&lib_tmp);
                    return Err(format!("{name}: chmod: {e}"));
                }
                if let Some((installed, bundled)) = bladebro_is_newer(&exe_dir.join(name), &lib_tmp)
                {
                    let _ = std::fs::remove_file(&lib_tmp);
                    println!(
                        "  {} keeping newer bladebro v{installed} (release bundled v{bundled})",
                        cli::icon_pass()
                    );
                    continue;
                }
            }
            staged_libs.push(name);
        }

        // Save backup (copy, not rename : keeps the original in place).
        let bak = exe_dir.join("donsetch.bak");
        let bak_ver = exe_dir.join("donsetch.bak.ver");
        match std::fs::copy(&exe, &bak) {
            // Version metadata for rollback, only for a backup that
            // was written.
            Ok(_) => {
                let _ = std::fs::write(&bak_ver, env!("CARGO_PKG_VERSION"));
            }
            Err(e) => {
                // The atomic replace below is still checked; but if
                // the backup copy failed, rollback will be impossible
                // after the swap : the user must know BEFORE it
                // happens.
                println!(
                    "  {} Warning: backup copy failed ({e}) : rollback will not be possible for this update",
                    cli::icon_warn()
                );
                // What sits at the backup path now is an older
                // binary or a partial copy. Left in place with a
                // version file, rollback would install it while
                // naming this version.
                let _ = std::fs::remove_file(&bak);
                let _ = std::fs::remove_file(&bak_ver);
            }
        }

        // Atomic replace.
        std::fs::rename(&tmp, &exe).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            for staged in &staged_libs {
                let _ = std::fs::remove_file(sibling_tmp(exe_dir, staged));
            }
            file_error("rename", &tmp, exe, &e)
        })?;

        drop_stale_lib_backups(exe_dir, &staged_libs);

        // Swap the staged libs in, same shape as the binary: back up
        // by COPY so a live lib exists at every instant, then one
        // atomic rename. A stale .bak from an earlier update is
        // cleared first so rollback never pairs binary N with lib
        // N-1. The binary is already updated at this point, so a
        // failure here is a warning naming the stale file, not an
        // error that would make `-u` report "already up to date"
        // with no way to refresh the lib.
        for name in staged_libs {
            let lib = exe_dir.join(name);
            let lib_bak = exe_dir.join(format!("{name}.bak"));
            let lib_tmp = sibling_tmp(exe_dir, name);
            let _ = std::fs::remove_file(&lib_bak);
            if lib.exists()
                && let Err(e) = std::fs::copy(&lib, &lib_bak)
            {
                println!(
                    "  {} Warning: could not back up {name} ({e}) : rollback will keep the new one",
                    cli::icon_warn()
                );
            }
            if let Err(e) = std::fs::rename(&lib_tmp, &lib) {
                let _ = std::fs::remove_file(&lib_tmp);
                println!(
                    "  {} Warning: could not replace {name} ({e}) : the previous one is still in use",
                    cli::icon_warn()
                );
            }
        }
    }

    #[cfg(windows)]
    {
        // Stage the sibling DLLs the tarball ships beside the exe
        // BEFORE anything is renamed, so the one realistic failure
        // here -- disk full on a ~20MB copy -- leaves the install
        // untouched. The old rename-then-copy loop ignored every
        // error (`let _ =`): a failed copy left ZERO pdfium.dll next
        // to a freshly swapped exe while `-u` printed "updated in
        // place".
        let mut staged_libs: Vec<&str> = Vec::new();
        for name in SIBLING_LIBS {
            if !temp_dir.join(name).exists() {
                continue;
            }
            if let Err(e) = stage_sibling_dll(exe_dir, temp_dir, name) {
                for staged in &staged_libs {
                    let _ = std::fs::remove_file(sibling_tmp(exe_dir, staged));
                }
                return Err(e);
            }
            if *name == "bladebro.exe"
                && let Some((installed, bundled)) =
                    bladebro_is_newer(&exe_dir.join(name), &temp_dir.join(name))
            {
                let _ = std::fs::remove_file(sibling_tmp(exe_dir, name));
                println!(
                    "  {} keeping newer bladebro v{installed} (release bundled v{bundled})",
                    cli::icon_pass()
                );
                continue;
            }
            staged_libs.push(name);
        }

        let drop_staged = || {
            for staged in &staged_libs {
                let _ = std::fs::remove_file(sibling_tmp(exe_dir, staged));
            }
        };

        // Rename running .exe to .bak (Windows allows renaming a running exe).
        let bak = exe.with_extension("exe.bak");
        let displaced = displace_backup(&bak).inspect_err(|_| drop_staged())?;

        std::fs::rename(&exe, &bak).map_err(|e| {
            restore_backup(displaced.as_deref(), &bak);
            drop_staged();
            file_error("rename", exe, &bak, &e)
        })?;

        std::fs::copy(&new_binary, &exe).map_err(|e| {
            // Restore from backup on failure.
            let _ = std::fs::rename(&bak, &exe);
            restore_backup(displaced.as_deref(), &bak);
            drop_staged();
            file_error("copy", &new_binary, exe, &e)
        })?;

        // Write version metadata for rollback.
        let _ = std::fs::write(exe_dir.join("donsetch.bak.ver"), env!("CARGO_PKG_VERSION"));

        drop_stale_lib_backups(exe_dir, &staged_libs);

        // Land the staged DLLs. A loaded DLL on Windows may be
        // renamed but not written or deleted, so the live one moves
        // aside to `<name>.bak` and the staged file takes its place.
        // The binary is already updated, so a failure here is a
        // warning naming the file -- same contract as the Unix
        // sibling swap above -- never a silent `Ok`.
        for name in staged_libs {
            if let Err(e) = land_sibling_dll(exe_dir, name) {
                println!(
                    "  {} Warning: could not replace {name} ({e})",
                    cli::icon_warn()
                );
            }
        }

        let in_use = sweep_displaced(exe);
        if in_use > 0 {
            println!(
                "  {} {in_use} older file{} still in use by running processes: kept beside the binary, deleted by a later update",
                cli::icon_warn(),
                if in_use == 1 { "" } else { "s" }
            );
        }
    }

    Ok(())
}

/// The message for a copy or rename that failed. Names both files: the
/// OS error ("Access is denied") carries no path.
pub(crate) fn file_error(action: &str, from: &Path, to: &Path, e: &std::io::Error) -> String {
    format!("{action} {} to {}: {e}", from.display(), to.display())
}

/// Frees the backup name `bak` (`<file>.bak`) by renaming what is there
/// to `<file>.old-<pid>-<nanos>`, and returns the new path, `None` when
/// there was no backup. Follow a failed swap with `restore_backup`, a
/// finished one with `sweep_displaced`.
#[cfg(any(windows, test))]
fn displace_backup(bak: &Path) -> Result<Option<std::path::PathBuf>, String> {
    // Renamed, never deleted up front: a server started before the last
    // update still runs from the backup, and Windows refuses to delete
    // or replace a running image but allows renaming it. The name follows
    // the pattern npm/install.js uses for the binaries it moves aside.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let aside = bak.with_extension(format!("old-{}-{nanos}", std::process::id()));
    match std::fs::rename(bak, &aside) {
        Ok(()) => Ok(Some(aside)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(file_error("rename", bak, &aside, &e)),
    }
}

/// Undoes `displace_backup` after a failed swap.
#[cfg(any(windows, test))]
fn restore_backup(displaced: Option<&Path>, bak: &Path) {
    if let Some(aside) = displaced {
        let _ = std::fs::rename(aside, bak);
    }
}

/// Deletes the displaced backups of `exe` and its sibling runtimes, from
/// this update and earlier ones, and returns how many could not be
/// deleted, normally because a process still runs from them. Touches no
/// other file, `.bak` included.
#[cfg(any(windows, test))]
pub(crate) fn sweep_displaced(exe: &Path) -> usize {
    let exe_name = exe.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let is_displaced = |file: &str| {
        let Some((name, suffix)) = file.rsplit_once(".old-") else {
            return false;
        };
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        (name == exe_name || SIBLING_LIBS.contains(&name))
            && suffix
                .split_once('-')
                .is_some_and(|(pid, stamp)| digits(pid) && digits(stamp))
    };
    let Some(Ok(entries)) = exe.parent().map(std::fs::read_dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| entry.file_name().to_str().is_some_and(is_displaced))
        .filter(|entry| std::fs::remove_file(entry.path()).is_err())
        .count()
}

/// Runtime libraries and companion binaries a release tarball may ship beside
/// the binary and the updater must carry across upgrades: native `bladebro`
/// (tier-2 browser companion on every platform), Linux `libonnxruntime.so`,
/// macOS `libonnxruntime.dylib` since #316 (both dlopen'd from the exe dir by
/// onnx.rs), and Windows PDFium, ONNX, and the app-local Visual C++ runtimes.
/// A tarball without one simply stages nothing. Rollback restores the same
/// list so a rolled-back binary never keeps a mismatched sibling.
#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) const SIBLING_LIBS: &[&str] = &["libonnxruntime.so", "bladebro"];

#[cfg(all(unix, target_os = "macos"))]
pub(crate) const SIBLING_LIBS: &[&str] = &["libonnxruntime.dylib", "bladebro"];

#[cfg(windows)]
pub(crate) const SIBLING_LIBS: &[&str] = &[
    "pdfium.dll",
    "onnxruntime.dll",
    "msvcp140.dll",
    "msvcp140_1.dll",
    "vcruntime140.dll",
    "vcruntime140_1.dll",
    "bladebro.exe",
];

fn sibling_tmp(exe_dir: &Path, name: &str) -> std::path::PathBuf {
    exe_dir.join(format!(".{name}.update.tmp"))
}

/// Extract a semver version from `bladebro --version` output
/// (e.g. `"bladebro v4.9.1 (4a44505)\n..."` or `"bladebro 4.8.4"`).
fn parse_bladebro_version(output: &str) -> Option<semver::Version> {
    let first_line = output.lines().next()?;
    for token in first_line.split_whitespace() {
        let candidate = token
            .trim_start_matches('v')
            .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '-');
        if let Ok(ver) = semver::Version::parse(candidate) {
            return Some(ver);
        }
    }
    None
}

/// Run `BLADE_NO_UPDATE_CHECK=1 <path> --version` with a short timeout and
/// return its parsed semver version if available.
fn probe_bladebro_version(path: &Path) -> Option<semver::Version> {
    if !path.is_file() {
        return None;
    }
    let mut child = std::process::Command::new(path)
        .arg("--version")
        .env("BLADE_NO_UPDATE_CHECK", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut stdout = String::new();
                if let Some(mut out) = child.stdout.take() {
                    let _ = std::io::Read::read_to_string(&mut out, &mut stdout);
                }
                return parse_bladebro_version(&stdout);
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// True (`Some((installed, bundled))`) when the already-installed Bladebro
/// companion is strictly newer than the copy bundled in the update tarball, so
/// `donsetch update` never downgrades a user-upgraded Bladebro.
fn bladebro_is_newer(
    live_path: &Path,
    staged_path: &Path,
) -> Option<(semver::Version, semver::Version)> {
    let installed = probe_bladebro_version(live_path)?;
    let bundled = probe_bladebro_version(staged_path)?;
    (installed > bundled).then_some((installed, bundled))
}

/// Stage one sibling runtime from the extract dir beside the exe as
/// `.{name}.update.tmp`. Nothing live is touched: a failure here
/// (disk full, unreadable source) leaves the install exactly as it
/// was. Compiled for the Windows swap and for its unit tests.
#[cfg(any(windows, test))]
fn stage_sibling_dll(exe_dir: &Path, temp_dir: &Path, name: &str) -> Result<(), String> {
    let new_dll = temp_dir.join(name);
    let dll_tmp = sibling_tmp(exe_dir, name);
    if let Err(e) = std::fs::copy(&new_dll, &dll_tmp) {
        let _ = std::fs::remove_file(&dll_tmp);
        return Err(file_error("copy", &new_dll, &dll_tmp, &e));
    }
    Ok(())
}

/// Land a staged sibling runtime: the live file moves aside to
/// `<name>.bak` (a loaded DLL on Windows can be renamed but not
/// written or deleted, so backup-by-rename is the only sequence that
/// works there) and the staged file takes its place. On failure the
/// previous file and its backup are put back, so the exe dir never
/// ends up with zero copies of a runtime the binary needs. On success
/// an older backup stays displaced until `sweep_displaced`.
#[cfg(any(windows, test))]
fn land_sibling_dll(exe_dir: &Path, name: &str) -> Result<(), String> {
    let dll = exe_dir.join(name);
    let dll_bak = exe_dir.join(format!("{name}.bak"));
    let dll_tmp = sibling_tmp(exe_dir, name);
    let displaced = displace_backup(&dll_bak).inspect_err(|_| {
        let _ = std::fs::remove_file(&dll_tmp);
    })?;
    let had_live = dll.exists();
    if had_live && let Err(e) = std::fs::rename(&dll, &dll_bak) {
        restore_backup(displaced.as_deref(), &dll_bak);
        let _ = std::fs::remove_file(&dll_tmp);
        return Err(file_error("rename", &dll, &dll_bak, &e));
    }
    if let Err(e) = std::fs::rename(&dll_tmp, &dll) {
        let _ = std::fs::remove_file(&dll_tmp);
        if had_live {
            let _ = std::fs::rename(&dll_bak, &dll);
        }
        restore_backup(displaced.as_deref(), &dll_bak);
        return Err(file_error("rename", &dll_tmp, &dll, &e));
    }
    Ok(())
}

/// Removes `<name>.bak` for every sibling runtime this update did
/// not stage. The binary backup now holds the version this update
/// replaced, and an unstaged runtime stays as it is beside the new
/// binary, so a backup of it left by an earlier update is older than
/// the binary rollback would restore.
fn drop_stale_lib_backups(exe_dir: &Path, staged: &[&str]) {
    for name in SIBLING_LIBS {
        if !staged.contains(name) {
            let bak = exe_dir.join(format!("{name}.bak"));
            let _ = std::fs::remove_file(&bak);
            // No-op unless the delete failed: a running server has it loaded.
            #[cfg(windows)]
            let _ = displace_backup(&bak);
        }
    }
}

/// Rollback's counterpart to the sibling-lib refresh in
/// `replace_binary`: swap `name` and `name.bak` so the previous
/// binary gets its previous runtime back. With neither a `.bak` nor
/// a stash the last update shipped no lib (or predates this):
/// nothing to do. A stash without a `.bak` is the roll-forward copy
/// of a swap that was interrupted, and is taken as the backup.
///
/// The current lib is stashed by hard link (copy if the filesystem
/// refuses), so `name` exists at every instant and a crash midway
/// costs at most the roll-forward copy.
/// On Windows the hard link is also what allows replacing a loaded DLL.
pub(crate) fn swap_sibling_lib(exe_dir: &Path, name: &str) -> Result<(), String> {
    let cur = exe_dir.join(name);
    let bak = exe_dir.join(format!("{name}.bak"));
    let stash = exe_dir.join(format!(".{name}.rollback.tmp"));
    if !bak.exists() {
        // The stash is written before the backup is renamed away, so
        // a stash with no backup beside it is complete.
        if !stash.exists() {
            return Ok(());
        }
        std::fs::rename(&stash, &bak).map_err(|e| format!("{name}: recover stash: {e}"))?;
    }
    let _ = std::fs::remove_file(&stash);
    let have_cur = cur.exists();
    if have_cur
        && std::fs::hard_link(&cur, &stash).is_err()
        && let Err(e) = std::fs::copy(&cur, &stash)
    {
        return Err(format!("{name}: stash current: {e}"));
    }
    if let Err(e) = std::fs::rename(&bak, &cur) {
        let _ = std::fs::remove_file(&stash);
        return Err(format!("{name}: restore backup: {e}"));
    }
    #[cfg(unix)]
    if name == "bladebro" {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&cur, std::fs::Permissions::from_mode(0o755));
    }
    if have_cur && let Err(e) = std::fs::rename(&stash, &bak) {
        let _ = std::fs::remove_file(&stash);
        return Err(format!("{name}: keep roll-forward: {e}"));
    }
    Ok(())
}

/// Remove temp files from a previous interrupted update.
/// Does NOT remove .bak files : those are managed by replace_binary
/// and needed for rollback. Only cleans up temp artifacts.
fn cleanup_previous(exe: &Path) {
    let exe_dir = exe.parent().unwrap_or_else(|| Path::new("."));

    // Temp download dir.
    let temp_dir = paths::cache_dir().join("update-tmp");
    let _ = std::fs::remove_dir_all(&temp_dir);

    // Staging temps from an interrupted update (half-written binary
    // / lib / DLL).
    let tmp = exe_dir.join(".donsetch.update.tmp");
    let _ = std::fs::remove_file(&tmp);
    for name in SIBLING_LIBS {
        let _ = std::fs::remove_file(sibling_tmp(exe_dir, name));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("donsetch-update-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap_or_default()
    }

    fn bin_name() -> &'static str {
        if cfg!(windows) {
            "donsetch.exe"
        } else {
            "donsetch"
        }
    }

    // A permission failure inside an npm-managed directory gets npm
    // advice, not sudo: sudo-ing a file npm owns breaks the next npm
    // operation, and the package copy is meant to be managed by npm.
    #[test]
    fn permission_advice_points_npm_installs_at_npm() {
        let npm = Path::new("/home/u/.npm-global/lib/node_modules/donsetch/binaries/donsetch");
        assert_eq!(
            permission_advice(npm),
            "Update through npm instead: npm install -g donsetch@latest"
        );
        let plain = Path::new("/usr/local/bin/donsetch");
        assert!(!permission_advice(plain).contains("npm install"));
        #[cfg(unix)]
        assert_eq!(permission_advice(plain), "Try: sudo donsetch -u");
    }

    // A release tarball ships the runtime sibling beside the binary
    // (Linux .so, macOS .dylib, Windows pdfium.dll + onnxruntime.dll),
    // and onnx.rs loads it from the exe dir first. An update that
    // swaps only the binary leaves a stale runtime next to the new
    // build.
    #[test]
    fn replace_binary_refreshes_sibling_runtime_lib() {
        let root = scratch("replace");
        let exe_dir = root.join("bin");
        let temp_dir = root.join("update-tmp");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&temp_dir).unwrap();
        let exe = exe_dir.join(bin_name());
        std::fs::write(&exe, "old-bin").unwrap();
        std::fs::write(temp_dir.join(bin_name()), "new-bin").unwrap();
        for name in SIBLING_LIBS {
            std::fs::write(exe_dir.join(name), format!("old-{name}")).unwrap();
            std::fs::write(temp_dir.join(name), format!("new-{name}")).unwrap();
        }

        replace_binary(&exe, &temp_dir).expect("replace");

        assert_eq!(read(&exe), "new-bin");
        assert_eq!(
            read(&exe_dir.join(format!("{}.bak", bin_name()))),
            "old-bin"
        );
        for name in SIBLING_LIBS {
            assert_eq!(
                read(&exe_dir.join(name)),
                format!("new-{name}"),
                "sibling runtime lib not refreshed: {name}"
            );
            assert_eq!(
                read(&exe_dir.join(format!("{name}.bak"))),
                format!("old-{name}"),
                "previous runtime lib not kept for rollback: {name}"
            );
        }
        {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&exe).unwrap().permissions().mode();
                assert!(
                    mode & 0o111 != 0,
                    "binary lost its executable bit: {mode:o}"
                );
                let bb_mode = std::fs::metadata(exe_dir.join("bladebro"))
                    .unwrap()
                    .permissions()
                    .mode();
                assert!(
                    bb_mode & 0o111 != 0,
                    "bladebro lost its executable bit: {bb_mode:o}"
                );
            }
        }
        #[cfg(unix)]
        for name in SIBLING_LIBS {
            assert!(
                !sibling_tmp(&exe_dir, name).exists(),
                "staging tmp left behind: {name}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    // First install had no lib beside the binary (older release, or
    // the lib lived only in the cache dir): it appears, with no .bak.
    #[test]
    fn replace_binary_installs_lib_that_was_not_there_before() {
        let root = scratch("firstlib");
        let exe_dir = root.join("bin");
        let temp_dir = root.join("update-tmp");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&temp_dir).unwrap();
        let exe = exe_dir.join(bin_name());
        std::fs::write(&exe, "old-bin").unwrap();
        std::fs::write(temp_dir.join(bin_name()), "new-bin").unwrap();
        for name in SIBLING_LIBS {
            std::fs::write(temp_dir.join(name), format!("new-{name}")).unwrap();
        }

        replace_binary(&exe, &temp_dir).expect("replace");

        for name in SIBLING_LIBS {
            assert_eq!(read(&exe_dir.join(name)), format!("new-{name}"), "{name}");
            assert!(
                !exe_dir.join(format!("{name}.bak")).exists(),
                "{name}.bak must not appear when there was no prior lib"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    // A .bak left by an earlier update must not survive: rollback
    // would otherwise pair binary N with lib N-1.
    #[test]
    fn replace_binary_replaces_a_stale_lib_backup() {
        let root = scratch("stalebak");
        let exe_dir = root.join("bin");
        let temp_dir = root.join("update-tmp");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&temp_dir).unwrap();
        let exe = exe_dir.join(bin_name());
        std::fs::write(&exe, "bin-2").unwrap();
        std::fs::write(temp_dir.join(bin_name()), "bin-3").unwrap();
        for name in SIBLING_LIBS {
            std::fs::write(exe_dir.join(name), format!("so-2-{name}")).unwrap();
            std::fs::write(exe_dir.join(format!("{name}.bak")), format!("so-1-{name}")).unwrap();
            std::fs::write(temp_dir.join(name), format!("so-3-{name}")).unwrap();
        }

        replace_binary(&exe, &temp_dir).expect("replace");

        for name in SIBLING_LIBS {
            assert_eq!(read(&exe_dir.join(name)), format!("so-3-{name}"), "{name}");
            assert_eq!(
                read(&exe_dir.join(format!("{name}.bak"))),
                format!("so-2-{name}"),
                "{name}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    // A tarball without the lib (macOS before #316, or a future
    // static build) must leave whatever is beside the binary alone.
    #[test]
    fn replace_binary_leaves_lib_alone_when_tarball_has_none() {
        let root = scratch("nolib");
        let exe_dir = root.join("bin");
        let temp_dir = root.join("update-tmp");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&temp_dir).unwrap();
        let exe = exe_dir.join(bin_name());
        std::fs::write(&exe, "old-bin").unwrap();
        std::fs::write(temp_dir.join(bin_name()), "new-bin").unwrap();
        for name in SIBLING_LIBS {
            std::fs::write(exe_dir.join(name), format!("old-{name}")).unwrap();
        }

        replace_binary(&exe, &temp_dir).expect("replace");

        assert_eq!(read(&exe), "new-bin");
        for name in SIBLING_LIBS {
            assert_eq!(read(&exe_dir.join(name)), format!("old-{name}"), "{name}");
            assert!(
                !exe_dir.join(format!("{name}.bak")).exists(),
                "{name}.bak must not appear when the tarball shipped no lib"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    // An earlier update left `<name>.bak` (lib N-1); this one ships
    // no lib, so the live lib stays N beside the new binary and the
    // binary backup is N. The old lib backup has to go, or rollback
    // swaps lib N-1 in beside binary N.
    #[test]
    fn replace_binary_drops_a_stale_lib_backup_when_the_tarball_has_none() {
        let root = scratch("nolib-stale-bak");
        let exe_dir = root.join("bin");
        let temp_dir = root.join("update-tmp");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&temp_dir).unwrap();
        let exe = exe_dir.join(bin_name());
        std::fs::write(&exe, "bin-n").unwrap();
        std::fs::write(temp_dir.join(bin_name()), "bin-n-plus-1").unwrap();
        for name in SIBLING_LIBS {
            std::fs::write(exe_dir.join(name), format!("lib-n-{name}")).unwrap();
            std::fs::write(
                exe_dir.join(format!("{name}.bak")),
                format!("lib-n-minus-1-{name}"),
            )
            .unwrap();
        }

        replace_binary(&exe, &temp_dir).expect("replace");

        for name in SIBLING_LIBS {
            assert_eq!(read(&exe_dir.join(name)), format!("lib-n-{name}"), "{name}");
            assert!(
                !exe_dir.join(format!("{name}.bak")).exists(),
                "{name}.bak is from an older update than the binary backup"
            );
            // What rollback would do with it: nothing, so the lib
            // that shipped with the restored binary stays.
            swap_sibling_lib(&exe_dir, name).unwrap();
            assert_eq!(read(&exe_dir.join(name)), format!("lib-n-{name}"), "{name}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    // The backup copy can fail (here: the backup path is a
    // directory). The update goes on and says rollback will not be
    // possible; the version file must not then describe a backup
    // that was never written.
    #[cfg(unix)]
    #[test]
    fn a_failed_backup_copy_leaves_no_backup_metadata() {
        let root = scratch("bak-copy-fails");
        let exe_dir = root.join("bin");
        let temp_dir = root.join("update-tmp");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&temp_dir).unwrap();
        let exe = exe_dir.join(bin_name());
        std::fs::write(&exe, "bin-n").unwrap();
        std::fs::write(temp_dir.join(bin_name()), "bin-n-plus-1").unwrap();
        std::fs::create_dir_all(exe_dir.join("donsetch.bak")).unwrap();
        std::fs::write(exe_dir.join("donsetch.bak.ver"), "0.0.1").unwrap();

        replace_binary(&exe, &temp_dir).expect("the update itself succeeds");

        assert_eq!(read(&exe), "bin-n-plus-1");
        assert!(
            !exe_dir.join("donsetch.bak.ver").exists(),
            "no backup was written, so no version may be claimed for one"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    // A rollback killed between restoring the backup and keeping the
    // roll-forward copy leaves that copy in the stash and no `.bak`.
    // The next rollback (the roll forward) has to find it, or the
    // binary goes forward alone.
    #[test]
    fn swap_sibling_lib_recovers_the_roll_forward_copy_of_an_interrupted_swap() {
        let root = scratch("stash-recover");
        std::fs::create_dir_all(&root).unwrap();
        for name in SIBLING_LIBS {
            let stash = root.join(format!(".{name}.rollback.tmp"));
            std::fs::write(root.join(name), format!("restored-{name}")).unwrap();
            std::fs::write(&stash, format!("newer-{name}")).unwrap();

            swap_sibling_lib(&root, name).unwrap();

            assert_eq!(read(&root.join(name)), format!("newer-{name}"), "{name}");
            assert_eq!(
                read(&root.join(format!("{name}.bak"))),
                format!("restored-{name}"),
                "{name}"
            );
            assert!(!stash.exists(), "{name}: the stash is consumed");
        }
        // No stash and no backup is still nothing to do.
        let bare = root.join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        for name in SIBLING_LIBS {
            std::fs::write(bare.join(name), "only").unwrap();
            swap_sibling_lib(&bare, name).unwrap();
            assert_eq!(read(&bare.join(name)), "only");
            assert!(!bare.join(format!("{name}.bak")).exists());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    // Rollback's counterpart: put the previous lib back beside the
    // previous binary. Every name the updater stages has to come
    // back, not just the first one (Windows rolls back pdfium.dll
    // and onnxruntime.dll together).
    #[test]
    fn swap_sibling_lib_round_trips_every_staged_runtime() {
        let root = scratch("swap");
        for name in SIBLING_LIBS {
            std::fs::write(root.join(name), format!("new-{name}")).unwrap();
            std::fs::write(root.join(format!("{name}.bak")), format!("old-{name}")).unwrap();
        }

        for name in SIBLING_LIBS {
            swap_sibling_lib(&root, name).expect("swap");
            assert_eq!(read(&root.join(name)), format!("old-{name}"), "{name}");
            assert_eq!(
                read(&root.join(format!("{name}.bak"))),
                format!("new-{name}"),
                "{name}"
            );
        }

        // No .bak: nothing to do, not an error.
        for name in SIBLING_LIBS {
            std::fs::remove_file(root.join(format!("{name}.bak"))).unwrap();
        }
        for name in SIBLING_LIBS {
            swap_sibling_lib(&root, name).expect("no-op");
            assert_eq!(read(&root.join(name)), format!("old-{name}"), "{name}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    // A rolled-back binary must not keep a newer sibling runtime:
    // update stages every SIBLING_LIBS name, rollback restores every
    // one. This is the Windows asymmetry the 4.3.7 self-audit left.
    #[test]
    fn rollback_restores_every_sibling_lib_the_updater_staged() {
        let root = scratch("rollback-libs");
        let exe_dir = root.join("bin");
        let temp_dir = root.join("update-tmp");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&temp_dir).unwrap();
        std::fs::write(exe_dir.join(bin_name()), "old-bin").unwrap();
        std::fs::write(temp_dir.join(bin_name()), "new-bin").unwrap();
        for name in SIBLING_LIBS {
            std::fs::write(exe_dir.join(name), format!("old-{name}")).unwrap();
            std::fs::write(temp_dir.join(name), format!("new-{name}")).unwrap();
        }

        replace_binary(&exe_dir.join(bin_name()), &temp_dir).expect("replace");

        for name in SIBLING_LIBS {
            assert_eq!(read(&exe_dir.join(name)), format!("new-{name}"), "{name}");
            assert_eq!(
                read(&exe_dir.join(format!("{name}.bak"))),
                format!("old-{name}"),
                "{name}"
            );
        }

        for name in SIBLING_LIBS {
            swap_sibling_lib(&exe_dir, name).expect("rollback lib");
            assert_eq!(
                read(&exe_dir.join(name)),
                format!("old-{name}"),
                "{name} after rollback"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    // The Windows DLL swap used to rename the live dll aside and then
    // `let _ =` the copy of the new one: a failed copy (disk full, AV
    // lock) left ZERO dlls beside the freshly swapped exe while `-u`
    // still printed "updated in place". Staging must be all-or-
    // nothing BEFORE anything live is touched.
    #[test]
    fn sibling_dll_staging_failure_leaves_the_install_untouched() {
        let root = scratch("dll-stagefail");
        let exe_dir = root.join("bin");
        let temp_dir = root.join("update-tmp");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&temp_dir).unwrap();
        let name = "pdfium.dll";
        std::fs::write(exe_dir.join(name), "old-dll").unwrap();
        std::fs::write(exe_dir.join(format!("{name}.bak")), "older-dll").unwrap();
        // A directory where the source file should be: copy fails.
        std::fs::create_dir_all(temp_dir.join(name)).unwrap();

        stage_sibling_dll(&exe_dir, &temp_dir, name).expect_err("staging must fail");
        assert_eq!(read(&exe_dir.join(name)), "old-dll", "live dll was touched");
        assert_eq!(
            read(&exe_dir.join(format!("{name}.bak"))),
            "older-dll",
            "backup was touched"
        );
        assert!(
            !sibling_tmp(&exe_dir, name).exists(),
            "half-written staging tmp left behind"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    // Landing must keep a live dll at every instant and put the old
    // one back if the staged file cannot take its place: the exe dir
    // must never end up with zero copies of a runtime the binary
    // needs.
    #[test]
    fn sibling_dll_land_restores_the_previous_dll_when_the_install_fails() {
        let root = scratch("dll-landfail");
        let exe_dir = root.join("bin");
        std::fs::create_dir_all(&exe_dir).unwrap();
        let name = "onnxruntime.dll";
        std::fs::write(exe_dir.join(name), "old-dll").unwrap();
        // No staged file (an interrupted update): the install rename
        // fails and the old dll must come back, not sit in .bak with
        // nothing at `name`.
        land_sibling_dll(&exe_dir, name).expect_err("install must fail");
        assert_eq!(
            read(&exe_dir.join(name)),
            "old-dll",
            "old dll was not restored"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn sibling_dll_stage_land_swaps_and_keeps_the_backup() {
        let root = scratch("dll-swap");
        let exe_dir = root.join("bin");
        let temp_dir = root.join("update-tmp");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&temp_dir).unwrap();
        let name = "pdfium.dll";
        std::fs::write(exe_dir.join(name), "old-dll").unwrap();
        std::fs::write(temp_dir.join(name), "new-dll").unwrap();

        stage_sibling_dll(&exe_dir, &temp_dir, name).expect("stage");
        land_sibling_dll(&exe_dir, name).expect("land");

        assert_eq!(read(&exe_dir.join(name)), "new-dll");
        assert_eq!(read(&exe_dir.join(format!("{name}.bak"))), "old-dll");
        assert!(!sibling_tmp(&exe_dir, name).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A process running from `path`, standing in for an MCP server
    /// that outlives an update. Windows refuses to delete or overwrite
    /// a running image, whatever its extension; the same applies to a
    /// loaded DLL. Killed on drop.
    #[cfg(windows)]
    pub(crate) struct RunningImage {
        child: std::process::Child,
        pub(crate) image: Vec<u8>,
    }

    #[cfg(windows)]
    impl RunningImage {
        pub(crate) fn start(path: &Path) -> Self {
            let root = std::env::var_os("SystemRoot").expect("SystemRoot");
            let image = std::fs::read(Path::new(&root).join("System32").join("PING.EXE"))
                .expect("read ping");
            std::fs::write(path, &image).expect("write image");
            let child = std::process::Command::new(path)
                .args(["-n", "60", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .spawn()
                .expect("start image");
            assert!(
                std::fs::remove_file(path).is_err(),
                "a running image must refuse deletion, or the test proves nothing"
            );
            Self { child, image }
        }
    }

    #[cfg(windows)]
    impl Drop for RunningImage {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// File names of the displaced backups in `dir`, sorted.
    #[cfg(windows)]
    fn displaced(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.contains(".old-"))
            .collect();
        names.sort();
        names
    }

    // Fails at v3 with "Access is denied" if the old backup is deleted or
    // renamed over instead of displaced; see `displace_backup` for why.
    #[cfg(windows)]
    #[test]
    fn a_second_update_succeeds_while_a_server_runs_from_the_first_backup() {
        let root = scratch("two-updates");
        let exe_dir = root.join("bin");
        let temp_dir = root.join("update-tmp");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&temp_dir).unwrap();
        let exe = exe_dir.join(bin_name());
        let bak = exe_dir.join(format!("{}.bak", bin_name()));
        let dll = "pdfium.dll";
        let server = RunningImage::start(&exe);
        let library = RunningImage::start(&exe_dir.join(dll));

        for version in ["v2", "v3"] {
            std::fs::write(temp_dir.join(bin_name()), version).unwrap();
            std::fs::write(temp_dir.join(dll), format!("dll-{version}")).unwrap();
            replace_binary(&exe, &temp_dir).unwrap_or_else(|e| panic!("{version}: {e}"));
        }

        assert_eq!(read(&exe), "v3");
        assert_eq!(
            read(&bak),
            "v2",
            "rollback must get the version replaced last"
        );
        assert_eq!(read(&exe_dir.join(dll)), "dll-v3");
        assert_eq!(read(&exe_dir.join(format!("{dll}.bak"))), "dll-v2");
        assert_eq!(displaced(&exe_dir).len(), 2, "{:?}", displaced(&exe_dir));

        // Once nothing runs from them, the next update deletes them.
        drop((server, library));
        std::fs::write(temp_dir.join(bin_name()), "v4").unwrap();
        std::fs::write(temp_dir.join(dll), "dll-v4").unwrap();
        replace_binary(&exe, &temp_dir).unwrap();
        assert_eq!((read(&exe), read(&bak)), ("v4".into(), "v3".into()));
        assert_eq!(displaced(&exe_dir), Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&root);
    }

    // Fails if the old backup is deleted before the new binary is in place.
    #[cfg(windows)]
    #[test]
    fn a_failed_binary_swap_puts_the_previous_backup_back() {
        let root = scratch("swap-fail");
        let exe_dir = root.join("bin");
        let temp_dir = root.join("update-tmp");
        std::fs::create_dir_all(&exe_dir).unwrap();
        // A directory where the new binary should be: the copy fails.
        std::fs::create_dir_all(temp_dir.join(bin_name())).unwrap();
        let exe = exe_dir.join(bin_name());
        let bak = exe_dir.join(format!("{}.bak", bin_name()));
        let ver = exe_dir.join("donsetch.bak.ver");
        std::fs::write(&exe, "v2").unwrap();
        std::fs::write(&bak, "v1").unwrap();
        std::fs::write(&ver, "1.0.0").unwrap();

        let err = replace_binary(&exe, &temp_dir).expect_err("the copy must fail");

        for file in [temp_dir.join(bin_name()), exe.clone()] {
            assert!(
                err.contains(&file.display().to_string()),
                "{} not named: {err}",
                file.display()
            );
        }

        assert_eq!((read(&exe), read(&bak)), ("v2".into(), "v1".into()));
        assert_eq!(read(&ver), "1.0.0");
        assert_eq!(displaced(&exe_dir), Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_dll_landing_puts_the_previous_backup_back() {
        let dir = scratch("dll-landfail-bak");
        let name = "pdfium.dll";
        let bak = dir.join(format!("{name}.bak"));
        std::fs::write(dir.join(name), "dll-2").unwrap();
        std::fs::write(&bak, "dll-1").unwrap();

        // Nothing staged, so the install rename fails.
        land_sibling_dll(&dir, name).expect_err("install must fail");

        assert_eq!(read(&dir.join(name)), "dll-2");
        assert_eq!(read(&bak), "dll-1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_sweep_deletes_displaced_backups_and_nothing_else() {
        let dir = scratch("sweep");
        let lib = SIBLING_LIBS[0];
        let exe = dir.join(bin_name());
        let gone = [
            format!("{}.old-12-345", bin_name()),
            format!("{lib}.old-12-345"),
        ];
        let kept = [
            bin_name().to_string(),
            format!("{}.bak", bin_name()),
            format!("{}.bak.held", bin_name()),
            format!("{}.old", bin_name()),
            format!("{}.old-copy", bin_name()),
            format!("{}.old-12-mine", bin_name()),
            format!("{lib}.bak"),
            "notes.txt.old-12-345".to_string(),
        ];
        for name in gone.iter().chain(&kept) {
            std::fs::write(dir.join(name), "x").unwrap();
        }

        assert_eq!(sweep_displaced(&exe), 0);

        for name in &gone {
            assert!(!dir.join(name).exists(), "{name} left behind");
        }
        for name in &kept {
            assert!(dir.join(name).exists(), "{name} deleted");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // The rollback process has its own runtime DLLs loaded, so the live
    // file is in use every time. Replacing it works only because the
    // stash is a second hard link to it.
    #[cfg(windows)]
    #[test]
    fn swap_sibling_lib_restores_a_dll_whose_current_copy_is_loaded() {
        let dir = scratch("swap-loaded");
        let name = "vcruntime140.dll";
        let library = RunningImage::start(&dir.join(name));
        std::fs::write(dir.join(format!("{name}.bak")), "old-dll").unwrap();

        swap_sibling_lib(&dir, name).expect("restore");

        assert_eq!(read(&dir.join(name)), "old-dll");
        assert_eq!(
            std::fs::read(dir.join(format!("{name}.bak"))).unwrap(),
            library.image,
            "roll-forward copy"
        );
        drop(library);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A releases.atom body listing `tags` in feed order.
    pub(crate) fn feed(tags: &[&str]) -> String {
        let entries: String = tags
            .iter()
            .map(|t| {
                format!(
                    "<entry><id>tag:github.com,2008:Repository/1/{t}</id><title>{t} : notes</title></entry>"
                )
            })
            .collect();
        format!("<?xml version=\"1.0\"?><feed><id>tag:github.com,2008:feed</id>{entries}</feed>")
    }

    // The feed is in publish order, prereleases included. With one on
    // top, a stable install has to find the newest stable below it,
    // or it stops receiving updates until a stable release is
    // published after that prerelease.
    #[test]
    fn a_stable_install_looks_past_a_prerelease_to_the_newest_stable() {
        let body = feed(&["v4.5.0-beta.1", "v4.4.0", "v4.3.7"]);
        assert_eq!(latest_in_feed(&body, false).as_deref(), Ok("4.4.0"));
        let body = feed(&["v4.5.0-rc.2", "v4.5.0-rc.1", "v4.4.1", "v4.4.0"]);
        assert_eq!(latest_in_feed(&body, false).as_deref(), Ok("4.4.1"));
    }

    #[test]
    fn a_prerelease_install_follows_the_newest_entry() {
        let body = feed(&["v4.5.0-beta.1", "v4.4.0", "v4.3.7"]);
        assert_eq!(latest_in_feed(&body, true).as_deref(), Ok("4.5.0-beta.1"));
        // No prerelease on top: both kinds of install see the same.
        let body = feed(&["v4.4.0", "v4.4.0-rc.1", "v4.3.7"]);
        assert_eq!(latest_in_feed(&body, true).as_deref(), Ok("4.4.0"));
        assert_eq!(latest_in_feed(&body, false).as_deref(), Ok("4.4.0"));
    }

    // Nothing stable to offer: the newest entry is still named, so
    // the caller can say which prerelease it is not moving to.
    #[test]
    fn a_feed_of_only_prereleases_names_the_newest_one() {
        let body = feed(&["v5.0.0-beta.2", "v5.0.0-beta.1"]);
        assert_eq!(latest_in_feed(&body, false).as_deref(), Ok("5.0.0-beta.2"));
    }

    // `update`, `version` and `status` all take their verdict from
    // check_feed, so these are what each of the three reports.
    #[test]
    fn a_stable_install_is_offered_the_newest_stable_release() {
        let body = feed(&["v5.1.0-beta.1", "v5.0.0", "v4.10.5"]);
        assert_eq!(
            check_feed(&body, "5.0.0"),
            Ok(("5.0.0".to_string(), Offer::UpToDate))
        );
        assert_eq!(
            check_feed(&body, "4.10.5"),
            Ok(("5.0.0".to_string(), Offer::Newer))
        );
        let body = feed(&["v5.1.0-beta.1", "v5.0.1", "v5.0.0"]);
        assert_eq!(
            check_feed(&body, "5.0.0"),
            Ok(("5.0.1".to_string(), Offer::Newer))
        );
        // Nothing stable listed: the newest prerelease is named, and
        // the install stays put.
        let body = feed(&["v5.1.0-beta.2", "v5.1.0-beta.1"]);
        assert_eq!(
            check_feed(&body, "5.0.0"),
            Ok(("5.1.0-beta.2".to_string(), Offer::Prerelease))
        );
    }

    #[test]
    fn a_prerelease_install_is_offered_the_newest_entry() {
        let body = feed(&["v5.1.0-beta.1", "v5.0.0", "v4.10.5"]);
        assert_eq!(
            check_feed(&body, "5.0.0-beta.1"),
            Ok(("5.1.0-beta.1".to_string(), Offer::Newer))
        );
        assert_eq!(
            check_feed(&body, "5.1.0-beta.1"),
            Ok(("5.1.0-beta.1".to_string(), Offer::UpToDate))
        );
        assert_eq!(
            check_feed(&body, "5.2.0-beta.1"),
            Ok(("5.1.0-beta.1".to_string(), Offer::Ahead))
        );
    }

    #[test]
    fn a_version_that_is_not_semver_is_offered_the_release() {
        assert_eq!(offer("dev", "5.0.0"), Offer::Newer);
        assert_eq!(offer("5.0.0", "nightly"), Offer::Newer);
    }

    #[test]
    fn a_feed_without_a_usable_entry_is_an_error() {
        let empty = "<?xml version=\"1.0\"?><feed><id>tag:github.com,2008:feed</id></feed>";
        assert!(
            latest_in_feed(empty, false)
                .unwrap_err()
                .contains("no releases")
        );
        let no_id = "<feed><entry><title>v4.4.0</title></entry></feed>";
        assert!(latest_in_feed(no_id, false).is_err());
    }

    // The releases.atom feed lists prereleases. A stable install must
    // not land on one; a prerelease install may follow them.
    #[test]
    fn prerelease_versions_are_detected() {
        assert!(is_prerelease("4.4.0-beta.1"));
        assert!(is_prerelease("4.4.0-rc.2"));
        assert!(is_prerelease("1.0.0-alpha"));
        assert!(!is_prerelease("4.3.7"));
        assert!(!is_prerelease("4.4.0"));
        assert!(!is_prerelease("not-a-version"));
    }

    // `create_dir_all(...).ok()` used to swallow a workspace that
    // cannot be created (unwritable cache dir, cache path pointing at
    // a file): extraction then failed with "unpack ...: No such file
    // or directory" and the real cause never reached the user. Red
    // proof: this call must return Err naming the workspace, not Ok.
    #[test]
    fn an_uncreatable_update_workspace_reports_the_real_cause() {
        let root = scratch("noworkspace");
        // A regular file where a directory must go: create_dir_all
        // cannot succeed, same failure class as an unwritable cache.
        let blocker = root.join("cache-is-a-file");
        std::fs::write(&blocker, "not a directory").unwrap();
        let temp_dir = blocker.join("update-tmp");

        let err =
            prepare_temp_dir(&temp_dir).expect_err("must fail, not create a phantom workspace");
        assert!(
            err.contains("cannot create update workspace"),
            "error must say the workspace could not be created: {err}"
        );
        assert!(
            err.contains("update-tmp"),
            "error must name the workspace path: {err}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    // The happy path: prepare_temp_dir wipes a previous extract and
    // leaves a usable empty workspace.
    #[test]
    fn prepare_temp_dir_recreates_a_stale_workspace() {
        let root = scratch("stalews");
        let temp_dir = root.join("update-tmp");
        std::fs::create_dir_all(&temp_dir).unwrap();
        std::fs::write(temp_dir.join("leftover.bin"), "stale").unwrap();

        prepare_temp_dir(&temp_dir).expect("create");
        assert!(temp_dir.is_dir());
        assert!(
            !temp_dir.join("leftover.bin").exists(),
            "stale extract must be wiped"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    // The lock is held by whoever holds it, for as long as they do:
    // a second taker is refused while the first is alive, and gets
    // it once the first lets go.
    #[test]
    fn the_update_lock_is_held_by_one_holder_at_a_time() {
        let dir = scratch("lock-exclusive");
        let first = acquire_update_lock_in(&dir).expect("free lock");
        let err = acquire_update_lock_in(&dir).expect_err("held lock");
        assert!(err.contains("already running"), "{err}");
        // Unix can read the label through the lock; Windows locks
        // the bytes as well.
        #[cfg(unix)]
        assert!(err.contains(&std::process::id().to_string()), "{err}");
        drop(first);
        let again = acquire_update_lock_in(&dir).expect("released lock");
        drop(again);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // The file outlives every update. What it says is a label: a pid
    // that now belongs to some other live process (here the parent,
    // which is alive and holds nothing), a pid that is gone, or
    // garbage must not refuse an update nobody is running.
    #[test]
    fn a_lock_file_left_behind_does_not_block_whatever_it_names() {
        let dir = scratch("lock-leftover");
        std::fs::create_dir_all(&dir).unwrap();
        let lock_path = dir.join("update.lock");
        #[cfg(unix)]
        let alive = unsafe { libc::getppid() } as u32;
        #[cfg(not(unix))]
        let alive = 4u32; // the System process
        for left in [
            format!("{alive}\n"),
            "4294967294\n".into(),
            "not a pid".into(),
        ] {
            std::fs::write(&lock_path, &left).unwrap();
            let held = acquire_update_lock_in(&dir)
                .unwrap_or_else(|e| panic!("leftover {left:?} refused: {e}"));
            drop(held);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // The degraded path (a filesystem that cannot lock) cannot be
    // produced in a test, so what is pinned here is the note the
    // warning prints, built from the io error the attempt returned.
    // The end-to-end behavior carries a live receipt instead.
    #[test]
    fn a_filesystem_that_cannot_lock_gets_a_named_note() {
        let lock_path = std::path::Path::new("/cache/update.lock");
        let cause = std::io::Error::from_raw_os_error(37); // ENOLCK on Linux; any io error works
        let note = lock_unavailable_note(lock_path, &cause);
        assert!(note.contains("update.lock"), "{note}");
        assert!(note.contains("cannot be locked"), "{note}");
        assert!(note.contains(&cause.to_string()), "{note}");
        assert!(note.ends_with(';'), "{note}");
    }

    #[test]
    fn sync_npm_version_stamp_updates_only_existing_stamps() {
        let dir = scratch("npm-stamp-sync");
        let exe = dir.join(bin_name());
        std::fs::write(&exe, "bin").unwrap();
        let stamp = dir.join(format!("{}.version", bin_name()));

        // Standalone installs without a `.version` file do not sprout one.
        sync_npm_version_stamp(&exe, "5.5.5");
        assert!(!stamp.exists());

        // npm-managed installs update their stamp atomically.
        std::fs::write(&stamp, "5.5.4\n").unwrap();
        sync_npm_version_stamp(&exe, "5.5.5");
        assert_eq!(read(&stamp).trim(), "5.5.5");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod major_guard_tests {
    use super::{confirm_major_update, is_major_jump};

    #[test]
    fn a_major_jump_is_only_a_major_jump() {
        assert!(is_major_jump("4.9.0", "5.0.0"));
        assert!(is_major_jump("5.0.0", "6.0.0"));
        assert!(!is_major_jump("5.0.0", "5.1.0"));
        assert!(!is_major_jump("5.1.0", "5.0.0"));
        assert!(!is_major_jump("not-semver", "5.0.0"));
    }

    #[test]
    fn a_major_update_needs_yes_when_nobody_is_watching() {
        let args: Vec<String> = ["donsetch", "update", "--yes"].map(String::from).to_vec();
        assert!(confirm_major_update("4.9.0", "5.0.0", &args));
        let no_args: Vec<String> = ["donsetch", "update"].map(String::from).to_vec();
        // Unit tests run without a terminal: the prompt is refused.
        assert!(!confirm_major_update("4.9.0", "5.0.0", &no_args));
    }

    #[test]
    fn parse_bladebro_version_handles_real_and_short_banners() {
        let banner = "bladebro v4.9.1 (4a44505-dirty)\n  platform: Linux (x86_64)\n";
        assert_eq!(
            super::parse_bladebro_version(banner),
            Some(semver::Version::new(4, 9, 1))
        );
        assert_eq!(
            super::parse_bladebro_version("bladebro 4.8.4\n"),
            Some(semver::Version::new(4, 8, 4))
        );
        assert_eq!(super::parse_bladebro_version("not a version"), None);
    }

    #[cfg(unix)]
    #[test]
    fn bladebro_is_newer_prevents_downgrading_user_upgraded_binary() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("donsetch-bb-ver-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let make = |name: &str, out: &str| {
            let p = dir.join(name);
            std::fs::write(&p, format!("#!/bin/sh\necho '{out}'\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let live = make("live", "bladebro v4.9.1 (4a44505)");
        let older = make("older", "bladebro v4.8.4 (1234567)");
        let same = make("same", "bladebro v4.9.1 (4a44505)");
        let newer = make("newer", "bladebro v4.10.0 (9999999)");

        assert_eq!(
            super::bladebro_is_newer(&live, &older),
            Some((semver::Version::new(4, 9, 1), semver::Version::new(4, 8, 4)))
        );
        assert_eq!(super::bladebro_is_newer(&live, &same), None);
        assert_eq!(super::bladebro_is_newer(&live, &newer), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_tarball_rejects_symlink_entries() {
        use flate2::Compression;
        use flate2::write::GzEncoder;
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        {
            let mut builder = tar::Builder::new(&mut gz);
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_cksum();
            builder
                .append_link(&mut header, "donsetch", "/etc/passwd")
                .unwrap();
            builder.finish().unwrap();
        }
        let archive_bytes = gz.finish().unwrap();
        let dir = std::env::temp_dir().join(format!("donsetch-tar-sym-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let err = super::extract_tarball(&archive_bytes, &dir).unwrap_err();
        assert!(err.contains("refusing unsafe archive entry"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
