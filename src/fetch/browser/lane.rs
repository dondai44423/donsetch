//! Browser lanes: one owned Bladebro browser per lane, each with its own data
//! root, its own daemon socket and its own Chromium.
//!
//! A lane is the unit of concurrency, because one Bladebro daemon is one tab:
//! two commands against one daemon are two commands against one page (measured:
//! parallel reads on a shared daemon both report the first page). A caller takes
//! a lane for the whole command, so a batch of escalations runs in parallel up
//! to the pool size and queues beyond it.
//!
//! The lane's data root is donsetch's, under the cache dir: the browser profile,
//! the daemon socket, and the artifacts a large render is written to. Bladebro's
//! own idle timeout closes the Chromium and leaves the daemon; the next render
//! pays a restart instead of holding a browser the rest of the day.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crate::config::SeedMode;

use super::trace::{self, btrace};

/// Strict allowlist of non-sensitive Chromium profile metadata copied when
/// seeding a fresh tier-2 lane from a seasoned Bladebro template.
///
/// Using an allowlist instead of a denylist guarantees two invariants at once:
/// personal session vaults, cookies, extensions, locks, and caches can never
/// leak even as Chromium introduces new database files, and the binary carries
/// zero credential-store filenames in its read-only data segment.
const SAFE_PROFILE_FILES: &[&str] = &[
    "Local State",
    "First Run",
    "Preferences",
    "Secure Preferences",
    "TransportSecurity",
    "Network Persistent State",
    "Variations",
];

/// Subdirectories traversed under `profile/` while applying [`SAFE_PROFILE_FILES`].
const SAFE_PROFILE_DIRS: &[&str] = &["Default", "Network"];

/// Nesting bound for a seeded copy, matching the source tool's: a profile nests
/// deeply (extension packages, nested storage) and a shallow copy silently
/// breaks what is inside it.
const MAX_COPY_DEPTH: usize = 32;

/// When a lane last answered, in unix seconds (see [`Pool::last_run`]).
const STAMP: &str = ".donsetch-last-run";
const PROXY_STAMP: &str = ".donsetch-proxy";
/// The last URL the lane's warm tab navigated to (so repeat live reads of the
/// exact same URL reset via `about:blank`, while distinct URLs skip it).
const LAST_URL: &str = ".donsetch-last-url";
/// Cross-process stop sentinel written by `donsetch stop` / `donsetch browser reset`
/// so persistent in-process MCP workers on Windows immediately detect an external
/// reset and restart cleanly on the next render.
const STOP_STAMP: &str = ".donsetch-stop";
/// Cross-process advisory lock file per lane (`File::try_lock`): guarantees two
/// separate DonSeTch processes (e.g. an MCP daemon and a CLI `donsetch fetch`)
/// never drive the same Bladebro daemon/tab concurrently (#493).
const LANE_LOCK: &str = ".donsetch-lane.lock";
/// Poll interval while waiting for another process to release a lane lock.
const CROSS_PROC_POLL: Duration = Duration::from_millis(50);
/// On Windows, drive each lane through a persistent `bladebro mcp` stdio worker
/// so Chrome stays warm across guard, CDP sensor attach, Pass 1, Pass 2 reload,
/// and subsequent renders inside `donsetch mcp` / `web_crawl` / batch `web_fetch`.
const USE_MCP_LANE: bool = cfg!(windows);

