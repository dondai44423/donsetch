//! Prose a page carries as data and does not show.
//!
//! A server can send just enough visible text to read as content and leave the
//! article in the state its scripts render from (`__NEXT_DATA__`, `data-props`,
//! `var data = {…}`) or in the JSON-LD it gives to search engines. The read is
//! then partial, and its caller has to know.
//!
//! False positive: a short page whose state holds a longer text about the same
//! subject that the site never displays, or only to subscribers. False
//! negatives: a page that already shows more than [`MAX_SHOWN`] or about a third
//! of its text, state that is not plain JSON (React flight frames), prose under a
//! title of its own, such as an article's sections, and a page title that starts
//! with the site's name.

use std::collections::HashSet;

use donsetch_fetch::hydrate::{inline_states, strip_tags};
use scraper::Html;
use serde_json::Value;

use super::{PartialContent, jsdata, metadata::Meta};

/// Bytes of text. A page that shows this much is not half rendered, and its
/// state is not worth parsing.
const MAX_SHOWN: usize = 4_000;
/// Missing prose below this is a summary or a caption, not the article.
const MIN_MISSING: usize = 600;
/// Shorter sentences are labels, and match by accident.
const MIN_SENTENCE: usize = 40;
/// Bytes per word, on average. Prose stays near six, and a list of class names
/// runs far longer.
const MAX_WORD: usize = 12;

/// Keys of the text around an article. `banner` and `header` are not here:
/// sites keep the article itself under them.
const ASIDE_KEYS: &[&str] = &[
    "menu",
    "navigation",
    "footer",
    "cookie",
    "consent",
    "messages",
    "related",
    "recommended",
    "recommendations",
];

/// Whether the page's own state holds more of its article than `shown`, the
/// whole extracted text before any focus, offset or length limit.
pub(super) fn unread_prose(
    doc: &Html,
    meta: &Meta,
    url: &str,
    shown: &str,
) -> Option<PartialContent> {
    if shown.len() > MAX_SHOWN {
        return None;
    }
    let shown = squash(shown);
    let subject = Subject::new(meta.title.as_deref()?, url)?;
    let mut prose = HashSet::new();
    for (_, state) in inline_states(doc, true) {
        collect(&state, None, &subject, &mut prose);
    }
    let total = prose.len();
    prose.retain(|sentence| !shown.contains(sentence.as_str()));
    let missing: usize = prose.iter().map(String::len).sum();
    (missing >= MIN_MISSING && missing > 2 * shown.len()).then(|| PartialContent {
        reason: "page text left in its embedded data".into(),
        items_found: total - prose.len(),
        items_total: Some(total),
    })
}

/// What the page is about, by its title.
struct Subject {
    title: String,
    /// The title without the site's name: `Name | Site` → `Name`.
    name: String,
}

impl Subject {
    /// `None` for a name too general to tell, and for a home page: all the text
    /// of the site is about that.
    fn new(title: &str, url: &str) -> Option<Self> {
        let name = [" | ", " - ", " – ", " — ", " · "]
            .iter()
            .filter_map(|separator| title.split(separator).next())
            .min_by_key(|part| part.len())?;
        let name = squash(name);
        let home = url::Url::parse(url).ok()?.path() == "/";
        (name.len() >= 8 && !home).then(|| Self {
            title: squash(title),
            name,
        })
    }
}

