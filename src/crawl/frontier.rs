//! URL frontier: normalization, scoping, and the priority
//! queue that decides WHAT to fetch next.
//!
//! Normalization is where crawls live or die: `?utm_source=`
//! copies of every page kill token budgets. We strip tracking
//! params, fragments, and dedup on the canon form.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashSet};

use url::Url;

/// Query keys that never change page content. Stripped so the
/// same page reachable with 50 tracking variants dedups to 1.
const TRACKING_PARAMS: &[&str] = &[
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_term",
    "utm_content",
    "utm_id",
    "utm_reader",
    "utm_viz_id",
    "utm_pubreferrer",
    "utm_swu",
    "fbclid",
    "gclid",
    "gclsrc",
    "dclid",
    "gbraid",
    "wbraid",
    "msclkid",
    "twclid",
    "li_fat_id",
    "mc_cid",
    "mc_eid",
    "iref",
    "ref_src",
    "ref_url",
    "_ga",
    "_gl",
    "_hsenc",
    "_hsmi",
    "hsa_cam",
    "hsa_grp",
    "hsa_mt",
    "hsa_src",
    "hsa_ad",
    "hsa_acc",
    "hsa_net",
    "hsa_ver",
    "hsa_la",
    "hsa_ol",
    "hsa_kw",
    "igshid",
    "si",
    "spm",
    "scm",
    "bbid",
    "ocid",
    "oly_enc_id",
    "oly_anon_id",
    "vero_id",
    "wickedid",
    "wickedsource",
    "wt_mc",
    "yclid",
    "zanpid",
    "guccounter",
];

