//! Bounded inventory: robots, llms.txt (links and a page-list API), sitemaps,
//! feeds and the seed's own links. Every read is counted; the map's inventory
//! budget is a hard cap, not a suggestion.
//!
//! The collector never fetches a content page except the seed fallback, and
//! it never runs a sitemap read it cannot account for. A site that publishes a
//! page list (as `llms.txt` may declare) is read as that list, not probed page
//! by page.

use super::infer::InvUrl;
use crate::crawl::frontier;
use crate::crawl::sitemap::{self, Robots, SitemapEntry};
use crate::crawl::{FetchedPage, PageFetcher, SeedFailure};
use crate::detect::walls::Verdict;
use scraper::{ElementRef, Html, Selector};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::time::Instant;
use url::Url;

/// Collect an element's visible text with whitespace collapsed in a single pass
/// (avoids allocating an intermediate `String` + `Vec<&str>` per anchor link).
fn collapse_el_text(el: ElementRef<'_>) -> String {
    let mut out = String::new();
    for chunk in el.text() {
        for word in chunk.split_whitespace() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(word);
        }
    }
    out
}

/// A map's inventory reads: robots (preflight, not counted here), llms.txt,
/// the sitemap, one child, the page list or the seed fallback.
pub const INVENTORY_REQUEST_BUDGET: usize = 4;

/// The inventory upper bound. A map that needs more is not a map.
pub const URL_CAP: usize = 100_000;

/// When `robots.txt` declares no sitemap and `llms.txt` already delivers at
/// least this many in-scope pages, skip the speculative `/sitemap.xml` and
/// `/sitemap_index.xml` probes (saves 2 sequential 404s on `llms.txt`-first
/// docs sites like `react.dev`).
const RICH_LLMS_THRESHOLD: usize = 15;

pub struct InventoryOptions<'a> {
    pub seed: &'a Url,
    pub requested_seed: &'a str,
    /// The seed page, when the caller already fetched it (tests, preflight).
    /// None makes the fallback fetch it once.
    pub seed_page: Option<&'a FetchedPage>,
    /// The seed origin's robots rules, when the crawler read them.
    pub robots: Option<&'a Robots>,
    pub focus: Option<&'a str>,
    /// The seed's own last path segment as a ranking query when the caller
    /// set no focus (a topic seed's neighborhood).
    pub seed_query: Option<&'a str>,
    pub include: &'a [String],
    pub exclude: &'a [String],
    pub same_host: bool,
    pub respect_robots: bool,
    pub deadline: Instant,
    pub request_budget: usize,
    pub url_cap: usize,
    pub map_cap: usize,
}

pub struct InventoryResult {
    pub urls: Vec<InvUrl>,
    /// Sitemap/seed URLs seen before scope, locale and policy filters.
    pub raw: usize,
    pub map: Vec<String>,
    pub sources: BTreeMap<String, usize>,
    pub requests: usize,
    pub complete: bool,
    pub filtered: super::infer::FilterCounts,
    pub apis: BTreeMap<String, String>,
    pub deadline_hit: bool,
    pub source: &'static str,
    pub seed_failure: Option<SeedFailure>,
}

pub async fn collect(fetch: &PageFetcher, opts: &InventoryOptions<'_>) -> InventoryResult {
    let mut c = Collector {
        fetch,
        opts,
        redirected_seed: None,
        urls: BTreeMap::new(),
        sources: BTreeMap::new(),
        requests: 0,
        deadline_hit: false,
        sitemap_found: false,
        sitemap_complete: false,
        sitemap_failed_child: false,
        pagelist_found: false,
        pagelist_complete: false,
        cap_hit: false,
        apis: BTreeMap::new(),
        filtered: super::infer::FilterCounts::default(),
        seed_failure: None,
    };
    c.llms().await;
    let robots_has_sitemaps = opts.robots.is_some_and(|r| !r.sitemaps.is_empty());
    if !c.pagelist_found && (robots_has_sitemaps || c.in_scope_count() < RICH_LLMS_THRESHOLD) {
        c.sitemaps().await;
    }
    // A sitemap can be a site map for a different scope (docs.python.org/3/
    // versus the root sitemap). When it yields almost nothing in this
    // seed's scope, the seed's own links are the honest inventory.
    let raw_count = c.urls.len();
    let in_scope = c.in_scope_count();
    let thin = !c.pagelist_found
        && (in_scope == 0 || (in_scope < 3 && raw_count > in_scope.saturating_mul(2)));
    if thin {
        c.seed_links(true).await;
        // The seed's links are one hop deep. When the site publishes no
        // inventory, its own hub pages are where the tree continues: a
        // travel category links to its books. Bounded link discovery, as
        // the site model says, never a frontier walk.
        c.expand_hubs().await;
    } else if opts.seed_page.is_some() {
        // The seed page is already in hand. Its navigation names the pages
        // the sitemap lists (a sitemap carries URLs, never titles), and that
        // label is what focus recall needs: "Flexbox" is a title, while the
        // URL says `Flexible_box_layout`. Labels only, no new URLs, no
        // request.
        c.seed_links(false).await;
    }
    c.finish()
}

