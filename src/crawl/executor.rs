//! The executor: spend a plan through the v5 fetch engine.
//!
//! Requests start serially and may overlap on a healthy host. Checkpoints
//! commit completed rows in plan order, individually or in parallel batches.
//! A restart can retry unsaved work. A classified wall ends the host for this
//! job and is declared with its class and vendor.

use super::model::ModelSummary;
use super::model::plan::{Plan, PlanRow, PlanStop};
use super::{
    CrawlEscalation, CrawlOptions, CrawlPage, CrawlResult, FetchedPage, FocusStats,
    InventoryStatus, PageEscalator, PageFetcher, StopReason,
};
use crate::crawl::governor::Governor;
use crate::detect::walls::{Vendor, Verdict};
use crate::extract::{self, ContentKind, ExtractOptions, PartialContent};
use futures_util::stream::{FuturesUnordered, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const JOB_VERSION: u32 = 1;
const JOB_CAP: usize = 50;
const JOB_TTL_SECS: u64 = 7 * 86_400;
/// Hard ceiling on tier-2 browser escalations across an entire crawl job (at
/// most one escalation per host, never a render per page).
const MAX_CRAWL_ESCALATIONS: usize = 2;

/// Attempts are cumulative across resumes, including retries and reserves.
pub(crate) fn attempt_limit(planned: usize, reserves: usize) -> usize {
    planned + reserves.min(24) + 4
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStop {
    Covered,
    Budget,
    Deadline,
    Walled,
    Cancelled,
    Empty,
    Throttled,
}

impl RunStop {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Covered => "covered",
            Self::Budget => "budget",
            Self::Deadline => "deadline",
            Self::Walled => "walled",
            Self::Cancelled => "cancelled",
            Self::Empty => "empty",
            Self::Throttled => "throttled",
        }
    }

    fn as_stop(self) -> StopReason {
        match self {
            Self::Covered | Self::Empty => StopReason::FrontierEmpty,
            Self::Budget => StopReason::MaxPages,
            Self::Deadline => StopReason::Deadline,
            Self::Walled => StopReason::Walled,
            Self::Cancelled => StopReason::Cancelled,
            Self::Throttled => StopReason::ThrottledOut,
        }
    }

    fn terminal(self) -> bool {
        matches!(self, Self::Covered | Self::Walled | Self::Empty)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WallReport {
    pub url: String,
    /// `challenge`, `blocked`, `auth`, or `paywall`.
    pub class: String,
    pub vendor: Option<String>,
    pub status: u16,
    pub ask: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunSummary {
    pub job: String,
    pub planned: usize,
    pub fetched: usize,
    pub requests: usize,
    pub attempts: usize,
    pub throttled: usize,
    pub complete: bool,
    pub stop: RunStop,
    pub wall: Option<WallReport>,
    pub elapsed_ms: u64,
    pub page_ms_p50: u64,
    /// Per-page wall times, for the paired gate artifact.
    pub page_ms: Vec<u64>,
    pub plan_requests: usize,
    /// Tier-2 browser renders spent on this crawl (capped at 1 per host).
    #[serde(default)]
    pub tier2_renders: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredFocus {
    omitted: bool,
    blocks_total: usize,
    blocks_shown: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredPartial {
    reason: String,
    items_found: usize,
    items_total: Option<usize>,
}

/// A page as the job stores it. `PartialContent` carries a `&'static str`
/// reason, so it cannot be derived into a deserialize type directly.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredPage {
    focus: Option<StoredFocus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    requested_url: Option<String>,
    url: String,
    title: String,
    kind: ContentKind,
    markdown: String,
    chars: usize,
    next_offset: Option<usize>,
    partial: Option<StoredPartial>,
    quality: f32,
    duplicate: bool,
    parent: Option<String>,
    score: f64,
    lastmod: Option<String>,
    fetched_at: u64,
    #[serde(default)]
    fingerprint: Option<String>,
}

impl StoredPage {
    fn from_page(p: CrawlPage) -> Self {
        Self {
            focus: p.focus.map(|f| StoredFocus {
                omitted: f.omitted,
                blocks_total: f.blocks_total,
                blocks_shown: f.blocks_shown,
            }),
            requested_url: p.requested_url,
            url: p.url,
            title: p.title,
            kind: p.kind,
            markdown: p.markdown,
            chars: p.chars,
            next_offset: p.next_offset,
            partial: p.partial.map(|p| StoredPartial {
                reason: p.reason.into_owned(),
                items_found: p.items_found,
                items_total: p.items_total,
            }),
            quality: p.quality,
            duplicate: p.duplicate,
            parent: p.parent,
            score: p.score,
            lastmod: p.lastmod,
            fetched_at: p.fetched_at,
            fingerprint: p.fingerprint,
        }
    }

    fn into_page(self) -> CrawlPage {
        CrawlPage {
            focus: self.focus.map(|f| FocusStats {
                omitted: f.omitted,
                blocks_total: f.blocks_total,
                blocks_shown: f.blocks_shown,
            }),
            requested_url: self.requested_url,
            url: self.url,
            title: self.title,
            kind: self.kind,
            markdown: self.markdown,
            chars: self.chars,
            next_offset: self.next_offset,
            partial: self.partial.map(|p| PartialContent {
                reason: std::borrow::Cow::Owned(p.reason),
                items_found: p.items_found,
                items_total: p.items_total,
            }),
            quality: self.quality,
            duplicate: self.duplicate,
            parent: self.parent,
            score: self.score,
            lastmod: self.lastmod,
            fetched_at: self.fetched_at,
            fingerprint: self.fingerprint,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    version: u32,
    pub id: String,
    pub seed: String,
    pub plan: Plan,
    #[serde(default)]
    pub model: Option<ModelSummary>,
    #[serde(default)]
    pub pages: Vec<StoredPage>,
    #[serde(default)]
    pub skipped: Vec<(String, String)>,
    #[serde(default)]
    pub attempted: Vec<String>,
    #[serde(default)]
    pub requests: usize,
    #[serde(default)]
    pub attempts: usize,
    #[serde(default)]
    pub throttled: usize,
    #[serde(default)]
    pub page_ms: Vec<u64>,
    #[serde(default)]
    pub complete: bool,
    #[serde(default)]
    pub stop: Option<RunStop>,
    #[serde(default)]
    pub wall: Option<WallReport>,
    #[serde(default)]
    pub started_at: u64,
    #[serde(default)]
    pub updated_at: u64,
    /// Hosts that already spent their single tier-2 browser escalation in this
    /// job (persisted across resumes so a host is never escalated twice).
    #[serde(default)]
    pub escalated_hosts: Vec<String>,
    /// Total tier-2 browser renders spent in this job.
    #[serde(default)]
    pub tier2_renders: usize,
}

impl Job {
    /// A `pN` handle is the page's stable position in this job. Duplicate
    /// pages still occupy their position; the digest simply hides their card.
    pub fn page_by_handle(&self, handle: &str) -> Option<CrawlPage> {
        let n = handle.strip_prefix('p')?.parse::<usize>().ok()?;
        if n == 0 {
            return None;
        }
        self.pages.get(n - 1).cloned().map(StoredPage::into_page)
    }

    pub fn handle_count(&self) -> usize {
        self.pages.len()
    }
}

pub struct JobStore {
    root: PathBuf,
}

impl Default for JobStore {
    fn default() -> Self {
        Self {
            root: crate::paths::cache_dir().join("crawl").join("jobs"),
        }
    }
}

impl JobStore {
    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    fn path(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.json"))
    }

    pub fn create(
        &self,
        seed: &str,
        plan: Plan,
        model: Option<ModelSummary>,
    ) -> Result<Job, String> {
        let now = unix_now();
        let id = new_job_id(seed, now);
        let job = Job {
            version: JOB_VERSION,
            id,
            seed: seed.to_string(),
            plan,
            model,
            pages: Vec::new(),
            skipped: Vec::new(),
            attempted: Vec::new(),
            requests: 0,
            attempts: 0,
            throttled: 0,
            page_ms: Vec::new(),
            complete: false,
            stop: None,
            wall: None,
            started_at: now,
            updated_at: now,
            escalated_hosts: Vec::new(),
            tier2_renders: 0,
        };
        self.save(&job)?;
        Ok(job)
    }

    /// The newest job id, for a bare `crawl get pN` after a run.
    pub fn latest_id(&self) -> Result<String, String> {
        let entries = std::fs::read_dir(&self.root).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "no run jobs yet; run a crawl first".to_string(),
            _ => format!("run job dir: {e}"),
        })?;
        Self::latest_in(entries.map(|entry| entry.map(|e| e.path())))
    }

    fn latest_in(paths: impl Iterator<Item = std::io::Result<PathBuf>>) -> Result<String, String> {
        // Two small jobs can finish in the same second. Keep filesystem
        // precision so `p1` resolves to the latest job, not directory order.
        let mut best: Option<(SystemTime, String)> = None;
        for path in paths {
            let path = path.map_err(|e| format!("run job entry: {e}"))?;
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| is_valid_job_id(s))
            else {
                continue;
            };
            let stamp = match path.symlink_metadata().and_then(|m| m.modified()) {
                Ok(stamp) => stamp,
                // A concurrent save can sweep an expired job after read_dir.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("run job timestamp for {id}: {e}")),
            };
            if best.as_ref().is_none_or(|(t, _)| stamp > *t) {
                best = Some((stamp, id.to_string()));
            }
        }
        best.map(|(_, id)| id)
            .ok_or_else(|| "no run jobs yet; run a crawl first".to_string())
    }

    pub fn load(&self, id: &str) -> Result<Job, String> {
        if !is_valid_job_id(id) {
            return Err(format!("run job unknown or expired: {id}"));
        }
        let path = self.path(id);
        let raw = std::fs::read(&path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => format!("run job unknown or expired: {id}"),
            _ => format!("run job read for {id}: {e}"),
        })?;
        let job: Job =
            serde_json::from_slice(&raw).map_err(|_| format!("run job is corrupt: {id}"))?;
        if job.version != JOB_VERSION {
            return Err(format!(
                "run job version {} is not supported (expected {JOB_VERSION})",
                job.version
            ));
        }
        Ok(job)
    }

    pub fn save(&self, job: &Job) -> Result<(), String> {
        static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        static LAST_SWEEP_UNIX: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        std::fs::create_dir_all(&self.root).map_err(|e| format!("run job dir: {e}"))?;
        let path = self.path(&job.id);
        let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = self
            .root
            .join(format!("{}.{}.{seq}.tmp", job.id, std::process::id()));
        let bytes = serde_json::to_vec(job).map_err(|e| format!("run job encode: {e}"))?;
        crate::config::write_private(&tmp, &bytes).map_err(|e| format!("run job write: {e}"))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("run job rename: {e}"))?;
        let now = unix_now();
        let last = LAST_SWEEP_UNIX.load(std::sync::atomic::Ordering::Relaxed);
        if now.saturating_sub(last) >= 60
            && LAST_SWEEP_UNIX
                .compare_exchange(
                    last,
                    now,
                    std::sync::atomic::Ordering::AcqRel,
                    std::sync::atomic::Ordering::Relaxed,
                )
                .is_ok()
        {
            self.sweep();
        }
        Ok(())
    }

    fn sweep(&self) {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return;
        };
        let now = SystemTime::now();
        let mut live = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json")
                || !path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(is_valid_job_id)
            {
                continue;
            }
            // A missing timestamp cannot establish expiry. Keep filesystem
            // precision here too so cleanup agrees with latest_id.
            let Ok(modified) = entry.metadata().and_then(|m| m.modified()) else {
                continue;
            };
            if now
                .duration_since(modified)
                .is_ok_and(|age| age > Duration::from_secs(JOB_TTL_SECS))
            {
                let _ = std::fs::remove_file(&path);
            } else {
                live.push((modified, path));
            }
        }
        if live.len() <= JOB_CAP {
            return;
        }
        live.sort_unstable_by_key(|(t, _)| *t);
        for (_, path) in live.iter().take(live.len() - JOB_CAP) {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn is_valid_job_id(id: &str) -> bool {
    id.len() == 17 && id.starts_with('j') && id.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
}

fn new_job_id(seed: &str, now: u64) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in seed
        .as_bytes()
        .iter()
        .chain(now.to_le_bytes().iter())
        .chain(std::process::id().to_le_bytes().iter())
        .chain(seq.to_le_bytes().iter())
    {
        h = (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("j{h:016x}")
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn median_ms(mut values: Vec<u64>) -> u64 {
    if values.is_empty() {
        return 0;
    }
    values.sort_unstable();
    values[values.len() / 2]
}

/// Compare all stored text. Ignore only the source URL line inserted by
/// the renderer. For capped reads, include the full document fingerprint
/// so equal excerpts cannot hide different endings.
pub(super) fn page_sig(
    url: &str,
    title: &str,
    kind: ContentKind,
    markdown: &str,
    incomplete: bool,
    fingerprint: Option<&str>,
) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    title.trim().hash(&mut h);
    incomplete.hash(&mut h);
    if incomplete {
        fingerprint.unwrap_or(url).hash(&mut h);
    }
    let text = markdown.trim_end();
    if !matches!(kind, ContentKind::Text | ContentKind::Json)
        && let Some((head, body)) = text.split_once("\n\n")
        && head.lines().take(4).any(|line| line == url)
    {
        for line in head.lines().filter(|line| *line != url) {
            line.hash(&mut h);
        }
        body.hash(&mut h);
    } else {
        text.hash(&mut h);
    }
    h.finish()
}

/// Incomplete reads can establish a fingerprint, but their text must never
/// replace a complete baseline for a later `web_fetch since_last` comparison.
fn record_page(opts: &CrawlOptions, page: &CrawlPage) {
    if let Some(on_page) = &opts.on_page {
        let complete = page.next_offset.is_none()
            && page.partial.is_none()
            && !page.focus.as_ref().is_some_and(|f| f.omitted);
        on_page(
            &page.url,
            page.fingerprint.as_deref(),
            if complete { &page.markdown } else { "" },
            (!page.title.is_empty()).then_some(page.title.as_str()),
        );
    }
}

fn wall_of(page: &FetchedPage) -> Option<WallReport> {
    // status == 0 means no HTTP reply was received (network error, timeout, or
    // benched lane) — a transient transport failure, never an origin bot wall.
    if page.status == 0 {
        return None;
    }
    let (class, vendor) = match page.verdict {
        Verdict::Challenge(v) => ("challenge", Some(vendor_name(v).to_string())),
        Verdict::Blocked => ("blocked", None),
        Verdict::AuthWall => ("auth", None),
        Verdict::Paywall => ("paywall", None),
        Verdict::ContentOk | Verdict::SoftNotFound | Verdict::ServerError | Verdict::Empty => {
            return None;
        }
    };
    Some(WallReport {
        url: page.url.clone(),
        class: class.to_string(),
        vendor,
        status: page.status,
        ask: "another egress or a real browser driver (bladebro)".to_string(),
    })
}

/// Build a [`WallReport`] when seed preflight itself hit a wall and left no
/// plan rows to execute, so `run`/`full` declares `RunStop::Walled` instead of
/// silently collapsing to `RunStop::Empty`.
pub(crate) fn wall_from_seed_failure(
    seed: &str,
    sf: &super::SeedFailure,
    tier2_tried: bool,
) -> Option<WallReport> {
    if sf.status == 0 || sf.robots.is_some() || sf.denial.is_some() {
        return None;
    }
    let verdict = sf.verdict.as_deref()?;
    let (class, mut vendor) = if let Some(rest) = verdict.strip_prefix("Challenge(") {
        let name = rest.trim_end_matches(')').to_ascii_lowercase();
        (
            "challenge",
            (!name.is_empty() && name != "generic").then_some(name),
        )
    } else if verdict == "Blocked" {
        ("blocked", None)
    } else if verdict == "AuthWall" {
        ("auth", None)
    } else if verdict == "Paywall" {
        ("paywall", None)
    } else {
        return None;
    };
    if vendor.is_none()
        && let Some(err) = sf.error.as_deref()
        && let Some(rest) = err.strip_prefix("tier 2 render also blocked (")
    {
        let v = rest.trim_end_matches(')').trim();
        if !v.is_empty() {
            vendor = Some(v.to_string());
        }
    }
    let ask = if tier2_tried {
        "the local engine and the owned browser both read only a wall — try another egress or another source"
    } else {
        "another egress or a real browser driver (bladebro)"
    };
    Some(WallReport {
        url: sf.landing.clone().unwrap_or_else(|| seed.to_string()),
        class: class.to_string(),
        vendor,
        status: sf.status,
        ask: ask.to_string(),
    })
}

fn vendor_name(v: Vendor) -> &'static str {
    match v {
        Vendor::Cloudflare => "cloudflare",
        Vendor::DataDome => "datadome",
        Vendor::Akamai => "akamai",
        Vendor::Kasada => "kasada",
        Vendor::PerimeterX => "perimeterx",
        Vendor::Imperva => "imperva",
        Vendor::Sucuri => "sucuri",
        Vendor::Wordfence => "wordfence",
        Vendor::Generic => "generic",
    }
}

fn host_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .unwrap_or_default()
}

async fn wait_lane(governor: &Governor, host: &str, seq: u64, deadline: Instant) -> Option<String> {
    loop {
        if Instant::now() >= deadline {
            return None;
        }
        if let Some(lane) = governor.best_lane(host) {
            let id = lane.id.clone();
            let wait = governor.wait_for(host, &id, seq);
            if wait.is_zero() {
                return Some(id);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            tokio::time::sleep(wait.min(remaining)).await;
            // Loop back so deadline expiry returns `None` and the next
            // `wait_for` atomically advances `next_allowed` for this slot.
            continue;
        }
        // The shared host penalty box is still closed. Wait for it, not
        // for a fresh lane; a rate limit is waited out, never rotated.
        let wait = governor.wait_for(host, "*", seq);
        let remaining = deadline.saturating_duration_since(Instant::now());
        if wait.is_zero() {
            return Some("direct".to_string());
        }
        tokio::time::sleep(wait.min(remaining)).await;
    }
}

fn cancelled(opts: &CrawlOptions) -> bool {
    opts.cancel.as_ref().is_some_and(|rx| *rx.borrow())
}

/// A deadline, cancel or throttle stop happened before a page outcome.
/// The row must stay resumable: remove it from the persisted attempted set.
fn forget_attempt(job: &mut Job, attempted: &mut HashSet<String>, url: &str) {
    job.attempted.retain(|u| u != url);
    attempted.remove(url);
}

fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis() as u64
}

pub async fn execute(
    fetch: PageFetcher,
    governor: Arc<Governor>,
    opts: &CrawlOptions,
    store: &JobStore,
    job: Job,
) -> Result<CrawlResult, String> {
    execute_with_escalator(fetch, governor, None, opts, store, job).await
}

pub async fn execute_with_escalator(
    fetch: PageFetcher,
    governor: Arc<Governor>,
    escalator: Option<PageEscalator>,
    opts: &CrawlOptions,
    store: &JobStore,
    job: Job,
) -> Result<CrawlResult, String> {
    execute_with_seed(fetch, governor, escalator, None, opts, store, job).await
}

fn norm_url_key(url: &str) -> String {
    url::Url::parse(url)
        .map(|u| super::frontier::normalize(&u))
        .unwrap_or_else(|_| url.to_string())
}

struct WaveFetched {
    page: FetchedPage,
    elapsed_ms: u64,
    from_prefetch: bool,
    extracted: Option<Result<Result<extract::Extracted, extract::ExtractError>, ()>>,
}

enum WaveFetchOutcome {
    Deadline,
    Fetched(Box<WaveFetched>),
}

#[allow(clippy::too_many_arguments)]
async fn fetch_and_maybe_extract(
    fetch: PageFetcher,
    row: PlanRow,
    lane: String,
    prefetched: Option<FetchedPage>,
    stagger: Duration,
    deadline_at: Instant,
    per_page_max: usize,
) -> (PlanRow, String, WaveFetchOutcome) {
    if let Some(page) = prefetched {
        let extracted = maybe_extract(&page, deadline_at, per_page_max).await;
        return (
            row,
            lane,
            WaveFetchOutcome::Fetched(Box::new(WaveFetched {
                page,
                elapsed_ms: 0,
                from_prefetch: true,
                extracted,
            })),
        );
    }
    if !stagger.is_zero() {
        let remaining = deadline_at.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return (row, lane, WaveFetchOutcome::Deadline);
        }
        tokio::time::sleep(stagger.min(remaining)).await;
    }
    if Instant::now() >= deadline_at {
        return (row, lane, WaveFetchOutcome::Deadline);
    }
    let t0 = Instant::now();
    let fetched = tokio::time::timeout_at(
        deadline_at.into(),
        fetch(row.url.clone(), lane.clone(), None, None),
    )
    .await;
    let ms = t0.elapsed().as_millis() as u64;
    let Ok(page) = fetched else {
        return (row, lane, WaveFetchOutcome::Deadline);
    };
    let extracted = maybe_extract(&page, deadline_at, per_page_max).await;
    (
        row,
        lane,
        WaveFetchOutcome::Fetched(Box::new(WaveFetched {
            page,
            elapsed_ms: ms,
            from_prefetch: false,
            extracted,
        })),
    )
}

