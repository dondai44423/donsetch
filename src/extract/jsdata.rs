//! JSON-in-script content miner (JS-data).
//!
//! Modern SPAs (Next.js, Nuxt, Remix, React App, YouTube, Medium)
//! render client-side, but they embed their full content as a JSON
//! blob assigned to a JS global or inside a
//! `<script type="application/json">`/ld+json tag. Tier 1 can't run
//! the JS, but it CAN parse that blob : turning an empty SPA shell
//! into real content without a browser. This is the single biggest
//! tier-1 unlock: YouTube, GitHub, and every Next.js site drops
//! its data in the HTML.
//!
//! Strategy:
//!   1. Find candidate JSON blobs (known globals + typed script tags).
//!   2. Parse each as JSON (tolerant).
//!   3. Recursively walk, collecting content-bearing strings,
//!      scored by path key + prose-like shape.
//!   4. Filter / dedupe / rank, render as clean markdown.
//!   5. Return `None` when no meaningful content is recovered.
//!
//! Runs only as a rescue: when the normal pipeline produced a thin
//! shell, this mines the embedded data and, if richer, wins.

use scraper::Html;
use serde_json::Value;

use super::{ContentKind, ExtractOptions, Extracted};

/// Known JS globals that hold a JSON document value. Some sites
/// assign with `var NAME = ...`, others `window.NAME = ...`.
const KNOWN_GLOBALS: &[&str] = &[
    "ytInitialData",
    "ytInitialPlayerResponse",
    "__NEXT_DATA__",
    "nextData",
    "__NUXT__",
    "window.__NUXT__",
    "__APOLLO_STATE__",
    "__INITIAL_STATE__",
    "__PRELOADED_STATE__",
    "__ASYNC_LOADING_STATE__",
    "__REMARKS_STATE__",
    "__STATIC_ERRORS__",
    "window.__INITIAL_DATA__",
    "preloadState",
    "initialState",
    "appSettings",
    "window.APPLICATION_STATE",
    "window.BOOTCAMP_DATA",
    "window.PAYPAL_CHOOSE_JS__",
    "window.__myCodeIgniterData",
    "window.__DIFFICULTY_DATA__",
];

/// Path fragments that strongly mark real content (boost score).
const GOOD_KEYS: &[&str] = &[
    "title",
    "name",
    "headline",
    "children",
    "markup",
    "description",
    "shortdescription",
    "overview",
    "summary",
    "abstract",
    "readme",
    "body",
    "content",
    "text",
    "plaintext",
    "markdown",
    "articlebody",
    "articletext",
    "subtitle",
    "excerpt",
    "intro",
    "introduction",
    "conclusion",
    "details",
    "transcript",
    "lyrics",
    "caption",
    "quote",
    "review",
    "snippet",
    "catchline",
    "surtitle",
    "ebyline",
    "about",
    "bio",
    "profile_bio",
    "answer",
    "question",
    "explanation",
    "tagline",
    "message",
    "descriptiontext",
    "repositorydescription",
    "objectives",
    "requirements",
    "responsibilities",
    "qualifications",
];

/// Path fragments that mark configuration / identity noise (penalty).
const BAD_KEYS: &[&str] = &[
    "id",
    "guid",
    "url",
    "uri",
    "href",
    "src",
    "srcset",
    "permalink",
    "thumbnail",
    "avatar",
    "icon",
    "logo",
    "image",
    "imageurl",
    "background",
    "bgimage",
    "css",
    "javascript",
    "bundle",
    "chunk",
    "token",
    "secret",
    "apikey",
    "accesstoken",
    "csrf",
    "xsrf",
    "signature",
    "fingerprint",
    "endpoint",
    "api",
    "query",
    "mutation",
    "fragment",
    "relay",
    "typename",
    "__typename",
    "props",
    "style",
    "trackingparams",
    "clicktracking",
    "continuation",
    "ctoken",
    "clicktrackingparams",
    "attributes",
    "badges",
    "chips",
    "emoji",
    "emoticons",
    "timestamp",
    "timesec",
    "lengthseconds",
    "duration",
    "starttime",
    "endtime",
    "expiry",
    "date",
    "datetime",
    "uuid",
    "videoid",
    "playlistid",
    "channelid",
    "thumbnailoverlay",
    "tracingvector",
    "cornernedges",
    "accessibility",
    "arialabel",
    "tooltip",
    "button",
    "likes",
    "dislike",
    "subscribe",
    "notification",
    "settings",
    "mnemonic",
    "hotkeydialog",
    "topbar",
    "leftcontrols",
    "playeroverlay",
    "chipcloud",
    "teaser",
    "carousel",
    "shelf",
    "compact",
    "lockup",
    "reel",
    "short",
    "grid",
    "menu",
    "dropdown",
    "watchnext",
    "relatedvideos",
    "secondaryvideo",
    "suggestion",
    "recommendation",
];

/// Content-bearing key names treated as "title-like" (rendered as a
/// heading when present).
const TITLE_KEYS: &[&str] = &["title", "name", "headline", "namewithowner", "fullname"];

/// Layout-independent selectors for JSON globals / typed scripts.
struct Blob {
    /// JSON text (still raw, may be HTML-entity-encoded by the DOM).
    raw: String,
}

/// Entry point. Returns `Some` only when meaningful content was
/// recovered from embedded JSON.
pub fn extract(html: &str, url: &str, opts: &ExtractOptions) -> Option<Extracted> {
    let blobs = find_blobs(html);
    if blobs.is_empty() {
        return None;
    }

    let mut items: Vec<Item> = Vec::new();
    let mut order: usize = 0;
    for blob in &blobs {
        let parsed = serde_json::from_str::<Value>(&blob.raw)
            .or_else(|_| serde_json::from_str::<Value>(&unescape(&blob.raw)));
        if let Ok(value) = parsed {
            walk(&value, "", &mut items, &mut order, 0);
        }
    }
    finish(items, html, None, url, opts)
}

/// One inline state object (a page's JSON global, `name` for diagnostics)
/// read as content: the same walk, scoring and rendering as the HTML path.
/// `None` when it carries no content (UI chrome only).
pub fn extract_state(
    name: &str,
    json: &str,
    url: &str,
    opts: &ExtractOptions,
) -> Option<Extracted> {
    let _ = name;
    let value: Value = serde_json::from_str(json).ok()?;
    let mut items: Vec<Item> = Vec::new();
    let mut order: usize = 0;
    walk(&value, "", &mut items, &mut order, 0);
    finish(items, "", None, url, opts)
}

fn finish(
    items: Vec<Item>,
    html: &str,
    _direct: Option<&()>,
    url: &str,
    opts: &ExtractOptions,
) -> Option<Extracted> {
    if items.is_empty() {
        return None;
    }

    // Score each candidate; generous lower bound : prose with any
    // content key already earned points. Config noise is penalized
    // below the threshold.
    let mut kept: Vec<Item> = items
        .into_iter()
        .filter(|i| i.score >= 2.0 && i.text.trim().chars().count() >= 25)
        .collect();
    if kept.is_empty() {
        return None;
    }

    // Dedupe near-identical strings (title appears in several
    // blobs). Keep best score + longest.
    dedupe(&mut kept);

    // Reject trivial blobs that only yielded a couple fragments.
    let total_len: usize = kept.iter().map(|i| i.text.len()).sum();
    if total_len < 400 {
        return None;
    }

    // Render markdown. (Empty html = the direct state path: no document
    // to mine a title from.)
    let preferred_title = if html.is_empty() {
        None
    } else {
        super::metadata::metadata(&Html::parse_document(html)).title
    };
    let (md, title) = render(&kept, url, preferred_title);

    if opts.focus.is_some() {
        // Rescued data earns the same read controls as ordinary DOM content.
        let mut blocks = Vec::new();
        for item in &kept {
            let text = strip_html(&item.text);
            if title.as_deref() == Some(text.trim()) {
                continue;
            }
            if item.title_like && text.chars().count() <= 200 {
                blocks.push(super::blocks::Block::Heading {
                    level: 2,
                    text,
                    path: Vec::new(),
                });
            } else {
                blocks.push(super::blocks::Block::Para {
                    md: text,
                    link_density: 0.0,
                    path: Vec::new(),
                });
            }
        }
        let meta = super::metadata::Meta {
            title,
            byline: None,
            published: None,
            site: extract_site(url),
            description: None,
            canonical: None,
        };
        return super::downstream(
            &meta,
            blocks,
            html.len(),
            false,
            false,
            Vec::new(),
            super::language::detect_from_text(&md),
            None,
            url,
            opts,
            opts.max_chars.unwrap_or(16_000).max(200),
            None,
            None,
        )
        .ok();
    }
    let total = md.len();
    let (slice, next) = paginate(&md, opts);
    Some(Extracted {
        page: None,
        tokens_est: slice.len() / 4,
        markdown: slice,
        title,
        byline: None,
        published: None,
        site: extract_site(url),
        total_chars: total,
        next_offset: next,
        blocks_total: kept.len(),
        blocks_shown: kept.len(),
        focus_omitted: false,
        thin: total < 800,
        content_kind: ContentKind::Page,
        lang: guess_lang(&md),

        lang_source: None,
        script: None,
        quality: 0.7,
        pdf_pages: None,
        images: Vec::new(),
        fingerprint: None,
        via: None,
        partial: None,
    })
}

