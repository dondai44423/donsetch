//! Reddit shreddit thread comment continuation (#489).
//!
//! Server-rendered `www.reddit.com/r/<sub>/comments/<id>/` thread pages ship
//! only the first ~25 top-level comments and leave the rest behind the page's
//! own continuations:
//! - `<faceplate-partial method="post" src="/svc/shreddit/more-comments/...">`
//!   for the next top-level comment pages (`top-level=1`) and collapsed
//!   reply branches (`startingDepth=K`);
//! - `"continue this thread"` / `"more replies"` links
//!   (`/r/<sub>/comments/<id>/comment/<cid>/`) for deep branches.
//!
//! This module follows those continuations one at a time on the same session
//! and identity that loaded the thread, splices each answer directly into the
//! document where its continuation element stood, respects Reddit's rate-limit
//! window with a reserve for subsequent reads, treats 429 as a cooldown (never
//! a retry), skips expansion when no session cookie is present, and refuses to
//! splice login-step or challenge responses.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::fetch::client::{FetchOutcome, Fetcher};
use crate::profile::RequestClass;

/// Soft expansion budget: stop starting new continuations once reached.
const SOFT_BUDGET: Duration = Duration::from_secs(12);
/// Hard wall-clock ceiling for the whole expansion pass.
const HARD_BUDGET: Duration = Duration::from_secs(30);
/// Headroom reserved under the caller's deadline for extraction & formatting.
const CALLER_HEADROOM: Duration = Duration::from_secs(2);
/// Maximum continuation requests per thread read.
const MAX_REQUESTS: usize = 80;
/// Maximum independent continuation requests dispatched concurrently per wave
/// over the shared HTTP/2 connection (kept polite to avoid edge stream resets).
const WAVE_CONCURRENCY: usize = 3;
/// Requests kept in reserve in Reddit's rate-limit window so a second read
/// in the same window still gets its initial page.
const RATE_LIMIT_RESERVE: f64 = 10.0;
/// Gentle spacing between concurrent waves on live Reddit hosts.
const LIVE_WAVE_PACE: Duration = Duration::from_millis(35);
/// In-memory expanded-thread cache (serves `offset > 0` pagination and repeat
/// reads inside the TTL in milliseconds with zero extra Reddit requests).
const EXPANDED_CACHE_CAP: usize = 12;
const EXPANDED_CACHE_TTL: Duration = Duration::from_secs(300);
const EXPANDED_CACHE_MAX_BYTES: usize = 6 * 1024 * 1024;
/// HTML comment prefix carrying the expansion summary into `reddit_html`.
pub(crate) const REPORT_MARKER_PREFIX: &str = "<!-- donsetch-reddit-expansion:";
const REPORT_MARKER_SUFFIX: &str = " -->";

const SESSION_COOKIES: &[&str] = &[
    "token_v2",
    "loid",
    "session_tracker",
    "reddit_session",
    "csrf_token",
];

/// Summary of how far thread expansion got, handed to `reddit_html` so the
/// rendered label and `PartialContent` report exact counts and stop reason.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ExpansionReport {
    pub requests: usize,
    pub spliced: usize,
    pub remaining_partials: usize,
    pub remaining_deep: usize,
    pub stop_reason: Option<String>,
}

impl ExpansionReport {
    pub(crate) fn format_unfollowed(&self) -> Option<String> {
        match (self.remaining_partials, self.remaining_deep) {
            (0, 0) => None,
            (p, 0) => Some(format!(
                "{p} comment {} not followed",
                if p == 1 { "branch" } else { "branches" }
            )),
            (0, d) => Some(format!(
                "{d} deep {} not followed",
                if d == 1 { "branch" } else { "branches" }
            )),
            (p, d) => Some(format!(
                "{p} comment {} and {d} deep {} not followed",
                if p == 1 { "branch" } else { "branches" },
                if d == 1 { "branch" } else { "branches" }
            )),
        }
    }
}

/// Process-wide per-host Reddit rate-limit ledger.
///
/// Tracks `x-ratelimit-remaining` and `x-ratelimit-reset`. Because
/// `/svc/shreddit/more-comments` POSTs often omit rate headers, every admitted
/// request decrements `remaining` by 1 when headers are absent. A 429 response
/// immediately sets a cooldown without retrying.
#[derive(Debug, Default)]
pub(crate) struct RedditRateLedger {
    remaining: Option<f64>,
    reset_at: Option<Instant>,
    cooldown_until: Option<Instant>,
}

impl RedditRateLedger {
    pub(crate) fn can_spend(&mut self, now: Instant) -> Result<(), &'static str> {
        if let Some(until) = self.cooldown_until {
            if now < until {
                return Err("rate limited (429)");
            }
            self.cooldown_until = None;
            self.remaining = None;
        }
        if let Some(reset) = self.reset_at
            && now >= reset
        {
            self.remaining = None;
            self.reset_at = None;
        }
        if self.remaining.is_some_and(|r| r <= RATE_LIMIT_RESERVE) {
            return Err("rate limit reserve");
        }
        Ok(())
    }

    /// Maximum concurrent requests that can safely be admitted in one wave
    /// without dipping into `RATE_LIMIT_RESERVE`.
    pub(crate) fn allowed_batch(
        &mut self,
        max_n: usize,
        now: Instant,
    ) -> Result<usize, &'static str> {
        self.can_spend(now)?;
        let cap = match self.remaining {
            Some(rem) => ((rem - RATE_LIMIT_RESERVE).floor() as usize).max(1),
            None => max_n,
        };
        Ok(cap.min(max_n).max(1))
    }

    /// Record headers from an initial page or continuation response.
    /// `count_admitted` is `true` for continuation requests so a missing
    /// `x-ratelimit-remaining` header still decrements the tracked allowance.
    pub(crate) fn record_response(
        &mut self,
        status: u16,
        headers: &[(String, String)],
        count_admitted: bool,
        now: Instant,
    ) {
        let mut saw_remaining = false;
        let mut reset_secs: Option<f64> = None;
        let mut retry_after: Option<u64> = None;

        for (k, v) in headers {
            if k.eq_ignore_ascii_case("x-ratelimit-remaining") {
                if let Ok(rem) = v.trim().parse::<f64>() {
                    self.remaining = Some(rem);
                    saw_remaining = true;
                }
            } else if k.eq_ignore_ascii_case("x-ratelimit-reset") {
                if let Ok(sec) = v.trim().parse::<f64>()
                    && sec >= 0.0
                {
                    reset_secs = Some(sec);
                }
            } else if k.eq_ignore_ascii_case("retry-after")
                && let Ok(sec) = v.trim().parse::<u64>()
            {
                retry_after = Some(sec);
            }
        }

        if let Some(sec) = reset_secs {
            let clamped = sec.clamp(1.0, 900.0);
            self.reset_at = Some(now + Duration::from_secs_f64(clamped));
        }

        if status == 429 {
            let wait = retry_after
                .or_else(|| reset_secs.map(|s| s.ceil() as u64))
                .unwrap_or(60)
                .clamp(5, 120);
            self.cooldown_until = Some(now + Duration::from_secs(wait));
            self.remaining = Some(0.0);
            return;
        }

        if count_admitted
            && !saw_remaining
            && let Some(rem) = self.remaining.as_mut()
        {
            *rem = (*rem - 1.0).max(0.0);
        }
    }
}

fn rate_ledger() -> &'static Mutex<RedditRateLedger> {
    static LEDGER: OnceLock<Mutex<RedditRateLedger>> = OnceLock::new();
    LEDGER.get_or_init(|| Mutex::new(RedditRateLedger::default()))
}

struct CachedExpansion {
    zstd_html: Vec<u8>,
    report: ExpansionReport,
    stored_at: Instant,
}

#[derive(Default)]
struct ExpandedCache {
    entries: HashMap<String, CachedExpansion>,
    total_bytes: usize,
}

impl ExpandedCache {
    fn get(&mut self, key: &str) -> Option<(Vec<u8>, ExpansionReport)> {
        let now = Instant::now();
        let entry = self.entries.get(key)?;
        if now.saturating_duration_since(entry.stored_at) > EXPANDED_CACHE_TTL {
            if let Some(old) = self.entries.remove(key) {
                self.total_bytes = self.total_bytes.saturating_sub(old.zstd_html.len());
            }
            return None;
        }
        let html = zstd::stream::decode_all(&entry.zstd_html[..]).ok()?;
        Some((html, entry.report.clone()))
    }

