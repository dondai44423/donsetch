//! SERP parsers : one per engine, scraper-based, with
//! layered fallbacks. A parse that yields <3 hits counts
//! as engine failure (the health system hears about it).

use base64::Engine as _;
use base64::alphabet;
use base64::engine::general_purpose::{GeneralPurpose, PAD_INDIFFERENT};
use scraper::{Html, Selector};

pub mod google_wml;

/// One raw hit from one engine.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub rank: usize,
    /// ISO date when the source carries one (news vertical).
    pub published: Option<String>,
}

/// The element's visible text as a reader sees it: an inline tag adds no
/// space of its own, so `<b>select</b>!` reads `select!` and
/// `proxy_<b>pass</b>` reads `proxy_pass`; a block boundary or a `<br>`
/// separates words. Script and style subtrees are never text.
fn text(el: scraper::ElementRef) -> String {
    text_excluding(el, None)
}

fn text_excluding(el: scraper::ElementRef, skip: Option<ego_tree::NodeId>) -> String {
    // Engines bold the query's words, and every bold run is its own text
    // node. Joining nodes with a space (the extractor's shape) printed
    // "select ! macro" and "proxy _ pass" into every snippet.
    use scraper::Node;
    const INVISIBLE: &[&str] = &[
        "script", "style", "noscript", "template", "svg", "canvas", "iframe", "object", "embed",
    ];
    const BLOCK: &[&str] = &[
        "address",
        "article",
        "aside",
        "blockquote",
        "br",
        "dd",
        "div",
        "dl",
        "dt",
        "figcaption",
        "figure",
        "footer",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "header",
        "hr",
        "li",
        "ol",
        "p",
        "pre",
        "section",
        "table",
        "td",
        "th",
        "tr",
        "ul",
    ];
    enum Step<'a> {
        Visit(ego_tree::NodeRef<'a, Node>),
        Gap,
    }
    let mut buf = String::new();
    let mut stack: Vec<Step> = el.children().rev().map(Step::Visit).collect();
    while let Some(step) = stack.pop() {
        match step {
            Step::Gap => buf.push(' '),
            Step::Visit(n) => match n.value() {
                Node::Text(t) => buf.push_str(t),
                Node::Element(e) => {
                    if INVISIBLE.contains(&e.name()) || Some(n.id()) == skip {
                        continue;
                    }
                    let block = BLOCK.contains(&e.name());
                    if block {
                        stack.push(Step::Gap);
                    }
                    stack.extend(n.children().rev().map(Step::Visit));
                    if block {
                        stack.push(Step::Gap);
                    }
                }
                _ => {}
            },
        }
    }
    buf.split_whitespace().collect::<Vec<_>>().join(" ")
}

macro_rules! static_sel {
    ($css:literal) => {{
        static SEL: std::sync::LazyLock<Selector> =
            std::sync::LazyLock::new(|| Selector::parse($css).expect("static selector"));
        &*SEL
    }};
}

/// A relative result link belongs to the engine that supplied it. An absolute
/// link may just mention the engine in a path or a query parameter.
fn engine_link(href: &str, domain: &str) -> Option<url::Url> {
    let url = if href.starts_with("//") {
        url::Url::parse(&format!("https:{href}"))
    } else if href.starts_with('/') {
        url::Url::parse(&format!("https://{domain}{href}"))
    } else {
        url::Url::parse(href)
    }
    .ok()?;
    let host = url.host_str()?.trim_end_matches('.');
    (host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|prefix| prefix.ends_with('.')))
    .then_some(url)
}

/// Decode DuckDuckGo's redirect and the equivalent Lite result link.
fn decode_ddg(href: &str) -> String {
    if href.contains("uddg=")
        && let Some(url) = engine_link(href, "duckduckgo.com")
        && matches!(
            url.path().trim_end_matches('/'),
            "/l" | "/lite" | "/html" | ""
        )
        && let Some((_, target)) = url.query_pairs().find(|(key, _)| key == "uddg")
        && (target.starts_with("https://") || target.starts_with("http://"))
    {
        return target.into_owned();
    }
    href.to_string()
}

fn urlencoding_decode(s: &str) -> Result<String, ()> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).map_err(|_| ())?;
            let v = u8::from_str_radix(hex, 16).map_err(|_| ())?;
            out.push(v);
            i += 3;
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

/// Bing redirect links: /ck/a?...&u=a1aHR0cHM... (base64url
/// after the "a1" prefix).
pub(super) fn decode_bing(href: &str) -> String {
    if href.contains("/ck/a")
        && let Some(url) = engine_link(href, "bing.com")
        && url.path().trim_end_matches('/') == "/ck/a"
    {
        // An undecodable stub is not a result.
        return url
            .query_pairs()
            .find(|(key, _)| key == "u")
            .and_then(|(_, value)| base64url_decode(value.strip_prefix("a1")?))
            .filter(|target| target.starts_with("https://") || target.starts_with("http://"))
            .unwrap_or_default();
    }
    href.to_string()
}

/// base64url (RFC 4648 section 5), padded or not, decoded to UTF-8.
/// `None` when the input is not base64url or not UTF-8.
fn base64url_decode(s: &str) -> Option<String> {
    // Lenient on purpose, matching the hand-rolled decoder this
    // replaced: Bing's `u=` value is third-party data, seen both with
    // and without `=`, and nonzero unused bits in the last symbol do
    // not change the bytes a URL decodes to.
    const BING_URL_SAFE: GeneralPurpose = GeneralPurpose::new(
        &alphabet::URL_SAFE,
        PAD_INDIFFERENT.with_decode_allow_trailing_bits(true),
    );
    let bytes = BING_URL_SAFE.decode(s).ok()?;
    String::from_utf8(bytes).ok()
}

/// Check if a URL is a search engine results page (SERP).
/// These should never appear as search results : they leak
/// through parsers when redirect decoding fails or when
/// broad selectors match pagination/header links.
pub(crate) fn is_serp_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| is_serp(&url))
}

/// Match the endpoint itself. A publisher such as developers.google.com
/// also owns pages under /search, and links can name an engine in a query.
pub(super) fn is_serp(url: &url::Url) -> bool {
    let host = url.host_str().unwrap_or_default().trim_end_matches('.');
    let host = host.strip_prefix("www.").unwrap_or(host);
    let path = url.path().to_ascii_lowercase();
    let route = path.trim_end_matches('/');
    match host {
        "r.search.yahoo.com"
        | "rd.search.yahoo.com"
        | "lite.duckduckgo.com"
        | "html.duckduckgo.com"
        | "scholar.google.com" => true,
        "search.yahoo.com" => matches!(route, "/search" | "/yhs/search"),
        "google.com" => matches!(route, "/search" | "/scholar"),
        "bing.com" | "cn.bing.com" => matches!(route, "/search" | "/ck/a"),
        "duckduckgo.com" => {
            matches!(route, "/l" | "/search" | "/html" | "/lite")
                || (route.is_empty() && url.query_pairs().any(|(key, _)| key == "q"))
        }
        "yandex.com" | "yandex.ru" | "m.yandex.com" | "m.yandex.ru" => {
            matches!(route, "/search" | "/search/site" | "/search/touch")
        }
        "news.google.com" | "search.brave.com" | "mojeek.com" => route == "/search",
        _ => false,
    }
}

pub fn parse(engine: &str, html: &str) -> Vec<Hit> {
    parse_with_instant(engine, html, "").0
}