struct Collector<'a> {
    fetch: &'a PageFetcher,
    opts: &'a InventoryOptions<'a>,
    redirected_seed: Option<Url>,
    urls: BTreeMap<String, InvUrl>,
    sources: BTreeMap<String, usize>,
    requests: usize,
    deadline_hit: bool,
    sitemap_found: bool,
    sitemap_complete: bool,
    sitemap_failed_child: bool,
    pagelist_found: bool,
    pagelist_complete: bool,
    cap_hit: bool,
    apis: BTreeMap<String, String>,
    filtered: super::infer::FilterCounts,
    seed_failure: Option<SeedFailure>,
}

impl<'a> Collector<'a> {
    fn origin(&self) -> String {
        sitemap::origin_of(self.opts.seed)
    }

    fn origin_url(&self) -> Url {
        Url::parse(&format!("{}/", self.origin())).unwrap_or_else(|_| self.opts.seed.clone())
    }

    fn remaining(&self) -> usize {
        self.opts.request_budget.saturating_sub(self.requests)
    }

    fn in_scope_count(&self) -> usize {
        self.urls
            .keys()
            .filter_map(|k| Url::parse(k).ok())
            .filter(|u| frontier::scope_allowed(u.path(), self.opts.include, self.opts.exclude))
            .count()
    }

    async fn get(&mut self, url: &str) -> Option<FetchedPage> {
        if self.remaining() == 0 {
            return None;
        }
        if Instant::now() >= self.opts.deadline {
            self.deadline_hit = true;
            return None;
        }
        self.requests += 1;
        let page = (self.fetch)(url.to_string(), "direct".to_string(), None, None).await;
        if page
            .error_hint
            .as_deref()
            .is_some_and(|e| e.contains("deadline"))
            || Instant::now() >= self.opts.deadline
        {
            self.deadline_hit = true;
        }
        Some(page)
    }

    async fn get_many(&mut self, urls: &[String]) -> Vec<FetchedPage> {
        let cap = self.remaining().min(urls.len());
        if cap == 0 {
            return Vec::new();
        }
        if Instant::now() >= self.opts.deadline {
            self.deadline_hit = true;
            return Vec::new();
        }
        self.requests += cap;
        let futs = urls[..cap]
            .iter()
            .map(|u| (self.fetch)(u.clone(), "direct".to_string(), None, None));
        let pages = futures_util::future::join_all(futs).await;
        if pages.iter().any(|page| {
            page.error_hint
                .as_deref()
                .is_some_and(|e| e.contains("deadline"))
        }) || Instant::now() >= self.opts.deadline
        {
            self.deadline_hit = true;
        }
        pages
    }

