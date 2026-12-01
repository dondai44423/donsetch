//! Disk-backed self-improving fetch intelligence.
//!
//! Every fetch is both an action AND an observation. This store records
//! per-host wall history, tier-2 browser render outcomes (learned render TTL,
//! harvest rungs, per-host IP-health backoff), human-only refusal stamps, and
//! per-host personas. Wire cookies and request contracts live in
//! `crates/fetch` (`v5/state.json`), bound to `(host, identity)`.
//!
//! File: ~/.cache/donsetch/ghost-state.json (atomic writes).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

// ────────────────────────── types ──────────────────────────

/// A recent human-only refusal, scoped to one URL, route and cookie epoch.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HumanWall {
    pub url_hash: String,
    pub route: String,
    pub cookie_stamp: String,
    pub observed_at: u64,
}

fn human_url_hash(url: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(url.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Per-domain intelligence. Evolves with every fetch and tier-2 outcome.
/// Unknown legacy v4 fields in existing `ghost-state.json` files are ignored
/// cleanly on load (no `deny_unknown_fields`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DomainProfile {
    #[serde(default)]
    pub human_wall: Option<HumanWall>,

    // === Observation counters ===
    #[serde(default)]
    pub fetch_count: u32,
    #[serde(default)]
    pub walled_count: u32,

    // === Wall signature ===
    #[serde(default)]
    pub wall_vendor: Option<String>,
    /// Known to be walled (a challenge was seen here).
    #[serde(default)]
    pub needs_tier2: bool,
    /// Last time the host was tried cold (for wall-removal probe cadence).
    #[serde(default)]
    pub last_cold_check: u64,

    // === Consecutive wall-failure memory ===
    /// Consecutive cold local fetches that hit a wall.
    #[serde(default)]
    pub wall_fail_streak: u32,
    /// Unix seconds of the most recent cold wall.
    #[serde(default)]
    pub last_wall_fail: u64,
    /// Network class on which the persistent wall was observed.
    #[serde(default)]
    pub wall_egress_class: Option<String>,

    // === Flaky-wall EWMA & failure histogram ===
    /// EWMA of cold (tier-1) success: 1.0 = clean history, 0.0 = every cold
    /// attempt walled.
    #[serde(default = "default_ewma")]
    pub t1_ewma: f32,
    #[serde(default)]
    pub t1_samples: u32,
    /// Recent classified failures (newest last, cap FAILURES_PER_HOST).
    /// Transport errors land here and never poison wall flags; Block/RateLimited
    /// bursts feed the per-host IP-health guard.
    #[serde(default)]
    pub failures: VecDeque<(u64, FailClass)>,
    /// The scheme this host was actually fetched over ("https" or "http").
    #[serde(default = "default_scheme")]
    pub origin_scheme: String,
    /// The port the origin was actually fetched on (0 = scheme default).
    #[serde(default)]
    pub origin_port: u16,
    /// Which egress class the host was last read on (`"direct"` or `"proxy"`).
    #[serde(default)]
    pub egress_class: Option<String>,
    /// Tier 2: what this host's browser renders have produced, learned render
    /// cache window, harvest rungs, and per-host IP-health backoff.
    #[serde(default)]
    pub browser: crate::fetch::browser::policy::BrowserMemory,
}

fn default_scheme() -> String {
    "https".to_string()
}

fn default_ewma() -> f32 {
    1.0
}

fn state_version_v1() -> u32 {
    1
}

/// Current on-disk state format.
const STATE_VERSION: u32 = 3;

impl DomainProfile {
    /// Most recent signal of any kind; the LRU eviction key.
    fn last_activity(&self) -> u64 {
        // LRU key. A future stamp (clock skew / corrupt file) is not
        // infinite activity: clamp to now so eviction still ages it.
        [
            self.last_cold_check,
            self.last_wall_fail,
            self.browser.last_ok,
            self.browser.last_fail,
            self.browser.render_at,
            self.failures.back().map(|(t, _)| *t).unwrap_or(0),
        ]
        .into_iter()
        .max()
        .unwrap_or(0)
        .min(now())
    }
}

/// Why a fetch attempt failed, at the granularity diagnostics and IP-health
/// guards care about. Wall flags only move on challenge verdicts.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum FailClass {
    /// Dial / timeout / reset: network, not the site.
    Network,
    /// TLS handshake / verify (incl. egress interception).
    Tls,
    /// Bot wall / challenge verdict.
    Block,
    /// 401/403 auth or cookie death.
    CookieAuth,
    /// 429 / explicit rate limiting.
    RateLimited,
    /// Anything else (5xx, paywall, dead link...).
    Other,
}

#[derive(Default, Serialize, Deserialize)]
pub struct GhostState {
    /// State format version. 1 = pre-v4 (runs the one-time
    /// migrations in load()), 2 = v4+ (migrations never fire again).
    /// Persisted on every save; old files deserialize as 1.
    #[serde(default = "state_version_v1")]
    pub version: u32,
    /// Lifetime background-probe attempts, surfaced
    /// in `donsetch status`: the self-improvement loop must be
    /// observable, never magic.
    #[serde(default)]
    pub probes_total: u64,
    /// Lifetime count of fetches served from the search->fetch
    /// prewarm cache (warm handoff), surfaced in
    /// donsetch status. Counter, not inventory: the RAM cache is
    /// one-shot and capped, so "served" proves the handoff saved a
    /// network fetch.
    #[serde(default)]
    pub prewarmed_served_total: u64,
    /// Per-domain stable identities: same key space
    /// as profiles, evicted together.
    #[serde(default)]
    pub personas: HashMap<String, crate::persona::Persona>,
    #[serde(default)]
    pub profiles: HashMap<String, DomainProfile>,
    /// Atomic cookie change marker, last in canonical JSON for bounded reads.
    #[serde(default)]
    pub session_revision: Option<String>,
    /// Profiles mutated in memory since the last persisted merge: prevents a
    /// long-lived daemon or concurrent CLI process from clobbering other hosts
    /// that another process learned meanwhile.
    #[serde(skip)]
    dirty_profiles: HashSet<String>,
    #[serde(skip)]
    dirty_personas: HashSet<String>,
    #[serde(skip)]
    cleared_browser_all: bool,
    #[serde(skip)]
    cleared_browser_hosts: HashSet<String>,
}

fn change_session_revision(state: &mut GhostState) {
    state.session_revision = Some(crate::handles::random_base62(24));
}

/// Give legacy vaults a stable cookie identity before a daemon freezes requests.
pub(crate) fn ensure_session_identity() {
    if crate::config::cfg().state.no_disk_state
        || !route_memory_enabled()
        || route_memory_readonly()
    {
        return;
    }
    let lock = StateWriteLock::acquire();
    if !lock.locked {
        return;
    }
    let mut state = GhostState::load();
    if state.session_revision.is_none() {
        change_session_revision(&mut state);
        if let Err(error) = state.persist() {
            crate::diag!("[state] session identity persist failed: {error}");
        }
    }
}

/// Cookie change stamp read from the same atomic snapshot as its data.
pub(crate) fn disk_session_stamp() -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path()).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::End(-(len.min(192) as i64))).ok()?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail).ok()?;
    let tail = String::from_utf8_lossy(&tail);
    if let Some(body) = tail.trim_end().strip_suffix('}')
        && let Some((_, value)) = body.rsplit_once(",\"session_revision\":")
        && let Ok(Some(revision)) = serde_json::from_str::<Option<String>>(value)
    {
        return Some(format!("session:{revision}"));
    }
    // Noncanonical/legacy files still work; only our canonical hot path is bounded.
    #[derive(Deserialize)]
    struct Stamp {
        #[serde(default)]
        session_revision: Option<String>,
    }
    file.seek(SeekFrom::Start(0)).ok()?;
    let stamp: Stamp = serde_json::from_reader(file).ok()?;
    Some(
        stamp
            .session_revision
            .map(|s| format!("session:{s}"))
            .unwrap_or_else(|| "session:0".to_string()),
    )
}