/// One DOM parse feeds both the organic hit list and the C5
/// instant layer. html5ever on a multi-MB SERP is the expensive
/// part; doing it twice per engine was pure waste.
///
/// `page_url` is the SERP's own address: the shape fallback needs it to
/// resolve relative links and to know the page's host. Known selectors are
/// tried first (precise, cheap); when they yield nothing the document's shape
/// answers instead, so a restyle costs results, never the source.
pub fn parse_with_instant(
    engine: &str,
    html: &str,
    page_url: &str,
) -> (Vec<Hit>, Option<super::instant::InstantAnswer>) {
    let doc = Html::parse_document(html);
    let mut hits = match engine {
        "brave" => parse_brave(&doc),
        "google" => google_wml::parse(&doc),
        "bing" => parse_bing(&doc),
        // DDG primary is now lite : the html endpoint serves a
        // CAPTCHA challenge to proxy IPs.  parse_ddg (html parser)
        // is kept for the ddg_html fallback engine.
        "ddg" => parse_ddg_lite(&doc),
        "ddg_lite" => parse_ddg_lite(&doc),
        "ddg_html" => parse_ddg(&doc),
        "mojeek" => parse_mojeek(&doc),
        "yahoo" => parse_yahoo(&doc),
        "yandex" => parse_yandex(&doc),
        _ => Vec::new(),
    };
    // Filter out SERP URLs that leaked through parsers (e.g.
    // search.yahoo.com/search pagination links, undecoded
    // r.search.yahoo.com redirects, bing.com/ck/a stubs).
    hits.retain(|h| !is_serp_url(&h.url));
    // Selector rot insurance: a parser that finds fewer than three results on a
    // page that visibly contains a list has met a restyle, not an empty SERP.
    if hits.len() < 3 && !page_url.is_empty() {
        let shaped = shape_extract_doc(&doc, page_url);
        if shaped.len() > hits.len() {
            hits = shaped;
        }
    }
    // The block is page content; the caller decides whether to ask for it.
    let instant = if crate::config::cfg().search.serp_instant {
        super::instant::parse_instant_doc(engine, &doc)
    } else {
        None
    };
    if hits.is_empty() && crate::config::cfg().debug.search {
        let dump = std::env::temp_dir().join(format!("donseek_debug_{engine}.html"));
        let dump = dump.to_string_lossy().into_owned();
        let _ = std::fs::write(&dump, html);
        crate::diag!(
            "[donseek] {engine}: 0 hits, dumped {len} bytes to {dump}",
            len = html.len()
        );
    }
    (hits, instant)
}

fn parse_brave(doc: &Html) -> Vec<Hit> {
    let blocks = static_sel!(r#"div[data-type="web"]"#);
    let link = static_sel!("a[href]");
    let title = static_sel!(".title");
    let snippet = static_sel!(".generic-snippet");
    let mut hits = Vec::new();
    for (rank, block) in doc.select(blocks).enumerate() {
        let Some(a) = block.select(link).next() else {
            continue;
        };
        let url = a.value().attr("href").unwrap_or("").to_string();
        if !url.starts_with("http") {
            continue;
        }
        let Some(heading) = a
            .select(title)
            .next()
            .or_else(|| block.select(title).next())
        else {
            continue;
        };
        let t = text(heading);
        // Exclude the title node itself. Its words can also be part of a
        // claim and leading punctuation can be the sign of a number.
        let snip = block
            .select(snippet)
            .find(|el| el.id() != heading.id())
            .map(|el| text_excluding(el, Some(heading.id())))
            .unwrap_or_default();
        if !t.is_empty() {
            hits.push(Hit {
                title: t,
                url,
                snippet: snip,
                rank,
                published: None,
            });
        }
    }
    hits
}

fn parse_bing(doc: &Html) -> Vec<Hit> {
    let items = static_sel!("li.b_algo");
    // Keep the title link and the attribution link separate. A grouped
    // selector returns matches in document order, not selector-preference
    // order; Bing places `a.tilk` (site + breadcrumb) before `h2 a`, so the
    // old grouped selector silently used the breadcrumb as both URL and
    // title on every result.
    let title_link = static_sel!("h2 a");
    let fallback_link = static_sel!("a.tilk, a[data-h]");
    let any_link = static_sel!("a[href]");
    // Primary: .b_caption p; fallback: .b_lineclamp*, [data-text]
    let cap =
        static_sel!(".b_caption p, .b_lineclamp2, .b_lineclamp3, .b_lineclamp4, p[data-text]");
    let h2 = static_sel!("h2");
    let mut hits = Vec::new();
    for (rank, li) in doc.select(items).enumerate() {
        let Some(a) = li
            .select(title_link)
            .next()
            .or_else(|| li.select(fallback_link).next())
            .or_else(|| li.select(any_link).next())
        else {
            continue;
        };
        let url = decode_bing(a.value().attr("href").unwrap_or(""));
        if !url.starts_with("http") {
            continue;
        }
        let title = text(a);
        // Fallback: if the link text is empty, try h2.
        let title = if title.is_empty() {
            li.select(h2).next().map(text).unwrap_or_default()
        } else {
            title
        };
        let snippet = li.select(cap).next().map(text).unwrap_or_default();
        if !title.is_empty() {
            hits.push(Hit {
                title,
                url,
                snippet,
                rank,
                published: None,
            });
        }
    }
    hits
}

fn parse_ddg(doc: &Html) -> Vec<Hit> {
    ddg_rows(
        doc,
        static_sel!(".result, .result__body, a.result__a, .result__snippet"),
        static_sel!("a.result__a"),
        static_sel!(".result__snippet"),
    )
}

fn parse_ddg_lite(doc: &Html) -> Vec<Hit> {
    ddg_rows(
        doc,
        static_sel!("table, a.result-link, td.result-snippet"),
        static_sel!("a.result-link"),
        static_sel!("td.result-snippet"),
    )
}

/// A missing description must leave its own result empty. Pairing separate
/// arrays by rank would shift all following descriptions onto other URLs.
fn ddg_rows(doc: &Html, rows: &Selector, link: &Selector, snippet: &Selector) -> Vec<Hit> {
    let mut hits = Vec::new();
    let mut rank = 0;
    let mut pending: Option<&mut Hit> = None;
    for a in doc.select(rows) {
        if !link.matches(&a) {
            // Entering a new result container also closes the previous
            // record, even when this one has no title link.
            if let Some(hit) = pending.take()
                && snippet.matches(&a)
            {
                hit.snippet = text(a);
            }
            continue;
        }
        pending = None;
        rank += 1;
        let url = decode_ddg(a.value().attr("href").unwrap_or(""));
        if !url.starts_with("http") {
            continue;
        }
        hits.push(Hit {
            title: text(a),
            url,
            snippet: String::new(),
            rank: rank - 1,
            published: None,
        });
        pending = hits.last_mut();
    }
    hits
}

fn parse_yandex(doc: &Html) -> Vec<Hit> {
    let items = static_sel!("li.serp-item");
    let link = static_sel!("h3 a.b-serp-item__title-link");
    let cap = static_sel!(".b-serp-item__text");
    let mut hits = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in doc.select(items) {
        let Some(a) = item.select(link).next() else {
            continue;
        };
        let href = a.value().attr("href").unwrap_or_default();
        let Ok(url) = url::Url::parse(href) else {
            continue;
        };
        if !matches!(url.scheme(), "http" | "https")
            || is_serp_url(href)
            || !seen.insert(super::rank::norm_key(href))
        {
            continue;
        }
        let title = text(a);
        if title.trim().is_empty() {
            continue;
        }
        hits.push(Hit {
            title,
            url: href.to_string(),
            snippet: item.select(cap).next().map(text).unwrap_or_default(),
            rank: hits.len(),
            published: None,
        });
    }
    hits
}

fn parse_mojeek(doc: &Html) -> Vec<Hit> {
    // Mojeek: <li><a class="ob">breadcrumb</a>
    //         <h2><a class="title" href>real title</a></h2>
    //         <p class="s">snippet</p></li>
    let items = static_sel!("ul.results-standard li");
    let link = static_sel!("h2 a.title, h2 a");
    let cap = static_sel!("p.s");
    let mut hits = Vec::new();
    for (rank, li) in doc.select(items).enumerate() {
        let Some(a) = li.select(link).next() else {
            continue;
        };
        let url = a.value().attr("href").unwrap_or("").to_string();
        if !url.starts_with("http") {
            continue;
        }
        let title = text(a);
        if title.is_empty() {
            continue;
        }
        hits.push(Hit {
            title,
            url,
            snippet: li.select(cap).next().map(text).unwrap_or_default(),
            rank,
            published: None,
        });
    }
    hits
}

/// A sponsored result's click-through: Yahoo serves Bing's ads in its list, and
/// the link is Bing's `/aclick` redirect, not a page. It is not an answer to
/// anything the user asked, so it is dropped where the redirect is decoded.
fn is_ad_click(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        u.host_str()
            .is_some_and(|h| h == "bing.com" || h.ends_with(".bing.com"))
            && u.path().starts_with("/aclick")
    })
}

