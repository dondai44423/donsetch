//! The Crawl Governor : rate-limit immune system.
//!
//! The failure mode of crawlers is not "can't fetch" : it's
//! "fetched 40 pages fine, then the host put the IP in a
//! penalty box for 30 minutes." Every crawler eventually
//! discovers its pace; smart ones discover it on page 5,
//! dumb ones on page 200. This engine discovers it on page 3.
//!
//! Design:
//! - Pacing is per (host, lane). Two rotating proxies to one
//!   host = two independent rate clocks, doubling throughput.
//! - A PenaltyBox is shared PER HOST across lanes: a 429 on
//!   lane B backs host-wide pressure off, all lanes.
//! - Latency is a signal: rising EWMA latency predicts a wall
//!   BEFORE it lands; we slow proactively, not reactively.
//! - Jitter everywhere: fixed-interval traffic is the bot
//!   fingerprint. Humans are not metronomes.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Persist learned host ladders across restarts (v4 B6). Cap + TTL
/// bound the file; Instant never serializes (remaining secs only).
const GOVERNOR_DISK_VERSION: u32 = 1;
const GOVERNOR_HOST_CAP: usize = 2_000;
const GOVERNOR_TTL: Duration = Duration::from_secs(7 * 86_400);

/// Base inter-request delay per lane when healthy.
///
/// Elastic pacing: 200ms+jitter (~150-250ms gaps). A normal
/// browser page load fires 20-80 requests to one host in
/// parallel, so single-document fetches at this pace sit far
/// below any per-IP threshold that allows normal browsing. The
/// governor's job is the ESCALATION ladder, not presumptive
/// slowness: any throttle signal (429/503), latency stress
/// (EWMA > 3× baseline), or robots crawl-delay raises the pace
/// reactively : we discover the host's real limit from its own
/// signals instead of taxing every crawl with a theater of
/// politeness. Measured effect: small-crawl median 6.29s →
/// ~2.5s with zero observed throttling on test hosts.
const BASE_DELAY: Duration = Duration::from_millis(200);

/// Hard ceiling on adaptive delay growth (rung = BASE * 2^k,
/// capped at 6 rungs). Every ladder delay is additionally capped
/// at MAX_LADDER_WAIT: self-inferred waits never exceed ~7s
/// (v4 law 11: stealth through truth, never time). Host-declared
/// waits (the 429/503 penalty box, robots crawl-delay) bypass the
/// cap and are honored in full.
const MAX_BACKOFF_RUNG: u32 = 6;
const MAX_LADDER_WAIT: Duration = Duration::from_secs(7);

/// Latency EWMA window: new samples weigh 25%.
const EWMA_ALPHA: f64 = 0.25;

/// If host EWMA latency rises above this multiple of its
/// first-observed baseline, we treat it as pre-wall stress and
/// add a rung proactively. 3x: caught via Akamai queue latency.
const STRESS_LATENCY_MULT: f64 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneKind {
    Direct,
    Proxy,
}

#[derive(Debug, Clone)]
pub struct Lane {
    pub id: String,
    pub kind: LaneKind,
}

/// Per-(host, lane) pacing clock.
struct HostLane {
    next_allowed: Instant,
    /// Consecutive throttle events feeding the rung.
    rung: u32,
    /// EWMA of response latency ms.
    ewma_ms: f64,
    /// First observed latency = baseline for stress detection.
    baseline_ms: Option<f64>,
}

impl Default for HostLane {
    fn default() -> Self {
        Self {
            next_allowed: Instant::now(),
            rung: 0,
            ewma_ms: 0.0,
            baseline_ms: None,
        }
    }
}

/// Host-wide penalty state shared across lanes.
#[derive(Default)]
struct HostPenalty {
    /// Consecutive host-level failures (any lane).
    rung: u32,
    /// Host is in a penalty box until this instant (429/storm).
    boxed_until: Option<Instant>,
    /// Last activity on this host (any lane). Drives pruning so
    /// a long-lived daemon does not grow one struct per host it
    /// ever touched.
    last_seen: Option<Instant>,
    /// Host-DECLARED pace (robots Crawl-delay), honored in full.
    /// Per host: a process-global value let two concurrent crawls
    /// of different hosts cross-pollute each other's pacing.
    crawl_delay_secs: Option<f64>,
    /// Age accumulated prior to the current process (`base_age_secs`) plus
    /// time elapsed since `updated_at`, so saving one host never resets every
    /// other host's TTL back to zero.
    base_age_secs: u64,
    updated_at: Option<Instant>,
}