/// Lowercase schemes allowed in the crawl corpus.
fn web_scheme(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// Canonical scheme for a map entry: a same-host plain-http URL on the
/// default port under an https seed is upgraded to https. A site serves
/// one canonical scheme; a mixed-scheme inventory reads as the site's
/// shape while naming unfetchable twins. Other hosts, explicit
/// non-default ports, and matching schemes are left exactly as
/// authored: the map cannot know another host's truth.
pub fn canonical_scheme(url: &Url, seed: &Url) -> Url {
    let mut u = url.clone();
    let default_http_port = u.port().is_none() || u.port() == Some(80);
    if u.scheme() == "http"
        && seed.scheme() == "https"
        && default_http_port
        && u.host_str() == seed.host_str()
    {
        let _ = u.set_scheme("https");
    }
    u
}

/// Known locale codes that appear as the first path segment on
/// multi-language sites (MDN, Wikipedia, React docs, etc.).
/// When two URLs differ ONLY in this prefix, they are translations
/// of the same content : fetching both wastes crawl budget.
pub(crate) const LOCALE_PREFIXES: &[&str] = &[
    // ISO 639-1 two-letter codes
    "en", "de", "es", "fr", "ja", "ko", "ru", "it", "nl", "pl", "tr", "ar", "hi", "th", "vi", "id",
    "pt", "zh", "cs", "el", "he", "fa", "sv", "da", "fi", "no", "hu", "uk", "ro", "sk", "sl", "bg",
    "hr", "sr", "lt", "lv", "et", "ms", "bn", "ta", "te", "mr", "gu", "kn", "ml", "pa",
    // Common regional variants (BCP-47)
    "en-us", "en-gb", "en-au", "en-ca", "en-in", "en-nz", "en-za", "en-sg", "zh-cn", "zh-tw",
    "zh-hk", "zh-sg", "pt-br", "pt-pt", "fr-ca", "fr-fr", "es-es", "es-mx", "es-ar", "es-co",
    "es-cl", "de-at", "de-ch", "nl-be", "nl-nl", "sv-se", "da-dk", "nn-no", "nb-no", "fi-fi",
    "ru-ru", "pl-pl", "it-it", "tr-tr", "ar-sa", "ar-eg", "ko-kr", "ja-jp", "hi-in", "id-id",
    "vi-vn", "th-th", "ms-my",
];

/// Extract the locale prefix (if any) from a URL path and return
/// the locale-stripped canonical path. Returns (locale, rest).
///   `/en-US/docs/Web/JS`  → ("en-US", "/docs/Web/JS")
///   `/docs/Web/JS`         → (None,     "/docs/Web/JS")
///   `/api/v1`              → (None,     "/api/v1")
pub fn locale_split(path: &str) -> (Option<&str>, &str) {
    let trimmed = path.strip_prefix('/').unwrap_or(path);
    let first = trimmed.split('/').next().unwrap_or("");
    if LOCALE_PREFIXES.contains(&first.to_lowercase().as_str()) {
        let rest = &trimmed[first.len()..];
        (Some(first), rest)
    } else {
        (None, path)
    }
}

/// Locale-canonical key for cross-locale dedup in a crawl from `seed`:
/// the [`normalize`]d URL in its same-site form, with a known locale
/// prefix (see [`locale_split`]) cut from its path. The same-site form
/// drops one leading `www.` from the host, and then applies
/// [`canonical_scheme`] against the seed with its `www.` dropped too.
/// URLs that differ only in the locale prefix or in those twin forms
/// share a key. Any other difference in scheme, host, port, the rest of
/// the path (case kept) or the normalized query keeps two URLs apart.
pub fn locale_canonical(url: &Url, seed: &Url) -> String {
    // The twins folded here are the ones the crawl already treats as
    // one site: `host_matches` ignores a leading `www.` when it scopes
    // a crawl, and `canonical_scheme` names the https form of a
    // same-host plain-http link under an https seed. Pairs the crawl
    // cannot tell are one page (another host's schemes, a non-default
    // port, both schemes under an http seed, path case) stay distinct:
    // a missed merge costs one extra fetch, a wrong merge loses a page.
    let u = canonical_scheme(&without_www(&normalized_url(url)), &without_www(seed));
    let (_, rest) = locale_split(u.path());
    let rest = if rest.is_empty() { "/" } else { rest };
    format!(
        "{}{rest}{}",
        &u[..url::Position::BeforePath],
        &u[url::Position::AfterPath..]
    )
}

/// `url` with one leading `www.` cut from its host; a host that is
/// nothing but `www.` is left as it is.
fn without_www(url: &Url) -> Url {
    let mut u = url.clone();
    if let Some(bare) = url
        .host_str()
        .and_then(|h| h.strip_prefix("www."))
        .filter(|h| !h.is_empty())
    {
        let _ = u.set_host(Some(bare));
    }
    u
}

/// Normalize a URL for frontier dedup.
///
/// - lowercase host, strip default ports
/// - drop fragment (never sent)
/// - strip tracking query params
/// - sort remaining query params for canon
/// - '/' for empty path
/// - trailing-slash collapse on non-root dirs is deliberately
///   NOT done (site-dependent meaning); dedup happens on hit.
pub fn normalize(url: &Url) -> String {
    normalized_url(url).to_string()
}

/// [`normalize`] before serialization.
fn normalized_url(url: &Url) -> Url {
    let mut u = url.clone();
    u.set_fragment(None);
    let host = u.host_str().unwrap_or("").to_lowercase();
    let _ = u.set_host(Some(&host));
    // Explicit default ports normalize away.
    if (u.scheme() == "https" && u.port() == Some(443))
        || (u.scheme() == "http" && u.port() == Some(80))
    {
        let _ = u.set_port(None);
    }
    // Strip tracking params, sort the survivors. query_pairs()
    // DECODES percent-escapes, so the rebuild must RE-encode:
    // joining raw `{k}={v}` turned "?a=1%26b=2" into "?a=1&b=2"
    // (a different resource) and collided distinct URLs in the
    // seen-set, silently dropping pages.
    let pairs: Vec<(String, String)> = u
        .query_pairs()
        .filter(|(k, _)| !TRACKING_PARAMS.contains(&k.to_lowercase().as_str()))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let mut pairs = pairs;
    pairs.sort();
    if pairs.is_empty() {
        u.set_query(None);
    } else {
        let qs = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .finish();
        u.set_query(Some(&qs));
    }
    if u.path().is_empty() {
        u.set_path("/");
    }
    u
}

/// Resolve a possibly-relative link against the page URL.
/// Returns None for non-web schemes (mailto:, tel:, javascript:).
pub fn resolve(base: &Url, link: &str) -> Option<Url> {
    let joined = base.join(link).ok()?;
    if web_scheme(&joined) {
        Some(joined)
    } else {
        None
    }
}

/// One queued URL with its priority metadata.
#[derive(Clone, Debug)]
pub struct Frontier {
    pub url: String,
    pub score: f64,
    pub depth: u32,
    /// Consecutive transient-failure retries already spent.
    /// Network errors and 5xx requeue with this incremented;
    /// walls/404s are permanent skips and never retried.
    pub retries: u8,
    /// The URL that linked to this one (referer chain).
    /// None = seed / typed entry point.
    pub parent: Option<String>,
}

impl PartialEq for Frontier {
    fn eq(&self, other: &Self) -> bool {
        self.url == other.url
    }
}
impl Eq for Frontier {}
impl PartialOrd for Frontier {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Frontier {
    // Max-heap on score.
    fn cmp(&self, other: &Self) -> Ordering {
        self.score
            .partial_cmp(&other.score)
            .unwrap_or(Ordering::Equal)
            .then_with(|| other.depth.cmp(&self.depth))
    }
}

/// Cross-check one URL against include/exclude path globs.
/// `None` patterns = wildcard pass. Globs: `*` = any run.
/// An include pattern ending in `/*` (such as `/docs/*` from [`auto_scope`])
/// also matches the section root itself (`/docs`), so a section seed is never
/// filtered out by its own derived scope.
pub fn scope_allowed(path: &str, include: &[String], exclude: &[String]) -> bool {
    for pat in exclude {
        if glob_match(pat, path) {
            return false;
        }
    }
    if include.is_empty() {
        return true;
    }
    include.iter().any(|p| {
        glob_match(p, path)
            || p.strip_suffix("/*")
                .is_some_and(|prefix| !prefix.is_empty() && path == prefix)
    })
}

/// Glob match: `*` matches any run (including slashes),
/// everything else literal. `/docs/*` matches `/docs/a/b`.
pub fn glob_match(pat: &str, s: &str) -> bool {
    glob_at(pat.as_bytes(), s.as_bytes())
}

/// Iterative last-star matcher: O(n·m) on a non-matching pair. The
/// recursive shape before it tried every split at every `*`, O(n^k)
/// for k stars, and both inputs are attacker-influenced: the
/// pattern is a caller's `include_paths` (a legitimate
/// `/*/docs/*/api/*` has three) and the path is a link the fetched
/// page chose, so one 8 KiB href held the crawl worker for hours.
fn glob_at(p: &[u8], t: &[u8]) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    // The last `*` and the text position it currently covers up to;
    // on a mismatch it eats one more character and we retry.
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, ti));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

/// The crawl frontier: queued URLs with per-URL priority.
/// Entries the queue keeps. One index page can carry 100 000 links,
/// and the fetch body cap is 64 MiB; past this the lowest-scored
/// entries go, and the crawl counts them as filtered out.
pub const MAX_QUEUE: usize = 10_000;