    /// Add one candidate. `label` is the site's own name for the page
    /// (link text, an `llms.txt` title) and is kept for focus matching;
    /// a page whose URL says nothing can still answer a topic.
    /// Returns true when it is a new inventory URL.
    fn add(
        &mut self,
        raw: &str,
        label: Option<&str>,
        lastmod: Option<String>,
        source: &'static str,
        base: &Url,
    ) -> bool {
        if raw.is_empty() {
            return false;
        }
        let Ok(mut u) = base.join(raw) else {
            self.filtered.other += 1;
            return false;
        };
        u.set_fragment(None);
        if !matches!(u.scheme(), "http" | "https") {
            self.filtered.other += 1;
            return false;
        }
        let u = frontier::canonical_scheme(&u, self.opts.seed);
        if self.opts.same_host
            && !same_host(&u, self.opts.seed)
            && !self
                .redirected_seed
                .as_ref()
                .is_some_and(|redir| same_host(&u, redir))
        {
            self.filtered.other += 1;
            return false;
        }
        if asset(u.path()) {
            self.filtered.assets += 1;
            return false;
        }
        if self.urls.len() >= self.opts.url_cap {
            self.cap_hit = true;
            return false;
        }
        let key = frontier::normalize(&u);
        let label = label.map(str::trim).filter(|l| !l.is_empty());
        match self.urls.get_mut(&key) {
            Some(existing) => {
                existing.lastmod = newer(existing.lastmod.take(), lastmod);
                if existing.title.is_none() {
                    existing.title = label.map(str::to_string);
                }
                false
            }
            None => {
                self.urls.insert(
                    key.clone(),
                    InvUrl {
                        url: key,
                        lastmod,
                        source: source.to_string(),
                        title: label.map(str::to_string),
                    },
                );
                *self.sources.entry(source.to_string()).or_default() += 1;
                true
            }
        }
    }

    async fn llms(&mut self) {
        let url = format!("{}/llms.txt", self.origin());
        let Some(page) = self.get(&url).await else {
            return;
        };
        if page.status != 200 {
            return;
        }
        let text = text_of(&page);
        let base = self.origin_url();
        let mut page_list = None;
        let mut body_api = None;
        for (title, link) in md_links(&text) {
            let low = link.to_lowercase();
            let tl = title.to_lowercase();
            if tl.contains("page list") && page_list.is_none() {
                page_list = Some(link.clone());
            }
            if tl.contains("article body") && body_api.is_none() {
                body_api = Some(link.clone());
            }
            // API endpoints are contracts, not pages: they never enter the
            // inventory's page count.
            if low.contains("/pagelist") || low.contains("/article/body") {
                continue;
            }
            self.add(&link, Some(title.as_str()), None, "llms", &base);
        }
        if page_list.is_none() {
            for u in raw_urls(&text) {
                if u.to_lowercase().contains("/pagelist/") {
                    page_list = Some(u);
                    break;
                }
            }
        }
        if body_api.is_none() {
            for u in raw_urls(&text) {
                if u.to_lowercase().contains("/article/body") {
                    body_api = Some(u);
                    break;
                }
            }
        }
        if let Some(list) = page_list {
            self.apis.insert("pagelist".to_string(), list.clone());
            self.pagelist(&list).await;
        }
        if let Some(body) = body_api {
            self.apis.insert("body".to_string(), body);
        }
    }

    async fn pagelist(&mut self, url: &str) {
        let Some(page) = self.get(url).await else {
            return;
        };
        if page.status != 200 {
            return;
        }
        let text = text_of(&page);
        let paths = pagelist_paths(&text);
        if paths.is_empty() {
            return;
        }
        let base = self.origin_url();
        let mut added = 0usize;
        for p in paths {
            if self.add(&p, None, None, "pagelist", &base) {
                added += 1;
            }
        }
        if added > 0 {
            self.pagelist_found = true;
            self.pagelist_complete = true;
        }
    }