    fn put(&mut self, key: String, html: &[u8], report: ExpansionReport) {
        let Ok(compressed) = zstd::stream::encode_all(html, 1) else {
            return;
        };
        if compressed.len() > EXPANDED_CACHE_MAX_BYTES / 2 {
            return;
        }
        if let Some(old) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(old.zstd_html.len());
        }
        let now = Instant::now();
        self.entries.retain(|_, v| {
            let keep = now.saturating_duration_since(v.stored_at) <= EXPANDED_CACHE_TTL;
            if !keep {
                self.total_bytes = self.total_bytes.saturating_sub(v.zstd_html.len());
            }
            keep
        });
        while self.entries.len() >= EXPANDED_CACHE_CAP
            || self.total_bytes + compressed.len() > EXPANDED_CACHE_MAX_BYTES
        {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, v)| v.stored_at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(old) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(old.zstd_html.len());
            }
        }
        self.total_bytes += compressed.len();
        self.entries.insert(
            key,
            CachedExpansion {
                zstd_html: compressed,
                report,
                stored_at: now,
            },
        );
    }
}

fn expanded_cache() -> &'static Mutex<ExpandedCache> {
    static CACHE: OnceLock<Mutex<ExpandedCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(ExpandedCache::default()))
}

/// Whether `url` is a Reddit thread page (`/r/<sub>/comments/<id>/...`)
/// eligible for shreddit comment continuation.
pub(crate) fn is_reddit_thread_url(url: &str) -> bool {
    parse_thread_coords(url).is_some()
}

/// Extract `(origin, subreddit, post_id)` from a Reddit thread URL.
/// Single-comment permalinks (`/comment/<cid>/`) are excluded from top-level
/// expansion so explicit comment-permalink reads stay focused on that branch.
fn parse_thread_coords(url: &str) -> Option<(String, String, String)> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    if !crate::adapters::is_reddit_host(host) {
        return None;
    }
    let segs: Vec<&str> = parsed.path().split('/').filter(|s| !s.is_empty()).collect();
    if segs.len() < 4 || segs[0] != "r" || segs[2] != "comments" {
        return None;
    }
    if segs.contains(&"comment") {
        return None;
    }
    let origin = format!("{}://{}", parsed.scheme(), host);
    let origin = match parsed.port() {
        Some(p) => format!("{origin}:{p}"),
        None => origin,
    };
    Some((origin, segs[1].to_string(), segs[3].to_string()))
}

/// Parse the v5 identity from `FetchOutcome.alpn` (`"v5:<transport>:<identity>"`).
fn identity_from_alpn(alpn: &str) -> Option<&'static str> {
    let id = alpn.rsplit(':').next()?;
    donsetch_fetch::identity::names()
        .into_iter()
        .find(|&known| known == id)
}

/// Whether the response headers or shared cookie jar hold a Reddit session
/// cookie. Cookieless clients receive a login-step redirect on `more-comments`.
pub(crate) fn has_session_cookie(
    cookie_names: &[String],
    response_headers: &[(String, String)],
) -> bool {
    if cookie_names
        .iter()
        .any(|n| SESSION_COOKIES.iter().any(|s| n.eq_ignore_ascii_case(s)))
    {
        return true;
    }
    response_headers.iter().any(|(k, v)| {
        if !k.eq_ignore_ascii_case("set-cookie") {
            return false;
        }
        let name = v.split('=').next().unwrap_or("").trim();
        SESSION_COOKIES.iter().any(|s| name.eq_ignore_ascii_case(s))
    })
}

fn thread_cache_key(url: &str, route_id: &str, origin: &str, sub: &str, post_id: &str) -> String {
    let sort = url::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.query_pairs()
                .find(|(k, _)| k.eq_ignore_ascii_case("sort"))
                .map(|(_, v)| v.to_ascii_lowercase())
        })
        .unwrap_or_default();
    format!("{route_id}|{origin}|/r/{sub}/comments/{post_id}/|{sort}")
}

/// Serve a recently expanded shreddit thread straight from the bounded in-memory
/// zstd cache (eliminating redundant origin fetches and 40-request re-expansions
/// during `offset > 0` pagination and repeat reads inside the 5-minute TTL).
pub(crate) fn cached_outcome(
    url: &str,
    route: &crate::egress::request_route::RequestRoute,
) -> Option<(FetchOutcome, ExpansionReport)> {
    let (origin, sub, post_id) = parse_thread_coords(url)?;
    let cache_key = thread_cache_key(url, &route.id(), &origin, &sub, &post_id);
    let (html, report) = expanded_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&cache_key)?;
    let outcome = FetchOutcome {
        route: route.clone(),
        url: url.to_string(),
        status: 200,
        alpn: "v5:cache:reddit-expanded".to_string(),
        headers: vec![(
            "content-type".to_string(),
            "text/html; charset=utf-8".to_string(),
        )],
        body: html,
        redirects: 0,
        cache: crate::fetch::client::CacheState::Fresh,
        used_pool: false,
        verdict: crate::detect::walls::Verdict::ContentOk,
        elapsed: Duration::ZERO,
        verified: true,
        class: donsetch_fetch::Class::Content,
        gate: false,
    };
    Some((outcome, report))
}

/// Expand a fetched shreddit thread HTML document in place by following its
/// `more-comments` partials and `"continue this thread"` links.
pub(crate) async fn expand_thread(
    fetcher: &Fetcher,
    outcome: &mut FetchOutcome,
    proxy: Option<&crate::egress::proxy::Proxy>,
    allow_cache: bool,
) -> Option<ExpansionReport> {
    let (origin, sub, post_id) = parse_thread_coords(&outcome.url)?;
    let host = url::Url::parse(&outcome.url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .unwrap_or_else(|| "www.reddit.com".to_string());
    let cache_key = thread_cache_key(&outcome.url, &outcome.route.id(), &origin, &sub, &post_id);
    if allow_cache
        && outcome.status == 200
        && let Some((cached_html, cached_report)) = expanded_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&cache_key)
    {
        outcome.body = cached_html;
        return Some(cached_report);
    }
    let report =
        expand_thread_with_coords(fetcher, outcome, proxy, origin, sub, post_id, host).await?;
    let cacheable = report.spliced > 0
        && matches!(
            report.stop_reason.as_deref(),
            None | Some("time budget") | Some("request budget")
        );
    if allow_cache && cacheable {
        expanded_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .put(cache_key, &outcome.body, report.clone());
    }
    Some(report)
}

struct PlannedContinuation {
    span: Range<usize>,
    url: String,
    cursor: Option<String>,
    branch_cid: Option<String>,
    is_continue: bool,
}

