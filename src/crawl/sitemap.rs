//! Sitemap + robots.txt discovery engine.
//!
//! Phase-1 of the two-phase crawl surface: read the site's
//! published URL inventory BEFORE crawling. A 10K-page site
//! costs 2 requests here (robots.txt + sitemap index) instead of
//! 10K. Streaming byte-scanners : no DOM, tolerant of the
//! malformed XML sitemaps actually ship.

use super::PageFetcher;
use std::sync::Arc;

/// robots.txt: sitemap directives + `*` Disallow rules.
/// We obey robots by default : it is both polite AND the
/// fastest signal of what the site WANTS crawled (`Allow`
/// paths + sitemap lists).
#[derive(Default, Debug, Clone)]
pub struct Robots {
    pub sitemaps: Vec<String>,
    /// `Disallow:` rules of the groups that name `*` or donsetch (in a
    /// file with no user-agent line, every non-empty `Disallow:` line),
    /// with every octet outside ASCII percent-encoded and the hex
    /// digits of every `%xx` escape in upper case (RFC 9309 §2.2.2).
    /// Longest-match wins.
    pub disallow: Vec<String>,
    /// `Allow:` rules of the same groups, in the same form (override
    /// Disallow on longest match).
    pub allow: Vec<String>,
    /// Site-declared request delay seconds, if any: finite,
    /// non-negative, at most [`MAX_CRAWL_DELAY_SECS`].
    pub crawl_delay: Option<f64>,
    /// True when the file could not be read (RFC 9309
    /// "unreachable") and these rules are the complete disallow that
    /// stands in for it, rather than rules the origin published.
    pub unreachable: bool,
}

/// Longest `Crawl-delay` honoured. A page a minute is already a
/// crawl that only the deadline ends; `86400` (real sites ship
/// it) would be a day between pages, and `inf`/`1e300` parse as
/// valid f64 but panic in `Duration::from_secs_f64`.
pub const MAX_CRAWL_DELAY_SECS: f64 = 60.0;

impl Robots {
    /// `Disallow: /` for every agent: what a reachable file that
    /// closes the whole site would say. RFC 9309 §2.3.1.4: a
    /// robots.txt that cannot be reached ("unreachable") means the
    /// crawler must assume it may access no resource.
    pub fn disallow_all() -> Self {
        Self {
            disallow: vec!["/".into()],
            ..Self::default()
        }
    }

    /// The rules of every group that names `*` or donsetch, and the
    /// file's `Sitemap:` lines. A file with no user-agent line has its
    /// `Disallow:` lines read as one `*` group. A leading UTF-8
    /// byte-order mark is skipped.
    pub fn parse(body: &str, base_origin: &str) -> Self {
        // Left in place, a BOM glues onto the first key and hides the
        // first user-agent line. Google's open-source parser skips it
        // too (robots.cc, RobotsTxtParser::Parse).
        let body = body.strip_prefix('\u{feff}').unwrap_or(body);
        let mut r = Robots::default();
        // RFC 9309 §2.1: a group is one or more user-agent lines
        // followed by rules, and a user-agent line after a rule starts
        // the next group. The user-agent lines before the first rule
        // all name one group, so membership accumulates over them.
        // Crawl-delay and Sitemap are not rules and end nothing
        // (§2.2.4: other records must not terminate a group).
        let mut in_star_group = false;
        let mut group_has_rules = false;
        let mut seen_any_group = false;
        for raw in body.lines() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let Some((k, v)) = line.split_once(':') else {
                continue;
            };
            let k = k.trim().to_lowercase();
            let v = v.trim();
            match k.as_str() {
                "user-agent" => {
                    if group_has_rules {
                        in_star_group = false;
                        group_has_rules = false;
                    }
                    // Track only `*` groups (and exact us if we had a
                    // UA string; we act as a generic crawler).
                    in_star_group |= v == "*" || v.to_lowercase().contains("donsetch");
                    seen_any_group = true;
                }
                "disallow" | "allow" => {
                    group_has_rules = true;
                    if in_star_group && !v.is_empty() {
                        let rules = if k == "allow" {
                            &mut r.allow
                        } else {
                            &mut r.disallow
                        };
                        rules.push(canonical_octets(v).into_owned());
                    }
                }
                "crawl-delay" if in_star_group => {
                    if let Some(d) = v
                        .parse::<f64>()
                        .ok()
                        .filter(|d| d.is_finite() && *d >= 0.0)
                        .map(|d| d.min(MAX_CRAWL_DELAY_SECS))
                    {
                        r.crawl_delay = Some(d);
                    }
                }
                "sitemap" => {
                    // Sitemap directives apply outside groups. A
                    // root-relative one resolves against the origin
                    // the robots.txt itself came from, scheme and
                    // port included.
                    if v.starts_with("http://") || v.starts_with("https://") {
                        r.sitemaps.push(v.to_string());
                    } else if v.starts_with('/') {
                        r.sitemaps.push(format!("{base_origin}{v}"));
                    }
                }
                _ => {}
            }
        }
        // Some sites emit rules with NO user-agent group; treat as
        // implicit `*` when we saw no groups at all.
        if !seen_any_group {
            for raw in body.lines() {
                let line = raw.split('#').next().unwrap_or("").trim();
                let Some((k, v)) = line.split_once(':') else {
                    continue;
                };
                if k.trim().eq_ignore_ascii_case("disallow") && !v.trim().is_empty() {
                    r.disallow.push(canonical_octets(v.trim()).into_owned());
                }
            }
        }
        r
    }

    /// `allowed` for a parsed URL: the rules see the path and, when
    /// there is one, `?` and the query, which is what a rule such as
    /// `Disallow: /*?` is written against.
    pub fn allows_url(&self, url: &url::Url) -> bool {
        match url.query() {
            Some(q) => self.allowed(&format!("{}?{q}", url.path())),
            None => self.allowed(url.path()),
        }
    }

    /// Longest-match rule evaluation over a path, or a path with its
    /// `?query`. Allow beats Disallow at equal length (RFC 9309). The
    /// path is compared in the form the rules are stored in: octets
    /// outside ASCII percent-encoded, `%xx` hex digits in upper case.
    pub fn allowed(&self, path: &str) -> bool {
        let path = canonical_octets(path);
        let path = path.as_ref();
        let mut best_dis = 0usize;
        let mut best_allow = 0usize;
        for d in &self.disallow {
            if rule_matches(d, path) && d.len() > best_dis {
                best_dis = d.len();
            }
        }
        for a in &self.allow {
            if rule_matches(a, path) && a.len() > best_allow {
                best_allow = a.len();
            }
        }
        best_allow >= best_dis
    }
}

/// `s` in the form robots.txt rules and URL paths are compared in
/// (RFC 9309 §2.2.2): every octet outside ASCII percent-encoded, and
/// the hex digits of every `%xx` escape in upper case. `*`, `$` and a
/// `%` that starts no escape are left as they are. Borrowed when `s`
/// is already in that form.
fn canonical_octets(s: &str) -> std::borrow::Cow<'_, str> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let b = s.as_bytes();
    let escape_at = |i: usize| {
        b[i] == b'%'
            && b.get(i + 1).is_some_and(u8::is_ascii_hexdigit)
            && b.get(i + 2).is_some_and(u8::is_ascii_hexdigit)
    };
    let changes = (0..b.len()).any(|i| {
        !b[i].is_ascii()
            || (escape_at(i) && (b[i + 1].is_ascii_lowercase() || b[i + 2].is_ascii_lowercase()))
    });
    if !changes {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() * 3);
    let mut i = 0;
    while i < b.len() {
        if escape_at(i) {
            out.push('%');
            out.push(char::from(b[i + 1].to_ascii_uppercase()));
            out.push(char::from(b[i + 2].to_ascii_uppercase()));
            i += 3;
        } else if b[i].is_ascii() {
            out.push(char::from(b[i]));
            i += 1;
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(b[i] >> 4)]));
            out.push(char::from(HEX[usize::from(b[i] & 0xf)]));
            i += 1;
        }
    }
    std::borrow::Cow::Owned(out)
}