    async fn sitemaps(&mut self) {
        let origin = self.origin();
        let mut queue: VecDeque<String> = VecDeque::new();
        let mut conventional: HashSet<String> = HashSet::new();
        if let Some(robots) = self.opts.robots {
            for s in &robots.sitemaps {
                queue.push_back(s.clone());
            }
        }
        if queue.is_empty() {
            // Two conventional probes are enough for the common shapes and
            // leave one request for the seed fallback on a sitemap-less site.
            for path in ["/sitemap.xml", "/sitemap_index.xml"] {
                let u = format!("{origin}{path}");
                conventional.insert(u.clone());
                queue.push_back(u);
            }
        }
        let mut visited: HashSet<String> = HashSet::new();
        let mut found = false;
        let mut saw_page = false;
        while let Some(front) = queue.front() {
            if visited.contains(front) {
                queue.pop_front();
                continue;
            }
            if self.remaining() == 0 || self.deadline_hit {
                break;
            }
            let first_conventional = conventional.contains(front);
            let batch_limit = if first_conventional {
                1
            } else {
                self.remaining()
            };
            let mut batch: Vec<String> = Vec::new();
            while batch.len() < batch_limit {
                let Some(next) = queue.front() else {
                    break;
                };
                if conventional.contains(next) != first_conventional {
                    break;
                }
                let Some(loc) = queue.pop_front() else {
                    break;
                };
                if visited.insert(loc.clone()) {
                    batch.push(loc);
                }
            }
            if batch.is_empty() {
                continue;
            }
            let pages = self.get_many(&batch).await;
            if pages.is_empty() {
                break;
            }
            for (loc, page) in batch.into_iter().zip(pages) {
                if page.status != 200 {
                    if !conventional.contains(&loc) {
                        self.sitemap_failed_child = true;
                    }
                    continue;
                }
                let text = text_of(&page);
                if !looks_sitemap(&text) {
                    if !conventional.contains(&loc) {
                        self.sitemap_failed_child = true;
                    }
                    continue;
                }
                found = true;
                self.sitemap_found = true;
                let mut entries: Vec<SitemapEntry> = Vec::new();
                sitemap::parse_sitemap(&text, &mut entries, 200_000);
                if entries.is_empty() {
                    // A plain-text sitemap: one URL per line.
                    for line in text.lines() {
                        let l = line.trim();
                        if l.starts_with("http")
                            && self.add(l, None, None, "sitemap", self.opts.seed)
                        {
                            saw_page = true;
                        }
                    }
                }
                for e in entries {
                    if e.is_index {
                        if child_locale_ok(&e.loc, self.seed_locale().as_deref())
                            && queue.len() < 64
                        {
                            queue.push_back(e.loc);
                        }
                    } else if self.add(&e.loc, None, e.lastmod, "sitemap", self.opts.seed) {
                        saw_page = true;
                    }
                }
            }
            if saw_page {
                // Once a sitemap answers, the alternative conventional probes
                // are not read: they are fallbacks, not more inventory.
                queue.retain(|u| !conventional.contains(u));
            }
        }
        self.sitemap_found = saw_page;
        self.sitemap_complete = found
            && saw_page
            && queue.is_empty()
            && !self.sitemap_failed_child
            && !self.deadline_hit
            && !self.cap_hit;
    }

    /// Set the site's own label on a URL already in the inventory. A label
    /// never adds a URL: on a sitemap site the seed's navigation names pages
    /// the sitemap already lists, and that name is what focus recall needs.
    fn label(&mut self, raw: &str, label: &str, base: &Url) {
        if raw.is_empty() || label.trim().is_empty() {
            return;
        }
        let Ok(mut u) = base.join(raw) else {
            return;
        };
        u.set_fragment(None);
        if !matches!(u.scheme(), "http" | "https") {
            return;
        }
        let u = frontier::canonical_scheme(&u, self.opts.seed);
        let key = frontier::normalize(&u);
        if let Some(entry) = self.urls.get_mut(&key)
            && entry.title.is_none()
        {
            entry.title = Some(label.trim().to_string());
        }
    }