/// Yahoo's r.search and rd.search hosts carry the target in RU= or _url=.
fn decode_yahoo(href: &str) -> String {
    if engine_link(href, "search.yahoo.com").is_none() {
        return href.to_string();
    }
    // Try RU= parameter (most common). Yahoo uses ; as a
    // separator in redirect URLs, so strip at ; or &.
    if let Some((_, ru)) = href.split_once("RU=") {
        let raw = ru.split(['&', ';']).next().unwrap_or(ru);
        if let Ok(decoded) = urlencoding_decode(raw)
            && decoded.starts_with("http")
        {
            return if is_ad_click(&decoded) {
                String::new()
            } else {
                strip_yahoo_tracking(&decoded)
            };
        }
    }
    // Try _url= parameter.
    if let Some((_, url)) = href.split_once("_url=") {
        let raw = url.split(['&', ';']).next().unwrap_or(url);
        if let Ok(decoded) = urlencoding_decode(raw)
            && decoded.starts_with("http")
        {
            return if is_ad_click(&decoded) {
                String::new()
            } else {
                strip_yahoo_tracking(&decoded)
            };
        }
    }
    // Can't decode : return empty so the parser's `starts_with("http")`
    // check filters it out. Previously this returned the raw Yahoo
    // SERP URL, which leaked search.yahoo.com/search?p=... as a result.
    String::new()
}

/// Strip Yahoo tracking suffixes (/RK=, /RS=, /RV=) that
/// Yahoo embeds inside the URL-encoded RU= value. These are
/// not part of the real URL and would break consensus matching.
pub(super) fn strip_yahoo_tracking(url: &str) -> String {
    if let Some(idx) = ["/RK=", "/RS=", "/RV="]
        .iter()
        .filter_map(|marker| url.find(marker))
        .min()
    {
        return url[..idx].to_string();
    }
    url.to_string()
}

fn parse_yahoo(doc: &Html) -> Vec<Hit> {
    // Yahoo SERP selectors with fallbacks.
    let items = static_sel!("div.dd.algo, li div.algo, div.algo, div.compTitle");
    let link = static_sel!("h3.title a, h3 a, a.title, a[data-mat]");
    let cap = static_sel!(".compText, .compText a, p");
    let h3 = static_sel!("h3");
    let a_gen = static_sel!("a[href]");
    let mut hits = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in doc.select(items) {
        let Some(a) = item
            .select(link)
            .next()
            .or_else(|| item.select(a_gen).next())
        else {
            continue;
        };
        let url = decode_yahoo(a.value().attr("href").unwrap_or(""));
        if !url.starts_with("http") {
            continue;
        }
        // Yahoo nests the breadcrumb and the h3 inside the same outer link.
        // `text(a)` therefore concatenates site name + URL + real title. Use
        // the dedicated heading first and retain the outer text only as a
        // fallback for older layouts without an h3.
        let heading = item.select(h3).next().map(text).unwrap_or_default();
        let title = if heading.is_empty() { text(a) } else { heading };
        let snippet = item.select(cap).next().map(text).unwrap_or_default();
        // Layout fallbacks can select both a result and its nested title.
        // Count the organic page once, before assigning its source rank.
        if !title.is_empty() && seen.insert(super::rank::norm_key(&url)) {
            hits.push(Hit {
                title,
                url,
                snippet,
                rank: hits.len(),
                published: None,
            });
        }
    }
    hits
}

/// Engine URL builders.
pub fn serp_url(engine: &str, query: &str) -> Option<String> {
    serp_url_in(engine, query, None)
}

/// The same URL with the language the caller stated. No language or market is
/// inferred from the query's script. A language parameter is sent where the
/// source accepts one; a country/market parameter is added only when the tag
/// itself carried a region. DuckDuckGo's `kl` is a market, so it appears only
/// for an explicit region; a language alone is not a market.
pub fn serp_url_in(engine: &str, query: &str, lang: Option<&super::lang::Lang>) -> Option<String> {
    let q = url::form_urlencoded::byte_serialize(query.as_bytes()).collect::<String>();
    let mut url = match engine {
        "google" => Some(google_wml::url(query)),
        "brave" => Some(format!("https://search.brave.com/search?q={q}")),
        "bing" => Some(format!("https://www.bing.com/search?q={q}&count=15")),
        // DDG primary: lite endpoint (html endpoint serves CAPTCHA to proxy IPs).
        "ddg" => Some(format!("https://lite.duckduckgo.com/lite/?q={q}")),
        "ddg_lite" => Some(format!("https://lite.duckduckgo.com/lite/?q={q}")),
        "ddg_html" => Some(format!("https://html.duckduckgo.com/html/?q={q}")),
        "mojeek" => Some(format!("https://www.mojeek.com/search?q={q}")),
        "yahoo" => Some(format!("https://search.yahoo.com/search?p={q}")),
        // Native HTML contract: the same public site-search interface whose
        // form/OpenSearch names web=1. Fixed interface parameters are documented
        // by SearXNG's yandex engine; accepted same-egress witness in C's bench.
        "yandex" => Some(format!(
            "https://yandex.com/search/site/?text={q}&tmpl_version=releases&web=1&frame=1&searchid=3131712"
        )),
        // The same index as `bing`, through the one interface it publishes
        // as data rather than layout: RSS 2.0, ten items, no pagination and
        // no `site:` support. Used as bing's fallback, never as a 7th slot.
        "bing_rss" => Some(format!("https://www.bing.com/search?format=rss&q={q}")),
        _ => None,
    }?;
    if let Some(l) = lang {
        let extra = match engine {
            "bing" | "bing_rss" => {
                let mut extra = format!("&setlang={}", l.code());
                if let Some(region) = l.region() {
                    extra.push_str(&format!("&cc={region}"));
                }
                extra
            }
            "ddg" | "ddg_lite" | "ddg_html" => l
                .kl()
                .map(|market| format!("&kl={market}"))
                .unwrap_or_default(),
            "yahoo" => format!("&vl=lang_{}", l.code()),
            "yandex" if yandex_lang(l.code()) => format!("&lang={}", l.code()),
            "brave" => {
                let mut extra = format!("&lang={}", l.code());
                if let Some(region) = l.region() {
                    extra.push_str(&format!("&country={}", region.to_ascii_lowercase()));
                }
                extra
            }
            _ => String::new(),
        };
        url.push_str(&extra);
    } else if super::lang::latin_query(query) {
        // English is the language default for a Latin-script query, stated as a
        // language and never as a market: no cc/kl/gl. The old default also
        // forced a country; that is exactly the inference this path removed.
        let extra = match engine {
            "bing" | "bing_rss" => "&setlang=en",
            "ddg" | "ddg_lite" | "ddg_html" => "",
            "yahoo" => "&vl=lang_en",
            "yandex" => "&lang=en",
            _ => "",
        };
        url.push_str(extra);
    }
    Some(url)
}

/// Yandex's `lang` accepts a small fixed set. A language outside it is left
/// alone rather than replaced by a different language or a country.
fn yandex_lang(code: &str) -> bool {
    matches!(
        code,
        "en" | "ru" | "be" | "fr" | "de" | "id" | "kk" | "tt" | "tr" | "uk"
    )
}

/// Is a SERP that yielded no results a challenge page rather than an empty
/// answer? DuckDuckGo's lite endpoint answers a burst with HTTP 200 and an
/// image CAPTCHA ("bots use DuckDuckGo too", `anomaly.js`), which parsed to
/// zero items and was reported as an empty answer: the census told the caller
/// the source found nothing, and the ledger never rested the lane. Only asked
/// of a page that yielded nothing, so a results page that mentions a CAPTCHA
/// is never read as one.
pub fn serp_challenge(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    const MARKERS: &[&str] = &[
        "anomaly.js",
        "anomaly-modal",
        "bots use duckduckgo too",
        "please complete the following challenge",
        "confirm this search was made by a human",
        "/sorry/index",
        "unusual traffic from your computer",
    ];
    MARKERS.iter().any(|m| lower.contains(m))
        || crate::detect::walls::interactive_captcha(html.as_bytes())
}

// ── Answer contracts: what a source replied, not just that it replied ────────

/// How a source publishes its answer. A structured format costs no DOM parse
/// and cannot rot with a restyle; HTML is the fallback, never the first choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Html,
    Rss,
}

pub fn format(engine: &str) -> Format {
    match engine {
        "bing_rss" => Format::Rss,
        _ => Format::Html,
    }
}