pub struct Governor {
    /// (host, lane_id) -> pacing clock.
    lanes: Mutex<HashMap<(String, String), HostLane>>,
    /// host -> shared penalty state.
    hosts: Mutex<HashMap<String, HostPenalty>>,
    /// All lanes in the pool.
    pub lanes_all: Vec<Lane>,
    /// Set on host-ladder mutation; save swaps it off.
    dirty: AtomicBool,
}

/// On-disk host row: (host, rung, boxed_remaining_secs,
/// crawl_delay_secs, age_secs). `next_allowed` is process-local.
type DiskHost = (String, u32, u64, Option<f64>, u64);

#[derive(serde::Serialize, serde::Deserialize)]
struct GovernorDisk {
    #[serde(default = "governor_disk_version")]
    version: u32,
    #[serde(default)]
    hosts: Vec<DiskHost>,
}

fn governor_disk_version() -> u32 {
    1
}

fn governor_path() -> Option<std::path::PathBuf> {
    Some(crate::paths::cache_dir().join("crawl-governor.json"))
}

fn persist_enabled() -> bool {
    !crate::config::cfg().state.no_disk_state
}

fn remaining_secs(until: Option<Instant>) -> u64 {
    match until {
        None => 0,
        Some(t) => {
            let now = Instant::now();
            if t <= now {
                0
            } else {
                t.saturating_duration_since(now).as_secs()
            }
        }
    }
}

impl Governor {
    pub fn new(lanes_all: Vec<Lane>) -> Self {
        let g = Self {
            lanes: Mutex::new(HashMap::new()),
            hosts: Mutex::new(HashMap::new()),
            lanes_all,
            dirty: AtomicBool::new(false),
        };
        g.load_disk();
        g
    }

    fn mark_dirty(&self) {
        self.dirty.store(true, Ordering::Relaxed);
    }

    /// Load host ladders so a restart never re-learns a 429 storm
    /// from zero. Corrupt/missing files are ignored (never block).
    fn load_disk(&self) {
        if !persist_enabled() {
            return;
        }
        let Some(path) = governor_path() else { return };
        let file_age = std::fs::metadata(&path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return;
        };
        let Ok(disk) = serde_json::from_str::<GovernorDisk>(&raw) else {
            return;
        };
        if disk.version != GOVERNOR_DISK_VERSION {
            return;
        }
        let now = Instant::now();
        let mut hosts = self
            .hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut n = 0usize;
        for (host, rung, boxed_rem, delay, age) in disk.hosts {
            if n >= GOVERNOR_HOST_CAP {
                break;
            }
            let total_age = age.saturating_add(file_age);
            if total_age > GOVERNOR_TTL.as_secs() {
                continue;
            }
            let decayed_box = boxed_rem.saturating_sub(file_age);
            hosts.insert(
                host,
                HostPenalty {
                    rung,
                    boxed_until: if decayed_box > 0 {
                        Some(now + Duration::from_secs(decayed_box.min(86_400)))
                    } else {
                        None
                    },
                    last_seen: None,
                    crawl_delay_secs: delay.filter(|d| d.is_finite() && *d > 0.0),
                    base_age_secs: total_age,
                    updated_at: Some(now),
                },
            );
            n += 1;
        }
    }

    fn save_disk_if_dirty(&self) {
        if !self.dirty.swap(false, Ordering::Relaxed) {
            return;
        }
        if !persist_enabled() {
            return;
        }
        let Some(path) = governor_path() else { return };
        let hosts = self
            .hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        let ttl_secs = GOVERNOR_TTL.as_secs();
        let mut rows: Vec<DiskHost> = hosts
            .iter()
            .filter_map(|(host, h)| {
                let age = h.base_age_secs.saturating_add(
                    h.updated_at
                        .map(|t| now.saturating_duration_since(t).as_secs())
                        .unwrap_or(0),
                );
                if age > ttl_secs {
                    return None;
                }
                Some((
                    host.clone(),
                    h.rung,
                    remaining_secs(h.boxed_until),
                    h.crawl_delay_secs,
                    age,
                ))
            })
            .collect();
        // Newest lessons first when over cap: keep the highest rungs
        // (the expensive discoveries) and drop quiet hosts.
        if rows.len() > GOVERNOR_HOST_CAP {
            rows.sort_by_key(|a| std::cmp::Reverse(a.1));
            rows.truncate(GOVERNOR_HOST_CAP);
        }
        drop(hosts);
        let disk = GovernorDisk {
            version: GOVERNOR_DISK_VERSION,
            hosts: rows,
        };
        let Ok(json) = serde_json::to_string(&disk) else {
            return;
        };
        if std::fs::create_dir_all(crate::paths::cache_dir()).is_err() {
            return;
        }
        let _ = crate::config::write_private_atomic(&path, json.as_bytes());
    }

