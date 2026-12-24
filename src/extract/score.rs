//! Main-content detection: bottom-up text-density scoring.
//!
//! One recursive pass: every element returns its subtree stats
//! plus the best candidate inside it. O(n), no maps, no mutation.

use donsetch_fetch::hydrate::{is_article_detail, is_content_landmark};
use scraper::{ElementRef, Html, Node};

const MAX_DEPTH: usize = 300;

#[derive(Default, Clone, Copy)]
struct Stats {
    text_len: usize,
    text_bytes: usize,
    landmark: bool,
    article_detail: bool,
    link_text_len: usize,
    punct: usize,
    paras: usize,
    heads: usize,
}

pub fn find_main<'a>(doc: &'a Html) -> Option<ElementRef<'a>> {
    static BODY_SEL: std::sync::LazyLock<scraper::Selector> =
        std::sync::LazyLock::new(|| scraper::Selector::parse("body").expect("static selector"));
    let body = doc.select(&BODY_SEL).next()?;
    let (body_stats, best) = walk(body, 0);
    if crate::config::cfg().debug.extract {
        crate::diag!(
            "[donsift] body stats: text={} link={} punct={} paras={}",
            body_stats.text_len,
            body_stats.link_text_len,
            body_stats.punct,
            body_stats.paras
        );
        if let Some((score, el)) = best {
            crate::diag!(
                "[donsift] main = <{}> id={:?} class={:?} score={score:.0}",
                el.value().name(),
                el.value().id(),
                el.value().attr("class"),
            );
        }
    }
    best.map(|(_, el)| el).or(Some(body))
}

fn tag_prior(name: &str) -> f64 {
    match name {
        "article" | "main" => 150.0,
        "section" => 40.0,
        "figure" => 10.0,
        "div" => 0.0,
        "p" => -40.0,
        "ul" | "ol" => -100.0,
        "td" => -80.0,
        "table" => -120.0,
        "body" => -200.0,
        _ => -10.0,
    }
}

/// Returns (subtree stats, best candidate (score, element)).
fn walk<'a>(el: ElementRef<'a>, depth: usize) -> (Stats, Option<(f64, ElementRef<'a>)>) {
    if depth > MAX_DEPTH {
        return (Stats::default(), None);
    }
    let mut stats = Stats::default();
    let mut best: Option<(f64, ElementRef<'a>)> = None;

    for child in el.children() {
        match child.value() {
            Node::Text(t) => {
                let text = t.text.trim();
                if !text.is_empty() {
                    stats.text_len += text.chars().count();
                    stats.text_bytes += text.len();
                    stats.punct += text
                        .chars()
                        .filter(|c| matches!(c, ',' | '.' | ';' | ':' | '!' | '?'))
                        .count();
                }
            }
            Node::Element(_) => {
                let Some(child_el) = ElementRef::wrap(child) else {
                    continue;
                };
                // Image alt text is content text: pages whose
                // meaning is carried by images (comics,
                // infographics) must still scope to the image
                // container, not lose it to a text-y sidebar.
                if child_el.value().name() == "img"
                    && let Some(alt) = child_el.value().attr("alt")
                {
                    stats.text_len += alt.chars().count().min(400);
                }
                if crate::extract::junk::skip(child_el) {
                    continue;
                }
                // Decide on the way back up. A layout name can wrap the
                // article itself (#535). Count bytes in this same pass.
                let (cs, cb) = walk(child_el, depth + 1);
                stats.text_bytes += cs.text_bytes;
                if !cs.landmark
                    && !cs.article_detail
                    && (crate::extract::junk::structural_negative(child_el.value())
                        || (cs.text_bytes < 400 && crate::extract::junk::negative(child_el)))
                {
                    continue;
                }
                stats.landmark |= cs.landmark;
                stats.article_detail |= cs.article_detail;
                stats.text_len += cs.text_len;
                stats.link_text_len += cs.link_text_len;
                stats.punct += cs.punct;
                stats.paras += cs.paras;
                stats.heads += cs.heads;
                if let Some((score, cand)) = cb
                    && best.is_none_or(|(b, _)| score > b)
                {
                    best = Some((score, cand));
                }
            }
            _ => {}
        }
    }

    let name = el.value().name();
    let landmark = is_content_landmark(el.value());
    if stats.text_len > 0 {
        stats.landmark |= landmark;
        stats.article_detail |=
            is_article_detail(el.value(), el.parent().and_then(|n| n.value().as_element()));
    }
    if name == "p" {
        stats.paras += 1;
    }
    if matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
        stats.heads += 1;
    }
    // A link around a headline or a paragraph is a card of a listing (a
    // news front page, a blog index): its words are the page's content.
    // Only a link around a label is navigation.
    if name == "a" && stats.paras == 0 && stats.heads == 0 {
        stats.link_text_len = stats.text_len;
    }
    if stats.link_text_len > 0 && super::blocks::is_listing_title(el.value()) {
        stats.link_text_len = 0;
        stats.heads += 1;
    }

    // Candidate scoring. A positive-marked node must beat
    // ancestor wrappers that merely contain it.
    if stats.text_len >= 140 {
        let link_density = stats.link_text_len as f64 / (stats.text_len.max(1) as f64);
        // Link density discounts EVERYTHING, not just raw text:
        // a sidebar of link lists used to win on punctuation and
        // paragraph counts inside the link labels themselves
        // (xkcd: #bottom "Comics I enjoy: ..." outranked the comic).
        // Content containers keep ~full weight; nav/sidebar
        // collapse to ~0.
        let content_factor = (1.0 - link_density).clamp(0.0, 1.0).powi(2);
        // When a note sits beside .content, the enclosing article needs
        // the same prior or the note disappears from every view (#534).
        let content_region =
            (landmark && stats.article_detail) || crate::extract::junk::is_positive(el.value());
        let score = (stats.text_len as f64 + stats.punct as f64 * 15.0 + stats.paras as f64 * 40.0)
            * content_factor
            + tag_prior(name)
            + if content_region { 400.0 } else { 0.0 };
        // Discount the whole page so boilerplate around an article
        // does not beat the article itself (old.reddit with comments).
        let score = if name == "body" { score * 0.5 } else { score };
        // With no article wrapper a single long paragraph can outrank
        // the whole body. Keep its title and notes alongside it.
        let bare_paragraph = name == "body"
            && (stats.heads > 0 || stats.article_detail)
            && best.is_some_and(|(_, child)| {
                child.value().name() == "p" && child.parent().is_some_and(|p| p.id() == el.id())
            });
        if bare_paragraph || best.is_none_or(|(b, _)| score > b) {
            best = Some((score, el));
        }
    }

    (stats, best)
}