/// What came back, as a property of the *answer* rather than of the request.
///
/// `OffQuery` is the class this layer exists for: an HTTP 200 carrying a full
/// result list that has nothing to do with the query. Measured on this network:
/// bing's RSS answered 38/40 queries with ten items, and 24 of those answers
/// engaged no query term at all. A status-code health model scores that as 95%
/// healthy; this one scores it as the failure it is, and keeps the items out of
/// the merge so one bot-page cannot pollute a query's ranking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AnswerClass {
    /// The answer is real and full: its items may rank, and the source earns
    /// trust.
    Answered,
    /// Few items, or a mixed bag: the items are real, the answer is not full.
    Thin,
    /// A 200 whose items are provably another topic: they never reach the merge.
    /// The census still calls it `off-query` — the word the model has read since
    /// 5.2 — but it is now produced by the set-level rule in `quality`, which is
    /// far narrower than the per-hit coverage test it replaces.
    Junk,
    /// Nothing came back at all.
    Empty,
}

impl AnswerClass {
    /// Status string for the report; stable names, they reach the model.
    pub fn status(self) -> &'static str {
        match self {
            Self::Answered => "ok",
            Self::Thin => "thin",
            Self::Junk => "off-query",
            Self::Empty => "empty-parse",
        }
    }

    /// Whether these items may enter the merge.
    pub fn contributes(self) -> bool {
        matches!(self, Self::Answered | Self::Thin)
    }

    /// Whether this answer earns the source trust. A thin answer is real but
    /// unproven; a junk one is evidence against the source.
    pub fn credits(self) -> bool {
        matches!(self, Self::Answered)
    }
}

/// A first-party interface answered with items: its own ranking is the
/// contract, so the only failure it can commit here is returning nothing.
pub fn vertical_class(hits: &[Hit]) -> AnswerClass {
    if hits.is_empty() {
        AnswerClass::Empty
    } else {
        AnswerClass::Answered
    }
}

// ── Shape extraction: the document's structure, never its class names ────────

/// Blocks containing more anchors than this are a list of *results*, not one.
const BLOCK_MAX_ANCHORS: usize = 3;
/// A block longer than this is a page section, not a result.
const BLOCK_MAX_CHARS: usize = 1600;
/// The climb stops once the block carries at least this much text.
const BLOCK_MIN_CHARS: usize = 60;
const MAX_SHAPED: usize = 20;

/// Extract results from any SERP by shape alone.
///
/// A result is a *block*: an element holding one primary outbound link, a
/// heading, and some text, sitting in a list of siblings that look the same.
/// Nothing here reads a class name, an id, or a tag order, which is the point:
/// the commonest way a scraped engine dies is a restyle, and a restyle cannot
/// change the document's shape without ceasing to be a search results page.
pub fn shape_extract(html: &str, page_url: &str) -> Vec<Hit> {
    let doc = Html::parse_document(html);
    shape_extract_doc(&doc, page_url)
}

fn shape_extract_doc(doc: &Html, page_url: &str) -> Vec<Hit> {
    use scraper::ElementRef;
    use std::collections::{HashMap, HashSet};

    let Ok(base) = url::Url::parse(page_url) else {
        return Vec::new();
    };
    let page_host = base
        .host_str()
        .unwrap_or("")
        .trim_start_matches("www.")
        .to_ascii_lowercase();
    static ANCHORS: std::sync::LazyLock<Selector> =
        std::sync::LazyLock::new(|| Selector::parse("a[href]").unwrap());
    static HEADINGS: std::sync::LazyLock<Selector> =
        std::sync::LazyLock::new(|| Selector::parse("h1, h2, h3, h4, h5, h6").unwrap());
    let anchors = &*ANCHORS;
    let headings = &*HEADINGS;
    // Text length is read for every ancestor of every anchor; on a 250 KB SERP
    // that is thousands of subtree walks. One pass per node, remembered.
    let mut len_cache: HashMap<ego_tree::NodeId, usize> = HashMap::new();
    let text_len = |el: ElementRef<'_>, cache: &mut HashMap<ego_tree::NodeId, usize>| -> usize {
        *cache
            .entry(el.id())
            .or_insert_with(|| text(el).chars().count())
    };

    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<Hit> = Vec::new();
    for anchor in doc.select(anchors) {
        // A menu of outbound links has the same repeated-link shape as a
        // result list. Semantic navigation and hidden subtrees are not results,
        // even when they link off the search host or use its redirect wrapper.
        if std::iter::once(anchor)
            .chain(anchor.ancestors().filter_map(ElementRef::wrap))
            .any(|el| {
                matches!(el.value().name(), "nav" | "footer")
                    || el.value().attr("role").is_some_and(|role| {
                        role.split_ascii_whitespace()
                            .any(|role| matches!(role, "navigation" | "banner" | "contentinfo"))
                    })
                    || el.value().attr("hidden").is_some()
                    || el.value().attr("inert").is_some()
                    || el
                        .value()
                        .attr("aria-hidden")
                        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
            })
        {
            continue;
        }
        if out.len() >= MAX_SHAPED {
            break;
        }
        let raw = anchor.value().attr("href").unwrap_or("");
        let url = resolve_result_url(raw, &base);
        let Ok(parsed) = url::Url::parse(&url) else {
            continue;
        };
        if !matches!(parsed.scheme(), "http" | "https") || is_serp(&parsed) {
            continue;
        }
        let host = parsed
            .host_str()
            .unwrap_or("")
            .trim_start_matches("www.")
            .to_ascii_lowercase();
        if host.is_empty()
            || host == page_host
            || host.ends_with(&format!(".{page_host}"))
            || page_host.ends_with(&format!(".{host}"))
        {
            continue;
        }
        let anchor_text = text(anchor);
        // The block: climb while the ancestor still looks like ONE result.
        let mut node = anchor;
        let mut block = anchor;
        for _ in 0..6 {
            let Some(parent) = node.parent().and_then(ElementRef::wrap) else {
                break;
            };
            if parent.select(anchors).count() > BLOCK_MAX_ANCHORS
                || text_len(parent, &mut len_cache) > BLOCK_MAX_CHARS
            {
                break;
            }
            node = parent;
            block = parent;
            if text_len(block, &mut len_cache) >= BLOCK_MIN_CHARS {
                break;
            }
        }
        // Title: the block's own heading when it has one, else the link text.
        // Breadcrumbs and URL echoes are rejected the same way ranking does.
        let heading = block.select(headings).next().map(text).unwrap_or_default();
        let title = if heading.chars().count() >= 8 && !heading.contains(" › ") {
            heading
        } else {
            anchor_text.clone()
        };
        if title.chars().count() < 8 || is_nav_text(&title) {
            continue;
        }
        let mut snippet = text(block);
        if let Some(pos) = snippet.find(&title) {
            snippet = snippet[pos + title.len()..].to_string();
        }
        let snippet = scrub_snippet(&snippet);
        let key = super::rank::norm_key(&url);
        if !seen.insert(key) {
            continue;
        }
        out.push(Hit {
            title,
            url,
            snippet,
            rank: out.len(),
            published: None,
        });
    }
    out
}

/// A result link as the source meant it: engine wrappers decoded, relatives
/// resolved. Every source must report the SAME url or consensus cannot match.
fn resolve_result_url(raw: &str, base: &url::Url) -> String {
    let Ok(url) = base.join(raw) else {
        return String::new();
    };
    let host = url.host_str().unwrap_or_default().trim_end_matches('.');
    match host {
        h if h.ends_with("duckduckgo.com") => decode_ddg(url.as_str()),
        h if h.ends_with("bing.com") => decode_bing(url.as_str()),
        h if h.ends_with("search.yahoo.com") => decode_yahoo(url.as_str()),
        _ => url.into(),
    }
}

/// Navigation and chrome that live in the same list as results.
fn is_nav_text(title: &str) -> bool {
    const NAV: &[&str] = &[
        "next",
        "previous",
        "more results",
        "load more",
        "sign in",
        "log in",
        "settings",
        "help",
        "privacy",
        "terms",
        "about",
        "feedback",
        "images",
        "videos",
        "news",
        "maps",
        "shopping",
    ];
    let t = title.trim().to_lowercase();
    NAV.iter()
        .any(|n| t == *n || t.starts_with(&format!("{n} ")))
}

