//! Hacker News dedicated extractor.
//!
//! HN's comment tree is a nested <table> layout : the generic
//! pipeline renders it as pipe-table rows (truncating every comment
//! to 120 chars) or loses it to main-content scoring. HN's markup
//! has been frozen for 15+ years, so a dedicated extractor is the
//! honest god-tier path: full comment text, authors, ages, and
//! reply depth, token-efficient.
//!
//! Returns None for non-HN pages or non-item pages (listings flow
//! through generic DonSift + prose-table walking).

use std::sync::LazyLock;

use scraper::{ElementRef, Html, Selector};

use super::{ContentKind, ExtractOptions, Extracted, inline};

static SEL_COMTR: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("tr.athing.comtr").expect("static selector"));
static SEL_FATITEM: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("table.fatitem").expect("static selector"));
static SEL_DIV_COMMTEXT: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("div.commtext").expect("static selector"));
static SEL_COMMTEXT: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse(".commtext").expect("static selector"));
static SEL_HNUSER: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("a.hnuser").expect("static selector"));
static SEL_AGE: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("span.age").expect("static selector"));
static SEL_ONSTORY_A: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("span.onstory a").expect("static selector"));
static SEL_TD_TITLE_A: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("td.title a").expect("static selector"));
static SEL_STORY_TITLE: LazyLock<Selector> = LazyLock::new(|| {
    Selector::parse("tr.athing.submission td.title a.title-link, tr.athing td.title:last-child a")
        .expect("static selector")
});
static SEL_TITLE: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("title").expect("static selector"));
static SEL_SUBMISSION_LINK: LazyLock<Selector> = LazyLock::new(|| {
    Selector::parse("tr.athing.submission a.title-link").expect("static selector")
});
static SEL_SUBTEXT: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("td.subtext").expect("static selector"));
static SEL_SCORE: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("span.score").expect("static selector"));
static SEL_A: LazyLock<Selector> = LazyLock::new(|| Selector::parse("a").expect("static selector"));
static SEL_TOPTEXT: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("div.toptext, td.toptext").expect("static selector"));
static SEL_IND_IMG: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("td.ind img").expect("static selector"));

/// Max comments rendered before truncating (threads can run deep).
const MAX_COMMENTS: usize = 150;

pub fn extract(html: &str, url: &str, opts: &ExtractOptions) -> Option<Extracted> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    if host != "news.ycombinator.com" {
        return None;
    }
    if !parsed.path().starts_with("/item") {
        return None;
    }

    let doc = Html::parse_document(html);
    let comments: Vec<ElementRef> = doc
        .select(&SEL_COMTR)
        .filter(|tr| {
            // "noshow" rows are collapsed/deleted branches; "coll"
            // are collapsed-but-present. Keep coll, drop noshow.
            !tr.value().classes().any(|c| c == "noshow")
        })
        .collect();
    if !comments.is_empty() {
        return extract_thread(&doc, url, &comments, opts);
    }
    // Comment-permalink shape (item?id=<comment-id>): a single
    // fatitem table holding the comment itself, no comtr rows.
    extract_permalink(&doc, url, opts)
}