async fn expand_thread_with_coords(
    fetcher: &Fetcher,
    outcome: &mut FetchOutcome,
    proxy: Option<&crate::egress::proxy::Proxy>,
    origin: String,
    sub: String,
    post_id: String,
    host: String,
) -> Option<ExpansionReport> {
    let html_initial = String::from_utf8_lossy(&outcome.body);
    if !html_initial.contains("<shreddit-post") {
        return None;
    }

    // Record the initial page's rate-limit headers even if no continuations exist.
    {
        let mut ledger = rate_ledger()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ledger.record_response(outcome.status, &outcome.headers, false, Instant::now());
    }

    let mut covered_cids = collect_branch_partial_cids(&html_initial, &origin);
    let initial_partials = count_unseen_partials(&html_initial, &origin, &HashSet::new());
    let initial_deep = count_unseen_continue_links(
        &html_initial,
        &origin,
        &sub,
        &post_id,
        &HashSet::new(),
        &covered_cids,
    );
    if initial_partials == 0 && initial_deep == 0 {
        return None;
    }

    let jar_cookies = fetcher.cookie_names(&host);
    if !has_session_cookie(&jar_cookies, &outcome.headers) {
        let report = ExpansionReport {
            requests: 0,
            spliced: 0,
            remaining_partials: initial_partials,
            remaining_deep: initial_deep,
            stop_reason: Some("no session cookie".to_string()),
        };
        let mut html = html_initial.into_owned();
        embed_report(&mut html, &report);
        outcome.body = html.into_bytes();
        return Some(report);
    }

    let mut html = html_initial.into_owned();
    let identity = identity_from_alpn(&outcome.alpn);
    let referer = outcome.url.clone();
    let started = Instant::now();
    let (soft_deadline, hard_deadline) = compute_deadlines(started);
    let is_loopback = host == "127.0.0.1" || host == "localhost" || host == "::1";
    let wave_cap = if is_loopback { 1 } else { WAVE_CONCURRENCY };

    let mut seen_urls: HashSet<String> = HashSet::new();
    let mut existing_ids: HashSet<String> = collect_comment_ids(&html);
    let mut requests = 0usize;
    let mut spliced = 0usize;
    let mut stop_reason: Option<String> = None;
    let mut wave_idx = 0usize;
    let mut consecutive_errors = 0usize;

    loop {
        let now = Instant::now();
        if requests >= MAX_REQUESTS {
            stop_reason = Some("request budget".to_string());
            break;
        }
        if now >= soft_deadline || now >= hard_deadline {
            stop_reason = Some("time budget".to_string());
            break;
        }
        let max_by_budget = (MAX_REQUESTS - requests).min(wave_cap);
        let batch_limit = {
            let mut ledger = rate_ledger()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match ledger.allowed_batch(max_by_budget, now) {
                Ok(n) => n,
                Err(reason) => {
                    stop_reason = Some(reason.to_string());
                    break;
                }
            }
        };

        let wave = plan_wave(
            &html,
            &origin,
            &sub,
            &post_id,
            &seen_urls,
            &mut covered_cids,
            batch_limit,
        );
        if wave.is_empty() {
            break;
        }

        if !is_loopback && wave_idx > 0 {
            let left = hard_deadline.saturating_duration_since(Instant::now());
            if left <= LIVE_WAVE_PACE {
                stop_reason = Some("time budget".to_string());
                break;
            }
            tokio::time::sleep(LIVE_WAVE_PACE).await;
        }

        let req_timeout = hard_deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_secs(10));
        if req_timeout < Duration::from_millis(250) {
            stop_reason = Some("time budget".to_string());
            break;
        }

        for item in &wave {
            seen_urls.insert(item.url.clone());
        }
        requests += wave.len();
        wave_idx += 1;

        let futs = wave.into_iter().map(|item| {
            let origin_ref = &origin;
            let referer_ref = &referer;
            async move {
                let (method, class, mut extra_headers) = if item.is_continue {
                    ("GET", RequestClass::Navigation, Vec::new())
                } else {
                    (
                        "POST",
                        RequestClass::Fetch,
                        vec![
                            ("origin".to_string(), origin_ref.clone()),
                            (
                                "accept".to_string(),
                                "text/vnd.reddit.partial+html, text/html;q=0.9".to_string(),
                            ),
                        ],
                    )
                };
                // The partial's hidden `cursor` input is its position in the thread:
                // `more-comments` reads it from the form body, and a POST without it
                // is answered with the whole thread page again (every comment a
                // duplicate), not the next page or branch.
                let form = item.cursor.as_deref().map(|cursor| {
                    extra_headers.push((
                        "content-type".to_string(),
                        "application/x-www-form-urlencoded".to_string(),
                    ));
                    format!(
                        "cursor={}",
                        url::form_urlencoded::byte_serialize(cursor.as_bytes()).collect::<String>()
                    )
                });
                let reply = fetcher
                    .fetch_once_method_as(
                        method,
                        &item.url,
                        &extra_headers,
                        form.as_deref().map(str::as_bytes),
                        proxy,
                        true,
                        Some(referer_ref),
                        class,
                        identity,
                        req_timeout,
                    )
                    .await;
                (item, reply)
            }
        });

        let results = futures_util::future::join_all(futs).await;
        let mut splices: Vec<(Range<usize>, String)> = Vec::new();
        let mut spliced_branch_cids: HashSet<String> = HashSet::new();
        let mut abort = false;

        for (item, reply) in results {
            let reply = match reply {
                Ok(r) => {
                    consecutive_errors = 0;
                    r
                }
                Err(_) => {
                    consecutive_errors += 1;
                    // Tolerate isolated transient stream resets on individual
                    // branches; abort only after 3 consecutive transport errors.
                    if consecutive_errors >= 3 {
                        if stop_reason.is_none() {
                            stop_reason = Some("request error".to_string());
                        }
                        abort = true;
                    }
                    continue;
                }
            };
            {
                let mut ledger = rate_ledger()
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                ledger.record_response(reply.status, &reply.headers, true, Instant::now());
            }
            if reply.status == 429 {
                stop_reason = Some("rate limited (429)".to_string());
                abort = true;
                continue;
            }
            if matches!(reply.status, 401 | 403) {
                if stop_reason.is_none() {
                    stop_reason = Some("login required".to_string());
                }
                abort = true;
                continue;
            }
            if !(200..300).contains(&reply.status) {
                // Skip a dead branch without aborting other valid continuations.
                continue;
            }
            let body_str = String::from_utf8_lossy(&reply.body);
            if is_login_or_challenge_answer(&body_str, item.is_continue) {
                if stop_reason.is_none() {
                    stop_reason = Some("login required".to_string());
                }
                abort = true;
                continue;
            }
            if let Some(fragment) =
                extract_spliceable_comments(&body_str, &mut existing_ids, item.is_continue)
            {
                splices.push((item.span, fragment));
                if let Some(cid) = item.branch_cid {
                    spliced_branch_cids.insert(cid);
                }
                spliced += 1;
            }
        }

        // Apply splices from end to start so byte offsets remain valid across the wave.
        splices.sort_unstable_by_key(|a| std::cmp::Reverse(a.0.start));
        for (span, fragment) in splices {
            html.replace_range(span, &fragment);
        }
        if !spliced_branch_cids.is_empty() {
            strip_redundant_permalink_links(&mut html, &sub, &post_id, &spliced_branch_cids);
        }

        if abort {
            break;
        }
    }

    // Refresh covered_cids one last time so remaining_deep never counts
    // fallback `<a slot="more-comments-permalink">` siblings of remaining partials.
    covered_cids.extend(collect_branch_partial_cids(&html, &origin));
    let remaining_partials = count_unseen_partials(&html, &origin, &seen_urls);
    let remaining_deep =
        count_unseen_continue_links(&html, &origin, &sub, &post_id, &seen_urls, &covered_cids);
    let report = ExpansionReport {
        requests,
        spliced,
        remaining_partials,
        remaining_deep,
        stop_reason,
    };
    embed_report(&mut html, &report);
    outcome.body = html.into_bytes();
    Some(report)
}

/// Plan a wave of up to `limit` non-overlapping unseen continuations:
/// top-level pagination first, then collapsed reply branches, then deep
/// `"continue this thread"` links not already covered by a branch partial.
fn plan_wave(
    html: &str,
    origin: &str,
    sub: &str,
    post_id: &str,
    seen: &HashSet<String>,
    covered_cids: &mut HashSet<String>,
    limit: usize,
) -> Vec<PlannedContinuation> {
    let partials = scan_more_comment_partials(html, origin);
    let mut top_level_items: Vec<PlannedContinuation> = Vec::new();
    let mut branch_items: Vec<PlannedContinuation> = Vec::new();

    for (span, url, top_level) in partials {
        let cursor = partial_cursor(&html[span.clone()]);
        let branch_cid = if !top_level {
            cursor.as_deref().and_then(partial_cursor_comment_id)
        } else {
            None
        };
        if let Some(ref cid) = branch_cid {
            covered_cids.insert(cid.clone());
        }
        if seen.contains(&url) {
            continue;
        }
        let planned = PlannedContinuation {
            span,
            url,
            cursor,
            branch_cid,
            is_continue: false,
        };
        if top_level {
            top_level_items.push(planned);
        } else {
            branch_items.push(planned);
        }
    }

    let mut chosen: Vec<PlannedContinuation> = Vec::with_capacity(limit);
    let mut chosen_urls: HashSet<String> = HashSet::new();
    fn push_if_disjoint(
        chosen: &mut Vec<PlannedContinuation>,
        chosen_urls: &mut HashSet<String>,
        limit: usize,
        item: PlannedContinuation,
    ) {
        if chosen.len() >= limit || chosen_urls.contains(&item.url) {
            return;
        }
        let overlaps = chosen.iter().any(|existing| {
            existing.span.start < item.span.end && item.span.start < existing.span.end
        });
        if !overlaps {
            chosen_urls.insert(item.url.clone());
            chosen.push(item);
        }
    }

    for item in top_level_items {
        push_if_disjoint(&mut chosen, &mut chosen_urls, limit, item);
    }
    for item in branch_items {
        push_if_disjoint(&mut chosen, &mut chosen_urls, limit, item);
    }
    if chosen.len() < limit {
        for (span, url) in scan_continue_links(html, origin, sub, post_id) {
            if seen.contains(&url) {
                continue;
            }
            if comment_id_from_continue_url(&url, sub, post_id)
                .is_some_and(|cid| covered_cids.contains(&cid))
            {
                continue;
            }
            push_if_disjoint(
                &mut chosen,
                &mut chosen_urls,
                limit,
                PlannedContinuation {
                    span,
                    url,
                    cursor: None,
                    branch_cid: None,
                    is_continue: true,
                },
            );
            if chosen.len() >= limit {
                break;
            }
        }
    }
    chosen
}

/// Extract the parent comment ID (`<cid>` from `t1_<cid>`) encoded inside a
/// branch partial's base64 `cursor` value (e.g. `commenttree:...::d1:t1_lt20umy`).
pub(crate) fn partial_cursor_comment_id(cursor: &str) -> Option<String> {
    let bytes = decode_base64_standard(cursor)?;
    let text = String::from_utf8_lossy(&bytes);
    let (_, after) = text.rsplit_once("t1_")?;
    let cid: String = after
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    (!cid.is_empty()).then(|| cid.to_ascii_lowercase())
}