    async fn seed_links(&mut self, add_missing: bool) {
        let page = match self.opts.seed_page {
            Some(p) => p.clone(),
            None if add_missing => match self.get(self.opts.seed.as_str()).await {
                Some(p) => p,
                None if Instant::now() < self.opts.deadline && !self.deadline_hit => {
                    // When a sitemap index spent the probing budget without
                    // yielding any in-scope URLs, still grant the 1 seed
                    // fallback fetch promised by the inventory model.
                    self.requests += 1;
                    let page = (self.fetch)(
                        self.opts.seed.as_str().to_string(),
                        "direct".to_string(),
                        None,
                        None,
                    )
                    .await;
                    if page
                        .error_hint
                        .as_deref()
                        .is_some_and(|e| e.contains("deadline"))
                        || Instant::now() >= self.opts.deadline
                    {
                        self.deadline_hit = true;
                    }
                    page
                }
                None => return,
            },
            // A label pass never spends an inventory request.
            None => return,
        };
        if !(200..300).contains(&page.status) || !matches!(page.verdict, Verdict::ContentOk) {
            if !self.deadline_hit {
                let failure =
                    SeedFailure::from_page(&page, None).settle(self.opts.requested_seed, true);
                self.seed_failure = Some(failure);
            }
            return;
        }
        let html = text_of(&page);
        let base = Url::parse(&page.url).unwrap_or_else(|_| self.opts.seed.clone());
        if base.host_str() != self.opts.seed.host_str()
            && crate::fetch::guards::validate_url_basic(&page.url).is_ok()
        {
            self.redirected_seed = Some(base.clone());
        }
        // Scraper's Html/Selector are not Send: extract every href inside a
        // synchronous block and drop the document before the feed await.
        let (links, feed_href) = {
            static A_HREF_SEL: std::sync::LazyLock<Selector> =
                std::sync::LazyLock::new(|| Selector::parse("a[href]").expect("static selector"));
            static FEED_LINK_SEL: std::sync::LazyLock<Selector> = std::sync::LazyLock::new(|| {
                Selector::parse(
                    "link[type=\"application/rss+xml\"], link[type=\"application/atom+xml\"]",
                )
                .expect("static selector")
            });
            let doc = Html::parse_document(&html);
            let mut links = Vec::new();
            for el in doc.select(&A_HREF_SEL) {
                if let Some(href) = el.value().attr("href") {
                    links.push((href.to_string(), collapse_el_text(el)));
                }
            }
            let feed_href = doc
                .select(&FEED_LINK_SEL)
                .next()
                .and_then(|e| e.value().attr("href"))
                .map(str::to_string);
            (links, feed_href)
        };
        for (href, label) in links {
            if add_missing {
                self.add(&href, Some(&label), None, "seed-link", &base);
            } else {
                self.label(&href, &label, &base);
            }
        }
        if !add_missing {
            return;
        }
        if self.remaining() > 0
            && let Some(href) = feed_href
            && let Ok(feed_url) = base.join(&href)
            && let Some(feed) = self.get(feed_url.as_str()).await
            && feed.status == 200
        {
            self.feed(&feed, &feed_url);
        }
        // A valid 200 ContentOk standalone page with zero same-host outlinks
        // (such as https://example.com) must still appear in its own inventory
        // instead of producing an empty 0-page crawl.
        if self.urls.is_empty() {
            self.add(base.as_str(), None, None, "seed-link", &base);
        }
    }