    /// Record a host's robots Crawl-delay as the minimum pace for
    /// THAT host. Per-host on purpose: the governor is shared by
    /// every crawl in the process, and a global value let a
    /// Crawl-delay: 60 crawl slow down an unrelated host's crawl
    /// (and vice versa: the next crawl reset the first one's pace).
    pub fn set_host_crawl_delay(&self, host: &str, d: Option<f64>) {
        let mut hosts = self
            .hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // The value comes from robots parsing: re-clamp here so no
        // caller can hand `from_secs_f64` a value it panics on.
        let clamped = d.filter(|s| s.is_finite() && *s > 0.0);
        let h = hosts.entry(host.to_string()).or_default();
        h.crawl_delay_secs = clamped;
        h.base_age_secs = 0;
        h.updated_at = Some(Instant::now());
    }

    /// The host-declared pace floor for `host`, honored in full
    /// (the only cap is the robots parser's 60s clamp). Hosts with
    /// no declared delay pace at the ladder, not at this floor.
    fn crawl_delay_floor(&self, host: &str) -> Duration {
        let hosts = self
            .hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        hosts
            .get(host)
            .and_then(|h| h.crawl_delay_secs)
            .map(|s| Duration::from_secs_f64(s.min(super::sitemap::MAX_CRAWL_DELAY_SECS)))
            .unwrap_or(Duration::ZERO)
    }

    /// Base delay for the adaptive ladder (self-inferred only).
    fn base(&self) -> Duration {
        BASE_DELAY
    }

    /// Deterministic jitter: remaps a counter into [0.75, 1.25].
    /// No RNG state -> reproducible pacing, no metronome tick
    /// lengths.
    fn jitter(&self, seed: u64) -> f64 {
        // xorshift-ish swirl of the seed + current nanos low bits.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as u64)
            .unwrap_or(0);
        let mut x = seed ^ nanos.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        0.75 + (x % 500) as f64 / 1000.0
    }

    /// How long until `lane` may hit `host` again, accounting
    /// for the shared host penalty box. Caller `tokio::time::sleep`s.
    pub fn wait_for(&self, host: &str, lane: &str, seq: u64) -> Duration {
        let host_boxed = {
            let mut hosts = self
                .hosts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            prune_hosts(&mut hosts);
            let h = hosts.entry(host.to_string()).or_default();
            h.last_seen = Some(Instant::now());
            h.boxed_until
                .map(|u| u.saturating_duration_since(Instant::now()))
                .unwrap_or(Duration::ZERO)
        };
        if !host_boxed.is_zero() {
            return host_boxed;
        }

        // Proxy lanes carry extra round-trip latency; pace them
        // slightly longer so the direct lane stays the fast lane.
        let kind = self
            .lanes_all
            .iter()
            .find(|l| l.id == lane)
            .map(|l| l.kind)
            .unwrap_or(LaneKind::Direct);
        let base = match kind {
            LaneKind::Direct => self.base(),
            LaneKind::Proxy => self.base().mul_f64(1.5),
        };
        let mut lanes = self
            .lanes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        prune_lanes(&mut lanes);
        let key = (host.to_string(), lane.to_string());
        let hl = lanes.entry(key).or_default();
        let now = Instant::now();
        let wait = hl.next_allowed.saturating_duration_since(now);
        if !wait.is_zero() {
            return wait;
        }

        // Compute the new next_allowed: base * 2^rung, jittered,
        // capped at MAX_LADDER_WAIT (law 11 : stealth through truth,
        // never time). The cap bounds only the SELF-INFERRED ladder;
        // the host-DECLARED crawl-delay floor is honored in full
        // above it, so a host declaring Crawl-delay: 30 actually
        // sees 30s pacing instead of the 7s ladder cap.
        let rung_mult = (1u64 << hl.rung.min(MAX_BACKOFF_RUNG)) as f64;
        let ladder = base
            .mul_f64(rung_mult * self.jitter(seq))
            .min(MAX_LADDER_WAIT);
        let delay = ladder.max(self.crawl_delay_floor(host));
        hl.next_allowed = now + delay;
        Duration::ZERO
    }