/// RFC 9309 §2.2.3 rule matching: the rule is a path prefix, `*`
/// matches any run of characters, and a trailing `$` anchors the
/// end. Plain prefix matching read `/*.pdf$` and `/*?` literally, so
/// they matched nothing and respect_robots fetched what the site
/// had disallowed. Iterative two-pointer wildcard match: O(n·m) on a
/// hostile rule, never exponential (both strings are attacker text).
fn rule_matches(rule: &str, path: &str) -> bool {
    // An unanchored rule is a prefix: the same as `rule*` matched
    // against the whole path.
    let pat: Vec<u8> = match rule.strip_suffix('$') {
        Some(r) => r.as_bytes().to_vec(),
        None => {
            let mut v = rule.as_bytes().to_vec();
            v.push(b'*');
            v
        }
    };
    let (p, t) = (pat.as_slice(), path.as_bytes());
    let (mut pi, mut ti) = (0usize, 0usize);
    // The last `*` seen and the text position it is currently
    // assumed to cover up to; on a mismatch the star eats one more.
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

/// One sitemap URL entry.
#[derive(Debug, Clone)]
pub struct SitemapEntry {
    pub loc: String,
    pub lastmod: Option<String>,
    /// Sitemap-declared priority (0.0-1.0). Used to seed
    /// the frontier relevance score.
    pub priority: Option<f32>,
    /// True when the entry came from a `<sitemap>` index block
    /// (a CHILD sitemap to fetch), false for `<url>` (a page).
    pub is_index: bool,
}

/// Streaming sitemap parser: finds `<url>`/`<sitemap>` blocks
/// and lifts `<loc>` + `<lastmod>` from each. Tolerates stray
/// namespace prefixes and junk between tags.
/// sitemaps.org caps a <loc> at 2048 characters; a lastmod is a W3C
/// datetime. Anything past that is not a sitemap entry, and one
/// 64 MiB <loc> per file × 32 files was 2 GiB of Strings held by the
/// map, the frontier, the IDF table and the resume token.
const MAX_LOC_LEN: usize = 2048;
const MAX_LASTMOD_LEN: usize = 64;

pub fn parse_sitemap(xml: &str, out: &mut Vec<SitemapEntry>, cap: usize) {
    let b = xml.as_bytes();
    let mut pos = 0usize;
    while out.len() < cap {
        let Some((tag_off, close)) = next_block_open(b, pos) else {
            break;
        };
        let Some(end) = find_from(b, close.as_bytes(), tag_off) else {
            break;
        };
        let block = &xml[tag_off..end];
        if let Some(loc) = extract_tag(block, "loc").filter(|l| l.len() <= MAX_LOC_LEN) {
            let lastmod = extract_tag(block, "lastmod").filter(|l| l.len() <= MAX_LASTMOD_LEN);
            // A hostile <priority>NaN</priority> must not reach the
            // frontier score: serde_json serializes non-finite floats
            // as null, and a resume token carrying one would then
            // fail to load back as "expired or unknown" forever.
            let priority = extract_tag(block, "priority").and_then(|s| {
                s.trim()
                    .parse::<f32>()
                    .ok()
                    .filter(|f| f.is_finite() && *f >= 0.0 && *f <= 1.0)
            });
            let is_index = close == "</sitemap>" || close.ends_with(":sitemap>");
            out.push(SitemapEntry {
                loc,
                lastmod,
                priority,
                is_index,
            });
        }
        pos = end + close.len();
    }
}

/// Find the next `<url>` or `<sitemap>` open tag : skipping the
/// `<urlset>`/`<sitemapindex>` containers. Returns
/// (content_offset, close_tag). Tag-name based: immune to
/// prefix collisions like `<urlset>` matching `<url`.
fn next_block_open(b: &[u8], from: usize) -> Option<(usize, String)> {
    let mut pos = from;
    loop {
        let i = find_from(b, b"<", pos)?;
        let name_start = i + 1;
        if name_start >= b.len() {
            return None;
        }
        let name_end = b[name_start..]
            .iter()
            .position(|&c| !(c.is_ascii_alphanumeric() || c == b':' || c == b'_' || c == b'-'))
            .map(|p| p + name_start)?;
        let raw_name = &b[name_start..name_end];
        let gt_pos = find_from(b, b">", name_end)?;
        let gt = gt_pos + 1;
        pos = gt;
        // Skip self-closing tags like `<url/>` so they never swallow the next block.
        let self_closing = b[name_end..gt_pos]
            .iter()
            .rev()
            .find(|&&c| !c.is_ascii_whitespace())
            == Some(&b'/');
        if self_closing {
            continue;
        }
        let local = raw_name
            .iter()
            .position(|&c| c == b':')
            .map_or(raw_name, |colon| &raw_name[colon + 1..]);
        if local == b"url" || local == b"sitemap" {
            let close = format!("</{}>", String::from_utf8_lossy(raw_name));
            return Some((gt, close));
        }
    }
}

fn find_from(b: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from >= b.len() {
        return None;
    }
    b[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

/// Extract the text of the first `<tag>` (or XML-namespaced `<ns:tag>`) in `block`, trimming.
fn extract_tag(block: &str, tag: &str) -> Option<String> {
    let b = block.as_bytes();
    let tag_bytes = tag.as_bytes();
    let mut cursor = 0usize;
    while let Some(lt) = find_from(b, b"<", cursor) {
        let name_start = lt + 1;
        if name_start >= b.len() {
            return None;
        }
        let name_end = b[name_start..]
            .iter()
            .position(|&c| !(c.is_ascii_alphanumeric() || c == b':' || c == b'_' || c == b'-'))
            .map(|p| p + name_start)?;
        let raw_name = &b[name_start..name_end];
        let gt_pos = find_from(b, b">", name_end)?;
        let after = gt_pos + 1;
        cursor = after;
        if raw_name.is_empty() {
            continue;
        }
        let boundary = b.get(name_end).copied();
        if !matches!(boundary, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
            continue;
        }
        let self_closing = b[name_end..gt_pos]
            .iter()
            .rev()
            .find(|&&c| !c.is_ascii_whitespace())
            == Some(&b'/');
        if self_closing {
            continue;
        }
        let local = raw_name
            .iter()
            .rposition(|&c| c == b':')
            .map_or(raw_name, |colon| &raw_name[colon + 1..]);
        if local != tag_bytes {
            continue;
        }
        let close = format!("</{}>", String::from_utf8_lossy(raw_name));
        let e = block[after..].find(&close)? + after;
        let v = xml_text(block[after..e].trim());
        return (!v.is_empty()).then_some(v);
    }
    None
}

/// Element text → its value: CDATA unwrapped, the XML entities
/// decoded. The sitemap protocol requires `&` in a `<loc>` to be
/// written `&amp;`, so taking the text literally fetched every
/// URL with a query string as `?q=x&amp;page=2` (an `amp;page`
/// parameter), and a CDATA-wrapped loc (WordPress/Yoast emit
/// them) failed to parse as a URL and silently vanished.
fn xml_text(raw: &str) -> String {
    let raw = raw
        .trim()
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
        .map(str::trim)
        .unwrap_or(raw);
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        // Look for the ';' inside the entity window only. Searching
        // the whole remainder and filtering afterwards rescanned to
        // the end on every '&' that has no ';' behind it, O(n²) on a
        // <loc> made of '&'s: a 64 MiB gz-bombed sitemap held the
        // worker for hours. ';' is ASCII, so the index is a boundary.
        let Some(semi) = rest.as_bytes().iter().take(11).position(|&b| b == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix('#')
                .and_then(|n| match n.strip_prefix(['x', 'X']) {
                    Some(h) => u32::from_str_radix(h, 16).ok(),
                    None => n.parse().ok(),
                })
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Decompress a gzip'd sitemap body (many sites ship .xml.gz).
pub fn maybe_gunzip(body: &[u8]) -> Vec<u8> {
    if body.len() > 2 && body[0] == 0x1f && body[1] == 0x8b {
        use std::io::Read;
        // Same 64 MiB cap as the fetch decompressor : a malicious
        // .xml.gz sitemap must not OOM the daemon via unbounded
        // decompression.
        const MAX_SITEMAP_DECOMPRESSED: usize = 64 << 20;
        let mut out = Vec::new();
        let dec = flate2::read::GzDecoder::new(body);
        let mut limited = dec.take((MAX_SITEMAP_DECOMPRESSED + 1) as u64);
        if limited.read_to_end(&mut out).is_ok() {
            if out.len() > MAX_SITEMAP_DECOMPRESSED {
                // Bomb: return the raw bytes; XML parse of gzip
                // garbage fails honestly downstream.
                return body.to_vec();
            }
            return out;
        }
    }
    body.to_vec()
}

/// The origin key for robots lookups: `scheme://host[:port]`
/// (RFC 9309 §2.3 puts a URL's rules at its own service's origin).
/// Default ports are already elided by the URL parser, so the key
/// matches the canonical form of the seed's own origin.
pub fn origin_of(url: &url::Url) -> String {
    let host = url.host_str().unwrap_or("");
    match url.port() {
        Some(p) => format!("{}://{}:{}", url.scheme(), host, p),
        None => format!("{}://{}", url.scheme(), host),
    }
}

/// Fetch one origin's robots.txt through the injected PageFetcher;
/// the caller caches the rules so an origin costs one attempt per
/// crawl.
pub async fn fetch_robots(fetch: &PageFetcher, origin: &str) -> Robots {
    let robots_url = format!("{origin}/robots.txt");
    let page = fetch(robots_url, "direct".to_string(), None, None).await;
    robots_for_origin(page.status, &page.body, origin)
}

/// RFC 9309 §2.3.1.3/.4: a 4xx ("unavailable") may be read as
/// allow-all; a 5xx or a transport failure ("unreachable") must be
/// read as complete disallow. A 200 parses; anything else (an
/// unfollowed redirect, a status-0 transport failure) errs toward the
/// disallow side. The crawler used to fail open on every non-200
/// (#351).
pub fn robots_for_origin(status: u16, body: &[u8], origin: &str) -> Robots {
    if status == 200 {
        Robots::parse(&String::from_utf8_lossy(&maybe_gunzip(body)), origin)
    } else if (400..500).contains(&status) {
        Robots::default()
    } else {
        Robots {
            unreachable: true,
            ..Robots::disallow_all()
        }
    }
}

/// Per-origin robots cache for one crawl. The rules for a URL live at
/// that URL's own origin (RFC 9309 §2.3), so a crawl that leaves the
/// seed host reads each origin's own file before its first request
/// there, and each origin's `Crawl-delay` paces that origin. The seed
/// origin is seeded from the phase-1 discovery; other origins load on
/// first contact (a metadata probe, not a page fetch). An origin the
/// local rules deny is never fetched and never cached.
pub struct RobotsCache {
    entries: std::sync::Mutex<std::collections::HashMap<String, Arc<Robots>>>,
    rules: &'static crate::rules::RuleSet,
}

impl Default for RobotsCache {
    fn default() -> Self {
        Self::new()
    }
}

impl RobotsCache {
    /// A cache that honors the process ruleset (`crate::rules::rules`).
    pub fn new() -> Self {
        Self::with_rules(crate::rules::rules())
    }

    /// A cache that refuses to fetch for the origins `rules` deny.
    pub fn with_rules(rules: &'static crate::rules::RuleSet) -> Self {
        Self {
            entries: std::sync::Mutex::new(std::collections::HashMap::new()),
            rules,
        }
    }

    /// Seed an origin's rules without a fetch (phase-1 discovery
    /// already read the seed origin's file).
    pub fn insert(&self, origin: String, robots: Arc<Robots>) {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(origin, robots);
    }

    pub fn get(&self, origin: &str) -> Option<Arc<Robots>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(origin)
            .cloned()
    }

    /// The rules for `url`'s origin, fetched once per origin. The bool
    /// is true when THIS call did the fetch, so the caller applies the
    /// origin's `Crawl-delay` exactly once. Two workers racing the
    /// first contact with one origin may both fetch it; the rules are
    /// identical and both inserts carry them.
    ///
    /// For an origin the local rules deny, nothing is fetched or cached:
    /// the answer is allow-all with `false`, and the origin stays unknown.
    pub async fn ensure(&self, fetch: &PageFetcher, url: &url::Url) -> (Arc<Robots>, bool) {
        let origin = origin_of(url);
        if let Some(r) = self.get(&origin) {
            return (r, false);
        }
        // The guard would refuse this robots.txt request, and a refused
        // fetch reads as "unreachable", i.e. disallow-all (#351): the
        // origin's URLs would then be counted as robots exclusions
        // instead of reaching the crawl's rules check and its denied
        // report. Answering allow leaves that decision to the rules.
        let robots_url = format!("{origin}/robots.txt");
        if self.rules.denial_for_str(&robots_url).is_some() {
            return (Arc::new(Robots::default()), false);
        }
        let r = Arc::new(fetch_robots(fetch, &origin).await);
        self.insert(origin, Arc::clone(&r));
        (r, true)
    }

    /// Sync check for the candidate gates that run before the
    /// fetch-time gate: a known origin is judged by its own rules; an
    /// unknown origin passes here and is decided by the fetch-time
    /// gate, so no link is dropped or fetched before its origin's
    /// robots.txt has been read.
    pub fn peek_allows(&self, url: &url::Url) -> bool {
        match self.get(&origin_of(url)) {
            Some(r) => r.allows_url(url),
            None => true,
        }
    }
}

/// Sitemap discovery: robots.txt first for directives, then
/// the conventional /sitemap.xml fallback. `origin` is the seed's
/// `scheme://host[:port]`: robots.txt and the fallback sitemap
/// locations live on the seed's own origin, never a hardcoded https
/// site (a ported or http seed must read its own file and probe its
/// own map locations). Runs through the injected PageFetcher (real or
/// mock).
pub async fn discover(
    fetch: &PageFetcher,
    origin: &str,
    cap: usize,
) -> (Robots, Vec<SitemapEntry>) {
    let result = discover_inventory(fetch, origin, cap).await;
    (result.robots, result.entries)
}

pub struct Discovery {
    pub robots: Robots,
    pub entries: Vec<SitemapEntry>,
    /// Exhausted the published sitemap inventory without hitting a
    /// guard, and it listed at least one page. False when no sitemap
    /// was read or the sitemaps read listed no page.
    pub complete: bool,
}

pub async fn discover_inventory(fetch: &PageFetcher, origin: &str, cap: usize) -> Discovery {
    let robots = fetch_robots(fetch, origin).await;

    // Sitemap candidates: robots directives first.
    let mut queue: Vec<String> = robots.sitemaps.clone();
    if queue.is_empty() {
        // Multiple conventional locations : many sites use non-standard
        // sitemap paths (WordPress /wp-sitemap.xml, Yoast /sitemap_index.xml).
        queue.extend([
            format!("{origin}/sitemap.xml"),
            format!("{origin}/sitemap_index.xml"),
            format!("{origin}/sitemap-index.xml"),
            format!("{origin}/wp-sitemap.xml"),
            format!("{origin}/sitemaps.xml"),
            format!("{origin}/sitemap.txt"),
        ]);
    }

    let conventional: std::collections::HashSet<String> = if robots.sitemaps.is_empty() {
        queue.iter().cloned().collect()
    } else {
        Default::default()
    };
    let mut entries = Vec::new();
    let mut fetched = 0usize;
    let mut visited = std::collections::HashSet::new();
    let mut first = true;
    let mut complete = true;
    let declared = !robots.sitemaps.is_empty();
    while !queue.is_empty() && entries.len() < cap && fetched < 32 {
        queue.retain(|loc| !visited.contains(loc));
        if queue.is_empty() {
            break;
        }
        if first {
            // Wave 1: the highest-confidence candidate alone.
            // Robots-declared sitemaps and /sitemap.xml cover the
            // large majority of sites : one request, exactly like
            // the serial v1 loop's best case.
            first = false;
            let loc = queue.remove(0);
            visited.insert(loc.clone());
            fetched += 1;
            if let Some(text) = fetch_sitemap_text(fetch, &loc).await {
                complete &= absorb(text, &mut queue, &mut entries, cap);
                queue.retain(|loc| !conventional.contains(loc));
            } else if declared {
                complete = false;
            }
            continue;
        }
        // Wave 2+: remaining candidates IN PARALLEL (bounded 8).
        // Sitemap-less sites used to pay every candidate as a
        // serial 404 round-trip (~1-3s of pure latency); now the
        // whole miss-set resolves in one round. Child sitemap
        // indexes discovered later are also waved : they are
        // metadata probes, not page fetches, and the governor's
        // page-fetch pacing is untouched.
        let wave: Vec<String> = queue
            .drain(..queue.len().min(8).min(32 - fetched))
            .filter(|loc| visited.insert(loc.clone()))
            .collect();
        fetched += wave.len();
        let futs = wave.iter().map(|loc| fetch_sitemap_text(fetch, loc));
        let texts = futures_util::future::join_all(futs).await;
        for (loc, text) in wave.iter().zip(texts) {
            if entries.len() >= cap {
                break;
            }
            if let Some(text) = text {
                complete &= absorb(text, &mut queue, &mut entries, cap);
                queue.retain(|loc| !conventional.contains(loc));
            } else if declared || !conventional.contains(loc) {
                complete = false;
            }
        }
    }
    queue.retain(|loc| !visited.contains(loc));
    // Sitemaps that list no page leave the crawl's map to the seed's
    // links, and a seed-link map cannot establish site-wide
    // completeness (README, crawl inventory).
    complete &= !entries.is_empty() && queue.is_empty() && entries.len() < cap;
    entries.truncate(cap);
    Discovery {
        robots,
        entries,
        complete,
    }
}

/// Fetch one sitemap candidate and decode it to text, with one leading
/// UTF-8 byte-order mark, then leading whitespace, removed.
/// None = non-200, binary, undecodable, or neither sitemap XML nor a
/// list that starts with an http(s) URL.
async fn fetch_sitemap_text(fetch: &PageFetcher, loc: &str) -> Option<String> {
    let page = fetch(loc.to_string(), "direct".to_string(), None, None).await;
    if page.status != 200 {
        return None;
    }
    let body = maybe_gunzip(&page.body);
    let mut text = String::from_utf8(body).ok()?;
    // U+FEFF is not whitespace to trim_start, and both the check below
    // and absorb's XML-or-text choice read the first character.
    let lead = text.len()
        - text
            .strip_prefix('\u{feff}')
            .unwrap_or(&text)
            .trim_start()
            .len();
    text.replace_range(..lead, "");
    (text.contains("<urlset")
        || text.contains("<sitemapindex")
        || text.starts_with("http://")
        || text.starts_with("https://"))
    .then_some(text)
}

/// Parse one sitemap body: child indexes go back to the queue,
/// page entries join the map.
fn absorb(
    text: String,
    queue: &mut Vec<String>,
    entries: &mut Vec<SitemapEntry>,
    cap: usize,
) -> bool {
    let mut complete = true;
    let mut here = Vec::new();
    if text.trim_start().starts_with("<") {
        // XML sitemap.
        parse_sitemap(&text, &mut here, cap.saturating_add(129));
        complete &= here.len() < cap.saturating_add(129);
        complete &= text.contains("</urlset>") || text.contains("</sitemapindex>");
    } else {
        // Plain-text sitemap: one URL per line (doc.rust-lang
        // publishes sitemap.txt).
        for line in text.lines().take(cap.saturating_add(1)) {
            let u = line.trim();
            if u.starts_with("http") && u.len() <= MAX_LOC_LEN {
                here.push(SitemapEntry {
                    loc: u.to_string(),
                    lastmod: None,
                    priority: None,
                    is_index: false,
                });
            }
        }
    }
    // Child sitemaps recurse; pages go straight to the map.
    for e in here {
        if e.is_index {
            if queue.len() < 128 {
                queue.push(e.loc);
            } else {
                complete = false;
            }
        } else {
            if entries.len() < cap {
                entries.push(e);
            } else {
                complete = false;
            }
        }
    }
    complete
}

#[cfg(test)]
mod tests {

    #[tokio::test]
    async fn wave450_sitemap_cycle_fetches_each_index_once() {
        let (fetch, hits) = recording_fetcher(vec![
            (
                "https://ex.com/robots.txt",
                200,
                "User-agent: *\nSitemap: https://ex.com/sitemap.xml\n",
            ),
            (
                "https://ex.com/sitemap.xml",
                200,
                "<sitemapindex><sitemap><loc>https://ex.com/sitemap.xml</loc></sitemap></sitemapindex>",
            ),
        ]);
        let (_, entries) = discover(&fetch, "https://ex.com", 10).await;
        assert!(entries.is_empty());
        let hits = hits.lock().unwrap();
        assert_eq!(
            hits.iter()
                .filter(|url| url.ends_with("/sitemap.xml"))
                .count(),
            1
        );
    }
    use super::*;
    use futures_util::FutureExt;

    // RFC 9309 §2.3.1.3/.4: 4xx is "unavailable" (allow), 5xx and a
    // transport failure are "unreachable" (complete disallow). The
    // crawler used to fail open on every non-200 (#351).
    #[test]
    fn robots_unavailable_allows_and_unreachable_disallows() {
        let origin = "https://ex.com";
        let any = |p: &str| url::Url::parse(&format!("https://ex.com{p}")).unwrap();
        assert!(
            robots_for_origin(200, b"User-agent: *\nDisallow: /x\n", origin).allows_url(&any("/y")),
            "a 200 parses"
        );
        assert!(
            robots_for_origin(404, b"", origin).allows_url(&any("/x")),
            "4xx: allow"
        );
        for status in [500u16, 503, 0] {
            let robots = robots_for_origin(status, b"", origin);
            assert!(
                !robots.allows_url(&any("/x")),
                "status {status} must disallow"
            );
            assert!(robots.unreachable, "status {status} is unreachable");
        }
        // A published `Disallow: /` closes the site too, but it is the
        // origin's own rule, not an outage.
        let closed = robots_for_origin(200, b"User-agent: *\nDisallow: /\n", origin);
        assert!(!closed.allows_url(&any("/x")));
        assert!(!closed.unreachable);
        assert!(!robots_for_origin(404, b"", origin).unreachable);
    }

    #[test]
    fn robots_star_group_disallow_sitemap() {
        let body = "User-agent: Googlebot\nDisallow: /g\n\nUser-agent: *\nDisallow: /admin\nDisallow: /private\nCrawl-delay: 2\nSitemap: https://ex.com/sitemap.xml\n";
        let r = Robots::parse(body, "ex.com");
        assert_eq!(r.sitemaps, vec!["https://ex.com/sitemap.xml"]);
        assert!(!r.allowed("/admin/x"));
        assert!(!r.allowed("/private"));
        assert!(r.allowed("/ok"));
        assert_eq!(r.crawl_delay, Some(2.0));
    }

    // RFC 9309 §2.2.3: `*` and `$` are required. Plain prefix
    // matching took them literally, so these rules never matched.
    #[test]
    fn robots_wildcard_and_end_anchor_rules_match() {
        let r = Robots::parse(
            "User-agent: *\nDisallow: /*.pdf$\nDisallow: /*?\nDisallow: /private*/\nDisallow: /tmp$\nAllow: /public/*.pdf$\n",
            "ex.com",
        );
        assert!(!r.allowed("/x/y.pdf"));
        assert!(r.allowed("/x/y.pdfx"), "$ anchors the end");
        assert!(!r.allowed("/search?q=1"));
        assert!(r.allowed("/search"));
        assert!(!r.allowed("/private-docs/a"));
        assert!(!r.allowed("/private/a"));
        assert!(r.allowed("/priv/a"));
        assert!(!r.allowed("/tmp"));
        assert!(r.allowed("/tmpfile"), "anchored rule does not prefix-match");
        assert!(r.allowed("/public/a.pdf"), "the longer Allow wins");
        // Prefix semantics are unchanged for plain rules.
        assert!(rule_matches("/a", "/a/b"));
        assert!(!rule_matches("/a/b", "/a"));
        assert!(rule_matches("/", "/anything"));
        assert!(rule_matches("/*", "/"));
        assert!(rule_matches("/a*", "/a"));
        assert!(rule_matches("/a**b*", "/axxbyy"));
        assert!(!rule_matches("/a*b$", "/axxbyy"));
    }

    // Both strings are attacker text: a rule of many stars against a
    // long path must not backtrack exponentially.
    #[test]
    fn robots_wildcard_matching_is_polynomial() {
        let rule = format!("/{}b", "*a".repeat(30));
        let path = format!("/{}", "a".repeat(3000));
        let started = std::time::Instant::now();
        assert!(!rule_matches(&rule, &path));
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn robots_allow_beats_disallow_on_longest() {
        let body = "User-agent: *\nDisallow: /a\nAllow: /a/b\n";
        let r = Robots::parse(body, "ex.com");
        assert!(r.allowed("/a/b/c"));
        assert!(!r.allowed("/a/x"));
    }

    // RFC 9309 §2.1: a group is "one or more user-agent lines that are
    // followed by one or more rules", so the `*` line stays in force
    // through the user-agent lines that follow it. §2.2.4: an extension
    // record such as Sitemap "MUST NOT terminate a group".
    #[test]
    fn robots_star_keeps_its_rules_in_a_multi_agent_group() {
        let mut wrong = Vec::new();
        for body in [
            "User-agent: *\nUser-agent: ExampleBot\nDisallow: /private/\n",
            "User-agent: *\nSitemap: https://ex.com/s.xml\nUser-agent: ExampleBot\nDisallow: /private/\n",
            "User-agent: Googlebot\nDisallow: /g\n\nUser-agent: *\nUser-agent: ExampleBot\nUser-agent: OtherBot\nDisallow: /private/\n",
        ] {
            let r = Robots::parse(body, "https://ex.com");
            if r.allowed("/private/x") || !r.allowed("/public") {
                wrong.push(format!("{body:?}: disallow={:?}", r.disallow));
            }
        }
        let delayed = Robots::parse(
            "User-agent: *\nUser-agent: ExampleBot\nCrawl-delay: 3\nDisallow: /p\n",
            "https://ex.com",
        );
        if delayed.crawl_delay != Some(3.0) {
            wrong.push(format!("Crawl-delay: {:?}", delayed.crawl_delay));
        }
        // §2.2's ABNF lets empty lines sit between a group's user-agent
        // lines, and only a rule ends them: a `*` line followed by
        // nothing but a Crawl-delay is in the next agent's group.
        let joined = Robots::parse(
            "User-agent: *\nCrawl-delay: 10\n\nUser-agent: BadBot\nDisallow: /\n",
            "https://ex.com",
        );
        if joined.allowed("/any") || joined.crawl_delay != Some(10.0) {
            wrong.push(format!(
                "joined group: disallow={:?} crawl_delay={:?}",
                joined.disallow, joined.crawl_delay
            ));
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    // A UTF-8 byte-order mark before the first line must not hide that
    // line. The bytes go through robots_for_origin, the decode
    // fetch_robots applies to the response body.
    #[test]
    fn robots_leading_bom_is_skipped() {
        let origin = "https://ex.com";
        let url = |p: &str| url::Url::parse(&format!("{origin}{p}")).unwrap();
        let mut wrong = Vec::new();
        let multi = robots_for_origin(
            200,
            b"\xEF\xBB\xBFUser-agent: *\nDisallow: /private\n\nUser-agent: ExampleBot\nDisallow: /x\n",
            origin,
        );
        if multi.allows_url(&url("/private/a")) || !multi.allows_url(&url("/x")) {
            wrong.push(format!("two groups: disallow={:?}", multi.disallow));
        }
        // A file whose only group names another agent is not a file
        // without groups: its rules stay out.
        let other = robots_for_origin(
            200,
            b"\xEF\xBB\xBFUser-agent: ExampleBot\nDisallow: /x\n",
            origin,
        );
        if !other.allows_url(&url("/x")) {
            wrong.push(format!("ExampleBot only: disallow={:?}", other.disallow));
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    // RFC 9309 §2.2.2: "Octets in the URI and robots.txt paths outside
    // the range of the ASCII coded character set ... MUST be
    // percent-encoded as defined by [RFC3986] prior to comparison."
    // url::Url hands the crawl an encoded path, so a rule written in raw
    // UTF-8 has to be compared in the same form.
    #[test]
    fn robots_non_ascii_rules_match_the_encoded_path() {
        let r = Robots::parse(
            "User-agent: *\nDisallow: /wiki/特別:\nDisallow: /café/\nAllow: /café/menu\nDisallow: /*é$\nDisallow: /lower/%e7%89%b9\n",
            "https://ex.com",
        );
        let allows = |u: &str| r.allows_url(&url::Url::parse(u).unwrap());
        let mut wrong = Vec::new();
        for (u, want) in [
            ("https://ex.com/wiki/特別:Search", false),
            // %xx hex digits are case-insensitive (RFC 3986 §2.1).
            ("https://ex.com/wiki/%e7%89%b9%e5%88%a5:Search", false),
            ("https://ex.com/lower/特", false),
            ("https://ex.com/lower/%E7%89%B9x", false),
            ("https://ex.com/café/drinks", false),
            // The longer rule wins, measured in encoded octets.
            ("https://ex.com/café/menu", true),
            // `*` and `$` around an encoded octet.
            ("https://ex.com/x/café", false),
            ("https://ex.com/x/café/more", true),
            ("https://ex.com/cafe/drinks", true),
            ("https://ex.com/cafè/drinks", true),
            ("https://ex.com/wiki/特:Search", true),
        ] {
            if allows(u) != want {
                wrong.push(format!("{u}: allowed={}", !want));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?} disallow={:?}", r.disallow);
        // §2.2.2: an equivalent Allow and Disallow resolve to Allow,
        // whichever of them was written in raw UTF-8.
        let tie = Robots::parse(
            "User-agent: *\nDisallow: /caf%C3%A9/\nAllow: /café/\n",
            "https://ex.com",
        );
        assert!(tie.allowed("/caf%C3%A9/x"));
        let hex = Robots::parse("User-agent: *\nDisallow: /b%2f\n", "https://ex.com");
        assert!(!hex.allowed("/b%2Fx"));
    }

    // Shapes the parser already read correctly, and rules it must keep
    // ignoring: groups that name only other agents, a user-agent line
    // after a rule (a new group), a `%` that starts no escape.
    #[test]
    fn robots_other_agents_and_already_read_shapes_are_unchanged() {
        let ignored = Robots::parse(
            "User-agent: ExampleBot\nUser-agent: OtherBot\nDisallow: /theirs\n\nUser-agent: *\nDisallow: /admin\nUser-agent: ExampleBot\nDisallow: /also-theirs\nAllow: /admin/open\nCrawl-delay: 9\n",
            "https://ex.com",
        );
        assert!(ignored.allowed("/theirs"));
        assert!(ignored.allowed("/also-theirs"));
        assert!(!ignored.allowed("/admin/x"));
        assert!(!ignored.allowed("/admin/open"), "ExampleBot's Allow");
        assert_eq!(ignored.crawl_delay, None, "ExampleBot's Crawl-delay");
        let own = Robots::parse(
            "User-agent: ExampleBot\nDisallow: /theirs\n\nUser-agent: OtherBot\nUser-agent: DonSeTch\nDisallow: /own\n",
            "https://ex.com",
        );
        assert!(!own.allowed("/own"), "a group naming donsetch applies");
        assert!(own.allowed("/theirs"));
        let star_last = Robots::parse(
            "User-agent: ExampleBot\nUser-agent: *\nDisallow: /private\n",
            "https://ex.com",
        );
        assert!(!star_last.allowed("/private/x"));
        let single_bom = Robots::parse(
            "\u{feff}User-agent: *\nDisallow: /private\n",
            "https://ex.com",
        );
        assert!(!single_bom.allowed("/private/x"));
        let encoded = Robots::parse(
            "User-agent: *\nDisallow: /wiki/%E7%89%B9%E5%88%A5:\n",
            "https://ex.com",
        );
        assert!(!encoded.allows_url(&url::Url::parse("https://ex.com/wiki/特別:Search").unwrap()));
        let percent = Robots::parse("User-agent: *\nDisallow: /a%zz\n", "https://ex.com");
        assert!(!percent.allowed("/a%zz/x"));
        assert!(
            percent.allowed("/a%ZZ/x"),
            "not an escape: compared as written"
        );
    }

    /// A PageFetcher over a fixed url → (status, body) table that
    /// records every requested URL. Missing URLs answer 404.
    fn recording_fetcher(
        pages: Vec<(&'static str, u16, &'static str)>,
    ) -> (
        crate::crawl::PageFetcher,
        Arc<std::sync::Mutex<Vec<String>>>,
    ) {
        let hits: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let h = Arc::clone(&hits);
        let table: std::collections::HashMap<String, (u16, String)> = pages
            .into_iter()
            .map(|(u, s, b)| (u.to_string(), (s, b.to_string())))
            .collect();
        let fetch: crate::crawl::PageFetcher = Arc::new(
            move |url: String,
                  _lane: String,
                  _referer: Option<String>,
                  _gate: Option<crate::fetch::client::RedirectGate>| {
                let h = Arc::clone(&h);
                let entry = table.get(&url).cloned();
                async move {
                    h.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(url.clone());
                    let (status, body) = entry.unwrap_or((404, "not found".to_string()));
                    crate::crawl::FetchedPage {
                        lane: _lane,
                        route: Some(crate::egress::request_route::RequestRoute::direct()),
                        url,
                        status,
                        headers: vec![],
                        body: body.into_bytes(),
                        verdict: crate::detect::walls::Verdict::ContentOk,
                        latency: std::time::Duration::from_millis(1),
                        cached: false,
                        error_hint: None,
                        denied: None,
                    }
                }
                .boxed()
            },
        );
        (fetch, hits)
    }

    #[test]
    fn origin_of_keeps_scheme_and_nondefault_port() {
        let u: url::Url = "http://h.localhost:8001/a?q=1".parse().unwrap();
        assert_eq!(origin_of(&u), "http://h.localhost:8001");
        let u: url::Url = "https://ex.com/".parse().unwrap();
        assert_eq!(origin_of(&u), "https://ex.com");
        let u: url::Url = "https://ex.com:443/".parse().unwrap();
        assert_eq!(origin_of(&u), "https://ex.com", "a default port is elided");
    }

    #[test]
    fn robots_relative_sitemap_resolves_against_the_origin() {
        let body = "User-agent: *\nSitemap: /sitemap.xml\n";
        assert_eq!(
            Robots::parse(body, "http://seed.localhost:8001").sitemaps,
            vec!["http://seed.localhost:8001/sitemap.xml"]
        );
        assert_eq!(
            Robots::parse(body, "https://ex.com").sitemaps,
            vec!["https://ex.com/sitemap.xml"]
        );
    }

    #[tokio::test]
    async fn discover_reads_robots_and_sitemaps_from_the_seed_origin() {
        let (fetch, hits) = recording_fetcher(vec![]);
        let (robots, entries) = discover(&fetch, "http://seed.localhost:8001", 10).await;
        assert_eq!(robots.crawl_delay, None);
        assert!(entries.is_empty());
        let hits = hits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(
            hits.iter()
                .any(|u| u == "http://seed.localhost:8001/robots.txt"),
            "robots.txt must be read from the seed's own origin; requested: {hits:?}"
        );
        assert!(
            hits.iter()
                .any(|u| u == "http://seed.localhost:8001/sitemap.xml"),
            "sitemap fallbacks must sit on the seed's own origin; requested: {hits:?}"
        );
        assert!(
            hits.iter()
                .all(|u| u.starts_with("http://seed.localhost:8001/")),
            "nothing may be probed outside the seed origin; requested: {hits:?}"
        );
    }

    /// One origin's discovered page locs, in sitemap order, and
    /// whether the inventory is complete.
    async fn inventory_of(fetch: &crate::crawl::PageFetcher, origin: &str) -> (Vec<String>, bool) {
        let d = discover_inventory(fetch, origin, 100).await;
        (d.entries.into_iter().map(|e| e.loc).collect(), d.complete)
    }

    /// Checks each (origin, expected locs, expected complete) row and
    /// returns the rows that differ.
    async fn inventory_mismatches(
        fetch: &crate::crawl::PageFetcher,
        rows: &[(&str, &[&str], bool)],
    ) -> Vec<String> {
        let mut wrong = Vec::new();
        for (origin, want, want_complete) in rows {
            let (locs, complete) = inventory_of(fetch, origin).await;
            if locs != *want || complete != *want_complete {
                wrong.push(format!("{origin}: entries={locs:?} complete={complete}"));
            }
        }
        wrong
    }

    // A UTF-8 byte-order mark before the first character: an XML
    // sitemap, a sitemap index and its child, and a plain-text list
    // that robots.txt declares.
    #[tokio::test]
    async fn discover_reads_sitemaps_behind_a_byte_order_mark() {
        let (fetch, _) = recording_fetcher(vec![
            (
                "https://xml.test/sitemap.xml",
                200,
                "\u{feff}<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                 <urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n\
                 <url><loc>https://xml.test/a</loc></url>\n\
                 <url><loc>https://xml.test/b</loc></url>\n\
                 </urlset>\n",
            ),
            (
                "https://index.test/sitemap.xml",
                200,
                "\u{feff}<?xml version=\"1.0\"?>\n<sitemapindex>\
                 <sitemap><loc>https://index.test/pages.xml</loc></sitemap>\
                 </sitemapindex>\n",
            ),
            (
                "https://index.test/pages.xml",
                200,
                "\u{feff}<urlset><url><loc>https://index.test/a</loc></url></urlset>",
            ),
            (
                "https://text.test/robots.txt",
                200,
                "User-agent: *\nSitemap: https://text.test/sitemap.txt\n",
            ),
            (
                "https://text.test/sitemap.txt",
                200,
                "\u{feff}https://text.test/a\nhttps://text.test/b\n",
            ),
        ]);
        let wrong = inventory_mismatches(
            &fetch,
            &[
                (
                    "https://xml.test",
                    &["https://xml.test/a", "https://xml.test/b"],
                    true,
                ),
                ("https://index.test", &["https://index.test/a"], true),
                (
                    "https://text.test",
                    &["https://text.test/a", "https://text.test/b"],
                    true,
                ),
            ],
        )
        .await;
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    // Sitemaps read to their end that list no page: an empty urlset,
    // and an index whose only child is itself.
    #[tokio::test]
    async fn sitemaps_that_list_no_page_are_not_a_complete_inventory() {
        let (fetch, _) = recording_fetcher(vec![
            (
                "https://empty.test/sitemap.xml",
                200,
                "<?xml version=\"1.0\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n</urlset>\n",
            ),
            (
                "https://loop.test/sitemap.xml",
                200,
                "<sitemapindex><sitemap><loc>https://loop.test/sitemap.xml</loc></sitemap></sitemapindex>",
            ),
        ]);
        let wrong = inventory_mismatches(
            &fetch,
            &[
                ("https://empty.test", &[], false),
                ("https://loop.test", &[], false),
            ],
        )
        .await;
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    // What the byte-order-mark strip and the no-page rule leave as they
    // were: sitemaps without a mark (XML, XML after blank lines, an
    // index, plain text), an HTML page with a mark at a sitemap
    // location, and an origin with no sitemap.
    #[tokio::test]
    async fn sitemaps_without_a_byte_order_mark_read_as_before() {
        let (fetch, _) = recording_fetcher(vec![
            (
                "https://xml.test/sitemap.xml",
                200,
                "<?xml version=\"1.0\"?>\n<urlset>\
                 <url><loc>https://xml.test/a</loc></url>\
                 <url><loc>https://xml.test/b</loc></url>\
                 </urlset>",
            ),
            (
                "https://blank.test/sitemap.xml",
                200,
                "\n  <?xml version=\"1.0\"?>\n<urlset><url><loc>https://blank.test/a</loc></url></urlset>",
            ),
            (
                "https://index.test/sitemap.xml",
                200,
                "<sitemapindex><sitemap><loc>https://index.test/pages.xml</loc></sitemap></sitemapindex>",
            ),
            (
                "https://index.test/pages.xml",
                200,
                "<urlset><url><loc>https://index.test/a</loc></url></urlset>",
            ),
            (
                "https://text.test/robots.txt",
                200,
                "User-agent: *\nSitemap: https://text.test/sitemap.txt\n",
            ),
            (
                "https://text.test/sitemap.txt",
                200,
                "https://text.test/a\nhttps://text.test/b\n",
            ),
            (
                "https://html.test/sitemap.xml",
                200,
                "\u{feff}<!doctype html><html><body><a href=\"https://html.test/a\">a</a></body></html>",
            ),
        ]);
        let wrong = inventory_mismatches(
            &fetch,
            &[
                (
                    "https://xml.test",
                    &["https://xml.test/a", "https://xml.test/b"],
                    true,
                ),
                ("https://blank.test", &["https://blank.test/a"], true),
                ("https://index.test", &["https://index.test/a"], true),
                (
                    "https://text.test",
                    &["https://text.test/a", "https://text.test/b"],
                    true,
                ),
                ("https://html.test", &[], false),
                ("https://none.test", &[], false),
            ],
        )
        .await;
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[tokio::test]
    async fn robots_cache_reads_each_origin_once_and_keeps_its_own_rules() {
        let (fetch, hits) = recording_fetcher(vec![
            (
                "http://a.test/robots.txt",
                200,
                "User-agent: *\nDisallow: /alpha/\n",
            ),
            (
                "http://b.test:8080/robots.txt",
                200,
                "User-agent: *\nDisallow: /beta/\n",
            ),
        ]);
        let cache = RobotsCache::new();
        let a_alpha: url::Url = "http://a.test/alpha/x".parse().unwrap();
        let a_ok: url::Url = "http://a.test/ok".parse().unwrap();
        let b_beta: url::Url = "http://b.test:8080/beta/x".parse().unwrap();
        let b_alpha: url::Url = "http://b.test:8080/alpha/x".parse().unwrap();

        let (rules, fresh) = cache.ensure(&fetch, &a_alpha).await;
        assert!(fresh, "first contact fetches");
        assert!(!rules.allows_url(&a_alpha));
        assert!(rules.allows_url(&a_ok));
        let (_, fresh) = cache.ensure(&fetch, &a_ok).await;
        assert!(!fresh, "second contact is a cache hit");

        let (rules, fresh) = cache.ensure(&fetch, &b_beta).await;
        assert!(fresh, "a different origin fetches its own file");
        assert!(!rules.allows_url(&b_beta), "B's own rules decide B");
        assert!(
            rules.allows_url(&b_alpha),
            "the first origin's rules must not leak onto another origin"
        );

        let hits = hits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(hits.len(), 2, "one robots fetch per origin: {hits:?}");
    }

    #[test]
    fn robots_cache_peek_defers_unknown_origins() {
        let cache = RobotsCache::new();
        let u: url::Url = "http://never.test/x".parse().unwrap();
        assert!(
            cache.peek_allows(&u),
            "an unread origin defers to the fetch-time gate, never drops"
        );
        cache.insert(
            "http://never.test".to_string(),
            Arc::new(Robots::parse(
                "User-agent: *\nDisallow: /\n",
                "http://never.test",
            )),
        );
        assert!(!cache.peek_allows(&u));
    }

    // An origin the local rules deny must not have its robots.txt
    // requested: the guard would refuse it, the status-0 page would read
    // as unreachable (disallow-all), and every URL there would be counted
    // as a robots exclusion instead of reaching the crawl's denied report.
    #[tokio::test]
    async fn robots_cache_never_fetches_a_denied_origin() {
        let mut section = crate::rules::RulesSection::default();
        section.url.insert(
            "blocked.test".to_string(),
            crate::rules::UrlRule {
                action: crate::rules::RuleAction::Deny,
                message: Some("get it elsewhere".into()),
                ..Default::default()
            },
        );
        let rules: &'static crate::rules::RuleSet =
            Box::leak(Box::new(crate::rules::RuleSet::compile(&section).unwrap()));
        let (fetch, hits) = recording_fetcher(vec![(
            "http://open.test/robots.txt",
            200,
            "User-agent: *\nDisallow: /closed/\n",
        )]);
        let cache = RobotsCache::with_rules(rules);

        let denied: url::Url = "http://www.blocked.test/x".parse().unwrap();
        let (robots, fresh) = cache.ensure(&fetch, &denied).await;
        assert!(robots.allows_url(&denied), "a denied origin answers allow");
        assert!(!fresh, "nothing was fetched");
        assert!(
            cache.get("http://www.blocked.test").is_none(),
            "the denied origin stays unknown"
        );
        assert!(cache.peek_allows(&denied));

        // Negative: an allowed origin is read and cached as before.
        let closed: url::Url = "http://open.test/closed/a".parse().unwrap();
        let (robots, fresh) = cache.ensure(&fetch, &closed).await;
        assert!(fresh);
        assert!(!robots.allows_url(&closed));
        assert!(cache.get("http://open.test").is_some());

        let hits = hits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(
            hits.as_slice(),
            ["http://open.test/robots.txt"],
            "only the allowed origin's robots.txt is requested"
        );
    }

    #[test]
    fn sitemap_urlset_parses() {
        let xml = r#"<?xml version="1.0"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
<url><loc>https://ex.com/a</loc><lastmod>2026-01-01</lastmod></url>
<url><loc>https://ex.com/b</loc></url>
</urlset>"#;
        let mut out = Vec::new();
        parse_sitemap(xml, &mut out, 100);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].loc, "https://ex.com/a");
        assert_eq!(out[0].lastmod.as_deref(), Some("2026-01-01"));
        assert!(out[1].lastmod.is_none());
    }

    #[test]
    fn sitemap_index_children() {
        let xml = r#"<sitemapindex xmlns="x">
<sitemap><loc>https://ex.com/sm-a.xml</loc></sitemap>
<sitemap><loc>https://ex.com/sm-b.xml</loc></sitemap>
</sitemapindex>"#;
        let mut out = Vec::new();
        parse_sitemap(xml, &mut out, 100);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].loc, "https://ex.com/sm-a.xml");
    }

    #[test]
    fn sitemap_malformed_tolerates() {
        let xml = "<urlset><url><loc>https://ex.com/a</loc>"/* truncated */;
        let mut out = Vec::new();
        parse_sitemap(xml, &mut out, 100);
        assert!(out.is_empty()); // graceful, no panic
    }

    #[test]
    fn gunzip_passthrough_plain() {
        let plain = b"<urlset/>";
        assert_eq!(maybe_gunzip(plain), plain);
    }

    // The sitemap protocol REQUIRES `&` in a <loc> to be written
    // `&amp;`; the value was taken literally, so every URL with a
    // query string was fetched with an `amp;page` parameter. CDATA
    // wrappers (WordPress/Yoast emit them) were kept verbatim and
    // the URL then failed to parse and silently vanished.
    #[test]
    fn sitemap_loc_is_xml_unescaped() {
        let xml = r#"<urlset>
          <url><loc>https://ex.com/search?q=rust&amp;page=2</loc><lastmod>2026-01-02</lastmod></url>
          <url><loc><![CDATA[https://ex.com/a?x=1&y=2]]></loc></url>
          <url><loc>https://ex.com/&lt;b&gt;/&quot;q&quot;/&#39;s&#x27;/&#x2F;z</loc></url>
          <url><loc>https://ex.com/plain</loc></url>
        </urlset>"#;
        let mut out = Vec::new();
        parse_sitemap(xml, &mut out, 100);
        let locs: Vec<&str> = out.iter().map(|e| e.loc.as_str()).collect();
        assert_eq!(
            locs,
            [
                "https://ex.com/search?q=rust&page=2",
                "https://ex.com/a?x=1&y=2",
                "https://ex.com/<b>/\"q\"/'s'//z",
                "https://ex.com/plain",
            ]
        );
        assert_eq!(out[0].lastmod.as_deref(), Some("2026-01-02"));
    }

    // Every '&' without a ';' behind it rescanned the remainder: a
    // 2M-'&' text took minutes. Linear now.
    #[test]
    fn xml_text_is_linear_on_ampersands_without_semicolons() {
        // Judged by growth, not by the clock: a wall-clock bound
        // flaked under load, and what matters is that ten times the
        // input costs about ten times the work, not a hundred.
        fn timed(raw: &str) -> std::time::Duration {
            let started = std::time::Instant::now();
            let out = xml_text(raw);
            assert_eq!(out, raw);
            started.elapsed()
        }
        let small = timed(&"&".repeat(200_000));
        let big = timed(&"&".repeat(2_000_000));
        let ratio = big.as_secs_f64() / small.as_secs_f64().max(1e-6);
        assert!(
            ratio < 40.0,
            "10x the input took {ratio:.1}x the time (quadratic)"
        );
        // A ';' far past the entity window must not rescue it either.
        let small = timed(&format!("{};", "&".repeat(100_000)));
        let big = timed(&format!("{};", "&".repeat(1_000_000)));
        let ratio = big.as_secs_f64() / small.as_secs_f64().max(1e-6);
        assert!(
            ratio < 40.0,
            "10x the input took {ratio:.1}x the time (quadratic)"
        );
    }

    #[test]
    fn oversized_loc_and_lastmod_are_not_entries() {
        let long = "x".repeat(MAX_LOC_LEN + 1);
        let ok = "x".repeat(MAX_LOC_LEN - 20);
        let xml = format!(
            "<urlset><url><loc>https://ex.com/{long}</loc></url>\
             <url><loc>https://ex.com/{ok}</loc><lastmod>{long}</lastmod></url></urlset>"
        );
        let mut out = Vec::new();
        parse_sitemap(&xml, &mut out, 100);
        assert_eq!(out.len(), 1, "the over-long loc is not an entry");
        assert!(out[0].loc.ends_with(&ok));
        assert_eq!(
            out[0].lastmod, None,
            "an over-long lastmod is dropped, the entry kept"
        );

        let mut queue = Vec::new();
        let mut entries = Vec::new();
        absorb(
            format!("https://ex.com/{long}\nhttps://ex.com/a\n"),
            &mut queue,
            &mut entries,
            100_000,
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].loc, "https://ex.com/a");
    }

    #[test]
    fn xml_text_leaves_malformed_entities_alone() {
        assert_eq!(xml_text("a &amp b"), "a &amp b");
        assert_eq!(
            xml_text("a & b &; &#; &#xZZ; &bogus;"),
            "a & b &; &#; &#xZZ; &bogus;"
        );
        assert_eq!(xml_text("&amp;&amp;"), "&&");
        assert_eq!(xml_text("<![CDATA[ x&y ]]>"), "x&y");
        assert_eq!(xml_text("&#1114112;"), "&#1114112;"); // beyond char range
    }

    #[test]
    fn namespaced_sitemap_and_index_entries_parse_correctly() {
        let index = r#"<sm:sitemapindex xmlns:sm="http://www.sitemaps.org/schemas/sitemap/0.9">
            <sm:sitemap>
                <sm:loc>https://ex.com/sitemaps/blog.xml</sm:loc>
                <sm:lastmod>2026-12-01</sm:lastmod>
            </sm:sitemap>
        </sm:sitemapindex>"#;
        let mut out = Vec::new();
        parse_sitemap(index, &mut out, 100);
        assert_eq!(out.len(), 1);
        assert!(
            out[0].is_index,
            "namespaced sm:sitemap must be marked is_index"
        );
        assert_eq!(out[0].loc, "https://ex.com/sitemaps/blog.xml");
        assert_eq!(out[0].lastmod.as_deref(), Some("2026-12-01"));

        let urlset = r#"<sm:urlset xmlns:sm="http://www.sitemaps.org/schemas/sitemap/0.9">
            <sm:url>
                <sm:location>https://ex.com/wrong</sm:location>
                <sm:loc>https://ex.com/docs/intro</sm:loc>
                <sm:priority>0.8</sm:priority>
            </sm:url>
        </sm:urlset>"#;
        let mut urls = Vec::new();
        parse_sitemap(urlset, &mut urls, 100);
        assert_eq!(urls.len(), 1);
        assert!(!urls[0].is_index);
        assert_eq!(urls[0].loc, "https://ex.com/docs/intro");
        assert_eq!(urls[0].priority, Some(0.8));
    }
}