// ── Blob discovery ─────────────────────────────────────────────

/// Find JSON blobs: known global assignments and typed script tags.
fn find_blobs(html: &str) -> Vec<Blob> {
    let mut out: Vec<Blob> = Vec::new();

    // 1. Known JS globals: `var NAME = <json>` or `window.NAME = <json>`.
    //
    // A failed value scan runs to the end of the document (no brace
    // after the marker, or one that never closes), and the marker is
    // page text: a page repeating `window.__NEXT_DATA__ = ` with no
    // value made every occurrence rescan the rest, N × the document.
    // A real page has a handful of markers, each scanned once, so a
    // budget of a few document lengths covers it; past it the
    // remaining markers are left alone.
    let mut budget = html.len().saturating_mul(SCAN_BUDGET_MULTIPLIER);
    'keys: for key in KNOWN_GLOBALS {
        let search = format!("{key} = ");
        let mut from = 0;
        while let Some(idx) = html[from..].find(&search) {
            let start = from + idx + search.len();
            let (found, scanned) = extract_js_value_counted(&html[start..]);
            budget = budget.saturating_sub(scanned);
            if let Some((raw, consumed)) = found {
                if !out.iter().any(|b: &Blob| b.raw == raw) {
                    out.push(Blob { raw });
                }
                from = start + consumed;
            } else if budget == 0 {
                break 'keys;
            } else {
                // Advance to the next CHAR boundary (a replacement
                // char is 3 bytes; a naive +1 slices mid-char), and
                // never past the end (start can be html.len()).
                let mut n = start + 1;
                while n < html.len() && !html.is_char_boundary(n) {
                    n += 1;
                }
                from = n.min(html.len());
            }
        }
    }

    // 2. Typed script tags carrying raw JSON.
    for ty in ["application/json", "application/ld+json"] {
        for raw in find_typed_bodies(html, ty) {
            let raw: String = raw.to_string();
            if !out.iter().any(|b: &Blob| b.raw == raw) {
                out.push(Blob { raw });
            }
        }
    }

    // 3. GitHub-style `data-target="react-*.embeddedData"` scripts
    // (carry the repo payload + rendered README, no type attr).
    for raw in find_data_target(html, "embeddedData") {
        let raw: String = raw.to_string();
        if !out.iter().any(|b: &Blob| b.raw == raw) {
            out.push(Blob { raw });
        }
    }

    // 4. Modern Next.js (>=13): `self.__next_f.push([k,"..."])`
    // streaming-RSC flight frames. These carry the FULL rendered
    // page (paragraphs under `children`) : the single biggest
    // modern-SPA unlock.
    for frame in find_next_f(html) {
        // Frame is `[k]:"value"` : strip the key prefix so the
        // remainder is a standalone JSON array/object.
        let json = strip_frame_key(&frame);
        if !json.is_empty()
            && json.starts_with(['[', '{'])
            && !out.iter().any(|b: &Blob| b.raw == json)
        {
            out.push(Blob { raw: json });
        }
    }

    out
}

/// Collect decoded `self.__next_f.push([k, "..."])` string values.
fn find_next_f(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let needle = "self.__next_f.push([";
    let mut from = 0usize;
    while from < html.len() {
        let Some(rel) = html[from..].find(needle) else {
            break;
        };
        let body_start = from + rel + needle.len();
        let rest = &html[body_start..];
        // `[k,"` : skip to the opening quote.
        let Some(q) = rest.find('"') else { break };
        // Scan the JS string literal (\" and \\ are escapes).
        let bytes = rest.as_bytes();
        let mut esc = false;
        let mut i = q + 1;
        let end = loop {
            if i >= bytes.len() {
                break rest.len();
            }
            let b = bytes[i];
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                break i;
            }
            i += 1;
        };
        let inner = &rest[q + 1..end];
        let decoded = js_unescape(inner);
        if decoded.len() > 8 {
            out.push(decoded);
        }
        from = body_start + end + 1;
    }
    out
}

/// Decode a JavaScript string literal: `\uXXXX`, `\xXX`, `\\`,
/// `\"`, `\n`, `\r`, `\t`, `\/`, `\b`, `\f`, `\0`.
fn js_unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0usize;
    while i < b.len() {
        if b[i] != b'\\' {
            // Copy the full UTF-8 char.
            let ch_len = utf8_len(b[i]);
            let end = (i + ch_len).min(b.len());
            out.push_str(&s[i..end]);
            i = end;
            continue;
        }
        // Escape sequence.
        let j = i + 1;
        if j >= b.len() {
            break;
        }
        match b[j] {
            b'u' => {
                let hex = s.get(j + 1..j + 5);
                if let Some(h) = hex
                    && let Ok(cp) = u32::from_str_radix(h, 16)
                {
                    out.push(char::from_u32(cp).unwrap_or('\u{fffd}'));
                    i = j + 5;
                } else {
                    out.push('\\');
                    i = j;
                }
            }
            b'x' => {
                let hex = s.get(j + 1..j + 3);
                if let Some(h) = hex
                    && let Ok(cp) = u32::from_str_radix(h, 16)
                {
                    out.push(char::from_u32(cp).unwrap_or('\u{fffd}'));
                    i = j + 3;
                } else {
                    out.push('\\');
                    i = j;
                }
            }
            b'n' => {
                out.push('\n');
                i = j + 1;
            }
            b'r' => {
                out.push('\r');
                i = j + 1;
            }
            b't' => {
                out.push('\t');
                i = j + 1;
            }
            b'b' => {
                out.push('\u{8}');
                i = j + 1;
            }
            b'f' => {
                out.push('\u{c}');
                i = j + 1;
            }
            b'/' => {
                out.push('/');
                i = j + 1;
            }
            _ => {
                // Unknown escape. If the byte after the backslash is
                // a multi-byte UTF-8 lead, advancing to j+1 would land
                // mid-character and the next `&s[i..end]` slice would
                // panic on a hostile page (`\é` inside a flight
                // frame) : copy the full char instead.
                let ch_len = utf8_len(b[j]);
                let end = (j + ch_len).min(b.len());
                if ch_len == 1 {
                    out.push(b[j] as char);
                    i = j + 1;
                } else {
                    out.push_str(&s[j..end]);
                    i = end;
                }
            }
        }
    }
    out
}

fn utf8_len(b0: u8) -> usize {
    if b0 < 0x80 {
        1
    } else if b0 >> 5 == 0b110 {
        2
    } else if b0 >> 4 == 0b1110 {
        3
    } else if b0 >> 3 == 0b11110 {
        4
    } else {
        1
    }
}

/// Strip `[k]:` / `k:` key prefix when the rest is JSON.
fn strip_frame_key(frame: &str) -> String {
    let t = frame.trim();
    let Some(idx) = t.find(':') else {
        return t.to_string();
    };
    let rest = t[idx + 1..].trim();
    if rest.starts_with(['[', '{']) {
        rest.to_string()
    } else {
        t.to_string()
    }
}

/// Find `<script data-target="...embeddedData">` bodies.
fn find_data_target<'a>(html: &'a str, suffix: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let needle = "data-target=\"";
    let mut from = 0usize;
    while from < html.len() {
        let Some(lt) = html[from..].find("<script") else {
            break;
        };
        let tag_start = from + lt;
        let Some(tag_end_rel) = html[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + tag_end_rel;
        let tag = &html[tag_start..tag_end];
        if tag.contains(needle) && tag.contains(suffix) {
            let body_start = tag_end + 1;
            let rest = &html[body_start..];
            if let Some(cs) = rest.find("</script>") {
                let raw = &rest[..cs];
                if !raw.trim().is_empty() {
                    out.push(raw);
                }
            }
        }
        from = tag_end + 1;
    }
    out
}

