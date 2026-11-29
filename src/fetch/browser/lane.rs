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

/// Files and directories Chrome locks while running or rebuilds on demand. A
/// seeded copy skips them the way the source tool does: a locked `Cookies` file
/// is not worth refusing a lane over, and the caches are hundreds of megabytes
/// of nothing that outlives one launch.
const SKIP_ON_COPY: &[&str] = &[
    "SingletonLock",
    "SingletonSocket",
    "SingletonCookie",
    "lockfile",
    "Crashpad",
    "Crash Reports",
    "RunningChromeVersion",
    "Cache",
    "Code Cache",
    "GPUCache",
    "GPUPersistentCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
    "GraphiteDawnCache",
    "GrShaderCache",
    "ShaderCache",
    "Media Cache",
    "CacheStorage",
    "ScriptCache",
    "blob_storage",
    "component_crx_cache",
    "extensions_crx_cache",
    "Safe Browsing",
    "BrowserMetrics",
];

/// Nesting bound for a seeded copy, matching the source tool's: a profile nests
/// deeply (extension packages, nested storage) and a shallow copy silently
/// breaks what is inside it.
const MAX_COPY_DEPTH: usize = 32;

/// When a lane last answered, in unix seconds (see [`Pool::last_run`]).
const STAMP: &str = ".donsetch-last-run";
/// The last URL the lane's warm tab navigated to (so repeat live reads of the
/// exact same URL reset via `about:blank`, while distinct URLs skip it).
const LAST_URL: &str = ".donsetch-last-url";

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
    /// Lane ids not currently leased; guarded by `sem`'s capacity, so a permit
    /// always has an id waiting.
    free: Mutex<Vec<usize>>,
    /// The last URL each lane navigated to (in-process): lets `render::plan`
    /// skip `about:blank` unless repeating the exact same URL where Bladebro
    /// would short-circuit with `already here`.
    last_urls: Mutex<Vec<Option<String>>>,
    sem: std::sync::Arc<tokio::sync::Semaphore>,
}

/// One lease on a lane. Dropping it returns the lane to the pool, whatever the
/// command did.
pub(crate) struct Lease<'a> {
    pool: &'a Pool,
    id: usize,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl Pool {
    pub(crate) fn new(cfg: LaneConfig) -> Self {
        let lanes = cfg.lanes.clamp(1, 4);
        Self {
            cfg,
            free: Mutex::new((0..lanes).rev().collect()),
            last_urls: Mutex::new(vec![None; lanes]),
            sem: std::sync::Arc::new(tokio::sync::Semaphore::new(lanes)),
        }
    }

    pub(crate) fn last_url(&self, id: usize) -> Option<String> {
        let in_mem = self
            .last_urls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
            .cloned()
            .flatten();
        if in_mem.is_some() {
            return in_mem;
        }
        let path = self.cfg.root.join(format!("lane{id}")).join(LAST_URL);
        let raw = std::fs::read_to_string(path).ok()?;
        let trimmed = raw.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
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

    /// Snapshot of lane ids not currently leased: lets deadline checks estimate
    /// the real launch cost of the next lane a concurrent caller will receive.
    pub(crate) fn free_lane_ids(&self) -> Vec<usize> {
        self.free
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Lease a lane, waiting for a free one.
    pub(crate) async fn lease(&self) -> Lease<'_> {
        let permit = self
            .sem
            .clone()
            .acquire_owned()
            .await
            .expect("the lane semaphore is never closed");
        let id = self
            .free
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop()
            .expect("a permit means a free lane id");
        Lease {
            pool: self,
            id,
            _permit: permit,
        }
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
        let out = std::process::Command::new(&self.cfg.binary)
            .arg("-v")
            .env("BLADE_NO_UPDATE_CHECK", "1")
            .env("BLADE_PLAIN", "1")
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
        let mut command = tokio::process::Command::new(&self.cfg.binary);
        command
            .args(args)
            .env("BLADE_HOME", &home)
            // The lane's settings are fixed at daemon start, so they are set
            // here, once, and never contradicted later: a command whose
            // settings differ from its daemon's is refused.
            .env("BLADE_NO_COMPRESS", "1")
            .env("BLADE_NO_ACTIVATE", "1")
            .env("BLADE_PLAIN", "1")
            .env("BLADE_AUDIO", "0")
            .env("BLADE_NO_UPDATE_CHECK", "1")
            .env("BLADE_IDLE_TIMEOUT", self.cfg.idle_secs.to_string())
            .env("BLADE_CMD_TIMEOUT", timeout.as_secs().max(5).to_string())
            // A host that hands these to donsetch must not reshape a lane: the
            // lane's root, lane, profile, proxy and freshness are donsetch's to choose.
            .env_remove("BLADE_FRESH")
            .env_remove("BLADE_PROFILE_DIR")
            .env_remove("BLADE_LANE")
            .env_remove("BLADE_INCOGNITO")
            .env_remove("BLADE_PROXY")
            .env_remove("BLADE_LOCALE")
            .env_remove("BLADE_TZ");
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
        let mut child = command
            .spawn()
            .map_err(|error| format!("bladebro did not start: {error}"))?;
        if let Some(payload) = stdin_bytes
            && let Some(mut stdin) = child.stdin.take()
        {
            use tokio::io::AsyncWriteExt as _;
            let _ = stdin.write_all(payload).await;
            let _ = stdin.shutdown().await;
        }
        match tokio::time::timeout(timeout, child.wait_with_output()).await {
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

    /// Make sure the lane's browser exists, so its DevTools port can be found
    /// before the render's own command. A cold lane pays its start here instead
    /// of inside the render; a warm one answers in milliseconds.
    pub(crate) async fn ping(&self, lease: &Lease<'_>, budget: Duration) -> Result<String, String> {
        self.text(lease, &["state", "tabs"], budget).await
    }

    pub(crate) async fn stop(&self, id: usize) {
        self.set_last_url(id, None);
        let home = self.cfg.root.join(format!("lane{id}"));
        if !home.is_dir() {
            return;
        }
        let mut cmd = tokio::process::Command::new(&self.cfg.binary);
        cmd.arg("stop")
            .env("BLADE_HOME", &home)
            .env("BLADE_NO_UPDATE_CHECK", "1")
            .env("BLADE_PLAIN", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let _ = tokio::time::timeout(Duration::from_secs(10), cmd.status()).await;
        let _ = tokio::fs::remove_file(home.join(STAMP)).await;
    }

    /// Every lane: stop its browser, and (with `wipe`) delete its data root.
    pub(crate) async fn shutdown(&self, wipe: bool) {
        for id in 0..self.lanes() {
            self.stop(id).await;
            if wipe {
                let home = self.cfg.root.join(format!("lane{id}"));
                let _ = tokio::fs::remove_dir_all(&home).await;
            }
        }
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

impl Drop for Lease<'_> {
    fn drop(&mut self) {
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
            let _ = copy_profile(&src_knowledge, &dst_knowledge, 0);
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

/// Recursive, error-tolerant profile copy: a locked or missing file is skipped,
/// not fatal, and the caches are never copied.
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
        let name = name.to_string_lossy();
        if SKIP_ON_COPY.contains(&name.as_ref()) {
            continue;
        }
        let source = entry.path();
        let target = to.join(entry.file_name());
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(_) => continue,
        };
        if kind.is_dir() {
            let _ = copy_profile(&source, &target, depth + 1);
        } else if kind.is_file() {
            let _ = std::fs::copy(&source, &target);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seeded_copy_skips_the_caches_and_keeps_the_state() {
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
            to.join("Default/Network/Cookies").is_file(),
            "cookies are copied"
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
}