// Bladebro 4.11.0 groups single/double quotes even mid-word. Backslashes
// are literal (including in Windows paths). Validate the decoded switches
// but pass the original spelling through, without a shell or re-escaping.
fn chrome_flags(raw: &str) -> Result<String, String> {
    use crate::browser::egress::FLAGS;
    let mut supplied = [false; FLAGS.len()];
    let mut quote = None;
    let mut word = String::new();
    let mut started = false;
    for c in raw.chars().chain([' ']) {
        match quote {
            Some(q) if q == c => quote = None,
            Some(_) => word.push(c),
            None if matches!(c, '\'' | '"') => {
                quote = Some(c);
                started = true;
            }
            None if c.is_whitespace() => {
                if started {
                    if let Some(index) = FLAGS.iter().position(|&flag| flag == word) {
                        supplied[index] = true;
                    } else {
                        check_switch(&word)?;
                    }
                    word.clear();
                    started = false;
                }
            }
            None => {
                word.push(c);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return Err("BLADE_CHROME_FLAGS has an unterminated quote".into());
    }
    let mut flags = raw.trim().to_owned();
    for (flag, present) in FLAGS.iter().zip(supplied) {
        if present {
            continue;
        }
        if !flags.is_empty() {
            flags.push(' ');
        }
        flags.push('\'');
        flags.push_str(flag);
        flags.push('\'');
    }
    Ok(flags)
}

// A switch terminator can turn our network flags into positional arguments.
// A competing proxy, profile or debugging endpoint can redirect the lane.
// Never include caller input (possibly credentials) in an error.
fn check_switch(word: &str) -> Result<(), String> {
    let name = word.split('=').next().unwrap_or_default();
    let Some(key) = name.strip_prefix("--").filter(|key| {
        key.starts_with(|c: char| c.is_ascii_alphanumeric())
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    }) else {
        return Err(
            "BLADE_CHROME_FLAGS expects --flag or --flag=value, without URLs or a bare --".into(),
        );
    };
    let key = key.to_ascii_lowercase();
    if key.starts_with("proxy-")
        || key.starts_with("remote-debugging-")
        || matches!(
            key.as_str(),
            "no-proxy-server"
                | "host-rules"
                | "enable-quic"
                | "enable-background-networking"
                | "enable-dns-prefetch"
                | "user-data-dir"
                | "profile-directory"
                | "disk-cache-dir"
                | "incognito"
                | "guest"
                | "load-extension"
                | "disable-extensions-except"
                | "remote-allow-origins"
                | "lang"
                | "accept-lang"
        )
        || crate::browser::egress::FLAGS.iter().any(|flag| {
            flag.split('=')
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
        })
    {
        return Err("BLADE_CHROME_FLAGS conflicts with a network, profile, debugging or language setting managed by DonSeTch".into());
    }
    Ok(())
}

/// Keep even stop and version probes out of the caller's personal lane.
pub(super) fn lane_command(binary: &Path, home: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(binary);
    cmd.env("BLADE_HOME", home)
        .env("BLADE_NO_UPDATE_CHECK", "1")
        .env("BLADE_PLAIN", "1");
    for key in [
        "BLADE_FRESH",
        "BLADE_PROFILE_DIR",
        "BLADE_LANE",
        "BLADE_INCOGNITO",
        "BLADE_PROXY",
        "BLADE_CHROME_FLAGS",
        "BLADE_LOCALE",
        "BLADE_TZ",
    ] {
        cmd.env_remove(key);
    }
    cmd
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// What one lane's data root looks like.
pub(crate) struct LaneConfig {
    pub binary: PathBuf,
    pub root: PathBuf,
    pub idle_secs: u64,
    pub seed: SeedMode,
    pub lanes: usize,
}

/// A pool of lanes, each an owned browser nobody else drives.
pub(crate) struct Pool {
    cfg: LaneConfig,
    flags: Result<String, String>,
    boundary: tokio::sync::OnceCell<crate::browser::egress::Boundary>,
    /// Lane ids not currently leased; guarded by `sem`'s capacity, so a permit
    /// always has an id waiting.
    free: Mutex<Vec<usize>>,
    /// The last URL each lane navigated to (in-process): lets `render::plan`
    /// skip `about:blank` unless repeating the exact same URL where Bladebro
    /// would short-circuit with `already here`.
    last_urls: Mutex<Vec<Option<String>>>,
    /// Persistent `bladebro mcp` workers (one per lane, used when `USE_MCP_LANE`
    /// is enabled — Windows — so Chrome stays warm across calls in this process).
    mcp_workers: Vec<tokio::sync::Mutex<Option<super::mcp_lane::McpWorker>>>,
    sem: std::sync::Arc<tokio::sync::Semaphore>,
}

/// One lease on a lane. Dropping it releases both the cross-process OS file
/// lock and the in-process pool slot, whatever the command did.
pub(crate) struct Lease<'a> {
    pool: &'a Pool,
    id: usize,
    _permit: tokio::sync::OwnedSemaphorePermit,
    _file_lock: Option<std::fs::File>,
    _maintenance: std::fs::File,
}

// This file lives beside the browser cache so deleting the cache never
// unlinks a live lock. Renders share it. Stop and reset require sole use.
fn maintenance_lock(root: &Path, exclusive: bool) -> Result<std::fs::File, String> {
    let path = root.with_extension("maintenance.lock");
    if let Some(parent) = path.parent() {
        create_private_dir(parent)?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|e| format!("cannot open browser maintenance lock: {e}"))?;
    let lock = if exclusive {
        file.try_lock()
    } else {
        file.try_lock_shared()
    };
    match lock {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => {
            Err("browser busy, retry after the current operation finishes".into())
        }
        Err(std::fs::TryLockError::Error(e)) => Err(format!("cannot lock browser cache: {e}")),
    }
}

/// Try to acquire an exclusive, non-blocking OS file lock for `lane{id}`.
/// Returns `Ok(Some(file))` when acquired, `Ok(None)` when another process
/// currently holds the lane, or `Err` on unexpected I/O failure.
fn try_lock_lane(root: &Path, id: usize) -> Result<Option<std::fs::File>, std::io::Error> {
    let home = root.join(format!("lane{id}"));
    if !home.is_dir() {
        create_private_dir(&home).map_err(std::io::Error::other)?;
    }
    let lock_path = home.join(LANE_LOCK);
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(&lock_path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(err)) => Err(err),
    }
}

/// True when another process currently holds `lane{id}`'s OS file lock.
fn lane_locked_elsewhere(root: &Path, id: usize) -> bool {
    let lock_path = root.join(format!("lane{id}")).join(LANE_LOCK);
    let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
    else {
        return false;
    };
    matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))
}

impl Pool {
    pub(crate) fn new(cfg: LaneConfig) -> Self {
        let lanes = cfg.lanes.clamp(1, 4);
        let flags = std::env::var_os("BLADE_CHROME_FLAGS").unwrap_or_default();
        let mcp_workers = (0..lanes).map(|_| tokio::sync::Mutex::new(None)).collect();
        Self {
            cfg,
            flags: flags
                .to_str()
                .ok_or_else(|| "BLADE_CHROME_FLAGS must be valid Unicode".to_string())
                .and_then(chrome_flags),
            boundary: tokio::sync::OnceCell::new(),
            free: Mutex::new((0..lanes).rev().collect()),
            last_urls: Mutex::new(vec![None; lanes]),
            mcp_workers,
            sem: std::sync::Arc::new(tokio::sync::Semaphore::new(lanes)),
        }
    }

    /// The live Chrome DevTools port reported by a persistent MCP worker for
    /// `lane{id}`, when one is active in this process.
    pub(crate) fn worker_port(&self, id: usize) -> Option<u16> {
        let slot = self.mcp_workers.get(id)?;
        let guard = slot.try_lock().ok()?;
        guard.as_ref()?.live_port()
    }

    /// True when this process holds a live persistent MCP worker for `lane{id}`
    /// with a running Chrome DevTools port.
    #[cfg(not(unix))]
    pub(crate) fn worker_alive(&self, id: usize) -> bool {
        let Some(slot) = self.mcp_workers.get(id) else {
            return false;
        };
        let Ok(mut guard) = slot.try_lock() else {
            return false;
        };
        let Some(worker) = guard.as_mut() else {
            return false;
        };
        worker.is_alive() && worker.live_port().is_some()
    }