/// Find `<script ... type="TYP">` open tags and return each
/// raw JSON body (trimmed).
fn find_typed_bodies<'a>(html: &'a str, ty: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let quoted = [format!(r#"type="{ty}""#), format!("type='{ty}'")];
    let mut from = 0usize;
    while from < html.len() {
        let Some(lt) = html[from..].find("<script") else {
            break;
        };
        let tag_start = from + lt;
        let Some(tag_end_rel) = html[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + tag_end_rel;
        let tag = &html[tag_start..tag_end];
        if quoted.iter().any(|needle| tag.contains(needle)) && !tag_id(tag).is_some_and(chrome_id) {
            let body_start = tag_end + 1;
            let rest = &html[body_start..];
            if let Some(cs) = rest.find("</script>") {
                let raw = &rest[..cs];
                if !raw.trim().is_empty() {
                    out.push(raw);
                }
            }
        }
        from = tag_end + 1;
    }
    out
}

/// The `id` attribute of an opening tag's text, if it has one.
fn tag_id(tag: &str) -> Option<&str> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(rel) = lower[from..].find("id") {
        let at = from + rel;
        from = at + 2;
        // `id` as a whole attribute name, not the tail of `data-id`.
        if !lower[..at].ends_with(|c: char| c.is_ascii_whitespace()) {
            continue;
        }
        let rest = tag[at + 2..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let body = &rest[1..];
        return body.find(quote).map(|end| &body[..end]);
    }
    None
}

/// Words that name an application's own settings inside its state:
/// configuration, feature flags and experiments, environment, analytics,
/// and the interface's translations. A subtree under such a key describes
/// the app, never the page.
const CONFIG_WORDS: &[&str] = &[
    "config",
    "configuration",
    "settings",
    "flags",
    "experiments",
    "env",
    "analytics",
    "tracking",
    "i18n",
    "l10n",
    "translations",
];

/// Whether a state key names the app's configuration (`config`,
/// `variantFlags`, `siteSettings`, `i18n`), matched by whole word so
/// `configurable`, `environment` or `content` are read as usual. A false
/// hit drops one subtree from the rescue; the document's own reading is
/// untouched.
pub(super) fn config_key(key: &str) -> bool {
    id_words(key)
        .iter()
        .any(|w| CONFIG_WORDS.contains(&w.as_str()))
}

/// The words an identifier is made of: split at punctuation and at
/// camelCase humps (`AnalyticsConfigurationJSON` → analytics,
/// configuration, json), lowercased.
fn id_words(id: &str) -> Vec<String> {
    let mut words = Vec::new();
    for part in id.split(|c: char| !c.is_ascii_alphanumeric()) {
        let chars: Vec<char> = part.chars().collect();
        let mut word = String::new();
        for (i, &c) in chars.iter().enumerate() {
            let hump = c.is_ascii_uppercase()
                && i > 0
                && (chars[i - 1].is_ascii_lowercase()
                    || chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase())
                        && chars[i - 1].is_ascii_uppercase());
            if hump && !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
            word.push(c.to_ascii_lowercase());
        }
        if !word.is_empty() {
            words.push(word);
        }
    }
    words
}

/// Words that name what a page's chrome stores as JSON: its navigation,
/// header and footer, banners and sign-up prompts, configuration and
/// feature flags, analytics, translations, and bundler bookkeeping.
const CHROME_WORDS: &[&str] = &[
    "nav",
    "navigation",
    "navbar",
    "menu",
    "megamenu",
    "header",
    "footer",
    "banner",
    "modal",
    "popup",
    "newsletter",
    "signup",
    "onetap",
    "consent",
    "cookie",
    "cookies",
    "config",
    "configuration",
    "settings",
    "flags",
    "env",
    "analytics",
    "tracking",
    "tracker",
    "rum",
    "chunks",
    "preloads",
    "i18n",
    "l10n",
    "translations",
    "weglot",
    "alternates",
];

/// Whether a JSON script's `id` says it holds page chrome rather than the
/// page: `_indeed_gnav_config`, `__PFS_TOPNAV_DATA__`, `aws-rum-config`,
/// `StickyBannerTop`. Matched by whole word (and `…nav` compounds), so
/// `__NEXT_DATA__`, `initial-props` or a `Home` component are never
/// taken for chrome. A false hit drops one blob from the rescue; the
/// document's own reading is untouched.
fn chrome_id(id: &str) -> bool {
    id_words(id)
        .iter()
        .any(|w| CHROME_WORDS.contains(&w.as_str()) || (w.len() > 3 && w.ends_with("nav")))
}

/// Extract a balanced JS object/array starting at `s`. Handles
/// strings, escapes, and nested brackets. Returns the JSON-slice.
/// Returns (raw_json, consumed) where `consumed` is the byte
/// position in `s` AFTER the closing bracket. The caller needs
/// this to advance past the value, not into it: using the raw
/// string's length alone misses bytes between the search match
/// and the opening bracket, which can land mid-character.
/// Bytes the global-assignment scan may examine per document, as a
/// multiple of the document length.
const SCAN_BUDGET_MULTIPLIER: usize = 4;

/// The first balanced `{…}`/`[…]` after the marker, with the number
/// of bytes examined so the caller can bound the total work over
/// many markers.
fn extract_js_value_counted(s: &str) -> (Option<(String, usize)>, usize) {
    let bytes = s.as_bytes();
    let mut start = None;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'{' || b == b'[' {
            start = Some(i);
            break;
        }
    }
    let Some(start) = start else {
        return (None, bytes.len());
    };
    let open = bytes[start];
    let mut depth = 0usize;
    let mut in_str = false;
    let mut esc = false;
    let close = if open == b'{' { b'}' } else { b']' };
    for (i, &b) in bytes.iter().enumerate().skip(start) {
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && b == close {
                    let raw = &s[start..=i];
                    return (Some((raw.to_string(), i + 1)), i + 1);
                }
            }
            _ => {}
        }
    }
    (None, bytes.len())
}

// ── JSON walk ─────────────────────────────────────────────────

struct Item {
    text: String,
    score: f32,
    order: usize,
    title_like: bool,
}

fn walk(value: &Value, path: &str, out: &mut Vec<Item>, order: &mut usize, depth: usize) {
    if depth > 24 {
        return;
    }
    match value {
        Value::Object(map) => {
            // Flat ISO country / currency / region lookup tables
            // (`{"AD": "Andorra", "BQ": "Bonaire, Sint Eustatius and Saba", ...}`)
            // are static app dictionaries, never page content (#490).
            if is_code_lookup_map(map) {
                return;
            }
            for (k, v) in map {
                if matches!(
                    k.as_str(),
                    "notFound"
                        | "errorBoundary"
                        | "templateStyles"
                        | "templateScripts"
                        | "user_agent"
                        | "supported_locales"
                        | "compMap"
                        | "codeToName"
                        | "PhoneCodes"
                ) || config_key(k)
                    || (k == "define" && is_serverjs_define_list(v))
                {
                    continue;
                }
                let np = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                walk(v, &np, out, order, depth + 1);
            }
        }
        Value::Array(arr) => {
            if arr.first().and_then(Value::as_str).is_some_and(|module| {
                matches!(
                    module,
                    "Bootloader"
                        | "RequireDeferredReference"
                        | "InstagramUserAgent"
                        | "PolarisLocales"
                )
            }) {
                return;
            }
            for v in arr.iter().take(400) {
                walk(v, path, out, order, depth + 1);
            }
        }
        Value::String(s) => {
            let (score, title_like) = score_string(s, path);
            if score >= 1.5 {
                let ord = *order;
                *order += 1;
                out.push(Item {
                    text: s.clone(),
                    score,
                    order: ord,
                    title_like,
                });
            }
        }
        _ => {}
    }
}

