//! Content contracts.
//!
//! A fetch is only content if the served document satisfies its contract. The
//! checks are the frozen corpus's own predicates — title, minimum text, required
//! phrases, selector counts — so a pass here means the same thing it meant in the
//! baseline. Nothing in this module can be relaxed to make a fetch look better;
//! predicates are data, taken from the manifest.

use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct SelectorRule {
    pub selector: String,
    #[serde(default)]
    pub min_count: Option<usize>,
    #[serde(default)]
    pub min_text_chars: Option<usize>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Contract {
    #[serde(default)]
    pub title_contains: Option<String>,
    #[serde(default)]
    pub text_contains: Option<Vec<String>>,
    #[serde(default)]
    pub min_text_chars: Option<usize>,
    /// The floor on *content* text: visible characters of the body outside
    /// frame chrome (nav/header/footer/aside). A page whose characters are all
    /// its navigation, legal lines and footer passes any total-text floor while
    /// carrying nothing a reader came for — the shape of a client-rendered
    /// shell and of a mis-served refusal. Set by the generic contract.
    #[serde(default)]
    pub min_content_chars: Option<usize>,
    #[serde(default)]
    pub selectors: Option<Vec<SelectorRule>>,
    #[serde(default)]
    pub allowed_origins: Option<Vec<String>>,
    /// A short page that asks for a human ("prove your humanity") is a wall,
    /// whatever its length: on for the generic contract, which has no phrase of
    /// the real page to look for.
    #[serde(default)]
    pub refuse_human_asks: bool,
}

/// The most visible text a page asking for a human carries: an interstitial
/// is a sentence or two plus a footer; an article that quotes such a phrase is
/// far longer.
pub const HUMAN_ASK_TEXT_MAX: usize = 1500;

/// Titles of the pages a site serves *instead of* the document — a refusal or
/// an interstitial — matched against the `<title>` and the first `<h1>` of a
/// page no longer than [`HUMAN_ASK_TEXT_MAX`]. A title *starts with* one of
/// these (a site suffix may follow).
const REFUSAL_TITLE_PREFIXES: &[&str] = &[
    "access denied",
    "access to this page has been denied",
    "robot or human",
    "are you a robot",
    "are you human",
    "just a moment",
    "attention required",
    "pardon our interruption",
    "request rejected",
    "request blocked",
    "request unsuccessful",
    "sorry, you have been blocked",
    "sorry, you've been blocked",
    "sorry, you are blocked",
    "you have been blocked",
    "you've been blocked",
    "you are blocked",
    "human verification",
    "bot verification",
    "verify you are human",
    "verify you're human",
    "verifying you are human",
    "security check",
    "one more step",
    "checking your browser",
    "checking you are not a bot",
    "making sure you're not a bot",
    "making sure you are not a bot",
    "verifying you are not a bot",
    "403 forbidden",
    "error 403",
    "429 too many requests",
    "too many requests",
    // The site refusing this client's browser (Teams: "Unsupported Browser |
    // Microsoft Teams", 388 characters of text, so it passed the length floor).
    "unsupported browser",
    "browser not supported",
    "browser is not supported",
    "your browser is not supported",
    "your browser isn't supported",
];

/// Single words that are a refusal only when they are the whole title: a
/// page titled "Forbidden Planet" is not one.
const REFUSAL_TITLES_EXACT: &[&str] = &["forbidden", "blocked", "denied", "error"];

/// The refusal or interstitial a short page's title or first heading names,
/// if any. `title` and `heading` are as the page shows them.
pub fn refusal_title(title: &str, heading: &str) -> Option<&'static str> {
    [title, heading].into_iter().find_map(|line| {
        let line = fold_quotes(&line.trim().to_lowercase());
        let line = line.trim_end_matches(['.', '!', '?', ' ']);
        REFUSAL_TITLE_PREFIXES
            .iter()
            // A whole-word prefix: "Security Checklist" is not "Security Check".
            .find(|prefix| {
                line.strip_prefix(**prefix)
                    .is_some_and(|rest| !rest.starts_with(|next: char| next.is_alphanumeric()))
            })
            .or_else(|| REFUSAL_TITLES_EXACT.iter().find(|exact| line == **exact))
            .copied()
    })
}