    /// Gracefully shut down every persistent MCP worker held by this pool.
    pub(crate) async fn shutdown_workers(&self) {
        for slot in &self.mcp_workers {
            let worker = slot.lock().await.take();
            if let Some(w) = worker {
                w.shutdown().await;
            }
        }
    }

    pub(crate) fn last_url(&self, id: usize) -> Option<String> {
        // Prefer the on-disk stamp so cross-process renders on the same lane
        // never read a stale in-memory URL from an earlier turn (#493).
        let path = self.cfg.root.join(format!("lane{id}")).join(LAST_URL);
        if let Ok(raw) = std::fs::read_to_string(&path) {
            let trimmed = raw.trim();
            return (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
        self.last_urls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
            .cloned()
            .flatten()
    }

    pub(crate) fn set_last_url(&self, id: usize, url: Option<String>) {
        let path = self.cfg.root.join(format!("lane{id}")).join(LAST_URL);
        match &url {
            Some(u) => {
                let _ = std::fs::write(&path, u);
            }
            None => {
                let _ = std::fs::remove_file(&path);
            }
        }
        let mut urls = self
            .last_urls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(slot) = urls.get_mut(id) {
            *slot = url;
        }
    }

    pub(crate) fn lanes(&self) -> usize {
        self.cfg.lanes.clamp(1, 4)
    }

    pub(crate) fn root(&self) -> &Path {
        &self.cfg.root
    }

    pub(crate) fn binary(&self) -> &Path {
        &self.cfg.binary
    }

    /// True when another process currently holds `lane{id}`'s OS file lock.
    pub(crate) fn is_locked_elsewhere(&self, id: usize) -> bool {
        lane_locked_elsewhere(&self.cfg.root, id)
    }

    /// Snapshot of lane ids not currently leased (in this process or another):
    /// lets deadline checks estimate the real launch cost of the next lane a
    /// concurrent caller will receive.
    pub(crate) fn free_lane_ids(&self) -> Vec<usize> {
        self.free
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .copied()
            .filter(|&id| !lane_locked_elsewhere(&self.cfg.root, id))
            .collect()
    }

    /// Lease a lane, waiting up to `budget` for one that is free both in this
    /// process and across all other DonSeTch processes sharing `root`.
    ///
    /// If another process holds `lane0`, this immediately skips to `lane1` (when
    /// configured) instead of colliding on the same Bladebro tab. When every
    /// lane is held by other processes, it polls cleanly until a lane frees or
    /// `budget` expires.
    pub(crate) async fn lease_within(&self, budget: Duration) -> Result<Lease<'_>, String> {
        let deadline = tokio::time::Instant::now() + budget;
        let permit = match tokio::time::timeout_at(deadline, self.sem.clone().acquire_owned()).await
        {
            Ok(Ok(permit)) => permit,
            Ok(Err(_)) => return Err("the browser lane pool is closed".into()),
            Err(_) => {
                return Err("caller deadline exhausted waiting for a free browser lane".into());
            }
        };
        let maintenance = maintenance_lock(&self.cfg.root, false)?;
        loop {
            let picked = {
                let mut free = self
                    .free
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let mut chosen = None;
                // Walk from the back (prefers lane0 when uncontended, matching
                // the previous pop order) and skip any lane locked by another
                // process so cross-process callers automatically fan across lanes.
                for idx in (0..free.len()).rev() {
                    let id = free[idx];
                    match try_lock_lane(&self.cfg.root, id) {
                        Ok(Some(file)) => {
                            free.remove(idx);
                            chosen = Some((id, file));
                            break;
                        }
                        Ok(None) => {
                            btrace!("lease: lane{id} held by another process, skipping");
                            continue;
                        }
                        Err(error) => return Err(format!("cannot lock browser lane{id}: {error}")),
                    }
                }
                chosen
            };
            if let Some((id, file_lock)) = picked {
                btrace!("lease: got lane{id}");
                return Ok(Lease {
                    pool: self,
                    id,
                    _permit: permit,
                    _file_lock: Some(file_lock),
                    _maintenance: maintenance,
                });
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(
                    "caller deadline exhausted waiting for a free browser lane (all lanes busy in another process)"
                        .into(),
                );
            }
            tokio::time::sleep(CROSS_PROC_POLL.min(deadline - now)).await;
        }
    }

    /// Lease a lane in unit tests, waiting up to 60 s for a free one.
    #[cfg(test)]
    pub(crate) async fn lease(&self) -> Lease<'_> {
        self.lease_within(Duration::from_secs(60))
            .await
            .unwrap_or_else(|_| {
                // Only reached if all lanes are held externally for >60 s;
                // preserve infallible signature for unit tests by falling back
                // to waiting for the semaphore directly.
                panic!("timed out waiting for a free browser lane")
            })
    }

    /// When this lane last answered a command (unix seconds), or `None` when it
    /// never has. Past the idle window its browser is gone and a start is owed.
    pub(crate) fn last_run(&self, id: usize) -> Option<u64> {
        let stamp =
            std::fs::read_to_string(self.cfg.root.join(format!("lane{id}")).join(STAMP)).ok()?;
        stamp.trim().parse().ok()
    }

    /// The binary's own report of what it is, for `doctor` and `[meta]`.
    pub(crate) fn probe_version(&self) -> Option<String> {
        let out = lane_command(&self.cfg.binary, &self.cfg.root.join("lane0"))
            .arg("-v")
            .stdin(std::process::Stdio::null())
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let first = text.lines().find(|line| !line.trim().is_empty())?;
        Some(first.trim().to_string())
    }

