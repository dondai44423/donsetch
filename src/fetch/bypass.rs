//! Anti-bot bypass fetch (v3.4): when the local stack hits a hard
//! wall, hand the URL to Bright Data's Web Unlocker API, which solves
//! the anti-bot challenge server-side and returns the rendered HTML.

//! This is the paid upgrade path for advanced users. It is strictly
//! opt-in: configure a key via `donsetch keys add unlocker <key>`,
//! optionally with a `::zone` suffix (default zone: `web_unlocker1`).
//! With no key, this module is inert: behavior is identical to
//! previous releases.

//! Billing: Bright Data bills only successful unlocks (standard zone
//! mode). Failures are free. Guardrails: daily cap, hard timeout,
//! and an explicit off switch : so no silent spend.

//! Env:
//!   DONSETCH_BYPASS=0                      disable bypass entirely
//!   DONSETCH_BYPASS_MAX_DAILY=<n>           max unlock calls per day (default 50)
//!   DONSETCH_BYPASS_TIMEOUT_SECS=<n>        per-request timeout (default 120)
//!   DONSETCH_BYPASS_RENDER=1               force JS render via unlocker browser
//!   DONSETCH_UNLOCKER_ZONE=<zone>           default zone when key has no ::zone
//!   DONSETCH_BYPASS_ENDPOINT=<url>          test hook: override API endpoint
//!   DONSETCH_BYPASS_CACHE_TTL_SECS=<n>      solve-cache TTL (default 21600, 0 disables)
//!   DONSETCH_BYPASS_CACHE_MAX_ENTRIES=<n>   solve-cache size cap (default 200)
//!   DONSETCH_BYPASS_CACHE=0                disable the solve-cache

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::search::byok::store::{ByokConfig, KeyState};
use base64::Engine;

pub const DEFAULT_ZONE: &str = "web_unlocker1";
const PROD_ENDPOINT: &str = "https://api.brightdata.com/request";

/// Parsed runtime config. All values come from env at call time.
pub struct BypassConfig {
    pub enabled: bool,
    pub max_daily: u32,
    pub timeout: Duration,
    pub render: bool,
    pub endpoint: String,
    pub cache_ttl: Duration,
    pub cache_max: u32,
}

impl Default for BypassConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_daily: 50,
            // Bright Data documents unlock wait times up to 150s
            // (expect_element etc.); 120s sits inside that window
            // without renting the request slot for the maximum.
            timeout: Duration::from_secs(120),
            render: false,
            endpoint: PROD_ENDPOINT.to_string(),
            cache_ttl: Duration::from_secs(21_600),
            cache_max: 200,
        }
    }
}

impl BypassConfig {
    pub fn from_env() -> Self {
        // Historically this read nine env vars directly; the knobs now
        // live in the layered config ([bypass] section). The clamps are
        // defense-in-depth: config validation already fails loudly on
        // out-of-range values.
        let b = &crate::config::cfg().bypass;
        Self {
            enabled: b.enabled,
            max_daily: b.max_daily.clamp(1, 10_000),
            timeout: Duration::from_secs(b.timeout_secs),
            render: b.render,
            endpoint: if b.endpoint.trim().is_empty() {
                PROD_ENDPOINT.to_string()
            } else {
                b.endpoint.trim().to_string()
            },
            cache_ttl: if !b.cache {
                Duration::ZERO
            } else {
                Duration::from_secs(b.cache_ttl_secs)
            },
            cache_max: b.cache_max_entries.clamp(1, 100_000),
        }
    }
}

/// Split a stored key into (api_token, zone). Zone may be
/// embedded as `token::zone`; otherwise the env default, then the
/// product default, applies. Empty token or zone is a config
/// error, not a network call : it would only cost the user a
/// confusing API rejection.
pub fn parse_key(raw: &str, default_zone: &str) -> Result<(String, String), BypassFail> {
    let raw = raw.trim();
    if raw.trim().is_empty() {
        return Err(BypassFail::Config(
            "unlocker key is empty : run `donsetch keys add unlocker <token>[::zone]`".to_string(),
        ));
    }
    if let Some((token, zone)) = raw.split_once("::") {
        let (token, zone) = (token.trim(), zone.trim());
        if token.trim().is_empty() {
            return Err(BypassFail::Config(
                "unlocker key has an empty token before `::` : re-add the key".to_string(),
            ));
        }
        if zone.trim().is_empty() {
            // Names the shape, never the token: this string reaches
            // the fetch trace the model sees and the doctor line.
            return Err(BypassFail::Config(format!(
                "unlocker key has an empty zone after `::` : use `<token>::{default_zone}` or drop the `::` suffix"
            )));
        }
        if token.chars().any(char::is_whitespace)
            || zone
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == ':')
            || token.chars().any(char::is_control)
        {
            return Err(BypassFail::Config(
                "invalid token/zone shape: whitespace, control characters or an extra `::` suffix"
                    .into(),
            ));
        }
        return Ok((token.to_string(), zone.to_string()));
    }
    let zone = {
        let configured = crate::config::cfg().bypass.zone.trim().to_string();
        if configured.is_empty() {
            default_zone.to_string()
        } else {
            configured
        }
    };
    if raw.chars().any(|c| c.is_whitespace() || c.is_control())
        || zone
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == ':')
    {
        return Err(BypassFail::Config(
            "invalid token/zone shape: whitespace or control characters".into(),
        ));
    }
    Ok((raw.to_string(), zone))
}

/// UTC YYYYMMDD, civil-from-days (no date dep).
fn date_ymd() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y2 = if m <= 2 { y + 1 } else { y };
    format!("{y2:04}{m:02}{d:02}")
}

/// Path of the daily counter file (one per UTC day).
pub fn bypass_count_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join(format!("bypass-{}.count", date_ymd()))
}

/// Whether a failed try-lock means "held by someone else" rather than
/// a real fault. Windows surfaces a held byte-range lock as
/// ERROR_LOCK_VIOLATION (33) or ERROR_SHARING_VIOLATION (32); unix as
/// EWOULDBLOCK. All of them are contention: the caller waits for the
/// handoff instead of reporting a broken counter.
fn is_lock_contention(e: &std::fs::TryLockError) -> bool {
    match e {
        std::fs::TryLockError::WouldBlock => true,
        std::fs::TryLockError::Error(io) => {
            io.kind() == std::io::ErrorKind::WouldBlock
                || (cfg!(windows) && matches!(io.raw_os_error(), Some(32) | Some(33)))
        }
    }
}