/// The refusal or interstitial a short document is, read from its title and
/// first heading; `None` for a page with more visible text than an
/// interstitial carries, or one too large to be one.
pub fn refusal_page(body: &str) -> Option<&'static str> {
    // An interstitial is a few KB of markup and script; a megabyte is a page.
    if body.len() > 1 << 20 {
        return None;
    }
    let document = Html::parse_document(&strip_noise(body));
    let text = normalize_iter(document.root_element().text());
    if text.chars().count() > HUMAN_ASK_TEXT_MAX {
        return None;
    }
    let first = |selector: &Selector| {
        document
            .select(selector)
            .next()
            .map(|node| node.text().collect::<String>())
            .unwrap_or_default()
    };
    refusal_title(&first(&SEL_TITLE), &first(&SEL_H1))
}

/// Titles of a page an origin serves *instead of* the document: a script
/// gate, a country chooser, a language prompt. A short page whose title names
/// one of these is not the page, whatever its visible length.
const GATE_TITLES: &[&str] = &[
    "select your country",
    "select your location",
    "select your region",
    "choose your country",
    "choose your location",
    "choose your region",
    "javascript is required",
    "javascript required",
    "enable javascript",
    "javascript must be enabled",
    "please enable javascript",
    "this site requires javascript",
    "trouble accessing",
];

/// The same gates in a short page's text. `enablejs` is the retry route a
/// JS-less client is handed; the rest are the sentence a gate prints.
const GATE_TEXT: &[&str] = &[
    "enable javascript",
    "javascript is disabled",
    "javascript must be enabled",
    "javascript is required",
    "please enable javascript",
    "requires javascript",
    "you need to enable javascript",
    "trouble accessing",
    "enablejs",
    "click the button below to continue shopping",
];

/// The site's own outage apology, standing where the document should be. A page
/// that says it has nothing is not content, whatever its length.
const OUTAGE_PHRASES: &[&str] = &[
    "this page is currently unavailable",
    "this page is temporarily unavailable",
    "we're sorry! this page",
    "this page isn't available",
    "this page is not available",
    "the page you requested is unavailable",
];

/// Currency names a locale picker prints beside its countries. Word matches
/// only: `sol` is not `solution`.
const CURRENCY_NAMES: &[&str] = &[
    "dollar",
    "euro",
    "pound",
    "franc",
    "peso",
    "rupee",
    "yen",
    "yuan",
    "krone",
    "krona",
    "guilder",
    "dirham",
    "rial",
    "riyal",
    "lira",
    "ruble",
    "zloty",
    "forint",
    "kip",
    "dong",
    "baht",
    "ringgit",
    "rupiah",
    "shekel",
    "rand",
    "naira",
    "cedi",
    "birr",
    "kwacha",
    "escudo",
    "dinar",
    "lek",
    "lev",
    "kuna",
    "denar",
    "taka",
    "afghani",
    "bolivar",
    "colon",
    "cordoba",
    "lempira",
    "quetzal",
    "balboa",
    "guarani",
    "sol",
    "sucre",
    "ouguiya",
    "loti",
    "lilangeni",
    "ariary",
    "rufiyaa",
    "marka",
    "koruna",
    "pula",
    "manat",
    "som",
    "tenge",
    "hryvnia",
    "lari",
    "dram",
];

/// A locale/currency picker's text: a short page with no prose sentence,
/// countries joined by "and", and at least three currencies. A page with a
/// sentence is prose; a picker is names. This is the gate sites serve a fresh
/// client instead of the page, and the extractor reads it from embedded JSON.
pub fn locale_picker_text(text: &str) -> bool {
    let body = fold_quotes(&text.to_lowercase());
    let prose = body.matches(". ").count() + usize::from(body.trim_end().ends_with('.'));
    // A picker may end with a footer sentence or two; its country list still
    // carries many "and"s (Trinidad and Tobago, Saint Kitts and Nevis...).
    if text.chars().count() > 6_000 || prose > 3 || body.matches(" and ").count() < 6 {
        return false;
    }
    let words: Vec<&str> = body.split(|c: char| !c.is_alphanumeric()).collect();
    CURRENCY_NAMES
        .iter()
        .filter(|name| words.iter().any(|word| word == *name))
        .count()
        >= 3
}