/// Cross-process serialization for every ghost-state.json writer:
/// the cookie helpers, snapshot saves and any other donsetch process
/// sharing the cache dir. Unix takes a blocking flock, which the
/// kernel releases on crash; the Windows branch holds the file open
/// with no sharing, which makes competing opens wait and is equally
/// released on process death.
struct StateWriteLock {
    locked: bool,
    #[allow(dead_code)] // RAII: held for the lock, never read
    file: Option<std::fs::File>,
}

impl StateWriteLock {
    #[cfg(not(test))]
    fn acquire() -> Self {
        // Nested acquisition (save() reached from load()'s one-time
        // migrations while a helper already holds the lock): the
        // outer guard keeps the lock; re-locking would self-deadlock
        // (flock and the Windows share-mode open are both
        // non-reentrant).
        if STATE_LOCK_DEPTH.with(|d| d.get()) > 0 {
            return Self {
                file: None,
                locked: true,
            };
        }
        let path = crate::paths::cache_dir().join("ghost-state.lock");
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let file = match std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(false)
                .open(&path)
            {
                Ok(file) => file,
                Err(error) => {
                    // A faulted or displaced cache root must not take
                    // the process down here: locking is best effort
                    // (like the flock failure below), and the save
                    // reports its own persist error.
                    crate::diag!("[state] cookie vault lock failed: {error}");
                    return Self {
                        file: None,
                        locked: false,
                    };
                }
            };
            loop {
                let got = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
                if got == 0 {
                    STATE_LOCK_DEPTH.with(|d| d.set(d.get() + 1));
                    return Self {
                        file: Some(file),
                        locked: true,
                    };
                }
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::Interrupted {
                    // Best effort, like every other state write:
                    // report and proceed rather than wedge the caller.
                    crate::diag!("[state] cookie vault lock failed: {error}");
                    STATE_LOCK_DEPTH.with(|d| d.set(d.get() + 1));
                    return Self {
                        file: Some(file),
                        locked: false,
                    };
                }
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            loop {
                match std::fs::OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .read(true)
                    .write(true)
                    .share_mode(0)
                    .open(&path)
                {
                    Ok(file) => {
                        STATE_LOCK_DEPTH.with(|d| d.set(d.get() + 1));
                        return Self {
                            file: Some(file),
                            locked: true,
                        };
                    }
                    // ERROR_SHARING_VIOLATION: another donsetch process
                    // holds the lock; wait for it. Anything else (a
                    // faulted or displaced cache root) is best effort:
                    // report and proceed without the lock so the save
                    // can surface its own persist error instead of
                    // spinning here.
                    Err(error) if error.raw_os_error() == Some(32) => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(error) => {
                        crate::diag!("[state] cookie vault lock failed: {error}");
                        return Self {
                            file: None,
                            locked: false,
                        };
                    }
                }
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            Self {
                file: None,
                locked: false,
            }
        }
    }

    #[cfg(test)]
    fn acquire() -> Self {
        Self {
            file: None,
            locked: true,
        }
    }
}

#[cfg(not(test))]
thread_local! {
    /// Re-entrancy depth for the state write lock (same thread):
    /// save() nested inside a helper's load-modify-save must not
    /// re-lock; see StateWriteLock::acquire.
    static STATE_LOCK_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

#[cfg(not(test))]
impl Drop for StateWriteLock {
    fn drop(&mut self) {
        // Only the outer guard (the one that actually locked) counts
        // down; nested guards hold no file.
        if self.file.is_some() {
            STATE_LOCK_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
        }
    }
}

// ────────────────────────── route memory ──────────────────────────

/// Max remembered domains: LRU-evict the coldest beyond this
/// (route memory must never grow unbounded on a 24/7 daemon).
const PROFILE_CAP: usize = 10_000;
/// Max classified failures kept per domain.
const FAILURES_PER_HOST: usize = 16;
/// EWMA smoothing for route outcomes (recent weighs more).
const EWMA_ALPHA: f32 = 0.3;
/// Below this many samples the EWMA is noise; routing ignores it.
const EWMA_MIN_SAMPLES: u32 = 4;
/// Cold-EWMA below this (with enough samples) means a flaky wall:
/// route straight to solve even though no single verdict stuck.
const EWMA_BLOCK_THRESHOLD: f32 = 0.5;

fn ewma_update(cur: f32, samples: u32, ok: bool) -> f32 {
    let outcome = if ok { 1.0 } else { 0.0 };
    if samples == 0 {
        outcome
    } else {
        cur + EWMA_ALPHA * (outcome - cur)
    }
}

/// Route-memory kill switches. NO_ROUTE_MEMORY:
/// consult AND record both off (every fetch decides fresh, nothing
/// persists). ROUTE_MEMORY_READONLY: consult on, record off (debug
/// and A/B). Both fail closed through crate::config::env_flag.
fn route_memory_enabled() -> bool {
    crate::config::cfg().state.route_memory != crate::config::RouteMemory::Off
}

fn route_memory_readonly() -> bool {
    crate::config::cfg().state.route_memory == crate::config::RouteMemory::ReadOnly
}

/// Live egress class for `host` (v4 B1): `"proxy"` when a sticky
/// pool lane is a proxy exit, else `"direct"`. No pool / no sticky
/// = direct (the historical default).
pub fn current_egress_class(host: &str) -> &'static str {
    let Some(pool) = crate::search::egress::global() else {
        return "direct";
    };
    if !pool.has_proxies() || !crate::config::cfg().proxy.fetch_rotate {
        return "direct";
    }
    if pool.sticky_is_proxy(host) {
        "proxy"
    } else {
        "direct"
    }
}

// ────────────────────────── constants ──────────────────────────

/// Window over which Block/RateLimited bursts trigger the per-host IP-health guard.
const IP_PRESSURE_WINDOW_SECS: u64 = 600;
/// Number of recent Block/RateLimited events on one host that arms IP-health backoff.
const IP_PRESSURE_BURST_LIMIT: usize = 4;

/// Wall-streak cooldown duration used by status reporting (15 min base, capped at 2h).
fn solve_cooldown_secs(streak: u32) -> u64 {
    let base: u64 = 15 * 60;
    let shifts = streak.saturating_sub(2).min(3);
    base << shifts
}

// ────────────────────────── helpers ──────────────────────────

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn path() -> PathBuf {
    crate::paths::cache_dir().join("ghost-state.json")
}

// ────────────────────────── GhostState impl ──────────────────────────

impl GhostState {
    /// The vault revision this snapshot carries (what `disk_session_stamp`
    /// reads from disk).
    #[cfg(test)]
    pub(crate) fn session_stamp(&self) -> String {
        self.session_revision
            .as_ref()
            .map(|s| format!("session:{s}"))
            .unwrap_or_else(|| "session:0".to_string())
    }

    pub fn load() -> Self {
        let p = path();
        if let Ok(s) = std::fs::read_to_string(&p)
            && let Ok(mut state) = serde_json::from_str::<Self>(&s)
        {
            let mut changed = false;
            for profile in state.profiles.values_mut() {
                // Corrupt or legacy floats must not skew flaky-wall detection.
                if !profile.t1_ewma.is_finite() || !(0.0..=1.0).contains(&profile.t1_ewma) {
                    profile.t1_ewma = default_ewma();
                    changed = true;
                }
            }
            if state.version < 2 {
                for profile in state.profiles.values_mut() {
                    if profile.needs_tier2 && profile.browser.attempts == 0 {
                        profile.needs_tier2 = false;
                        profile.wall_vendor = None;
                        changed = true;
                    }
                }
            }
            if state.version != STATE_VERSION {
                state.version = STATE_VERSION;
                changed = true;
            }
            if changed {
                state.save();
            }
            return state;
        }
        Self::default()
    }

    /// The recorded origin for a host: scheme and port, defaults
    /// https:443. The prober builds probe URLs from this.
    pub fn profile_origin(&self, host: &str) -> (String, u16) {
        self.profiles
            .get(host)
            .map(|p| {
                let port = if p.origin_port != 0 {
                    p.origin_port
                } else if p.origin_scheme == "http" {
                    80
                } else {
                    443
                };
                (p.origin_scheme.clone(), port)
            })
            .unwrap_or_else(|| ("https".to_string(), 443))
    }