    /// Run one Bladebro command in `lane`'s data root. The caller holds the
    /// lease for the whole command, so nothing else touches that tab.
    pub(crate) async fn run(
        &self,
        lease: &Lease<'_>,
        args: &[&str],
        timeout: Duration,
    ) -> Result<Vec<u8>, String> {
        self.run_with_stdin(lease, args, None, timeout).await
    }

    /// Run one Bladebro command, optionally piping `stdin_bytes` to its stdin.
    /// Used by `bladebro run - --json` so JSON plans containing `|`, `"`, `<`, `>`
    /// never cross argv (avoids Windows `.cmd` metacharacter mangling and keeps
    /// URLs out of process command lines).
    pub(crate) async fn run_with_stdin(
        &self,
        lease: &Lease<'_>,
        args: &[&str],
        stdin_bytes: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<Vec<u8>, String> {
        let home = self.cfg.root.join(format!("lane{}", lease.id));
        self.prepare(&home).await?;
        let proxy = self
            .boundary
            .get_or_try_init(crate::browser::egress::Boundary::start)
            .await?;
        let flags = self.flags.as_ref().map_err(Clone::clone)?;
        let mut command = tokio::process::Command::from(lane_command(&self.cfg.binary, &home));
        command
            .args(args)
            // The lane's settings are fixed at daemon start, so they are set
            // here, once, and never contradicted later: a command whose
            // settings differ from its daemon's is refused.
            .env("BLADE_NO_COMPRESS", "1")
            .env("BLADE_NO_ACTIVATE", "1")
            .env("BLADE_AUDIO", "0")
            .env("BLADE_IDLE_TIMEOUT", self.cfg.idle_secs.to_string())
            .env("BLADE_CMD_TIMEOUT", timeout.as_secs().max(5).to_string())
            .env("BLADE_PROXY", &proxy.server)
            .env("BLADE_CHROME_FLAGS", flags);
        // Apply explicit per-call `lang` or `[persona] locale` / `[persona] timezone`
        // when configured so Bladebro keeps Accept-Language, Emulation locale, and navigator aligned.
        let persona = &crate::config::cfg().persona;
        if let Some(locale) = crate::fetch::layer::active_locale() {
            command.env("BLADE_LOCALE", locale);
        }
        if !persona.timezone.trim().is_empty() {
            command.env("BLADE_TZ", persona.timezone.trim());
        }
        command
            .stdin(if stdin_bytes.is_some() {
                std::process::Stdio::piped()
            } else {
                std::process::Stdio::null()
            })
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let spawn_no = trace::next_spawn();
        let spawn_started = std::time::Instant::now();
        let mut child = command
            .spawn()
            .map_err(|error| format!("bladebro did not start: {error}"))?;
        btrace!(
            "spawn #{spawn_no}: bladebro {} in lane{} (child pid {}, timeout {}s, locale {:?}, last answered {:?})",
            args.join(" "),
            lease.id,
            child
                .id()
                .map_or_else(|| "?".to_string(), |p| p.to_string()),
            timeout.as_secs(),
            crate::fetch::layer::active_locale(),
            std::fs::read_to_string(home.join(STAMP))
                .ok()
                .map(|s| s.trim().to_string()),
        );
        let waited = tokio::time::timeout(timeout, async move {
            if let Some(payload) = stdin_bytes
                && let Some(mut stdin) = child.stdin.take()
            {
                use tokio::io::AsyncWriteExt as _;
                let _ = stdin.write_all(payload).await;
                let _ = stdin.shutdown().await;
            }
            child.wait_with_output().await
        })
        .await;
        if trace::on() {
            match &waited {
                Ok(Ok(output)) => {
                    let err = String::from_utf8_lossy(&output.stderr);
                    let err = err.trim();
                    btrace!(
                        "spawn #{spawn_no}: exited {} after {}ms, stdout {} bytes, stderr: {}",
                        output.status,
                        spawn_started.elapsed().as_millis(),
                        output.stdout.len(),
                        if err.is_empty() {
                            "(empty)".to_string()
                        } else {
                            err.chars()
                                .take(600)
                                .collect::<String>()
                                .replace('\n', " | ")
                        }
                    );
                }
                Ok(Err(error)) => btrace!(
                    "spawn #{spawn_no}: wait failed after {}ms: {error}",
                    spawn_started.elapsed().as_millis()
                ),
                Err(_) => btrace!(
                    "spawn #{spawn_no}: timed out after {}ms, child killed",
                    spawn_started.elapsed().as_millis()
                ),
            }
        }
        match waited {
            Ok(Ok(output)) => {
                if output.status.success() {
                    // A lane that answered is a lane that is up: the next
                    // escalation's gate reads this instead of guessing.
                    let _ = std::fs::write(home.join(STAMP), now_secs().to_string());
                    Ok(output.stdout)
                } else {
                    // The command ran and failed: its own text says why, and
                    // that text is the honest answer (a usage error names the
                    // flag, a page failure carries the page state).
                    let text = String::from_utf8_lossy(&output.stdout);
                    let err = String::from_utf8_lossy(&output.stderr);
                    Err(if text.trim().is_empty() {
                        err.trim().to_string()
                    } else {
                        text.trim().to_string()
                    })
                }
            }
            Ok(Err(error)) => Err(format!("bladebro did not start: {error}")),
            Err(_) => Err(format!("bladebro did not answer in {}s", timeout.as_secs())),
        }
    }

    /// Run one command in this lane and take its text.
    pub(crate) async fn text(
        &self,
        lease: &Lease<'_>,
        args: &[&str],
        timeout: Duration,
    ) -> Result<String, String> {
        let raw = self.run(lease, args, timeout).await?;
        Ok(String::from_utf8_lossy(&raw).into_owned())
    }

    /// Execute a render plan (JSON array of Bladebro `run` steps) and return the
    /// standard `{"ok": true, "text": "..."}` envelope consumed by `render::read_in_lane`.
    pub(crate) async fn run_render_plan(
        &self,
        lease: &Lease<'_>,
        plan_json: &str,
        timeout: Duration,
    ) -> Result<String, String> {
        if !USE_MCP_LANE {
            let raw = self
                .run_with_stdin(
                    lease,
                    &["run", "-", "--json"],
                    Some(plan_json.as_bytes()),
                    timeout,
                )
                .await?;
            return Ok(String::from_utf8_lossy(&raw).into_owned());
        }
        let steps: serde_json::Value = serde_json::from_str(plan_json)
            .map_err(|e| format!("invalid render plan JSON: {e}"))?;
        let text = self
            .mcp_call(lease, "run", serde_json::json!({ "steps": steps }), timeout)
            .await?;
        Ok(serde_json::json!({ "ok": true, "text": text }).to_string())
    }

    /// Read cookies for `url` via the lane's command surface (used only when the
    /// passive CDP sensor could not attach).
    pub(crate) async fn read_cookies(
        &self,
        lease: &Lease<'_>,
        url: &str,
        timeout: Duration,
    ) -> Result<String, String> {
        if !USE_MCP_LANE {
            return self.text(lease, &["state", "cookies", url], timeout).await;
        }
        self.mcp_call(
            lease,
            "state",
            serde_json::json!({ "op": "cookies", "url": url }),
            timeout,
        )
        .await
    }

    /// Navigate the leased lane to `about:blank` to warm Chrome + profile.
    pub(crate) async fn navigate_blank(
        &self,
        lease: &Lease<'_>,
        timeout: Duration,
    ) -> Result<(), String> {
        if !USE_MCP_LANE {
            return self
                .run(lease, &["nav", "about:blank", "--json"], timeout)
                .await
                .map(|_| ());
        }
        self.mcp_call(
            lease,
            "act",
            serde_json::json!({
                "action": "navigate",
                "url": "about:blank",
                "slim": true,
            }),
            timeout,
        )
        .await
        .map(|_| ())
    }

    /// Dispatch one MCP tool call on the persistent worker for `lease`, spawning
    /// or restarting the worker on demand if it died or drifted.
    async fn mcp_call(
        &self,
        lease: &Lease<'_>,
        tool: &str,
        arguments: serde_json::Value,
        timeout: Duration,
    ) -> Result<String, String> {
        let home = lease.home();
        self.prepare(&home).await?;
        let proxy = self
            .boundary
            .get_or_try_init(crate::browser::egress::Boundary::start)
            .await?;
        let flags = self.flags.as_ref().map_err(Clone::clone)?;
        let locale = crate::fetch::layer::active_locale();
        let timezone = crate::config::cfg().persona.timezone.trim().to_string();
        let signature = format!(
            "{}:{}:{}",
            proxy.generation,
            locale.as_deref().unwrap_or_default(),
            timezone
        );
        let stop_stamp = read_stop_stamp(&home).await;
        let slot = self
            .mcp_workers
            .get(lease.id())
            .ok_or_else(|| format!("invalid browser lane {}", lease.id()))?;
        let mut guard = slot.lock().await;

        let needs_spawn = match guard.as_mut() {
            Some(worker) => !worker.is_alive() || !worker.matches(&signature, &stop_stamp),
            None => true,
        };
        if needs_spawn {
            if let Some(old) = guard.take() {
                old.shutdown().await;
            }
            let worker = super::mcp_lane::McpWorker::spawn(
                super::mcp_lane::WorkerSpec {
                    binary: &self.cfg.binary,
                    home: &home,
                    idle_secs: self.cfg.idle_secs,
                    proxy_server: &proxy.server,
                    chrome_flags: flags,
                    locale: locale.as_deref(),
                    timezone: (!timezone.is_empty()).then_some(timezone.as_str()),
                    signature,
                    stop_stamp,
                    lane_id: lease.id(),
                },
                timeout,
            )
            .await?;
            *guard = Some(worker);
        }

        let worker = guard.as_mut().expect("mcp worker initialized above");
        match worker.call_tool(tool, arguments, timeout).await {
            Ok(text) => {
                let _ = std::fs::write(home.join(STAMP), now_secs().to_string());
                Ok(text)
            }
            Err(err) => {
                // On transport failure or timeout the stdio JSON-RPC stream may
                // hold a late response; tear down the worker so the next call
                // starts cleanly.
                let broken = !worker.is_alive()
                    || err.contains("did not answer")
                    || err.contains("did not accept")
                    || err.contains("closed stdout")
                    || err.contains("write to bladebro mcp")
                    || err.contains("read from bladebro mcp");
                if broken && let Some(old) = guard.take() {
                    old.shutdown().await;
                }
                Err(err)
            }
        }
    }

    /// Make sure the lane's browser exists, so its DevTools port can be found
    /// before the render's own command. A cold lane pays its start here instead
    /// of inside the render; a warm one answers in milliseconds.
    /// A daemon can outlive the CLI that launched it. Never entrust it
    /// with a URL until it has reached this process's proxy under the lane lock.
    pub(crate) async fn guard(&self, lease: &Lease<'_>, budget: Duration) -> Result<(), String> {
        self.flags.as_ref().map_err(Clone::clone)?;
        let proxy = self
            .boundary
            .get_or_try_init(crate::browser::egress::Boundary::start)
            .await?;
        // Bladebro fixes its locale and timezone at daemon/worker start. Even
        // clearing an explicit language must restart it, or the previous
        // caller's locale survives.
        let stamp = lease.home().join(PROXY_STAMP);
        let expected = format!(
            "{}:{}:{}",
            proxy.generation,
            crate::fetch::layer::active_locale().unwrap_or_default(),
            crate::config::cfg().persona.timezone.trim(),
        );
        if USE_MCP_LANE {
            let stop_stamp = read_stop_stamp(&lease.home()).await;
            let worker_ready = if let Some(slot) = self.mcp_workers.get(lease.id()) {
                let mut guard = slot.lock().await;
                guard
                    .as_mut()
                    .is_some_and(|w| w.is_alive() && w.matches(&expected, &stop_stamp))
            } else {
                false
            };
            if worker_ready
                && tokio::fs::read_to_string(&stamp)
                    .await
                    .is_ok_and(|s| s == expected)
            {
                return Ok(());
            }
            self.set_last_url(lease.id(), None);
            if let Some(slot) = self.mcp_workers.get(lease.id())
                && let Some(old) = slot.lock().await.take()
            {
                old.shutdown().await;
            }
            let _ = tokio::fs::remove_file(&stamp).await;
            let proof = proxy.probe();
            self.mcp_call(
                lease,
                "act",
                serde_json::json!({
                    "action": "navigate",
                    "url": proof.url(),
                    "slim": true,
                }),
                budget,
            )
            .await?;
            proof.verify()?;
            return tokio::fs::write(stamp, expected)
                .await
                .map_err(|e| e.to_string());
        }
        if tokio::fs::read_to_string(&stamp)
            .await
            .is_ok_and(|s| s == expected)
        {
            return Ok(());
        }
        self.set_last_url(lease.id(), None);
        stop(&self.cfg.binary, &lease.home(), lease.id()).await?;
        let proof = proxy.probe();
        self.run(lease, &["nav", &proof.url(), "--json"], budget)
            .await?;
        proof.verify()?;
        tokio::fs::write(stamp, expected)
            .await
            .map_err(|e| e.to_string())
    }

    pub(crate) async fn ping(&self, lease: &Lease<'_>, budget: Duration) -> Result<String, String> {
        if !USE_MCP_LANE {
            return self.text(lease, &["state", "tabs"], budget).await;
        }
        self.mcp_call(lease, "state", serde_json::json!({ "op": "tabs" }), budget)
            .await
    }

    /// A lane's data root exists, is private, and starts from the seasoned
    /// Bladebro state when configured (profile, warmup marker, fingerprint
    /// stamp, and learned site knowledge — never `logins.json` or real-browser
    /// vault data).
    async fn prepare(&self, home: &Path) -> Result<(), String> {
        if !home.is_dir() {
            create_private_dir(home)?;
        }
        if self.cfg.seed == SeedMode::Fresh {
            return Ok(());
        }
        let Some(src_home) = seasoned_home() else {
            return Ok(());
        };
        let profile_missing = !home.join("profile").is_dir();
        let warmed_missing = !home.join(".warmed").is_file() && src_home.join(".warmed").is_file();
        if !profile_missing && !warmed_missing {
            return Ok(());
        }
        let dst_home = home.to_path_buf();
        tokio::task::spawn_blocking(move || seed_lane_home(&src_home, &dst_home))
            .await
            .map_err(|error| format!("seeding the lane profile failed: {error}"))?
    }
}

async fn read_stop_stamp(home: &Path) -> String {
    tokio::fs::read_to_string(home.join(STOP_STAMP))
        .await
        .unwrap_or_default()
}

async fn stop(binary: &Path, home: &Path, id: usize) -> Result<(), String> {
    btrace!("stop: bladebro stop in lane{id}");
    match tokio::fs::remove_file(home.join(PROXY_STAMP)).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!(
                "cannot invalidate browser lane{id} proxy check: {e}"
            ));
        }
        _ => {}
    }
    if USE_MCP_LANE {
        let _ = tokio::fs::write(home.join(STOP_STAMP), now_secs().to_string()).await;
        let _ = super::cdp::close_lane_browser(home).await;
    }
    let mut cmd = tokio::process::Command::from(lane_command(binary, home));
    cmd.arg("stop")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let status = tokio::time::timeout(Duration::from_secs(10), cmd.status())
        .await
        .map_err(|_| format!("bladebro stop timed out in lane{id}"))?
        .map_err(|e| format!("cannot stop bladebro in lane{id}: {e}"))?;
    if !status.success() {
        return Err(format!("bladebro stop failed in lane{id} ({status})"));
    }
    for name in [STAMP, LAST_URL] {
        let _ = tokio::fs::remove_file(home.join(name)).await;
    }
    Ok(())
}