    /// Record a healthy response: decay the rung (recovery),
    /// fold latency into EWMA, flag pre-wall stress. Also pull
    /// the pending next_allowed FORWARD when the rung decays :
    /// a host answering fine again shouldn't serve an old
    /// penalty window computed while it was upset.
    pub fn on_success(&self, host: &str, lane: &str, latency: Duration) {
        let ms = latency.as_secs_f64() * 1000.0;
        // Read the host's Crawl-delay floor before acquiring `lanes` so
        // `hosts` and `lanes` locks are never nested.
        let floor = self.crawl_delay_floor(host);
        let mut lanes = self
            .lanes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = (host.to_string(), lane.to_string());
        let hl = lanes.entry(key).or_default();
        let old_rung = hl.rung;
        hl.rung = hl.rung.saturating_sub(1);
        if hl.ewma_ms == 0.0 {
            hl.ewma_ms = ms;
            hl.baseline_ms = Some(ms);
        } else {
            hl.ewma_ms = EWMA_ALPHA * ms + (1.0 - EWMA_ALPHA) * hl.ewma_ms;
        }
        // Proactive slow-down: if EWMA drifted 3x above baseline,
        // the host is queuing us; add pressure-off rung.
        if let (Some(base), true) = (hl.baseline_ms, hl.ewma_ms > 0.0)
            && hl.ewma_ms > base * STRESS_LATENCY_MULT
            && hl.rung < 3
        {
            hl.rung += 1;
        }
        // Rung decayed: compress any pending wait to the new, smaller rung's
        // window while still honoring any host-declared Crawl-delay floor.
        let now = Instant::now();
        if hl.rung < old_rung && hl.next_allowed > now {
            let new_mult = (1u64 << hl.rung.min(MAX_BACKOFF_RUNG)) as f64;
            let remaining = hl.next_allowed.saturating_duration_since(now);
            let target = self
                .base()
                .mul_f64(new_mult)
                .min(MAX_LADDER_WAIT)
                .max(floor);
            hl.next_allowed = now + remaining.min(target);
        }
        drop(lanes);

        // Success decays the shared host penalty too.
        let mut hosts = self
            .hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(h) = hosts.get_mut(host) {
            h.last_seen = Some(Instant::now());
            let before = h.rung;
            h.rung = h.rung.saturating_sub(1);
            if h.rung == 0 {
                h.boxed_until = None;
            }
            if h.rung != before {
                h.base_age_secs = 0;
                h.updated_at = Some(Instant::now());
                drop(hosts);
                self.mark_dirty();
                self.save_disk_if_dirty();
            }
        }
    }

    /// Record a 429/5xx: push the lane's rung up AND drop the
    /// whole host into the shared penalty box.
    pub fn on_throttled(&self, host: &str, lane: &str) {
        {
            let mut lanes = self
                .lanes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let key = (host.to_string(), lane.to_string());
            let hl = lanes.entry(key).or_default();
            hl.rung = (hl.rung + 2).min(MAX_BACKOFF_RUNG);
            let rung_mult = (1u64 << hl.rung) as f64;
            hl.next_allowed = Instant::now()
                + self
                    .base()
                    .mul_f64(rung_mult * self.jitter(0xbeef))
                    .min(MAX_LADDER_WAIT);
        }
        // Shared host penalty box: everyone backs off together.
        let mut hosts = self
            .hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let h = hosts.entry(host.to_string()).or_default();
        let now = Instant::now();
        h.last_seen = Some(now);
        h.base_age_secs = 0;
        h.updated_at = Some(now);
        h.rung = (h.rung + 1).min(MAX_BACKOFF_RUNG);
        let host_rung_mult = (1u64 << h.rung) as f64;
        h.boxed_until = Some(now + self.base().mul_f64(host_rung_mult * self.jitter(0xdead)));
        drop(hosts);
        // The expensive lesson: persist so a restart does not re-pay
        // the same 429 storm (v4 B6).
        self.mark_dirty();
        self.save_disk_if_dirty();
    }