/// Score a string as page content by shape + path.
fn score_string(s: &str, path: &str) -> (f32, bool) {
    let t = s.trim();
    if t.is_empty() {
        return (0.0, false);
    }
    // Hard noise structures: CSS/JS/JSON braces, stylesheet blocks,
    // `key=value` fragments, url(…) / rgb(…) tokens. Real prose
    // (even code snippets) is free of these.
    if t.contains(['{', '}']) {
        return (0.0, false);
    }
    if t.contains("@media")
        || t.contains(":root")
        || t.contains("@font-face")
        || t.contains("url(")
        || t.contains("px;")
        || t.contains("rgb(")
        || t.contains("var(--")
    {
        return (0.0, false);
    }
    let low = t.to_lowercase();
    if [".jpg", ".jpeg", ".png", ".webp", ".gif", ".svg", ".avif"]
        .iter()
        .any(|ext| low.ends_with(ext))
    {
        return (0.0, false);
    }
    if (low.contains("noopener") || low.contains("noreferrer") || low.contains("nofollow"))
        && !t.contains(' ')
    {
        return (0.0, false);
    }
    if looks_like_attr(t) {
        return (0.0, false);
    }
    let lower = path.to_lowercase();

    // Hard rejects: pure URLs, image-ish data, hex/base64 blobs.
    if t.contains("://") || t.starts_with("data:") {
        return (0.0, false);
    }
    let len = t.chars().count();
    // Long single-token blobs (base64, opaque IDs, tracking tokens) :
    // reject unless the path is a real content key AND it reads
    // as prose (has spaces).
    if !t.contains(' ') && len >= 40 {
        return (0.0, false);
    }
    // Wave W: route/manifest fragments (SPA state ships route tables:
    // "/webcast/wallet_api/withdraw/v2") — space-free multi-segment paths
    // are navigation data, never content.
    if !t.contains(' ') && t.matches('/').count() >= 2 {
        return (0.0, false);
    }
    // Wave W: config/identifier junk — snake_case machine tokens
    // ("row_video_only_v86_predict500_copp_full") and embedded UA strings.
    if !t.contains(' ') && (t.matches('_').count() >= 3 || t.matches('.').count() >= 3) {
        return (0.0, false);
    }
    if t.starts_with("Mozilla/") {
        return (0.0, false);
    }
    if class_list(t) || looks_like_mime_list(t) {
        return (0.0, false);
    }
    // Machine names: a space-free ASCII token that is a module or bundle name
    // ("RSTWebWorkerEntrypointBundle"), a hash ("914fa4f6f16ffaeccc81bd5264e520d2"),
    // or a route key ("www/collage-creation-tool", "conversation/:id"). A
    // reader's word has no inner capitals after a lowercase run more than
    // twice, no hex run, no path separator. Space-free scripts (CJK) are not
    // ASCII and never reach this.
    if !t.contains(char::is_whitespace) && t.is_ascii() && machine_token(t) {
        return (0.0, false);
    }
    let letters: usize = t.chars().filter(|c| c.is_alphabetic()).count();
    let tot: usize = t.chars().count();
    if letters == 0 || (letters as f32 / tot.max(1) as f32) < 0.25 {
        return (0.0, false); // numeric/emoji/data
    }

    let mut score: f32 = 0.0;
    let mut title_like = false;

    // Strong signal: path hits a content key.
    let mut key_hit = false;
    for key in GOOD_KEYS {
        if lower.contains(key) {
            score += 2.0;
            key_hit = true;
            if lower
                .rsplit('.')
                .next()
                .is_some_and(|key| TITLE_KEYS.contains(&key))
            {
                title_like = true;
            }
            break;
        }
    }
    for key in BAD_KEYS {
        // Identity fields are tokens: "id" inside "children" is not an ID.
        let bad = if matches!(*key, "id" | "guid") {
            lower.split('.').any(|part| part == *key)
        } else {
            lower.contains(key)
        };
        if bad {
            score -= 3.0;
            break;
        }
    }

    // Shape signals (secondary : only matter with a key hit).
    if t.contains(' ') {
        score += 1.0;
    }
    if t.contains(['.', ',', '!', '?', ':']) {
        score += 0.5;
    }
    let len = t.chars().count();
    if len >= 120 {
        score += 1.0;
    } else if len >= 60 {
        score += 0.5;
    }

    // YouTube/structured-data sections earn a bonus (clean metadata).
    if lower.contains("microformat") || lower.contains("primaryinfo") {
        score += 0.5;
    }

    // Without a real content-key hit, only very long prose-shaped
    // strings survive : short buttons/aria labels stay out.
    if !key_hit {
        // Requires an actual sentence-shaped string: >= 60 chars,
        // words separated by spaces, with sentence punctuation.
        if !(len >= 60 && t.contains(' ') && (t.contains('.') || t.contains('?')))
            || t.split_whitespace().count() < 6
        {
            return (0.0, false);
        }
    }

    (score.max(0.0), title_like)
}

/// A style class list that app state carries as a `className` string
/// ("font-semibold m-0 break-words", "mt-(--spacing-sm-px) text-muted"):
/// lowercase ASCII tokens, no sentence punctuation, mostly hyphenated or
/// variant-prefixed. Three or more such tokens, or two when one has a
/// utility's mark (a digit step `m-0`, `--`, `(`, `:`, `[`, `/`). A pair of
/// plain hyphenated words ("machine-learning deep-learning") is not one.
fn class_list(t: &str) -> bool {
    let tokens: Vec<&str> = t.split_whitespace().collect();
    let n = tokens.len();
    if n < 2
        || !tokens.iter().all(|tok| {
            tok.is_ascii()
                && !tok.bytes().any(|b| b.is_ascii_uppercase())
                && !tok.ends_with(['.', ',', ';', '!', '?'])
        })
    {
        return false;
    }
    let styled = tokens.iter().filter(|tok| tok.contains(['-', ':'])).count();
    let marked = tokens.iter().any(|tok| {
        tok.contains("--")
            || tok.contains(['(', ':', '[', '/'])
            || tok
                .as_bytes()
                .windows(2)
                .any(|w| w[0] == b'-' && w[1].is_ascii_digit())
    });
    (n >= 3 && styled * 3 >= n * 2) || (styled * 2 >= n && marked)
}

/// Whether a JSON object is a static ISO code-to-name lookup map
/// (`{"AD": "Andorra", "BQ": "Bonaire, Sint Eustatius and Saba", ...}`):
/// at least 15 entries where >= 70% of keys are 2-3 char uppercase ASCII codes.
fn is_code_lookup_map(map: &serde_json::Map<String, Value>) -> bool {
    if map.len() < 15 {
        return false;
    }
    let code_keys = map
        .keys()
        .filter(|k| (2..=3).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_uppercase()))
        .count();
    code_keys * 10 >= map.len() * 7
}

/// Whether a `"define"` array carries Meta ServerJS static module definitions
/// (`[["ModuleName", [...deps], {...config}, numericId], ...]`), which hold
/// country tables, phone codes, file-accept lists, and bootloader configs —
/// never page content (real Relay payloads live under `__bbox.result.data`).
fn is_serverjs_define_list(v: &Value) -> bool {
    let Some(arr) = v.as_array() else {
        return false;
    };
    if arr.is_empty() {
        return false;
    }
    let sample = arr.len().min(5);
    let tuple_hits = arr
        .iter()
        .take(sample)
        .filter(|item| {
            item.as_array().is_some_and(|tuple| {
                tuple.len() >= 3
                    && tuple.first().is_some_and(Value::is_string)
                    && tuple.get(1).is_some_and(Value::is_array)
            })
        })
        .count();
    tuple_hits * 2 >= sample
}

/// A comma-separated MIME-type / file-extension accept list
/// (`"video/*, video/x-m4v, video/mp4, .ts, .mkv, image/*"`): at least 4
/// comma-separated tokens where >= 60% are MIME patterns (`type/subtype`) or
/// bare file extensions (`.ext`). Never prose.
fn looks_like_mime_list(t: &str) -> bool {
    if !t.contains(',') {
        return false;
    }
    let parts: Vec<&str> = t
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() < 4 {
        return false;
    }
    let mime_or_ext = parts
        .iter()
        .filter(|p| {
            if p.contains(char::is_whitespace) {
                return false;
            }
            if let Some(ext) = p.strip_prefix('.') {
                return (1..=8).contains(&ext.len())
                    && ext.bytes().all(|b| b.is_ascii_alphanumeric());
            }
            if let Some((maj, sub)) = p.split_once('/') {
                return !maj.is_empty()
                    && !sub.is_empty()
                    && matches!(
                        maj.to_ascii_lowercase().as_str(),
                        "application" | "audio" | "font" | "image" | "text" | "video"
                    )
                    && sub.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'*' | b'-' | b'.' | b'+' | b'_')
                    });
            }
            false
        })
        .count();
    mime_or_ext * 5 >= parts.len() * 3
}