fn decode_base64_standard(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut chunk = 0u32;
    let mut bits = 0u8;
    for byte in input.bytes() {
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return None,
        } as u32;
        chunk = (chunk << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((chunk >> bits) as u8);
        }
    }
    Some(out)
}

/// Extract `<cid>` from a `"continue this thread"` URL (`/r/<sub>/comments/<post_id>/comment/<cid>/`).
fn comment_id_from_continue_url(url: &str, sub: &str, post_id: &str) -> Option<String> {
    let needle = format!("/r/{sub}/comments/{post_id}/comment/").to_ascii_lowercase();
    let lower = url.to_ascii_lowercase();
    let idx = lower.find(&needle)?;
    let rest = &lower[idx + needle.len()..];
    let cid: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    (!cid.is_empty()).then_some(cid)
}

fn collect_branch_partial_cids(html: &str, origin: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    for (span, _, top_level) in scan_more_comment_partials(html, origin) {
        if !top_level
            && let Some(cursor) = partial_cursor(&html[span])
            && let Some(cid) = partial_cursor_comment_id(&cursor)
        {
            out.insert(cid);
        }
    }
    out
}

/// Remove no-JS `<a slot="more-comments-permalink" href=".../comment/<cid>/...">`
/// fallback links for branches whose `<faceplate-partial>` was already spliced,
/// so `reddit_html` does not emit phantom `(+N more replies)` markers above live replies.
fn strip_redundant_permalink_links(
    html: &mut String,
    sub: &str,
    post_id: &str,
    spliced_cids: &HashSet<String>,
) {
    let mut spans: Vec<Range<usize>> =
        scan_continue_links(html, "https://www.reddit.com", sub, post_id)
            .into_iter()
            .filter(|(span, url)| {
                html[span.clone()].contains("more-comments-permalink")
                    && comment_id_from_continue_url(url, sub, post_id)
                        .is_some_and(|cid| spliced_cids.contains(&cid))
            })
            .map(|(span, _)| span)
            .collect();
    spans.sort_unstable_by_key(|a| std::cmp::Reverse(a.start));
    for span in spans {
        html.replace_range(span, "");
    }
}

fn compute_deadlines(started: Instant) -> (Instant, Instant) {
    let mut soft = started + SOFT_BUDGET;
    let mut hard = started + HARD_BUDGET;
    if let Ok(caller_until) = crate::fetch::layer::CALLER_DEADLINE.try_with(|u| *u) {
        let caller_cap = caller_until.checked_sub(CALLER_HEADROOM).unwrap_or(started);
        if caller_cap < hard {
            hard = caller_cap;
        }
        if caller_cap < soft {
            soft = caller_cap;
        }
    }
    (soft, hard)
}

/// Embed the expansion summary as an HTML comment so `reddit_html::extract`
/// can include exact counts and stop reasons without changing its signature.
pub(crate) fn embed_report(html: &mut String, report: &ExpansionReport) {
    if let Ok(json) = serde_json::to_string(report) {
        html.push('\n');
        html.push_str(REPORT_MARKER_PREFIX);
        html.push_str(&json);
        html.push_str(REPORT_MARKER_SUFFIX);
    }
}

/// Parse an embedded expansion summary comment from `html`, if present.
pub(crate) fn parse_report(html: &str) -> Option<ExpansionReport> {
    let start = html.rfind(REPORT_MARKER_PREFIX)?;
    let rest = &html[start + REPORT_MARKER_PREFIX.len()..];
    let end = rest.find(REPORT_MARKER_SUFFIX)?;
    serde_json::from_str(&rest[..end]).ok()
}

/// Reject login-step partials (`/svc/shreddit/partial/.../login-step`) and
/// Reddit JS challenge interstitials so they are never spliced in as comments.
pub(crate) fn is_login_or_challenge_fragment(body: &str) -> bool {
    body.contains("/login-step")
        || body.contains("login-step")
        || body.contains("jsc_token")
        || body.contains("<shreddit-redirect")
        || body.contains("shreddit-auth-modal")
}

/// Whether a continuation's answer is a sign-in step or a challenge rather
/// than comments. A `"continue this thread"` answer is a whole permalink page,
/// and a logged-out page links its own sign-in (`login-step`) in the header,
/// so such a page is judged by its `<shreddit-comment-tree>` when it has one.
/// A page with no comment tree, and every partial's answer, is judged whole.
pub(crate) fn is_login_or_challenge_answer(body: &str, is_continue_page: bool) -> bool {
    if is_continue_page && let Some(tree) = comment_tree_inner(body) {
        return is_login_or_challenge_fragment(tree);
    }
    is_login_or_challenge_fragment(body)
}

/// Extract comment markup from a continuation response, stripping outer
/// document wrappers (`<html><body>...</body></html>`) when present and
/// deduplicating the anchor comment on `"continue this thread"` pages.
pub(crate) fn extract_spliceable_comments(
    body: &str,
    existing_ids: &mut HashSet<String>,
    is_continue_page: bool,
) -> Option<String> {
    if is_login_or_challenge_answer(body, is_continue_page) || !body.contains("<shreddit-comment") {
        return None;
    }
    let slice = unwrap_body_or_comment_tree(body);
    let fragment = if is_continue_page {
        extract_continue_children(slice, existing_ids)
    } else {
        slice.to_string()
    };
    if !fragment.contains("<shreddit-comment") {
        return None;
    }
    for id in collect_comment_ids(&fragment) {
        existing_ids.insert(id);
    }
    Some(fragment)
}

/// Strip outer `<!DOCTYPE html><html>...<body>...</body></html>` framing if
/// Reddit wrapped a partial or continue page in a full document.
fn unwrap_body_or_comment_tree(html: &str) -> &str {
    // Prefer `<shreddit-comment-tree ...>...</shreddit-comment-tree>` when present
    // (on full `/comment/<cid>/` pages, this excludes site header/sidebar/post).
    if let Some(tree) = comment_tree_inner(html) {
        return tree;
    }
    if let Some(body_start) = find_tag_start_ci(html, "<body")
        && let Some(open_end) = html[body_start..].find('>')
    {
        let inner_start = body_start + open_end + 1;
        if let Some(close_rel) = find_tag_start_ci(&html[inner_start..], "</body") {
            return &html[inner_start..inner_start + close_rel];
        }
        return &html[inner_start..];
    }
    html
}

/// The inside of the first `<shreddit-comment-tree>...</shreddit-comment-tree>`.
fn comment_tree_inner(html: &str) -> Option<&str> {
    let tree_start = find_tag_start_ci(html, "<shreddit-comment-tree")?;
    let inner_start = tree_start + html[tree_start..].find('>')? + 1;
    let close_rel = find_tag_start_ci(&html[inner_start..], "</shreddit-comment-tree")?;
    Some(&html[inner_start..inner_start + close_rel])
}

/// On a `"continue this thread"` page (`/r/<sub>/comments/<id>/comment/<cid>/`),
/// the top `<shreddit-comment>` is usually the parent comment already present
/// in the main thread. If its `thingid` is already known, strip its outer
/// wrapper and return only its nested `<shreddit-comment>` subtree (plus any
/// nested continuations) so comments are never duplicated.
fn extract_continue_children(slice: &str, existing_ids: &HashSet<String>) -> String {
    let Some(first_start) = find_tag_start_ci(slice, "<shreddit-comment") else {
        return String::new();
    };
    let Some(open_end_rel) = slice[first_start..].find('>') else {
        return String::new();
    };
    let open_tag = &slice[first_start..first_start + open_end_rel + 1];
    let root_id = extract_attr_ci(open_tag, "thingid");
    let already_seen = root_id
        .as_deref()
        .is_some_and(|id| existing_ids.contains(id));

    if !already_seen {
        return slice.to_string();
    }
    // Extract everything inside the root `<shreddit-comment>...</shreddit-comment>`
    // starting from its first nested `<shreddit-comment`.
    let inner_start = first_start + open_end_rel + 1;
    let end =
        find_matching_close_from(slice, inner_start, "shreddit-comment", 1).unwrap_or(slice.len());
    let inner = &slice[inner_start..end.max(inner_start)];
    if let Some(child_rel) = find_tag_start_ci(inner, "<shreddit-comment") {
        inner[child_rel..].to_string()
    } else {
        String::new()
    }
}

/// Collect all `thingid="..."` values from `<shreddit-comment>` elements in `html`.
pub(crate) fn collect_comment_ids(html: &str) -> HashSet<String> {
    let mut ids = HashSet::new();
    let mut cursor = 0usize;
    while let Some(rel) = find_tag_start_ci(&html[cursor..], "<shreddit-comment") {
        let start = cursor + rel;
        let Some(end_rel) = html[start..].find('>') else {
            break;
        };
        let tag = &html[start..start + end_rel + 1];
        if let Some(id) = extract_attr_ci(tag, "thingid") {
            ids.insert(id);
        }
        cursor = start + end_rel + 1;
    }
    ids
}