    /// Remember the scheme a host is fetched over (
    /// the prober probes the real origin). Idempotent, cheap.
    pub fn note_origin(&mut self, host: &str, scheme: &str, port: u16) {
        if !route_memory_enabled() || route_memory_readonly() {
            return;
        }
        if scheme != "http" && scheme != "https" {
            return;
        }
        let p = self.profiles.entry(host.to_string()).or_default();
        if p.origin_scheme != scheme || p.origin_port != port {
            p.origin_scheme = scheme.to_string();
            p.origin_port = port;
            self.dirty_profiles.insert(host.to_string());
            self.save();
        }
    }

    /// Stale-walled hosts due for a background probe, stalest first.
    /// Only hosts with tier-2 memory AND cold
    /// evidence older than `stale_secs` qualify. A host whose front
    /// page the local rules deny never qualifies, and never takes one
    /// of the `limit` slots.
    pub fn probe_candidates(&self, stale_secs: u64, limit: usize) -> Vec<String> {
        self.probe_candidates_under(stale_secs, limit, crate::rules::rules())
    }

    /// [`Self::probe_candidates`] against an explicit ruleset.
    fn probe_candidates_under(
        &self,
        stale_secs: u64,
        limit: usize,
        rules: &crate::rules::RuleSet,
    ) -> Vec<String> {
        let n = now();
        let mut stale: Vec<(&String, u64)> = self
            .profiles
            .iter()
            .filter(|(_, p)| {
                p.needs_tier2
                    && !p.browser.blocked_by_policy(n)
                    && host_pressure_at(p, n) < 3
                    && n.checked_sub(p.last_cold_check)
                        .is_none_or(|age| age > stale_secs)
            })
            // The prober cold-fetches the front page; the guard would
            // refuse a denied host on every pass and the host would
            // stay a candidate forever, re-armed as inconclusive each
            // time. The filter runs before `take(limit)` so a denied
            // host cannot starve an allowed one of a probe slot. Only
            // the scheme matters to a rule (a port never does), so the
            // URL is built from the recorded scheme alone.
            .filter(|(h, _)| {
                let scheme = self.profile_origin(h).0;
                let scheme = if scheme == "http" { "http" } else { "https" };
                rules.denial_for_str(&format!("{scheme}://{h}/")).is_none()
            })
            // Invalid future evidence gets a fresh probe before dated history.
            .map(|(h, p)| {
                (
                    h,
                    if p.last_cold_check > n {
                        0
                    } else {
                        p.last_cold_check
                    },
                )
            })
            .collect();
        stale.sort_by_key(|(_, t)| *t);
        stale
            .into_iter()
            .take(limit)
            .map(|(h, _)| h.clone())
            .collect()
    }

    /// visibility: count a fetch served from the
    /// search prewarm cache. DONSETCH_NO_PREWARM stops entries
    /// being parked in the first place, so this only grows while
    /// prewarm is on; no extra gate here.
    pub fn note_prewarm_served(&mut self) {
        self.prewarmed_served_total = self.prewarmed_served_total.saturating_add(1);
        self.save();
    }

    /// One background probe was attempted (any outcome).
    pub fn note_probe(&mut self) {
        if !route_memory_enabled() || route_memory_readonly() {
            return;
        }
        self.probes_total = self.probes_total.saturating_add(1);
    }

    /// A probe that says nothing about the wall (transport error,
    /// non-wall verdict on the front page). Re-arms the probe
    /// cadence so the host is not hammered, WITHOUT touching wall
    /// flags, EWMAs, or fetch counters: inconclusive is not
    /// evidence in either direction.
    pub fn record_probe_inconclusive(&mut self, host: &str) {
        if !route_memory_enabled() || route_memory_readonly() {
            return;
        }
        let n = now();
        let p = self.profiles.entry(host.to_string()).or_default();
        p.last_cold_check = n;
        self.dirty_profiles.insert(host.to_string());
        self.save();
    }

    /// The persona for a host, minting or re-minting as needed
    ///. Longitudinal rule: an existing coherent
    /// persona is returned unchanged for weeks; a burned
    /// (quarantined) or drifted one is replaced with generation+1,
    /// never resurrected.
    pub fn ensure_persona(
        &mut self,
        host: &str,
        caps: &crate::persona::PersonaCaps,
    ) -> Option<&crate::persona::Persona> {
        if !route_memory_enabled() {
            return self.personas.get(host);
        }
        if route_memory_readonly() {
            return self.personas.get(host);
        }
        let n = now();
        let needs_mint = match self.personas.get(host) {
            None => true,
            Some(p) => !p.coherent(caps),
        };
        if needs_mint {
            let generation = self
                .personas
                .get(host)
                .map(|p| p.generation.saturating_add(1))
                .unwrap_or(1);
            self.personas.insert(
                host.to_string(),
                crate::persona::Persona::mint(host, caps, generation, n),
            );
            self.dirty_personas.insert(host.to_string());
            self.save();
        }
        self.personas.get(host)
    }

    /// Burn a persona (detection event, operator request). The next
    /// ensure_persona mints a fresh identity with a bumped
    /// generation; the burned one is never reused. Also frees any
    /// exclusive egress bind so the lane can serve a new mint.
    pub fn quarantine_persona(&mut self, host: &str, reason: &str) {
        if let Some(pool) = crate::search::egress::global() {
            pool.release_persona_lane(host);
        }
        if !route_memory_enabled() || route_memory_readonly() {
            return;
        }
        if let Some(p) = self.personas.get_mut(host) {
            p.quarantined_at = Some(now());
            p.quarantine_reason = Some(reason.to_string());
            self.dirty_personas.insert(host.to_string());
            self.save();
        }
    }

    /// Stamp the persona's bound exit (v4 A2). Returns true when
    /// the stamp changed. A burned or foreign-persona lane is never
    /// assigned: the pool's pick_persona_lane already excludes them.
    pub fn bind_persona_proxy(&mut self, host: &str, lane_id: Option<String>) -> bool {
        if !route_memory_enabled() || route_memory_readonly() {
            return false;
        }
        let Some(p) = self.personas.get_mut(host) else {
            return false;
        };
        if p.proxy_id == lane_id {
            return false;
        }
        p.proxy_id = lane_id;
        self.dirty_personas.insert(host.to_string());
        self.save();
        true
    }

    /// Ensure this host's persona is bound to a live exclusive
    /// egress lane (pool present). Remints via quarantine when the
    /// bound lane is burned or foreign. No-op when the pool is
    /// empty or route memory is off.
    pub fn ensure_persona_egress(&mut self, host: &str) {
        let Some(pool) = crate::search::egress::global() else {
            return;
        };
        if !pool.has_proxies() || !crate::config::cfg().proxy.fetch_rotate {
            return;
        }
        let bound = self.personas.get(host).and_then(|p| p.proxy_id.clone());
        if let Some(id) = bound {
            let ok = pool.persona_lane_ok(host, &id) && !pool.is_dead(&id);
            if ok {
                return;
            }
            // Foreign or burned: burn the identity, free the lane,
            // and let the next ensure mint generation+1.
            pool.release_persona_lane(host);
            self.quarantine_persona(host, "bound egress burned or foreign");
        }
        if let Some(eg) = pool.pick_persona_lane(host) {
            pool.bind_persona_lane(host, &eg.id);
            self.bind_persona_proxy(host, Some(eg.id));
        }
    }