/// A space-free token that names something to a program, not to a reader.
fn machine_token(t: &str) -> bool {
    let humps = t
        .as_bytes()
        .windows(2)
        .filter(|pair| pair[0].is_ascii_lowercase() && pair[1].is_ascii_uppercase())
        .count();
    let hex = t.len() >= 16 && t.bytes().all(|b| b.is_ascii_hexdigit());
    // A long lowerCamelCase name ("cinematicContainerRenderer") or a long
    // all-lowercase kebab key ("engagement-panel-comments-section"). Short
    // brand spellings ("iPadOS", "eBay") and hyphenated words
    // ("state-of-the-art") stay words.
    let lower_camel =
        humps >= 2 && t.len() >= 12 && t.starts_with(|c: char| c.is_ascii_lowercase());
    let kebab = t.len() >= 20
        && t.matches('-').count() >= 3
        && t.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    humps >= 3 || lower_camel || kebab || hex || t.contains(['/', '_', ':', '[', '"', '\\'])
}

/// `key=value[_]key=value` attribute fragments (viewports, meta
/// charset) : no prose. Only fires when before the first space the
/// token is a bare `key=value` pair.
fn looks_like_attr(t: &str) -> bool {
    let first = t
        .split(|c: char| c.is_ascii_whitespace())
        .next()
        .unwrap_or("");
    let Some(eq) = first.find('=') else {
        return false;
    };
    eq >= 2
        && first[eq + 1..].len() >= 2
        && first[..eq]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn dedupe(items: &mut Vec<Item>) {
    let normed: Vec<String> = items
        .iter()
        .map(|i| {
            i.text
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
                .to_lowercase()
        })
        .collect();
    let mut seen: Vec<String> = Vec::new();
    let mut keep = vec![true; items.len()];
    for (i, norm) in normed.iter().enumerate() {
        if norm.is_empty() || seen.iter().any(|s| s == norm) {
            keep[i] = false;
        } else {
            seen.push(norm.clone());
        }
    }
    let mut idx = 0;
    items.retain(|_| {
        let k = keep[idx];
        idx += 1;
        k
    });
    items.sort_by_key(|i| i.order);
}

// ── Render ─────────────────────────────────────────────────────

fn render(items: &[Item], url: &str, preferred_title: Option<String>) -> (String, Option<String>) {
    let mut md = String::new();
    let mut title = preferred_title.filter(|t| !t.trim().is_empty());
    if let Some(t) = &title {
        md.push_str(&format!("# {t}\n\n"));
    }

    // Prefer a short, title-like fragment for the heading.
    for it in items {
        if title.is_none() && it.title_like && it.text.chars().count() <= 200 {
            let clean = strip_html(&it.text);
            if !clean.is_empty() {
                title = Some(clean.clone());
                md.push_str(&format!("# {clean}\n\n"));
                break;
            }
        }
    }
    if title.is_none() {
        // Fallback: derive from URL path.
        if let Ok(u) = url::Url::parse(url) {
            let last = u
                .path_segments()
                .and_then(|mut s| s.next_back())
                .unwrap_or_default();
            if !last.is_empty() && last != "/" {
                let t = last.replace(['-', '+', '_'], " ");
                title = Some(t.clone());
                md.push_str(&format!("# {t}\n\n"));
            }
        }
    }

    let mut emitted = 0usize;
    for it in items {
        if it.title_like && title.as_deref() == Some(strip_html(&it.text).trim()) {
            continue; // heading already shown
        }
        let clean = strip_html(&it.text);
        let clean = clean.trim();
        // A short title-like item heads what follows: as a markdown
        // heading, fetch's outline, section and focus can address it.
        if it.title_like && !clean.is_empty() && clean.chars().count() <= 200 {
            md.push_str(&format!("## {clean}\n\n"));
            continue;
        }
        if clean.chars().count() < 25 {
            continue;
        }
        md.push_str(clean);
        md.push_str("\n\n");
        emitted += 1;
        if emitted >= 240 || md.len() > 60_000 {
            break;
        }
    }

    (md, title)
}

/// Strip HTML tags from a string (embedded HTML in JSON).
fn strip_html(s: &str) -> String {
    if !s.contains('<') || !s.contains('>') {
        return s.to_string();
    }
    // A FRAGMENT has no <body>: the old `select("body")` matched
    // nothing and `unwrap_or_default()` emptied every string that
    // carried markup, so mined items vanished instead of rendering.
    // Walk the fragment root instead; script/style subtrees never
    // contribute (#288).
    let doc = Html::parse_fragment(s);
    let text = super::inline::visible_text_raw(doc.root_element());
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// HTML-entity-unescape the raw JSON (DOM encodes it).
fn unescape(raw: &str) -> String {
    // The blob may contain &quot; &amp; &lt; &gt; &#39; : decode the
    // common ones (serde_json decodes the rest).
    let mut s = raw.to_string();
    for (from, to) in [
        ("&quot;", "\""),
        ("&#34;", "\""),
        ("&amp;", "&"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&#39;", "'"),
        ("&#x27;", "'"),
        ("&apos;", "'"),
    ] {
        s = s.replace(from, to);
    }
    s
}

fn extract_site(url: &str) -> Option<String> {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_string()))
}

fn guess_lang(md: &str) -> String {
    let info = super::language::detect_from_text(md);
    // Check Kana before Han so Japanese text containing kanji isn't mislabeled "zh".
    if info.scripts.contains(&super::language::Script::Kana) {
        "ja".into()
    } else if info.script == super::language::Script::Hangul {
        "ko".into()
    } else if info.script == super::language::Script::Han {
        "zh".into()
    } else if matches!(
        info.script,
        super::language::Script::Latin | super::language::Script::Other
    ) {
        "en".into()
    } else {
        "unknown".into()
    }
}

/// Apply caller's max_chars/offset (shared shape with DonSift).
fn paginate(full: &str, opts: &ExtractOptions) -> (String, Option<usize>) {
    let max = opts.max_chars.unwrap_or(16_000).max(200);
    super::paginate_public(full, opts.offset, max)
}

#[cfg(test)]
mod tests {
    // Ids seen on live pages: what chrome names its JSON, and what pages
    // name their content.
    #[test]
    fn a_json_script_named_for_page_chrome_is_not_content() {
        for chrome in [
            "_indeed_gnav_config",
            "_indeed_gnav_footer_config",
            "__PFS_TOPNAV_DATA__",
            "__PFS_PRODUCTNAV_DATA__",
            "raspberry-semrush-navigation-data",
            "js-react-on-rails-component-Nav-react-component-1a2b",
            "js-react-on-rails-component-Footer-react-component-9f",
            "js-react-on-rails-component-StickyBannerTop-react-component-3",
            "js-react-on-rails-component-MarketingModal-react-component-7",
            "NewsletterSignup__json",
            "client-env",
            "wp-emoji-settings",
            "AnalyticsConfigurationJSON",
            "aws-rum-config",
            "page-kit-flags-embed",
            "__LOADABLE_REQUIRED_CHUNKS__",
            "weglot-data",
            "locale-alternates",
        ] {
            assert!(super::chrome_id(chrome), "{chrome}");
        }
        for content in [
            "__NEXT_DATA__",
            "__NUXT_DATA__",
            "initial-props",
            "redux-store-state",
            "serialized-server-data",
            "crate-metadata",
            "ng-state",
            "fin-trending-tickers",
            "js-react-on-rails-component-Home-react-component-1a",
            "ProductJson-product-template",
            "canvas-data",
        ] {
            assert!(!super::chrome_id(content), "{content}");
        }
    }

    #[test]
    fn the_rescue_reads_no_chrome_json() {
        // The same prose is content under a page's data id and chrome under
        // a navigation config's.
        let payload = serde_json::json!({"children": [
            {"title": "Are you still interested in this job opportunity?"},
            {"text": "Thanks for the opportunity, but I am no longer interested at this time. I will reach back out if things change. ".repeat(6)}
        ]});
        let page = |id: &str| {
            format!(
                r#"<title>Job Search</title><script id="{id}" type="application/json">{payload}</script>"#
            )
        };
        let url = "https://example.com/";
        assert!(super::extract(&page("_indeed_gnav_config"), url, &Default::default()).is_none());
        assert!(super::extract(&page("__NEXT_DATA__"), url, &Default::default()).is_some());
        assert_eq!(
            super::tag_id(r#"<script data-id="x" id='page-data' type="application/json""#),
            Some("page-data")
        );
        assert_eq!(
            super::tag_id(r#"<script data-id="x" type="application/json""#),
            None
        );
    }

    #[test]
    fn the_rescue_reads_no_app_configuration_from_the_state() {
        // Medium's missing-post shell: the page's state carries the app's
        // payment plans and build under `config` and its experiments under
        // `variantFlags`; the article, when there is one, sits beside them.
        let state = |post: &str| {
            serde_json::json!({
                "config": {"version": "main-20261106-194312-0396eea50c", "paypal": {"monthlyPlan": {
                    "name": "Medium Membership (Monthly) with setup fee",
                    "description": "Unlimited access to the best and brightest stories on Medium. Membership billed monthly."
                }}},
                "variantFlags": [{"name": "enable_tick_landing_page", "description": "Shows the new landing page to readers who arrive from search."}],
                "siteSettings": {"tagline": "Where good ideas find you, every single day of the week."},
                "configurable": {"text": format!("{post} ")},
                "post": {"content": post},
            })
        };
        let page = |post: &str| {
            format!(
                "<title>Medium</title><script>window.__PRELOADED_STATE__ = {};</script>",
                state(post)
            )
        };
        let url = "https://medium.com/@someone/a-post-123";
        let missing = super::extract(&page(""), url, &Default::default());
        assert!(missing.is_none(), "{:?}", missing.map(|e| e.markdown));
        let story = "The river had been rising for three days before anyone in the valley thought to move the grain. ".repeat(6);
        let ex = super::extract(&page(&story), url, &Default::default()).unwrap();
        assert!(ex.markdown.contains("The river had been rising"));
        for noise in ["Membership", "main-2026", "landing page", "good ideas"] {
            assert!(!ex.markdown.contains(noise), "{noise}: {}", ex.markdown);
        }
        assert!(super::config_key("featureFlags") && super::config_key("i18n"));
        assert!(!super::config_key("configurable") && !super::config_key("environment"));
    }

    #[test]
    fn report_audit_js_rescue_excludes_bootstrap_configuration_without_losing_prose() {
        let payload = serde_json::json!({"require": [
            ["Bootloader", [], {"description":"Unused module prose. ".repeat(50)}],
            ["PolarisLocales", [], {"text":"Simplified Chinese (China)".repeat(30)}],
            ["RelayPrefetchedStreamCache", [], {"content": "Public profile has actual biography and useful information. ".repeat(15)}]
        ], "user_agent": "Mozilla/5.0 Chrome/151.0.0.0 Safari/537.36", "compMap": {"description":"Fake configuration prose. ".repeat(50)}});
        let html =
            format!("<title>Profile</title><script type='application/json'>{payload}</script>");
        let ex = super::extract(&html, "https://example.com/profile", &Default::default()).unwrap();
        assert!(ex.markdown.contains("actual biography"));
        for noise in [
            "Unused module",
            "Simplified Chinese",
            "Mozilla/5.0",
            "Fake configuration",
        ] {
            assert!(!ex.markdown.contains(noise));
        }
    }

    #[test]
    fn report_audit_js_rescue_read_controls_use_the_recovered_evidence() {
        let payload = serde_json::json!({"children": [
            {"title": "Funding history and valuation"},
            {"text": "Funding round raised a billion dollars for research and development. ".repeat(12)},
            {"title": "Unrelated manufacturing details"},
            {"text": "Manufacturing involves assembly equipment and complicated machinery. ".repeat(15)}
        ]});
        let html = format!(
            "<title>Company information</title><script type='application/json'>{payload}</script>"
        );
        // fetch's views reach the rescued evidence through its headings.
        use crate::extract::view::{self, Term, View};
        let whole =
            super::extract(&html, "https://example.com/company", &Default::default()).unwrap();
        let selected = view::render(
            &whole.markdown,
            &View {
                section: Some("Funding history".into()),
                max_chars: 100_000,
                ..View::default()
            },
            None,
        );
        assert!(
            selected.text.contains("a billion dollars"),
            "{}",
            selected.text
        );
        assert!(
            !selected.text.contains("assembly equipment"),
            "{}",
            selected.text
        );
        let probed = view::render(
            &whole.markdown,
            &View {
                must_contain: vec![Term::parse("a billion dollars").unwrap()],
                ..View::default()
            },
            None,
        );
        assert_eq!(
            probed.verdict,
            Some(view::Verdict::Match),
            "{}",
            probed.text
        );
        assert!(probed.text.len() < 1000);
        let focused = super::extract(
            &html,
            "https://example.com/company",
            &crate::extract::ExtractOptions {
                focus: Some("funding billion research".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(focused.markdown.contains("a billion dollars"));
        assert!(!focused.markdown.contains("assembly equipment"));
    }

    #[test]
    fn report_audit_js_rescue_rejects_inactive_routes_and_asset_titles() {
        // Shape captured from Figma's RSC route: notFound and live children
        // coexist, with Sanity asset metadata in the same page data.
        let payload = serde_json::json!({
            "notFound": [["$", "title", null, {"children": "404: This page could not be found."}]],
            "originalFilename": "Homepage Hero Thumbnail (1).jpg",
            "children": [
                {"title": "The real page heading appears here"},
                {"text": "First real paragraph explains the collaborative canvas and its design tools. ".repeat(5)},
                {"title": "Another meaningful section heading"},
                {"text": "Second real paragraph gives practical design instructions and product details. ".repeat(5)}
            ]
        });
        let html = format!(
            "<html><title>Figma: The collaborative canvas</title><script type='application/json'>{payload}</script><body></body></html>"
        );
        let ex = super::extract(
            &html,
            "https://www.figma.com/",
            &crate::extract::ExtractOptions::default(),
        )
        .unwrap();
        assert_eq!(ex.title.as_deref(), Some("Figma: The collaborative canvas"));
        assert!(!ex.markdown.contains("404:") && !ex.markdown.contains("Thumbnail"));
        for text in [
            "The real page heading",
            "Another meaningful section",
            "First real paragraph",
            "Second real paragraph",
        ] {
            assert!(ex.markdown.contains(text));
        }
        assert!(
            ex.markdown.find("First real paragraph") < ex.markdown.find("Second real paragraph")
        );
        let opts = crate::extract::ExtractOptions {
            max_chars: Some(200),
            ..Default::default()
        };
        let cut = super::extract(&html, "https://www.figma.com/", &opts).unwrap();
        assert!(cut.markdown.len() <= 200 && cut.next_offset.is_some());
    }

    #[test]
    fn machine_names_in_page_data_are_not_content() {
        // Shapes captured 2026-11-07: WhatsApp's worker bundles (under `name`),
        // Pinterest's route table and asset hashes (under `children`). Alone
        // they were served as the page; beside real text they must not lead it.
        let payload = serde_json::json!({
            "workers": [
                {"name": "RSTWebWorkerEntrypointBundle"},
                {"name": "WAWebVoipVideoRendererWorkerBundle"},
                {"name": "ZenonSignalingSharedWorkerV2Bundle"}
            ],
            "children": [
                {"id": "www/collage-creation-tool", "entry": "www/creator-onboarding-landing"},
                {"text": "conversation/:conversation_id"},
                {"text": "914fa4f6f16ffaeccc81bd5264e520d2"},
                {"title": "Today was my last day at the old start-up"},
                {"text": "Next up is a little start-up in Palo Alto, where the work is about sharing what people find. ".repeat(5)}
            ]
        });
        let html = format!(
            "<html><title>Pin</title><script type='application/json'>{payload}</script><body></body></html>"
        );
        let ex = super::extract(&html, "https://www.pinterest.com/pin/1/", &opts()).unwrap();
        for junk in [
            "WorkerBundle",
            "collage-creation",
            ":conversation_id",
            "914fa4f6",
        ] {
            assert!(!ex.markdown.contains(junk), "{junk} in {}", ex.markdown);
        }
        assert!(ex.markdown.contains("Today was my last day"));
        assert!(ex.markdown.contains("little start-up in Palo Alto"));
        // Machine names alone recover nothing.
        let names = serde_json::json!({"workers": (0..40)
            .map(|n| serde_json::json!({"name": format!("WAWebModule{n}RendererWorkerBundle")}))
            .collect::<Vec<_>>()});
        let html = format!("<html><script type='application/json'>{names}</script></html>");
        assert!(super::extract(&html, "https://web.whatsapp.com/", &opts()).is_none());
        // Words a reader uses stay: a product name with one inner capital, CJK.
        assert!(super::class_list(
            "font-semibold m-0 break-words font-heading-3 text-heading-3 leading-heading-3"
        ));
        assert!(super::class_list(
            "mt-(--spacing-sm-px) text-(length:--text-caption-1-size) text-muted-foreground"
        ));
        assert!(super::class_list("flex px-4"));
        assert!(!super::class_list("machine-learning deep-learning"));
        assert!(!super::class_list("a well-known, state-of-the-art tool"));
        assert!(!super::class_list("Use --dry-run first"));
        assert!(!super::class_list("e-mail"));
        assert!(!super::machine_token("PlayStation"));
        assert!(!super::machine_token("McDonald's"));
        assert!(super::machine_token("RSTWebWorkerEntrypointBundle"));
        // YouTube's renderer and panel names.
        assert!(super::machine_token("cinematicContainerRenderer"));
        assert!(super::machine_token("expandableMetadataRenderer"));
        assert!(super::machine_token("engagement-panel-comments-section"));
        for word in [
            "iPadOS",
            "eBay",
            "iPhone",
            "state-of-the-art",
            "JavaScript",
            "mother-in-law",
        ] {
            assert!(!super::machine_token(word), "{word}");
        }
    }

    /// Fuzzer find (CI, 2026-08-22): a global-assignment match at
    /// the END of input advanced `from` past the string and/or
    /// mid-replacement-char : `html[from..]` panicked. The advance
    /// now floors to the next char boundary, clamped to len.
    #[test]
    fn global_match_at_end_of_input_no_panic() {
        // crash-652047c9: 0x97 lead byte (→ U+FFFD) + "[ndow.__NUXT__ = "
        let html = String::from_utf8_lossy(&[
            0x97, b'[', b'n', b'd', b'o', b'w', b'.', b'_', b'_', b'N', b'U', b'X', b'T', b'_',
            b'_', b' ', b'=', b' ',
        ])
        .into_owned();
        let _ = find_blobs(&html);
    }

    // Every marker with no value behind it rescanned the rest of the
    // document: 512 KiB of them was minutes.
    #[test]
    fn repeated_valueless_markers_are_bounded_by_the_scan_budget() {
        let html = "window.__NEXT_DATA__ = ".repeat(512 * 1024 / 23);
        let started = std::time::Instant::now();
        let blobs = find_blobs(&html);
        assert!(blobs.is_empty());
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "took {:?}",
            started.elapsed()
        );
        // The same markers with a value at the end: the value is
        // still found, once, before the budget matters.
        let html = format!("{}{{\"a\":1}}", "window.__NEXT_DATA__ = ".repeat(1000));
        let blobs = find_blobs(&html);
        assert_eq!(blobs.len(), 1);
        assert_eq!(blobs[0].raw, "{\"a\":1}");
    }

    #[test]
    fn global_match_inside_multibyte_no_panic() {
        let html = "x\u{FFFD}__NUXT__ = \u{FFFD}tail";
        let _ = find_blobs(html);
    }

    /// Fuzzer find (CI, 2026-08-25): `__NUXT__ = ` followed by
    /// invalid UTF-8 (→ U+FFFD) then `c<>[]`. The `[` and `]` form
    /// a valid JSON array, so `extract_js_value` returns "[]" (2
    /// bytes). But `from = start + raw_len` = 37 + 2 = 39, which
    /// is inside the U+FFFD at bytes 37..40. The fix: advance by
    /// the consumed byte count (position after `]` in the slice),
    /// not the raw string's length.
    #[test]
    fn global_match_with_gap_before_bracket_no_panic() {
        let html = String::from_utf8_lossy(&[
            0x03, 0x00, 0x00, 0x09, b')', b'<', b'<', b'>', b'[', b'c', b'<', b'>', b'[', b']',
            0x09, b')', b'<', b'/', b'C', b'<', b'>', b'[', b']', b'/', 0x01, b'.', b'_', b'_',
            b'N', b'U', b'X', b'T', b'_', b'_', b' ', b'=', b' ', 0xff, 0x56, 0xbf, 0xbf, 0xff,
            0xff, 0xff, 0xff, 0x28, 0xc2, 0xff, 0x18, 0x8b, b'c', b'<', b'>', b'[', b']', 0x09,
            b')', 0xbf, 0xbf, 0xbf, b'<', b'/', b'C', 0xbf, b'<',
        ])
        .into_owned();
        let _ = find_blobs(&html);
    }

    use super::*;
    use crate::extract::ExtractOptions;

    fn opts() -> ExtractOptions {
        ExtractOptions::default()
    }

    #[test]
    fn js_unescape_handles_unicode_and_quotes() {
        assert_eq!(js_unescape("a\\u003cb\\u003e"), "a<b>");
        assert_eq!(js_unescape("say \\\"hi\\\""), "say \"hi\"");
        assert_eq!(js_unescape("line1\\nline2"), "line1\nline2");
        assert_eq!(js_unescape("\\\\ path"), "\\ path");
        assert_eq!(js_unescape("\\u00e9tude"), "étude");
        assert_eq!(js_unescape("plain"), "plain");
    }

    #[test]
    fn js_unescape_backslash_before_multibyte_char() {
        // Hostile/sloppy page: a literal backslash before a multi-byte
        // UTF-8 char. The catch-all escape arm used to advance to a
        // non-char-boundary index and panic on the next slice.
        assert_eq!(js_unescape("\\é"), "é");
        assert_eq!(js_unescape("\\末日乐园"), "末日乐园");
        assert_eq!(js_unescape("a\\éb"), "aéb");
        assert_eq!(js_unescape("\\🚀x"), "🚀x");
    }

    #[test]
    fn paginate_huge_max_chars_no_panic() {
        let full = "段落一\n\n段落二\n\n段落三".repeat(100);
        let o = ExtractOptions {
            max_chars: Some(usize::MAX - 5),
            offset: 1,
            ..opts()
        };
        let (slice, _) = paginate(&full, &o);
        assert!(
            !slice.is_empty(),
            "saturating add must not wrap end < start"
        );
    }

    #[test]
    fn find_next_f_collects_frames() {
        // Real frames are long JSON arrays (>{:?} chars) - short
        // fragments are intentionally dropped as micro-junk.
        let html = r#"<script>self.__next_f.push([1,"52:[\"$\",\"p\",null,{\"children\":\"Hello from the server\"}]"]);self.__next_f.push([2,"61:[\"$\",\"h2\",null,{\"children\":\"A second paragraph of text\"}]"]);</script>"#;
        let frames = find_next_f(html);
        assert_eq!(frames.len(), 2, "two push frames decoded");
        assert!(
            frames[0].contains("Hello from the server"),
            "frame 0: {}",
            frames[0]
        );
        assert!(
            frames[1].contains("A second paragraph"),
            "frame 1: {}",
            frames[1]
        );
    }

    #[test]
    fn extract_wins_from_next_f_rsc_frames() {
        // A Next.js SPA shell whose body is empty but whose RSC
        // flight frames carry the article prose (>= 400 chars so
        // the real threshold passes).
        let para = |n: usize| {
            format!(
                "This is body paragraph number {} of the article -- containing enough substantial prose across several sentences that it reads as genuine written content rather than a short label or fragment.",
                n
            )
        };
        let mut body = String::new();
        for i in 0..6 {
            body.push_str(&format!(
                r#"self.__next_f.push([{},"{}:[\"$\",\"p\",null,{{\"children\":\"{}\"}}]"]);"#,
                i + 1,
                i + 50,
                para(i)
            ));
        }
        let html = format!(
            r#"<html><head><title>My Next Page</title></head><body><div id="root"></div><script>{body}</script></body></html>"#
        );
        let res = extract(&html, "https://example.com/post/1", &opts());
        let e = res.expect("jsdata should extract RSC content");
        assert!(e.total_chars >= 400, "has body: {}", e.total_chars);
        let p0: String = para(0).chars().take(30).collect();
        let p5: String = para(5).chars().take(30).collect();
        assert!(e.markdown.contains(&p0), "first paragraph present");
        assert!(
            e.markdown.contains(&p5),
            "later paragraph present (ordering/dedupe intact)"
        );
    }

    #[test]
    fn extract_none_on_pure_shell_without_json() {
        // A plain static HTML body : jsdata must not claim it.
        let html = "<html><body><p>Just a normal server-side page, no embedded JSON anywhere in this document.</p></body></html>";
        assert!(extract(html, "https://example.com/x", &opts()).is_none());
    }

    #[test]
    fn extract_none_when_only_config_noise() {
        // Embedded JSON with only ids/urls : must not produce
        // "content". Ensure we don't fabricate prose from config.
        let html = r#"<script type="application/json">{"sessionId":"abc123","tracking":{"url":"/api/t","nonce":"deadbeefdecafbad"}}</script>"#;
        assert!(extract(html, "https://example.com/a", &opts()).is_none());
    }

    #[test]
    fn score_rejects_css_and_attrs() {
        assert_eq!(
            score_string(
                "@media (prefers-color-scheme:dark){body{color:#000}}",
                ".footer.style"
            ),
            (0.0, false)
        );
        assert_eq!(
            score_string("width=device-width,initial-scale=1.0", ".viewport"),
            (0.0, false)
        );
        // A real title under a title path scores positive + title_like.
        let (score, titley) = score_string("Making Navigations Instant in v0", ".flattened.title");
        assert!(score > 2.0, "title scores: {score}");
        assert!(titley, "title flagged");
    }

    #[test]
    fn dedupe_keeps_distinct_content() {
        let mut items = vec![
            Item {
                text: "short description".into(),
                score: 4.0,
                order: 0,
                title_like: true,
            },
            Item {
                text: "a genuinely different long body of text that should survive".into(),
                score: 5.0,
                order: 1,
                title_like: false,
            },
            Item {
                text: "short description".into(),
                score: 4.0,
                order: 2,
                title_like: true,
            },
        ];
        dedupe(&mut items);
        assert_eq!(items.len(), 2, "exact dup removed, distinct kept");
    }

    #[test]
    fn strip_frame_key_passes_through_plain_json() {
        assert_eq!(strip_frame_key("[\"$\",\"p\"]"), "[\"$\",\"p\"]");
        assert_eq!(strip_frame_key("12:{\"a\":1}"), "{\"a\":1}");
    }
}

#[cfg(test)]
mod strip_html_guard_tests {
    use super::strip_html;

    // A mined string carrying a script element must not leak its
    // source into the rendered item (#288's class).
    #[test]
    fn strip_html_never_leaks_script_text() {
        let out = strip_html("Hello <script>var leak = 1;</script>world");
        assert!(!out.contains("leak"), "{out}");
        assert!(out.contains("Hello"), "{out}");
        assert!(out.contains("world"), "{out}");
    }
}

#[cfg(test)]
mod wave_w_state_walk {
    use super::*;

    #[test]
    fn wave_walks_a_content_bearing_state() {
        let json = format!(
            "{{\"videos\":[{}]}}",
            (0..12)
                .map(|i| {
                    let notes = format!(
                        "Episode {} notes: {}",
                        i,
                        "A deep dive into transport design, stealth and honesty signals. ".repeat(3)
                    );
                    format!(
                        "{{\"title\":\"Episode {} — building fast fetch tiers\",\"description\":\"{}\"}}",
                        i, notes
                    )
                })
                .collect::<Vec<_>>()
                .join(",")
        );
        let opts = ExtractOptions::default();
        let ex = extract_state("feed", &json, "https://example.tv/", &opts)
            .expect("a content-bearing state must extract");
        assert!(ex.total_chars > 400, "total_chars={}", ex.total_chars);
        assert!(!ex.thin, "state content is not thin");
        assert!(ex.markdown.contains("Episode 0"), "titles must survive");
    }

    #[test]
    fn wave_a_content_free_state_is_honestly_rejected() {
        // The logged-out youtube.com variant ships a ytInitialData with UI
        // chrome only (no consent cookies -> no feed): the walker must NOT
        // dress it up as content.
        let Ok(json) = std::fs::read_to_string("/var/tmp/v5wave/ytstate.json") else {
            // The captured blob is ephemeral; the same property is pinned
            // synthetically so the assertion never silently disappears:
            // UI-chrome-only state must be rejected, not dressed as content.
            let chrome_only = "{\"header\":{\"title\":\"YouTube\",\"menu\":[{\"label\":\"About\"},{\"label\":\"Press\"},{\"label\":\"Copyright\"},{\"label\":\"Contact us\"},{\"label\":\"Creators\"},{\"label\":\"Advertise\"},{\"label\":\"Developers\"}]}}";
            assert!(
                extract_state(
                    "ytInitialData",
                    chrome_only,
                    "https://www.youtube.com/",
                    &ExtractOptions::default()
                )
                .is_none()
            );
            return;
        };
        let opts = ExtractOptions::default();
        assert!(extract_state("ytInitialData", &json, "https://www.youtube.com/", &opts).is_none());
    }

    #[test]
    fn issue_490_skips_serverjs_define_country_tables_and_mime_accept_lists() {
        let fb_like = r#"<!DOCTYPE html><html><head><title>Smithsonian</title></head><body>
        <script type="application/json" data-sjs>
        {"require":[["ScheduledServerJS","handle",null,[{"__bbox":{"define":[
          ["CountryNames",[],{"codeToName":{
            "AD":"Principality of Andorra","AE":"United Arab Emirates","AF":"Afghanistan",
            "AG":"Antigua and Barbuda","AI":"Anguilla","AL":"Albania","AM":"Armenia",
            "AO":"Angola","AQ":"Antarctica","AR":"Argentina","AS":"American Samoa",
            "AT":"Austria","AU":"Australia","AW":"Aruba","AX":"Aland Islands (Finland)",
            "BQ":"Bonaire, Sint Eustatius and Saba","CD":"Democratic Republic of the Congo",
            "FM":"Federated States of Micronesia","GS":"South Georgia and the South Sandwich Islands",
            "HM":"Heard Island and McDonald Islands","IO":"British Indian Ocean Territory",
            "PM":"Saint Pierre and Miquelon","TF":"French Southern and Antarctic Lands",
            "UM":"United States Minor Outlying Islands","VC":"Saint Vincent and the Grenadines",
            "VI":"United States Virgin Islands"
          }},1],
          ["CometFileUploadAccept",[],{
            "both":"video/*,  video/x-m4v, video/webm, video/x-ms-wmv, video/x-msvideo, video/3gpp, video/flv, video/x-flv, video/mp4, video/quicktime, video/mpeg, video/ogv, .ts, .mkv, image/*, image/heic, image/heif",
            "files":"application/*, application/pdf, application/x-pdf, application/x-bzpdf, application/x-gzpdf, application/msword, application/vnd.openxmlformats-officedocument.wordprocessingml.document"
          },2]
        ]}}]]]}
        </script></body></html>"#;
        let out = extract(
            fb_like,
            "https://www.facebook.com/Smithsonian",
            &ExtractOptions::default(),
        );
        assert!(
            out.is_none(),
            "static ServerJS define tables & MIME accept lists must not be served as page content, got: {:?}",
            out.map(|e| e.markdown)
        );
    }

    #[test]
    fn issue_490_preserves_real_prose_mentioning_countries_and_formats() {
        // Negative control: normal article prose that mentions country names or MIME types stays readable.
        let article = r#"{"article":{"title":"Global Museum Archive","body":"The Smithsonian curates collections across the Democratic Republic of the Congo, Federated States of Micronesia, and United States Virgin Islands. Researchers submit archival scans in video/mp4 and application/pdf formats alongside detailed provenance essays documenting each artifact's history, conservation status, exhibition schedule, and open-access catalog records for public scholarship and museum educators worldwide."}}"#;
        let ex = extract_state(
            "article",
            article,
            "https://example.org/archive",
            &ExtractOptions::default(),
        )
        .expect("real prose mentioning countries and MIME types must still extract");
        assert!(ex.markdown.contains("Democratic Republic of the Congo"));
        assert!(ex.markdown.contains("application/pdf"));
    }
}