/// The gate a short page is, read from its title and text. A locale picker has
/// no sentence punctuation, joins country names with "and", and prints at
/// least three currencies: a page with a period is prose, a picker is names.
fn gate_page(title: &str, text: &str) -> Option<&'static str> {
    let title = fold_quotes(&title.to_lowercase());
    if let Some(phrase) = GATE_TITLES.iter().find(|phrase| title.contains(**phrase)) {
        return Some(*phrase);
    }
    let body = fold_quotes(&text.to_lowercase());
    // A gate sentence is a short-page fact; a long article may quote it.
    if text.chars().count() <= HUMAN_ASK_TEXT_MAX {
        if let Some(phrase) = GATE_TEXT.iter().find(|phrase| body.contains(**phrase)) {
            return Some(*phrase);
        }
    }
    // A locale picker lists every country, so it can run past the interstitial
    // length; it is still names, not prose: no period, "and" between countries,
    // and currencies beside them.
    if locale_picker_text(text) {
        return Some("locale/currency picker");
    }
    None
}

/// True when an HTML fragment (from wire transcript fusion or `HtmlFragment`
/// replay) is actually a login form, refusal/interstitial, human-verification
/// check, gate page, or short outage notice rather than real page content.
pub(crate) fn is_wall_or_error_fragment(html: &str, heading: &str, plain_text: &str) -> bool {
    let low_html = html.to_ascii_lowercase();
    if low_html.contains("type=\"password\"")
        || low_html.contains("type='password'")
        || low_html.contains("type=password")
    {
        return true;
    }
    if gate_page(heading, plain_text).is_some() {
        return true;
    }
    if plain_text.chars().count() <= HUMAN_ASK_TEXT_MAX {
        if refusal_title(heading, heading).is_some() || refusal_page(html).is_some() {
            return true;
        }
        let folded = fold_quotes(&format!("{heading} {plain_text}").to_lowercase());
        if crate::classify::ASKS_HUMAN
            .iter()
            .any(|phrase| folded.contains(*phrase))
            || OUTAGE_PHRASES.iter().any(|phrase| folded.contains(*phrase))
        {
            return true;
        }
    }
    false
}

/// Typographic quotes as their ASCII forms, so `you’re` matches `you're`.
pub(crate) fn fold_quotes(text: &str) -> String {
    text.replace(['\u{2019}', '\u{2018}', '\u{02bc}'], "'")
}

#[derive(Clone, Debug, Serialize)]
pub struct Content {
    pub title: String,
    pub text_chars: usize,
    pub passed: bool,
    pub failures: Vec<String>,
}

impl Contract {
    /// Used when no manifest contract is supplied: enough text to be a real
    /// document, and no wall markers (the classifier handles those).
    pub fn generic() -> Self {
        Self {
            title_contains: None,
            text_contains: None,
            min_text_chars: Some(200),
            // The total-text floor is not enough: Instagram's profile page and
            // Target's search page carry a thousand characters of navigation and
            // legal lines around an empty content area, and pass any floor that
            // counts them. The content floor is what makes the page honest.
            min_content_chars: Some(200),
            selectors: None,
            allowed_origins: None,
            refuse_human_asks: true,
        }
    }
}

/// Is this response a document a contract can read (HTML or XHTML)? A
/// declared media type decides; with none declared, a body that opens like
/// markup is one.
pub fn is_document(headers: &[(String, String)], body: &str) -> bool {
    match headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map(|(_, value)| value.to_ascii_lowercase())
    {
        Some(media) => media.contains("html"),
        None => {
            let trimmed = body.trim_start();
            let end = trimmed.floor_char_boundary(trimmed.len().min(256));
            let head = trimmed[..end].to_ascii_lowercase();
            head.starts_with('<') && !head.starts_with("<?xml") || head.contains("<html")
        }
    }
}

/// A response's verdict under `contract`. A contract describes a document; a
/// resource that is not one (JSON, a feed, plain text, a PDF, an image) answers
/// with its own bytes, so when the caller named no contract (`generic`) it
/// verifies when it is not empty. The classifier still reads its status and
/// headers for walls.
pub fn verify_response(
    status: u16,
    headers: &[(String, String)],
    body: &str,
    final_url: &str,
    contract: &Contract,
    generic: bool,
) -> Content {
    if !(200..400).contains(&status) {
        return Content {
            title: String::new(),
            text_chars: 0,
            passed: false,
            failures: vec![format!("status {status}")],
        };
    }
    if generic && !is_document(headers, body) {
        let empty = body.trim().is_empty();
        return Content {
            title: String::new(),
            text_chars: body.chars().count(),
            passed: !empty,
            failures: if empty {
                vec!["empty body".to_string()]
            } else {
                Vec::new()
            },
        };
    }
    let mut content = verify(body, final_url, contract);
    if generic && !headers.is_empty() {
        let shell = crate::hydrate::assess_html_shell(body, final_url);
        if content.passed {
            if shell.is_unhydrated_shell {
                content.passed = false;
                content.failures.push(format!(
                    "unhydrated app shell ({})",
                    shell.reason.unwrap_or("hydration deficit")
                ));
            }
        } else if is_complete_small_static_page(body, &content, &shell) {
            // A small, self-contained static page (e.g. a minimal homepage,
            // short status notice, or concise documentation stub with real
            // prose and zero app scripts) is complete content, not a shell or
            // an incomplete read. Accepting it here avoids a second identity
            // hop and V8 startup on legitimate short pages.
            content.passed = true;
            content.failures.clear();
        }
    }
    content
}