    /// Aggregate route-memory stats for `donsetch status` and `donsetch doctor`.
    /// Returns `(hosts, walled, harvested_warm, cooldowns, flaky)`.
    pub fn route_stats(&self) -> (usize, usize, usize, usize, usize) {
        let n = now();
        let hosts = self.profiles.len();
        let walled = self.profiles.values().filter(|p| p.needs_tier2).count();
        let warm = self
            .profiles
            .values()
            .filter(|p| p.browser.harvest_rung.is_some())
            .count();
        let cooldowns = self
            .profiles
            .values()
            .filter(|p| {
                p.browser.blocked_by_policy(n)
                    || (p.wall_fail_streak >= 2
                        && p.last_wall_fail > 0
                        && p.last_wall_fail <= n
                        && n.saturating_sub(p.last_wall_fail)
                            < solve_cooldown_secs(p.wall_fail_streak))
            })
            .count();
        let flaky = self
            .profiles
            .values()
            .filter(|p| {
                !p.needs_tier2
                    && p.t1_samples >= EWMA_MIN_SAMPLES
                    && p.t1_ewma < EWMA_BLOCK_THRESHOLD
            })
            .count();
        (hosts, walled, warm, cooldowns, flaky)
    }

    /// Write a complete snapshot to a private temporary file, then rename.
    /// Persistence errors are reported on stderr; in-memory learning survives.
    /// Unit-test builds and `state.no_disk_state` skip disk writes.
    pub fn save(&mut self) {
        // Serialize with every other ghost-state writer: the cookie
        // helpers and other processes write the same file, and a
        // nested load-modify-save interleave used to lose whichever
        // write landed first.
        let _lock = StateWriteLock::acquire();
        if let Err(error) = self.persist() {
            crate::diag!("[state] cookie vault persist failed: {error}");
        }
    }

    /// Merge concurrent disk changes written by other `donsetch` processes
    /// (e.g. CLI alongside an MCP daemon) without clobbering hosts this process
    /// did not touch, while honoring local profile/persona updates and browser resets.
    pub(crate) fn merge_with_disk(&mut self, disk: &GhostState) {
        self.probes_total = self.probes_total.max(disk.probes_total);
        self.prewarmed_served_total = self.prewarmed_served_total.max(disk.prewarmed_served_total);
        if self.session_revision.is_none() {
            self.session_revision = disk.session_revision.clone();
        }
        for (host, disk_profile) in &disk.profiles {
            if self.dirty_profiles.contains(host) {
                continue;
            }
            if self.cleared_browser_all || self.cleared_browser_hosts.contains(host) {
                let mut cleaned = disk_profile.clone();
                cleaned.browser = crate::fetch::browser::policy::BrowserMemory::default();
                if self.cleared_browser_hosts.contains(host) {
                    cleaned.wall_fail_streak = 0;
                    cleaned.last_wall_fail = 0;
                    cleaned.needs_tier2 = false;
                }
                self.profiles.insert(host.clone(), cleaned);
            } else {
                self.profiles.insert(host.clone(), disk_profile.clone());
            }
        }
        for (host, disk_persona) in &disk.personas {
            if !self.dirty_personas.contains(host) {
                self.personas.insert(host.clone(), disk_persona.clone());
            }
        }
    }

    /// The write itself. Callers already holding the state write
    /// lock (the cookie helpers) must call this, never `save()`: the
    /// lock is not re-entrant.
    fn persist(&mut self) -> std::io::Result<()> {
        // Always persist the current format version: a fresh state
        // derives Default (version 0) and would otherwise keep
        // re-running one-time migrations on every load.
        self.version = STATE_VERSION;
        #[cfg(not(test))]
        {
            // Allow users to disable disk persistence entirely.
            // In-memory state still works during the session.
            if crate::config::cfg().state.no_disk_state {
                return Ok(());
            }
            let p = path();
            let persist = (|| -> std::io::Result<()> {
                if let Some(parent) = p.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                // Merge untouched hosts, personas, and monotonic counters against
                // disk under the cross-process lock so concurrent CLI + MCP
                // processes never clobber each other's learned intelligence.
                let disk = std::fs::read(&p)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<GhostState>(&bytes).ok());
                if let Some(disk) = &disk {
                    self.merge_with_disk(disk);
                }
                // LRU bound AFTER merging so the combined set stays capped.
                self.evict_past_cap();
                let bytes = serde_json::to_vec(self).map_err(std::io::Error::other)?;
                // Unique per process: a mixed-version writer that does
                // not share this advisory lock can never clobber this
                // write's temporary file.
                let tmp = p.with_extension(format!("json.{}.tmp", std::process::id()));
                // 0600 BEFORE content lands on disk: the state file
                // carries harvested cookies (clearance / session
                // identifiers) and must not be world-readable, even
                // transiently on the tmp file.
                #[cfg(unix)]
                {
                    use std::io::Write;
                    use std::os::unix::fs::OpenOptionsExt;
                    let mut file = std::fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .mode(0o600)
                        .custom_flags(libc::O_NOFOLLOW)
                        .open(&tmp)?;
                    use std::os::unix::fs::PermissionsExt;
                    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
                    file.write_all(&bytes)?;
                }
                #[cfg(not(unix))]
                {
                    std::fs::write(&tmp, &bytes)?;
                }
                std::fs::rename(&tmp, &p)?;
                self.dirty_profiles.clear();
                self.dirty_personas.clear();
                self.cleared_browser_all = false;
                self.cleared_browser_hosts.clear();
                Ok(())
            })();
            persist?;
        }
        #[cfg(test)]
        {
            self.evict_past_cap();
        }
        Ok(())
    }

    fn evict_past_cap(&mut self) {
        if self.profiles.len() > PROFILE_CAP {
            let mut by_activity: Vec<(String, u64)> = self
                .profiles
                .iter()
                .map(|(h, p)| (h.clone(), p.last_activity()))
                .collect();
            by_activity.sort_by_key(|(_, a)| *a);
            let evict = self.profiles.len() - PROFILE_CAP;
            for (host, _) in by_activity.into_iter().take(evict) {
                self.profiles.remove(&host);
                self.personas.remove(&host);
            }
        }
    }

    // ── Decision ──

    /// Route decision for the next fetch to this host.
    /// Is this host known to be walled (a challenge was seen here)?
    pub fn is_known_walled(&self, host: &str) -> bool {
        self.profiles.get(host).is_some_and(|p| p.needs_tier2)
    }

    /// Cached refusal age. Future/stale records, new cookies and new routes
    /// never suppress a fresh observation. Explicit tiers bypass this lookup.
    pub fn human_wall_age(&self, host: &str, url: &str, route: &str) -> Option<u64> {
        if !route_memory_enabled() {
            return None;
        }
        let wall = self.profiles.get(host)?.human_wall.as_ref()?;
        let age = now().checked_sub(wall.observed_at)?;
        (age < 300
            && wall.cookie_stamp == {
                #[cfg(test)]
                {
                    self.session_stamp()
                }
                #[cfg(not(test))]
                {
                    disk_session_stamp()?
                }
            }
            && wall.route == route
            && wall.url_hash == human_url_hash(url))
        .then_some(age)
    }

    /// Remember one observed human-only URL without penalizing other pages.
    pub fn record_human_wall(&mut self, host: &str, url: &str, route: &str, cookie_stamp: &str) {
        if !route_memory_enabled() || route_memory_readonly() {
            return;
        }
        let wall = HumanWall {
            url_hash: human_url_hash(url),
            route: route.into(),
            cookie_stamp: cookie_stamp.into(),
            observed_at: now(),
        };
        self.profiles.entry(host.into()).or_default().human_wall = Some(wall);
        self.dirty_profiles.insert(host.to_string());
        self.save();
    }

    // ── Observation ──

    /// A fetch completed with a non-challenge, non-content verdict
    /// (404, rate-limit, paywall, auth wall). These say nothing
    /// about walls: they must not poison wall flags.
    /// The counters move and the cold-check clock restarts.
    pub fn record_fetch(&mut self, host: &str) {
        if !route_memory_enabled() || route_memory_readonly() {
            return;
        }
        let n = now();
        let p = self.profiles.entry(host.to_string()).or_default();
        p.fetch_count = p.fetch_count.saturating_add(1);
        p.last_cold_check = n;
        self.dirty_profiles.insert(host.to_string());
        self.save();
    }