/// Find the next unseen `<faceplate-partial ... src="/svc/shreddit/more-comments/...">`
/// element in `html`. Prioritizes top-level pagination (`top-level=1`) ahead of
/// collapsed reply branches so the full breadth of the thread is always read first.
///
/// Returns the element's span, the resolved URL, and the value of its hidden
/// `cursor` input when it has one (the form field the POST must carry).
#[cfg(test)]
pub(crate) fn find_next_partial(
    html: &str,
    origin: &str,
    seen: &HashSet<String>,
) -> Option<(Range<usize>, String, Option<String>)> {
    let mut first_branch: Option<(Range<usize>, String)> = None;
    for (span, url, top_level) in scan_more_comment_partials(html, origin) {
        if seen.contains(&url) {
            continue;
        }
        if top_level {
            let cursor = partial_cursor(&html[span.clone()]);
            return Some((span, url, cursor));
        }
        if first_branch.is_none() {
            first_branch = Some((span, url));
        }
    }
    first_branch.map(|(span, url)| {
        let cursor = partial_cursor(&html[span.clone()]);
        (span, url, cursor)
    })
}

/// The value of the `<input name="cursor">` inside one `<faceplate-partial>`
/// element (`element` is the element's own markup, open tag to close tag).
fn partial_cursor(element: &str) -> Option<String> {
    let mut cursor = 0usize;
    while let Some(rel) = find_tag_start_ci(&element[cursor..], "<input") {
        let start = cursor + rel;
        let end = element[start..]
            .find('>')
            .map_or(element.len(), |e| start + e + 1);
        let tag = &element[start..end];
        cursor = end;
        if extract_attr_ci(tag, "name").as_deref() == Some("cursor") {
            return extract_attr_ci(tag, "value")
                .map(|v| decode_basic_entities(&v))
                .filter(|v| !v.is_empty());
        }
    }
    None
}

fn count_unseen_partials(html: &str, origin: &str, seen: &HashSet<String>) -> usize {
    let mut unique = HashSet::new();
    for (_, url, _) in scan_more_comment_partials(html, origin) {
        if !seen.contains(&url) {
            unique.insert(url);
        }
    }
    unique.len()
}

fn scan_more_comment_partials(html: &str, origin: &str) -> Vec<(Range<usize>, String, bool)> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    while let Some(rel) = find_tag_start_ci(&html[cursor..], "<faceplate-partial") {
        let start = cursor + rel;
        let Some(open_end_rel) = html[start..].find('>') else {
            break;
        };
        let open_end = start + open_end_rel + 1;
        let open_tag = &html[start..open_end];
        let full_end = if open_tag.ends_with("/>") {
            open_end
        } else if let Some(close_rel) = find_tag_start_ci(&html[open_end..], "</faceplate-partial")
            && let Some(gt_rel) = html[open_end + close_rel..].find('>')
        {
            open_end + close_rel + gt_rel + 1
        } else {
            open_end
        };
        cursor = full_end;

        let Some(raw_src) = extract_attr_ci(open_tag, "src") else {
            continue;
        };
        let src = decode_basic_entities(&raw_src);
        if !src.contains("/svc/shreddit/more-comments/") {
            continue;
        }
        let Some(resolved) = resolve_same_origin(origin, &src) else {
            continue;
        };
        let top_level = src.contains("top-level=1");
        out.push((start..full_end, resolved, top_level));
    }
    out
}

/// Find the next unseen `"continue this thread"` / `"more replies"` link in `html`.
#[cfg(test)]
pub(crate) fn find_next_continue_link(
    html: &str,
    origin: &str,
    sub: &str,
    post_id: &str,
    seen: &HashSet<String>,
) -> Option<(Range<usize>, String)> {
    scan_continue_links(html, origin, sub, post_id)
        .into_iter()
        .find(|(_, url)| !seen.contains(url))
}

fn count_unseen_continue_links(
    html: &str,
    origin: &str,
    sub: &str,
    post_id: &str,
    seen: &HashSet<String>,
    covered_cids: &HashSet<String>,
) -> usize {
    let mut unique = HashSet::new();
    for (_, url) in scan_continue_links(html, origin, sub, post_id) {
        if seen.contains(&url) {
            continue;
        }
        if comment_id_from_continue_url(&url, sub, post_id)
            .is_some_and(|cid| covered_cids.contains(&cid))
        {
            continue;
        }
        unique.insert(url);
    }
    unique.len()
}

fn scan_continue_links(
    html: &str,
    origin: &str,
    sub: &str,
    post_id: &str,
) -> Vec<(Range<usize>, String)> {
    let needle = format!("/r/{sub}/comments/{post_id}/comment/");
    let needle_low = needle.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut cursor = 0usize;
    while let Some(rel) = find_tag_start_ci(&html[cursor..], "<a") {
        let start = cursor + rel;
        // Must be `<a ` or `<a\t` or `<a\n` (not `<article` or `<aside`).
        let after = html.as_bytes().get(start + 2).copied().unwrap_or(b' ');
        if !after.is_ascii_whitespace() && after != b'>' {
            cursor = start + 2;
            continue;
        }
        let Some(open_end_rel) = html[start..].find('>') else {
            break;
        };
        let open_end = start + open_end_rel + 1;
        let open_tag = &html[start..open_end];
        let Some(close_rel) = find_tag_start_ci(&html[open_end..], "</a") else {
            cursor = open_end;
            continue;
        };
        let Some(gt_rel) = html[open_end + close_rel..].find('>') else {
            cursor = open_end;
            continue;
        };
        let full_end = open_end + close_rel + gt_rel + 1;
        cursor = full_end;

        let Some(raw_href) = extract_attr_ci(open_tag, "href") else {
            continue;
        };
        let href = decode_basic_entities(&raw_href);
        if !href.to_ascii_lowercase().contains(&needle_low) {
            continue;
        }
        let inner = strip_tags(&html[open_end..open_end + close_rel]).to_ascii_lowercase();
        let is_continuation_text = inner.contains("continue this thread")
            || inner.contains("more replies")
            || inner.contains("more reply");
        if !is_continuation_text {
            continue;
        }
        let Some(resolved) = resolve_same_origin(origin, &href) else {
            continue;
        };
        out.push((start..full_end, resolved));
    }
    out
}

fn resolve_same_origin(origin: &str, raw: &str) -> Option<String> {
    let base = url::Url::parse(origin).ok()?;
    let joined = base.join(raw).ok()?;
    if joined.scheme() != base.scheme()
        || joined.host_str() != base.host_str()
        || joined.port() != base.port()
    {
        return None;
    }
    Some(joined.to_string())
}

fn decode_basic_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

/// The first `needle_lower` (`<name` or `</name`) in `haystack` that is that
/// whole tag name: the byte after it ends the name (whitespace, `>`, `/`, or
/// the end), so `<shreddit-comment-tree` never matches
/// `<shreddit-comment-tree-stats` and `<shreddit-comment` never matches
/// `<shreddit-comment-action-row`.
fn find_tag_start_ci(haystack: &str, needle_lower: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle_lower.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    let first = n[0];
    let limit = h.len() - n.len();
    let mut pos = 0usize;
    while pos <= limit {
        let rel = if first == b'<' {
            memchr::memchr(b'<', &h[pos..=limit])?
        } else {
            memchr::memchr2(
                first.to_ascii_lowercase(),
                first.to_ascii_uppercase(),
                &h[pos..=limit],
            )?
        };
        let i = pos + rel;
        if h[i..i + n.len()].eq_ignore_ascii_case(n) {
            let ends_name = h
                .get(i + n.len())
                .is_none_or(|&b| b.is_ascii_whitespace() || b == b'>' || b == b'/');
            if ends_name {
                return Some(i);
            }
        }
        pos = i + 1;
    }
    None
}

fn find_matching_close_from(
    html: &str,
    start_pos: usize,
    tag_name: &str,
    initial_depth: usize,
) -> Option<usize> {
    let open_pat = format!("<{tag_name}");
    let close_pat = format!("</{tag_name}");
    let mut depth = initial_depth;
    let mut cursor = start_pos;
    while cursor < html.len() {
        let next_open = find_tag_start_ci(&html[cursor..], &open_pat).map(|r| cursor + r);
        let next_close = find_tag_start_ci(&html[cursor..], &close_pat).map(|r| cursor + r);
        match (next_open, next_close) {
            (Some(o), Some(c)) if o < c => {
                depth += 1;
                cursor = o + open_pat.len();
            }
            (_, Some(c)) => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(c);
                }
                cursor = c + close_pat.len();
            }
            _ => break,
        }
    }
    None
}