/// True when a generic-contract failure was *only* the 200-character length
/// floor on a legitimate small static document (real non-chrome prose, zero
/// JS app bundles, no empty mount point, no password form, no refusal/gate).
fn is_complete_small_static_page(
    body: &str,
    content: &Content,
    shell: &crate::hydrate::ShellAssessment,
) -> bool {
    if content.failures.is_empty()
        || !content
            .failures
            .iter()
            .all(|f| f.starts_with("text ") || f.starts_with("content text "))
    {
        return false;
    }
    if shell.is_unhydrated_shell || shell.app_scripts > 0 || shell.empty_mount_root {
        return false;
    }
    if shell.main_text_chars < 50 {
        return false;
    }
    let lower = body.to_ascii_lowercase();
    if lower.contains("type=\"password\"")
        || lower.contains("type='password'")
        || lower.contains("type=password")
    {
        return false;
    }
    if crate::classify::REFUSALS
        .iter()
        .any(|phrase| lower.contains(*phrase))
    {
        return false;
    }
    if lower.matches("<script").count() > 2 {
        return false;
    }
    // Require a titled or headed document with genuine multi-word prose rather
    // than a bare echo or tiny stub (`Brief.`, `Thin.`, `Loading...`).
    let cleaned = strip_noise(body);
    let doc = Html::parse_document(&cleaned);
    let has_title_or_heading =
        !content.title.trim().is_empty() || doc.select(&SEL_H1).next().is_some();
    if !has_title_or_heading {
        return false;
    }
    let visible = normalize(&doc.root_element().text().collect::<Vec<_>>().join(" "));
    let words = visible
        .split_whitespace()
        .filter(|w| w.chars().any(|c| c.is_alphanumeric()))
        .count();
    words >= 10
}

static SEL_TITLE: std::sync::LazyLock<Selector> =
    std::sync::LazyLock::new(|| Selector::parse("title").expect("title selector"));
static SEL_H1: std::sync::LazyLock<Selector> =
    std::sync::LazyLock::new(|| Selector::parse("h1").expect("h1 selector"));