    /// Record a classified failure. Transport errors land here without touching
    /// wall flags; a burst of `Block`/`RateLimited` events on one host arms the
    /// per-host IP-health backoff so probing and escalations pause instead of
    /// tightening DataDome/Akamai mid-session.
    pub fn record_failure(&mut self, host: &str, class: FailClass) {
        if !route_memory_enabled() || route_memory_readonly() {
            return;
        }
        let n = now();
        let p = self.profiles.entry(host.to_string()).or_default();
        p.failures.push_back((n, class));
        while p.failures.len() > FAILURES_PER_HOST {
            p.failures.pop_front();
        }
        if matches!(class, FailClass::Block | FailClass::RateLimited)
            && host_pressure_at(p, n) >= IP_PRESSURE_BURST_LIMIT
        {
            let reason = match class {
                FailClass::RateLimited => "burst of rate limits (429) on this IP",
                _ => "burst of bot blocks on this IP",
            };
            p.browser.note_ip_tightening(
                reason,
                crate::fetch::browser::policy::TIGHTEN_BASE_SECS,
                n,
            );
        }
        self.dirty_profiles.insert(host.to_string());
        self.save();
    }

    /// Recent transport failures are diagnostic evidence, never a wall route.
    pub fn recent_network_failures(&self, host: &str) -> usize {
        let n = now();
        self.profiles.get(host).map_or(0, |p| {
            p.failures
                .iter()
                .filter(|(at, class)| {
                    *class == FailClass::Network && n.checked_sub(*at).is_some_and(|age| age < 600)
                })
                .count()
        })
    }

    /// Recent Block/RateLimited pressure on `host` in the last 10 minutes.
    pub fn recent_host_pressure(&self, host: &str) -> usize {
        let n = now();
        self.profiles
            .get(host)
            .map_or(0, |p| host_pressure_at(p, n))
    }

    /// The same intermittent wall signal counted by the status dashboard.
    pub fn is_flaky(&self, host: &str) -> bool {
        self.profiles.get(host).is_some_and(|p| {
            !p.needs_tier2 && p.t1_samples >= EWMA_MIN_SAMPLES && p.t1_ewma < EWMA_BLOCK_THRESHOLD
        })
    }

    /// A cold fetch succeeded. If the domain was previously known
    /// to be walled, the wall is gone: clear the wall flags.
    pub fn record_cold_ok(&mut self, host: &str) {
        if !route_memory_enabled() || route_memory_readonly() {
            return;
        }
        let n = now();
        let p = self.profiles.entry(host.to_string()).or_default();
        p.t1_ewma = ewma_update(p.t1_ewma, p.t1_samples, true);
        p.t1_samples = p.t1_samples.saturating_add(1);
        p.fetch_count = p.fetch_count.saturating_add(1);
        p.last_cold_check = n;
        // The cold fetch got real content: whatever wall state existed is
        // irrelevant now. Clear the wall + cooldown memory.
        p.wall_fail_streak = 0;
        p.last_wall_fail = 0;
        if p.needs_tier2 {
            p.needs_tier2 = false;
            p.wall_vendor = None;
        }
        p.egress_class = Some(current_egress_class(host).to_string());
        self.dirty_profiles.insert(host.to_string());
        self.save();
    }

    /// A cold fetch was walled: the domain is defended.
    /// (Callers: ONLY on an actual Challenge verdict. A 404 or a
    /// rate-limit is not a wall: it must not burn wall flags.)
    pub fn record_cold_walled(&mut self, host: &str, vendor: Option<&str>) {
        if !route_memory_enabled() || route_memory_readonly() {
            return;
        }
        let n = now();
        let p = self.profiles.entry(host.to_string()).or_default();
        p.t1_ewma = ewma_update(p.t1_ewma, p.t1_samples, false);
        p.t1_samples = p.t1_samples.saturating_add(1);
        p.fetch_count = p.fetch_count.saturating_add(1);
        p.walled_count = p.walled_count.saturating_add(1);
        p.needs_tier2 = true;
        p.last_cold_check = n;
        if let Some(v) = vendor {
            p.wall_vendor = Some(v.to_string());
        }
        let class = current_egress_class(host).to_string();
        if p.wall_egress_class.as_ref().is_some_and(|c| c != &class) {
            p.wall_fail_streak = 0;
        }
        p.wall_egress_class = Some(class);
        p.wall_fail_streak = p.wall_fail_streak.saturating_add(1);
        p.last_wall_fail = n;
        self.dirty_profiles.insert(host.to_string());
        self.save();
    }

    /// Apex <-> `www.` sibling host name so intelligence learned on
    /// `reuters.com` is immediately shared with `www.reuters.com` (and vice versa).
    pub fn sibling_host(host: &str) -> String {
        let low = host.to_ascii_lowercase();
        if let Some(apex) = low.strip_prefix("www.") {
            apex.to_string()
        } else {
            format!("www.{low}")
        }
    }

    /// Tier 2: what this host's browser renders have produced so far. Read by
    /// every escalation decision, so a host whose renders never carried content
    /// stops costing a browser cycle per read. Falls back to the apex/`www.`
    /// sibling when `host` has no direct observations yet.
    pub fn browser_memory(&self, host: &str) -> crate::fetch::browser::policy::BrowserMemory {
        if let Some(profile) = self.profiles.get(host)
            && (profile.browser.attempts > 0
                || profile.browser.harvest_rung.is_some()
                || profile.browser.tightened_until > 0
                || profile.browser.shell_rescued > 0)
        {
            return profile.browser.clone();
        }
        let sib = Self::sibling_host(host);
        if let Some(profile) = self.profiles.get(&sib)
            && (profile.browser.attempts > 0
                || profile.browser.harvest_rung.is_some()
                || profile.browser.tightened_until > 0
                || profile.browser.shell_rescued > 0)
        {
            return profile.browser.clone();
        }
        self.profiles
            .get(host)
            .map(|profile| profile.browser.clone())
            .unwrap_or_default()
    }

    /// True when either `host` or its `www.`/apex sibling has an active Tier-1
    /// wall streak, returning `(wall_failing, last_wall_fail)`.
    pub fn wall_failure_state(&self, host: &str) -> (bool, u64) {
        if let Some(p) = self.profiles.get(host)
            && p.wall_fail_streak > 0
        {
            return (true, p.last_wall_fail);
        }
        let sib = Self::sibling_host(host);
        if let Some(p) = self.profiles.get(&sib)
            && p.wall_fail_streak > 0
        {
            return (true, p.last_wall_fail);
        }
        (false, 0)
    }

    /// Record one completed escalation: what it cost, whether the rendered page
    /// carried content, its HTTP status, URL/text hashes (plus any per-URL
    /// previous disk observation for multi-page TTL learning), and cache ceiling.
    #[allow(clippy::too_many_arguments)]
    pub fn note_browser_render(
        &mut self,
        host: &str,
        ok: bool,
        ms: u64,
        wall: Option<&str>,
        http_status: Option<u16>,
        url_hash: u64,
        text_hash: Option<u64>,
        prev_obs: Option<(u64, u64)>,
        ceiling_secs: u64,
    ) {
        if !route_memory_enabled() || route_memory_readonly() {
            return;
        }
        let stamp = now();
        let profile = self.profiles.entry(host.to_string()).or_default();
        profile.browser.note_render(
            ok,
            ms,
            wall,
            http_status,
            url_hash,
            text_hash,
            prev_obs,
            ceiling_secs,
            stamp,
        );
        self.dirty_profiles.insert(host.to_string());
        self.save();
    }

    /// Record Pass-1 timing and whether Pass-2 reload helped or wasted time on
    /// `host` (and optionally its canonical `www.`/apex redirect sibling).
    pub fn note_browser_reload_outcome(
        &mut self,
        host: &str,
        canonical_host: Option<&str>,
        reloaded: bool,
        ok: bool,
        pass1_ms: u64,
        cold: bool,
    ) {
        if !route_memory_enabled() || route_memory_readonly() {
            return;
        }
        let profile = self.profiles.entry(host.to_string()).or_default();
        profile
            .browser
            .note_reload_outcome(reloaded, ok, pass1_ms, cold);
        self.dirty_profiles.insert(host.to_string());
        if let Some(canon) = canonical_host
            && !canon.eq_ignore_ascii_case(host)
            && Self::sibling_host(host).eq_ignore_ascii_case(canon)
        {
            let sib_key = canon.to_ascii_lowercase();
            let sib = self.profiles.entry(sib_key.clone()).or_default();
            sib.browser
                .note_reload_outcome(reloaded, ok, pass1_ms, cold);
            self.dirty_profiles.insert(sib_key);
        }
        self.save();
    }