/// Snippet text with the URL echoes and breadcrumbs every SERP block repeats.
fn scrub_snippet(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for token in raw.split_whitespace() {
        if token.starts_with("http://") || token.starts_with("https://") {
            continue;
        }
        if token == "›" || token.starts_with("›") {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(token);
    }
    let out = out.trim_matches(|c: char| c.is_whitespace() || "-–—|:·.,".contains(c));
    out.chars().take(400).collect()
}

// ── RSS: the structured interface ────────────────────────────────────────────

/// Parse an RSS 2.0 / Atom answer into hits. Small on purpose: the two formats
/// we consume carry four fields, and a hand-rolled scanner keeps `quick-xml`
/// out of the product's dependency set for forty lines of work.
pub fn parse_rss(body: &str) -> Vec<Hit> {
    let mut out = Vec::new();
    for item in rss_items(body) {
        let title = tag_text(item, &["title"]).unwrap_or_default();
        let url = tag_text(item, &["link"])
            .or_else(|| atom_link(item))
            .unwrap_or_default();
        let snippet = tag_text(item, &["description", "summary", "content"]).unwrap_or_default();
        let published = tag_text(item, &["pubDate", "published", "updated"])
            .and_then(|d| super::verticals::rss_date_to_iso(&d));
        if !url.starts_with("http") || title.trim().is_empty() {
            continue;
        }
        out.push(Hit {
            title: strip_markup(&title),
            url,
            // A feed description can be the whole article. Capping here is not
            // cosmetic: merge keeps the LONGEST snippet, and the cross-encoder
            // pads every pair in a batch to the longest one -- one 10 KB
            // description turned a 40 ms rerank into 40 CPU-seconds.
            snippet: strip_markup(&snippet)
                .chars()
                .take(MAX_RSS_SNIPPET)
                .collect(),
            rank: out.len(),
            published,
        });
    }
    out
}

/// A feed summary long enough to carry a claim, short enough to batch.
const MAX_RSS_SNIPPET: usize = 400;

fn rss_items(body: &str) -> Vec<&str> {
    let mut items = Vec::new();
    for tag in ["item", "entry"] {
        let open = format!("<{tag}");
        let close = format!("</{tag}>");
        let mut from = 0;
        while let Some(rel) = body[from..].find(&open) {
            let start = from + rel;
            let after_open = start + open.len();
            if !matches!(
                body.as_bytes().get(after_open),
                Some(b'>' | b' ' | b'\t' | b'\r' | b'\n')
            ) {
                from = after_open;
                continue;
            }
            let Some(end) = body[start..].find(&close) else {
                break;
            };
            items.push(&body[start..start + end]);
            from = start + end + close.len();
        }
    }
    items
}

/// Inner text of the first of `names` present in `item`, CDATA unwrapped and
/// entities decoded. Attribute values are ignored: neither format puts a
/// title there.
fn tag_text(item: &str, names: &[&str]) -> Option<String> {
    for name in names {
        let open = format!("<{name}");
        let close = format!("</{name}>");
        let mut cursor = 0usize;
        while let Some(rel) = item[cursor..].find(&open) {
            let pos = cursor + rel;
            let after_name = pos + open.len();
            // `<title>` or `<title lang="en">`; reject `<title2 lang="en">` and
            // `<content:encoded>` and keep scanning for a real match.
            if !matches!(
                item.as_bytes().get(after_name),
                Some(b'>' | b' ' | b'\t' | b'\r' | b'\n')
            ) {
                cursor = after_name;
                continue;
            }
            let after = &item[after_name..];
            let Some(gt) = after.find('>') else {
                break;
            };
            if after[..gt].trim_end().ends_with('/') {
                cursor = after_name + gt + 1;
                continue;
            }
            let body = &after[gt + 1..];
            let Some(end) = body.find(&close) else {
                break;
            };
            return Some(decode_xml(&body[..end]));
        }
    }
    None
}

/// Atom's `<link href="..."/>` since Atom has no link element body.
fn atom_link(item: &str) -> Option<String> {
    let pos = item.find("<link")?;
    let after = &item[pos..];
    let gt = after.find('>')?;
    let tag = &after[..gt];
    let href = tag.split("href=\"").nth(1)?;
    Some(decode_xml(href.split('"').next()?))
}

pub(crate) fn decode_xml(raw: &str) -> String {
    let raw = raw.trim();
    let raw = raw
        .strip_prefix("<![CDATA[")
        .and_then(|r| r.strip_suffix("]]>"))
        .unwrap_or(raw);
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp..];
        let Some(semi) = tail.as_bytes().iter().take(11).position(|&b| b == b';') else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16)
                .ok()
                .and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match decoded {
            Some(c) => out.push(c),
            None => out.push_str(&tail[..=semi]),
        }
        rest = &tail[semi + 1..];
    }
    out.push_str(rest);
    out
}

