//! Automatic, SHA-256-verified installation of the native Bladebro companion
//! binary (`dondai44423/bladebro`) for tier-2 rendering.
//!
//! New release tarballs bundle `bladebro` / `bladebro.exe` beside `donsetch`
//! directly (so npm, direct archive, Docker, and `5.7.0+` self-updates land it
//! in a single download). This module covers every path where the companion is
//! not yet present beside `donsetch` — especially existing `v5.6.x → v5.7.0`
//! self-updaters, `cargo install` / source builds, and explicit refreshes via
//! `donsetch browser install`.
//!
//! Safety invariants:
//! - Never writes to stdout when `verbose == false` (MCP stdio safe).
//! - Always downloads `<asset>.sha256` first, verifies SHA-256 before touching
//!   the destination, and lands via same-directory temp + atomic rename.
//! - Prefers `<exe_dir>` when writable; falls back to `<cache_dir>/bin/`
//!   (outside `<cache_dir>/browser/` so `donsetch browser reset` never deletes
//!   the binary).
//! - Serializes concurrent installs both in-process (`tokio::sync::Mutex`) and
//!   across processes (OS lock file `<cache_dir>/bin/bladebro.install.lock`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::cli;
use crate::cli::download;
use crate::config::BrowserTier;

/// Upstream GitHub repository publishing standalone native Bladebro binaries.
pub const BLADEBRO_REPO: &str = "dondai44423/bladebro";

/// Verified native Bladebro release bundled by CI and used as the fallback tag
/// when `releases.atom` cannot be reached.
pub const PINNED_TAG: &str = "v4.9.1";

/// Minimum cooldown after a failed background auto-install attempt so repeated
/// fetches on an offline machine never stall trying GitHub over and over.
const AUTO_RETRY_BACKOFF: Duration = Duration::from_secs(600);

static PROBE_SEQ: AtomicU64 = AtomicU64::new(0);
static INSTALL_MUTEX: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
static LAST_AUTO_FAILURE: Mutex<Option<Instant>> = Mutex::new(None);

/// Outcome of a `install_native` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOutcome {
    /// A freshly downloaded and SHA-256-verified binary was landed on disk.
    Installed {
        path: PathBuf,
        tag: String,
        bytes: u64,
        sha256: String,
    },
    /// A usable Bladebro binary was already installed and `force` was false.
    AlreadyInstalled { path: PathBuf },
}

impl InstallOutcome {
    pub fn path(&self) -> &Path {
        match self {
            InstallOutcome::Installed { path, .. } | InstallOutcome::AlreadyInstalled { path } => {
                path
            }
        }
    }
}

/// Map the host `(OS, ARCH)` to `(release_asset_name, installed_binary_name)`.
pub fn platform_asset() -> Option<(&'static str, &'static str)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some(("bladebro-linux-x64", "bladebro")),
        ("linux", "aarch64") => Some(("bladebro-linux-arm64", "bladebro")),
        ("macos", "aarch64") => Some(("bladebro-darwin-arm64", "bladebro")),
        ("macos", "x86_64") => Some(("bladebro-darwin-x64", "bladebro")),
        // Windows ARM64 runs the x64 binary under emulation, matching donsetch.
        ("windows", "x86_64" | "aarch64") => Some(("bladebro-windows-x64.exe", "bladebro.exe")),
        _ => None,
    }
}

/// DonSeTch-managed fallback binary directory (`<cache_dir>/bin`), kept outside
/// `<cache_dir>/browser/` so `donsetch browser reset` never removes the binary.
pub fn managed_bin_dir() -> PathBuf {
    crate::paths::cache_dir().join("bin")
}