/// Check the daily cap and bump the counter. Returns false when
/// the cap is already exhausted. Counter files older than 31 days
/// are pruned: they are single integers, but a long-lived machine
/// needs no permanent litter.
pub fn check_and_bump_daily(path: &Path, max: u32) -> Result<bool, BypassFail> {
    use std::io::{Read as _, Seek as _, Write as _};
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let counter_error = |e: std::io::Error| {
        BypassFail::Config(format!(
            "cannot reserve an unlock attempt in {}: {e}; fix the cache directory before spending",
            path.display()
        ))
    };
    std::fs::create_dir_all(dir).map_err(counter_error)?;
    // Read, compare and write under one exclusive lock: parallel
    // walled fetches of different URLs reached the cap together and
    // each read the same count, so each went through and paid.
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(counter_error)?;
    let started = std::time::Instant::now();
    loop {
        match f.try_lock() {
            Ok(()) => break,
            // Contention: another walled fetch holds the counter. Wait
            // for its handoff; only a persistent failure is fatal.
            Err(e) if is_lock_contention(&e) && started.elapsed() < Duration::from_millis(1000) => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => {
                return Err(BypassFail::Config(format!(
                    "unlock counter lock unavailable at {}: {e}",
                    path.display()
                )));
            }
        }
    }
    if f.metadata().map_err(counter_error)?.len() > 32 {
        return Err(BypassFail::Config(
            "unlock counter exceeds its size limit; repair it before spending".into(),
        ));
    }
    let mut raw = String::new();
    // A counter is one integer, never an unbounded file read.
    std::io::Read::by_ref(&mut f)
        .take(32)
        .read_to_string(&mut raw)
        .map_err(counter_error)?;
    let count = if raw.is_empty() {
        0
    } else {
        raw.trim().parse::<u32>().map_err(|_| {
            BypassFail::Config(format!(
                "invalid unlock counter at {}; repair it before spending",
                path.display()
            ))
        })?
    };
    if count >= max {
        return Ok(false);
    }
    prune_stale_counters(dir);
    f.rewind().map_err(counter_error)?;
    write!(f, "{}", count + 1).map_err(counter_error)?;
    f.set_len((count + 1).to_string().len() as u64)
        .map_err(counter_error)?;
    // Release the lock before the durability flush: the exclusive
    // section covers only the read-modify-write above, while the flush
    // can ride a slow disk for tens of milliseconds (a Windows runner
    // spent whole lock budgets inside it). The counter is still synced
    // before the attempt is reported as reserved.
    f.unlock().map_err(counter_error)?;
    f.sync_data().map_err(counter_error)?;
    Ok(true)
}

async fn reserve_daily(path: &Path, max: u32) -> Result<bool, BypassFail> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || check_and_bump_daily(&path, max))
        .await
        .map_err(|e| BypassFail::Internal(format!("unlock counter task failed: {e}")))?
}

/// Delete `bypass-*.count` files last modified over 31 days ago.
fn prune_stale_counters(dir: &Path) {
    const MAX_AGE_SECS: u64 = 31 * 86_400;
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let now = now_ts();
    for e in rd.flatten() {
        let name = e.file_name();
        let Ok(name) = name.into_string() else {
            continue;
        };
        if !name.starts_with("bypass-") || !name.ends_with(".count") {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        let ok = match meta.modified() {
            Ok(t) => match t.duration_since(UNIX_EPOCH) {
                Ok(d) => now.saturating_sub(d.as_secs()) > MAX_AGE_SECS,
                Err(_) => false,
            },
            Err(_) => false,
        };
        if ok {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Outcome of a successful unlock request.
#[derive(Debug, Clone)]
pub struct BypassOutcome {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
    /// True when served from the local solve-cache (no API spend).
    pub cached: bool,
}

/// Failure classified for key-state feedback and call-site
/// messaging. Every variant carries actionable guidance so the
/// user never stares at a bare status code from a paid integrator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BypassFail {
    /// The API itself rejected the call (auth, billing, rate).
    Api { status: u16, detail: String },
    /// Transport-level failure; a timed-out dispatch may still be billed.
    Network(String),
    /// Local configuration error : key shape, zone, caps. Free.
    Config(String),
    /// API accepted the call but the target did not unlock.
    Solve(String),
    /// Should-not-happen local failure (client build, dispatch).
    Internal(String),
}

impl std::fmt::Display for BypassFail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Api { status, detail } => {
                if detail.is_empty() {
                    write!(f, "bright data api returned HTTP {status}")
                } else {
                    write!(f, "bright data api returned HTTP {status}: {detail}")
                }
            }
            Self::Network(d) => write!(f, "{d}"),
            Self::Config(d) => write!(f, "{d}"),
            Self::Solve(d) => write!(f, "{d}"),
            Self::Internal(d) => write!(f, "{d}"),
        }
    }
}

/// Transient Solve-failure classes the current Bright Data docs
/// name as retry-friendly ("retrying can succeed"). Used twice:
/// at guidance time, and inside unlock() to decide the one retry.
fn is_superficial_solve_failure(detail: &str) -> bool {
    const RETRYABLE: &[&str] = &[
        "resolve_failed_ssl",
        "resolve_failed_timeout",
        "resolve_failed_transport",
        "resolve_failed_retryable",
        "failover_timeout",
        "max_requests_timeout",
        "blocked_requests_limit",
        "reject_block",
    ];
    RETRYABLE.iter().any(|c| detail.contains(c))
}

impl BypassFail {
    pub fn key_state(&self) -> Option<KeyState> {
        match self {
            Self::Api { status: 401, .. } => Some(KeyState::Invalid),
            Self::Api { status: 402, .. } => Some(KeyState::CreditDepleted),
            Self::Api { status: 429, .. } => Some(KeyState::RateLimited),
            _ => None,
        }
    }