    /// Record that Tier 2 rescued an HTTP 200 unhydrated SPA shell on `host`.
    pub fn note_browser_shell_rescue(&mut self, host: &str) {
        if !route_memory_enabled() || route_memory_readonly() {
            return;
        }
        let stamp = now();
        let profile = self.profiles.entry(host.to_string()).or_default();
        profile.browser.note_shell_rescue(stamp);
        self.dirty_profiles.insert(host.to_string());
        self.save();
    }

    /// Record a render-cache reuse hit for `host` (debounces disk flush to at
    /// most once every 5s so hot cache hits stay sub-millisecond).
    pub fn note_browser_render_reused(&mut self, host: &str) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static LAST_FLUSH: AtomicU64 = AtomicU64::new(0);
        if !route_memory_enabled() || route_memory_readonly() {
            return;
        }
        let profile = self.profiles.entry(host.to_string()).or_default();
        profile.browser.note_render_reused();
        self.dirty_profiles.insert(host.to_string());
        let current = now();
        let prev = LAST_FLUSH.load(Ordering::Relaxed);
        if current.saturating_sub(prev) >= 5
            && LAST_FLUSH
                .compare_exchange(prev, current, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
        {
            self.save();
        }
    }

    /// Record that a previously proven harvested rung failed to clear a live
    /// tier-1 read (forcing browser escalation): increments `harvest_broken` and
    /// clears `harvest_rung` so stale state does not keep stalling tier 1.
    pub fn note_browser_harvest_broken(&mut self, host: &str) {
        if !route_memory_enabled() || route_memory_readonly() {
            return;
        }
        let Some(profile) = self.profiles.get_mut(host) else {
            return;
        };
        if profile.browser.harvest_rung.is_some() {
            profile.browser.harvest_broken = profile.browser.harvest_broken.saturating_add(1);
            profile.browser.harvest_rung = None;
            self.dirty_profiles.insert(host.to_string());
            self.save();
        }
    }

    pub fn note_browser_harvest(&mut self, host: &str, rung: Option<&str>, kept: bool) {
        if !route_memory_enabled() || route_memory_readonly() {
            return;
        }
        let profile = self.profiles.entry(host.to_string()).or_default();
        if kept {
            profile.browser.harvest_proven = profile.browser.harvest_proven.saturating_add(1);
            if let Some(rung) = rung {
                profile.browser.harvest_rung = Some(rung.to_string());
            }
        } else if profile.browser.harvest_rung.is_some() {
            // A rung that was proven here and no longer holds: the host goes back
            // to needing the browser, and the count says so.
            profile.browser.harvest_broken = profile.browser.harvest_broken.saturating_add(1);
            profile.browser.harvest_rung = None;
        }
        self.dirty_profiles.insert(host.to_string());
        self.save();
    }

    /// Reset all tier-2 browser memory across every host in `ghost-state.json`
    /// and return every host that had browser/harvest history (so callers can
    /// also clear their harvested cookies and contracts from `v5/state.json`).
    pub fn reset_browser_all(&mut self) -> Vec<String> {
        let mut affected = Vec::new();
        for (host, profile) in &mut self.profiles {
            if profile.browser.attempts > 0
                || profile.browser.harvest_rung.is_some()
                || profile.browser.harvest_proven > 0
                || profile.browser.tightened_until > 0
            {
                affected.push(host.clone());
                profile.browser = crate::fetch::browser::policy::BrowserMemory::default();
                profile.wall_fail_streak = 0;
                profile.last_wall_fail = 0;
                profile.needs_tier2 = false;
                self.dirty_profiles.insert(host.clone());
            }
        }
        self.cleared_browser_all = true;
        self.save();
        affected
    }

    /// Surgically reset tier-2 browser, wall-streak, and backoff memory for one
    /// host so it starts fresh without touching any other host or warm lanes.
    pub fn reset_browser_host(&mut self, host: &str) -> bool {
        let host_low = host.to_ascii_lowercase();
        let existed = if let Some(profile) = self.profiles.get_mut(&host_low) {
            profile.browser = crate::fetch::browser::policy::BrowserMemory::default();
            profile.wall_fail_streak = 0;
            profile.last_wall_fail = 0;
            profile.needs_tier2 = false;
            true
        } else {
            false
        };
        self.dirty_profiles.insert(host_low.clone());
        self.cleared_browser_hosts.insert(host_low);
        self.save();
        existed
    }

    /// Clear only a `"contract"` harvest rung for `host` (used by
    /// `donsetch browser reset <host> --contracts`), leaving `"cookies"` harvest
    /// state, attempts, and render TTL untouched (#496).
    pub fn clear_contract_harvest_host(&mut self, host: &str) -> bool {
        let host_low = host.to_ascii_lowercase();
        let changed = if let Some(profile) = self.profiles.get_mut(&host_low)
            && profile.browser.harvest_rung.as_deref() == Some("contract")
        {
            profile.browser.harvest_rung = None;
            true
        } else {
            false
        };
        if changed {
            self.dirty_profiles.insert(host_low);
            self.save();
        }
        changed
    }

    /// Clear `"contract"` harvest rungs across all hosts (used by
    /// `donsetch browser reset --contracts`), leaving cookies and browser history intact (#496).
    pub fn clear_contract_harvest_all(&mut self) -> usize {
        let mut cleared = 0;
        for (host, profile) in &mut self.profiles {
            if profile.browser.harvest_rung.as_deref() == Some("contract") {
                profile.browser.harvest_rung = None;
                self.dirty_profiles.insert(host.clone());
                cleared += 1;
            }
        }
        if cleared > 0 {
            self.save();
        }
        cleared
    }
}

fn host_pressure_at(profile: &DomainProfile, now: u64) -> usize {
    profile
        .failures
        .iter()
        .filter(|(at, class)| {
            matches!(class, FailClass::Block | FailClass::RateLimited)
                && now
                    .checked_sub(*at)
                    .is_some_and(|age| age < IP_PRESSURE_WINDOW_SECS)
        })
        .count()
}