/// Optional test/operator override directory for landing the native binary.
pub(super) fn install_dir_override() -> Option<PathBuf> {
    std::env::var_os("DONSETCH_BLADEBRO_INSTALL_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn custom_releases_base() -> Option<String> {
    std::env::var("DONSETCH_BLADEBRO_RELEASES_BASE")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn env_truthy(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

/// Determine where `install_native` should land `binary_name`:
/// 1. `DONSETCH_BLADEBRO_INSTALL_DIR` when explicitly set;
/// 2. `<exe_dir>` beside `donsetch` when that directory is writable;
/// 3. `<cache_dir>/bin/` otherwise (e.g., `/usr/local/bin` or read-only npm prefix).
pub fn target_path() -> Result<PathBuf, String> {
    let (_, binary_name) = platform_asset().ok_or_else(|| {
        format!(
            "no prebuilt native Bladebro binary for {} {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        )
    })?;
    if let Some(dir) = install_dir_override() {
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        return Ok(dir.join(binary_name));
    }
    if let Ok(exe) = std::env::current_exe() {
        let canonical = std::fs::canonicalize(&exe).unwrap_or(exe);
        if let Some(exe_dir) = canonical.parent()
            && dir_is_writable(exe_dir)
        {
            return Ok(exe_dir.join(binary_name));
        }
    }
    let dir = managed_bin_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    Ok(dir.join(binary_name))
}

fn dir_is_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let seq = PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let probe = dir.join(format!(".bladebro.probe.{}.{seq}", std::process::id()));
    let created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe);
    match created {
        Ok(file) => {
            drop(file);
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Download and install native Bladebro (SHA-256 verified, atomic replace).
///
/// When `verbose` is true, renders interactive progress lines matching
/// `donsetch update`; when false, writes nothing to stdout so MCP stdio
/// callers stay clean.
pub async fn install_native(force: bool, verbose: bool) -> Result<InstallOutcome, String> {
    let (asset, _binary_name) = platform_asset().ok_or_else(|| {
        format!(
            "no prebuilt native Bladebro binary for {} {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        )
    })?;
    let target = target_path()?;
    let custom_dir = install_dir_override().is_some();

    if !force && let Some(existing) = existing_for_install(&target, custom_dir) {
        return Ok(InstallOutcome::AlreadyInstalled { path: existing });
    }

    let _in_proc = INSTALL_MUTEX
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    let _cross_proc = acquire_install_lock_async(&target).await;

    // Another worker or donsetch process may have completed the install while
    // we waited on the lock.
    if !force && let Some(existing) = existing_for_install(&target, custom_dir) {
        super::refresh_tier();
        return Ok(InstallOutcome::AlreadyInstalled { path: existing });
    }

    let custom_base = match custom_releases_base() {
        Some(raw) => Some(validate_base_url(&raw)?),
        None => None,
    };
    let tag = resolve_tag(custom_base.as_deref()).await;

    let (bin_url, sha_url) = match custom_base.as_deref() {
        Some(base) => (
            format!("{base}/{tag}/{asset}"),
            format!("{base}/{tag}/{asset}.sha256"),
        ),
        None => (
            format!("https://github.com/{BLADEBRO_REPO}/releases/download/{tag}/{asset}"),
            format!("https://github.com/{BLADEBRO_REPO}/releases/download/{tag}/{asset}.sha256"),
        ),
    };

    let routes = if custom_base.is_some() {
        vec![download::Route {
            label: "direct".into(),
            proxy: None,
            from_environment: false,
        }]
    } else {
        download::configured_routes()
    };

    // 1. Fetch and validate the published SHA-256 digest first (failing over
    // across configured routes, matching the binary download path).
    let sha_spin = verbose.then(|| cli::Spinner::new("Fetching Bladebro SHA-256 manifest\u{2026}"));
    let sha_text = fetch_text_any(&sha_url, &routes, Duration::from_secs(15)).await;
    if let Some(spin) = sha_spin {
        spin.stop();
    }
    let sha_text = sha_text.map_err(|e| format!("checksum manifest ({tag}): {e}"))?;
    let expected = parse_sha256_manifest(&sha_text)?;
    if verbose {
        let short = format!("{}…{}", &expected[..8], &expected[expected.len() - 8..]);
        cli::check_pass("bladebro checksum", &format!("{tag} · sha256 {short}"));
    }

    // 2. Download the standalone native binary (parallel ranges + failover).
    let mut sources = vec![download::Source::Url {
        label: "Bladebro release".into(),
        url: bin_url,
    }];
    if custom_base.is_none() {
        sources.push(download::Source::GithubAsset {
            repo: BLADEBRO_REPO.into(),
            tag: tag.clone(),
            name: asset.into(),
        });
    }
    let policy = download::Policy {
        overall: Duration::from_secs(180),
        ..download::Policy::standard()
    };

    let switched = AtomicBool::new(false);
    let bar = verbose.then(|| {
        Mutex::new(cli::ConduitBar::new(&format!(
            "downloading {asset} ({tag})\u{2026}"
        )))
    });
    let mut bytes = match download::download(
        &sources,
        &routes,
        &policy,
        |p| {
            if let Some(b) = &bar
                && let Ok(mut guard) = b.lock()
            {
                guard.update(&p);
            }
        },
        |n| {
            switched.store(true, Ordering::Relaxed);
            if let Some(b) = &bar
                && let Ok(mut guard) = b.lock()
            {
                guard.warn(n);
            }
        },
    )
    .await
    {
        Ok(b) => b,
        Err(e) => {
            if let Some(b) = &bar
                && let Ok(mut guard) = b.lock()
            {
                guard.finish();
            }
            return Err(format!("download {asset}: {e}"));
        }
    };
    let mut dl_elapsed = bar
        .as_ref()
        .and_then(|b| b.lock().ok().map(|mut g| g.finish()))
        .unwrap_or_default();

    // If bytes were spliced across routes and disagree with SHA-256, retry once
    // in a single uninterrupted pass from the primary source.
    if switched.load(Ordering::Relaxed) && crate::cli::update::sha256_hex(&bytes) != expected {
        if verbose {
            cli::check_warn(
                "route splice mismatch",
                "re-downloading Bladebro in a single pass",
            );
        }
        let patient = download::Policy {
            min_per_window: 0,
            ..policy
        };
        let retry_bar = verbose.then(|| {
            Mutex::new(cli::ConduitBar::new(&format!(
                "re-downloading {asset} ({tag})\u{2026}"
            )))
        });
        bytes = match download::download(
            &sources[..1],
            &routes[..1],
            &patient,
            |p| {
                if let Some(b) = &retry_bar
                    && let Ok(mut guard) = b.lock()
                {
                    guard.update(&p);
                }
            },
            |n| {
                if let Some(b) = &retry_bar
                    && let Ok(mut guard) = b.lock()
                {
                    guard.warn(n);
                }
            },
        )
        .await
        {
            Ok(b) => b,
            Err(e) => {
                if let Some(b) = &retry_bar
                    && let Ok(mut guard) = b.lock()
                {
                    guard.finish();
                }
                return Err(format!("download {asset}: {e}"));
            }
        };
        dl_elapsed = retry_bar
            .as_ref()
            .and_then(|b| b.lock().ok().map(|mut g| g.finish()))
            .unwrap_or_default();
    }

    if bytes.is_empty() || (custom_base.is_none() && bytes.len() < 1_000_000) {
        return Err(format!(
            "downloaded {asset} is unexpectedly small ({} bytes)",
            bytes.len()
        ));
    }

    // 3. Strictly verify SHA-256 before writing anything to the target path.
    let actual = crate::cli::update::sha256_hex(&bytes);
    if actual != expected {
        return Err(format!(
            "SHA-256 mismatch for {asset} (expected {expected}, got {actual})"
        ));
    }

    if verbose {
        let secs = dl_elapsed.as_secs_f64().max(0.001);
        let rate = cli::format_bytes((bytes.len() as f64 / secs) as u64);
        cli::check_pass(
            "bladebro verified",
            &format!(
                "{} in {:.1}s ({rate}/s) · SHA-256 matches",
                cli::format_bytes(bytes.len() as u64),
                secs
            ),
        );
    }

    // 4. Land atomically and refresh the process-wide Tier2 singleton.
    land_binary(&target, &bytes)?;
    super::refresh_tier();

    if let Ok(mut guard) = LAST_AUTO_FAILURE.lock() {
        *guard = None;
    }

    Ok(InstallOutcome::Installed {
        path: target,
        tag,
        bytes: bytes.len() as u64,
        sha256: actual,
    })
}

/// Automatically install native Bladebro on first tier-2 need when missing
/// (for existing `v5.6.x → v5.7.0` updaters, source builds, or missing bundles).
///
/// Silent on stdout (MCP stdio safe); emits one diagnostic line on stderr.
/// Respects `DONSETCH_NO_AUTO_BLADEBRO=1`, `[browser] tier = "off"`, explicit
/// `[browser] bladebro_path`, `[state] no_disk_state`, and test runners.
pub async fn ensure_auto_installed() -> Option<PathBuf> {
    let cfg = crate::config::cfg();
    if cfg.browser.tier == BrowserTier::Off
        || !cfg.browser.bladebro_path.trim().is_empty()
        || cfg.state.no_disk_state
        || env_truthy("DONSETCH_NO_AUTO_BLADEBRO")
    {
        return None;
    }

    let has_custom_base = custom_releases_base().is_some();
    if !has_custom_base && (cfg!(test) || std::env::var_os("NEXTEST").is_some()) {
        return None;
    }

    if let Some(existing) = super::find_installed_binary() {
        return Some(existing);
    }

    if let Ok(guard) = LAST_AUTO_FAILURE.lock()
        && let Some(failed_at) = *guard
        && failed_at.elapsed() < AUTO_RETRY_BACKOFF
    {
        return None;
    }

    crate::diag!("donsetch: installing native Bladebro companion for tier-2 rendering\u{2026}");
    match install_native(false, false).await {
        Ok(InstallOutcome::Installed { path, tag, .. }) => {
            crate::diag!(
                "donsetch: native Bladebro {tag} installed at {}",
                path.display()
            );
            Some(path)
        }
        Ok(InstallOutcome::AlreadyInstalled { path }) => Some(path),
        Err(err) => {
            if let Ok(mut guard) = LAST_AUTO_FAILURE.lock() {
                *guard = Some(Instant::now());
            }
            crate::diag!(
                "donsetch: could not auto-install native Bladebro ({err}); run `donsetch browser install` to retry"
            );
            None
        }
    }
}

fn existing_for_install(target: &Path, custom_dir: bool) -> Option<PathBuf> {
    if custom_dir {
        super::is_executable(target).then(|| target.to_path_buf())
    } else {
        super::find_installed_binary()
    }
}

fn validate_base_url(raw: &str) -> Result<String, String> {
    let parsed = url::Url::parse(raw).map_err(|e| format!("invalid releases base URL: {e}"))?;
    let host = parsed.host_str().unwrap_or("");
    let loopback = matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1");
    if parsed.scheme() != "https" && !loopback {
        return Err(format!("refusing non-HTTPS Bladebro releases base: {raw}"));
    }
    Ok(raw.trim_end_matches('/').to_string())
}

async fn resolve_tag(custom_base: Option<&str>) -> String {
    if let Ok(explicit) = std::env::var("DONSETCH_BLADEBRO_TAG") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if custom_base.is_some() {
        return PINNED_TAG.to_string();
    }
    let atom_url = format!("https://github.com/{BLADEBRO_REPO}/releases.atom");
    let routes = download::configured_routes();
    let Ok(body) = fetch_text_any(&atom_url, &routes, Duration::from_secs(6)).await else {
        return PINNED_TAG.to_string();
    };
    match crate::cli::update::latest_in_feed(&body, false) {
        Ok(version) if semver::Version::parse(&version).is_ok() => format!("v{version}"),
        _ => PINNED_TAG.to_string(),
    }
}

async fn fetch_text_any(
    url: &str,
    routes: &[download::Route],
    timeout: Duration,
) -> Result<String, String> {
    let mut last_err = "no download routes configured".to_string();
    for route in routes {
        match fetch_text(url, route, timeout).await {
            Ok(body) => return Ok(body),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

async fn fetch_text(
    url: &str,
    route: &download::Route,
    timeout: Duration,
) -> Result<String, String> {
    let mut builder = crate::egress::trust::with_trusted_roots(reqwest::Client::builder())
        .user_agent(concat!("donsetch-bladebro/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(timeout.min(Duration::from_secs(10)))
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::limited(8));
    builder = match &route.proxy {
        Some(proxy_url) => builder.proxy(
            reqwest::Proxy::all(proxy_url).map_err(|e| format!("proxy: {}", e.without_url()))?,
        ),
        None if route.from_environment => builder,
        None => builder.no_proxy(),
    };
    let client = builder.build().map_err(|e| e.without_url().to_string())?;
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    resp.text().await.map_err(|e| e.to_string())
}

fn parse_sha256_manifest(raw: &str) -> Result<String, String> {
    let digest = raw
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err("invalid SHA-256 manifest format".into());
    }
    Ok(digest)
}

async fn acquire_install_lock_async(target: &Path) -> Option<std::fs::File> {
    let lock_dir = target
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(managed_bin_dir);
    let _ = std::fs::create_dir_all(&lock_dir);
    let lock_path = lock_dir.join(".bladebro.install.lock");
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return None;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(std::fs::TryLockError::Error(_)) => return None,
        }
    }
}

fn land_binary(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| format!("invalid target path {}", target.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("bladebro");
    let seq = PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{name}.install.{}.{seq}.tmp", std::process::id()));

    if let Err(e) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write {}: {e}", tmp.display()));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("chmod {}: {e}", tmp.display()));
        }
        if let Err(e) = std::fs::rename(&tmp, target) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("install {}: {e}", target.display()));
        }
    }

    #[cfg(windows)]
    {
        let backup = parent.join(format!(".{name}.old.{}.{seq}", std::process::id()));
        let _ = std::fs::remove_file(&backup);
        let had_existing = target.exists();
        if had_existing && let Err(e) = std::fs::rename(target, &backup) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("move existing {}: {e}", target.display()));
        }
        if let Err(e) = std::fs::rename(&tmp, target) {
            let _ = std::fs::remove_file(&tmp);
            if had_existing {
                let _ = std::fs::rename(&backup, target);
            }
            return Err(format!("install {}: {e}", target.display()));
        }
        let _ = std::fs::remove_file(&backup);
    }

    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("xattr")
            .args(["-d", "com.apple.quarantine"])
            .arg(target)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    static ENV_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

    struct EnvGuard(Vec<(&'static str, Option<std::ffi::OsString>)>);

    impl EnvGuard {
        fn set(pairs: &[(&'static str, String)]) -> Self {
            let mut prev = Vec::with_capacity(pairs.len());
            for (k, v) in pairs {
                prev.push((*k, std::env::var_os(k)));
                // SAFETY: tests serialize env mutation via `ENV_LOCK`.
                unsafe { std::env::set_var(k, v) };
            }
            Self(prev)
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (k, old) in self.0.drain(..).rev() {
                // SAFETY: tests serialize env mutation via `ENV_LOCK`.
                unsafe {
                    match old {
                        Some(v) => std::env::set_var(k, v),
                        None => std::env::remove_var(k),
                    }
                }
            }
        }
    }

    async fn start_mock_mirror(
        routes: HashMap<String, Vec<u8>>,
    ) -> (u16, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().unwrap().port();
        let routes = std::sync::Arc::new(routes);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let routes = std::sync::Arc::clone(&routes);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let Ok(n) = stream.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("GET");
                    let path = parts.next().unwrap_or("/");
                    let (status, body) = match routes.get(path) {
                        Some(data) => ("200 OK", data.as_slice()),
                        None => ("404 Not Found", b"not found".as_slice()),
                    };
                    let header = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                    if method != "HEAD" {
                        let _ = stream.write_all(body).await;
                    }
                    let _ = stream.shutdown().await;
                });
            }
        });
        (port, handle)
    }

    #[test]
    fn parse_sha256_accepts_standard_and_rejects_junk() {
        let good = "87439d4632f18d21af8fe021d2dc069572e1688cef4da874a1ee8ef97f6c4362";
        assert_eq!(
            parse_sha256_manifest(&format!("{good}  bladebro-linux-x64\n")).unwrap(),
            good
        );
        assert!(parse_sha256_manifest("").is_err());
        assert!(parse_sha256_manifest("not-a-hash").is_err());
        assert!(parse_sha256_manifest(&"z".repeat(64)).is_err());
    }

    #[test]
    fn managed_bin_dir_lives_outside_browser_reset_root() {
        let bin_dir = managed_bin_dir();
        let browser_dir = super::super::root();
        assert!(!bin_dir.starts_with(&browser_dir));
        assert!(bin_dir.ends_with("bin"));
    }

    #[test]
    fn validate_base_url_enforces_https_except_loopback() {
        assert!(validate_base_url("https://example.com/releases/").is_ok());
        assert!(validate_base_url("http://127.0.0.1:8080").is_ok());
        assert!(validate_base_url("http://example.com/releases").is_err());
    }

    #[tokio::test]
    async fn install_native_downloads_verifies_and_rejects_bad_digest() {
        let _lock = ENV_LOCK
            .get_or_init(|| tokio::sync::Mutex::new(()))
            .lock()
            .await;
        let Some((asset, bin_name)) = platform_asset() else {
            return;
        };

        let payload = b"#!/bin/sh\necho 'bladebro 4.8.4-test'\n".to_vec();
        let digest = crate::cli::update::sha256_hex(&payload);
        let tag = "v4.8.4";
        let mut routes = HashMap::new();
        routes.insert(format!("/{tag}/{asset}"), payload.clone());
        routes.insert(
            format!("/{tag}/{asset}.sha256"),
            format!("{digest}  {asset}\n").into_bytes(),
        );
        let (port, server) = start_mock_mirror(routes).await;

        let dir = std::env::temp_dir().join(format!(
            "donsetch-bladebro-install-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let _env = EnvGuard::set(&[
            ("DONSETCH_BLADEBRO_INSTALL_DIR", dir.display().to_string()),
            (
                "DONSETCH_BLADEBRO_RELEASES_BASE",
                format!("http://127.0.0.1:{port}"),
            ),
            ("DONSETCH_BLADEBRO_TAG", tag.to_string()),
        ]);

        // 1. Fresh install lands verified executable binary.
        let outcome = install_native(false, false)
            .await
            .expect("install succeeds");
        match outcome {
            InstallOutcome::Installed {
                path,
                tag: got_tag,
                bytes,
                sha256,
            } => {
                assert_eq!(path, dir.join(bin_name));
                assert_eq!(got_tag, tag);
                assert_eq!(bytes, payload.len() as u64);
                assert_eq!(sha256, digest);
                assert_eq!(std::fs::read(&path).unwrap(), payload);
                assert!(super::super::is_executable(&path));
            }
            other => panic!("expected Installed, got {other:?}"),
        }

        // 2. Second install without --force short-circuits as AlreadyInstalled.
        let second = install_native(false, false).await.expect("second call");
        assert!(matches!(second, InstallOutcome::AlreadyInstalled { .. }));
        server.abort();

        // 3. Mismatched SHA-256 refuses and does NOT overwrite the existing binary.
        let mut bad_routes = HashMap::new();
        bad_routes.insert(format!("/{tag}/{asset}"), b"tampered-bytes".to_vec());
        bad_routes.insert(
            format!("/{tag}/{asset}.sha256"),
            format!("{}  {asset}\n", "0".repeat(64)).into_bytes(),
        );
        let (bad_port, bad_server) = start_mock_mirror(bad_routes).await;
        let _env2 = EnvGuard::set(&[(
            "DONSETCH_BLADEBRO_RELEASES_BASE",
            format!("http://127.0.0.1:{bad_port}"),
        )]);

        let err = install_native(true, false)
            .await
            .expect_err("bad digest must fail");
        assert!(err.contains("SHA-256 mismatch"), "{err}");
        assert_eq!(
            std::fs::read(dir.join(bin_name)).unwrap(),
            payload,
            "existing binary must remain untouched on digest mismatch"
        );
        bad_server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