    /// One bounded hop through the site's own hub pages. Only when the
    /// inventory is the seed's links (no sitemap, page list or feed): the
    /// best-ranked seed link for the focus is read, and its links join the
    /// inventory. Two hubs at most, inside the same request budget.
    async fn expand_hubs(&mut self) {
        let Some(query) = self.opts.focus.or(self.opts.seed_query) else {
            return;
        };
        let seed_key = frontier::normalize(self.opts.seed);
        let mut hubs: Vec<(f64, String)> = self
            .urls
            .iter()
            .filter(|(key, entry)| *key != &seed_key && entry.source == "seed-link")
            .filter_map(|(key, entry)| {
                let url = Url::parse(key).ok()?;
                if !frontier::scope_allowed(url.path(), self.opts.include, self.opts.exclude) {
                    return None;
                }
                let score = crate::crawl::score::score_candidate(
                    entry.title.as_deref().unwrap_or(""),
                    url.path(),
                    Some(query),
                );
                Some((score, key.clone()))
            })
            .collect();
        hubs.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.cmp(&b.1))
        });
        let take = self.remaining().min(2);
        let targets: Vec<String> = hubs
            .into_iter()
            .take(take)
            .filter(|(score, _)| *score > 0.0)
            .map(|(_, key)| key)
            .collect();
        let pages = self.get_many(&targets).await;
        for page in pages {
            if !(200..300).contains(&page.status) || !matches!(page.verdict, Verdict::ContentOk) {
                continue;
            }
            let html = text_of(&page);
            let base = Url::parse(&page.url).unwrap_or_else(|_| self.opts.seed.clone());
            let links = {
                static A_HREF_SEL: std::sync::LazyLock<Selector> = std::sync::LazyLock::new(|| {
                    Selector::parse("a[href]").expect("static selector")
                });
                let doc = Html::parse_document(&html);
                let mut links = Vec::new();
                for el in doc.select(&A_HREF_SEL) {
                    if let Some(href) = el.value().attr("href") {
                        links.push((href.to_string(), collapse_el_text(el)));
                    }
                }
                links
            };
            for (href, label) in links {
                self.add(&href, Some(&label), None, "hub-link", &base);
            }
        }
    }

    fn feed(&mut self, page: &FetchedPage, base: &Url) {
        static ATOM_LINK_SEL: std::sync::LazyLock<Selector> = std::sync::LazyLock::new(|| {
            Selector::parse("entry link[href], item link[href]").expect("static selector")
        });
        let text = text_of(page);
        // RSS 2.0 `<link>https://...</link>` is parsed as an empty void element
        // by HTML5 parsers (`scraper::Html`), so extract `<item><link>...</link></item>`
        // directly from XML before scanning Atom `<link href="...">` elements.
        for link in rss_item_links(&text) {
            self.add(&link, None, None, "feed", base);
        }
        let doc = Html::parse_document(&text);
        for el in doc.select(&ATOM_LINK_SEL) {
            if let Some(href) = el.value().attr("href") {
                self.add(href, None, None, "feed", base);
            }
        }
    }

    fn seed_locale(&self) -> Option<String> {
        let first = self.opts.seed.path().split('/').find(|s| !s.is_empty())?;
        locale_like(first).then(|| first.to_string())
    }

    fn finish(mut self) -> InventoryResult {
        let raw = self.urls.len();
        let seed_locale = self.seed_locale();
        let mut locale_owner: HashMap<String, String> = HashMap::new();
        let mut kept: BTreeMap<String, InvUrl> = BTreeMap::new();
        for (key, entry) in std::mem::take(&mut self.urls) {
            let Ok(u) = Url::parse(&key) else {
                self.filtered.other += 1;
                continue;
            };
            // Scope and robots run before locale dedup so an out-of-scope or
            // disallowed translation can never claim a locale slot and shadow
            // an allowed twin, nor bypass scope/robots when matching seed_locale.
            if !frontier::scope_allowed(u.path(), self.opts.include, self.opts.exclude) {
                self.filtered.scope += 1;
                continue;
            }
            if self.opts.respect_robots
                && self
                    .opts
                    .robots
                    .is_some_and(|robots| !robots.allows_url(&u))
            {
                self.filtered.robots += 1;
                continue;
            }
            // One page per translation. The locale-canonical key collapses
            // /en/x, /de/x and an unprefixed twin; when the seed names a
            // locale, its variant is the one kept even if a sibling sorts
            // first.
            let lcanon = frontier::locale_canonical(&u, self.opts.seed);
            if let Some(owner) = locale_owner.get(&lcanon).cloned() {
                let better = seed_locale.as_deref().is_some_and(|loc| {
                    first_segment_is(&u, loc)
                        && Url::parse(&owner)
                            .map(|old| !first_segment_is(&old, loc))
                            .unwrap_or(false)
                });
                if better {
                    kept.remove(&owner);
                    kept.insert(key.clone(), entry);
                    locale_owner.insert(lcanon, key);
                } else {
                    self.filtered.locale += 1;
                }
                continue;
            }
            locale_owner.insert(lcanon, key.clone());
            kept.insert(key, entry);
        }
        self.sources.clear();
        for entry in kept.values() {
            *self.sources.entry(entry.source.clone()).or_default() += 1;
        }
        let complete = if self.pagelist_found {
            self.pagelist_complete && !self.cap_hit && !self.deadline_hit
        } else {
            self.sitemap_complete && !self.cap_hit && !self.deadline_hit
        };
        let seed_links = self.sources.get("seed-link").copied().unwrap_or(0)
            + self.sources.get("feed").copied().unwrap_or(0)
            + self.sources.get("hub-link").copied().unwrap_or(0);
        let sitemap_count = self.sources.get("sitemap").copied().unwrap_or(0);
        let complete = complete && seed_links == 0;
        let source = if self.pagelist_found {
            "pagelist"
        } else if seed_links > 0 && sitemap_count < 3 {
            "seed-links"
        } else if self.sitemap_found {
            "sitemap"
        } else if self.sources.contains_key("llms") {
            "llms"
        } else {
            "seed-links"
        };
        let urls: Vec<InvUrl> = kept.into_values().collect();
        let view = ranked(&urls, self.opts.focus, self.opts.seed_query);
        let view_len = view.len();
        let complete = complete && view_len <= self.opts.map_cap;
        let map: Vec<String> = view
            .into_iter()
            .take(self.opts.map_cap)
            .map(|u| u.url.clone())
            .collect();
        InventoryResult {
            urls,
            raw,
            map,
            sources: self.sources,
            requests: self.requests,
            complete,
            filtered: self.filtered,
            apis: self.apis,
            deadline_hit: self.deadline_hit,
            source,
            seed_failure: self.seed_failure,
        }
    }
}