/// Verify a document against a contract.
pub fn verify(body: &str, final_url: &str, contract: &Contract) -> Content {
    // Script and style bodies are not text a reader sees; leaving them in both
    // inflates the text volume and poisons phrase checks with JS source.
    let cleaned = strip_noise(body);
    let document = Html::parse_document(&cleaned);
    let title = document
        .select(&SEL_TITLE)
        .next()
        .map(|node| node.text().collect::<String>())
        .unwrap_or_default()
        .trim()
        .to_string();
    let text = normalize_iter(document.root_element().text());
    let text_chars = text.chars().count();
    let mut failures = Vec::new();

    if let Some(expected) = &contract.title_contains {
        if !title.to_lowercase().contains(&expected.to_lowercase()) {
            failures.push(format!("title missing {expected:?} (title={title:?})"));
        }
    }
    if let Some(phrases) = &contract.text_contains {
        let lower = text.to_lowercase();
        for phrase in phrases {
            if !lower.contains(&phrase.to_lowercase()) {
                failures.push(format!("text missing {phrase:?}"));
            }
        }
    }
    if let Some(minimum) = contract.min_text_chars {
        if text_chars < minimum {
            failures.push(format!("text {text_chars} < {minimum}"));
        }
    }
    if let Some(minimum) = contract.min_content_chars {
        // The content measure walks the parsed tree once, counting only text a
        // reader came for. It is asked for by contracts that need it (the
        // generic one), never computed for every verification.
        let content = crate::hydrate::content_text_chars(&document);
        if content < minimum {
            failures.push(format!("content text {content} < {minimum}"));
        }
    }
    if contract.refuse_human_asks && text_chars <= HUMAN_ASK_TEXT_MAX {
        let seen = fold_quotes(&format!("{title} {text}").to_lowercase());
        if let Some(phrase) = crate::classify::ASKS_HUMAN
            .iter()
            .find(|phrase| seen.contains(*phrase))
        {
            failures.push(format!("asks for a human: {phrase:?}"));
        } else {
            // A site's refusal or interstitial is often served with a 200 and a
            // few hundred characters of text (Akamai's "Access Denied" with its
            // reference number): long enough for the minimum, and not the page.
            let heading = document
                .select(&SEL_H1)
                .next()
                .map(|node| node.text().collect::<String>())
                .unwrap_or_default();
            if let Some(refusal) = refusal_title(&title, &heading) {
                failures.push(format!("refusal page: {refusal:?}"));
            }
        }
    }
    // A gate the origin serves instead of the document. The generic contract's
    // 200-character floor accepted Google's notice, Instagram's locale picker,
    // and Best Buy's country chooser as content; the page is not content under
    // any contract, so the gate check is unconditional.
    if let Some(gate) = gate_page(&title, &text) {
        failures.push(format!("gate page: {gate}"));
    }
    // The site's own outage apology standing where the document should be
    // (Target's search grid answering "We're sorry! This page is currently
    // unavailable"): an outage served as a 200 is not the content the caller
    // asked for, and a scripted application that renders it has not succeeded.
    // Short pages only: an article may quote the sentence.
    if text_chars <= HUMAN_ASK_TEXT_MAX {
        let folded = fold_quotes(&text.to_lowercase());
        if let Some(phrase) = OUTAGE_PHRASES
            .iter()
            .find(|phrase| folded.contains(**phrase))
        {
            failures.push(format!("outage notice: {phrase:?}"));
        }
    }
    if let Some(rules) = &contract.selectors {
        for rule in rules {
            let Ok(selector) = Selector::parse(&rule.selector) else {
                failures.push(format!("bad selector {:?}", rule.selector));
                continue;
            };
            let matches: Vec<_> = document.select(&selector).collect();
            if let Some(minimum) = rule.min_count {
                if matches.len() < minimum {
                    failures.push(format!(
                        "selector {:?} matched {} < {minimum}",
                        rule.selector,
                        matches.len()
                    ));
                }
            }
            if let Some(minimum) = rule.min_text_chars {
                let chars: usize = matches
                    .iter()
                    .map(|node| node.text().collect::<String>().chars().count())
                    .sum();
                if chars < minimum {
                    failures.push(format!(
                        "selector {:?} text {chars} < {minimum}",
                        rule.selector
                    ));
                }
            }
        }
    }
    if let Some(origins) = &contract.allowed_origins {
        let origin = url::Url::parse(final_url)
            .ok()
            .map(|url| url.origin().ascii_serialization())
            .unwrap_or_default();
        if !origins.iter().any(|allowed| allowed == &origin) {
            failures.push(format!("final origin {origin} not allowed: {origins:?}"));
        }
    }

    Content {
        passed: failures.is_empty() && !text.is_empty(),
        title,
        text_chars,
        failures,
    }
}

fn find_ascii_ci(hay: &[u8], needle_lower: &[u8]) -> Option<usize> {
    let first = needle_lower[0];
    let first_upper = first.to_ascii_uppercase();
    let mut pos = 0;
    while pos + needle_lower.len() <= hay.len() {
        let rel = hay[pos..]
            .iter()
            .position(|&b| b == first || b == first_upper)?;
        let at = pos + rel;
        if at + needle_lower.len() > hay.len() {
            return None;
        }
        if hay[at..at + needle_lower.len()].eq_ignore_ascii_case(needle_lower) {
            return Some(at);
        }
        pos = at + 1;
    }
    None
}

