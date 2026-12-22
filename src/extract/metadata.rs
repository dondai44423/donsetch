//! Page metadata: title, byline, published, site, base URL.

use scraper::{Html, Selector};
use std::sync::LazyLock;

static SEL_BASE_HREF: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("base[href]").expect("static selector"));
static SEL_META: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("meta[content]").expect("static selector"));
static SEL_TITLE: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("title").expect("static selector"));
static SEL_TIME_DATETIME: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("time[datetime]").expect("static selector"));
static SEL_CANONICAL: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("link[rel='canonical']").expect("static selector"));
static SEL_JSON_LD: LazyLock<Selector> = LazyLock::new(|| {
    Selector::parse("script[type='application/ld+json']").expect("static selector")
});

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Meta {
    pub title: Option<String>,
    pub byline: Option<String>,
    pub published: Option<String>,
    pub site: Option<String>,
    /// Meta description or og:description : a one-line summary
    /// agents can use to decide relevance without reading.
    pub description: Option<String>,
    /// Canonical URL from <link rel="canonical"> : the
    /// authoritative version of the page (dedup signal).
    #[allow(dead_code)]
    pub canonical: Option<String>,
}

/// The URL relative links and images on the page resolve against: the
/// first `<base href>` resolved against `page_url` by
/// [`resolve_base_href`]. When `page_url` does not parse, only a base
/// that is itself an absolute http(s) URL is used. Otherwise, and when
/// the page has no such element or the base is rejected, `page_url` as
/// given.
pub fn base_url(doc: &Html, page_url: &str) -> String {
    let href = doc
        .select(&SEL_BASE_HREF)
        .next()
        .and_then(|b| b.value().attr("href"));
    let base = href.and_then(|href| match url::Url::parse(page_url) {
        Ok(page) => resolve_base_href(&page, href),
        // Nothing to resolve a relative base against, but an absolute
        // one needs no document URL and still carries the links.
        Err(_) => url::Url::parse(href).ok().filter(is_web_base),
    });
    base.map_or_else(|| page_url.to_string(), String::from)
}

/// A `<base href>` value resolved against the document URL `page`
/// (HTML §4.2.3), so `/`, `/docs/` and `../` bases work as they do in a
/// browser and an absolute base replaces the page URL. `None` when the
/// value does not parse or resolves to a scheme other than http(s),
/// such as `javascript:`, `data:` or `file:`.
pub fn resolve_base_href(page: &url::Url, href: &str) -> Option<url::Url> {
    page.join(href).ok().filter(is_web_base)
}

fn is_web_base(base: &url::Url) -> bool {
    matches!(base.scheme(), "http" | "https")
}