/// Collect the sentences that belong to the page. Text under a titled object
/// belongs to that title, so a recommendation does not count. A menu, a footer
/// or a list of related pages only counts below the page's own title. Text
/// under no title has to name the subject.
fn collect(value: &Value, titled: Option<bool>, subject: &Subject, out: &mut HashSet<String>) {
    match value {
        Value::Object(map) => {
            let titled = ["title", "name", "headline", "heading"]
                .iter()
                .filter_map(|key| {
                    let title = map.get(*key)?;
                    // WordPress: `{"title": {"rendered": "…"}}`.
                    title.get("rendered").unwrap_or(title).as_str().map(squash)
                })
                .find(|title| !title.is_empty())
                .map(|title| title == subject.name || title == subject.title)
                .or(titled);
            for (key, child) in map {
                let lower = key.to_ascii_lowercase();
                let aside =
                    jsdata::config_key(key) || ASIDE_KEYS.iter().any(|word| lower.contains(word));
                collect(
                    child,
                    if aside { Some(false) } else { titled },
                    subject,
                    out,
                );
            }
        }
        Value::Array(items) => {
            for item in items {
                collect(item, titled, subject, out);
            }
        }
        // JSON kept in a string is data for the scripts, with labels inside.
        Value::String(text)
            if text.len() >= MIN_SENTENCE
                && titled != Some(false)
                && !text.trim_start().starts_with(['{', '[']) =>
        {
            let text = plain_text(text);
            if titled.is_none() && !squash(&text).contains(&subject.name) {
                return;
            }
            out.extend(
                text.split(['.', '!', '?', '\n', '。', '！', '？'])
                    .filter(|s| is_prose(s))
                    .map(squash)
                    .filter(|s| s.len() >= MIN_SENTENCE),
            );
        }
        _ => {}
    }
}

/// The text of an HTML string. Its tags go before it is parsed for entities,
/// because the parser's time grows with the square of their depth.
fn plain_text(html: &str) -> String {
    let text = strip_tags(html);
    if !text.contains('&') {
        return text;
    }
    Html::parse_fragment(&text).root_element().text().collect()
}

/// Whether it reads as words. Only ASCII is counted, because other scripts may
/// not separate theirs.
fn is_prose(sentence: &str) -> bool {
    let ascii = sentence.bytes().filter(u8::is_ascii).count();
    ascii <= MAX_WORD * sentence.split_whitespace().count()
}