fn ranked<'a>(
    urls: &'a [InvUrl],
    focus: Option<&str>,
    seed_query: Option<&str>,
) -> Vec<&'a InvUrl> {
    let query = focus.or(seed_query);
    let mut candidates: Vec<&InvUrl> = urls
        .iter()
        .filter(|u| match focus {
            Some(q) => Url::parse(&u.url)
                .map(|p| {
                    crate::crawl::score::focus_match(u.title.as_deref().unwrap_or(""), p.path(), q)
                })
                .unwrap_or(false),
            None => true,
        })
        .collect();
    if let Some(q) = query {
        let idf = crate::crawl::score::FocusIdf::from_paths(
            urls.iter()
                .filter_map(|u| Url::parse(&u.url).ok().map(|p| p.path().to_string())),
        );
        let mut scored: Vec<(f64, &InvUrl)> = candidates
            .into_iter()
            .map(|u| {
                let path = Url::parse(&u.url)
                    .map(|p| p.path().to_string())
                    .unwrap_or_default();
                let score = crate::crawl::score::score_candidate_with_idf(
                    u.title.as_deref().unwrap_or(""),
                    &path,
                    Some(q),
                    Some(&idf),
                );
                (score, u)
            })
            .collect();
        scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.1.lastmod.cmp(&a.1.lastmod))
                .then_with(|| a.1.url.cmp(&b.1.url))
        });
        scored.into_iter().map(|(_, u)| u).collect()
    } else {
        candidates.sort_by(|a, b| b.lastmod.cmp(&a.lastmod).then_with(|| a.url.cmp(&b.url)));
        candidates
    }
}

/// A page URL is not an asset. PDFs stay: a crawl may read them.
fn asset(path: &str) -> bool {
    let p = path.to_lowercase();
    [
        ".png", ".jpg", ".jpeg", ".gif", ".svg", ".webp", ".ico", ".css", ".js", ".woff", ".woff2",
        ".ttf", ".mp4", ".mp3", ".zip", ".tar", ".gz",
    ]
    .iter()
    .any(|ext| p.ends_with(ext))
        || p.contains("/login")
        || p.contains("/logout")
        || p.contains("/signin")
}

fn same_host(a: &Url, b: &Url) -> bool {
    match (a.host_str(), b.host_str()) {
        (Some(ah), Some(bh)) => {
            ah.trim_start_matches("www.")
                .eq_ignore_ascii_case(bh.trim_start_matches("www."))
                && a.port_or_known_default() == b.port_or_known_default()
        }
        _ => false,
    }
}

fn rss_item_links(xml: &str) -> Vec<String> {
    let mut links = Vec::new();
    let mut rest = xml;
    while let Some((_, after)) = rest.split_once("<item") {
        let next = after.as_bytes().first().copied();
        if !matches!(next, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n')) {
            rest = after;
            continue;
        }
        let Some((_, after_gt)) = after.split_once('>') else {
            break;
        };
        let (block, tail) = after_gt.split_once("</item>").unwrap_or((after_gt, ""));
        let mut inner = block;
        while let Some((_, after_link)) = inner.split_once("<link") {
            let lnext = after_link.as_bytes().first().copied();
            if !matches!(lnext, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n')) {
                inner = after_link;
                continue;
            }
            let Some((attrs, body)) = after_link.split_once('>') else {
                break;
            };
            if attrs.trim_end().ends_with('/') {
                inner = body;
                continue;
            }
            if let Some((raw, _)) = body.split_once("</link>") {
                let cleaned = raw
                    .trim()
                    .trim_start_matches("<![CDATA[")
                    .trim_end_matches("]]>")
                    .trim()
                    .replace("&amp;", "&");
                if cleaned.starts_with("http://") || cleaned.starts_with("https://") {
                    links.push(cleaned);
                }
            }
            break;
        }
        rest = tail;
    }
    links
}

fn locale_like(seg: &str) -> bool {
    let lower = seg.to_ascii_lowercase();
    crate::crawl::frontier::LOCALE_PREFIXES.contains(&lower.as_str())
}