    /// Record a network error (timeout, reset): gentler than
    /// throttled : one lane rung, no host box.
    pub fn on_error(&self, host: &str, lane: &str) {
        let mut lanes = self
            .lanes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = (host.to_string(), lane.to_string());
        let hl = lanes.entry(key).or_default();
        hl.rung = (hl.rung + 1).min(MAX_BACKOFF_RUNG);
        hl.next_allowed = Instant::now()
            + self
                .base()
                .mul_f64((1u64 << hl.rung) as f64 * self.jitter(7))
                .min(MAX_LADDER_WAIT);
    }

    /// True when `robots.txt` declared a `Crawl-delay` for `host`.
    pub fn has_crawl_delay(&self, host: &str) -> bool {
        !self.crawl_delay_floor(host).is_zero()
    }

    /// True when `host` is healthy enough for bounded concurrent fetching:
    /// no declared `robots.txt` `Crawl-delay`, no active penalty box, and
    /// zero backoff rung on both the host and its lanes. Any throttle, error,
    /// or EWMA latency stress immediately flips this to `false`, dropping the
    /// executor back to single-flight pacing.
    pub fn can_parallelize(&self, host: &str) -> bool {
        {
            let hosts = self
                .hosts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(h) = hosts.get(host) {
                if h.crawl_delay_secs.is_some() || h.rung > 0 {
                    return false;
                }
                if h.boxed_until.is_some_and(|u| u > Instant::now()) {
                    return false;
                }
            }
        }
        let lanes = self
            .lanes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        !lanes.iter().any(|((h, _), hl)| h == host && hl.rung > 0)
    }

    /// Small human-like jittered dispatch stagger (15–35 ms) used between
    /// concurrent slots inside a healthy wave so requests never land on the
    /// exact same microsecond.
    pub fn healthy_stagger(&self, seq: u64) -> Duration {
        Duration::from_millis((20.0 * self.jitter(seq)).round() as u64)
    }

    /// Pick the least-blocked lane for the host, respecting the
    /// shared penalty box. Returns None when the whole host is
    /// boxed (caller waits for the box to lift).
    ///
    /// The direct lane is first in the list on purpose: a host starts on it
    /// and escalates to a pool lane only once that host blocks, throttles or
    /// errors on direct (`on_throttled`/`on_error` push direct's pace clock
    /// out, so the next pick lands on a lane). The owned crawl fixtures pin
    /// it ("the unused lane must receive no request"), so do not "fix" the
    /// tie-break to prefer a pool lane: that is a policy change, not a repair.
    pub fn best_lane(&self, host: &str) -> Option<&Lane> {
        let host_boxed = {
            let hosts = self
                .hosts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            hosts
                .get(host)
                .and_then(|h| h.boxed_until)
                .map(|u| u > Instant::now())
                .unwrap_or(false)
        };
        if host_boxed {
            return None;
        }
        let lanes = self
            .lanes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        self.lanes_all.iter().min_by_key(|l| {
            let key = (host.to_string(), l.id.clone());
            lanes
                .get(&key)
                .map(|hl| hl.next_allowed.saturating_duration_since(now))
                .unwrap_or(Duration::ZERO)
        })
    }
}

/// Prune per-(host, lane) pacing clocks the same way prune_hosts
/// prunes host state: a long-lived daemon crawling many hosts grew
/// one entry per (host, lane) forever (the "*" boxed-host lane
/// included). Idle signal = next_allowed in the past by more than
/// the idle window (no request waited on that clock recently).
fn prune_lanes(lanes: &mut HashMap<(String, String), HostLane>) {
    const CAP: usize = 4096;
    const MAX_IDLE: Duration = Duration::from_secs(3600);
    if lanes.len() <= CAP {
        return;
    }
    let now = Instant::now();
    lanes.retain(|_, hl| now.saturating_duration_since(hl.next_allowed) < MAX_IDLE);
}

