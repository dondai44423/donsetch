//! Model tests: pure inference first, then the bounded inventory and the
//! map through a mock fetcher. No test touches the network.

use super::infer::FilterCounts;
use super::infer::{self, InvUrl, SiteKind};
use super::{MapOutcome, MapRequest};
use crate::crawl::sitemap::Robots;
use crate::crawl::{CrawlMode, CrawlOptions, FetchedPage, PageFetcher, StopReason};
use crate::detect::walls::Verdict;
use futures_util::FutureExt;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use url::Url;

fn inv(url: &str) -> InvUrl {
    InvUrl {
        url: url.to_string(),
        lastmod: None,
        source: "sitemap".to_string(),
        title: None,
    }
}

fn pages(items: &[(&str, u16, &str)]) -> HashMap<String, (u16, String)> {
    items
        .iter()
        .map(|(u, status, body)| ((*u).to_string(), (*status, (*body).to_string())))
        .collect()
}

fn fetcher(map: HashMap<String, (u16, String)>) -> (PageFetcher, Arc<Mutex<Vec<String>>>) {
    let hits = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&hits);
    let f: PageFetcher = Arc::new(move |url, lane, _referer, _gate| {
        let page = map.get(&url).cloned();
        let recorded = Arc::clone(&recorded);
        async move {
            recorded
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(url.clone());
            let (status, body) = page.unwrap_or((404, "not found".to_string()));
            FetchedPage {
                lane,
                route: Some(crate::egress::request_route::RequestRoute::direct()),
                url,
                status,
                headers: Vec::new(),
                body: body.into_bytes(),
                verdict: if status == 200 {
                    Verdict::ContentOk
                } else {
                    Verdict::SoftNotFound
                },
                latency: Duration::ZERO,
                cached: false,
                error_hint: None,
                denied: None,
            }
        }
        .boxed()
    });
    (f, hits)
}

fn robots(sitemaps: &[&str]) -> Robots {
    Robots {
        sitemaps: sitemaps.iter().map(|s| (*s).to_string()).collect(),
        ..Robots::default()
    }
}

fn options() -> CrawlOptions {
    CrawlOptions {
        mode: CrawlMode::Map,
        respect_robots: true,
        deadline: Duration::from_secs(30),
        map_cap: 120,
        ..Default::default()
    }
}

async fn run(
    seed: &str,
    map: HashMap<String, (u16, String)>,
    robots: Robots,
    opts: CrawlOptions,
) -> (MapOutcome, Arc<Mutex<Vec<String>>>) {
    let (fetch, hits) = fetcher(map);
    let seed_url = Url::parse(seed).unwrap();
    let outcome = super::map(
        &fetch,
        MapRequest {
            seed: &seed_url,
            requested_seed: seed,
            seed_page: None,
            robots: Some(&robots),
            opts: &opts,
            deadline: Instant::now() + Duration::from_secs(30),
            seed_failure: None,
        },
    )
    .await;
    (outcome, hits)
}

fn urlset(urls: &[&str]) -> String {
    let mut s = String::from("<?xml version=\"1.0\"?><urlset>");
    for u in urls {
        s.push_str(&format!(
            "<url><loc>{u}</loc><lastmod>2026-01-01</lastmod></url>"
        ));
    }
    s.push_str("</urlset>");
    s
}

fn index(children: &[&str]) -> String {
    let mut s = String::from("<?xml version=\"1.0\"?><sitemapindex>");
    for c in children {
        s.push_str(&format!("<sitemap><loc>{c}</loc></sitemap>"));
    }
    s.push_str("</sitemapindex>");
    s
}

#[test]
fn dates_are_slots_and_years_are_sections() {
    let seed = Url::parse("https://blog.example/").unwrap();
    let urls: Vec<InvUrl> = [
        "https://blog.example/2026/Nov/9/a/",
        "https://blog.example/2026/Nov/9/b/",
        "https://blog.example/2025/Dec/31/c/",
        "https://blog.example/2025/Dec/30/d/",
    ]
    .iter()
    .map(|u| inv(u))
    .collect();
    let built = infer::build(&urls, &seed);
    assert_eq!(built.site_kind, SiteKind::Blog);
    assert!(built.sections.iter().any(|s| s.path == "2026" && s.date));
    assert!(built.families.iter().any(|f| f.template == ":v"));
    assert_eq!(built.urls, 4);
}