fn child_locale_ok(loc: &str, seed_locale: Option<&str>) -> bool {
    let Ok(u) = Url::parse(loc) else {
        return true;
    };
    let locales: Vec<&str> = u.path().split('/').filter(|s| locale_like(s)).collect();
    match seed_locale {
        Some(locale) => {
            locales.is_empty() || locales.iter().any(|l| l.eq_ignore_ascii_case(locale))
        }
        None => true,
    }
}

fn first_segment_is(u: &Url, locale: &str) -> bool {
    u.path()
        .split('/')
        .find(|s| !s.is_empty())
        .is_some_and(|s| s.eq_ignore_ascii_case(locale))
}

fn text_of(page: &FetchedPage) -> String {
    let bytes = crate::crawl::sitemap::maybe_gunzip(&page.body);
    String::from_utf8_lossy(&bytes)
        .trim_start_matches('\u{feff}')
        .to_string()
}

fn looks_sitemap(text: &str) -> bool {
    text.contains("<urlset")
        || text.contains("<sitemapindex")
        || text.contains("<url>")
        || text.contains("<sitemap>")
        || text
            .lines()
            .find(|l| !l.trim().is_empty())
            .is_some_and(|l| l.trim_start().starts_with("http"))
}

fn newer(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if a >= b { a } else { b }),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// Markdown links `[title](url)`: the shape `llms.txt` uses for its map.
fn md_links(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while let Some(open) = text[i..].find('[') {
        let open = i + open;
        let Some(close) = text[open..].find("](") else {
            break;
        };
        let close = open + close;
        let Some(end) = text[close + 2..].find(')') else {
            break;
        };
        let end = close + 2 + end;
        let title_start = text[open + 1..close]
            .rfind('[')
            .map_or(open + 1, |rel| open + 1 + rel + 1);
        let title = text[title_start..close].to_string();
        let url = text[close + 2..end]
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_matches('"');
        if url.starts_with("http") || (url.starts_with('/') && !url.starts_with("//")) {
            out.push((title, url.to_string()));
        }
        i = end + 1;
    }
    out
}

fn raw_urls(text: &str) -> Vec<String> {
    text.split(|c: char| c.is_whitespace() || "()[]<>\"'`".contains(c))
        .filter(|s| s.starts_with("http"))
        .map(|s| s.trim_end_matches(['.', ',', ';', ':']).to_string())
        .collect()
}

/// A page-list answer: newline paths (`/en/docs`) or JSON strings carrying
/// paths. GitHub Docs publishes a newline list; another site may publish JSON.
fn pagelist_paths(text: &str) -> Vec<String> {
    let trimmed = text.trim_start();
    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed)
    {
        let mut out = Vec::new();
        collect_paths(&value, &mut out);
        if !out.is_empty() {
            return out;
        }
    }
    trimmed
        .lines()
        .map(str::trim)
        .map(|l| l.trim_matches('"'))
        .filter(|l| l.starts_with('/') || l.starts_with("http"))
        .map(str::to_string)
        .collect()
}

fn collect_paths(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::String(s) if s.starts_with('/') || s.starts_with("http") => {
            out.push(s.clone())
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_paths(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            for item in map.values() {
                collect_paths(item, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rss_item_links_extracts_rss2_and_cdata_links() {
        let xml = r#"<?xml version="1.0"?>
            <rss version="2.0"><channel>
              <item><title>A</title><link>https://example.com/a?x=1&amp;y=2</link></item>
              <item><title>B</title><link><![CDATA[https://example.com/b]]></link></item>
            </channel></rss>"#;
        assert_eq!(
            rss_item_links(xml),
            vec![
                "https://example.com/a?x=1&y=2".to_string(),
                "https://example.com/b".to_string(),
            ]
        );
    }

    #[test]
    fn locale_like_only_matches_known_locale_prefixes() {
        assert!(locale_like("en"));
        assert!(locale_like("en-US"));
        assert!(locale_like("pt-BR"));
        // Technical 2-letter / hyphenated paths must never be mistaken for locales.
        assert!(!locale_like("go"));
        assert!(!locale_like("ai"));
        assert!(!locale_like("js"));
        assert!(!locale_like("ui"));
        assert!(!locale_like("ci-cd"));
    }
}