async fn maybe_extract(
    page: &FetchedPage,
    deadline_at: Instant,
    per_page_max: usize,
) -> Option<Result<Result<extract::Extracted, extract::ExtractError>, ()>> {
    if !matches!(page.verdict, Verdict::ContentOk)
        || !(200..300).contains(&page.status)
        || page.denied.is_some()
    {
        return None;
    }
    let ctype = page
        .headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.as_str())
        .unwrap_or("");
    if crate::fetch::guards::is_binary(&page.body, ctype) {
        return None;
    }
    let eo = ExtractOptions {
        focus: None,
        max_chars: Some(per_page_max),
        verified: !page.lane.starts_with("browser:"),
        ..Default::default()
    };
    match tokio::time::timeout_at(
        deadline_at.into(),
        extract::extract_off_worker(&page.body, ctype, &page.url, &eo),
    )
    .await
    {
        Ok(res) => Some(Ok(res)),
        Err(_) => Some(Err(())),
    }
}

pub async fn execute_with_seed(
    fetch: PageFetcher,
    governor: Arc<Governor>,
    escalator: Option<PageEscalator>,
    prefetched_seed: Option<FetchedPage>,
    opts: &CrawlOptions,
    store: &JobStore,
    mut job: Job,
) -> Result<CrawlResult, String> {
    let started = Instant::now();
    let deadline_at = started + opts.deadline;

    // A completed or walled job is idempotent: resume returns exactly what
    // the earlier run produced, with no network request.
    if job.complete || job.wall.is_some() {
        if job.wall.is_some() && job.stop.is_none() {
            job.stop = Some(RunStop::Walled);
            store.save(&job)?;
        }
        return Ok(finish(job, started));
    }
    if job.stop.is_some_and(|s| s.terminal()) {
        return Ok(finish(job, started));
    }
    job.stop = None;

    let target = job.plan.pages.len();
    if target == 0 {
        job.stop = Some(RunStop::Empty);
        job.complete = false;
        store.save(&job)?;
        return Ok(finish(job, started));
    }

    let mut prefetched: HashMap<String, FetchedPage> = HashMap::new();
    let mut proven_hosts: HashSet<String> = job
        .pages
        .iter()
        .map(|p| host_of(&p.url))
        .filter(|h| !job.escalated_hosts.iter().any(|e| e == h))
        .collect();
    if let Some(seed_page) = prefetched_seed
        && matches!(seed_page.verdict, Verdict::ContentOk)
        && (200..300).contains(&seed_page.status)
    {
        // A seed that only succeeded via Tier-2 browser escalation never proved
        // direct HTTP is clean: keep the host on the serial path so page 2+
        // doesn't burst concurrent direct requests into the bot wall.
        if !seed_page.lane.starts_with("browser:") {
            let h = host_of(&seed_page.url);
            if !h.is_empty() {
                proven_hosts.insert(h);
            }
            let sh = host_of(&job.seed);
            if !sh.is_empty() {
                proven_hosts.insert(sh);
            }
        }
        let key = norm_url_key(&seed_page.url);
        prefetched.insert(key, seed_page);
    }

    let mut attempted: HashSet<String> = job.attempted.iter().cloned().collect();
    let mut rows: VecDeque<PlanRow> = job
        .plan
        .pages
        .iter()
        .chain(job.plan.reserves.iter())
        .filter(|row| !attempted.contains(&row.url))
        .cloned()
        .collect();
    let host_budget = attempt_limit(target, job.plan.reserves.len());
    let mut done = job.pages.len();
    let mut seq = job.attempts as u64;
    let mut sigs: HashSet<u64> = job
        .pages
        .iter()
        .map(|p| {
            page_sig(
                &p.url,
                &p.title,
                p.kind,
                &p.markdown,
                p.next_offset.is_some() || p.partial.is_some(),
                p.fingerprint.as_deref(),
            )
        })
        .collect();
    let mut used_chars: usize = job
        .pages
        .iter()
        .filter(|p| !p.duplicate)
        .map(|p| p.chars)
        .sum();
    let mut stop: Option<RunStop> = None;

    'work: while done < target && !rows.is_empty() {
        if cancelled(opts) {
            stop = Some(RunStop::Cancelled);
            break;
        }
        if Instant::now() >= deadline_at {
            stop = Some(RunStop::Deadline);
            break;
        }
        if job.attempts >= host_budget || used_chars >= opts.max_total_chars {
            stop = Some(RunStop::Budget);
            break;
        }
        // Discard any leading duplicate rows before inspecting wave eligibility.
        while let Some(front) = rows.front() {
            if attempted.contains(&front.url) {
                rows.pop_front();
            } else {
                break;
            }
        }
        let Some(first_host) = rows.front().map(|r| host_of(&r.url)) else {
            break;
        };

        // Adaptive concurrency: run a bounded wave only on hosts already
        // proven clean (preflight or first page returned 200 ContentOk) and
        // healthy in the governor (no Crawl-delay, no penalty box, rung == 0).
        // Unproven, throttled, or Crawl-delay hosts always run 1-by-1 so a
        // wall stops in 1 request and backoff is honored exactly.
        let parallel_ok = opts.concurrency > 1
            && proven_hosts.contains(&first_host)
            && !job.escalated_hosts.iter().any(|h| h == &first_host)
            && governor.can_parallelize(&first_host);
        let want = if parallel_ok {
            opts.concurrency
                .min(target.saturating_sub(done))
                .min(host_budget.saturating_sub(job.attempts))
                .max(1)
        } else {
            1
        };

        if want > 1
            && let Some(lane_info) = governor.best_lane(&first_host)
        {
            // Check there are at least 2 consecutive unattempted rows on this
            // host before spinning up the sliding window.
            let same_host_avail = rows
                .iter()
                .take(want)
                .take_while(|r| !attempted.contains(&r.url) && host_of(&r.url) == first_host)
                .count();
            if same_host_avail > 1 {
                let lane = lane_info.id.clone();
                let mut in_flight = FuturesUnordered::new();
                let mut inflight_rows: BTreeMap<usize, PlanRow> = BTreeMap::new();
                let mut ready: BTreeMap<usize, (PlanRow, String, WaveFetchOutcome)> =
                    BTreeMap::new();
                let mut next_slot = 0usize;
                let mut commit_slot = 0usize;
                let mut wave_halted = false;
                let mut throttle_requeue = false;
                let mut committed_since_save = 0usize;

                let dispatch_more = |rows: &mut VecDeque<PlanRow>,
                                     attempted: &mut HashSet<String>,
                                     job: &Job,
                                     prefetched: &mut HashMap<String, FetchedPage>,
                                     in_flight: &mut FuturesUnordered<_>,
                                     inflight_rows: &mut BTreeMap<usize, PlanRow>,
                                     next_slot: &mut usize,
                                     seq: &mut u64,
                                     ready_len: usize,
                                     done: usize| {
                    let mut burst_idx = 0usize;
                    let mut stagger_acc = Duration::ZERO;
                    while in_flight.len() < opts.concurrency
                        && done + ready_len + in_flight.len() < target
                        && job.attempts + ready_len + in_flight.len() < host_budget
                        && governor.can_parallelize(&first_host)
                    {
                        while let Some(front) = rows.front() {
                            if attempted.contains(&front.url) {
                                rows.pop_front();
                            } else {
                                break;
                            }
                        }
                        let matches_host =
                            rows.front().is_some_and(|r| host_of(&r.url) == first_host);
                        if !matches_host {
                            break;
                        }
                        let row = rows.pop_front().expect("checked non-empty");
                        if !attempted.insert(row.url.clone()) {
                            continue;
                        }
                        let slot = *next_slot;
                        *next_slot += 1;
                        inflight_rows.insert(slot, row.clone());
                        let pre = prefetched.remove(&norm_url_key(&row.url));
                        let stagger = if pre.is_some() || burst_idx == 0 {
                            Duration::ZERO
                        } else {
                            stagger_acc += governor.healthy_stagger(*seq);
                            stagger_acc
                        };
                        *seq = seq.wrapping_add(1);
                        burst_idx += 1;
                        let fut = fetch_and_maybe_extract(
                            fetch.clone(),
                            row,
                            lane.clone(),
                            pre,
                            stagger,
                            deadline_at,
                            opts.per_page_max,
                        );
                        in_flight.push(async move { (slot, fut.await) });
                    }
                };

                dispatch_more(
                    &mut rows,
                    &mut attempted,
                    &job,
                    &mut prefetched,
                    &mut in_flight,
                    &mut inflight_rows,
                    &mut next_slot,
                    &mut seq,
                    ready.len(),
                    done,
                );

                while let Some((slot, item)) = in_flight.next().await {
                    inflight_rows.remove(&slot);
                    ready.insert(slot, item);

                    while let Some((row, lane, outcome)) = ready.remove(&commit_slot) {
                        commit_slot += 1;
                        // A checkpoint may run while later slots are still
                        // in flight. Persist only processed rows so a crash
                        // never turns unfinished requests into skipped pages.
                        job.attempted.push(row.url.clone());
                        let (mut page, ms, from_prefetch, pre_extracted) = match outcome {
                            WaveFetchOutcome::Deadline => {
                                job.attempts += 1;
                                job.requests += 1;
                                forget_attempt(&mut job, &mut attempted, &row.url);
                                stop = Some(RunStop::Deadline);
                                wave_halted = true;
                                break;
                            }
                            WaveFetchOutcome::Fetched(f) => {
                                (f.page, f.elapsed_ms, f.from_prefetch, f.extracted)
                            }
                        };
                        if !from_prefetch {
                            job.attempts += 1;
                            job.requests += 1;
                            job.page_ms.push(ms);
                        }

                        if matches!(page.status, 429 | 503)
                            && !matches!(page.verdict, Verdict::Challenge(_))
                        {
                            job.throttled += 1;
                            governor.on_throttled(&first_host, &lane);
                            // Re-queue this row plus any higher-slot rows in planned order
                            // so the next iteration runs serially with backoff.
                            let mut trailing: Vec<(usize, PlanRow)> = vec![(commit_slot - 1, row)];
                            for (s, (r, _, _)) in std::mem::take(&mut ready) {
                                trailing.push((s, r));
                            }
                            for (s, r) in std::mem::take(&mut inflight_rows) {
                                trailing.push((s, r));
                            }
                            trailing.sort_by_key(|(s, _)| *s);
                            for (_, r) in trailing.into_iter().rev() {
                                forget_attempt(&mut job, &mut attempted, &r.url);
                                rows.push_front(r);
                            }
                            throttle_requeue = true;
                            break;
                        }

                        if let Some(denial) = &page.denied {
                            job.skipped
                                .push((row.url.clone(), super::policy_skip_reason(denial)));
                            continue;
                        }

                        let mut extracted_opt = pre_extracted;
                        if let Some(mut wall) = wall_of(&page) {
                            let already_escalated =
                                job.escalated_hosts.iter().any(|h| h == &first_host);
                            let can_escalate =
                                matches!(wall.class.as_str(), "challenge" | "blocked")
                                    && lane == "direct"
                                    && !already_escalated
                                    && job.escalated_hosts.len() < MAX_CRAWL_ESCALATIONS
                                    && escalator.is_some();
                            if can_escalate {
                                let esc = escalator.as_ref().expect("checked");
                                let remaining =
                                    deadline_at.saturating_duration_since(Instant::now());
                                let outcome = tokio::time::timeout_at(
                                    deadline_at.into(),
                                    esc(row.url.clone(), lane.clone(), page.clone(), remaining),
                                )
                                .await;
                                let Ok(esc_result) = outcome else {
                                    forget_attempt(&mut job, &mut attempted, &row.url);
                                    stop = Some(RunStop::Deadline);
                                    wave_halted = true;
                                    break;
                                };
                                match esc_result {
                                    CrawlEscalation::Content(rendered) => {
                                        if rendered.lane != "browser:cache" {
                                            job.escalated_hosts.push(first_host.clone());
                                            job.tier2_renders += 1;
                                        }
                                        page = *rendered;
                                        extracted_opt =
                                            maybe_extract(&page, deadline_at, opts.per_page_max)
                                                .await;
                                    }
                                    CrawlEscalation::Walled { vendor } => {
                                        job.escalated_hosts.push(first_host.clone());
                                        job.tier2_renders += 1;
                                        if wall.vendor.is_none() {
                                            wall.vendor = vendor;
                                        }
                                        wall.ask = "the local engine and the owned browser both read only a wall — try another egress or another source".to_string();
                                        job.wall = Some(wall);
                                        stop = Some(RunStop::Walled);
                                        wave_halted = true;
                                        break;
                                    }
                                    CrawlEscalation::Skipped => {
                                        job.wall = Some(wall);
                                        stop = Some(RunStop::Walled);
                                        wave_halted = true;
                                        break;
                                    }
                                }
                            } else {
                                if already_escalated {
                                    wall.ask = "tier 2 escalated once on this host, but subsequent pages stayed walled — use web_fetch for single pages or try another egress".to_string();
                                }
                                job.wall = Some(wall);
                                stop = Some(RunStop::Walled);
                                wave_halted = true;
                                break;
                            }
                        }

                        if !matches!(page.verdict, Verdict::ContentOk)
                            || !(200..300).contains(&page.status)
                        {
                            if page.status == 0 {
                                governor.on_error(&first_host, &lane);
                            }
                            let reason = page
                                .error_hint
                                .clone()
                                .unwrap_or_else(|| format!("{:?}", page.verdict));
                            job.skipped.push((row.url.clone(), reason));
                            continue;
                        }

                        if !from_prefetch && !page.lane.starts_with("browser:") {
                            governor.on_success(&first_host, &lane, page.latency);
                        }
                        let ctype = page
                            .headers
                            .iter()
                            .find(|(n, _)| n.eq_ignore_ascii_case("content-type"))
                            .map(|(_, v)| v.as_str())
                            .unwrap_or("");
                        if crate::fetch::guards::is_binary(&page.body, ctype) {
                            let kind = ctype
                                .split(';')
                                .next()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("unknown");
                            job.skipped
                                .push((row.url.clone(), format!("binary ({kind})")));
                            continue;
                        }
                        let extracted = match extracted_opt {
                            Some(res) => res,
                            None => {
                                match maybe_extract(&page, deadline_at, opts.per_page_max).await {
                                    Some(res) => res,
                                    None => {
                                        job.skipped
                                            .push((row.url.clone(), "extract failed".into()));
                                        continue;
                                    }
                                }
                            }
                        };
                        let Ok(Ok(r)) = extracted else {
                            if extracted.is_err() {
                                forget_attempt(&mut job, &mut attempted, &row.url);
                                stop = Some(RunStop::Deadline);
                                wave_halted = true;
                                break;
                            }
                            let reason = match extracted {
                                Ok(Err(e)) => format!("extract failed: {e}"),
                                _ => "extract failed".into(),
                            };
                            job.skipped.push((row.url.clone(), reason));
                            continue;
                        };

                        if r.missing_list() {
                            job.skipped
                                .push((row.url.clone(), extract::listings::EMPTY_REASON.into()));
                            continue;
                        }
                        let mut md = r.markdown;
                        let mut chars = md.chars().count();
                        let mut next_offset = r.next_offset;
                        let mut budget_after = false;
                        let sig = page_sig(
                            &page.url,
                            r.title.as_deref().unwrap_or(""),
                            r.content_kind,
                            &md,
                            r.next_offset.is_some() || r.partial.is_some(),
                            r.fingerprint.as_deref(),
                        );
                        let duplicate = sigs.contains(&sig);
                        if !duplicate && r.quality < opts.min_quality {
                            job.skipped.push((
                                page.url.clone(),
                                format!("low quality ({:.2})", r.quality),
                            ));
                            continue;
                        }
                        if !duplicate {
                            sigs.insert(sig);
                            let remaining = opts.max_total_chars.saturating_sub(used_chars);
                            if chars > remaining {
                                let cut = md
                                    .char_indices()
                                    .nth(remaining)
                                    .map(|(i, _)| i)
                                    .unwrap_or(md.len());
                                md.truncate(cut);
                                chars = remaining;
                                next_offset = Some(cut.min(r.next_offset.unwrap_or(usize::MAX)));
                                budget_after = true;
                            }
                            used_chars += chars;
                        }

                        let crawled = CrawlPage {
                            focus: opts.focus.as_ref().map(|_| FocusStats {
                                omitted: r.focus_omitted,
                                blocks_total: r.blocks_total,
                                blocks_shown: r.blocks_shown,
                            }),
                            requested_url: (page.url != row.url).then_some(row.url),
                            url: page.url.clone(),
                            title: r.title.unwrap_or_default(),
                            kind: r.content_kind,
                            markdown: md,
                            chars,
                            next_offset,
                            partial: r.partial,
                            quality: r.quality,
                            duplicate,
                            parent: None,
                            score: row.score,
                            lastmod: row.freshness.clone(),
                            fetched_at: unix_now(),
                            fingerprint: r.fingerprint,
                        };
                        record_page(opts, &crawled);
                        job.pages.push(StoredPage::from_page(crawled));
                        done += 1;
                        committed_since_save += 1;
                        if committed_since_save >= opts.concurrency {
                            job.stop = None;
                            store.save(&job)?;
                            committed_since_save = 0;
                        }
                        if let Some(cb) = &opts.progress {
                            cb(done, rows.len() + in_flight.len() + ready.len());
                        }
                        if budget_after || (done < target && used_chars >= opts.max_total_chars) {
                            stop = Some(RunStop::Budget);
                            wave_halted = true;
                            break;
                        }
                        if done >= target {
                            wave_halted = true;
                            break;
                        }
                    }

                    if wave_halted || throttle_requeue {
                        break;
                    }
                    if cancelled(opts) {
                        stop = Some(RunStop::Cancelled);
                        wave_halted = true;
                        break;
                    }
                    if Instant::now() >= deadline_at {
                        stop = Some(RunStop::Deadline);
                        wave_halted = true;
                        break;
                    }
                    dispatch_more(
                        &mut rows,
                        &mut attempted,
                        &job,
                        &mut prefetched,
                        &mut in_flight,
                        &mut inflight_rows,
                        &mut next_slot,
                        &mut seq,
                        ready.len(),
                        done,
                    );
                }

                // Clean up any uncommitted trailing slots on halt so resume stays exact.
                if wave_halted {
                    for (_, (r, _, _)) in ready {
                        forget_attempt(&mut job, &mut attempted, &r.url);
                    }
                    for (_, r) in inflight_rows {
                        forget_attempt(&mut job, &mut attempted, &r.url);
                    }
                }
                drop(in_flight);
                job.stop = None;
                store.save(&job)?;
                if wave_halted || done >= target {
                    break 'work;
                }
                continue 'work;
            }
        }

        let row = rows.pop_front().expect("checked non-empty");
        if !attempted.insert(row.url.clone()) {
            continue;
        }
        job.attempted.push(row.url.clone());
        let host = host_of(&row.url);
        let mut retried_throttle = false;
        let mut row_done = false;

        'fetch: loop {
            if cancelled(opts) {
                forget_attempt(&mut job, &mut attempted, &row.url);
                stop = Some(RunStop::Cancelled);
                break 'work;
            }
            if Instant::now() >= deadline_at {
                forget_attempt(&mut job, &mut attempted, &row.url);
                stop = Some(RunStop::Deadline);
                break 'work;
            }
            let (lane, mut page, from_prefetch) =
                if let Some(pre) = prefetched.remove(&norm_url_key(&row.url)) {
                    ("direct".to_string(), pre, true)
                } else {
                    let Some(lane) = wait_lane(&governor, &host, seq, deadline_at).await else {
                        forget_attempt(&mut job, &mut attempted, &row.url);
                        stop = Some(RunStop::Deadline);
                        break 'work;
                    };
                    seq = seq.wrapping_add(1);
                    let t0 = Instant::now();
                    let fetched = tokio::time::timeout_at(
                        deadline_at.into(),
                        fetch(row.url.clone(), lane.clone(), None, None),
                    )
                    .await;
                    let Some(page) = fetched.ok() else {
                        job.attempts += 1;
                        job.requests += 1;
                        job.page_ms.push(t0.elapsed().as_millis() as u64);
                        forget_attempt(&mut job, &mut attempted, &row.url);
                        stop = Some(RunStop::Deadline);
                        break 'work;
                    };
                    job.attempts += 1;
                    job.requests += 1;
                    job.page_ms.push(t0.elapsed().as_millis() as u64);
                    (lane, page, false)
                };

            if matches!(page.status, 429 | 503) && !matches!(page.verdict, Verdict::Challenge(_)) {
                job.throttled += 1;
                governor.on_throttled(&host, &lane);
                let reason = format!("http {} (host throttled)", page.status);
                if !retried_throttle && Instant::now() < deadline_at {
                    retried_throttle = true;
                    let wait = governor
                        .wait_for(&host, &lane, seq)
                        .min(deadline_at.saturating_duration_since(Instant::now()));
                    if wait > Duration::ZERO {
                        tokio::time::sleep(wait).await;
                    }
                    continue 'fetch;
                }
                job.skipped.push((row.url.clone(), reason));
                forget_attempt(&mut job, &mut attempted, &row.url);
                stop = Some(RunStop::Throttled);
                break 'work;
            }

            if let Some(denial) = &page.denied {
                job.skipped
                    .push((row.url.clone(), super::policy_skip_reason(denial)));
                break 'fetch;
            }
            if let Some(mut wall) = wall_of(&page) {
                let already_escalated = job.escalated_hosts.iter().any(|h| h == &host);
                let can_escalate = matches!(wall.class.as_str(), "challenge" | "blocked")
                    && lane == "direct"
                    && !already_escalated
                    && job.escalated_hosts.len() < MAX_CRAWL_ESCALATIONS
                    && escalator.is_some();
                if can_escalate {
                    let esc = escalator.as_ref().expect("checked");
                    let remaining = deadline_at.saturating_duration_since(Instant::now());
                    let outcome = tokio::time::timeout_at(
                        deadline_at.into(),
                        esc(row.url.clone(), lane.clone(), page.clone(), remaining),
                    )
                    .await;
                    let Ok(esc_result) = outcome else {
                        forget_attempt(&mut job, &mut attempted, &row.url);
                        stop = Some(RunStop::Deadline);
                        break 'work;
                    };
                    match esc_result {
                        CrawlEscalation::Content(rendered) => {
                            if rendered.lane != "browser:cache" {
                                job.escalated_hosts.push(host.clone());
                                job.tier2_renders += 1;
                            }
                            page = *rendered;
                        }
                        CrawlEscalation::Walled { vendor } => {
                            job.escalated_hosts.push(host.clone());
                            job.tier2_renders += 1;
                            if wall.vendor.is_none() {
                                wall.vendor = vendor;
                            }
                            wall.ask = "the local engine and the owned browser both read only a wall — try another egress or another source".to_string();
                            job.wall = Some(wall);
                            stop = Some(RunStop::Walled);
                            break 'work;
                        }
                        CrawlEscalation::Skipped => {
                            job.wall = Some(wall);
                            stop = Some(RunStop::Walled);
                            break 'work;
                        }
                    }
                } else if already_escalated
                    && let Some(cached) = {
                        let ttl = crate::config::cfg().browser.render_ttl_secs;
                        if ttl > 0 {
                            crate::fetch::browser::store::fresh(&row.url, ttl)
                        } else {
                            None
                        }
                    }
                {
                    // Reuse a render cached earlier (e.g. from seed preflight) without
                    // firing a second browser render on this host.
                    page = FetchedPage {
                        url: cached.final_url,
                        status: 200,
                        headers: vec![(
                            "content-type".to_string(),
                            "text/html; charset=utf-8".to_string(),
                        )],
                        body: cached.html.into_bytes(),
                        verdict: Verdict::ContentOk,
                        latency: Duration::ZERO,
                        lane: "browser:cache".to_string(),
                        route: None,
                        cached: true,
                        error_hint: None,
                        denied: None,
                    };
                } else {
                    if already_escalated {
                        wall.ask = "tier 2 escalated once on this host, but subsequent pages stayed walled — use web_fetch for single pages or try another egress".to_string();
                    }
                    job.wall = Some(wall);
                    stop = Some(RunStop::Walled);
                    break 'work;
                }
            }
            if !matches!(page.verdict, Verdict::ContentOk) || !(200..300).contains(&page.status) {
                if page.status == 0 {
                    governor.on_error(&host, &lane);
                }
                let reason = page
                    .error_hint
                    .clone()
                    .unwrap_or_else(|| format!("{:?}", page.verdict));
                job.skipped.push((row.url.clone(), reason));
                break 'fetch;
            }

            if !from_prefetch && !page.lane.starts_with("browser:") {
                governor.on_success(&host, &lane, page.latency);
            }
            if !host.is_empty() && !page.lane.starts_with("browser:") {
                proven_hosts.insert(host.clone());
            }
            let ctype = page
                .headers
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case("content-type"))
                .map(|(_, v)| v.as_str())
                .unwrap_or("");
            if crate::fetch::guards::is_binary(&page.body, ctype) {
                let kind = ctype
                    .split(';')
                    .next()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("unknown");
                job.skipped
                    .push((row.url.clone(), format!("binary ({kind})")));
                break 'fetch;
            }
            // The job stores the full extracted page: `crawl get pN` must be
            // lossless. The digest applies the focus at card time instead.
            let eo = ExtractOptions {
                focus: None,
                max_chars: Some(opts.per_page_max),
                verified: !page.lane.starts_with("browser:"),
                ..Default::default()
            };
            let extracted = tokio::time::timeout_at(
                deadline_at.into(),
                extract::extract_off_worker(&page.body, ctype, &page.url, &eo),
            )
            .await;
            let Ok(Ok(r)) = extracted else {
                if extracted.is_err() {
                    forget_attempt(&mut job, &mut attempted, &row.url);
                    stop = Some(RunStop::Deadline);
                    break 'work;
                }
                let reason = match extracted {
                    Ok(Err(e)) => format!("extract failed: {e}"),
                    _ => "extract failed".into(),
                };
                job.skipped.push((row.url.clone(), reason));
                break 'fetch;
            };

            if r.missing_list() {
                job.skipped
                    .push((row.url.clone(), extract::listings::EMPTY_REASON.into()));
                break 'fetch;
            }
            let mut md = r.markdown;
            let mut chars = md.chars().count();
            let mut next_offset = r.next_offset;
            let mut budget_after = false;
            let sig = page_sig(
                &page.url,
                r.title.as_deref().unwrap_or(""),
                r.content_kind,
                &md,
                r.next_offset.is_some() || r.partial.is_some(),
                r.fingerprint.as_deref(),
            );
            let duplicate = sigs.contains(&sig);
            if !duplicate && r.quality < opts.min_quality {
                job.skipped
                    .push((page.url.clone(), format!("low quality ({:.2})", r.quality)));
                break 'fetch;
            }
            if !duplicate {
                sigs.insert(sig);
                let remaining = opts.max_total_chars.saturating_sub(used_chars);
                if chars > remaining {
                    let cut = md
                        .char_indices()
                        .nth(remaining)
                        .map(|(i, _)| i)
                        .unwrap_or(md.len());
                    md.truncate(cut);
                    chars = remaining;
                    next_offset = Some(cut.min(r.next_offset.unwrap_or(usize::MAX)));
                    budget_after = true;
                }
                used_chars += chars;
            }

            let page = CrawlPage {
                focus: opts.focus.as_ref().map(|_| FocusStats {
                    omitted: r.focus_omitted,
                    blocks_total: r.blocks_total,
                    blocks_shown: r.blocks_shown,
                }),
                requested_url: (page.url != row.url).then_some(row.url),
                url: page.url.clone(),
                title: r.title.unwrap_or_default(),
                kind: r.content_kind,
                markdown: md,
                chars,
                next_offset,
                partial: r.partial,
                quality: r.quality,
                duplicate,
                parent: None,
                score: row.score,
                lastmod: row.freshness.clone(),
                fetched_at: unix_now(),
                fingerprint: r.fingerprint,
            };
            record_page(opts, &page);
            job.pages.push(StoredPage::from_page(page));
            done += 1;
            job.stop = None;
            store.save(&job)?;
            if let Some(cb) = &opts.progress {
                cb(done, rows.len());
            }
            row_done = true;
            if budget_after || (done < target && used_chars >= opts.max_total_chars) {
                stop = Some(RunStop::Budget);
                break 'work;
            }
            break 'fetch;
        }

        if !row_done {
            job.stop = None;
            store.save(&job)?;
        }
        if done >= target {
            break;
        }
    }

    if stop.is_none() {
        if done >= target {
            stop = Some(if job.plan.stop == PlanStop::Budget {
                RunStop::Budget
            } else {
                RunStop::Covered
            });
        } else if rows.is_empty() {
            stop = Some(if done == 0 && job.wall.is_some() {
                RunStop::Walled
            } else if done == 0 {
                RunStop::Empty
            } else {
                RunStop::Budget
            });
        } else {
            stop = Some(RunStop::Budget);
        }
    }
    job.stop = stop;
    job.complete =
        done >= target && matches!(job.stop, Some(RunStop::Covered) | Some(RunStop::Budget));
    store.save(&job)?;
    Ok(finish(job, started))
}