/// How far past the ceiling the heap may grow before one prune
/// brings it back: a prune sorts the heap, so it must not run on
/// every push.
const PRUNE_SLACK: usize = MAX_QUEUE / 4;

pub struct FrontierQueue {
    heap: BinaryHeap<Frontier>,
    seen: HashSet<String>,
    /// Current highest queued score per live queued URL (`O(1)` re-push check +
    /// lazy-deletion tracking so bumping a score never scans or rebuilds the heap).
    queued: std::collections::HashMap<String, f64>,
    /// Entries let go at the ceiling.
    dropped: usize,
    /// crawl-shape: pop a reader-like jitter inside the
    /// head window instead of always the exact top, so repeated
    /// crawls of the same site do not replay an identical,
    /// score-eager fetch order to server logs. Ordering only.
    shaper: bool,
    /// xorshift64 state for the hop; a deliberate non-zero seed.
    rng: u64,
}

impl Default for FrontierQueue {
    fn default() -> Self {
        Self::new()
    }
}
impl FrontierQueue {
    pub fn new() -> Self {
        Self {
            heap: BinaryHeap::new(),
            seen: HashSet::new(),
            queued: std::collections::HashMap::new(),
            dropped: 0,
            shaper: false,
            rng: 0x9e3779b97f4a7c15,
        }
    }

    /// Construct a shaped frontier (reader-like pop jitter, default) or an unshaped one. The
    /// unshaped (classic) heap behavior comes back when callers pass false - which is what
    /// DONSETCH_NO_CRAWL_SHAPE does - and for tests that need deterministic score ordering.
    /// The seed may be zero: xorshift non-zeroes it before use.
    pub fn with_shaper(shaper_enabled: bool, seed: u64) -> Self {
        Self {
            heap: BinaryHeap::new(),
            seen: HashSet::new(),
            queued: std::collections::HashMap::new(),
            dropped: 0,
            shaper: shaper_enabled,
            rng: seed,
        }
    }

    /// Push a URL if its normalized form is new.
    pub fn push(&mut self, url: Url, score: f64, depth: u32) -> bool {
        self.push_with_parent(url, score, depth, None)
    }

    /// Push a URL with a referer parent (the page that linked to it).
    ///
    /// A re-push of an already-seen URL normally dedups. When the URL
    /// is still queued under a LOWER score, the new score RAISES the
    /// entry instead: the sitemap flood queues a whole section at
    /// recency scores before any page is read, and the seed page's
    /// own links must be able to lift their targets above it (V10).
    /// Fetched or pruned-away URLs stay seen and are never requeued.
    pub fn push_with_parent(
        &mut self,
        url: Url,
        score: f64,
        depth: u32,
        parent: Option<String>,
    ) -> bool {
        let key = normalize(&url);
        if !self.seen.insert(key.clone()) {
            let Some(&cur) = self.queued.get(&key) else {
                return false;
            };
            if score <= cur {
                return false;
            }
            self.queued.insert(key.clone(), score);
            self.heap.push(Frontier {
                url: key,
                score,
                depth,
                retries: 0,
                parent,
            });
            self.prune_over(MAX_QUEUE + PRUNE_SLACK);
            return true;
        }
        self.queued.insert(key.clone(), score);
        self.heap.push(Frontier {
            url: key,
            score,
            depth,
            retries: 0,
            parent,
        });
        self.prune_over(MAX_QUEUE + PRUNE_SLACK);
        true
    }

    /// Entries let go at the ceiling since the queue was made.
    pub fn dropped(&self) -> usize {
        self.dropped
    }

    /// Past `limit`, keep the best MAX_QUEUE live entries. Pushes allow the slack
    /// so this sorts rarely; a snapshot trims to the ceiling itself.
    /// The dropped URLs stay in `seen`: a page that links to them
    /// again does not get them back.
    fn prune_over(&mut self, limit: usize) {
        if self.heap.len() <= limit {
            return;
        }
        let raw = std::mem::take(&mut self.heap).into_sorted_vec();
        // Discard lazy-deleted duplicates first (keep the highest-scored entry per URL).
        let mut live: Vec<Frontier> = Vec::with_capacity(self.queued.len());
        let mut kept_urls: HashSet<String> = HashSet::with_capacity(self.queued.len());
        for f in raw.into_iter().rev() {
            if self
                .queued
                .get(&f.url)
                .is_some_and(|&best| best.to_bits() == f.score.to_bits())
                && kept_urls.insert(f.url.clone())
            {
                live.push(f);
            }
        }
        // `live` is descending (best first). Drop anything past MAX_QUEUE.
        if live.len() > MAX_QUEUE {
            for dropped in live.drain(MAX_QUEUE..) {
                self.queued.remove(&dropped.url);
                self.dropped += 1;
            }
        }
        self.heap = live.into_iter().collect();
    }

    /// Requeue a popped item (e.g. host boxed, try later).
    /// NOT dedup'd : the seen-set already knows it.
    pub fn requeue(&mut self, f: Frontier) {
        self.queued.insert(f.url.clone(), f.score);
        self.heap.push(f);
    }

    /// Restore the seen-set from a resume state (run-1 fetches
    /// must not refetch in run 2).
    pub fn restore_seen(&mut self, urls: Vec<String>) {
        for u in urls {
            self.seen.insert(u);
        }
    }

    /// Push an entry the seen-set already recorded (resume).
    pub fn push_to_heap(
        &mut self,
        url: String,
        score: f64,
        depth: u32,
        retries: u8,
        parent: Option<String>,
    ) {
        self.queued.insert(url.clone(), score);
        self.heap.push(Frontier {
            url,
            score,
            depth,
            retries,
            parent,
        });
    }