/// Comment permalink: `table.fatitem` with one comment (comhead +
/// div.commtext), plus "on: <story>" context. 2026 HN shape.
fn extract_permalink(doc: &Html, url: &str, opts: &ExtractOptions) -> Option<Extracted> {
    let fat = doc.select(&SEL_FATITEM).next()?;
    let commtext = fat.select(&SEL_DIV_COMMTEXT).next()?;
    let text = inline::markdown(commtext, url, opts).0;
    if text.trim().is_empty() {
        return None;
    }
    let author = fat
        .select(&SEL_HNUSER)
        .next()
        .map(|a| inline::plain(a))
        .unwrap_or_default();
    let age = fat
        .select(&SEL_AGE)
        .next()
        .map(|a| inline::plain(a))
        .unwrap_or_default();
    // Story context: <span class="onstory">on: <a>Story Title</a>
    let story = fat
        .select(&SEL_ONSTORY_A)
        .next()
        .map(|a| (inline::plain(a), a.value().attr("href").map(String::from)))
        .or_else(|| {
            // The fatitem may be a story submission itself: its own
            // title link IS the story.
            fat.select(&SEL_TD_TITLE_A)
                .next()
                .map(|a| (inline::plain(a), a.value().attr("href").map(String::from)))
        });

    let mut md = String::new();
    let title = match &story {
        Some((t, _)) if !t.is_empty() => {
            md.push_str(&format!("# Comment on: {t}\n"));
            t.clone()
        }
        _ => {
            md.push_str("# HN comment\n");
            "HN comment".to_string()
        }
    };
    let mut byline = String::new();
    if !author.is_empty() {
        byline.push_str(&format!("**{author}**"));
    }
    if !age.is_empty() {
        if !byline.is_empty() {
            byline.push_str(" · ");
        }
        byline.push_str(&age);
    }
    if !byline.is_empty() {
        md.push_str(&format!("{byline}\n"));
    }
    if let Some((_, Some(href))) = &story
        && let Some(abs) = inline::absolutize(url, href)
    {
        md.push_str(&format!("thread: {abs}\n"));
    }
    md.push_str(&format!("{url}\n\n"));
    md.push_str(text.trim());
    md.push('\n');

    let total = md.len();
    let max_chars = opts.max_chars.unwrap_or(16_000).max(200);
    let (slice, next) = crate::extract::paginate_public(&md, opts.offset, max_chars);
    let tokens_est = slice.len() / 4;
    let lang_info = crate::extract::language::detect(doc);
    Some(Extracted {
        page: None,
        markdown: slice,
        title: Some(title),
        byline: (!author.is_empty()).then(|| author.clone()),
        published: None,
        site: Some("news.ycombinator.com".to_string()),
        total_chars: total,
        next_offset: next,
        blocks_total: 1,
        blocks_shown: 1,
        focus_omitted: false,
        tokens_est,
        thin: total < 800,
        content_kind: ContentKind::Forum,
        lang: lang_info.code.clone(),
        lang_source: lang_info.source,
        script: Some(lang_info.script),
        quality: 0.9,
        pdf_pages: None,
        images: Vec::new(),
        fingerprint: None,
        via: None,
        partial: None,
    })
}

#[derive(Clone)]
struct Comment {
    depth: usize,
    author: String,
    age: String,
    text: String,
}