/// Remove subtrees whose text is not content, and comments.
/// Scans directly for ASCII `<` boundaries in slices instead of lowercasing the
/// entire HTML body and stepping character-by-character.
pub(crate) fn strip_noise(body: &str) -> String {
    const TAGS: [(&[u8], &[u8]); 5] = [
        (b"<script", b"</script>"),
        (b"<style", b"</style>"),
        (b"<noscript", b"</noscript>"),
        (b"<template", b"</template>"),
        (b"<!--", b"-->"),
    ];
    let bytes = body.as_bytes();
    let mut out = String::with_capacity(body.len());
    let mut index = 0;
    while index < bytes.len() {
        let Some(rel) = bytes[index..].iter().position(|&b| b == b'<') else {
            out.push_str(&body[index..]);
            break;
        };
        let lt = index + rel;
        if lt > index {
            out.push_str(&body[index..lt]);
        }
        let rest = &bytes[lt..];
        let matched = TAGS.iter().find(|(open, _)| {
            rest.len() >= open.len() && rest[..open.len()].eq_ignore_ascii_case(open)
        });
        match matched {
            Some(&(open, close)) => {
                out.push(' ');
                if let Some(end_rel) = find_ascii_ci(&rest[open.len()..], close) {
                    index = lt + open.len() + end_rel + close.len();
                } else {
                    // An unterminated block (a streamed script, a malformed comment) must
                    // not swallow the rest of the document: skip the opener and go on.
                    index = lt + open.len();
                }
            }
            None => {
                out.push('<');
                index = lt + 1;
            }
        }
    }
    out
}

fn normalize_iter<'a>(chunks: impl Iterator<Item = &'a str>) -> String {
    let mut out = String::new();
    let mut space = false;
    for chunk in chunks {
        for character in chunk.chars() {
            let mapped = match character {
                '\u{a0}' | '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}' => ' ',
                other if other.is_whitespace() => ' ',
                other => other,
            };
            if mapped == ' ' {
                space = true;
                continue;
            }
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(mapped);
        }
        space = true;
    }
    out
}