fn seed_host(seed: &str) -> String {
    let trimmed = seed.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let parsed = if trimmed.contains("://") {
        url::Url::parse(trimmed).ok()
    } else {
        url::Url::parse(&format!("https://{trimmed}")).ok()
    };
    parsed
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .unwrap_or_default()
}

fn finish(job: Job, started: Instant) -> CrawlResult {
    // The dossier is the delta memory: record every completed page's
    // fingerprint/lastmod here, after the bytes are safely in the job.
    let host = job
        .model
        .as_ref()
        .map(|m| m.host.clone())
        .unwrap_or_else(|| seed_host(&job.plan.seed));
    let updates: Vec<super::model::dossier::PageUpdate> = job
        .pages
        .iter()
        .map(|p| super::model::dossier::PageUpdate {
            // Diff looks up the inventory row, even when it redirected.
            url: p.requested_url.as_ref().unwrap_or(&p.url).clone(),
            fingerprint: p.fingerprint.clone(),
            lastmod: p.lastmod.clone(),
            chars: p.chars,
            fetched_at: p.fetched_at,
        })
        .collect();
    super::model::dossier::remember_pages(&host, &updates);
    let page_ms = job.page_ms.clone();
    let stop = job.stop.unwrap_or(if job.wall.is_some() {
        RunStop::Walled
    } else if job.complete {
        RunStop::Covered
    } else {
        RunStop::Budget
    });
    let summary = RunSummary {
        job: job.id.clone(),
        planned: job.plan.pages.len(),
        fetched: job.pages.len(),
        requests: job.requests,
        attempts: job.attempts,
        throttled: job.throttled,
        complete: job.complete,
        stop,
        wall: job.wall.clone(),
        elapsed_ms: elapsed_ms(started),
        page_ms_p50: median_ms(page_ms.clone()),
        page_ms,
        plan_requests: job.model.as_ref().map(|m| m.requests).unwrap_or(0),
        tier2_renders: job.tier2_renders,
    };
    let attempted: HashSet<&str> = job.attempted.iter().map(String::as_str).collect();
    let queued = job
        .plan
        .pages
        .iter()
        .chain(job.plan.reserves.iter())
        .filter(|r| !attempted.contains(r.url.as_str()))
        .map(|r| r.url.clone())
        .collect();
    let model = job.model;
    let inventory = InventoryStatus {
        complete: model.as_ref().is_some_and(|m| m.complete),
        source: "run",
        limit: 0,
    };
    CrawlResult {
        inventory,
        seed: job.seed,
        pages: job.pages.into_iter().map(StoredPage::into_page).collect(),
        queued,
        depth_cut: Vec::new(),
        filtered_out: 0,
        skipped: job.skipped,
        stop: stop.as_stop(),
        elapsed: Duration::from_millis(summary.elapsed_ms),
        map: Vec::new(),
        crawl_delay: None,
        resume: Some(job.id),
        denied: Default::default(),
        seed_failure: None,
        model,
        plan: Some(job.plan),
        run: Some(summary),
        inventory_urls: Vec::new(),
        delta: None,
        seed_escalated_hosts: job.escalated_hosts,
        seed_tier2_renders: job.tier2_renders,
        prefetched_seed: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crawl::governor::{Lane, LaneKind};
    use crate::crawl::model::infer::{Family, SiteKind, sections_from_families};
    use crate::crawl::model::plan::{self, PlanRequest};
    use crate::detect::walls::Vendor;
    use crate::egress::request_route::RequestRoute;
    use futures_util::FutureExt;
    use std::sync::Mutex;

    fn fam(i: usize) -> Family {
        Family {
            section: format!("docs/s{i}"),
            template: "docs/:v".to_string(),
            size: 1,
            lastmod: None,
            sample: vec![format!("https://ex.com/docs/s{i}/page")],
        }
    }

    fn fixture_plan(n: usize) -> Plan {
        let families: Vec<Family> = (0..n).map(fam).collect();
        let sections = sections_from_families(&families);
        plan::build(PlanRequest {
            seed: "https://ex.com/",
            host: "ex.com",
            site_kind: SiteKind::Docs,
            focus: None,
            max_pages: n,
            families: &families,
            sections: &sections,
            urls: &[],
            explain: false,
        })
    }

    fn options() -> CrawlOptions {
        CrawlOptions {
            mode: super::super::CrawlMode::Run,
            respect_robots: false,
            deadline: Duration::from_secs(10),
            max_total_chars: 100_000,
            per_page_max: 2_000,
            ..CrawlOptions::default()
        }
    }

    fn governor() -> Arc<Governor> {
        Arc::new(Governor::new(vec![Lane {
            id: "direct".into(),
            kind: LaneKind::Direct,
        }]))
    }

    fn page(url: &str, status: u16, verdict: Verdict, body: &str) -> FetchedPage {
        FetchedPage {
            lane: "direct".into(),
            route: Some(RequestRoute::direct()),
            url: url.into(),
            status,
            headers: vec![("content-type".into(), "text/html".into())],
            body: body.as_bytes().to_vec(),
            verdict,
            latency: Duration::from_millis(5),
            cached: false,
            error_hint: None,
            denied: None,
        }
    }

    fn mock(
        hits: Arc<Mutex<Vec<String>>>,
        respond: impl Fn(&str) -> FetchedPage + Send + Sync + Clone + 'static,
    ) -> PageFetcher {
        Arc::new(
            move |url: String, _lane: String, _ref: Option<String>, _gate| {
                let hits = Arc::clone(&hits);
                let respond = respond.clone();
                async move {
                    hits.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(url.clone());
                    respond(&url)
                }
                .boxed()
            },
        )
    }

    fn temp_store(tag: &str) -> JobStore {
        let root = std::env::temp_dir().join(format!(
            "donsetch-run-{tag}-{}-{}",
            std::process::id(),
            unix_now()
        ));
        JobStore::at(root)
    }

    #[tokio::test]
    async fn same_intro_retains_distinct_pages_and_caps_do_not_replace_history() {
        let fetch = mock(Arc::new(Mutex::new(Vec::new())), |url| {
            let common =
                "This manual applies to all editions of the reference implementation. ".repeat(8);
            let suffix = if url.contains("/s0/") {
                "Article one."
            } else {
                "Article two."
            };
            let mut p = page(
                url,
                200,
                Verdict::ContentOk,
                &format!("# Manual\n\n{common}\n\n{suffix}"),
            );
            p.headers = vec![("content-type".into(), "text/markdown".into())];
            p
        });
        let store = temp_store("same-intro");
        for cap in [300, 2_000] {
            let mut plan = fixture_plan(3);
            plan.focus = Some("manual".into());
            plan.pages[0].focus = true;
            plan.coverage.focus_matches = 1;
            let job = store.create("https://ex.com/", plan, None).unwrap();
            let mut opts = options();
            opts.per_page_max = cap;
            opts.focus = Some("manual".into());
            let history = Arc::new(Mutex::new(Vec::new()));
            let saved = Arc::clone(&history);
            opts.on_page = Some(Arc::new(move |_, fp, md, _| {
                saved.lock().unwrap().push((fp.is_some(), !md.is_empty()));
            }));
            let result = execute(fetch.clone(), governor(), &opts, &store, job)
                .await
                .unwrap();
            assert_eq!(result.pages.len(), 3);
            assert!(!result.pages[0].duplicate);
            assert!(!result.pages[1].duplicate, "different endings");
            assert!(result.pages[2].duplicate, "identical article");
            assert_eq!(*history.lock().unwrap(), vec![(true, cap == 2_000); 3]);
            let d = crate::crawl::digest::build(&result);
            assert_eq!(d.pages.len(), 2);
            assert_eq!(d.pages[1].handle, "p2");
            assert!(d.pages[0].focus);
            assert!(
                !d.pages[1].focus,
                "a nonmatching row should not gain focus by request alone"
            );
            assert_eq!(d.focus_matches, 1);
        }
    }

    #[test]
    fn latest_handle_skips_swept_jobs_but_reports_read_errors() {
        let store = temp_store("latest-sweep");
        std::fs::create_dir(&store.root).unwrap();
        let expired = store.path("j0000000000000001");
        let live = "j0000000000000002";
        std::fs::File::create(&expired).unwrap();
        std::fs::File::create(store.path(live)).unwrap();
        let entries: Vec<_> = std::fs::read_dir(&store.root)
            .unwrap()
            .map(|entry| entry.map(|e| e.path()))
            .collect();
        std::fs::remove_file(expired).unwrap();
        assert_eq!(JobStore::latest_in(entries.into_iter()).unwrap(), live);
        let denied = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        let entries = [Ok(store.path(live)), Err(denied)];
        assert!(
            JobStore::latest_in(entries.into_iter())
                .unwrap_err()
                .contains("denied")
        );
        std::fs::remove_dir_all(&store.root).unwrap();
    }

    #[tokio::test]
    async fn redirected_pages_keep_their_own_plan_rows_after_resume() {
        let store = temp_store("redirect-rows");
        let mut plan = fixture_plan(3);
        plan.focus = Some("manual".into());
        plan.pages[0].focus = true;
        plan.pages[1].focus = true;
        plan.pages[0].template = "manual/:id".into();
        plan.coverage.focus_matches = 2;
        let destination = plan.pages[2].url.clone();
        let fetch = mock(Arc::new(Mutex::new(Vec::new())), move |url| {
            let mut p = page(
                &destination,
                200,
                Verdict::ContentOk,
                &format!(
                    "Manual for {url}. Read this article for the complete instructions on updating this module."
                ),
            );
            p.headers = vec![("content-type".into(), "text/plain".into())];
            p
        });
        // The first page is serial. The next two are fetched together.
        let mut opts = options();
        opts.concurrency = 2;
        opts.focus = plan.focus.clone();
        let job = store.create("https://ex.com/", plan.clone(), None).unwrap();
        let id = job.id.clone();
        let initial = execute(fetch.clone(), governor(), &opts, &store, job)
            .await
            .unwrap();
        let saved = store.load(&id).unwrap();
        assert!(
            serde_json::to_value(&saved.pages[2])
                .unwrap()
                .get("requested_url")
                .is_none()
        );
        let resumed = execute(fetch, governor(), &opts, &store, saved)
            .await
            .unwrap();
        for result in [&initial, &resumed] {
            let digest = crate::crawl::digest::build(result);
            assert_eq!(digest.pages.len(), 3);
            assert_eq!(digest.focus_matches, 2);
            for (card, row) in digest.pages.iter().zip(&plan.pages) {
                assert_eq!(card.url, plan.pages[2].url);
                assert_eq!(card.section, row.section);
                assert_eq!(card.template, row.template);
                assert_eq!(card.focus, row.focus);
            }
        }
        std::fs::remove_dir_all(&store.root).unwrap();
    }

    #[test]
    fn cleanup_preserves_the_latest_jobs_and_unrelated_files() {
        let store = temp_store("retention");
        std::fs::create_dir(&store.root).unwrap();
        let base = UNIX_EPOCH + Duration::from_secs(unix_now() - 2);
        for i in 0..=JOB_CAP {
            std::fs::File::create(store.path(&format!("j{i:016x}")))
                .unwrap()
                .set_modified(base + Duration::from_millis(i as u64 * 10))
                .unwrap();
        }
        let other = store.root.join("settings.json");
        std::fs::File::create(&other)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .unwrap();
        store.sweep();
        assert!(other.exists());
        assert!(!store.path("j0000000000000000").exists());
        assert_eq!(store.latest_id().unwrap(), format!("j{JOB_CAP:016x}"));
        assert_eq!(std::fs::read_dir(&store.root).unwrap().count(), JOB_CAP + 1);
        std::fs::remove_dir_all(&store.root).unwrap();
    }

    #[test]
    fn latest_handle_resolves_jobs_finished_within_one_second() {
        let store = temp_store("latest-handle");
        std::fs::create_dir(&store.root).unwrap();
        let a = "j0000000000000001";
        let b = "j0000000000000002";
        let base = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let stamp = |path: PathBuf, millis| {
            std::fs::File::create(path)
                .unwrap()
                .set_modified(base + Duration::from_millis(millis))
                .unwrap();
        };
        stamp(store.path(a), 100);
        stamp(store.path(b), 500);
        assert_eq!(store.latest_id().unwrap(), b);
        stamp(store.path(a), 800);
        stamp(store.root.join(format!("{b}.tmp")), 950);
        assert_eq!(store.latest_id().unwrap(), a);
        std::fs::remove_dir_all(&store.root).unwrap();
    }

    #[tokio::test]
    async fn resume_keeps_inflight_rows_at_a_checkpoint_and_an_exact_char_cap() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let fetch = mock(hits.clone(), |url| {
            let mut p = page(
                url,
                200,
                Verdict::ContentOk,
                &format!(
                    "Reference article for {url}. Read this page for the complete instructions on updating this module."
                ),
            );
            p.headers = vec![("content-type".into(), "text/plain".into())];
            p
        });
        let store = temp_store("checkpoint");
        let plan = fixture_plan(5);
        let expected: Vec<_> = plan.pages.iter().map(|r| r.url.clone()).collect();
        let job = store.create("https://ex.com/", plan.clone(), None).unwrap();
        let id = job.id.clone();
        let checkpoint = Arc::new(Mutex::new(None));
        let saved = Arc::clone(&checkpoint);
        let reader = JobStore::at(store.root.clone());
        let mut opts = options();
        opts.concurrency = 2;
        opts.progress = Some(Arc::new(move |done, _| {
            // The first request proves the host. Two further pages trigger
            // the first parallel checkpoint, with later rows still pending.
            if done == 3 {
                *saved.lock().unwrap() = Some(reader.load(&id).unwrap());
            }
        }));
        let full = execute(fetch.clone(), governor(), &opts, &store, job)
            .await
            .unwrap();
        let snapshot = checkpoint.lock().unwrap().take().unwrap();
        assert_eq!(snapshot.attempted, expected[..3]);
        opts.progress = None;
        hits.lock().unwrap().clear();
        let resumed = execute(fetch.clone(), governor(), &opts, &store, snapshot)
            .await
            .unwrap();
        assert_eq!(resumed.pages.len(), 5);
        assert_eq!(*hits.lock().unwrap(), expected[3..]);

        for n in [1, 3] {
            let job = store.create("https://ex.com/", plan.clone(), None).unwrap();
            let id = job.id.clone();
            opts.max_total_chars = full.pages[..n].iter().map(|p| p.chars).sum();
            let capped = execute(fetch.clone(), governor(), &opts, &store, job)
                .await
                .unwrap();
            assert_eq!(capped.pages.len(), n);
            assert!(capped.skipped.is_empty());
            let snapshot = store.load(&id).unwrap();
            assert_eq!(snapshot.attempted, expected[..n]);
            opts.max_total_chars = 100_000;
            let resumed = execute(fetch.clone(), governor(), &opts, &store, snapshot)
                .await
                .unwrap();
            assert_eq!(resumed.pages.len(), 5);
            assert_eq!(resumed.pages[n].url, expected[n]);
        }
        std::fs::remove_dir_all(&store.root).unwrap();
    }

    #[tokio::test]
    async fn spends_a_plan_and_resume_is_idempotent() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let fetch = mock(hits.clone(), |url| {
            page(
                url,
                200,
                Verdict::ContentOk,
                "<html><head><title>Page</title></head><body><main><h1>Page</h1><p>Useful content for the run test.</p></main></body></html>",
            )
        });
        let store = temp_store("idempotent");
        let job = store
            .create("https://ex.com/", fixture_plan(2), None)
            .unwrap();
        let result = execute(fetch.clone(), governor(), &options(), &store, job)
            .await
            .unwrap();
        assert_eq!(result.pages.len(), 2);
        assert_eq!(result.run.as_ref().unwrap().requests, 2);
        assert_eq!(result.stop, StopReason::MaxPages);
        let id = result.resume.clone().unwrap();
        let first_urls: Vec<String> = result.pages.iter().map(|p| p.url.clone()).collect();
        let first_requests = result.run.as_ref().unwrap().requests;

        let job = store.load(&id).unwrap();
        let resumed = execute(fetch, governor(), &options(), &store, job)
            .await
            .unwrap();
        assert_eq!(resumed.pages.len(), 2);
        assert_eq!(
            resumed
                .pages
                .iter()
                .map(|p| p.url.clone())
                .collect::<Vec<_>>(),
            first_urls
        );
        assert_eq!(resumed.run.as_ref().unwrap().requests, first_requests);
        assert!(resumed.run.as_ref().unwrap().complete);
        assert_eq!(
            hits.lock().unwrap().len(),
            2,
            "resume must not re-fetch a stored page"
        );
    }

    #[tokio::test]
    async fn a_classified_wall_stops_the_host_in_one_request_and_resume_declares_it() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let fetch = mock(hits.clone(), |url| {
            page(
                url,
                200,
                Verdict::Challenge(Vendor::Cloudflare),
                "<html><title>Just a moment</title></html>",
            )
        });
        let store = temp_store("wall");
        let job = store
            .create("https://ex.com/", fixture_plan(3), None)
            .unwrap();
        let result = execute(fetch, governor(), &options(), &store, job)
            .await
            .unwrap();
        assert_eq!(result.stop, StopReason::Walled);
        assert_eq!(result.run.as_ref().unwrap().requests, 1);
        assert_eq!(hits.lock().unwrap().len(), 1);
        let wall = result.run.as_ref().unwrap().wall.as_ref().unwrap();
        assert_eq!(wall.class, "challenge");
        assert_eq!(wall.vendor.as_deref(), Some("cloudflare"));

        let id = result.resume.clone().unwrap();
        let job = store.load(&id).unwrap();
        let resumed = execute(
            mock(hits.clone(), |url| {
                page(url, 200, Verdict::ContentOk, "unused")
            }),
            governor(),
            &options(),
            &store,
            job,
        )
        .await
        .unwrap();
        assert_eq!(resumed.stop, StopReason::Walled);
        assert_eq!(resumed.run.as_ref().unwrap().requests, 1);
        assert_eq!(hits.lock().unwrap().len(), 1, "a wall is not retried");
    }

    #[tokio::test]
    async fn a_failed_page_is_replaced_from_the_reserves() {
        let first = "https://ex.com/docs/s0/page";
        let hits = Arc::new(Mutex::new(Vec::new()));
        let fetch = mock(hits.clone(), move |url| {
            if url == first {
                page(url, 404, Verdict::SoftNotFound, "<html>not found</html>")
            } else {
                page(
                    url,
                    200,
                    Verdict::ContentOk,
                    "<html><head><title>Reserve</title></head><body><main><h1>Reserve</h1><p>The reserve page carries the content after the primary failed.</p></main></body></html>",
                )
            }
        });
        let store = temp_store("reserve");
        // One section with three samples: one page plus reserves.
        let families = vec![Family {
            section: "docs/s0".into(),
            template: "docs/:v".into(),
            size: 3,
            lastmod: None,
            sample: vec![
                first.into(),
                "https://ex.com/docs/s0/reserve-a".into(),
                "https://ex.com/docs/s0/reserve-b".into(),
            ],
        }];
        let sections = sections_from_families(&families);
        let plan = plan::build(PlanRequest {
            seed: "https://ex.com/",
            host: "ex.com",
            site_kind: SiteKind::Docs,
            focus: None,
            max_pages: 1,
            families: &families,
            sections: &sections,
            urls: &[],
            explain: false,
        });
        assert!(!plan.reserves.is_empty(), "fixture needs a reserve");
        let job = store.create("https://ex.com/", plan, None).unwrap();
        let result = execute(fetch, governor(), &options(), &store, job)
            .await
            .unwrap();
        assert_eq!(result.pages.len(), 1);
        assert_eq!(result.pages[0].url, "https://ex.com/docs/s0/reserve-a");
        assert!(result.skipped.iter().any(|(u, _)| u == first));
        assert_eq!(hits.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn skipped_low_quality_pages_do_not_spend_the_char_budget() {
        let low_url = "https://ex.com/docs/s0/page";
        let good_url = "https://ex.com/docs/s1/page";
        let hits = Arc::new(Mutex::new(Vec::new()));
        let nav_noise: String = (0..60)
            .map(|i| format!("<a href=\"/nav/{i}\">Link {i}</a> "))
            .collect();
        let low_html = format!(
            "<html><head><title>Nav</title></head><body><nav>{nav_noise}</nav></body></html>"
        );
        let good_html = "<html><head><title>Architecture Guide</title></head><body><main><article><h1>Architecture Guide</h1><p>This guide explains the request pipeline, connection pooling, retry semantics, and structured extraction guarantees in complete detail for operators.</p><p>Each stage enforces deterministic memory, wall-clock, and byte ceilings so long-running crawls stay predictable across thousands of pages.</p></article></main></body></html>";
        let fetch = mock(hits, move |url| {
            if url == low_url {
                page(url, 200, Verdict::ContentOk, &low_html)
            } else {
                page(url, 200, Verdict::ContentOk, good_html)
            }
        });
        let store = temp_store("low-quality-budget");
        let job = store
            .create("https://ex.com/", fixture_plan(2), None)
            .unwrap();
        let mut opts = options();
        opts.min_quality = 0.35;
        opts.max_total_chars = 350;
        let result = execute(fetch, governor(), &opts, &store, job)
            .await
            .unwrap();
        assert!(
            result
                .skipped
                .iter()
                .any(|(u, why)| u == low_url && why.starts_with("low quality")),
            "expected low-quality skip on first page, got {:?}",
            result.skipped
        );
        assert_eq!(
            result.pages.len(),
            1,
            "second high-quality page must still fit in max_total_chars; skipped={:?}",
            result.skipped
        );
        assert_eq!(result.pages[0].url, good_url);
    }

    #[test]
    fn seed_host_parses_authority_without_port_or_query() {
        assert_eq!(seed_host("https://Example.COM:8443?foo=1"), "example.com");
        assert_eq!(
            seed_host("https://docs.example.org/guide"),
            "docs.example.org"
        );
        assert_eq!(seed_host("ex.com:8080/path"), "ex.com");
        assert_eq!(seed_host(""), "");
    }

    #[test]
    fn wall_of_ignores_zero_status_transport_failures_and_catches_real_http_blocks() {
        let transport_err = FetchedPage {
            lane: "direct".into(),
            route: None,
            url: "https://example.com/a".into(),
            status: 0,
            body: Vec::new(),
            headers: Vec::new(),
            verdict: Verdict::Blocked,
            latency: Duration::from_millis(100),
            cached: false,
            error_hint: Some("timeout".into()),
            denied: None,
        };
        assert!(
            wall_of(&transport_err).is_none(),
            "status=0 transport errors must not abort the crawl as permanently Walled"
        );
        let http_block = FetchedPage {
            status: 403,
            ..transport_err
        };
        assert_eq!(wall_of(&http_block).map(|w| w.status), Some(403));
    }

    #[tokio::test]
    async fn tier2_escalates_once_per_host_and_lets_harvest_carry_remaining_pages() {
        let unlocked = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let escalations = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits = Arc::new(Mutex::new(Vec::new()));
        let unlocked_fetch = Arc::clone(&unlocked);
        let fetch = mock(hits.clone(), move |url| {
            if unlocked_fetch.load(std::sync::atomic::Ordering::SeqCst) {
                page(
                    url,
                    200,
                    Verdict::ContentOk,
                    &format!(
                        "<html><head><title>Page {url}</title></head><body><main><h1>Page {url}</h1><p>Harvested state let tier 1 read {url} cleanly at plain HTTP speed.</p></main></body></html>"
                    ),
                )
            } else {
                page(
                    url,
                    403,
                    Verdict::Challenge(Vendor::DataDome),
                    "<html><title>Access Denied</title></html>",
                )
            }
        });
        let unlocked_esc = Arc::clone(&unlocked);
        let esc_count = Arc::clone(&escalations);
        let escalator: PageEscalator = Arc::new(move |url, _lane, _t1, _rem| {
            let unlocked_esc = Arc::clone(&unlocked_esc);
            let esc_count = Arc::clone(&esc_count);
            async move {
                esc_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                unlocked_esc.store(true, std::sync::atomic::Ordering::SeqCst);
                CrawlEscalation::Content(Box::new(FetchedPage {
                    lane: "browser:lane0".into(),
                    route: Some(RequestRoute::direct()),
                    url: url.clone(),
                    status: 200,
                    headers: vec![("content-type".into(), "text/html".into())],
                    body: format!("<html><head><title>Rendered {url}</title></head><body><main><h1>Rendered</h1><p>Rendered first page and harvested cookies for subsequent pages.</p></main></body></html>").into_bytes(),
                    verdict: Verdict::ContentOk,
                    latency: Duration::from_millis(50),
                    cached: false,
                    error_hint: None,
                    denied: None,
                }))
            }
            .boxed()
        });
        let store = temp_store("tier2-harvest");
        let job = store
            .create("https://ex.com/", fixture_plan(3), None)
            .unwrap();
        let result =
            execute_with_escalator(fetch, governor(), Some(escalator), &options(), &store, job)
                .await
                .unwrap();
        assert_eq!(result.pages.len(), 3, "all 3 pages read");
        assert_eq!(
            escalations.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "only 1 render"
        );
        assert_eq!(result.run.as_ref().unwrap().tier2_renders, 1);
    }

    #[tokio::test]
    async fn tier2_never_renders_page_by_page_when_wall_persists_after_first_escalation() {
        let escalations = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits = Arc::new(Mutex::new(Vec::new()));
        // Tier 1 stays walled on every page even after the 1 allowed escalation.
        let fetch = mock(hits.clone(), |url| {
            page(
                url,
                403,
                Verdict::Challenge(Vendor::DataDome),
                "<html><title>Blocked</title></html>",
            )
        });
        let esc_count = Arc::clone(&escalations);
        let escalator: PageEscalator = Arc::new(move |url, _lane, _t1, _rem| {
            let esc_count = Arc::clone(&esc_count);
            async move {
                esc_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                CrawlEscalation::Content(Box::new(FetchedPage {
                    lane: "browser:lane0".into(),
                    route: Some(RequestRoute::direct()),
                    url: url.clone(),
                    status: 200,
                    headers: vec![("content-type".into(), "text/html".into())],
                    body: b"<html><head><title>First</title></head><body><main><h1>First</h1><p>First page rendered cleanly, but harvest did not unlock subsequent pages.</p></main></body></html>".to_vec(),
                    verdict: Verdict::ContentOk,
                    latency: Duration::from_millis(50),
                    cached: false,
                    error_hint: None,
                    denied: None,
                }))
            }
            .boxed()
        });
        let store = temp_store("tier2-cap");
        let job = store
            .create("https://ex.com/", fixture_plan(3), None)
            .unwrap();
        let result =
            execute_with_escalator(fetch, governor(), Some(escalator), &options(), &store, job)
                .await
                .unwrap();
        assert_eq!(
            result.stop,
            StopReason::Walled,
            "second wall must halt the host"
        );
        assert_eq!(result.pages.len(), 1, "first rendered page is preserved");
        assert_eq!(
            escalations.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "never a render per page"
        );
        let wall = result.run.as_ref().unwrap().wall.as_ref().unwrap();
        assert!(wall.ask.contains("escalated once"), "{}", wall.ask);
    }

    #[tokio::test]
    async fn tier2_declares_wall_honestly_when_browser_also_blocked() {
        let escalations = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits = Arc::new(Mutex::new(Vec::new()));
        let fetch = mock(hits.clone(), |url| {
            page(
                url,
                403,
                Verdict::Challenge(Vendor::Akamai),
                "<html><title>Access Denied</title></html>",
            )
        });
        let esc_count = Arc::clone(&escalations);
        let escalator: PageEscalator = Arc::new(move |_url, _lane, _t1, _rem| {
            let esc_count = Arc::clone(&esc_count);
            async move {
                esc_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                CrawlEscalation::Walled {
                    vendor: Some("akamai".into()),
                }
            }
            .boxed()
        });
        let store = temp_store("tier2-both-walled");
        let job = store
            .create("https://ex.com/", fixture_plan(3), None)
            .unwrap();
        let result =
            execute_with_escalator(fetch, governor(), Some(escalator), &options(), &store, job)
                .await
                .unwrap();
        assert_eq!(result.stop, StopReason::Walled);
        assert_eq!(result.pages.len(), 0);
        assert_eq!(escalations.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(result.run.as_ref().unwrap().tier2_renders, 1);
        let wall = result.run.as_ref().unwrap().wall.as_ref().unwrap();
        assert!(wall.ask.contains("owned browser"), "{}", wall.ask);
    }

    #[tokio::test]
    async fn tier2_never_escalates_auth_or_paywall() {
        let escalations = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits = Arc::new(Mutex::new(Vec::new()));
        let fetch = mock(hits.clone(), |url| {
            page(
                url,
                401,
                Verdict::AuthWall,
                "<html><title>Sign in</title></html>",
            )
        });
        let esc_count = Arc::clone(&escalations);
        let escalator: PageEscalator = Arc::new(move |_url, _lane, _t1, _rem| {
            let esc_count = Arc::clone(&esc_count);
            async move {
                esc_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                CrawlEscalation::Skipped
            }
            .boxed()
        });
        let store = temp_store("tier2-no-auth");
        let job = store
            .create("https://ex.com/", fixture_plan(2), None)
            .unwrap();
        let result =
            execute_with_escalator(fetch, governor(), Some(escalator), &options(), &store, job)
                .await
                .unwrap();
        assert_eq!(result.stop, StopReason::Walled);
        assert_eq!(escalations.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn walled_seed_with_empty_plan_reports_walled_not_empty() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let fetch = mock(hits, |url| page(url, 403, Verdict::Blocked, ""));
        let store = temp_store("walled-seed-empty");
        let mut job = store
            .create("https://hd.example/", fixture_plan(0), None)
            .unwrap();
        job.tier2_renders = 1;
        let sf = super::super::SeedFailure {
            requested: "https://hd.example/".into(),
            landing: None,
            status: 403,
            verdict: Some("Challenge(Generic)".into()),
            error: Some("tier 2 render also blocked (akamai)".into()),
            robots: None,
            denial: None,
            has_sitemap_phase: true,
        };
        job.wall = wall_from_seed_failure("https://hd.example/", &sf, true);
        let result = execute_with_escalator(fetch, governor(), None, &options(), &store, job)
            .await
            .unwrap();
        assert_eq!(result.stop, StopReason::Walled);
        let run = result.run.as_ref().unwrap();
        assert_eq!(run.stop, RunStop::Walled);
        assert_eq!(run.tier2_renders, 1);
        let wall = run.wall.as_ref().unwrap();
        assert_eq!(wall.vendor.as_deref(), Some("akamai"));
        assert!(wall.ask.contains("owned browser"), "{}", wall.ask);
    }

    #[tokio::test]
    async fn adaptive_waves_run_concurrently_on_proven_hosts_and_serialize_on_crawl_delay() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let in_flight = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let hits = Arc::new(Mutex::new(Vec::new()));
        let make_fetch = |in_flight: Arc<AtomicUsize>,
                          peak: Arc<AtomicUsize>,
                          hits: Arc<Mutex<Vec<String>>>|
         -> PageFetcher {
            Arc::new(
                move |url: String, _lane: String, _ref: Option<String>, _gate| {
                    let in_flight = Arc::clone(&in_flight);
                    let peak = Arc::clone(&peak);
                    let hits = Arc::clone(&hits);
                    async move {
                    let cur = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(cur, Ordering::SeqCst);
                    hits.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(url.clone());
                    tokio::time::sleep(Duration::from_millis(80)).await;
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                    page(
                        &url,
                        200,
                        Verdict::ContentOk,
                        &format!(
                            "<html><head><title>Title {url}</title></head><body><main><h1>Title {url}</h1><p>Distinct body text for {url} with enough words to pass extraction quality cleanly.</p></main></body></html>"
                        ),
                    )
                }
                .boxed()
                },
            )
        };

        // Regression: healthy proven host fans out concurrently and preserves
        // exact planned order, while reusing a prefetched seed at 0 extra cost.
        let store = temp_store("wave-parallel");
        let plan = fixture_plan(5);
        let expected_urls: Vec<String> = plan.pages.iter().map(|r| r.url.clone()).collect();
        let prefetched = page(
            &expected_urls[0],
            200,
            Verdict::ContentOk,
            "<html><head><title>Prefetched Seed</title></head><body><main><h1>Prefetched Seed</h1><p>Already fetched during preflight so executor should not hit the network again.</p></main></body></html>",
        );
        let job = store.create("https://ex.com/", plan, None).unwrap();
        let result = execute_with_seed(
            make_fetch(Arc::clone(&in_flight), Arc::clone(&peak), Arc::clone(&hits)),
            governor(),
            None,
            Some(prefetched),
            &options(),
            &store,
            job,
        )
        .await
        .unwrap();
        assert_eq!(result.pages.len(), 5);
        assert_eq!(
            result
                .pages
                .iter()
                .map(|p| p.url.clone())
                .collect::<Vec<_>>(),
            expected_urls,
            "wave commit must preserve deterministic planned handle order"
        );
        assert_eq!(
            hits.lock().unwrap().len(),
            4,
            "prefetched seed must not be fetched a second time"
        );
        assert!(
            peak.load(Ordering::SeqCst) >= 2,
            "healthy proven host must run wave concurrently, peak={}",
            peak.load(Ordering::SeqCst)
        );

        // Negative: a host declaring robots Crawl-delay must stay strictly serial.
        let in_flight_s = Arc::new(AtomicUsize::new(0));
        let peak_s = Arc::new(AtomicUsize::new(0));
        let hits_s = Arc::new(Mutex::new(Vec::new()));
        let gov_serial = governor();
        gov_serial.set_host_crawl_delay("ex.com", Some(0.05));
        let store_s = temp_store("wave-serial-delay");
        let job_s = store_s
            .create("https://ex.com/", fixture_plan(3), None)
            .unwrap();
        let res_s = execute_with_seed(
            make_fetch(Arc::clone(&in_flight_s), Arc::clone(&peak_s), hits_s),
            gov_serial,
            None,
            None,
            &options(),
            &store_s,
            job_s,
        )
        .await
        .unwrap();
        assert_eq!(res_s.pages.len(), 3);
        assert_eq!(
            peak_s.load(Ordering::SeqCst),
            1,
            "host with Crawl-delay must stay single-flight"
        );
    }
}