/// Letters and digits only, so formatting never makes two texts differ.
fn squash(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::{ExtractOptions, Extracted, extract};

    /// What each page shows of itself: above the 600 characters under which
    /// the reader mines the state on its own.
    const INTRO: &str = "<p>Last updated 20 hours ago, from 84 sources. Many commenters agree with the article, and a few say that it works well for them and that they see no reason to change. A large side thread drifts into spelling and never comes back. The rest of the discussion is about price, about how long the offer will last, and about whether the older version stays available for the people who already pay for it. Several readers ask for a comparison with last year, and one of them links to a table that no longer loads. The editors answered twice and closed the thread after a day, with a promise to come back to it once the numbers are public.</p>";

    fn prose() -> String {
        (1..=24)
            .map(|n| {
                format!(
                    "Reading {n} took the meter two minutes and stayed inside the expected range. "
                )
            })
            .collect()
    }

    fn read(url: &str, title: &str, body: &str, opts: &ExtractOptions) -> Extracted {
        let html = format!(
            "<html><head><title>{title}</title></head><body><main>{body}</main></body></html>"
        );
        extract(html.as_bytes(), "text/html; charset=utf-8", url, opts).unwrap()
    }

    fn partial(url: &str, title: &str, body: &str) -> bool {
        read(url, title, body, &ExtractOptions::default())
            .partial
            .is_some()
    }

    // The three pages of #553, reduced: what each one shows, and where the rest is.

    #[test]
    fn a_review_left_in_data_props_is_partial() {
        let props = json!({
            "title": "Dell S2725QS Review",
            "page_banner": {"page": {"product": {"review": {"ratings": [
                {"linked_description": prose()}
            ]}}}}
        })
        .to_string()
        .replace('"', "&quot;");
        let body = format!(
            r#"<div data-vue="ProductVuePage" data-props="{props}"></div>
            <p>426 Monitors bought and tested</p>
            <p>Supported by you via membership, and when you purchase through links on our site, we may earn an affiliate commission.</p>"#
        );
        let url = "https://www.rtings.com/monitor/reviews/dell/s2725qs";
        let title = "Dell S2725QS Review - RTINGS.com";
        assert!(partial(url, title, &body));

        // The verdict is about the page, whatever part of it was asked for.
        let ex = read(
            url,
            title,
            &body,
            &ExtractOptions {
                focus: Some("membership".into()),
                max_chars: Some(200),
                ..Default::default()
            },
        );
        assert!(ex.partial.is_some());
    }

    #[test]
    fn a_product_description_left_in_a_script_variable_is_partial() {
        let data = json!({
            "productFeatures": [{"contentList": [
                {"description": format!("<p>The ThinkStation P620 tower is built for long renders.</p><p>{}</p>", prose())}
            ]}]
        });
        let body = format!(
            "<h1>ThinkStation P620 Tower</h1><p>Groundbreaking power. Endless possibilities.</p>
            <script>var $pdpAllData = {data};</script>"
        );
        assert!(partial(
            "https://www.lenovo.com/es/es/p/thinkstation-p620/wmd00000429",
            "ThinkStation P620 | The first AMD Threadripper Pro workstation | Lenovo",
            &body
        ));
    }

    #[test]
    fn an_article_left_in_next_data_is_partial() {
        // Two of its sentences are on the page, with a link in them.
        let two = prose()[..155].replace("the meter", r#"<a href="/meter">the meter</a>"#);
        let ex = read(
            "https://daily.dev/posts/hype-abc",
            "The hype is already here | daily.dev",
            &post("The hype is already here", &format!("<p>{two}</p>")),
            &ExtractOptions::default(),
        );
        let missing = ex.partial.expect("the body is only in the state");
        assert_eq!((missing.items_found, missing.items_total), (2, Some(24)));
    }

    #[test]
    fn an_article_declared_to_search_engines_is_partial() {
        let article = |headline: &str| {
            let data =
                json!([{"@type": "NewsArticle", "headline": headline, "articleBody": prose()}]);
            let body = format!(
                r#"<h1>The court hears the appeal</h1>{INTRO}<script type="application/ld+json">{data}</script>"#
            );
            partial(
                "https://www.abc.es/espana/appeal-nt.html",
                "The court hears the appeal",
                &body,
            )
        };
        assert!(article("The court hears the appeal"));
        assert!(!article("Another story"));
    }

    #[test]
    fn an_article_the_rescue_left_behind_is_partial() {
        // The page is so short that its state is read in its place, but not the
        // strings with braces in them.
        let long = prose();
        let state = json!({"title": "The hype is already here", "summary": &long[..460],
            "contentHtml": format!("<p>{long}</p><pre>fn main() {{}}</pre>")});
        let body = format!(
            r#"<h1>The hype is already here</h1><p>11 comments and an award.</p>
            <script id="__NEXT_DATA__" type="application/json">{state}</script>"#
        );
        for focus in [None, Some("meter".to_string())] {
            let opts = ExtractOptions {
                focus,
                ..Default::default()
            };
            let ex = read(
                "https://daily.dev/posts/hype-abc",
                "The hype is already here | daily.dev",
                &body,
                &opts,
            );
            assert!(ex.partial.is_some(), "{}", ex.markdown);
        }
    }

    /// A post that shows a summary, with its body under `title` in the state.
    fn post(title: &str, visible: &str) -> String {
        let data = json!({"props": {"pageProps": {"post": {
            "title": title, "contentHtml": format!("<p>{}</p>", prose())
        }}}});
        format!(
            r#"<h1>The hype is already here</h1>{INTRO}{visible}
            <script id="__NEXT_DATA__" type="application/json">{data}</script>"#
        )
    }

    #[test]
    fn a_complete_page_is_not_partial() {
        let state = |title: &str, state: serde_json::Value| {
            let body = format!(
                r#"<h1>{title}</h1>{INTRO}<script id="__NEXT_DATA__" type="application/json">{state}</script>"#
            );
            partial(
                "https://daily.dev/posts/hype-abc",
                &format!("{title} | daily.dev"),
                &body,
            )
        };
        let title = "The hype is already here";
        let long = prose();
        // A short page, with a summary a little longer than itself.
        let note = json!({"title": "A short note", "summary": &long[..460]});
        let body = format!(
            "<h1>A short note</h1><p>We moved to a new office.</p><script>var page = {note};</script>"
        );
        assert!(!partial(
            "https://daily.dev/posts/note-abc",
            "A short note",
            &body
        ));
        // A page that shows most of its text.
        assert!(!state(
            title,
            json!({"title": title, "notes": &long[..900]})
        ));
        // The site's settings, its menu and the like, next to the page's title.
        for key in [
            "siteSettings",
            "menu",
            "footer",
            "cookieConsent",
            "messages",
            "relatedPosts",
        ] {
            let mut page = json!({"title": title});
            page[key] = json!([{"text": long}]);
            assert!(!state(title, page), "{key}");
        }
        // Text with no title that never names the subject.
        assert!(!state(title, json!({"blocks": [{"text": long}]})));
        // An unrelated recommendation, under a title of its own.
        for next in [
            json!({"title": "Another article", "body": long}),
            json!({"heading": "Another article", "body": long}),
            json!({"title": {"rendered": "Another article"}, "content": {"rendered": long}}),
        ] {
            assert!(!state(title, json!({"title": title, "next": next})));
        }
        // A title too general to be a subject, and a home page.
        assert!(!state("News", json!({"text": format!("News {long}")})));
        assert!(!partial("https://daily.dev/", title, &post(title, "")));
        // Machine text.
        assert!(!state(
            title,
            json!({"title": title, "token": "a1".repeat(800)})
        ));
        let class: String = (1..=30)
            .map(|n| {
                format!("aem-GridColumn aem-GridColumn--default--{n} aem-GridColumn--offset. ")
            })
            .collect();
        assert!(!state(title, json!({"title": title, "class": class})));
        let stored = json!({"alt": long}).to_string();
        assert!(!state(title, json!({"title": title, "data": stored})));
    }

    #[test]
    fn an_article_in_markup_nested_without_end_is_read_in_time() {
        let title = "The hype is already here";
        let data = json!({"title": title, "contentHtml": "<div></b>".repeat(200_000) + &prose()});
        let body = format!("<h1>{title}</h1>{INTRO}<script>var post = {data};</script>");
        assert!(partial("https://daily.dev/posts/hype-abc", title, &body));
    }

    #[test]
    fn text_the_fallback_recovered_is_not_missing() {
        // The blocks lose the text of a quote that opens with a heading.
        let (title, long) = ("Quarterly meter report", prose());
        let page = |text: &str| {
            let data = json!({"title": title, "body": long});
            format!(
                "<blockquote><h2>Results</h2>{text}</blockquote><script>var reportData = {data};</script>"
            )
        };
        let url = "https://example.com/report";
        for max_chars in [None, Some(200)] {
            let opts = ExtractOptions {
                max_chars,
                ..Default::default()
            };
            assert!(read(url, title, &page(&long), &opts).partial.is_none());
            // What the fallback leaves behind is still missing.
            assert!(
                read(url, title, &page(&long[..310]), &opts)
                    .partial
                    .is_some()
            );
        }
    }

    #[test]
    fn text_already_on_the_page_is_not_missing() {
        let (url, title) = (
            "https://daily.dev/posts/hype-abc",
            "The hype is already here",
        );
        let visible = prose()
            .replace("the meter", r#"<a href="/meter">the <b>meter</b></a>"#)
            .replace("Reading 9", "</p><p><em>Reading</em> 9");
        let same =
            post(title, &format!("<p>{visible}</p>")).replace("two minutes", "two&nbsp;minutes");
        assert!(!partial(url, title, &same));
        let linked = ExtractOptions {
            include_links: true,
            link_urls: true,
            ..Default::default()
        };
        assert!(read(url, title, &same, &linked).partial.is_none());
    }
}