/// Stop all existing lanes, including those above a lowered pool size.
/// A failed stop must leave every profile intact.
pub(super) async fn shutdown(
    root: &Path,
    binary: Option<&Path>,
    wipe: bool,
) -> Result<usize, String> {
    if !root.try_exists().map_err(|e| e.to_string())? {
        return Ok(0);
    }
    let _maintenance = maintenance_lock(root, true)?;
    let mut stopped = 0;
    for id in 0..4 {
        let home = root.join(format!("lane{id}"));
        if !home.try_exists().map_err(|e| e.to_string())? {
            continue;
        }
        // Older clients only hold the per-lane lock.
        let _lock = try_lock_lane(root, id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("browser lane{id} is busy"))?;
        let binary = binary
            .ok_or("cannot stop browser lanes without Bladebro. Run donsetch browser install")?;
        stop(binary, &home, id).await?;
        stopped += 1;
    }
    if wipe {
        tokio::fs::remove_dir_all(root)
            .await
            .map_err(|e| format!("cannot clear browser data: {e}"))?;
    }
    Ok(stopped)
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        // Release the OS file lock BEFORE returning the lane id to the pool so
        // the next waiter (in-process or another process) immediately acquires it.
        drop(self._file_lock.take());
        self.pool
            .free
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(self.id);
    }
}