pub(crate) fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for character in text.chars() {
        let mapped = match character {
            '\u{a0}' | '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}' => ' ',
            other if other.is_whitespace() => ' ',
            other => other,
        };
        if mapped == ' ' {
            space = true;
            continue;
        }
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        out.push(mapped);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_passing_contract_requires_every_check() {
        let body = "<html><head><title>Example Domain</title></head><body><p>documentation examples and more text here</p></body></html>";
        let contract: Contract = serde_json::from_str(
            r#"{"title_contains":"Example Domain","text_contains":["documentation examples"],
                "min_text_chars":20,"allowed_origins":["https://example.com"]}"#,
        )
        .unwrap();
        assert!(verify(body, "https://example.com/", &contract).passed);
        // One predicate failing fails the whole contract.
        assert!(!verify(body, "https://other.test/", &contract).passed);
    }

    #[test]
    fn a_short_page_asking_for_a_human_is_not_generic_content() {
        // Reddit's interstitial, as served to a client it doubts (2026-11-06).
        let interstitial = "<html><head><title>Reddit - Prove your humanity</title></head><body>\
            <h1>Prove your humanity</h1><p>We\u{2019}re committed to safety and security. But not \
            for bots. Complete the challenge below and let us know you\u{2019}re a real person.</p>\
            <footer>Reddit, Inc. \u{a9} 2026. All rights reserved. User Agreement Privacy Policy \
            Content Policy Help</footer></body></html>";
        let verdict = verify(
            interstitial,
            "https://www.reddit.com/",
            &Contract::generic(),
        );
        assert!(!verdict.passed, "{verdict:?}");
        assert!(verdict
            .failures
            .iter()
            .any(|failure| failure.starts_with("asks for a human")));
        // An article that quotes the phrase is long; it stays content.
        let article = format!(
            "<html><head><title>How sites prove your humanity</title></head><body><article>{}</article></body></html>",
            "Sites ask visitors to prove your humanity with puzzles, and this essay explains why. ".repeat(25)
        );
        assert!(verify(&article, "https://a.test/", &Contract::generic()).passed);
        // A caller's own contract decides for itself.
        let named = Contract {
            min_text_chars: Some(50),
            ..Contract::default()
        };
        assert!(verify(interstitial, "https://www.reddit.com/", &named).passed);
    }

    /// Teams, to every client it does not serve (2026-11-08): a 200 titled
    /// "Unsupported Browser | Microsoft Teams" with 388 characters of text. It
    /// passed the generic length floor and was reported as content. A page that
    /// merely has "browser" in its title is not a refusal.
    #[test]
    fn a_page_titled_unsupported_browser_is_a_refusal_not_content() {
        let teams = "<html><head><title>Unsupported Browser | Microsoft Teams</title></head><body>\
            <h1>Hmm. Your browser version isn't supported.</h1><p>Quickest solution? Download the desktop app, \
            or open Teams in a supported browser. Teams works best in the latest Chrome, Edge, Safari and Firefox, \
            and in the desktop and mobile apps. Pick whichever suits you and sign in with your work or school account \
            to join meetings, chat and collaborate with your colleagues wherever you are, on any device you like.</p></body></html>";
        assert_eq!(refusal_page(teams), Some("unsupported browser"));
        assert!(!verify(teams, "https://teams.microsoft.com/", &Contract::generic()).passed);
        let review =
            "<html><head><title>Best browser for privacy, reviewed</title></head><body><p>";
        let review = format!(
            "{review}{}</p></body></html>",
            "Browsers differ in privacy. ".repeat(20)
        );
        assert_eq!(refusal_page(&review), None);
    }

    #[test]
    fn a_refusal_served_as_200_is_not_generic_content() {
        // Lowe's, to the transparent client (2026-11-07): Akamai's refusal with
        // a 200 and 207 characters of text, past the minimum.
        let akamai = "<HTML><HEAD>\n<TITLE>Access Denied</TITLE>\n</HEAD><BODY>\n<H1>Access Denied</H1>\n\
            You don't have permission to access \"http&#58;&#47;&#47;www&#46;lowes&#46;com&#47;\" on this server.<P>\n\
            Reference&#32;&#35;18&#46;a5f43717&#46;1794020675&#46;1e1ea2d1\n<P>https&#58;&#47;&#47;errors&#46;edgesuite&#46;net&#47;18&#46;a5f43717&#46;1794020675&#46;1e1ea2d1</P>\n</BODY>\n</HTML>";
        let verdict = verify(akamai, "https://www.lowes.com/", &Contract::generic());
        assert!(!verdict.passed, "{verdict:?}");
        assert_eq!(refusal_page(akamai), Some("access denied"));
        // Walmart's press-and-hold, typographic apostrophe and all.
        let hold = "<html><head><title>Robot or human?</title></head><body><h1>Robot or human?</h1>\
            <p>Activate and hold the button to confirm that you\u{2019}re human. Thank You!</p>\
            <div id=\"px-captcha\"></div><footer>Terms of Use Privacy Policy Do Not Sell My Personal \
            Information Request My Personal Information \u{a9} Walmart Stores, Inc.</footer></body></html>";
        assert!(
            !verify(
                hold,
                "https://www.walmart.com/blocked",
                &Contract::generic()
            )
            .passed
        );
    }

    #[test]
    fn a_title_only_resembling_a_refusal_stays_content() {
        // Whole words only, and only on a page as short as an interstitial.
        for title in [
            "Security Checklist for small teams",
            "Forbidden Planet (1956)",
            "Access Denied: a novel",
        ] {
            let body = format!(
                "<html><head><title>{title}</title></head><body><article>{}</article></body></html>",
                "A paragraph a reader came for, with several sentences of its own. ".repeat(4)
            );
            let verdict = verify(&body, "https://a.test/", &Contract::generic());
            if title.starts_with("Access Denied") {
                // Short and titled as a refusal: not content.
                assert!(!verdict.passed, "{title}");
            } else {
                assert!(verdict.passed, "{title}: {verdict:?}");
            }
            let long = format!(
                "<html><head><title>{title}</title></head><body><article>{}</article></body></html>",
                "A paragraph a reader came for, with several sentences of its own. ".repeat(30)
            );
            assert!(
                verify(&long, "https://a.test/", &Contract::generic()).passed,
                "{title}"
            );
        }
        // A caller's own contract decides for itself.
        let named = Contract {
            min_text_chars: Some(20),
            ..Contract::default()
        };
        assert!(
            verify(
                "<title>Access Denied</title><p>The film's plot, in brief.</p>",
                "https://a.test/",
                &named
            )
            .passed
        );
    }

    #[test]
    fn a_gate_page_is_not_content_whatever_its_length() {
        let generic = Contract::generic();
        // Best Buy's country chooser: 760 characters, so it passed the floor.
        let bestbuy = "<html><head><title>Best Buy International: Select your Country - Best Buy</title></head>\
            <body><p>Hello! Choose a country. Canada United States Shopping in the U.S.?</p></body></html>";
        let content = verify(bestbuy, "https://www.bestbuy.com/", &generic);
        assert!(!content.passed);
        assert!(
            content
                .failures
                .iter()
                .any(|failure| failure.contains("gate page")),
            "{:?}",
            content.failures
        );
        // Instagram's locale/currency picker after scripts run: no sentences,
        // countries joined by "and", and currencies beside them.
        let instagram = format!(
            "<html><body><p>{}</p></body></html>",
            "Bonaire, Sint Eustatius and Saba Trinidad and Tobago Saint Kitts and Nevis \
             Antigua and Barbuda Sao Tome and Principe Bosnia and Herzegovina Turks and Caicos \
             Wallis and Futuna Saint Vincent and the Grenadines Netherlands Antillean Guilder \
             Trinidad and Tobago Dollar Venezuelan Sovereign Bolivar"
        );
        let content = verify(&instagram, "https://www.instagram.com/", &generic);
        assert!(!content.passed, "{:?}", content.failures);
        // A JS-required notice.
        let google = "<html><head><title>Google Search</title></head>\
            <body><p>Please enable JavaScript to continue.</p></body></html>";
        assert!(!verify(google, "https://www.google.com/", &generic).passed);
        // The same words inside a real article are content.
        let article = format!(
            "<html><body><p>{}</p></body></html>",
            "A short guide explains that you should enable JavaScript to use some sites. "
                .repeat(30)
        );
        assert!(verify(&article, "https://example.test/", &generic).passed);
    }

    #[test]
    fn selector_counts_are_enforced() {
        let body = "<html><body><a href='/1'>one</a></body></html>";
        let contract: Contract =
            serde_json::from_str(r#"{"selectors":[{"selector":"a[href]","min_count":2}]}"#)
                .unwrap();
        let verified = verify(body, "https://example.com/", &contract);
        assert!(!verified.passed);
        assert!(verified.failures[0].contains("matched 1 < 2"));
    }

    #[test]
    fn self_hosted_pow_bot_checks_fail_generic_content_contract() {
        let go_away = "<html><head><title>Checking you are not a bot</title></head>\
            <body><h1 id=\"title\">Checking you are not a bot</h1>\
            <p>Preparing verification. This is taking longer than expected. Your browser is still working.</p>\
            <p>I'm sorry, JavaScript is required to complete this browser check.</p></body></html>";
        assert_eq!(refusal_page(go_away), Some("checking you are not a bot"));
        assert!(
            !verify(
                go_away,
                "https://redlib.r4fo.com/r/nyc/new",
                &Contract::generic()
            )
            .passed
        );

        let anubis = "<html><head><title>Making sure you\u{2019}re not a bot!</title></head>\
            <body><h1>Making sure you\u{2019}re not a bot!</h1>\
            <p>Why am I seeing this? You are seeing this because the administrator of this website has set up Anubis.</p></body></html>";
        assert_eq!(refusal_page(anubis), Some("making sure you're not a bot"));
        assert!(!verify(anubis, "https://git.example.org/repo", &Contract::generic()).passed);

        // Substantive article with the same title passes.
        let article = format!(
            "<html><head><title>Checking you are not a bot</title></head>\
            <body><article><h1>Checking you are not a bot</h1><p>{}</p></article></body></html>",
            "An architectural analysis of proof-of-work gateways for open-source web services. "
                .repeat(30)
        );
        assert_eq!(refusal_page(&article), None);
        assert!(
            verify(
                &article,
                "https://blog.example.org/pow",
                &Contract::generic()
            )
            .passed
        );
    }

    #[test]
    fn small_complete_static_pages_pass_without_accepting_stubs_or_refusals() {
        let headers = vec![("content-type".to_string(), "text/html".to_string())];
        let generic = Contract::generic();

        // A small, self-contained static page (< 200 chars, zero app scripts): real content.
        let homepage = "<html><head><title>Jane Doe</title></head><body><h1>Jane Doe</h1>\
            <p>Systems engineer building Rust networking tools and storage engines in Zurich.</p></body></html>";
        let ok = verify_response(
            200,
            &headers,
            homepage,
            "https://janedoe.example/",
            &generic,
            true,
        );
        assert!(ok.passed, "{:?}", ok.failures);

        // Negative cases: tiny stub, bare echo without title/h1, refusal, and password wall must fail.
        for bad in [
            "<html><head><title>Short</title></head><body><p>Brief.</p></body></html>",
            "<html><body><p>Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/156.0.0.0 Safari/537.36</p></body></html>",
            "<html><head><title>Notice</title></head><body><h1>Blocked</h1><p>Your request has been refused: access denied by edge security policy.</p></body></html>",
            "<html><head><title>Sign in</title></head><body><h1>Sign in to continue</h1><p>Enter your account credentials below to view this private page.</p><input type=\"password\"></body></html>",
        ] {
            let res = verify_response(200, &headers, bad, "https://example.test/", &generic, true);
            assert!(!res.passed, "should not pass: {bad}");
        }
    }
}