fn extract_attr_ci(open_tag: &str, attr_name_lower: &str) -> Option<String> {
    let bytes = open_tag.as_bytes();
    let name = attr_name_lower.as_bytes();
    let mut i = 0usize;
    while i + name.len() < bytes.len() {
        if bytes[i..i + name.len()].eq_ignore_ascii_case(name) {
            let boundary_before =
                i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b'<';
            if boundary_before {
                let mut j = i + name.len();
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'=' {
                    j += 1;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                        let quote = bytes[j];
                        let val_start = j + 1;
                        if let Some(end_rel) = bytes[val_start..].iter().position(|&b| b == quote) {
                            return Some(open_tag[val_start..val_start + end_rel].to_string());
                        }
                    }
                }
            }
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::reddit_html;
    use crate::extract::ExtractOptions;

    #[test]
    fn rate_ledger_decrements_without_headers_reserves_budget_and_cools_down_on_429() {
        let mut ledger = RedditRateLedger::default();
        let t0 = Instant::now();
        // Initial thread page reports 12 remaining.
        ledger.record_response(
            200,
            &[
                ("x-ratelimit-remaining".into(), "12.0".into()),
                ("x-ratelimit-reset".into(), "300".into()),
            ],
            false,
            t0,
        );
        assert!(ledger.can_spend(t0).is_ok());

        // Partial POST #1 omits rate-limit headers: remaining drops 12 -> 11.
        ledger.record_response(200, &[], true, t0);
        assert!(ledger.can_spend(t0).is_ok());

        // Partial POST #2 omits headers: remaining drops 11 -> 10 (hits reserve!).
        ledger.record_response(200, &[], true, t0);
        assert_eq!(ledger.can_spend(t0), Err("rate limit reserve"));

        // 429 triggers immediate cooldown without retry.
        let mut ledger2 = RedditRateLedger::default();
        ledger2.record_response(429, &[("retry-after".into(), "30".into())], true, t0);
        assert_eq!(ledger2.can_spend(t0), Err("rate limited (429)"));
        assert!(ledger2.can_spend(t0 + Duration::from_secs(31)).is_ok());
    }

    #[test]
    fn cookieless_check_blocks_unauthenticated_expansion_and_refuses_login_step() {
        assert!(!has_session_cookie(&["edgebucket".into()], &[]));
        assert!(has_session_cookie(&["token_v2".into()], &[]));
        assert!(has_session_cookie(
            &[],
            &[(
                "set-cookie".into(),
                "loid=abc123; Domain=reddit.com; Path=/".into()
            )]
        ));

        let login_step =
            r#"<faceplate-partial src="/svc/shreddit/partial/xyz/login-step"></faceplate-partial>"#;
        assert!(is_login_or_challenge_fragment(login_step));
        let mut ids = HashSet::new();
        assert!(extract_spliceable_comments(login_step, &mut ids, false).is_none());
    }

    #[test]
    fn continue_page_is_judged_by_its_comment_tree_not_its_sign_in_header() {
        // A "continue this thread" link is a whole permalink page, and every
        // logged-out Reddit page links its own sign-in (`login-step`) in the
        // header. Judged whole, the first deep branch read as a login wall and
        // ended the expansion with the branch's replies in hand.
        let continue_page = r#"<!DOCTYPE html><html><body>
            <header><faceplate-partial src="/svc/shreddit/partial/xyz/login-step"></faceplate-partial></header>
            <shreddit-comment-tree>
              <shreddit-comment thingid="t1_p" author="alice" score="3">
                <div slot="comment"><p>Parent already in the thread.</p></div>
                <shreddit-comment thingid="t1_c" author="bob" score="2">
                  <div slot="comment"><p>Deep reply.</p></div>
                </shreddit-comment>
              </shreddit-comment>
            </shreddit-comment-tree>
        </body></html>"#;
        assert!(!is_login_or_challenge_answer(continue_page, true));
        let mut ids: HashSet<String> = ["t1_p".to_string()].into_iter().collect();
        let fragment = extract_spliceable_comments(continue_page, &mut ids, true)
            .expect("the deep reply is spliced");
        assert!(fragment.contains("t1_c"), "{fragment}");

        // The same markup as a partial's answer is still a refusal, and a
        // continue page with no comment tree is a real sign-in wall.
        assert!(is_login_or_challenge_answer(continue_page, false));
        let wall = r#"<!DOCTYPE html><html><body>
            <faceplate-partial src="/svc/shreddit/partial/xyz/login-step"></faceplate-partial>
        </body></html>"#;
        assert!(is_login_or_challenge_answer(wall, true));
        let mut ids = HashSet::new();
        assert!(extract_spliceable_comments(wall, &mut ids, true).is_none());
    }

    #[test]
    fn tag_names_match_whole_not_as_a_prefix_of_a_longer_element() {
        // A live permalink page opens with `<shreddit-comment-tree-stats>` before
        // the real `<shreddit-comment-tree>`, and every comment carries a
        // `<shreddit-comment-action-row>`. Matched as prefixes, the tree was the
        // stats element (empty) and the action rows counted as nested comments.
        let continue_page = r#"<!DOCTYPE html><html><body>
            <shreddit-comment-tree-stats total-comments="0" sort=""></shreddit-comment-tree-stats>
            <shreddit-comment-tree thingId="t1_p" ui="desktop">
              <shreddit-comment thingId="t1_p" author="alice" score="3">
                <div slot="comment"><p>Parent already in the thread.</p></div>
                <shreddit-comment-action-row slot="actionRow"></shreddit-comment-action-row>
                <shreddit-comment thingId="t1_c" author="bob" score="2">
                  <div slot="comment"><p>Deep reply.</p></div>
                  <shreddit-comment-action-row slot="actionRow"></shreddit-comment-action-row>
                </shreddit-comment>
              </shreddit-comment>
            </shreddit-comment-tree>
        </body></html>"#;

        let tree = comment_tree_inner(continue_page).expect("the comment tree");
        assert!(tree.contains("t1_c"), "{tree}");
        assert_eq!(
            collect_comment_ids(continue_page),
            ["t1_p".to_string(), "t1_c".to_string()]
                .into_iter()
                .collect()
        );
        assert_eq!(
            find_tag_start_ci("<shreddit-comment-tree-stats>", "<shreddit-comment-tree"),
            None
        );
        assert_eq!(find_tag_start_ci("<x></body>", "</body"), Some(3));

        let mut ids: HashSet<String> = ["t1_p".to_string()].into_iter().collect();
        let fragment = extract_spliceable_comments(continue_page, &mut ids, true)
            .expect("the deep reply is spliced");
        assert!(fragment.contains("Deep reply."), "{fragment}");
        assert!(
            !fragment.contains("Parent already in the thread."),
            "{fragment}"
        );
    }

    #[test]
    fn splices_top_level_partial_branch_partial_and_continue_link_in_place() {
        let mut html = r#"<html><body>
            <shreddit-post id="t3_abc" post-title="Best camping tent?" author="op" score="99" comment-count="4" subreddit-prefixed-name="r/camping">
              <h1 slot="title">Best camping tent?</h1>
            </shreddit-post>
            <shreddit-comment thingid="t1_c1" author="alice" score="10">
              <div slot="comment"><p>First top-level comment.</p></div>
              <faceplate-partial method="post" src="/svc/shreddit/more-comments/camping/t3_abc?startingDepth=1&amp;commentParentPositions=0"></faceplate-partial>
            </shreddit-comment>
            <faceplate-partial method="post" src="/svc/shreddit/more-comments/camping/t3_abc?top-level=1&amp;comments-remaining=1&amp;commentPositionOffset=1"></faceplate-partial>
        </body></html>"#
            .to_string();

        let origin = "https://www.reddit.com";
        let mut seen = HashSet::new();
        let mut ids = collect_comment_ids(&html);

        // 1. Top-level partial is prioritized ahead of collapsed reply branch.
        let (span1, url1, _) = find_next_partial(&html, origin, &seen).expect("top-level partial");
        assert!(
            url1.contains("top-level=1"),
            "expected top-level first, got {url1}"
        );
        seen.insert(url1);
        let top_reply = r#"<!DOCTYPE html><html><body>
            <shreddit-comment thingid="t1_c4" author="dave" score="4">
              <div slot="comment"><p>Second top-level comment from page 2.</p></div>
            </shreddit-comment>
        </body></html>"#;
        let frag1 = extract_spliceable_comments(top_reply, &mut ids, false).expect("frag1");
        html.replace_range(span1, &frag1);

        // 2. Next partial is the collapsed branch inside t1_c1, which returns a reply + continue link.
        let (span2, url2, _) = find_next_partial(&html, origin, &seen).expect("branch partial");
        assert!(url2.contains("startingDepth=1"));
        seen.insert(url2);
        let branch_reply = r#"<shreddit-comment thingid="t1_c2" author="bob" score="7">
            <div slot="comment"><p>Nested reply from collapsed branch.</p></div>
            <a href="/r/camping/comments/abc/comment/c2/">Continue this thread</a>
        </shreddit-comment>"#;
        let frag2 = extract_spliceable_comments(branch_reply, &mut ids, false).expect("frag2");
        html.replace_range(span2, &frag2);

        // 3. Continue link returns a full comment-tree page anchored at already-seen t1_c2.
        let (span3, url3) =
            find_next_continue_link(&html, origin, "camping", "abc", &seen).expect("continue link");
        assert!(url3.ends_with("/r/camping/comments/abc/comment/c2/"));
        seen.insert(url3);
        let continue_page = r#"<html><body><shreddit-comment-tree>
            <shreddit-comment thingid="t1_c2" author="bob" score="7">
              <div slot="comment"><p>Nested reply from collapsed branch.</p></div>
              <shreddit-comment thingid="t1_c3" author="carol" score="3">
                <div slot="comment"><p>Deep reply past continue-this-thread.</p></div>
              </shreddit-comment>
            </shreddit-comment>
        </shreddit-comment-tree></body></html>"#;
        let frag3 = extract_spliceable_comments(continue_page, &mut ids, true).expect("frag3");
        html.replace_range(span3, &frag3);

        // Render via reddit_html: all 4 comments present, zero duplicates, not partial!
        let ex = reddit_html::extract(
            &html,
            "https://www.reddit.com/r/camping/comments/abc/best_tent/",
            &ExtractOptions::default(),
        )
        .expect("reddit_html extract");
        assert!(ex.markdown.contains("First top-level comment."));
        assert!(ex.markdown.contains("Nested reply from collapsed branch."));
        assert!(
            ex.markdown
                .contains("Deep reply past continue-this-thread.")
        );
        assert!(
            ex.markdown
                .contains("Second top-level comment from page 2.")
        );
        // Anchor comment t1_c2 must appear exactly once.
        assert_eq!(
            ex.markdown
                .matches("Nested reply from collapsed branch.")
                .count(),
            1,
            "anchor comment duplicated:\n{}",
            ex.markdown
        );
        assert_eq!(ex.blocks_total, 4);
        assert!(ex.partial.is_none(), "all 4 stated comments served");
    }

    #[test]
    fn partial_report_names_served_stated_and_stop_reason() {
        let mut html = r#"<html><body>
            <shreddit-post id="t3_abc" post-title="Big thread" author="op" score="50" comment-count="169" subreddit-prefixed-name="r/camping">
              <h1 slot="title">Big thread</h1>
            </shreddit-post>
            <shreddit-comment thingid="t1_c1" author="alice" score="10">
              <div slot="comment"><p>Comment one.</p></div>
            </shreddit-comment>
        </body></html>"#
            .to_string();
        embed_report(
            &mut html,
            &ExpansionReport {
                requests: 12,
                spliced: 12,
                remaining_partials: 0,
                remaining_deep: 9,
                stop_reason: Some("time budget".to_string()),
            },
        );
        let ex = reddit_html::extract(
            &html,
            "https://www.reddit.com/r/camping/comments/abc/big/",
            &ExtractOptions::default(),
        )
        .expect("extract");
        assert!(
            ex.markdown
                .contains("partial: 1 of 169 stated; 9 deep branches not followed (time budget)"),
            "got:\n{}",
            ex.markdown
        );
        let p = ex.partial.expect("must be marked partial");
        assert_eq!(p.items_found, 1);
        assert_eq!(p.items_total, Some(169));
        assert!(
            p.reason
                .contains("9 deep branches not followed (time budget)")
        );
    }

    #[tokio::test]
    async fn end_to_end_http_expansion_follows_post_partial_and_continue_link() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let origin = format!("http://{addr}");

        let seen_requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen_clone = seen_requests.clone();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let first_line = req.lines().next().unwrap_or("").to_string();
                seen_clone.lock().unwrap().push(first_line.clone());

                let body = if first_line.starts_with("POST /svc/shreddit/more-comments/") {
                    r#"<shreddit-comment thingid="t1_c2" author="bob" score="8">
                        <div slot="comment"><p>Second page comment via POST.</p></div>
                        <a href="/r/camping/comments/abc/comment/c2/">Continue this thread</a>
                    </shreddit-comment>"#
                } else if first_line.starts_with("GET /r/camping/comments/abc/comment/c2/") {
                    r#"<html><body><shreddit-comment-tree>
                        <shreddit-comment thingid="t1_c2" author="bob" score="8">
                          <div slot="comment"><p>Second page comment via POST.</p></div>
                          <shreddit-comment thingid="t1_c3" author="carol" score="5">
                            <div slot="comment"><p>Deep reply via GET continue.</p></div>
                          </shreddit-comment>
                        </shreddit-comment>
                    </shreddit-comment-tree></body></html>"#
                } else {
                    ""
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        // Nextest isolates each test in its own process.
        let mut config = crate::config::DonsetchConfig::default();
        config.proxy.from_environment = false;
        config.fetch.allow_private_egress = true;
        config.state.no_disk_state = true;
        crate::config::install(config).unwrap();
        let fetcher =
            crate::fetch::client::Fetcher::new(crate::profile::BrowserProfile::host_default())
                .unwrap();
        let initial_html = r#"<html><body>
            <shreddit-post id="t3_abc" post-title="Live test" author="op" score="10" comment-count="3" subreddit-prefixed-name="r/camping">
              <h1 slot="title">Live test</h1>
            </shreddit-post>
            <shreddit-comment thingid="t1_c1" author="alice" score="12">
              <div slot="comment"><p>Initial SSR comment.</p></div>
            </shreddit-comment>
            <faceplate-partial method="post" src="/svc/shreddit/more-comments/camping/t3_abc?top-level=1&amp;comments-remaining=2&amp;commentPositionOffset=1"></faceplate-partial>
        </body></html>"#;

        let mut outcome = FetchOutcome {
            route: crate::egress::request_route::RequestRoute::direct(),
            url: format!("{origin}/r/camping/comments/abc/live_test/"),
            status: 200,
            alpn: "v5:http:chrome-local".to_string(),
            headers: vec![
                ("set-cookie".into(), "token_v2=test_jwt; Path=/".into()),
                ("x-ratelimit-remaining".into(), "100.0".into()),
                ("x-ratelimit-reset".into(), "300".into()),
            ],
            body: initial_html.as_bytes().to_vec(),
            redirects: 0,
            cache: crate::fetch::client::CacheState::None,
            used_pool: false,
            verdict: crate::detect::walls::Verdict::ContentOk,
            elapsed: Duration::from_millis(10),
            verified: true,
            class: donsetch_fetch::Class::Content,
            gate: false,
        };

        let report = expand_thread_with_coords(
            &fetcher,
            &mut outcome,
            None,
            origin,
            "camping".into(),
            "abc".into(),
            "127.0.0.1".into(),
        )
        .await
        .expect("expansion report");
        server.await.unwrap();

        assert_eq!(report.requests, 2);
        assert_eq!(report.spliced, 2);
        assert_eq!(report.remaining_partials, 0);
        assert_eq!(report.remaining_deep, 0);
        assert!(report.stop_reason.is_none());

        let reqs = seen_requests.lock().unwrap();
        assert!(
            reqs[0].starts_with("POST /svc/shreddit/more-comments/"),
            "got: {:?}",
            *reqs
        );
        assert!(
            reqs[1].starts_with("GET /r/camping/comments/abc/comment/c2/"),
            "got: {:?}",
            *reqs
        );

        let expanded = String::from_utf8_lossy(&outcome.body);
        let ex = reddit_html::extract(
            &expanded,
            "https://www.reddit.com/r/camping/comments/abc/live_test/",
            &ExtractOptions::default(),
        )
        .expect("reddit_html extract");
        assert!(ex.markdown.contains("Initial SSR comment."));
        assert!(ex.markdown.contains("Second page comment via POST."));
        assert!(ex.markdown.contains("Deep reply via GET continue."));
        assert_eq!(ex.blocks_total, 3);
        assert!(ex.partial.is_none());
    }

    #[tokio::test]
    async fn post_partial_sends_its_cursor_as_a_form_body() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        // Live shreddit pages carry the page position in a hidden `cursor`
        // input inside each `<faceplate-partial>`, and `more-comments` reads it
        // from the POST body: without it Reddit answers with the whole thread
        // page again (~550 KB on a 169-comment thread), whose comments are all
        // duplicates. This server behaves the same way.
        const CURSOR: &str = "Y29tbWVudHRyZWU6YjVjMDU3NTcsOjoyOmQxOnQxX2t3NnNjcTg=";

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let origin = format!("http://{addr}");

        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen_clone = seen.clone();
        let server = tokio::spawn(async move {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let mut req = Vec::new();
            let mut buf = vec![0u8; 4096];
            loop {
                let n = sock.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&req).to_string();
                if let Some(head_end) = text.find("\r\n\r\n") {
                    let length = text[..head_end]
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if req.len() >= head_end + 4 + length {
                        break;
                    }
                }
            }
            let req = String::from_utf8_lossy(&req).to_string();
            seen_clone.lock().unwrap().push(req.clone());

            let expected = format!(
                "cursor={}",
                url::form_urlencoded::byte_serialize(CURSOR.as_bytes()).collect::<String>()
            );
            let body = if req.ends_with(&expected) {
                r#"<shreddit-comment thingid="t1_c2" author="bob" score="8">
                    <div slot="comment"><p>Second page comment via POST.</p></div>
                </shreddit-comment>"#
            } else {
                r#"<html><body><shreddit-comment-tree>
                    <shreddit-comment thingid="t1_c1" author="alice" score="12">
                      <div slot="comment"><p>Initial SSR comment.</p></div>
                    </shreddit-comment>
                </shreddit-comment-tree></body></html>"#
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        });

        let mut config = crate::config::DonsetchConfig::default();
        config.proxy.from_environment = false;
        config.fetch.allow_private_egress = true;
        config.state.no_disk_state = true;
        crate::config::install(config).unwrap();
        let fetcher =
            crate::fetch::client::Fetcher::new(crate::profile::BrowserProfile::host_default())
                .unwrap();
        let initial_html = format!(
            r#"<html><body>
            <shreddit-post id="t3_abc" post-title="Live test" author="op" score="10" comment-count="2" subreddit-prefixed-name="r/camping">
              <h1 slot="title">Live test</h1>
            </shreddit-post>
            <shreddit-comment thingid="t1_c1" author="alice" score="12">
              <div slot="comment"><p>Initial SSR comment.</p></div>
            </shreddit-comment>
            <faceplate-partial loading="lazy" src="/svc/shreddit/more-comments/camping/t3_abc?top-level=1&amp;comments-remaining=1&amp;commentPositionOffset=1" method="post">
              <input type="hidden" name="cursor" value="{CURSOR}">
              <shreddit-loading></shreddit-loading>
            </faceplate-partial>
        </body></html>"#
        );

        let mut outcome = FetchOutcome {
            route: crate::egress::request_route::RequestRoute::direct(),
            url: format!("{origin}/r/camping/comments/abc/live_test/"),
            status: 200,
            alpn: "v5:http:chrome-local".to_string(),
            headers: vec![
                ("set-cookie".into(), "token_v2=test_jwt; Path=/".into()),
                ("x-ratelimit-remaining".into(), "100.0".into()),
                ("x-ratelimit-reset".into(), "300".into()),
            ],
            body: initial_html.into_bytes(),
            redirects: 0,
            cache: crate::fetch::client::CacheState::None,
            used_pool: false,
            verdict: crate::detect::walls::Verdict::ContentOk,
            elapsed: Duration::from_millis(10),
            verified: true,
            class: donsetch_fetch::Class::Content,
            gate: false,
        };

        let report = expand_thread_with_coords(
            &fetcher,
            &mut outcome,
            None,
            origin,
            "camping".into(),
            "abc".into(),
            "127.0.0.1".into(),
        )
        .await
        .expect("expansion report");
        server.await.unwrap();

        let reqs = seen.lock().unwrap();
        let req = reqs.first().expect("one request");
        let lower = req.to_ascii_lowercase();
        assert!(
            req.starts_with("POST /svc/shreddit/more-comments/"),
            "got: {req}"
        );
        assert!(
            lower.contains("content-type: application/x-www-form-urlencoded"),
            "got: {req}"
        );
        assert_eq!(report.requests, 1);
        assert_eq!(report.spliced, 1);

        let expanded = String::from_utf8_lossy(&outcome.body);
        let ex = reddit_html::extract(
            &expanded,
            "https://www.reddit.com/r/camping/comments/abc/live_test/",
            &ExtractOptions::default(),
        )
        .expect("reddit_html extract");
        assert!(
            ex.markdown.contains("Second page comment via POST."),
            "{}",
            ex.markdown
        );
        assert!(
            ex.partial.as_ref().is_none(),
            "partial: {:?}",
            ex.partial.as_ref().map(|p| p.reason.to_string())
        );
    }

    #[test]
    fn branch_partial_deduplicates_fallback_permalink_while_keeping_deep_only_links() {
        // Branch cursor encodes `t1_lt20umy`; top-level cursor encodes `t1_kw6scq8`.
        // Only the branch cursor suppresses its sibling fallback permalink; the
        // deep-only link for `kw6scq8` must stay eligible!
        let branch_cursor = "Y29tbWVudHRyZWU6MjA3ODc2NWIsOjoxOmQxOnQxX2x0MjB1bXk=";
        let top_cursor = "Y29tbWVudHRyZWU6YjVjMDU3NTcsOjoyOmQxOnQxX2t3NnNjcTg=";
        assert_eq!(
            partial_cursor_comment_id(branch_cursor).as_deref(),
            Some("lt20umy")
        );
        assert_eq!(
            partial_cursor_comment_id(top_cursor).as_deref(),
            Some("kw6scq8")
        );

        let html = format!(
            r#"<html><body>
            <shreddit-comment thingid="t1_lt20umy" author="a" score="1">
              <div slot="comment"><p>Hi</p></div>
              <a href="/r/camping/comments/1ble2u3/comment/lt20umy/?force-legacy-sct=1" slot="more-comments-permalink">1 more reply</a>
              <faceplate-partial method="post" src="/svc/shreddit/more-comments/camping/t3_1ble2u3?startingDepth=1&amp;commentParentPositions=1">
                <input type="hidden" name="cursor" value="{branch_cursor}">
              </faceplate-partial>
            </shreddit-comment>
            <shreddit-comment thingid="t1_kw6scq8" author="b" score="2">
              <div slot="comment"><p>Deep</p></div>
              <a href="/r/camping/comments/1ble2u3/comment/kw6scq8/?force-legacy-sct=1" slot="more-comments-permalink">1 more reply</a>
            </shreddit-comment>
            <faceplate-partial method="post" src="/svc/shreddit/more-comments/camping/t3_1ble2u3?top-level=1&amp;comments-remaining=10">
              <input type="hidden" name="cursor" value="{top_cursor}">
            </faceplate-partial>
            </body></html>"#
        );
        let mut covered = HashSet::new();
        let wave = plan_wave(
            &html,
            "https://www.reddit.com",
            "camping",
            "1ble2u3",
            &HashSet::new(),
            &mut covered,
            6,
        );
        assert_eq!(wave.len(), 3, "top-level + branch + deep-only link");
        assert!(wave[0].url.contains("top-level=1"), "top-level first");
        assert!(wave[1].url.contains("startingDepth=1"), "branch second");
        assert!(
            wave[2].is_continue && wave[2].url.contains("/comment/kw6scq8/"),
            "deep-only link kept, fallback permalink for lt20umy skipped: {:?}",
            wave.iter().map(|w| &w.url).collect::<Vec<_>>()
        );
        assert!(covered.contains("lt20umy"));
        assert!(!covered.contains("kw6scq8"));

        // Stripping redundant fallback permalink removes only spliced branch's link.
        let mut trimmed = html;
        let spliced: HashSet<String> = ["lt20umy".to_string()].into_iter().collect();
        strip_redundant_permalink_links(&mut trimmed, "camping", "1ble2u3", &spliced);
        assert!(!trimmed.contains("/comment/lt20umy/"));
        assert!(trimmed.contains("/comment/kw6scq8/"));
    }

    #[test]
    fn rate_ledger_allowed_batch_never_dips_below_reserve() {
        let mut ledger = RedditRateLedger::default();
        let t0 = Instant::now();
        ledger.record_response(
            200,
            &[("x-ratelimit-remaining".into(), "13.0".into())],
            false,
            t0,
        );
        // 13 remaining with reserve 10 -> at most 3 concurrent in a wave.
        assert_eq!(ledger.allowed_batch(6, t0), Ok(3));
        ledger.record_response(
            200,
            &[("x-ratelimit-remaining".into(), "10.0".into())],
            false,
            t0,
        );
        assert_eq!(ledger.allowed_batch(6, t0), Err("rate limit reserve"));
    }

    #[test]
    fn expanded_cache_round_trips_zstd_payload_and_bounds_memory() {
        let mut cache = ExpandedCache::default();
        let body = "<shreddit-comment>hello</shreddit-comment>".repeat(50);
        let report = ExpansionReport {
            requests: 4,
            spliced: 4,
            remaining_partials: 0,
            remaining_deep: 0,
            stop_reason: None,
        };
        cache.put("direct|r/test/1".into(), body.as_bytes(), report.clone());
        let (got_body, got_rep) = cache.get("direct|r/test/1").expect("cache hit");
        assert_eq!(got_body, body.as_bytes());
        assert_eq!(got_rep, report);
        assert!(cache.total_bytes < body.len(), "zstd compresses HTML");
    }
}