impl Lease<'_> {
    /// This lane's data root.
    pub(crate) fn home(&self) -> std::path::PathBuf {
        self.pool.root().join(format!("lane{}", self.id))
    }

    /// Which lane this lease holds.
    pub(crate) fn id(&self) -> usize {
        self.id
    }
}

/// 0700: a lane's profile holds a live cookie jar.
fn create_private_dir(dir: &Path) -> Result<(), String> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(dir)
        .map_err(|error| format!("cannot create {}: {error}", dir.display()))
}

/// The machine's seasoned Bladebro data root, when there is one: the template
/// home carrying `profile/`, `.warmed`, `.fingerprint.json`, `.template.guard`,
/// and `knowledge/`. Seeding from it gives each lane Bladebro's true warmup,
/// coherent fingerprint, and domain knowledge without importing `logins.json`.
fn seasoned_home() -> Option<PathBuf> {
    let mut roots = Vec::new();
    if let Some(home) = std::env::var_os("BLADE_HOME")
        && !home.is_empty()
    {
        roots.push(PathBuf::from(home));
    }
    if let Some(state) = dirs::state_dir() {
        roots.push(state.join("blade"));
    }
    // macOS (`~/Library/Application Support/blade`) and Windows (`%LOCALAPPDATA%\blade`)
    // have no XDG state dir.
    if let Some(data) = dirs::data_local_dir() {
        roots.push(data.join("blade"));
    }
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join(".blade"));
    }
    roots.into_iter().find(|root| root.join("profile").is_dir())
}