#[test]
fn a_docs_hub_lands_on_its_product_sections() {
    let seed = Url::parse("https://docs.example/en/").unwrap();
    let mut urls = Vec::new();
    for section in [
        "html",
        "css",
        "javascript",
        "api",
        "http",
        "svg",
        "webassembly",
        "glossary",
    ] {
        for i in 0..4 {
            urls.push(inv(&format!(
                "https://docs.example/en/docs/{section}/page-{i}"
            )));
        }
    }
    let built = infer::build(&urls, &seed);
    assert!(built.sections.iter().any(|s| s.path == "en/docs/html"));
    assert_eq!(built.sections.len(), 8);
}

#[test]
fn the_same_inventory_hashes_the_same() {
    let seed = Url::parse("https://example.com/").unwrap();
    let urls = vec![
        inv("https://example.com/docs/a"),
        inv("https://example.com/docs/b"),
    ];
    let a = infer::build(&urls, &seed);
    let b = infer::build(&urls, &seed);
    assert_eq!(a.inventory_hash, b.inventory_hash);
    assert_eq!(a.families.len(), b.families.len());
}

#[tokio::test]
async fn a_sitemap_is_the_inventory_and_the_seed_is_not_fetched() {
    let sitemap = "https://example.com/sitemap.xml";
    let body = urlset(&[
        "https://example.com/docs/a",
        "https://example.com/docs/b",
        "https://example.com/blog/one",
    ]);
    let map = pages(&[
        ("https://example.com/llms.txt", 404, "not found"),
        (sitemap, 200, &body),
        (
            "https://example.com/",
            200,
            "<html>should not be read</html>",
        ),
    ]);
    let (out, hits) = run("https://example.com/", map, robots(&[sitemap]), options()).await;
    assert_eq!(out.summary.urls, 3, "{:?}", out.summary);
    assert!(out.summary.complete);
    assert_eq!(out.summary.requests, 2, "{:?}", hits.lock().unwrap());
    assert_eq!(out.inventory.source, "sitemap");
    assert_eq!(out.map.len(), 3);
    assert!(out.summary.dossier_saved);
    let hits = hits.lock().unwrap().clone();
    assert_eq!(
        hits,
        vec![
            "https://example.com/llms.txt".to_string(),
            sitemap.to_string()
        ]
    );
}

#[tokio::test]
async fn a_page_list_is_the_inventory() {
    let llms = "# Docs\n\n* [Page List API](https://example.com/api/pagelist): all pages\n";
    let list = "/en/docs/a\n/en/docs/b\n";
    let map = pages(&[
        ("https://example.com/llms.txt", 200, llms),
        ("https://example.com/api/pagelist", 200, list),
        (
            "https://example.com/",
            200,
            "<html>should not be read</html>",
        ),
    ]);
    let (out, hits) = run("https://example.com/", map, Robots::default(), options()).await;
    assert_eq!(out.summary.urls, 2, "{:?}", out.summary);
    assert!(out.summary.complete);
    assert_eq!(out.inventory.source, "pagelist");
    assert_eq!(out.summary.requests, 2, "{:?}", hits.lock().unwrap());
    assert!(
        !hits
            .lock()
            .unwrap()
            .contains(&"https://example.com/".to_string())
    );
}

#[tokio::test]
async fn a_sitemap_index_reads_the_seed_locale_child_only() {
    let idx = "https://example.com/sitemap.xml";
    let en = "https://example.com/sitemaps/en-us/sitemap.xml";
    let de = "https://example.com/sitemaps/de/sitemap.xml";
    let map = pages(&[
        ("https://example.com/en-US/llms.txt", 404, "not found"),
        (idx, 200, &index(&[en, de])),
        (
            en,
            200,
            &urlset(&[
                "https://example.com/en-US/docs/a",
                "https://example.com/en-US/docs/b",
            ]),
        ),
        (de, 200, &urlset(&["https://example.com/de/docs/a"])),
    ]);
    let (out, hits) = run("https://example.com/en-US/", map, robots(&[idx]), options()).await;
    assert_eq!(out.summary.urls, 2, "{:?}", out.summary);
    assert!(out.summary.complete);
    assert!(!hits.lock().unwrap().contains(&de.to_string()));
    assert_eq!(out.summary.requests, 3);
}