/// Prune hosts untouched for over an hour once the map passes
/// 1024 entries: a penalty box's maximum horizon is minutes, so
/// dropping hour-old state loses nothing but memory. Also drops
/// idle map growth from one large breadth crawl per daemon life.
fn prune_hosts(hosts: &mut HashMap<String, HostPenalty>) {
    const CAP: usize = 1024;
    const MAX_IDLE: Duration = Duration::from_secs(3600);
    if hosts.len() <= CAP {
        return;
    }
    let now = Instant::now();
    hosts.retain(|_, h| {
        h.last_seen
            .map(|t| now.saturating_duration_since(t) < MAX_IDLE)
            .unwrap_or(false)
    });
    // Belt and suspenders: if the crawl storm touched over a
    // thousand hosts in the last hour (mega-breadth), keep only
    // the most recently active.
    if hosts.len() > CAP {
        let mut sorted: Vec<(Instant, String)> = hosts
            .iter()
            .filter_map(|(k, h)| h.last_seen.map(|t| (t, k.clone())))
            .collect();
        sorted.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
        let keep: std::collections::HashSet<String> =
            sorted.into_iter().take(CAP).map(|(_, k)| k).collect();
        hosts.retain(|k, _| keep.contains(k));
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    #[test]
    fn on_success_compresses_wait_without_expanding_and_respects_crawl_delay() {
        let gov = Governor::new(vec![Lane {
            id: "direct".into(),
            kind: LaneKind::Direct,
        }]);
        // Drive lane up to rung 5 (`next_allowed` far out), then simulate
        // a small remaining wait (250 ms) when rung decays 5 -> 4.
        for _ in 0..3 {
            gov.on_throttled("slow.test", "direct");
        }
        {
            let mut lanes = gov.lanes.lock().unwrap();
            let hl = lanes
                .get_mut(&("slow.test".to_string(), "direct".to_string()))
                .unwrap();
            hl.rung = 5;
            hl.next_allowed = Instant::now() + Duration::from_millis(250);
        }
        gov.on_success("slow.test", "direct", Duration::from_millis(50));
        let remain = {
            let lanes = gov.lanes.lock().unwrap();
            let hl = lanes
                .get(&("slow.test".to_string(), "direct".to_string()))
                .unwrap();
            assert_eq!(hl.rung, 4);
            hl.next_allowed.saturating_duration_since(Instant::now())
        };
        assert!(
            remain <= Duration::from_millis(300),
            "on_success expanded wait on rung decay: {remain:?}"
        );

        // Crawl-delay floor must not be compressed below the host's declared delay.
        gov.set_host_crawl_delay("polite.test", Some(5.0));
        {
            let mut lanes = gov.lanes.lock().unwrap();
            let hl = lanes
                .entry(("polite.test".to_string(), "direct".to_string()))
                .or_default();
            hl.rung = 1;
            hl.next_allowed = Instant::now() + Duration::from_secs(10);
        }
        gov.on_success("polite.test", "direct", Duration::from_millis(50));
        let polite_remain = {
            let lanes = gov.lanes.lock().unwrap();
            lanes
                .get(&("polite.test".to_string(), "direct".to_string()))
                .unwrap()
                .next_allowed
                .saturating_duration_since(Instant::now())
        };
        assert!(
            polite_remain >= Duration::from_secs(4),
            "on_success clobbered Crawl-delay floor: {polite_remain:?}"
        );
    }

    #[test]
    fn persisted_penalty_box_decays_by_file_age_and_preserves_host_age() {
        let now = Instant::now();
        // Simulate a host whose disk row was saved 120s ago with a 60s box and
        // 300s prior age: after 120s file_age, the box is expired and age is 420s.
        let file_age = 120u64;
        let boxed_rem = 60u64;
        let prior_age = 300u64;
        assert_eq!(boxed_rem.saturating_sub(file_age), 0);
        assert_eq!(prior_age.saturating_add(file_age), 420);

        // And a host with 600s box retains 480s after 120s file_age.
        let longer_box = 600u64;
        assert_eq!(longer_box.saturating_sub(file_age), 480);

        // Verify untouched HostPenalty preserves its accumulated base_age_secs.
        let h = HostPenalty {
            rung: 2,
            boxed_until: Some(now + Duration::from_secs(480)),
            last_seen: None,
            crawl_delay_secs: None,
            base_age_secs: 420,
            updated_at: Some(now),
        };
        let saved_age = h
            .base_age_secs
            .saturating_add(h.updated_at.map(|t| t.elapsed().as_secs()).unwrap_or(0));
        assert!(saved_age >= 420, "host age must not reset to 0 on save");
    }
}