    /// Full seen-set snapshot for resume persistence.
    pub fn seen_snapshot(&self) -> Vec<String> {
        self.seen.iter().cloned().collect()
    }

    fn pop_live(&mut self) -> Option<Frontier> {
        while let Some(f) = self.heap.pop() {
            if self
                .queued
                .get(&f.url)
                .is_some_and(|&best| best.to_bits() == f.score.to_bits())
            {
                self.queued.remove(&f.url);
                return Some(f);
            }
        }
        None
    }

    pub fn pop(&mut self) -> Option<Frontier> {
        if !self.shaper || self.queued.len() < 2 {
            return self.pop_live();
        }
        // Take a small head window, pick with weights decaying head-first
        // (top twice more likely than second, halving down), put the
        // un-picked back. Every promised item still gets fetched; only
        // the order changes.
        const WINDOW: usize = 4;
        const WEIGHTS: [u32; WINDOW] = [8, 4, 2, 1];
        let take = WINDOW.min(self.queued.len());
        let mut head: Vec<Frontier> = (0..take).filter_map(|_| self.pop_live()).collect();
        if head.is_empty() {
            return None;
        }
        let take = head.len();
        let pick = {
            let mut x = self.rng;
            if x == 0 {
                x = 0x9e3779b97f4a7c15;
            }
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.rng = x;
            let total: u32 = WEIGHTS[..take].iter().sum();
            let mut r = (x % (total as u64)) as u32;
            let mut idx = take - 1;
            for (i, w) in WEIGHTS[..take].iter().enumerate() {
                if r < *w {
                    idx = i;
                    break;
                }
                r -= *w;
            }
            idx
        };
        let chosen = head.swap_remove(pick);
        for f in head {
            self.queued.insert(f.url.clone(), f.score);
            self.heap.push(f);
        }
        Some(chosen)
    }

    /// Snapshot all queued entries (url, score, depth, retries,
    /// parent) for a resume token. Does not drain : the seen-set
    /// survives.
    pub fn snapshot_entries(&mut self) -> Vec<(String, f64, u32, u8, Option<String>)> {
        self.prune_over(MAX_QUEUE);
        let mut seen_snap = HashSet::with_capacity(self.queued.len());
        self.heap
            .iter()
            .filter(|f| {
                self.queued
                    .get(&f.url)
                    .is_some_and(|&best| best.to_bits() == f.score.to_bits())
                    && seen_snap.insert(f.url.as_str())
            })
            .map(|f| (f.url.clone(), f.score, f.depth, f.retries, f.parent.clone()))
            .collect()
    }

    pub fn len(&self) -> usize {
        self.queued.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queued.is_empty()
    }

    /// Insert `key` into the seen set without touching the queue; true
    /// when the key was new. `key` must be in `normalize` form, the
    /// key `push_with_parent` dedups on. Unlike `mark_seen`, a key that
    /// is already queued stays queued.
    pub fn insert_seen(&mut self, key: String) -> bool {
        self.seen.insert(key)
    }

    /// True when `key` (in `normalize` form) is in the seen set, the
    /// set `push_with_parent` dedups on.
    pub fn is_seen(&self, key: &str) -> bool {
        self.seen.contains(key)
    }

    /// Mark a URL as seen and remove its pending alias. Used for
    /// canonical URL resolution: when a page declares a
    /// canonical URL different from its fetched URL, the
    /// canonical form is marked seen to prevent a separate
    /// fetch of the same content under a different URL.
    pub fn mark_seen(&mut self, url: String) {
        // A new key cannot already be queued. Scan only known aliases.
        if !self.seen.insert(url.clone()) {
            self.heap.retain(|item| item.url != url);
        }
    }
}

/// Auto-derive a path scope from the seed URL's path. When
/// `include_paths` is empty, this provides a default scope that
/// keeps the crawl within the seed's section of the site.
///
/// Algorithm: the seed URL's path defines the scope boundary.
/// - Path ending with `/` (directory): use full path as prefix.
///   `/tokio/latest/tokio/` -> `/tokio/latest/tokio/*`
/// - Path not ending with `/` (page): use parent directory.
///   `/tokio-rs/tokio/wiki` -> `/tokio-rs/tokio/*`
/// - Single-segment path (e.g. `/tokio`): scope to that segment.
///   `/tokio` -> `/tokio/*` (NOT None : multi-tenant hosts like
///   docs.rs, crates.io, npmjs.com have each crate/package as
///   a top-level segment; returning None crawls the entire site).
/// - Root path `/`: no scope (crawl the whole host).
pub fn auto_scope(seed_path: &str) -> Option<String> {
    let path = if seed_path.starts_with('/') {
        seed_path.to_string()
    } else {
        format!("/{seed_path}")
    };

    if path == "/" || path.is_empty() {
        return None;
    }

    // Directory path: full path as prefix.
    if path.ends_with('/') {
        if path == "/" {
            return None;
        }
        return Some(format!("{path}*"));
    }

    // Page path: use parent directory.
    let prefix = match path.rfind('/') {
        Some(0) => {
            // A root-level FILE (`/p0.html`, `/index.php`) is a
            // page whose section is the host: scoping it to
            // `/p0.html/*` filtered every sibling link and the
            // crawl ended empty, marked complete (#249).
            if looks_like_file(&path[1..]) {
                return None;
            }
            // Single-segment path like `/tokio` : scope to
            // `/tokio/*` instead of returning None. This is
            // critical for multi-tenant hosts (docs.rs,
            // crates.io, npmjs.com) where each top-level segment
            // is a different project.
            return Some(format!("{path}/*"));
        }
        Some(i) => path[..i + 1].to_string(),
        None => return None,
    };

    if prefix == "/" || prefix.is_empty() {
        return None;
    }

    Some(format!("{prefix}*"))
}