/// Feeds carry HTML in their summaries; the agent gets text.
fn strip_markup(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut depth = 0usize;
    for c in raw.chars() {
        match c {
            '<' => depth += 1,
            '>' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google_serp_url_targets_the_wml_endpoint() {
        assert!(serp_url("google", "rust").unwrap().contains("/wml/search?"));
        // The WML parser must not claim desktop-layout SERP HTML.
        let desktop = r#"<div class="g"><a href="https://example.org/"><h3>Title</h3></a><div class="VwiEFb">Snippet</div></div>"#;
        assert!(parse("google", desktop).is_empty());
    }

    #[test]
    fn search_fidelity_missing_descriptions_do_not_shift_citations() {
        let html = Html::parse_document(
            r#"
            <a class="result__a" href="https://one.example/">First</a>
            <a class="result__a" href="https://two.example/">Second</a>
            <a class="result__snippet">Only the second source says this.</a>"#,
        );
        let lite = Html::parse_document(
            r#"<table>
            <tr><td><a class="result-link" href="https://one.example/">First</a></td></tr>
            <tr><td><a class="result-link" href="https://two.example/">Second</a></td></tr>
            <tr><td class="result-snippet">Only the second source says this.</td></tr>
            </table>"#,
        );
        for hits in [parse_ddg(&html), parse_ddg_lite(&lite)] {
            assert_eq!(hits.len(), 2);
            assert!(hits[0].snippet.is_empty());
            assert_eq!(hits[1].snippet, "Only the second source says this.");
        }
    }

    #[test]
    fn search_fidelity_orphans_and_title_nodes_supply_no_description() {
        let doc = Html::parse_document(
            r#"
            <div class="result"><a class="result__a" href="https://example.com/">First</a></div>
            <div class="result"><span class="result__snippet">Other source</span></div>"#,
        );
        assert!(parse_ddg(&doc)[0].snippet.is_empty());
        let doc = Html::parse_document(
            r#"<div data-type="web">
            <a href="https://example.com/"><span class="title generic-snippet">Title</span></a>
            </div>"#,
        );
        assert!(parse_brave(&doc)[0].snippet.is_empty());
    }

    #[test]
    fn search_fidelity_brave_preserves_signs_and_repeated_names() {
        let doc = Html::parse_document(
            r#"<div data-type="web">
            <a href="https://example.com/weather"><span class="title">Oslo</span></a>
            <div class="generic-snippet">-12°C in Oslo tonight.</div></div>"#,
        );
        assert_eq!(parse_brave(&doc)[0].snippet, "-12°C in Oslo tonight.");
    }

    #[test]
    fn search_fidelity_publisher_docs_are_not_search_results_pages() {
        for url in [
            "https://developers.google.com/search/docs",
            "https://blogs.bing.com/search/2026/01/update",
            "https://example.com/guide?url=google.com/search",
        ] {
            assert!(!is_serp_url(url), "{url}");
        }
        assert!(is_serp_url("https://www.google.com/search?q=docs"));
    }

    #[test]
    fn search_fidelity_wrappers_require_the_engine_host_and_route() {
        let base = url::Url::parse("https://example.org/guide/").unwrap();
        for page in [
            "https://example.org/docs?uddg=https%3A%2F%2Fother.example",
            "https://example.org/guide?ref=bing.com/ck/a",
            "https://notbing.com/ck/a?u=a1aHR0cHM6Ly90b2tpby5ycy8",
            "https://www.bing.com/ck/articles",
            "https://example.org/links?url=search.yahoo.com/search?p=test",
            "https://duckduckgo.com/docs?uddg=https%3A%2F%2Fother.example",
            "https://duckduckgo.com/l/?xuddg=https%3A%2F%2Fother.example",
        ] {
            assert_eq!(decode_ddg(page), page);
            assert_eq!(decode_bing(page), page);
            assert_eq!(decode_yahoo(page), page);
            assert_eq!(resolve_result_url(page, &base), page);
        }
        let relative = "/l/?uddg=https%3A%2F%2Fexample.org%2Farticle";
        assert_eq!(
            resolve_result_url(relative, &base),
            format!("https://example.org{relative}")
        );
        assert_eq!(decode_ddg(relative), "https://example.org/article");
        assert_eq!(
            decode_ddg(&format!("//duckduckgo.com{relative}")),
            "https://example.org/article"
        );
        assert_eq!(
            decode_bing("/ck/a?u=a1aHR0cHM6Ly90b2tpby5ycy8"),
            "https://tokio.rs/"
        );
    }

    #[test]
    fn search_fidelity_site_and_regional_search_endpoints_are_filtered() {
        assert!(is_serp_url(&serp_url("yandex", "rust").unwrap()));
        assert!(is_serp_url("https://m.yandex.ru/search/touch/?text=rust"));
        assert!(is_serp_url("https://cn.bing.com/search?q=rust"));
        assert!(!is_serp_url("https://yandex.com/search/docs"));
        assert!(!is_serp_url(
            "https://example.org/?url=yandex.com/search/site/"
        ));
    }

    #[test]
    fn serp_url_detection() {
        assert!(is_serp_url(
            "https://search.yahoo.com/search?p=rust+programming"
        ));
        assert!(is_serp_url("https://r.search.yahoo.com/RY=abc/RV=def"));
        assert!(is_serp_url("https://www.google.com/search?q=rust&hl=en"));
        assert!(is_serp_url("https://www.bing.com/search?q=rust"));
        assert!(is_serp_url("https://search.brave.com/search?q=rust"));
        assert!(is_serp_url("https://lite.duckduckgo.com/lite/?q=rust"));
        assert!(is_serp_url("https://www.mojeek.com/search?q=rust"));
    }

    #[test]
    fn real_urls_are_not_serp() {
        assert!(!is_serp_url(
            "https://doc.rust-lang.org/book/ch04-00-understanding-ownership.html"
        ));
        assert!(!is_serp_url(
            "https://developer.mozilla.org/en-US/docs/Web/JavaScript"
        ));
        assert!(!is_serp_url("https://github.com/rust-lang/rust"));
        assert!(!is_serp_url(
            "https://stackoverflow.com/questions/2899/what-is-ownership"
        ));
        assert!(!is_serp_url(
            "https://en.wikipedia.org/wiki/Rust_(programming_language)"
        ));
    }

    #[test]
    fn a_query_script_is_not_a_language_or_a_market() {
        for query in ["новини Києва", "काठमाडौं मौसम"] {
            for engine in ["bing", "ddg", "yahoo", "yandex"] {
                let url = serp_url_in(engine, query, None).unwrap();
                for banned in [
                    "setlang=ru",
                    "cc=RU",
                    "kl=ru-ru",
                    "vl=lang_ru",
                    "lang=ru",
                    "setlang=hi",
                    "cc=IN",
                    "kl=in-hi",
                    "vl=lang_hi",
                    "lang=hi",
                ] {
                    assert!(
                        !url.contains(banned),
                        "{engine} inferred {banned} from {query:?}: {url}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_stated_language_is_language_only_and_a_region_is_explicit() {
        let uk = crate::search::Lang::parse("uk").unwrap();
        let bing = serp_url_in("bing", "q", Some(&uk)).unwrap();
        assert!(bing.contains("setlang=uk"), "{bing}");
        assert!(!bing.contains("cc="), "{bing}");
        let yahoo = serp_url_in("yahoo", "q", Some(&uk)).unwrap();
        assert!(yahoo.contains("vl=lang_uk"), "{yahoo}");
        let ddg = serp_url_in("ddg", "q", Some(&uk)).unwrap();
        assert!(!ddg.contains("kl="), "a language is not a market: {ddg}");
        let yandex = serp_url_in("yandex", "q", Some(&uk)).unwrap();
        assert!(yandex.contains("lang=uk"), "{yandex}");

        let regional = crate::search::Lang::parse("uk-UA").unwrap();
        let bing = serp_url_in("bing", "q", Some(&regional)).unwrap();
        assert!(bing.contains("cc=UA"), "{bing}");
        let ddg = serp_url_in("ddg", "q", Some(&regional)).unwrap();
        assert!(ddg.contains("kl=ua-uk"), "{ddg}");

        let ne = crate::search::Lang::parse("ne").unwrap();
        let bing = serp_url_in("bing", "q", Some(&ne)).unwrap();
        assert!(bing.contains("setlang=ne"), "{bing}");
        assert!(!bing.contains("cc="), "{bing}");
        assert!(!bing.contains("hi"), "{bing}");
    }

    #[test]
    fn the_latin_default_is_english_language_not_a_us_market() {
        let bing = serp_url_in("bing", "rust tokio", None).unwrap();
        assert!(bing.contains("setlang=en"), "{bing}");
        assert!(!bing.contains("cc="), "{bing}");
        let ddg = serp_url_in("ddg", "rust tokio", None).unwrap();
        assert!(!ddg.contains("kl="), "{ddg}");
        let yahoo = serp_url_in("yahoo", "rust tokio", None).unwrap();
        assert!(yahoo.contains("vl=lang_en"), "{yahoo}");
        let yandex = serp_url_in("yandex", "rust tokio", None).unwrap();
        assert!(yandex.contains("lang=en"), "{yandex}");
    }

    #[test]
    fn yandex_contract_reads_real_titles_and_dense_ranks_without_market_guessing() {
        // Reduced from the accepted native_script /search/site witness. Its page title
        // said "no results" even though its actual list carried ten records.
        let html = r#"<html><title>There are no search results</title><ul>
          <li class="serp-item"><a href="/next">Next</a></li>
          <li class="serp-item"><h3 class="b-serp-item__title"><a class="b-serp-item__title-link" href="https://doc.rust-lang.org/book/ch04-01-what-is-ownership.html"><span>What is Ownership?</span></a></h3><div class="b-serp-item__text">Rust uses a system of <b>ownership</b>.</div></li>
          <li class="serp-item"><h3><a class="b-serp-item__title-link" href="https://doc.rust-lang.org/book/ch04-01-what-is-ownership.html">Duplicate</a></h3></li>
          <li class="serp-item"><h3><a class="b-serp-item__title-link" href="https://example.com/rust">Another guide</a></h3><div class="b-serp-item__text">An independent ownership explanation.</div></li>
          <li class="serp-item"><h3><a class="b-serp-item__title-link" href="javascript:void(0)">Not a page</a></h3></li>
        </ul></html>"#;
        let hits = parse("yandex", html);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].title, "What is Ownership?");
        assert_eq!(hits[0].snippet, "Rust uses a system of ownership.");
        assert_eq!(hits.iter().map(|h| h.rank).collect::<Vec<_>>(), vec![0, 1]);
        for engine in ["bing", "ddg", "yahoo", "yandex"] {
            let han = serp_url_in(engine, "東京 地震 速報", None).unwrap();
            assert!(
                !han.contains("lang_en")
                    && !han.contains("kl=us-en")
                    && !han.contains("setlang=en")
                    && !han.contains("lang=en")
            );
        }
        assert!(
            serp_url("yandex", "rust ownership")
                .unwrap()
                .contains("web=1")
        );
    }

    #[test]
    fn yahoo_decode_failure_returns_empty() {
        // A Yahoo SERP URL with no decodable redirect → empty,
        // not the raw SERP URL.
        assert_eq!(decode_yahoo("https://search.yahoo.com/search?p=rust"), "");
        // A real Yahoo redirect with RU= parameter → decoded.
        let decoded =
            decode_yahoo("https://r.search.yahoo.com/;_ylt=Awr;RU=https://example.com/page;RV=abc");
        assert_eq!(decoded, "https://example.com/page");
    }

    #[test]
    fn a_sponsored_click_through_is_not_a_result() {
        let ad = "https://r.search.yahoo.com/;_ylt=A;RU=https%3a%2f%2fwww.bing.com%2faclick%3fld%3De8wiz8%26u%3daHR0cHM;RK=2";
        assert_eq!(decode_yahoo(ad), "");
        // A real page on a Bing-owned host that is not an ad redirect stays.
        let page =
            "https://r.search.yahoo.com/;RU=https%3a%2f%2fwww.bing.com%2fsearch%3fq%3drust;RK=2";
        assert!(decode_yahoo(page).starts_with("https://www.bing.com/search"));
    }

    #[test]
    fn yahoo_tracking_stripped() {
        // Yahoo embeds /RK=2/RS=... inside the URL-encoded RU= value.
        // These tracking suffixes must be stripped for clean URLs.
        let decoded = decode_yahoo(
            "https://r.search.yahoo.com/;RU=https%3A%2F%2Fexample.com%2Fpage%2FRK%3D2%2FRS%3Dabc",
        );
        assert_eq!(decoded, "https://example.com/page");
    }

    #[test]
    fn bing_decode_failure_returns_empty() {
        // A Bing ck/a stub we can't decode → empty.
        assert_eq!(
            decode_bing("https://www.bing.com/ck/a?abcdef&u=a1invalid"),
            ""
        );
        // A non-Bing URL passes through unchanged.
        assert_eq!(
            decode_bing("https://example.com/page"),
            "https://example.com/page"
        );
    }

    #[test]
    fn bing_decodes_live_unpadded_redirects() {
        // `u=` values from a live SERP (2026-09-26): URL-safe alphabet,
        // `a1` prefix, `=` padding stripped, so the last group can be
        // 2, 3 or 4 symbols long. One case per tail length.
        let ck = |u: &str| format!("https://www.bing.com/ck/a?!&&p=abc&ptn=3&ver=2&u=a1{u}&ntb=1");
        for (u, url) in [
            (
                "aHR0cHM6Ly9kb2NzLnJzL2Jhc2U2NC9sYXRlc3QvYmFzZTY0Lw",
                "https://docs.rs/base64/latest/base64/",
            ),
            (
                "aHR0cHM6Ly9kb2NzLnJzL2NyYXRlL2Jhc2U2NC9sYXRlc3Q",
                "https://docs.rs/crate/base64/latest",
            ),
            (
                "aHR0cHM6Ly9naXRodWIuY29tL21hcnNoYWxscGllcmNlL3J1c3QtYmFzZTY0",
                "https://github.com/marshallpierce/rust-base64",
            ),
        ] {
            assert_eq!(decode_bing(&ck(u)), url, "{u}");
        }
    }

    #[test]
    fn bing_decode_uses_the_url_safe_alphabet() {
        // `-` and `_` are 62 and 63 in base64url; the standard `+`/`/`
        // alphabet would reject both.
        assert_eq!(
            base64url_decode("aHR0cHM6Ly9leGFtcGxlLmNvbS9hP2I9fn5-Pg").as_deref(),
            Some("https://example.com/a?b=~~~>")
        );
        // The vertical-nav stubs in tests/fixtures/bing-serp.html decode
        // to a relative path, which decode_bing then drops.
        assert_eq!(
            base64url_decode("L2ltYWdlcy9zZWFyY2g_cT10ZXN0K3F1ZXJ5JkZPUk09SERSU0My").as_deref(),
            Some("/images/search?q=test+query&FORM=HDRSC2")
        );
        assert_eq!(
            decode_bing(
                "https://www.bing.com/ck/a?!&&p=x&u=a1L2ltYWdlcy9zZWFyY2g_cT10ZXN0K3F1ZXJ5JkZPUk09SERSU0My&ntb=1"
            ),
            ""
        );
    }

    #[test]
    fn bing_decode_is_lenient_like_the_hand_rolled_decoder() {
        // Padded and unpadded forms decode alike.
        assert_eq!(base64url_decode("aHR0cA==").as_deref(), Some("http"));
        assert_eq!(base64url_decode("aHR0cA").as_deref(), Some("http"));
        // Nonzero unused bits in the last symbol (`B` instead of `A`)
        // are ignored rather than rejected.
        assert_eq!(base64url_decode("aHR0cB").as_deref(), Some("http"));
        // Standard-alphabet symbols and invalid UTF-8 are rejected, as
        // before.
        assert_eq!(base64url_decode("aHR0cA+/"), None);
        assert_eq!(base64url_decode("_w"), None);
        // A lone trailing symbol carries only 6 bits and no encoder
        // emits one. The old decoder guessed a byte from it ("htt" +
        // 'p' here); now the input is refused.
        assert_eq!(base64url_decode("aHR0c"), None);
    }

    #[test]
    fn parse_filters_serp_urls() {
        // Yahoo HTML with a SERP self-link mixed in with real results.
        let html = r#"
        <html><body>
        <div class="algo">
          <h3 class="title"><a href="https://r.search.yahoo.com/;RU=https://doc.rust-lang.org/book;RV=1">The Rust Book</a></h3>
          <div class="compText">A guide to Rust programming</div>
        </div>
        <div class="algo">
          <h3 class="title"><a href="https://search.yahoo.com/search?p=rust+ownership">More results for rust ownership</a></h3>
          <div class="compText">Search Yahoo</div>
        </div>
        </body></html>
        "#;
        let hits = parse("yahoo", html);
        assert_eq!(hits.len(), 1, "SERP URL should be filtered, got {hits:?}");
        assert_eq!(hits[0].url, "https://doc.rust-lang.org/book");
        assert_eq!(hits[0].title, "The Rust Book");
    }

    #[test]
    fn bing_prefers_result_heading_over_earlier_attribution_link() {
        let html = r#"
        <html><body><ol>
          <li class="b_algo">
            <div class="b_tpcn">
              <a class="tilk" href="https://www.bing.com/site-attribution">
                <span>rust-lang.org</span><cite>https://doc.rust-lang.org › book</cite>
              </a>
            </div>
            <h2><a href="https://doc.rust-lang.org/book/">The Rust Programming Language</a></h2>
            <div class="b_caption"><p>Learn Rust ownership and borrowing.</p></div>
          </li>
        </ol></body></html>
        "#;
        let hits = parse("bing", html);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "The Rust Programming Language");
        assert_eq!(hits[0].url, "https://doc.rust-lang.org/book/");
        assert!(!hits[0].title.contains("https://"));
    }

    #[test]
    fn yahoo_extracts_heading_instead_of_outer_link_breadcrumb() {
        let html = r#"
        <html><body>
          <div class="algo"><div class="compTitle options-toggle">
            <a data-matarget="algo" href="https://example.com/ownership">
              <div><span>Example</span>https://example.com › ownership</div>
              <h3 class="title"><span>Understanding Ownership</span></h3>
            </a>
            <div class="compText"><p>A focused explanation.</p></div>
          </div></div>
          <div class="algo"><div class="compTitle">
            <h3><a href="https://example.com/borrowing">Borrowing</a></h3>
          </div><p>A second distinct page.</p></div>
        </body></html>
        "#;
        let hits = parse("yahoo", html);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].title, "Understanding Ownership");
        assert!(!hits[0].title.contains("https://"));
        assert_eq!(hits[0].rank, 0);
        assert_eq!(hits[1].rank, 1);
        assert_eq!(hits[0].snippet, "A focused explanation.");
    }
}

#[cfg(test)]
mod serp_challenge_tests {
    use super::*;

    /// The page DuckDuckGo lite served on 2026-11-09 in place of results.
    #[test]
    fn duckduckgos_anomaly_page_is_a_challenge_not_an_empty_answer() {
        let html = include_str!("../../tests/fixtures/ddg-anomaly.html");
        assert!(parse("ddg", html).is_empty());
        assert!(serp_challenge(html));
    }

    #[test]
    fn an_empty_results_page_is_not_a_challenge() {
        let html = "<html><body><p>No results found for <b>zzqx</b>.</p>\
            <p>Try different keywords.</p></body></html>";
        assert!(!serp_challenge(html));
    }
}

#[cfg(test)]
mod visible_text_guard_tests {
    use super::*;

    // #288's class, search side: a script/style subtree inside a SERP
    // cell is source, never snippet text.
    #[test]
    fn snippets_never_carry_script_text() {
        let doc =
            Html::parse_fragment("<div>Result title<script>window.r=1;</script> and body</div>");
        let root = doc.root_element();
        let el = root
            .children()
            .filter_map(scraper::ElementRef::wrap)
            .next()
            .unwrap();
        let t = text(el);
        assert!(!t.contains("window.r"), "{t}");
        assert!(t.contains("Result title"), "{t}");
        assert!(t.contains("and body"), "{t}");
    }

    fn first_child_text(html: &str) -> String {
        let doc = Html::parse_fragment(html);
        let el = doc
            .root_element()
            .children()
            .filter_map(scraper::ElementRef::wrap)
            .next()
            .unwrap();
        text(el)
    }

    // Engines bold the query's words; a bold run is not a word boundary.
    #[test]
    fn an_inline_tag_adds_no_space() {
        assert_eq!(
            first_child_text(
                "<p>The <b>select</b>! macro and <b>proxy</b>_<b>pass</b>, in <code>tokio</code>.</p>"
            ),
            "The select! macro and proxy_pass, in tokio."
        );
        assert_eq!(
            first_child_text("<p>Python 3.14<b>.0</b> is out</p>"),
            "Python 3.14.0 is out"
        );
    }

    // A block boundary or a line break still separates words, and source
    // whitespace still counts.
    #[test]
    fn a_block_boundary_or_break_separates_words() {
        assert_eq!(
            first_child_text("<div><p>one</p><p>two</p>three<br>four</div>"),
            "one two three four"
        );
        assert_eq!(
            first_child_text("<p>spaced <b>bold</b>\n  words</p>"),
            "spaced bold words"
        );
    }
}

#[cfg(test)]
mod structured_answer_tests {
    use super::*;

    #[test]
    fn a_structured_answer_needs_no_selector() {
        let body = r#"<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0"><channel><title>Bing: rust tokio</title>
<item><title>spawn_blocking in tokio::task</title>
  <link>https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html</link>
  <description>Use &amp; enjoy spawn_blocking.</description>
  <pubDate>Thu, 31 Jul 2026 07:00:00 GMT</pubDate></item>
<item><title>No date here</title><link>https://example.com/b?x=1&amp;y=2</link>
  <description><![CDATA[Use <b>spawn_blocking</b> for blocking work.]]></description></item>
</channel></rss>"#;
        let hits = parse_rss(body);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].title, "spawn_blocking in tokio::task");
        assert_eq!(hits[0].published.as_deref(), Some("2026-07-31"));
        assert_eq!(hits[1].url, "https://example.com/b?x=1&y=2");
        assert!(
            hits[1].snippet.contains("spawn_blocking") && !hits[1].snippet.contains('<'),
            "markup is stripped, entities decoded: {:?}",
            hits[1].snippet
        );
        assert!(hits[1].published.is_none());
    }

    fn shaped_serp(prefix: &str) -> String {
        let item = |slug: &str, title: &str, text: &str| {
            format!(
                r#"<div class="{prefix}-item"><h3 class="{prefix}-title">
                <a href="{slug}">{title}</a></h3><p class="{prefix}-text">{text}</p></div>"#
            )
        };
        format!(
            r#"<html><body><nav class="{prefix}-nav"><a href="/next">Next page</a>
            <a href="/about">About us</a></nav><main class="{prefix}-main"><div class="{prefix}-list">
            {a}{b}{c}</div></main></body></html>"#,
            a = item(
                "https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html",
                "spawn_blocking in tokio::task",
                "Use spawn_blocking for short-lived blocking operations."
            ),
            b = item(
                "https://users.rust-lang.org/t/spawn-blocking/85990",
                "spawn_blocking blocks the thread",
                "A forum thread about blocking calls in async code."
            ),
            c = item(
                "https://tokio.rs/tokio/tutorial/spawning",
                "Tokio tutorial: spawning",
                "How the runtime spawns work and blocking tasks."
            ),
        )
    }

    #[test]
    fn shape_reading_survives_a_restyle() {
        // Two documents with identical content and no shared class name: the
        // commonest way a scraped engine dies is a restyle, and shape reading
        // must not care. This is the whole point of the fallback.
        let base = "https://www.example-search.test/search?q=rust+tokio";
        let one = shape_extract(&shaped_serp("s"), base);
        let two = shape_extract(&shaped_serp("z9-kx"), base);
        assert_eq!(one.len(), 3, "three results: {one:#?}");
        assert_eq!(two.len(), 3, "three results: {two:#?}");
        let urls = |v: &[Hit]| v.iter().map(|h| h.url.clone()).collect::<Vec<_>>();
        assert_eq!(urls(&one), urls(&two));
        assert_eq!(one[0].title, "spawn_blocking in tokio::task");
        assert!(
            one[0].snippet.starts_with("Use spawn_blocking"),
            "snippet is the block's own text: {:?}",
            one[0].snippet
        );
        // Navigation on the SERP's own host is never a result.
        assert!(one.iter().all(|h| !h.url.contains("example-search.test")));
        // Reduced from an accepted Yahoo response: its cross-site navigation
        // used the same redirect wrappers as organic records. A title-only
        // real result must still survive, including inside an article header.
        let chrome = r#"<nav aria-label="Yahoo sites"><div><ul>
            <li><a href="https://r.search.yahoo.com/;RU=https%3a%2f%2fshopping.yahoo.com%2fgift-ideas%2f/RK=2">Gift ideas</a></li>
            <li><a href="https://finance.yahoo.com/portfolios/">My portfolio</a></li>
            </ul></div></nav>
            <div role="contentinfo"><ul><li><a href="https://yahoo.uservoice.com/forums/193847-search">Suggestions</a></li></ul></div>
            <div role="navigation"><h3><a href="https://menu.example/">An external menu</a></h3><p>A description of the navigation link.</p></div>
            <footer><a href="https://footer.example/">A footer destination</a></footer>
            <div hidden><a href="https://hidden.example/">A hidden destination</a></div>
            <div aria-hidden="true"><a href="https://aria.example/">An invisible destination</a></div>
            <main><article><header><h3><a href="https://record.example/">A sparse real record</a></h3></header></article></main>"#;
        let hits = shape_extract(chrome, "https://search.yahoo.com/search?p=x");
        assert_eq!(hits.len(), 1, "{hits:#?}");
        assert_eq!(hits[0].url, "https://record.example/");
        assert_eq!(hits[0].title, "A sparse real record");
    }

    #[test]
    fn shape_reading_decodes_a_wrapped_result_url() {
        let body = format!(
            r#"<html><body><div><div><h3><a href="https://lite.duckduckgo.com/lite/?q=x&amp;uddg={}">spawn_blocking in tokio</a></h3>
            <p>Use it for blocking work.</p></div></div></body></html>"#,
            "https%3A%2F%2Fdocs.rs%2Ftokio%2Flatest%2Ftokio%2Ftask%2Ffn.spawn_blocking.html"
        );
        let hits = shape_extract(&body, "https://lite.duckduckgo.com/lite/?q=x");
        assert_eq!(hits.len(), 1, "{hits:#?}");
        assert_eq!(
            hits[0].url,
            "https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html"
        );
    }

    #[test]
    fn decode_bing_handles_first_query_param_u() {
        // "https://example.org/first" -> base64url "aHR0cHM6Ly9leGFtcGxlLm9yZy9maXJzdA"
        let first_param = "https://www.bing.com/ck/a?u=a1aHR0cHM6Ly9leGFtcGxlLm9yZy9maXJzdA&ntb=1";
        assert_eq!(decode_bing(first_param), "https://example.org/first");
        let second_param =
            "https://www.bing.com/ck/a?p=1&u=a1aHR0cHM6Ly9leGFtcGxlLm9yZy9maXJzdA&ntb=1";
        assert_eq!(decode_bing(second_param), "https://example.org/first");
        assert_eq!(decode_bing("https://www.bing.com/ck/a?u=not-a1"), "");
    }

    #[test]
    fn rss_tag_scanner_skips_lookalike_tags_and_decode_xml_is_linear() {
        let xml = r#"<items><item><title2 lang="en">Wrong</title2><title>Right &amp; Clean</title><content:encoded>Noise</content:encoded><content>Real body</content></item></items>"#;
        let items = rss_items(xml);
        assert_eq!(items.len(), 1);
        assert_eq!(
            tag_text(items[0], &["title"]).as_deref(),
            Some("Right & Clean")
        );
        assert_eq!(
            tag_text(items[0], &["content"]).as_deref(),
            Some("Real body")
        );

        // Linear-time entity decode even on unescaped ampersand floods.
        let flood = "&".repeat(200_000);
        let started = std::time::Instant::now();
        let decoded = decode_xml(&flood);
        assert_eq!(decoded.len(), flood.len());
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "decode_xml took {:?}",
            started.elapsed()
        );
    }
}