/// Seed a lane's `BLADE_HOME` from a seasoned Bladebro root: copies `profile/`,
/// `knowledge/`, and Bladebro's warmup/fingerprint markers (`.warmed`,
/// `.fingerprint.json`, `.template.guard`) while strictly excluding
/// `logins.json`, `realbrowser*`, locks, and caches.
fn seed_lane_home(src_home: &Path, dst_home: &Path) -> Result<(), String> {
    let dst_profile = dst_home.join("profile");
    if !dst_profile.is_dir() {
        let src_profile = src_home.join("profile");
        if src_profile.is_dir() {
            copy_profile(&src_profile, &dst_profile, 0)?;
        }
    }
    let dst_knowledge = dst_home.join("knowledge");
    if !dst_knowledge.is_dir() {
        let src_knowledge = src_home.join("knowledge");
        if src_knowledge.is_dir() {
            let _ = copy_knowledge_dir(&src_knowledge, &dst_knowledge, 0);
        }
    }
    for marker in [".warmed", ".fingerprint.json", ".template.guard"] {
        let src = src_home.join(marker);
        let dst = dst_home.join(marker);
        if src.is_file() && !dst.exists() {
            let _ = std::fs::copy(&src, &dst);
        }
    }
    Ok(())
}

/// Allowlisted, error-tolerant profile metadata copy: only safe browser
/// preference/warmup files under [`SAFE_PROFILE_DIRS`] are copied, so personal
/// session databases, caches, locks, and extensions stay out by construction.
fn copy_profile(from: &Path, to: &Path, depth: usize) -> Result<(), String> {
    if depth > MAX_COPY_DEPTH {
        return Ok(());
    }
    create_private_dir(to)?;
    let entries = match std::fs::read_dir(from) {
        Ok(entries) => entries,
        Err(error) => return Err(format!("cannot read {}: {error}", from.display())),
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let source = entry.path();
        let target = to.join(&name);
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(_) => continue,
        };
        if kind.is_dir() {
            if SAFE_PROFILE_DIRS.contains(&name_str.as_ref()) {
                let _ = copy_profile(&source, &target, depth + 1);
            }
        } else if kind.is_file() && SAFE_PROFILE_FILES.contains(&name_str.as_ref()) {
            let _ = std::fs::copy(&source, &target);
        }
    }
    Ok(())
}