#[tokio::test]
async fn seed_links_are_the_fallback() {
    let seed = "https://links.example/";
    let html = r#"<html><body>
        <a href="/docs/a">A</a>
        <a href="/docs/b">B</a>
        <a href="/about">About</a>
        </body></html>"#;
    let map = pages(&[
        ("https://links.example/llms.txt", 404, "not found"),
        ("https://links.example/sitemap.xml", 404, "not found"),
        ("https://links.example/sitemap_index.xml", 404, "not found"),
        (seed, 200, html),
    ]);
    let (out, _hits) = run(seed, map, Robots::default(), options()).await;
    assert_eq!(out.summary.urls, 3, "{:?}", out.summary);
    assert!(!out.summary.complete);
    assert_eq!(out.inventory.source, "seed-links");
    assert!(out.seed_failure.is_none());
    assert_eq!(out.summary.requests, 4);
}

#[tokio::test]
async fn a_dead_seed_with_no_map_is_a_failure() {
    let seed = "https://dead.example/";
    let map = pages(&[
        ("https://dead.example/llms.txt", 404, "not found"),
        ("https://dead.example/sitemap.xml", 404, "not found"),
        ("https://dead.example/sitemap_index.xml", 404, "not found"),
        (seed, 404, "not found"),
    ]);
    let (out, _hits) = run(seed, map, Robots::default(), options()).await;
    assert!(out.map.is_empty());
    assert_eq!(out.stop, StopReason::FrontierEmpty);
    let failure = out.seed_failure.expect("a dead seed is a failure");
    assert_eq!(failure.status, 404);
}

#[tokio::test]
async fn locale_variants_collapse_to_the_seed_locale() {
    let sitemap = "https://example.com/sitemap.xml";
    let body = urlset(&[
        "https://example.com/en-US/docs/a",
        "https://example.com/de/docs/a",
        "https://example.com/docs/a",
    ]);
    let map = pages(&[
        ("https://example.com/llms.txt", 404, "not found"),
        (sitemap, 200, &body),
    ]);
    let mut opts = options();
    opts.include_paths = vec!["/*".to_string()];
    let (out, _hits) = run("https://example.com/en-US/", map, robots(&[sitemap]), opts).await;
    assert_eq!(out.summary.urls, 1, "{:?}", out.summary);
    assert_eq!(out.map, vec!["https://example.com/en-US/docs/a"]);
}