pub fn metadata(doc: &Html) -> Meta {
    // Single DOM pass over `<meta content=...>` instead of 10 separate
    // selector parses and full-document traversals per page.
    let mut og_title: Option<String> = None;
    let mut twitter_title: Option<String> = None;
    let mut author: Option<String> = None;
    let mut article_author: Option<String> = None;
    let mut article_published: Option<String> = None;
    let mut meta_date: Option<String> = None;
    let mut itemprop_published: Option<String> = None;
    let mut og_site: Option<String> = None;
    let mut app_name: Option<String> = None;
    let mut meta_desc: Option<String> = None;
    let mut og_desc: Option<String> = None;
    let mut twitter_desc: Option<String> = None;

    for m in doc.select(&SEL_META) {
        let el = m.value();
        let Some(content) = el.attr("content").map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        if let Some(prop) = el.attr("property") {
            match prop {
                "og:title" if og_title.is_none() => og_title = Some(content.to_string()),
                "article:author" if article_author.is_none() => {
                    article_author = Some(content.to_string());
                }
                "article:published_time" if article_published.is_none() => {
                    article_published = Some(content.to_string());
                }
                "og:site_name" if og_site.is_none() => og_site = Some(content.to_string()),
                "og:description" if og_desc.is_none() => og_desc = Some(content.to_string()),
                _ => {}
            }
        }
        if let Some(name) = el.attr("name") {
            match name {
                "twitter:title" if twitter_title.is_none() => {
                    twitter_title = Some(content.to_string());
                }
                "author" if author.is_none() => author = Some(content.to_string()),
                "date" if meta_date.is_none() => meta_date = Some(content.to_string()),
                "application-name" if app_name.is_none() => app_name = Some(content.to_string()),
                "description" if meta_desc.is_none() => meta_desc = Some(content.to_string()),
                "twitter:description" if twitter_desc.is_none() => {
                    twitter_desc = Some(content.to_string());
                }
                _ => {}
            }
        }
        if itemprop_published.is_none() && el.attr("itemprop") == Some("datePublished") {
            itemprop_published = Some(content.to_string());
        }
    }

    let title = og_title
        .or(twitter_title)
        .or_else(|| {
            doc.select(&SEL_TITLE)
                .next()
                .map(|t| t.text().collect::<String>().trim().to_string())
        })
        .filter(|t| !t.is_empty());

    let byline = author
        .as_deref()
        .and_then(clean_byline)
        .or_else(|| article_author.as_deref().and_then(clean_byline))
        .or_else(|| json_ld_author(doc).and_then(|s| clean_byline(&s)))
        .or_else(|| json_ld_find(doc, "\"author\"", "\"name\"").and_then(|s| clean_byline(&s)));

    let published = article_published
        .or(meta_date)
        .or(itemprop_published)
        .or_else(|| {
            doc.select(&SEL_TIME_DATETIME)
                .next()
                .and_then(|t| t.value().attr("datetime"))
                .map(|s| s.to_string())
        })
        .or_else(|| json_ld_find(doc, "\"datePublished\"", ""))
        .map(|d| d.chars().take(10).collect()); // date part only

    let site = og_site.or(app_name);

    let description = meta_desc.or(og_desc).or(twitter_desc);

    let canonical = doc
        .select(&SEL_CANONICAL)
        .next()
        .and_then(|l| l.value().attr("href"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    Meta {
        title,
        byline,
        published,
        site,
        description,
        canonical,
    }
}

fn clean_byline(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if let Some(rest) = s
        .strip_prefix("By ")
        .or_else(|| s.strip_prefix("by "))
        .or_else(|| s.strip_prefix("BY "))
    {
        s = rest.trim();
    }
    if s.is_empty()
        || s.eq_ignore_ascii_case("by")
        || s.eq_ignore_ascii_case("by:")
        || s.starts_with("http://")
        || s.starts_with("https://")
        || s.starts_with("www.")
        || s.len() > 200
    {
        return None;
    }
    Some(s.to_string())
}

/// Extract author name(s) from structured `application/ld+json` blocks using
/// `serde_json` (handles string authors, Person/Organization objects, arrays
/// of authors, and `@graph` containers without spilling into `publisher`).
fn json_ld_author(doc: &Html) -> Option<String> {
    for script in doc.select(&SEL_JSON_LD) {
        let text: String = script.text().collect();
        let Ok(val) = serde_json::from_str::<serde_json::Value>(text.trim()) else {
            continue;
        };
        if let Some(author) = extract_author_from_value(&val) {
            return Some(author);
        }
    }
    None
}

fn extract_author_from_value(val: &serde_json::Value) -> Option<String> {
    match val {
        serde_json::Value::Object(map) => {
            if let Some(author) = map.get("author") {
                let mut names = Vec::new();
                collect_author_names(author, &mut names);
                if !names.is_empty() {
                    return Some(names.join(", "));
                }
            }
            if let Some(graph) = map.get("@graph")
                && let Some(found) = extract_author_from_value(graph)
            {
                return Some(found);
            }
            None
        }
        serde_json::Value::Array(arr) => arr.iter().find_map(extract_author_from_value),
        _ => None,
    }
}

fn collect_author_names(val: &serde_json::Value, out: &mut Vec<String>) {
    match val {
        serde_json::Value::String(s) => {
            if let Some(clean) = clean_byline(s)
                && !out.iter().any(|existing| existing == &clean)
            {
                out.push(clean);
            }
        }
        serde_json::Value::Object(map) => {
            if let Some(name) = map.get("name").and_then(|v| v.as_str())
                && let Some(clean) = clean_byline(name)
                && !out.iter().any(|existing| existing == &clean)
            {
                out.push(clean);
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_author_names(item, out);
            }
        }
        _ => {}
    }
}

/// Minimal hand-rolled JSON-LD value finder. JSON-LD in the
/// wild is malformed often enough that a real parser fails
/// more than a tolerant string search.
fn json_ld_find(doc: &Html, key: &str, subkey: &str) -> Option<String> {
    for script in doc.select(&SEL_JSON_LD) {
        let text: String = script.text().collect();
        let Some(ki) = text.find(key) else { continue };
        // The window end is a byte offset into text that is usually
        // raw UTF-8 (only Wikipedia-style output \u-escapes it), so
        // it must be pulled back onto a char boundary or the slice
        // panics on an ordinary non-English page.
        let start = ki + key.len();
        let end = text.floor_char_boundary(text.len().min(start + 300));
        let region = &text[start..end];
        // Do not spill past a closing object/array boundary into an unrelated
        // sibling like `"publisher":{"name":...}` when searching for a subkey.
        let region = if !subkey.is_empty() {
            let trimmed = region.trim_start_matches([':', ' ', '\n', '\r', '\t']);
            if trimmed.starts_with("[]") || trimmed.starts_with("{}") {
                continue;
            }
            region.split('}').next().unwrap_or(region)
        } else {
            region
        };
        let hay = if subkey.is_empty() {
            region
        } else {
            let Some(si) = region.find(subkey) else {
                continue;
            };
            &region[si + subkey.len()..]
        };
        // First "..." string after the key.
        let Some(q1) = hay.find('"') else { continue };
        let Some(q2) = hay[q1 + 1..].find('"') else {
            continue;
        };
        let val = &hay[q1 + 1..q1 + 1 + q2];
        if !val.is_empty() && val.len() < 200 {
            return Some(decode_unicode_escapes(val));
        }
    }
    None
}

/// Decode JSON \uXXXX escape sequences to actual characters.
/// Wikipedia and other sites encode non-ASCII author names
/// as Unicode escapes in JSON-LD. Without this, the byline
/// shows \u7ef4\u57fa instead of 维基.
fn decode_unicode_escapes(s: &str) -> String {
    if !s.contains("\\u") {
        return s.to_string();
    }
    let mut result = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find("\\u") {
        result.push_str(&rest[..pos]);
        rest = &rest[pos + 2..];
        // `get` (not a slice) : the 4 bytes after \u are only a
        // valid str if they're ASCII hex, and a multibyte char in
        // there would otherwise panic the slice.
        if let Some(hex) = rest.get(..4)
            && let Ok(code) = u32::from_str_radix(hex, 16)
            && let Some(ch) = char::from_u32(code)
        {
            result.push(ch);
            rest = &rest[4..];
            continue;
        }
        // Invalid escape : keep literal.
        result.push_str("\\u");
    }
    result.push_str(rest);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    // json_ld_find used to slice the ld+json text at a fixed +300
    // BYTE offset after the key. Most CMSs emit raw UTF-8 in ld+json
    // (only Wikipedia-style output \u-escapes it), so on an ordinary
    // non-English page that offset lands inside a multibyte char
    // about half the time -- a str-slice panic, which under this
    // crate's panic = "abort" release profile takes the whole MCP
    // daemon down on a plain fetch.
    #[test]
    fn json_ld_window_end_inside_multibyte_char_does_not_panic() {
        // One ASCII byte then 3-byte chars: byte 300 after the key is
        // never a char boundary (boundaries sit at 1 + 3k).
        let pad: String = std::iter::once('x')
            .chain(std::iter::repeat_n('年', 150))
            .collect();
        let html = format!(
            r#"<html><head><script type="application/ld+json">{{"author"{pad},"name":"X"}}</script></head><body></body></html>"#
        );
        let doc = Html::parse_document(&html);
        // Must not panic; the value is whatever the tolerant search
        // finds (or nothing) -- the assertion is that we get here.
        let _ = json_ld_find(&doc, "\"author\"", "\"name\"");
        let _ = json_ld_find(&doc, "\"datePublished\"", "");
    }

    // decode_unicode_escapes sliced `rest[..4]` after every `\u`,
    // which panics when a multibyte char sits inside those 4 bytes.
    #[test]
    fn unicode_escape_decoder_survives_multibyte_after_backslash_u() {
        // rest = "aëüller": a(1) ë(2) ü(2) -> byte 4 is inside 'ü'.
        assert_eq!(decode_unicode_escapes("Zo\\uaëüller"), "Zo\\uaëüller");
        // Still decodes real escapes.
        assert_eq!(decode_unicode_escapes("\\u7ef4\\u57fa"), "维基");
    }
}