    /// One-sentence recovery hint per failure class, attached to
    /// the fetch escalation trace so agents can act on it.
    pub fn guidance(&self) -> &'static str {
        match self {
            Self::Api { status: 401, .. } => {
                "the token was rejected: re-add it (`donsetch keys add unlocker <token>[::zone]`) and make sure it is an API token, not a password"
            }
            Self::Api { status: 403, .. } => {
                "Bright Data policy blocked this request or the zone type does not match the Web Unlocker API: verify the zone is a Web Unlocker zone and the target is not reserved/private"
            }
            Self::Api { status: 400, .. } => {
                "the API rejected the request shape: the zone name or URL is wrong (a zone-not-found detail means the ::zone suffix has no match in the dashboard)"
            }
            Self::Api { status: 402, .. } => {
                "this zone has no balance left: top up the Bright Data account or point the key at another zone (`::zone` suffix)"
            }
            Self::Api { status: 429, .. } => {
                "Bright Data rate limit: wait a minute and retry, or lower the number of concurrent locked fetches"
            }
            Self::Api { .. } => "check the status code in the Bright Data dashboard and retry",
            Self::Network(_) => {
                "check connectivity and the Bright Data request log before retrying: a timed-out request may have reached the API"
            }
            Self::Config(_) => {
                "fix the unlocker key configuration: `donsetch keys add unlocker <token>[::zone]` and match the zone name in the Bright Data dashboard"
            }
            Self::Solve(d) => {
                if is_superficial_solve_failure(d) {
                    "a transient unlock failure class fired twice in a row: retry the fetch in a few seconds (neither attempt was billed)"
                } else {
                    "the unlocker ran but the target still returned a wall: try again later or confirm this site is solvable in the Bright Data dashboard"
                }
            }
            Self::Internal(_) => "retry; if it persists, report it with the trace",
        }
    }
}