#[tokio::test]
async fn a_deadline_stops_before_a_read() {
    let (fetch, hits) = fetcher(HashMap::new());
    let seed = Url::parse("https://slow.example/").unwrap();
    let opts = options();
    let out = super::map(
        &fetch,
        MapRequest {
            seed: &seed,
            requested_seed: "https://slow.example/",
            seed_page: None,
            robots: Some(&Robots::default()),
            opts: &opts,
            deadline: Instant::now(),
            seed_failure: None,
        },
    )
    .await;
    assert_eq!(out.stop, StopReason::Deadline);
    assert!(out.map.is_empty());
    assert!(hits.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_dossier_remembers_the_previous_map() {
    let sitemap = "https://dossier.example/sitemap.xml";
    let body = urlset(&["https://dossier.example/docs/a"]);
    let map = pages(&[
        ("https://dossier.example/llms.txt", 404, "not found"),
        (sitemap, 200, &body),
    ]);
    let (first, _) = run(
        "https://dossier.example/",
        map.clone(),
        robots(&[sitemap]),
        options(),
    )
    .await;
    assert!(first.summary.previous.is_none());
    assert!(first.summary.dossier_saved);
    let (second, _) = run(
        "https://dossier.example/",
        map,
        robots(&[sitemap]),
        options(),
    )
    .await;
    let previous = second.summary.previous.expect("second map sees the first");
    assert!(!previous.changed);
    assert!(super::dossier::load("dossier.example").is_some());
}

#[test]
fn filter_counts_add_up() {
    let f = FilterCounts {
        robots: 1,
        rules: 2,
        scope: 3,
        locale: 4,
        assets: 5,
        other: 6,
    };
    assert_eq!(f.total(), 21);
}

#[tokio::test]
async fn a_sitemap_index_with_zero_in_scope_urls_falls_back_to_the_seed() {
    let seed = "https://registry.example/providers/aws/docs";
    let idx = "https://registry.example/sitemap.xml";
    let s1 = "https://registry.example/sitemaps/1.xml";
    let s2 = "https://registry.example/sitemaps/2.xml";
    let s3 = "https://registry.example/sitemaps/3.xml";
    let s4 = "https://registry.example/sitemaps/4.xml";
    let seed_html = r#"<html><body>
        <a href="/providers/aws/docs/overview">Overview</a>
        <a href="/providers/aws/docs/guides/vpc">VPC Guide</a>
    </body></html>"#;
    let map = pages(&[
        (
            "https://registry.example/providers/aws/llms.txt",
            404,
            "not found",
        ),
        ("https://registry.example/llms.txt", 404, "not found"),
        (idx, 200, &index(&[s1, s2, s3, s4])),
        (
            s1,
            200,
            &urlset(&["https://registry.example/modules/other/a"]),
        ),
        (
            s2,
            200,
            &urlset(&["https://registry.example/modules/other/b"]),
        ),
        (
            s3,
            200,
            &urlset(&["https://registry.example/modules/other/c"]),
        ),
        (
            s4,
            200,
            &urlset(&["https://registry.example/modules/other/d"]),
        ),
        (seed, 200, seed_html),
    ]);
    let (out, _hits) = run(seed, map, robots(&[idx]), options()).await;
    assert_eq!(out.inventory.source, "seed-links");
    assert_eq!(out.summary.urls, 2, "{:?}", out.summary);
}

#[tokio::test]
async fn standalone_seed_with_no_same_host_links_keeps_seed_in_inventory() {
    let seed = "https://standalone.example/";
    let html = r#"<html><body><h1>Example Domain</h1><p>This domain is for use in documentation examples.</p><a href="https://iana.org/domains">More info</a></body></html>"#;
    let map = pages(&[
        ("https://standalone.example/llms.txt", 404, "not found"),
        ("https://standalone.example/sitemap.xml", 404, "not found"),
        (
            "https://standalone.example/sitemap_index.xml",
            404,
            "not found",
        ),
        (seed, 200, html),
    ]);
    let (out, _hits) = run(seed, map, Robots::default(), options()).await;
    assert_eq!(out.inventory.source, "seed-links");
    assert_eq!(out.summary.urls, 1, "{:?}", out.summary);
    assert_eq!(out.map, vec![seed.to_string()]);
}

#[tokio::test]
async fn rich_llms_txt_without_robots_sitemap_skips_conventional_probes() {
    let mut llms = String::from("# Docs\n\n[note] intro before links\n");
    for i in 0..14 {
        llms.push_str(&format!(
            "- [Page {i}](https://llmsonly.example/docs/p-{i}.md)\n"
        ));
    }
    // Also exercise root-relative links and a preceding bracket token on the same line.
    llms.push_str("- [new] [Relative Guide](/docs/relative.md)\n");
    let map = pages(&[
        ("https://llmsonly.example/llms.txt", 200, &llms),
        ("https://llmsonly.example/sitemap.xml", 404, "not found"),
        (
            "https://llmsonly.example/sitemap_index.xml",
            404,
            "not found",
        ),
    ]);
    let (out, hits) = run(
        "https://llmsonly.example/docs/",
        map,
        Robots::default(),
        options(),
    )
    .await;
    assert_eq!(out.inventory.source, "llms");
    assert_eq!(out.summary.urls, 15, "{:?}", out.summary);
    assert_eq!(out.summary.requests, 1, "{:?}", hits.lock().unwrap());
    assert_eq!(
        *hits.lock().unwrap(),
        vec!["https://llmsonly.example/llms.txt".to_string()]
    );
    let rel = out
        .urls
        .iter()
        .find(|u| u.url == "https://llmsonly.example/docs/relative.md")
        .expect("root-relative llms.txt link should resolve against origin");
    assert_eq!(rel.title.as_deref(), Some("Relative Guide"));
}

#[tokio::test]
async fn rich_llms_txt_still_reads_robots_declared_sitemap() {
    let mut llms = String::from("# Docs\n\n");
    for i in 0..16 {
        llms.push_str(&format!("- [Page {i}](https://both.example/docs/p-{i})\n"));
    }
    let sitemap = "https://both.example/sitemap.xml";
    let body = urlset(&[
        "https://both.example/docs/p-0",
        "https://both.example/docs/from-sitemap",
    ]);
    let map = pages(&[
        ("https://both.example/llms.txt", 200, &llms),
        (sitemap, 200, &body),
    ]);
    let (out, hits) = run(
        "https://both.example/docs/",
        map,
        robots(&[sitemap]),
        options(),
    )
    .await;
    assert_eq!(out.summary.requests, 2, "{:?}", hits.lock().unwrap());
    assert!(
        out.urls
            .iter()
            .any(|u| u.url == "https://both.example/docs/from-sitemap")
    );
}

#[tokio::test]
async fn small_llms_txt_still_probes_conventional_sitemap() {
    let llms =
        "# Docs\n\n- [One](https://stub.example/docs/a)\n- [Two](https://stub.example/docs/b)\n";
    let sitemap = "https://stub.example/sitemap.xml";
    let body = urlset(&[
        "https://stub.example/docs/a",
        "https://stub.example/docs/b",
        "https://stub.example/docs/c",
    ]);
    let map = pages(&[
        ("https://stub.example/llms.txt", 200, llms),
        (sitemap, 200, &body),
    ]);
    let (out, hits) = run(
        "https://stub.example/docs/",
        map,
        Robots::default(),
        options(),
    )
    .await;
    assert_eq!(out.summary.requests, 2, "{:?}", hits.lock().unwrap());
    assert_eq!(out.summary.urls, 3, "{:?}", out.summary);
    assert!(
        out.urls
            .iter()
            .any(|u| u.url == "https://stub.example/docs/c")
    );
}

#[tokio::test]
async fn sitemap_index_children_fetch_in_parallel_within_budget() {
    let idx = "https://parallel.example/sitemap.xml";
    let c1 = "https://parallel.example/sitemaps/1.xml";
    let c2 = "https://parallel.example/sitemaps/2.xml";
    let c3 = "https://parallel.example/sitemaps/3.xml";
    let map = pages(&[
        ("https://parallel.example/llms.txt", 404, "not found"),
        (idx, 200, &index(&[c1, c2, c3])),
        (c1, 200, &urlset(&["https://parallel.example/docs/a"])),
        (c2, 200, &urlset(&["https://parallel.example/docs/b"])),
        (c3, 200, &urlset(&["https://parallel.example/docs/c"])),
    ]);
    // Both c1 and c2 must arrive at the barrier concurrently; sequential fetches would time out.
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let hits = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&hits);
    let fetch: PageFetcher = Arc::new(move |url, lane, _referer, _gate| {
        let page = map.get(&url).cloned();
        let recorded = Arc::clone(&recorded);
        let barrier = Arc::clone(&barrier);
        async move {
            recorded
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(url.clone());
            if url == c1 || url == c2 {
                tokio::time::timeout(Duration::from_secs(2), barrier.wait())
                    .await
                    .expect("sitemap index children must be fetched concurrently");
            }
            let (status, body) = page.unwrap_or((404, "not found".to_string()));
            FetchedPage {
                lane,
                route: Some(crate::egress::request_route::RequestRoute::direct()),
                url,
                status,
                headers: Vec::new(),
                body: body.into_bytes(),
                verdict: if status == 200 {
                    Verdict::ContentOk
                } else {
                    Verdict::SoftNotFound
                },
                latency: Duration::ZERO,
                cached: false,
                error_hint: None,
                denied: None,
            }
        }
        .boxed()
    });
    let seed = Url::parse("https://parallel.example/").unwrap();
    let r = robots(&[idx]);
    let opts = options();
    let out = super::map(
        &fetch,
        MapRequest {
            seed: &seed,
            requested_seed: "https://parallel.example/",
            seed_page: None,
            robots: Some(&r),
            opts: &opts,
            deadline: Instant::now() + Duration::from_secs(30),
            seed_failure: None,
        },
    )
    .await;
    // Budget is 4: llms.txt (1) + index (2) + c1 & c2 in parallel (3, 4); c3 stays queued.
    assert_eq!(out.summary.requests, 4, "{:?}", hits.lock().unwrap());
    assert_eq!(out.summary.urls, 2, "{:?}", out.summary);
    assert!(!out.summary.complete);
    assert!(!hits.lock().unwrap().contains(&c3.to_string()));
}

#[tokio::test]
async fn map_focus_matches_llms_title_when_url_slug_differs() {
    let llms = "\
# CSS Docs
- [Flexbox Layout Guide](https://css.example/guides/topic-1)
- [Grid Layout Guide](https://css.example/guides/topic-2)
";
    let map = pages(&[
        ("https://css.example/llms.txt", 200, llms),
        ("https://css.example/sitemap.xml", 404, "not found"),
        ("https://css.example/sitemap_index.xml", 404, "not found"),
    ]);
    let mut opts = options();
    opts.focus = Some("flexbox".to_string());
    let (out, _hits) = run("https://css.example/", map, Robots::default(), opts).await;
    assert_eq!(out.map, vec!["https://css.example/guides/topic-1"]);
}