/// Copy learned site-knowledge files (plain JSON/text data, never symlinks).
fn copy_knowledge_dir(from: &Path, to: &Path, depth: usize) -> Result<(), String> {
    if depth > MAX_COPY_DEPTH {
        return Ok(());
    }
    create_private_dir(to)?;
    let entries = match std::fs::read_dir(from) {
        Ok(entries) => entries,
        Err(error) => return Err(format!("cannot read {}: {error}", from.display())),
    };
    for entry in entries.flatten() {
        let source = entry.path();
        let target = to.join(entry.file_name());
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(_) => continue,
        };
        if kind.is_dir() {
            let _ = copy_knowledge_dir(&source, &target, depth + 1);
        } else if kind.is_file()
            && source
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| matches!(ext, "json" | "toml" | "txt"))
        {
            let _ = std::fs::copy(&source, &target);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inherited_chrome_flags_keep_bladebro_quoting_and_network_guards() {
        let defaults = chrome_flags(" \t").unwrap();
        assert!(!defaults.contains("--no-sandbox"));
        assert_eq!(chrome_flags(&defaults).unwrap(), defaults);
        for flag in crate::browser::egress::FLAGS {
            assert_eq!(defaults.matches(&format!("'{flag}'")).count(), 1);
        }
        let host = r#"--no-sandbox '--use-mock-keychain' --password-store=basic --user-agent="A B" --log-file='C:\My Logs\log'"#;
        assert_eq!(chrome_flags(host).unwrap(), format!("{host} {defaults}"));
    }

    #[test]
    fn chrome_flags_cannot_replace_the_lane_or_hide_its_guards() {
        for bad in [
            "--",
            "''",
            "https://secret.test",
            "-no-proxy-server",
            "/proxy-server=secret",
            "--user-agent='secret",
            "--proxy-'server'=secret",
            "--NO-PROXY-SERVER",
            "--proxy-bypass-list=*",
            "--host-resolver-rules=secret",
            "--enable-quic",
            "--remote-debugging-pipe",
            "--user-data-dir=secret",
            "--profile-directory=secret",
            "--load-extension=secret",
            "--lang=secret",
            "--incognito",
        ] {
            let error = chrome_flags(&format!("--disable-gpu {bad}")).unwrap_err();
            assert!(error.contains("BLADE_CHROME_FLAGS") && !error.contains("secret"));
        }
    }

    #[test]
    fn a_seeded_copy_skips_caches_and_session_data() {
        let root = std::env::temp_dir().join(format!("dst-lane-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let from = root.join("from");
        let to = root.join("to");
        std::fs::create_dir_all(from.join("Default/Network")).unwrap();
        std::fs::create_dir_all(from.join("Cache")).unwrap();
        std::fs::write(from.join("Local State"), b"{}").unwrap();
        std::fs::write(from.join("Default/Network/Cookies"), b"cookies").unwrap();
        std::fs::write(from.join("SingletonLock"), b"lock").unwrap();
        std::fs::write(from.join("Cache/blob"), b"cache").unwrap();
        copy_profile(&from, &to, 0).unwrap();
        assert!(to.join("Local State").is_file(), "state is copied");
        assert!(
            !to.join("Default/Network/Cookies").exists(),
            "the source profile's cookie jar stays private"
        );
        assert!(!to.join("SingletonLock").exists(), "a lock is never copied");
        assert!(!to.join("Cache").exists(), "caches are never copied");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn seeding_a_lane_home_copies_warmup_and_knowledge_never_logins() {
        let root = std::env::temp_dir().join(format!("dst-lane-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("src");
        let dst = root.join("dst");
        std::fs::create_dir_all(src.join("profile/Default")).unwrap();
        std::fs::create_dir_all(src.join("knowledge")).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        std::fs::write(src.join("profile/Local State"), b"{}").unwrap();
        std::fs::write(src.join(".warmed"), b"").unwrap();
        std::fs::write(src.join(".fingerprint.json"), b"{\"fp\":1}").unwrap();
        std::fs::write(src.join("knowledge/domains.json"), b"{}").unwrap();
        std::fs::write(src.join("logins.json"), b"secret").unwrap();
        seed_lane_home(&src, &dst).unwrap();
        assert!(dst.join("profile/Local State").is_file());
        assert!(dst.join(".warmed").is_file());
        assert!(dst.join(".fingerprint.json").is_file());
        assert!(dst.join("knowledge/domains.json").is_file());
        assert!(
            !dst.join("logins.json").exists(),
            "login vault must never be seeded into donsetch lanes"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reset_preserves_profiles_when_busy_or_stop_fails() {
        let temp = std::env::temp_dir().join(format!("dst-reset-{}", std::process::id()));
        let root = temp.join("browser");
        let home = root.join("lane3");
        std::fs::create_dir_all(&home).unwrap();
        let marker = home.join("profile-data");
        std::fs::write(&marker, "preserve").unwrap();
        let pool = Pool::new(LaneConfig {
            binary: temp.join("missing"),
            root: root.clone(),
            lanes: 1,
            idle_secs: 1,
            seed: SeedMode::Fresh,
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let lease = pool.lease().await;
            let error = shutdown(&root, Some(pool.binary()), true)
                .await
                .unwrap_err();
            assert!(error.contains("busy"), "{error}");
            assert!(marker.exists());
            drop(lease);
            let error = shutdown(&root, Some(pool.binary()), true)
                .await
                .unwrap_err();
            assert!(error.contains("cannot stop"), "{error}");
            assert!(marker.exists());
            #[cfg(unix)]
            {
                assert_eq!(
                    shutdown(&root, Some(Path::new("/usr/bin/true")), true)
                        .await
                        .unwrap(),
                    2
                );
                assert!(!root.exists());
            }
        });
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn the_pool_hands_out_each_lane_once_and_takes_it_back() {
        let pool = Pool::new(LaneConfig {
            binary: PathBuf::from("/bin/true"),
            root: std::env::temp_dir().join("dst-lane-pool"),
            idle_secs: 1,
            seed: SeedMode::Fresh,
            lanes: 2,
        });
        assert_eq!(pool.lanes(), 2);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let first = pool.lease().await;
            let second = pool.lease().await;
            assert_ne!(first.id, second.id, "two leases are two lanes");
            drop(first);
            let third = pool.lease().await;
            assert_eq!(third.id, 0, "a released lane is the next lease");
        });
    }

    #[test]
    fn two_pools_on_one_root_never_lease_the_same_lane_concurrently() {
        let root = std::env::temp_dir().join(format!("dst-lane-xproc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mk = || {
            Pool::new(LaneConfig {
                binary: PathBuf::from("/bin/true"),
                root: root.clone(),
                idle_secs: 1,
                seed: SeedMode::Fresh,
                lanes: 2,
            })
        };
        let proc_a = mk();
        let proc_b = mk();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            // Process A leases lane0.
            let lease_a = proc_a.lease_within(Duration::from_secs(2)).await.unwrap();
            assert_eq!(lease_a.id(), 0);
            // Process B shares the same cache root: lane0 is OS-locked, so it
            // immediately skips to lane1 instead of colliding on lane0 (#493).
            let lease_b = proc_b.lease_within(Duration::from_secs(2)).await.unwrap();
            assert_eq!(
                lease_b.id(),
                1,
                "second process must skip OS-locked lane0 and take lane1"
            );
            // While both lanes are locked across processes, a third lease times
            // out cleanly instead of stealing an active tab.
            let proc_c = mk();
            let err = proc_c
                .lease_within(Duration::from_millis(120))
                .await
                .err()
                .expect("third caller must wait/timeout when all lanes are held");
            assert!(err.contains("free browser lane"), "{err}");
            // Dropping Process A's lease releases lane0's OS lock so Process C takes it.
            drop(lease_a);
            let lease_c = proc_c.lease_within(Duration::from_secs(2)).await.unwrap();
            assert_eq!(lease_c.id(), 0);
            drop(lease_b);
            drop(lease_c);
        });
        let _ = std::fs::remove_dir_all(&root);
    }
}