/// Parse the unlocker wrapper (format: "json") against the
/// current Bright Data contract. Unlock failures come in two
/// shapes:
/// - OUTER status != 200 : the API rejected the call before any
///   unlock work (401 invalid token, 400 unknown zone / bad
///   payload, 403 policy block, and so on).
/// - OUTER 200 with a failing x-brd-status-code header : the
///   request reached the unlocker but the target was not served;
///   details ride x-brd-error / x-brd-error-code (or the legacy
///   JSON `status`/`status_code` wrapper fields).
///
/// The unlocker answers with the target page inside a JSON string,
/// so its body is the page plus quoting. Every other transport stops
/// at `egress::MAX_BODY`; reqwest's `bytes()` has no cap, and a
/// page that large was then copied twice more (the decoded body and
/// the base64 cache line). Read in chunks and stop at the same cap.
async fn read_capped(mut resp: reqwest::Response) -> Result<Vec<u8>, BypassFail> {
    let cap = crate::egress::MAX_BODY;
    let mut out = Vec::new();
    loop {
        let chunk = resp
            .chunk()
            .await
            .map_err(|e| BypassFail::Network(format!("bypass response truncated ({e})")))?;
        let Some(chunk) = chunk else { break };
        if out.len() + chunk.len() > cap {
            return Err(BypassFail::Network(format!(
                "bypass response exceeded the {cap}-byte cap"
            )));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Returns (target_status, content_type, body) on success.
pub fn parse_response(
    api_status: u16,
    headers: &reqwest::header::HeaderMap,
    bytes: &[u8],
) -> Result<(u16, String, Vec<u8>), BypassFail> {
    if api_status != 200 {
        let text = String::from_utf8_lossy(&bytes[..bytes.len().min(400)])
            .trim()
            .to_string();
        // 400 with the documented zone-not-found body is a local
        // config problem, not an API fault: the user typed a zone
        // name that does not exist in their account.
        if api_status == 400 {
            let lower = text.to_lowercase();
            if (lower.contains("zone") && lower.contains("not found"))
                || lower.contains("zone is not")
            {
                return Err(BypassFail::Config(format!(
                    "bright data rejected the zone: {text}"
                )));
            }
        }
        let detail = serde_json::from_slice::<Value>(bytes)
            .ok()
            .and_then(|v| {
                v.get("error")
                    .and_then(|e| e.as_str())
                    .map(|s| s.to_string())
            })
            .or_else(|| (!text.is_empty()).then_some(text));
        return Err(BypassFail::Api {
            status: api_status,
            detail: detail.unwrap_or_default(),
        });
    }
    let header = |name: &str| -> Option<String> {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    // Bright Data's current docs put the real target status in the
    // x-brd-status-code response header (older releases used
    // status/status_code fields in the JSON wrapper). Accept both.
    let v: Option<Value> = serde_json::from_slice(bytes).ok();
    let legacy_status = v
        .as_ref()
        .and_then(|j| j.get("status").or_else(|| j.get("status_code")))
        .and_then(|x| x.as_u64());
    let target_status: Option<u64> = header("x-brd-status-code")
        .and_then(|h| h.parse::<u64>().ok())
        .or(legacy_status);
    let status: u16 = match target_status.and_then(|n| u16::try_from(n).ok()) {
        Some(s) => s,
        None => {
            let code = header("x-brd-error-code").or_else(|| header("x-brd-err-code"));
            let msg = header("x-brd-error");
            return Err(BypassFail::Solve(match (code, msg) {
                (Some(c), Some(m)) => format!("{c}: {m}"),
                (Some(c), None) => format!("{c}: no target status in response"),
                (None, Some(m)) => format!("no target status: {m}"),
                (None, None) => "unlocker response missing status".to_string(),
            }));
        }
    };
    let ct: String = v
        .as_ref()
        .and_then(|j| j.get("headers"))
        .and_then(|h| h.as_object())
        .and_then(|h| {
            h.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                .map(|(_, val)| val.as_str().unwrap_or("").to_string())
        })
        .unwrap_or_else(|| "text/html".to_string());
    if !(200..300).contains(&status) {
        let code = header("x-brd-error-code").or_else(|| header("x-brd-err-code"));
        let msg = header("x-brd-error").unwrap_or_default();
        return Err(BypassFail::Solve(match code {
            Some(c) if !msg.is_empty() => format!("target returned status {status} ({c}: {msg})"),
            Some(c) => format!("target returned status {status} ({c})"),
            None if !msg.is_empty() => format!("target returned status {status}: {msg}"),
            None => format!("target returned status {status}"),
        }));
    }
    let body: Vec<u8> = match v
        .as_ref()
        .and_then(|j| j.get("body").and_then(|b| b.as_str()))
    {
        Some(s) => s.as_bytes().to_vec(),
        None => {
            return Err(BypassFail::Solve(
                "unlocker response missing body".to_string(),
            ));
        }
    };
    if body.is_empty() {
        return Err(BypassFail::Solve(
            "unlocker returned an empty body".to_string(),
        ));
    }
    let target_headers: Vec<(String, String)> = v
        .as_ref()
        .and_then(|j| j.get("headers"))
        .and_then(Value::as_object)
        .map(|h| {
            h.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default();
    if crate::detect::walls::detect(status, &target_headers, &body)
        != crate::detect::walls::Verdict::ContentOk
    {
        return Err(BypassFail::Solve(
            "target still returned a wall instead of content".into(),
        ));
    }
    Ok((status, ct, body))
}

/// Find the first active `unlocker` key from the BYOK store.
pub fn active_unlocker_key(cfg: &ByokConfig) -> Option<String> {
    cfg.providers
        .iter()
        .find(|p| p.name == "unlocker")
        .and_then(|p| {
            p.keys
                .iter()
                .find(|k| {
                    k.state == KeyState::Active
                        || (k.state == KeyState::RateLimited
                            && Duration::from_secs(now_ts().saturating_sub(k.ts))
                                >= crate::search::byok::store::RATE_LIMIT_COOLDOWN)
                })
                .map(|k| k.key.clone())
        })
}

/// Update the stored key state on API-level failures (billing, auth, rate).
pub fn apply_key_state(provider: &str, key: &str, fail: &BypassFail) {
    let Some(state) = fail.key_state() else {
        return;
    };
    let mut cfg = ByokConfig::load();
    cfg.update_key_state(provider, key, state);
    cfg.save();
}

// ── Solve-cache: never pay twice for the same page ───────────
//
// A successful unlock is stored under `bypass-cache/<sha256(url)>.json`.
// Repeated fetches of the same URL are served from cache for the TTL
// window at zero API cost. Sliding TTL: every hit rewrites the
// timestamp, so hot URLs stay alive and cold ones expire. Oldest-entry
// pruning caps disk growth. In-flight locking coalesces parallel
// requests for the same URL into one paid call.

fn now_ts() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// One entry per (url, render): the unlocker's answer for a page
/// differs with `render`, so a hit for one must not serve the other.
fn cache_key(url: &str, render: bool) -> String {
    let mut h = Sha256::new();
    h.update(url.as_bytes());
    h.update(if render {
        &b"\0render"[..]
    } else {
        &b"\0plain"[..]
    });
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn bypass_cache_dir(cache_dir: &Path) -> PathBuf {
    cache_dir.join("bypass-cache")
}

#[derive(serde::Serialize, serde::Deserialize)]
struct CacheEntry {
    v: u32,
    url: String,
    ts: u64,
    status: u16,
    content_type: String,
    /// Base64 of the raw body. v1 stored lossy UTF-8 text, which
    /// corrupts binary bodies (PDF images etc.): v1 entries are
    /// deliberately treated as a miss and expire on their own.
    body: String,
}

const CACHE_VERSION: u32 = 2;

pub fn invalidate_cached(cache_dir: &Path, url: &str, render: bool) {
    let _ = std::fs::remove_file(
        bypass_cache_dir(cache_dir).join(format!("{}.json", cache_key(url, render))),
    );
}

fn cache_get(cache_dir: &Path, url: &str, render: bool, ttl_secs: u64) -> Option<BypassOutcome> {
    if ttl_secs == 0 {
        return None;
    }
    let path = bypass_cache_dir(cache_dir).join(format!("{}.json", cache_key(url, render)));
    let raw = std::fs::read_to_string(&path).ok()?;
    let entry: CacheEntry = serde_json::from_str(&raw).ok()?;
    if entry.v != CACHE_VERSION || entry.url != url {
        return None;
    }
    if now_ts().saturating_sub(entry.ts) > ttl_secs {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    let body = base64::engine::general_purpose::STANDARD
        .decode(&entry.body)
        .ok()?;
    Some(BypassOutcome {
        status: entry.status,
        content_type: entry.content_type,
        body,
        cached: true,
    })
}

/// Refresh the timestamp on a hit (sliding TTL: hot entries survive).
fn cache_touch(cache_dir: &Path, url: &str, render: bool) {
    let path = bypass_cache_dir(cache_dir).join(format!("{}.json", cache_key(url, render)));
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return;
    };
    let Ok(mut entry) = serde_json::from_str::<CacheEntry>(&raw) else {
        return;
    };
    entry.ts = now_ts();
    if let Ok(json) = serde_json::to_string(&entry) {
        // Page bodies the unlocker returned: owner-only like the
        // rest of the page-bearing stores.
        let _ = crate::config::write_private(&path, json.as_bytes());
    }
}

fn cache_put(cache_dir: &Path, url: &str, render: bool, outcome: &BypassOutcome, max_entries: u32) {
    let dir = bypass_cache_dir(cache_dir);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let key = cache_key(url, render);
    let entry = CacheEntry {
        v: CACHE_VERSION,
        url: url.to_string(),
        ts: now_ts(),
        status: outcome.status,
        content_type: outcome.content_type.clone(),
        body: base64::engine::general_purpose::STANDARD.encode(&outcome.body),
    };
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = dir.join(format!("{key}.json"));
    let tmp = dir.join(format!("{key}.{}.{seq}.tmp", std::process::id()));
    if crate::config::write_private(
        &tmp,
        serde_json::to_string(&entry).unwrap_or_default().as_bytes(),
    )
    .is_ok()
    {
        let _ = std::fs::rename(&tmp, &path);
    }
    cache_prune(&dir, max_entries);
}

/// Oldest-first eviction until the entry count is within max. Uses file mtime
/// instead of reading and JSON-parsing every cached HTML body on every write.
fn cache_prune(dir: &Path, max_entries: u32) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        let modified = e
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        entries.push((modified, p));
    }
    if entries.len() <= max_entries as usize {
        return;
    }
    entries.sort_by_key(|(mtime, _)| *mtime);
    let drop = entries.len() - max_entries as usize;
    for (_, p) in entries.iter().take(drop) {
        let _ = std::fs::remove_file(p);
    }
}

/// One gate per URL: parallel fetches of the same URL share one
/// paid unlock. The gate map is pruned past a cap so a daemon
/// that sees a stream of unique walled URLs does not leak one
/// mutex per URL for its whole lifetime.
fn in_flight_lock(url: &str, render: bool) -> Arc<tokio::sync::Mutex<()>> {
    const GATE_CAP: usize = 512;
    static MAP: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let map = MAP.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|p| p.into_inner());
    if guard.len() > GATE_CAP {
        // Keep only gates somebody is still waiting on (strong
        // count > 1 : the map itself holds the remaining clone).
        guard.retain(|_, v| Arc::strong_count(v) > 1);
    }
    guard
        .entry(cache_key(url, render))
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

/// Route-cached HTTP client for the unlocker endpoint, honoring DonSeTch's
/// `[proxy]` config (`from_environment`, bypass lists) and `[tls]` trusted roots.
fn bypass_http_client(endpoint: &str) -> Result<reqwest::Client, BypassFail> {
    static CLIENTS: OnceLock<Mutex<HashMap<Option<String>, reqwest::Client>>> = OnceLock::new();
    let proxy_url = crate::egress::proxy::from_env_for(endpoint)
        .map_err(|e| BypassFail::Config(e.to_string()))?
        .map(|p| p.to_url());
    if let Some(ref p) = proxy_url
        && (p.starts_with("socks5://") || p.starts_with("socks5h://"))
    {
        return Err(BypassFail::Config(
            "SOCKS5 proxy is not supported by the unlocker client; configure an http(s) proxy or add the unlocker host to NO_PROXY".into(),
        ));
    }
    let cache = CLIENTS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(existing) = cache
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&proxy_url)
        .cloned()
    {
        return Ok(existing);
    }
    let mut builder = crate::egress::trust::with_trusted_roots(reqwest::Client::builder())
        .no_proxy()
        .no_gzip()
        .no_deflate()
        .no_brotli();
    if let Some(ref p) = proxy_url {
        let rp = reqwest::Proxy::all(p).map_err(|e| {
            BypassFail::Internal(format!("bypass proxy init failed ({})", e.without_url()))
        })?;
        builder = builder.proxy(rp);
    }
    let client = builder.build().map_err(|e| {
        BypassFail::Internal(format!("bypass client init failed ({})", e.without_url()))
    })?;
    let mut map = cache.lock().unwrap_or_else(|p| p.into_inner());
    if map.len() > 16 {
        map.clear();
    }
    map.insert(proxy_url, client.clone());
    Ok(client)
}

/// Perform one unlock request. Cache-first: a fresh solve-cache hit
/// costs nothing and does not consume the daily cap. Parallel
/// requests for the same URL coalesce into one paid call. Pure
/// network + IO; the MCP layer composes the value (extraction,
/// envelopes) from the outcome.
pub async fn unlock(
    key: &str,
    url: &str,
    cfg: &BypassConfig,
    cache_dir: &Path,
) -> Result<BypassOutcome, BypassFail> {
    tokio::time::timeout(cfg.timeout, unlock_inner(key, url, cfg, cache_dir))
        .await
        .map_err(|_| {
            BypassFail::Network(
                "unlocker deadline reached; billing outcome unknown, request not replayed".into(),
            )
        })?
}

async fn unlock_inner(
    key: &str,
    url: &str,
    cfg: &BypassConfig,
    cache_dir: &Path,
) -> Result<BypassOutcome, BypassFail> {
    if !cfg.enabled {
        return Err(BypassFail::Config("unlocker is disabled".into()));
    }
    let (token, zone) = parse_key(key, DEFAULT_ZONE)?;
    let ttl = cfg.cache_ttl.as_secs();
    if let Some(outcome) = cache_get(cache_dir, url, cfg.render, ttl) {
        cache_touch(cache_dir, url, cfg.render);
        return Ok(outcome);
    }
    let gate = in_flight_lock(url, cfg.render);
    let _guard = gate.lock().await;
    if let Some(outcome) = cache_get(cache_dir, url, cfg.render, ttl) {
        cache_touch(cache_dir, url, cfg.render);
        return Ok(outcome);
    }
    let count_path = bypass_count_path(cache_dir);
    if !reserve_daily(&count_path, cfg.max_daily).await? {
        return Err(BypassFail::Config(format!(
            "daily unlock cap of {} reached : raise DONSETCH_BYPASS_MAX_DAILY or wait for the UTC-day reset",
            cfg.max_daily
        )));
    }
    let client = bypass_http_client(&cfg.endpoint)?;
    let mut payload = serde_json::json!({
        "zone": zone,
        "url": url,
        "format": "json",
    });
    if cfg.render {
        payload["render"] = serde_json::json!("true");
    }
    let request = || {
        let client = &client;
        let payload = &payload;
        let endpoint = &cfg.endpoint;
        let token = &token;
        let timeout = cfg.timeout;
        async move {
            client
                .post(endpoint)
                .timeout(timeout)
                .header("Authorization", format!("Bearer {token}"))
                .header("Content-Type", "application/json")
                .json(payload)
                .send()
                .await
        }
    };
    let resp = match request().await {
        Ok(r) => r,
        Err(e) if e.is_connect() => {
            // One retry on transient transport failures: a paid
            // tier deserves it. A connect failure precedes dispatch;
            // a timeout does not prove the paid POST was unprocessed.
            tokio::time::sleep(Duration::from_millis(800)).await;
            if !reserve_daily(&count_path, cfg.max_daily).await? {
                return Err(BypassFail::Config(
                    "daily unlock cap reached before retry".into(),
                ));
            }
            request()
                .await
                .map_err(|e| BypassFail::Network(format!("bypass request failed twice: {e}")))?
        }
        Err(e) => return Err(BypassFail::Network(format!("bypass request failed ({e})"))),
    };
    let api_status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let bytes = read_capped(resp).await?;
    let mut result = parse_response(api_status, &headers, &bytes);
    // One retry for the transient solve classes Bright Data names
    // as retry-friendly. The retry still reserves a cap unit;
    // actual billing depends on the account's zone pricing.
    if let Err(e) = &result
        && let BypassFail::Solve(d) = e
        && is_superficial_solve_failure(d)
    {
        tokio::time::sleep(Duration::from_millis(800)).await;
        if !reserve_daily(&count_path, cfg.max_daily).await? {
            return Err(BypassFail::Config(
                "daily unlock cap reached before retry".into(),
            ));
        }
        let resp = match request().await {
            Ok(r) => r,
            Err(e) => {
                return Err(BypassFail::Network(format!(
                    "retry request failed: {}",
                    e.without_url()
                )));
            }
        };
        let api_status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let bytes = read_capped(resp).await?;
        result = parse_response(api_status, &headers, &bytes);
    }
    let outcome = result
        .map_err(|mut e| {
            let detail = match &mut e {
                BypassFail::Api { detail, .. }
                | BypassFail::Config(detail)
                | BypassFail::Solve(detail)
                | BypassFail::Network(detail)
                | BypassFail::Internal(detail) => detail,
            };
            *detail = detail
                .replace(&token, "[redacted]")
                .chars()
                .take(600)
                .collect();
            e
        })
        .map(|(status, content_type, body)| BypassOutcome {
            status,
            content_type,
            body,
            cached: false,
        })?;
    if ttl > 0 {
        cache_put(cache_dir, url, cfg.render, &outcome, cfg.cache_max);
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::byok::store::{KeyEntry, ProviderConfig};

    #[test]
    fn paid_key_parts_are_trimmed_and_controls_rejected() {
        assert_eq!(
            parse_key(" token :: zone ", DEFAULT_ZONE).unwrap(),
            ("token".into(), "zone".into())
        );
        assert!(parse_key("tok\n en::zone", DEFAULT_ZONE).is_err());
        assert!(parse_key("token::zone::extra", DEFAULT_ZONE).is_err());
    }

    #[test]
    fn a_corrupt_spend_counter_never_authorizes_a_call() {
        let dir = std::env::temp_dir().join(format!("donsetch-corrupt-cap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("counter");
        std::fs::write(&path, "corrupted").unwrap();
        let allowed = check_and_bump_daily(&path, 50);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "corrupted");
        std::fs::remove_dir_all(dir).unwrap();
        assert!(allowed.is_err());
    }

    #[test]
    fn a_held_counter_lock_fails_without_spending() {
        let dir = std::env::temp_dir().join(format!("donsetch-held-cap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("counter");
        std::fs::write(&path, "1").unwrap();
        let holder = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        holder.lock().unwrap();
        let started = std::time::Instant::now();
        assert!(check_and_bump_daily(&path, 50).is_err());
        assert!(started.elapsed() < Duration::from_secs(2));
        drop(holder);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "1");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_unlocker_429_recovers_after_the_shared_cooldown() {
        let cfg = ByokConfig {
            default: String::new(),
            providers: vec![ProviderConfig {
                name: "unlocker".into(),
                keys: vec![KeyEntry {
                    key: "recoverable".into(),
                    state: KeyState::RateLimited,
                    ts: now_ts() - 61,
                }],
            }],
        };
        assert_eq!(active_unlocker_key(&cfg), Some("recoverable".into()));
        let mut cooling = cfg;
        cooling.providers[0].keys[0].ts = now_ts();
        assert_eq!(active_unlocker_key(&cooling), None);
    }

    #[test]
    fn a_success_status_cannot_hide_an_unlocker_challenge() {
        let response = serde_json::json!({"status_code":200,"headers":{},
            "body":"<html><title>Just a moment...</title><script src='/cdn-cgi/challenge-platform/test'></script></html>"});
        assert!(matches!(
            parse_response(
                200,
                &reqwest::header::HeaderMap::new(),
                response.to_string().as_bytes()
            ),
            Err(BypassFail::Solve(_))
        ));
    }

    // A cache entry is a page body the unlocker returned.
    #[cfg(unix)]
    #[test]
    fn a_cache_entry_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("donsetch-bypass-mode-{}", std::process::id()));
        let outcome = BypassOutcome {
            status: 200,
            content_type: "text/html".into(),
            body: b"<html>page</html>".to_vec(),
            cached: false,
        };
        cache_put(&dir, "https://example.com/a", false, &outcome, 8);
        let entries: Vec<_> = std::fs::read_dir(bypass_cache_dir(&dir))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(entries.len(), 1, "one entry, no temp left behind");
        let mode = entries[0].metadata().unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn parse_key_token_only() {
        let (token, zone) = parse_key("abc123", "web_unlocker1").unwrap();
        assert_eq!(token, "abc123");
        assert_eq!(zone, "web_unlocker1");
    }

    #[test]
    fn parse_key_embedded_zone() {
        let (token, zone) = parse_key("abc123::custom_zone", "web_unlocker1").unwrap();
        assert_eq!(token, "abc123");
        assert_eq!(zone, "custom_zone");
    }

    #[test]
    fn parse_key_rejects_empty_token() {
        assert!(matches!(
            parse_key("", "web_unlocker1"),
            Err(BypassFail::Config(_))
        ));
        assert!(matches!(
            parse_key("  ", "web_unlocker1"),
            Err(BypassFail::Config(_))
        ));
    }

    #[test]
    fn parse_key_rejects_empty_zone() {
        assert!(matches!(
            parse_key("abc123::", "web_unlocker1"),
            Err(BypassFail::Config(_))
        ));
        assert!(matches!(
            parse_key("::zone", "web_unlocker1"),
            Err(BypassFail::Config(_))
        ));
    }

    // The empty-zone error reaches the fetch trace the model sees and
    // the doctor line; it names the shape, never the token.
    #[test]
    fn parse_key_errors_never_echo_the_token() {
        let err = parse_key("sk-live-abc123::", "zone1")
            .unwrap_err()
            .to_string();
        assert!(!err.contains("abc123"), "{err}");
        assert!(err.contains("empty zone"), "{err}");
        assert!(err.contains("zone1"), "{err}");
    }

    // Parallel walled fetches of different URLs reach the cap together.
    #[test]
    fn daily_cap_holds_under_parallel_bumps() {
        let dir = std::env::temp_dir().join(format!("donsetch-bypass-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("counter");
        let hits: Vec<bool> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..16)
                .map(|_| s.spawn(|| check_and_bump_daily(&path, 3).unwrap()))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let allowed = hits.iter().filter(|b| **b).count();
        let on_disk = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(allowed, 3, "exactly the cap may pass, got {allowed}");
        assert_eq!(on_disk.trim(), "3");
    }

    // The lock handoff must read every held-lock error as contention:
    // a Windows byte-range lock reports platform codes, unix reports
    // EWOULDBLOCK, and neither may read as a broken counter.
    #[test]
    fn lock_contention_classification_matches_held_lock_errors() {
        use std::fs::TryLockError;
        use std::io::ErrorKind;
        assert!(super::is_lock_contention(&TryLockError::WouldBlock));
        assert!(super::is_lock_contention(&TryLockError::Error(
            ErrorKind::WouldBlock.into()
        )));
        assert!(!super::is_lock_contention(&TryLockError::Error(
            ErrorKind::NotFound.into()
        )));
        #[cfg(windows)]
        {
            use std::io::Error;
            assert!(super::is_lock_contention(&TryLockError::Error(
                Error::from_raw_os_error(32)
            )));
            assert!(super::is_lock_contention(&TryLockError::Error(
                Error::from_raw_os_error(33)
            )));
        }
    }

    // The unlocker's answer differs with `render`; a hit for one mode
    // must not serve the other.
    #[test]
    fn cache_is_keyed_by_render_mode() {
        let dir =
            std::env::temp_dir().join(format!("donsetch-bypass-render-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let url = "https://example.com/page";
        let outcome = BypassOutcome {
            status: 200,
            content_type: "text/html".into(),
            body: b"<html>plain</html>".to_vec(),
            cached: false,
        };
        cache_put(&dir, url, false, &outcome, 8);
        assert!(cache_get(&dir, url, false, 3600).is_some());
        let rendered = cache_get(&dir, url, true, 3600);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(rendered.is_none(), "a plain answer served a render request");
    }

    #[test]
    fn parse_key_env_zone_fallback() {
        unsafe { std::env::set_var("DONSETCH_UNLOCKER_ZONE", "env_zone") };
        let (_, zone) = parse_key("abc123", "web_unlocker1").unwrap();
        assert_eq!(zone, "env_zone");
        // `::zone` still wins over the env var.
        let (_, zone2) = parse_key("abc123::explicit", "web_unlocker1").unwrap();
        assert_eq!(zone2, "explicit");
        unsafe { std::env::remove_var("DONSETCH_UNLOCKER_ZONE") };
    }

    #[test]
    fn daily_cap_allows_until_exhausted() {
        let dir = std::env::temp_dir().join(format!("donsetch-bypass-test-{}", std::process::id()));
        let path = dir.join("bypass-test.count");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(check_and_bump_daily(&path, 3).unwrap());
        assert!(check_and_bump_daily(&path, 3).unwrap());
        assert!(check_and_bump_daily(&path, 3).unwrap());
        assert!(!check_and_bump_daily(&path, 3).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // reqwest's bytes() has no cap; the unlocker's answer is a page
    // of the attacker's choosing wrapped in JSON.
    #[tokio::test]
    async fn an_oversized_unlocker_response_is_refused_at_the_body_cap() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            // Consume the request head before answering.
            let mut buf = [0u8; 4096];
            let _ = std::io::Read::read(&mut sock, &mut buf);
            let total = crate::egress::MAX_BODY + (1 << 20);
            let _ = write!(
                sock,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
            );
            let block = vec![b'x'; 1 << 20];
            let mut sent = 0usize;
            while sent < total {
                if sock.write_all(&block).is_err() {
                    break;
                }
                sent += block.len();
            }
        });
        let resp = reqwest::Client::new()
            .get(format!("http://127.0.0.1:{port}/"))
            .send()
            .await
            .unwrap();
        let err = read_capped(resp).await.unwrap_err();
        assert!(
            matches!(&err, BypassFail::Network(m) if m.contains("exceeded")),
            "{err:?}"
        );
    }

    #[test]
    fn parse_response_ok_shape() {
        let resp = br#"{"status":200,"headers":{"content-type":"text/html; charset=utf-8"},"body":"<html>hi</html>"}"#;
        let (status, ct, body) =
            parse_response(200, &reqwest::header::HeaderMap::new(), resp).unwrap();
        assert_eq!(status, 200);
        assert_eq!(ct, "text/html; charset=utf-8");
        assert_eq!(body, b"<html>hi</html>");
    }

    #[test]
    fn parse_response_accepts_status_code_field() {
        let resp = br#"{"status_code":202,"headers":{},"body":"ok"}"#;
        let (status, _, body) =
            parse_response(200, &reqwest::header::HeaderMap::new(), resp).unwrap();
        assert_eq!(status, 202);
        assert_eq!(body, b"ok");
    }

    #[test]
    fn parse_response_header_status_contract() {
        // The current docs put the target status in the
        // x-brd-status-code response header; the JSON wrapper may
        // carry no status at all. Must work without it.
        let resp = br#"{"headers":{},"body":"ok"}"#;
        let mut h = reqwest::header::HeaderMap::new();
        h.insert("x-brd-status-code", "201".parse().unwrap());
        let (status, _, body) = parse_response(200, &h, resp).unwrap();
        assert_eq!(status, 201);
        assert_eq!(body, b"ok");
    }

    #[test]
    fn parse_response_header_status_failure_with_codes() {
        let resp = br#"not json"#;
        let mut h = reqwest::header::HeaderMap::new();
        h.insert("x-brd-status-code", "502".parse().unwrap());
        h.insert("x-brd-error-code", "reject_block".parse().unwrap());
        h.insert("x-brd-error", "challenge blocked".parse().unwrap());
        let err = parse_response(200, &h, resp).unwrap_err();
        assert_eq!(
            err,
            BypassFail::Solve(
                "target returned status 502 (reject_block: challenge blocked)".to_string()
            )
        );
        assert!(is_superficial_solve_failure(&err.to_string()));
    }

    #[test]
    fn parse_response_missing_status() {
        let err = parse_response(200, &reqwest::header::HeaderMap::new(), br#"{"body":"x"}"#)
            .unwrap_err();
        assert_eq!(
            err,
            BypassFail::Solve("unlocker response missing status".to_string())
        );
    }

    #[test]
    fn parse_response_zone_not_found_is_config() {
        let err = parse_response(
            400,
            &reqwest::header::HeaderMap::new(),
            b"zone \"nope\" not found",
        )
        .unwrap_err();
        assert!(matches!(err, BypassFail::Config(_)), "got {err:?}");
        assert_eq!(err.key_state(), None);
    }

    #[test]
    fn parse_response_api_error_maps_state() {
        let err =
            parse_response(401, &reqwest::header::HeaderMap::new(), b"unauthorized").unwrap_err();
        assert_eq!(err.key_state(), Some(KeyState::Invalid));
        let err =
            parse_response(402, &reqwest::header::HeaderMap::new(), b"no credit").unwrap_err();
        assert_eq!(err.key_state(), Some(KeyState::CreditDepleted));
        let err =
            parse_response(429, &reqwest::header::HeaderMap::new(), b"slow down").unwrap_err();
        assert_eq!(err.key_state(), Some(KeyState::RateLimited));
        // 403 is policy/zone-type, not a key problem.
        let err = parse_response(403, &reqwest::header::HeaderMap::new(), b"policy").unwrap_err();
        assert_eq!(err.key_state(), None);
    }

    #[test]
    fn parse_response_api_error_extracts_json_error_text() {
        let err = parse_response(
            401,
            &reqwest::header::HeaderMap::new(),
            br#"{"error":"user is not authorized"}"#,
        )
        .unwrap_err();
        assert_eq!(
            err,
            BypassFail::Api {
                status: 401,
                detail: "user is not authorized".to_string()
            }
        );
    }

    #[test]
    fn parse_response_target_error() {
        let resp = br#"{"status":403,"headers":{},"body":"forbidden"}"#;
        let err = parse_response(200, &reqwest::header::HeaderMap::new(), resp).unwrap_err();
        assert_eq!(
            err,
            BypassFail::Solve("target returned status 403".to_string())
        );
        assert_eq!(err.key_state(), None);
    }

    #[test]
    fn bypass_fail_guidance_covers_every_variant() {
        let fails = [
            BypassFail::Api {
                status: 401,
                detail: String::new(),
            },
            BypassFail::Api {
                status: 403,
                detail: String::new(),
            },
            BypassFail::Api {
                status: 402,
                detail: String::new(),
            },
            BypassFail::Api {
                status: 429,
                detail: String::new(),
            },
            BypassFail::Api {
                status: 500,
                detail: String::new(),
            },
            BypassFail::Network("x".into()),
            BypassFail::Config("x".into()),
            BypassFail::Solve("x".into()),
            BypassFail::Internal("x".into()),
        ];
        for f in &fails {
            assert!(!f.guidance().is_empty(), "{f:?} must carry guidance");
        }
    }

    #[test]
    fn active_unlocker_key_picks_active_only() {
        let cfg = ByokConfig {
            default: String::new(),
            providers: vec![ProviderConfig {
                name: "unlocker".into(),
                keys: vec![
                    KeyEntry {
                        key: "bad".into(),
                        state: KeyState::Invalid,
                        ts: 0,
                    },
                    KeyEntry {
                        key: "good".into(),
                        state: KeyState::Active,
                        ts: 0,
                    },
                ],
            }],
        };
        assert_eq!(active_unlocker_key(&cfg), Some("good".to_string()));
    }

    #[test]
    fn cache_roundtrip_hit_ttl_and_miss() {
        let dir =
            std::env::temp_dir().join(format!("donsetch-bypass-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let url = "https://example.com/x";
        let outcome = BypassOutcome {
            status: 200,
            content_type: "text/html".into(),
            body: b"<html>solved</html>".to_vec(),
            cached: false,
        };
        cache_put(&dir, url, false, &outcome, 10);
        let got = cache_get(&dir, url, false, 3600).unwrap();
        assert_eq!(got.body, outcome.body);
        assert_eq!(got.status, 200);
        assert!(got.cached);
        // ttl 0 = cache disabled, never hits
        assert!(cache_get(&dir, url, false, 0).is_none());
        // different URL misses
        assert!(cache_get(&dir, "https://example.com/y", false, 3600).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_roundtrip_preserves_binary_body() {
        // Binary bodies (PDFs, images) must survive the cache
        // byte-for-byte: the v1 lossy UTF-8 round-trip corrupted
        // them, so v2 stores base64.
        let dir =
            std::env::temp_dir().join(format!("donsetch-bypass-cache-bin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let url = "https://example.com/doc.pdf";
        let mut body = b"%PDF-1.4".to_vec();
        body.extend_from_slice(&[0x00, 0xff, 0x80, 0xfe]);
        let outcome = BypassOutcome {
            status: 200,
            content_type: "application/pdf".into(),
            body: body.clone(),
            cached: false,
        };
        cache_put(&dir, url, false, &outcome, 10);
        let got = cache_get(&dir, url, false, 3600).unwrap();
        assert_eq!(got.body, body);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_prune_evicts_oldest() {
        let dir =
            std::env::temp_dir().join(format!("donsetch-bypass-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for i in 0..4 {
            let url = format!("https://example.com/p{i}");
            let outcome = BypassOutcome {
                status: 200,
                content_type: "text/html".into(),
                body: format!("body{i}").into_bytes(),
                cached: false,
            };
            cache_put(&dir, &url, false, &outcome, 2);
        }
        let dir2 = bypass_cache_dir(&dir);
        let n = std::fs::read_dir(&dir2)
            .unwrap()
            .flatten()
            .filter(|e| {
                let p = e.path();
                p.extension().and_then(|x| x.to_str()) == Some("json")
            })
            .count();
        assert_eq!(n, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inflight_lock_shares_gate_per_url() {
        let a = in_flight_lock("https://example.com/z", false);
        let b = in_flight_lock("https://example.com/z", false);
        let c = in_flight_lock("https://example.com/w", false);
        assert!(Arc::ptr_eq(&a, &b));
        assert!(!Arc::ptr_eq(&a, &c));
    }
}