fn extract_thread(
    doc: &Html,
    url: &str,
    comments: &[ElementRef<'_>],
    opts: &ExtractOptions,
) -> Option<Extracted> {
    // ── Story header ──
    let title = doc
        .select(&SEL_STORY_TITLE)
        .next()
        .map(|a| inline::plain(a))
        .filter(|t| !t.is_empty())
        .or_else(|| {
            doc.select(&SEL_TITLE).next().map(|t| {
                t.text()
                    .collect::<String>()
                    .trim_end_matches("| Hacker News")
                    .trim()
                    .to_string()
            })
        })?;

    let link = doc
        .select(&SEL_SUBMISSION_LINK)
        .next()
        .and_then(|a| a.value().attr("href"))
        .and_then(|h| inline::absolutize(url, h))
        .unwrap_or_else(|| url.to_string());

    // Subtext: points · author · age · comment count.
    let subtext = doc.select(&SEL_SUBTEXT).next();
    let points = subtext
        .and_then(|s| s.select(&SEL_SCORE).next())
        .map(|p| inline::plain(p))
        .unwrap_or_default();
    let author = subtext
        .and_then(|s| s.select(&SEL_HNUSER).next())
        .map(|a| inline::plain(a))
        .unwrap_or_default();
    let age = subtext
        .and_then(|s| s.select(&SEL_AGE).next())
        .map(|a| inline::plain(a))
        .unwrap_or_default();
    let comment_count = subtext
        .map(|s| {
            s.select(&SEL_A)
                .map(|a| inline::plain(a))
                .find(|t| t.ends_with("comments") || t.ends_with("comment"))
                .unwrap_or_default()
        })
        .unwrap_or_default();

    let mut md = format!("# {title}\n");
    let mut byline = String::new();
    if !points.is_empty() {
        byline.push_str(&points);
    }
    if !author.is_empty() {
        if !byline.is_empty() {
            byline.push_str(" · ");
        }
        byline.push_str(&format!("by {author}"));
    }
    if !age.is_empty() {
        if !byline.is_empty() {
            byline.push_str(" · ");
        }
        byline.push_str(&age);
    }
    if !comment_count.is_empty() {
        byline.push_str(&format!(" · {comment_count}"));
    }
    if !byline.is_empty() {
        md.push_str(&format!("{byline}\n"));
    }
    md.push_str(&format!("{link}\n\n"));

    // Self-post text (Ask HN etc.): .toptext.
    if let Some(op) = doc.select(&SEL_TOPTEXT).next() {
        let t = inline::markdown(op, url, opts).0;
        if !t.is_empty() {
            md.push_str(&t);
            md.push_str("\n\n");
        }
    }

    // ── Comments ──
    let ind_sel = &*SEL_IND_IMG;
    let head_user = &*SEL_HNUSER;
    let head_age = &*SEL_AGE;
    let commtext = &*SEL_COMMTEXT;

    let has_focus = opts.focus.as_ref().is_some_and(|q| !q.trim().is_empty());
    let parse_limit = if has_focus {
        comments.len()
    } else {
        MAX_COMMENTS
    };
    let mut parsed_comments: Vec<Comment> = Vec::with_capacity(comments.len().min(parse_limit));
    for tr in comments.iter().take(parse_limit) {
        let depth = tr
            .select(ind_sel)
            .next()
            .and_then(|img| img.value().attr("width"))
            .and_then(|w| w.parse::<usize>().ok())
            .map(|w| w / 40)
            .unwrap_or(0);
        // The comhead (author/age) and commtext live in the row's
        // default td; selecting within the tr is enough.
        let author = tr
            .select(head_user)
            .next()
            .map(|a| inline::plain(a))
            .unwrap_or_else(|| "[deleted]".into());
        let age = tr
            .select(head_age)
            .next()
            .map(|a| inline::plain(a))
            .unwrap_or_default();
        let text = tr
            .select(commtext)
            .next()
            .map(|c| inline::markdown(c, url, opts).0)
            .unwrap_or_default();
        let text = text.trim().to_string();
        if text.is_empty() {
            continue; // collapsed / deleted
        }
        parsed_comments.push(Comment {
            depth,
            author,
            age,
            text,
        });
    }

    // Focus filter: a 700-comment thread with a focus query must
    // surface the RELEVANT comments, not the first N. Keep comments
    // matching any query term; no matches → full thread + notice
    // (same contract as the generic pipeline).
    let mut focus_missed = false;
    let mut focus_omitted = false;
    let total_parsed = parsed_comments.len();
    let mut partial: Option<super::PartialContent> = None;
    if let Some(q) = opts.focus.as_ref().filter(|q| !q.trim().is_empty()) {
        let terms: Vec<String> = q
            .to_lowercase()
            .split_whitespace()
            .map(String::from)
            .collect();
        let matched: Vec<Comment> = parsed_comments
            .iter()
            .filter(|c| {
                let hay = c.text.to_lowercase();
                terms.iter().any(|t| hay.contains(t))
            })
            .cloned()
            .collect();
        if matched.is_empty() {
            focus_missed = true;
            parsed_comments.truncate(MAX_COMMENTS);
            if comments.len() > MAX_COMMENTS {
                partial = Some(super::PartialContent {
                    reason: std::borrow::Cow::Borrowed("thread truncated at comment limit"),
                    items_found: parsed_comments.len(),
                    items_total: Some(comments.len()),
                });
            }
        } else {
            let kept = matched.len();
            focus_omitted = kept < total_parsed;
            md.push_str(&format!(
                "*(focus \"{}\": showing {kept} of {} comments)*\n\n",
                q, total_parsed
            ));
            parsed_comments = matched;
            if kept > MAX_COMMENTS {
                parsed_comments.truncate(MAX_COMMENTS);
                partial = Some(super::PartialContent {
                    reason: std::borrow::Cow::Borrowed(
                        "matching comments truncated at comment limit",
                    ),
                    items_found: parsed_comments.len(),
                    items_total: Some(kept),
                });
            }
        }
    } else if comments.len() > MAX_COMMENTS {
        partial = Some(super::PartialContent {
            reason: std::borrow::Cow::Borrowed("thread truncated at comment limit"),
            items_found: parsed_comments.len(),
            items_total: Some(comments.len()),
        });
    }

    if !parsed_comments.is_empty() {
        md.push_str("## Discussion\n\n");
        for c in &parsed_comments {
            let indent = "  ".repeat(c.depth.min(12));
            let mut header = format!("{}**{}**", indent, c.author);
            if !c.age.is_empty() {
                header.push_str(&format!(" · {}", c.age));
            }
            md.push_str(&header);
            md.push_str("\n\n");
            // Indent continuation lines to preserve thread shape.
            for para in c.text.split("\n") {
                let p = para.trim();
                if !p.is_empty() {
                    md.push_str(&format!("{}{p}\n\n", indent));
                }
            }
        }
    }

    if let Some(p) = &partial {
        md.push_str(&format!(
            "*(thread truncated at {MAX_COMMENTS} comments of {})*\n",
            p.items_total.unwrap_or(comments.len())
        ));
    }

    if focus_missed && let Some(q) = &opts.focus {
        md = format!("*(focus \"{q}\": no matches : showing full thread)*\n\n{md}");
    }

    let total = md.len();
    let (slice, next) = paginate(&md, opts);
    let tokens_est = slice.len() / 4;
    let lang_info = crate::extract::language::detect(doc);
    Some(Extracted {
        page: None,
        markdown: slice,
        title: Some(title),
        byline: (!author.is_empty()).then(|| author.clone()),
        published: None,
        site: Some("news.ycombinator.com".to_string()),
        total_chars: total,
        next_offset: next,
        blocks_total: comments.len(),
        blocks_shown: parsed_comments.len(),
        focus_omitted,
        tokens_est,
        thin: parsed_comments.is_empty() && total < 800,
        content_kind: ContentKind::Forum,
        lang: lang_info.code.clone(),
        lang_source: lang_info.source,
        script: Some(lang_info.script),
        quality: 0.95,
        pdf_pages: None,
        images: Vec::new(),
        fingerprint: None,
        via: None,
        partial,
    })
}

fn paginate(full: &str, opts: &ExtractOptions) -> (String, Option<usize>) {
    let max_chars = opts.max_chars.unwrap_or(16_000).max(200);
    crate::extract::paginate_public(full, opts.offset, max_chars)
}

#[cfg(test)]
mod tests {
    use super::*;

    const THREAD: &str = r##"<html><body><center>
    <table id="hnmain">
      <tr><td bgcolor="#ff6600">masthead links</td></tr>
      <tr><td>
        <table class="itemlist">
          <tr class="athing submission" id="123">
            <td class="title">1.</td>
            <td class="title"><a class="title-link" href="https://example.com/post">Example Discussion Post</a></td>
          </tr>
          <tr><td class="subtext">
            <span class="subline"><span class="score" id="score_123">542 points</span> by <a href="user?id=alice" class="hnuser">alice</a> <span class="age"><a href="item?id=123">6 hours ago</a></span> | <a href="item?id=123">128&nbsp;comments</a></span>
          </td></tr>
        </table>
        <br><br>
        <table class="comment-tree">
          <tr class="athing comtr" id="c1"><td><table><tr>
            <td class="ind"><img src="s.gif" height="1" width="0"></td>
            <td valign="top" class="default"><div class="comment">
              <div class="comhead"><a href="user?id=bob" class="hnuser">bob</a> <span class="age"><a href="item?id=c1">5 hours ago</a></span></div>
              <div class="comment"><span class="commtext c00">First comment with a full paragraph of substance. This is the complete text of the comment, well over one hundred and twenty characters so the old table-cell truncation would have destroyed it entirely and the agent would never see the end of this sentence at all.</span></div>
            </div></td>
          </tr></table></td></tr>
          <tr class="athing comtr" id="c2"><td><table><tr>
            <td class="ind"><img src="s.gif" height="1" width="40"></td>
            <td valign="top" class="default"><div class="comment">
              <div class="comhead"><a href="user?id=carol" class="hnuser">carol</a> <span class="age"><a href="item?id=c2">4 hours ago</a></span></div>
              <div class="comment"><span class="commtext c00"><p>Reply at depth one.</p><p>Second paragraph of the reply.</p></span></div>
            </div></td>
          </tr></table></td></tr>
        </table>
      </td></tr>
    </table>
    </center></body></html>"##;

    #[test]
    fn extracts_full_comment_text() {
        let ex = extract(
            THREAD,
            "https://news.ycombinator.com/item?id=123",
            &ExtractOptions::default(),
        )
        .expect("thread extracts");
        assert!(
            ex.markdown.contains("end of this sentence"),
            "{}",
            ex.markdown
        );
        // The 120-char truncation would have cut here:
        assert!(ex.markdown.contains("destroyed it entirely"));
        assert!(ex.markdown.contains("**bob** · 5 hours ago"));
        assert!(ex.markdown.contains("**carol**"));
        assert!(ex.markdown.contains("Second paragraph of the reply."));
        assert_eq!(ex.content_kind, ContentKind::Forum);
        assert!(!ex.thin);
    }

    #[test]
    fn reply_depth_is_indented() {
        let ex = extract(
            THREAD,
            "https://news.ycombinator.com/item?id=123",
            &ExtractOptions::default(),
        )
        .unwrap();
        // Carol is at depth 1 → two-space indent on her header.
        assert!(ex.markdown.contains("\n  **carol**"), "{}", ex.markdown);
    }

    #[test]
    fn story_header_rendered() {
        let ex = extract(
            THREAD,
            "https://news.ycombinator.com/item?id=123",
            &ExtractOptions::default(),
        )
        .unwrap();
        assert!(ex.markdown.contains("# Example Discussion Post"));
        assert!(ex.markdown.contains("542 points"));
        assert!(ex.markdown.contains("https://example.com/post"));
    }

    #[test]
    fn non_item_page_falls_through() {
        assert!(
            extract(
                THREAD,
                "https://news.ycombinator.com/",
                &ExtractOptions::default()
            )
            .is_none()
        );
        assert!(
            extract(
                THREAD,
                "https://example.com/item?id=1",
                &ExtractOptions::default()
            )
            .is_none()
        );
    }

    #[test]
    fn focus_searches_comments_past_max_comments_cap() {
        let mut rows = String::new();
        for i in 0..160 {
            let body = if i == 155 {
                "The secret needle_token_155 lives past comment 150."
            } else {
                "Ordinary background discussion comment."
            };
            rows.push_str(&format!(
                r#"<tr class="athing comtr" id="{i}"><td><table><tr>
                  <td class="ind"><img src="s.gif" width="0"></td>
                  <td class="default"><a class="hnuser">u{i}</a><span class="age">1h</span>
                  <div class="commtext">{body}</div></td></tr></table></td></tr>"#
            ));
        }
        let html = format!(
            r#"<html><body><table>
              <tr class="athing"><td class="title"><span class="titleline"><a href="https://example.com">Big Thread</a></span></td></tr>
              <tr><td class="subtext"><span class="score">100 points</span></td></tr>
            </table><table class="comment-tree">{rows}</table></body></html>"#
        );
        let opts = ExtractOptions {
            focus: Some("needle_token_155".into()),
            ..ExtractOptions::default()
        };
        let ex = extract(&html, "https://news.ycombinator.com/item?id=999", &opts).unwrap();
        assert!(
            ex.markdown.contains("needle_token_155"),
            "focus must search comments past MAX_COMMENTS:\n{}",
            ex.markdown
        );
        assert!(ex.focus_omitted, "focus dropped non-matching comments");
        assert!(
            ex.partial.is_none(),
            "focus searched all 160 comments and showed the single match without truncation"
        );

        // Unfocused read of >150 comments truncates and MUST signal partial content.
        let full = extract(
            &html,
            "https://news.ycombinator.com/item?id=999",
            &ExtractOptions::default(),
        )
        .unwrap();
        let partial = full
            .partial
            .as_ref()
            .expect("truncated HN thread must set partial");
        assert_eq!(partial.items_found, MAX_COMMENTS);
        assert_eq!(partial.items_total, Some(160));
        assert!(!full.focus_omitted);
    }
}