/// Derive the default scope for a crawl from both the caller's requested seed
/// URL and the post-redirect resolved seed URL.
///
/// When the caller explicitly requested the site root (`https://docs.site/`),
/// an HTTP redirect to a landing page (`/introduction`, `/getting-started`)
/// must NOT narrow scope to `/introduction/*` and discard the rest of the site.
pub fn auto_scope_for_seed(requested_seed: &str, resolved_seed: &Url) -> Option<String> {
    if let Ok(req) = Url::parse(requested_seed) {
        let p = req.path();
        if p.is_empty() || p == "/" {
            return None;
        }
    }
    auto_scope(resolved_seed.path())
}

/// `index.html`, `about.php`, `README.md`: a short alphabetic
/// extension marks a page, not a section. `v1.2` (digit
/// extension) and `tokio` (none) stay sections.
fn looks_like_file(segment: &str) -> bool {
    let Some((stem, ext)) = segment.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && (1..=5).contains(&ext.len())
        && ext.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && ext.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Common non-content path patterns. Safety net merged with
/// user exclude_paths. Auto-scope + focus filtering handle
/// most cases; these catch the obvious junk.
const JUNK_PATHS: &[&str] = &[
    "/login*",
    "/signin*",
    "/signup*",
    "/register*",
    "/auth*",
    "/oauth*",
    "/account*",
    "/settings*",
    "/cart*",
    "/checkout*",
    "/favicon*",
];

/// Build the effective exclude list: user excludes + default junk.
pub fn effective_excludes(user: &[String]) -> Vec<String> {
    let mut out: Vec<String> = user.to_vec();
    for j in JUNK_PATHS {
        if !out.iter().any(|u| u == j) {
            out.push(j.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stealth_v3_observed_final_url_removes_only_its_queued_alias() {
        let mut queue = FrontierQueue::new();
        let final_url = Url::parse("https://ex.com/allowed/final").unwrap();
        let other = Url::parse("https://ex.com/allowed/next").unwrap();
        assert!(queue.push(final_url.clone(), 10.0, 1));
        assert!(queue.push(other.clone(), 5.0, 1));
        queue.mark_seen(normalize(&final_url));
        assert_eq!(queue.pop().unwrap().url, normalize(&other));
        assert!(queue.pop().is_none());
        assert!(!queue.push(final_url, 10.0, 1));
    }

    // One index page can carry 100 000 links; each became a heap
    // entry, and the whole heap was copied into every tool response
    // and the resume token. The queue keeps the best MAX_QUEUE and
    // counts what it let go.
    #[test]
    fn the_queue_keeps_the_best_entries_past_its_ceiling() {
        let mut q = FrontierQueue::new();
        let n = MAX_QUEUE * 3;
        for i in 0..n {
            let url = Url::parse(&format!("https://ex.com/p/{i}")).unwrap();
            // Score rises with i: the last MAX_QUEUE pushed are the best.
            q.push(url, i as f64, 1);
        }
        let snapshot = q.snapshot_entries().len();
        assert!(
            snapshot <= MAX_QUEUE,
            "the queue holds {snapshot} entries over its ceiling of {MAX_QUEUE}"
        );
        assert_eq!(q.dropped() + q.len(), n, "every push is kept or counted");
        let mut lowest = f64::MAX;
        while let Some(f) = q.pop() {
            lowest = lowest.min(f.score);
        }
        assert!(
            lowest >= (n - MAX_QUEUE) as f64,
            "a kept entry scored {lowest}, below the best {MAX_QUEUE}"
        );
    }

    #[test]
    fn normalize_strips_tracking() {
        let a = Url::parse("https://ex.com/page?utm_source=x&utm_medium=y&id=1").unwrap();
        let b = Url::parse("https://ex.com/page?id=1&fbclid=zzz").unwrap();
        assert_eq!(normalize(&a), normalize(&b));
    }

    #[test]
    fn normalize_strips_fragment_and_case() {
        let a = Url::parse("https://Ex.Com/Path#sec").unwrap();
        let b = Url::parse("https://ex.com/Path").unwrap();
        assert_eq!(normalize(&a), normalize(&b));
    }

    #[test]
    fn normalize_sorts_query() {
        let a = Url::parse("https://ex.com/p?b=2&a=1").unwrap();
        let b = Url::parse("https://ex.com/p?a=1&b=2").unwrap();
        assert_eq!(normalize(&a), normalize(&b));
    }

    #[test]
    fn normalize_default_port() {
        let a = Url::parse("https://ex.com:443/x").unwrap();
        let b = Url::parse("https://ex.com/x").unwrap();
        assert_eq!(normalize(&a), normalize(&b));
    }

    #[test]
    fn resolve_web_only() {
        let base = Url::parse("https://ex.com/a").unwrap();
        assert!(resolve(&base, "mailto:a@b.c").is_none());
        assert!(resolve(&base, "javascript:void(0)").is_none());
        assert!(resolve(&base, "/b").is_some());
    }

    #[test]
    fn glob_basics() {
        assert!(glob_match("/docs/*", "/docs/a/b"));
        assert!(!glob_match("/docs/*", "/blog/a"));
        assert!(glob_match("*", ""));
        assert!(glob_match("*/x", "a/b/x"));
        assert!(!glob_match("*/x", "a/b/y"));
        assert!(glob_match("", ""));
        assert!(!glob_match("", "a"));
        assert!(!glob_match("a", ""));
        assert!(glob_match("a**b", "ab"));
        assert!(glob_match("/*/docs/*/api/*", "/v1/docs/x/api/y"));
        assert!(!glob_match("/*/docs/*/api/*", "/v1/docs/x/apix/y"));
        assert!(glob_match("*a*b*c", "xxaxxbxxc"));
        assert!(!glob_match("*a*b*c", "xxaxxbxx"));
    }

    // Both inputs are attacker-influenced: a caller's multi-star
    // include pattern against a link path the page chose must not
    // take exponential time on a mismatch.
    #[test]
    fn glob_match_is_polynomial_on_a_hostile_pair() {
        let pat = format!("/{}b", "*a".repeat(30));
        let path = format!("/{}", "a".repeat(3000));
        let started = std::time::Instant::now();
        assert!(!glob_match(&pat, &path));
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "{:?}",
            started.elapsed()
        );
        // The documented three-star shape against an 8 KiB href.
        let path = format!("/v1/docs/{}/apix/y", "x".repeat(8000));
        let started = std::time::Instant::now();
        assert!(!glob_match("/*/docs/*/api/*", &path));
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
    }

    #[test]
    fn scope_include_exclude() {
        let inc = vec!["/docs/*".to_string()];
        let exc = vec!["*/admin*".to_string()];
        assert!(scope_allowed("/docs/guide", &inc, &exc));
        assert!(!scope_allowed("/other", &inc, &exc));
        assert!(!scope_allowed("/docs/admin/x", &inc, &exc));
        assert!(scope_allowed("/anything", &[], &[]));
    }

    #[test]
    fn queue_dedups() {
        let mut q = FrontierQueue::new();
        let u1 = Url::parse("https://ex.com/a?utm_source=x").unwrap();
        let u2 = Url::parse("https://ex.com/a?fbclid=y").unwrap();
        assert!(q.push(u1, 1.0, 0));
        assert!(!q.push(u2, 1.0, 0));
        assert_eq!(q.len(), 1);
    }

    #[test]
    fn queue_pops_max_score_first() {
        let mut q = FrontierQueue::new();
        let u1 = Url::parse("https://ex.com/a").unwrap();
        let u2 = Url::parse("https://ex.com/b").unwrap();
        q.push(u1, 1.0, 0);
        q.push(u2, 5.0, 0);
        assert!(q.pop().unwrap().url.ends_with("/b"));
    }

    // V10: the sitemap may queue a URL before the page that links to
    // it is read; a later, higher-scored re-push must RAISE the
    // queued entry, not be swallowed by the seen-set. Fetched or
    // dropped URLs must stay gone.
    #[test]
    fn a_higher_score_reraises_a_queued_entry() {
        let mut q = FrontierQueue::new();
        let u = Url::parse("https://ex.com/topic").unwrap();
        let other = Url::parse("https://ex.com/other").unwrap();
        // Sitemap-style push, then a better link re-pushes the same URL.
        assert!(q.push(u.clone(), -0.75, 1));
        assert!(q.push(other.clone(), 0.5, 1));
        assert!(q.push_with_parent(u.clone(), 0.75, 1, Some("https://ex.com/seed".into())));
        let first = q.pop().unwrap();
        assert_eq!(first.url, normalize(&u));
        assert_eq!(first.score, 0.75);
        assert_eq!(first.parent.as_deref(), Some("https://ex.com/seed"));
        // A lower re-push never lowers a queued entry.
        let mut q2 = FrontierQueue::new();
        assert!(q2.push(u.clone(), 0.75, 1));
        assert!(!q2.push(u.clone(), -0.75, 1));
        // Once popped (fetched), a re-push stays dropped.
        assert_eq!(q2.pop().unwrap().url, normalize(&u));
        assert!(!q2.push(u.clone(), 5.0, 1));
        assert!(q2.pop().is_none());
    }

    fn seed_urls(n: usize) -> Vec<(Url, f64)> {
        (0..n)
            .map(|i| {
                (
                    Url::parse(&format!("https://ex.com/p{i}")).unwrap(),
                    10.0 - i as f64,
                )
            })
            .collect()
    }

    #[test]
    fn shaper_is_deterministic_per_seed() {
        // Same pushed list + same seed = same traversal order.
        let urls = seed_urls(6);
        let mut qa = FrontierQueue::with_shaper(true, 0x5eed);
        let mut qb = FrontierQueue::with_shaper(true, 0x5eed);
        for (u, s) in &urls {
            qa.push(u.clone(), *s, 0);
            qb.push(u.clone(), *s, 0);
        }
        for _ in 0..6 {
            assert_eq!(qa.pop().unwrap().url, qb.pop().unwrap().url);
        }
        assert!(qa.pop().is_none());
    }

    #[test]
    fn shape_kill_switch_path_matches_score_order() {
        // Explicit kill switch == shaper off == classic heap order.
        let urls = seed_urls(6);
        let mut q = FrontierQueue::with_shaper(false, 0x5eed);
        for (u, s) in &urls {
            q.push(u.clone(), *s, 0);
        }
        for i in 0..6 {
            assert!(
                q.pop().unwrap().url.ends_with(&format!("/p{i}")),
                "unshaped pop {i}"
            );
        }
    }

    #[test]
    fn shaper_is_reader_biased_not_uniform() {
        // The head window reordering is not a lottery: the exact top
        // element is still picked a majority of the time across seeds.
        // (Weights: 8/4/2/1 over the window.)
        let urls = seed_urls(4);
        let mut top = 0;
        let mut second = 0;
        for b in 1u64..41 {
            let mut q = FrontierQueue::with_shaper(true, b * 0x9e37);
            for (u, s) in &urls {
                q.push(u.clone(), *s, 0);
            }
            let got = q.pop().unwrap().url.to_string();
            if got.ends_with("/p0") {
                top += 1;
            } else if got.ends_with("/p1") {
                second += 1;
            }
        }
        assert!(top > second + 4, "top {top} vs second {second}");
    }

    #[test]
    fn shaper_never_loses_items() {
        // Requeue mechanics: every pushed URL still comes out exactly once.
        let urls = seed_urls(9);
        let mut q = FrontierQueue::with_shaper(true, 0x123456789);
        for (u, s) in &urls {
            q.push(u.clone(), *s, 0);
        }
        let mut got = Vec::new();
        while let Some(f) = q.pop() {
            got.push(f.url.to_string());
        }
        assert_eq!(got.len(), 9);
        let mut sorted = got.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), 9);
    }

    #[test]
    fn locale_split_detects_known_locale() {
        assert_eq!(
            locale_split("/en-US/docs/Web/JS"),
            (Some("en-US"), "/docs/Web/JS")
        );
        assert_eq!(
            locale_split("/de/docs/Web/JS"),
            (Some("de"), "/docs/Web/JS")
        );
        assert_eq!(
            locale_split("/zh-CN/docs/Web/JS"),
            (Some("zh-CN"), "/docs/Web/JS")
        );
    }

    #[test]
    fn locale_split_none_for_non_locale() {
        assert_eq!(locale_split("/api/v1/users"), (None, "/api/v1/users"));
        assert_eq!(locale_split("/docs/guide"), (None, "/docs/guide"));
        assert_eq!(locale_split("/"), (None, "/"));
    }

    fn lkey(s: &str) -> String {
        lkey_from(s, "https://ex.com/")
    }

    fn lkey_from(s: &str, seed: &str) -> String {
        locale_canonical(&Url::parse(s).unwrap(), &Url::parse(seed).unwrap())
    }

    #[test]
    fn locale_canonical_strips_locale_prefix() {
        assert_eq!(
            lkey("https://ex.com/en-US/docs/Web/JS"),
            "https://ex.com/docs/Web/JS"
        );
        assert_eq!(
            lkey("https://ex.com/de/docs/Web/JS"),
            "https://ex.com/docs/Web/JS"
        );
        assert_eq!(
            lkey("https://ex.com/docs/Web/JS"),
            "https://ex.com/docs/Web/JS"
        );
        assert_eq!(lkey("https://ex.com/api/v1"), "https://ex.com/api/v1");
    }

    #[test]
    fn locale_canonical_makes_translations_dedup() {
        let en = lkey("https://ex.com/en-US/docs/Web/JavaScript/Array/map");
        let de = lkey("https://ex.com/de/docs/Web/JavaScript/Array/map");
        let fr = lkey("https://ex.com/fr/docs/Web/JavaScript/Array/map");
        assert_eq!(en, de);
        assert_eq!(en, fr);
        // The query and tracking params go through `normalize`.
        assert_eq!(
            lkey("https://ex.com/en/x?b=2&a=1&utm_source=feed"),
            lkey("https://ex.com/de/x?a=1&b=2#top")
        );
    }

    // Only a locale prefix or a same-site twin form may merge two URLs.
    // A different query, host, port or path case is a different page,
    // with or without a locale prefix, and so are both schemes of a
    // host the seed gives no https evidence for.
    #[test]
    fn locale_canonical_keeps_distinct_pages_apart() {
        for (a, b) in [
            ("https://ex.com/topic?id=1", "https://ex.com/topic?id=2"),
            ("https://ex.com/list", "https://ex.com/list?page=2"),
            ("https://a.example/", "https://b.example/"),
            ("https://ex.com/about", "https://ex.com:8443/about"),
            ("http://ex.com:8080/about", "https://ex.com:8080/about"),
            ("http://other.example/about", "https://other.example/about"),
            ("https://ex.com/about", "https://sub.ex.com/about"),
            ("https://ex.com/about", "https://www2.ex.com/about"),
            ("https://ex.com/Wiki/Apple", "https://ex.com/wiki/apple"),
            ("https://ex.com/de/x?id=1", "https://ex.com/en/x?id=2"),
            ("https://a.example/de/x", "https://b.example/en/x"),
        ] {
            assert_ne!(lkey(a), lkey(b), "{a} vs {b}");
        }
        // An http seed is no evidence that the site serves https.
        assert_ne!(
            lkey_from("http://ex.com/about", "http://ex.com/"),
            lkey_from("https://ex.com/about", "http://ex.com/")
        );
    }

    // Same-site twins share a key: a leading `www.` on either the URL
    // or the seed, and a same-host plain-http URL on the default port
    // under an https seed. The locale cut applies on top.
    #[test]
    fn locale_canonical_merges_same_site_twins() {
        for seed in ["https://ex.com/", "https://www.ex.com/docs/"] {
            let key = lkey_from("https://ex.com/a?id=1", seed);
            assert_eq!(key, "https://ex.com/a?id=1", "seed {seed}");
            for twin in [
                "https://www.ex.com/a?id=1",
                "http://ex.com/a?id=1",
                "http://www.ex.com:80/a?id=1",
                "https://WWW.EX.COM/de/a?id=1",
            ] {
                assert_eq!(lkey_from(twin, seed), key, "{twin} under seed {seed}");
            }
        }
        // The www fold does not depend on the seed: another host's www
        // twin folds the same way.
        assert_eq!(
            lkey("https://www.other.example/a"),
            lkey("https://other.example/a")
        );
    }

    #[test]
    fn auto_scope_directory_path() {
        assert_eq!(
            auto_scope("/tokio/latest/tokio/"),
            Some("/tokio/latest/tokio/*".into())
        );
        assert_eq!(auto_scope("/3/tutorial/"), Some("/3/tutorial/*".into()));
    }

    #[test]
    fn auto_scope_page_path_uses_parent() {
        assert_eq!(
            auto_scope("/tokio-rs/tokio/wiki"),
            Some("/tokio-rs/tokio/*".into())
        );
        assert_eq!(auto_scope("/docs/payments"), Some("/docs/*".into()));
    }

    // #249: a page at the host root is not a project section.
    // `/p0.html/*` matched nothing, so a crawl seeded on such a
    // page filtered every sibling and returned empty.
    #[test]
    fn auto_scope_root_level_file_is_whole_host() {
        assert_eq!(auto_scope("/p0.html"), None);
        assert_eq!(auto_scope("/index.php"), None);
        assert_eq!(auto_scope("/README.md"), None);
        // Section-like single segments keep the multi-tenant rule.
        assert_eq!(auto_scope("/tokio"), Some("/tokio/*".into()));
        assert_eq!(auto_scope("/v1.2"), Some("/v1.2/*".into()));
        assert_eq!(auto_scope("/.well-known"), Some("/.well-known/*".into()));
        // Deeper files already used the parent directory.
        assert_eq!(auto_scope("/docs/p0.html"), Some("/docs/*".into()));
    }

    #[test]
    fn auto_scope_root_is_none() {
        assert_eq!(auto_scope("/"), None);
        assert_eq!(auto_scope(""), None);
    }

    #[test]
    fn auto_scope_single_segment_is_scope() {
        // /tokio on docs.rs -> /tokio/* (NOT None : multi-tenant host)
        assert_eq!(auto_scope("/tokio"), Some("/tokio/*".into()));
        assert_eq!(auto_scope("/learn"), Some("/learn/*".into()));
        assert_eq!(auto_scope("/blog"), Some("/blog/*".into()));
    }

    #[test]
    fn effective_excludes_merges_junk() {
        let user = vec!["/api/*".to_string()];
        let eff = effective_excludes(&user);
        assert!(eff.contains(&"/api/*".to_string()));
        assert!(eff.contains(&"/login*".to_string()));
        assert!(eff.contains(&"/cart*".to_string()));
    }

    // The crawl's rules check records a denied URL once by inserting its
    // key here. The insert must report a repeat, keep an already-queued
    // entry (unlike mark_seen), and block a later push of the same URL.
    #[test]
    fn insert_seen_reports_new_keys_and_leaves_the_queue_alone() {
        let mut q = FrontierQueue::new();
        let denied: Url = "https://blocked.example/a#frag".parse().unwrap();
        assert!(q.insert_seen(normalize(&denied)), "first insert is new");
        assert!(!q.insert_seen(normalize(&denied)), "a repeat is not new");
        assert!(q.is_empty(), "insert_seen never queues");
        assert!(
            !q.push(denied, 5.0, 1),
            "a key already seen is never queued afterwards"
        );
        assert!(q.is_empty());

        // Negative: a queued entry survives insert_seen of its own key.
        let queued: Url = "https://ex.com/a".parse().unwrap();
        assert!(q.push(queued.clone(), 1.0, 1));
        assert!(!q.insert_seen(normalize(&queued)));
        assert_eq!(q.len(), 1, "the queued entry stays queued");
        assert_eq!(q.pop().map(|f| f.url), Some(normalize(&queued)));
    }

    #[test]
    fn canonical_scheme_upgrades_same_host_default_http_only() {
        let seed: Url = "https://ex.com/docs/".parse().unwrap();
        let up = |s: &str| canonical_scheme(&s.parse().unwrap(), &seed).to_string();
        assert_eq!(up("http://ex.com/a?b=1"), "https://ex.com/a?b=1");
        // Other host: untouched.
        assert_eq!(up("http://other.com/a"), "http://other.com/a");
        // Explicit non-default port: untouched (https may not exist there).
        assert_eq!(up("http://ex.com:8000/a"), "http://ex.com:8000/a");
        // Explicit default port: parse normalizes it, then upgrade.
        assert_eq!(up("http://ex.com:80/a"), "https://ex.com/a");
        // Already https: untouched.
        assert_eq!(up("https://ex.com/a"), "https://ex.com/a");
        // An http seed gives no scheme evidence: untouched.
        let http_seed: Url = "http://ex.com/".parse().unwrap();
        assert_eq!(
            canonical_scheme(&"https://ex.com/a".parse().unwrap(), &http_seed).to_string(),
            "https://ex.com/a"
        );
    }

    #[test]
    fn root_seed_redirect_keeps_whole_site_scope_and_section_root_matches_include() {
        let resolved: Url = "https://docs.example.dev/introduction".parse().unwrap();
        assert_eq!(
            auto_scope_for_seed("https://docs.example.dev", &resolved),
            None,
            "root seed redirecting to /introduction must not drop the rest of the site"
        );
        assert_eq!(
            auto_scope_for_seed("https://docs.example.dev/", &resolved),
            None
        );
        // Negative: an explicit non-root section seed still derives its section scope.
        assert_eq!(
            auto_scope_for_seed(
                "https://docs.rs/tokio",
                &"https://docs.rs/tokio".parse().unwrap()
            ),
            Some("/tokio/*".into())
        );

        let inc = vec!["/introduction/*".to_string()];
        assert!(
            scope_allowed("/introduction", &inc, &[]),
            "section root must match its own /* include glob"
        );
        assert!(scope_allowed("/introduction/setup", &inc, &[]));
        // Negative: sibling path sharing only a string prefix must not match.
        assert!(!scope_allowed("/introduction-other", &inc, &[]));
    }
}