// ────────────────────────── tests ──────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave450_network_diagnostics_never_become_wall_routes() {
        let mut state = GhostState::default();
        let n = now();
        let profile = state.profiles.entry("offline.example".into()).or_default();
        profile.failures = [
            (n - 601, FailClass::Network),
            (n, FailClass::Block),
            (n, FailClass::Network),
            (n, FailClass::Network),
            (n, FailClass::Network),
        ]
        .into();
        assert_eq!(state.recent_network_failures("offline.example"), 3);
        assert_eq!(state.recent_host_pressure("offline.example"), 1);
        assert_eq!(state.recent_network_failures("other.example"), 0);
        assert!(!state.is_flaky("offline.example"));
        let p = state.profiles.get_mut("offline.example").unwrap();
        p.t1_samples = EWMA_MIN_SAMPLES;
        p.t1_ewma = 0.1;
        assert!(state.is_flaky("offline.example"));
        state
            .profiles
            .get_mut("offline.example")
            .unwrap()
            .needs_tier2 = true;
        assert!(!state.is_flaky("offline.example"));
    }

    #[test]
    fn ewma_math() {
        assert_eq!(ewma_update(1.0, 0, false), 0.0);
        assert_eq!(ewma_update(0.0, 0, true), 1.0);
        let v = ewma_update(1.0, 3, false);
        assert!((v - 0.7).abs() < 1e-6, "got {v}");
        let v = ewma_update(0.0, 3, true);
        assert!((v - 0.3).abs() < 1e-6, "got {v}");
    }

    #[test]
    fn failures_cap_and_network_errors_never_poison_wall_flags() {
        let mut state = GhostState::default();
        let host = "flaky-net.example";
        for _ in 0..40 {
            state.record_failure(host, FailClass::Network);
        }
        let p = state.profiles.get(host).unwrap();
        assert_eq!(p.failures.len(), FAILURES_PER_HOST);
        assert!(!p.needs_tier2);
        assert!(p.browser.ip_cooldown(now()).is_none());
    }

    #[test]
    fn ip_pressure_burst_arms_per_host_backoff_and_pauses_probes() {
        let mut state = GhostState::default();
        let host = "tightening.example";
        state.record_cold_walled(host, Some("datadome"));
        state.profiles.get_mut(host).unwrap().last_cold_check = now().saturating_sub(40_000);
        for _ in 0..IP_PRESSURE_BURST_LIMIT {
            state.record_failure(host, FailClass::Block);
        }
        let mem = state.browser_memory(host);
        assert!(
            mem.ip_cooldown(now()).is_some(),
            "burst must arm IP-health backoff"
        );
        assert!(
            state.probe_candidates(6 * 3600, 3).is_empty(),
            "background probes must skip a host under IP-health backoff"
        );
    }

    #[test]
    fn lru_evicts_coldest_past_cap() {
        let mut state = GhostState::default();
        state
            .profiles
            .insert("ancient.example".into(), DomainProfile::default());
        for i in 0..PROFILE_CAP {
            let p = DomainProfile {
                last_cold_check: 1_700_000_000 + i as u64,
                ..Default::default()
            };
            state.profiles.insert(format!("h{i}.example"), p);
        }
        assert_eq!(state.profiles.len(), PROFILE_CAP + 1);
        state.save();
        assert_eq!(state.profiles.len(), PROFILE_CAP);
        assert!(!state.profiles.contains_key("ancient.example"));
    }

    #[test]
    fn kill_switch_disables_record() {
        unsafe { std::env::set_var("DONSETCH_NO_ROUTE_MEMORY", "1") };
        let mut state = GhostState::default();
        let host = "walled.example";
        state.profiles.insert(
            host.into(),
            DomainProfile {
                needs_tier2: true,
                ..Default::default()
            },
        );
        state.record_cold_ok(host);
        assert_eq!(state.profiles.get(host).unwrap().fetch_count, 0);
        unsafe { std::env::remove_var("DONSETCH_NO_ROUTE_MEMORY") };
    }

    #[test]
    fn readonly_never_writes() {
        unsafe { std::env::set_var("DONSETCH_ROUTE_MEMORY_READONLY", "1") };
        let mut state = GhostState::default();
        let host = "walled2.example";
        state.profiles.insert(
            host.into(),
            DomainProfile {
                needs_tier2: true,
                last_cold_check: now(),
                ..Default::default()
            },
        );
        state.record_cold_ok(host);
        assert_eq!(state.profiles.get(host).unwrap().fetch_count, 0);
        state.record_failure(host, FailClass::Network);
        assert!(state.profiles.get(host).unwrap().failures.is_empty());
        unsafe { std::env::remove_var("DONSETCH_ROUTE_MEMORY_READONLY") };
    }

    #[test]
    fn probe_candidates_stalest_first_and_filtered() {
        let mut state = GhostState::default();
        let n = now();
        state.profiles.insert(
            "stale.example".into(),
            DomainProfile {
                needs_tier2: true,
                last_cold_check: n - 30_000,
                ..Default::default()
            },
        );
        state.profiles.insert(
            "staler.example".into(),
            DomainProfile {
                needs_tier2: true,
                last_cold_check: n - 40_000,
                ..Default::default()
            },
        );
        state.profiles.insert(
            "fresh.example".into(),
            DomainProfile {
                needs_tier2: true,
                last_cold_check: n - 10,
                ..Default::default()
            },
        );
        state.profiles.insert(
            "easy.example".into(),
            DomainProfile {
                last_cold_check: n - 99_999,
                ..Default::default()
            },
        );
        let c = state.probe_candidates(6 * 3600, 3);
        assert_eq!(c, vec!["staler.example", "stale.example"]);
        let one = state.probe_candidates(6 * 3600, 1);
        assert_eq!(one, vec!["staler.example"]);
    }

    #[test]
    fn probe_candidates_skip_hosts_the_rules_deny() {
        use crate::rules::{RuleAction, RuleSet, RulesSection, UrlRule};
        let mut state = GhostState::default();
        let n = now();
        for (host, age) in [
            ("www.walled.example", 90_000),
            ("stale.example", 40_000),
            ("other.example", 30_000),
        ] {
            state.profiles.insert(
                host.into(),
                DomainProfile {
                    needs_tier2: true,
                    last_cold_check: n - age,
                    ..Default::default()
                },
            );
        }
        let mut section = RulesSection::default();
        section.url.insert(
            "walled.example".into(),
            UrlRule {
                action: RuleAction::Deny,
                message: Some("use a real browser".into()),
                ..Default::default()
            },
        );
        let rules = RuleSet::compile(&section).unwrap();
        assert_eq!(
            state.probe_candidates_under(6 * 3600, 1, &rules),
            vec!["stale.example"]
        );
        assert_eq!(
            state.probe_candidates_under(6 * 3600, 3, &rules),
            vec!["stale.example", "other.example"]
        );
        assert_eq!(
            state.probe_candidates_under(6 * 3600, 1, &RuleSet::empty()),
            vec!["www.walled.example"]
        );
    }

    #[test]
    fn probe_inconclusive_rearms_without_touching_evidence() {
        let mut state = GhostState::default();
        let host = "walled.example";
        state.profiles.insert(
            host.into(),
            DomainProfile {
                needs_tier2: true,
                fetch_count: 5,
                last_cold_check: 1,
                ..Default::default()
            },
        );
        state.record_cold_walled(host, Some("cloudflare"));
        state.profiles.get_mut(host).unwrap().last_cold_check = 1;
        let before = state.profiles.get(host).unwrap().clone();
        state.record_probe_inconclusive(host);
        let after = state.profiles.get(host).unwrap();
        assert!(after.last_cold_check > before.last_cold_check);
        assert_eq!(after.needs_tier2, before.needs_tier2);
        assert_eq!(after.fetch_count, before.fetch_count);
        assert_eq!(after.t1_ewma, before.t1_ewma);
        assert_eq!(after.t1_samples, before.t1_samples);
        assert_eq!(after.walled_count, before.walled_count);
    }

    #[test]
    fn note_probe_counts() {
        let mut state = GhostState::default();
        state.note_probe();
        state.note_probe();
        assert_eq!(state.probes_total, 2);
    }

    #[test]
    fn note_probe_skips_when_readonly() {
        unsafe { std::env::set_var("DONSETCH_ROUTE_MEMORY_READONLY", "1") };
        let mut state = GhostState::default();
        state.note_probe();
        assert_eq!(state.probes_total, 0);
        unsafe { std::env::remove_var("DONSETCH_ROUTE_MEMORY_READONLY") };
    }

    // == personas ==

    fn test_caps() -> crate::persona::PersonaCaps {
        crate::persona::PersonaCaps {
            chrome_major: 150,
            platform: crate::profile::Platform::Linux,
            branded: true,
        }
    }

    #[test]
    fn persona_mints_once_and_stays_stable() {
        let mut state = GhostState::default();
        let caps = test_caps();
        let first = state.ensure_persona("example.com", &caps).unwrap().clone();
        let second = state.ensure_persona("example.com", &caps).unwrap().clone();
        assert_eq!(first, second);
        assert_eq!(first.generation, 1);
        assert!(first.quarantined_at.is_none());
    }

    #[test]
    fn quarantined_persona_is_replaced_never_resurrected() {
        let mut state = GhostState::default();
        let caps = test_caps();
        let burned = state.ensure_persona("example.com", &caps).unwrap().clone();
        state.quarantine_persona("example.com", "detected by scorecard");
        let fresh = state.ensure_persona("example.com", &caps).unwrap().clone();
        assert_eq!(fresh.generation, burned.generation + 1);
        assert_ne!(fresh.entropy_seed, burned.entropy_seed);
        assert!(fresh.quarantined_at.is_none());
        assert!(fresh.coherent(&caps));
    }

    #[test]
    fn drifted_persona_remints_on_ensure() {
        let mut state = GhostState::default();
        let old_caps = test_caps();
        state.ensure_persona("example.com", &old_caps).unwrap();
        let new_caps = crate::persona::PersonaCaps {
            chrome_major: 151,
            ..test_caps()
        };
        let p = state.ensure_persona("example.com", &new_caps).unwrap();
        assert_eq!(p.chrome_major, 151);
        assert_eq!(p.generation, 2);
    }

    #[test]
    fn personas_respect_route_memory_switches() {
        let mut state = GhostState::default();
        let caps = test_caps();
        unsafe { std::env::set_var("DONSETCH_NO_ROUTE_MEMORY", "1") };
        assert!(state.ensure_persona("x.example", &caps).is_none());
        assert!(state.personas.is_empty());
        state.quarantine_persona("x.example", "should be a no-op");
        unsafe { std::env::remove_var("DONSETCH_NO_ROUTE_MEMORY") };
    }

    #[test]
    fn personas_survive_serde_roundtrip_and_evict_with_profiles() {
        let mut state = GhostState::default();
        let caps = test_caps();
        state.ensure_persona("a.example", &caps).unwrap();
        let json = serde_json::to_string(&state).unwrap();
        let back: GhostState = serde_json::from_str(&json).unwrap();
        assert!(back.personas.contains_key("a.example"));
        let mut state = GhostState::default();
        state.personas.insert(
            "ancient.example".into(),
            crate::persona::Persona::mint("ancient.example", &caps, 1, 1),
        );
        state
            .profiles
            .insert("ancient.example".into(), DomainProfile::default());
        for i in 0..PROFILE_CAP {
            let p = DomainProfile {
                last_cold_check: 1_700_000_000 + i as u64,
                ..Default::default()
            };
            state.profiles.insert(format!("h{i}.example"), p);
        }
        state.save();
        assert_eq!(state.profiles.len(), PROFILE_CAP);
        assert!(!state.personas.contains_key("ancient.example"));
    }

    #[test]
    fn old_state_json_migrates_with_defaults() {
        // A legacy v3/v4 state file carrying retired cookie-vault fields must
        // deserialize cleanly without errors and preserve live fields.
        let old = r#"{"fetch_count":3,"walled_count":1,"needs_tier2":true,
            "warm_ok_count":0,"warm_fail_streak":0,"warm_fail_count":0,
            "solve_fail_streak":0,"solve_fail_cooldown_until":0,
            "wall_fail_streak":0,"cookies":[],"cookies_updated_at":0,
            "wall_vendor":null,"last_cold_check":0,"last_wall_fail":0}"#;
        let p: DomainProfile = serde_json::from_str(old).unwrap();
        assert_eq!(p.t1_ewma, 1.0);
        assert_eq!(p.t1_samples, 0);
        assert!(p.failures.is_empty());
        assert!(p.needs_tier2);
        assert_eq!(p.fetch_count, 3);
    }

    #[test]
    fn cold_ok_clears_needs_tier2_and_wall_streak() {
        let mut s = GhostState::default();
        s.record_cold_walled("walled.com", Some("cloudflare"));
        s.record_cold_walled("walled.com", Some("cloudflare"));
        assert!(s.profiles["walled.com"].needs_tier2);
        assert_eq!(s.profiles["walled.com"].wall_fail_streak, 2);
        s.record_cold_ok("walled.com");
        let p = &s.profiles["walled.com"];
        assert!(!p.needs_tier2);
        assert_eq!(p.wall_fail_streak, 0);
        assert!(p.wall_vendor.is_none());
    }

    #[test]
    fn cold_walled_marks_the_wall_and_stores_the_vendor() {
        let mut s = GhostState::default();
        s.record_cold_walled("hard.com", Some("cloudflare"));
        let p = &s.profiles["hard.com"];
        assert!(p.needs_tier2);
        assert_eq!(p.walled_count, 1);
        assert_eq!(p.wall_vendor.as_deref(), Some("cloudflare"));
        assert_eq!(p.wall_fail_streak, 1);
    }

    #[test]
    fn solve_cooldown_backoff_caps_at_two_hours() {
        assert_eq!(solve_cooldown_secs(2), 15 * 60);
        assert_eq!(solve_cooldown_secs(3), 30 * 60);
        assert_eq!(solve_cooldown_secs(4), 60 * 60);
        assert_eq!(solve_cooldown_secs(5), 120 * 60);
        assert_eq!(solve_cooldown_secs(9), 120 * 60, "hard cap");
    }

    #[test]
    fn route_stats_counts_harvested_and_tier2_cooldowns() {
        let mut s = GhostState::default();
        s.note_browser_render("a.example", true, 3000, None, None, 1, Some(99), None, 900);
        s.note_browser_harvest("a.example", Some("contract"), true);
        s.note_browser_render_reused("a.example");
        s.note_browser_render(
            "b.example",
            false,
            2000,
            Some("akamai"),
            Some(429),
            2,
            None,
            None,
            900,
        );
        let (hosts, _walled, warm, cooldowns, _flaky) = s.route_stats();
        assert_eq!(hosts, 2);
        assert_eq!(warm, 1, "harvested host counts as warm");
        assert_eq!(cooldowns, 1, "429 IP-health backoff counts as cooldown");
        assert_eq!(s.browser_memory("a.example").render_reused, 1);
    }

    #[test]
    fn concurrent_process_merge_keeps_untouched_hosts_and_honors_browser_resets() {
        let mut proc_a = GhostState::default();
        proc_a.note_browser_render("alpha.test", true, 2000, None, None, 1, Some(10), None, 900);
        proc_a.note_browser_harvest("alpha.test", Some("cookies"), true);

        let mut disk = GhostState::default();
        disk.note_browser_render("beta.test", true, 3000, None, None, 2, Some(20), None, 900);
        disk.note_browser_harvest("beta.test", Some("contract"), true);

        // Process A saves without touching beta.test: merge keeps BOTH hosts.
        proc_a.merge_with_disk(&disk);
        assert_eq!(proc_a.browser_memory("alpha.test").ok, 1);
        assert_eq!(proc_a.browser_memory("beta.test").ok, 1);
        assert_eq!(
            proc_a.browser_memory("beta.test").harvest_rung.as_deref(),
            Some("contract")
        );

        // Surgical reset on beta.test clears beta.test without touching alpha.test.
        proc_a.reset_browser_host("beta.test");
        proc_a.merge_with_disk(&disk);
        assert_eq!(proc_a.browser_memory("beta.test").ok, 0);
        assert_eq!(proc_a.browser_memory("beta.test").harvest_rung, None);
        assert_eq!(proc_a.browser_memory("alpha.test").ok, 1);
    }

    #[test]
    fn reliability_human_refusal_is_scoped_and_never_stores_url_tokens() {
        let mut state = GhostState::default();
        let url = "https://example.com/blocked?token=OWNED-DO-NOT-STORE";
        state.record_human_wall("example.com", url, "direct", &state.session_stamp());
        assert!(state.human_wall_age("example.com", url, "direct").is_some());
        assert!(
            state
                .human_wall_age("example.com", "https://example.com/other", "direct")
                .is_none()
        );
        assert!(
            state
                .human_wall_age("example.com", url, "other-route")
                .is_none()
        );
        assert!(
            !serde_json::to_string(&state)
                .unwrap()
                .contains("OWNED-DO-NOT-STORE")
        );
        state.session_revision = Some("changed-login-cookie-identity".into());
        assert!(state.human_wall_age("example.com", url, "direct").is_none());
        state.record_human_wall("example.com", url, "direct", &state.session_stamp());
        state
            .profiles
            .get_mut("example.com")
            .unwrap()
            .human_wall
            .as_mut()
            .unwrap()
            .observed_at = now() + 100;
        assert!(state.human_wall_age("example.com", url, "direct").is_none());
        state
            .profiles
            .get_mut("example.com")
            .unwrap()
            .human_wall
            .as_mut()
            .unwrap()
            .observed_at = now() - 301;
        assert!(state.human_wall_age("example.com", url, "direct").is_none());
    }
}
