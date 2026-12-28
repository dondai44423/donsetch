//! Docs-framework adapter: mkdocs / Docusaurus / Sphinx / Antora
//! sites carry a nav sidebar that IS the site map. When detected,
//! the output gains a compact `Site outline` : the agent sees the
//! whole doc tree (and via L-handles, cheap links into it) before
//! deciding what to read next. Composes with crawl's map phase.

use scraper::{ElementRef, Html, Selector};

use crate::extract::{ContentKind, ExtractOptions, Extracted, inline};

const MAX_ENTRIES: usize = 40;

/// Which framework this page declares, if any.
enum Framework {
    MkDocs,
    Docusaurus,
    Sphinx,
    Antora,
}

pub fn extract(html: &str, url: &str, opts: &ExtractOptions) -> Option<Extracted> {
    let doc = Html::parse_document(html);
    let fw = detect(&doc)?;

    // Pull the nav: framework-specific container, generic <nav>
    // fallback. Validate: ≥5 internal links or it's not a docs tree.
    let nav_links = match fw {
        Framework::MkDocs => nav_from(&doc, ".md-nav__link, nav.md-nav a"),
        Framework::Docusaurus => nav_from(&doc, ".menu__link, nav .navbar__inner a, aside a"),
        Framework::Sphinx => nav_from(&doc, ".toctree-l1 a, .sphinxsidebar a, nav a"),
        Framework::Antora => nav_from(&doc, ".nav .item a, aside.nav a"),
    };

    // Render the outline. Version-switcher entries (bare semver
    // labels) are picker UI, not pages : drop them; dedupe repeats.
    let mut outline = String::from("## Site outline\n\n");
    let mut n = 0;
    let mut seen: Vec<(String, String)> = Vec::new();
    for (depth, text, href) in nav_links.into_iter() {
        if n >= MAX_ENTRIES {
            break;
        }
        let bare_version = {
            let t = text.trim_start_matches('v');
            !t.is_empty()
                && t.chars().next().is_some_and(|c| c.is_ascii_digit())
                && t.chars().all(|c| c.is_ascii_digit() || c == '.')
        };
        if bare_version && !href.ends_with(&format!("/{text}")) {
            continue;
        }
        let key = (text.clone(), href.clone());
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let indent = "  ".repeat(depth.min(3));
        outline.push_str(&format!("{indent}- [{text}]({href})\n"));
        n += 1;
    }
    if n < 5 {
        return None; // not a real docs nav
    }
    outline.push('\n');
    let _ = fw;

    // The outline has its own navigation links. Keep page controls out
    // of the body and render notes with the same rules as a plain read.
    let content_sel = Selector::parse(
        "main, article, .md-content, .theme-doc-markdown, div.document, .doc, body",
    )
    .unwrap();
    let root = doc.select(&content_sel).next()?;
    let mut body_opts = opts.clone();
    body_opts.max_chars = None;
    let mut body = String::new();
    let block_sel =
        Selector::parse("h1, h2, h3, h4, h5, h6, p, ul, ol, pre, table, blockquote, aside")
            .unwrap();
    // #293: prose that lives directly in divs (a div-based docs
    // render, a custom content component) is content too. A div
    // joins the walk as a paragraph candidate when nothing
    // block-level lives inside it, outermost-only so nested
    // wrappers never double-emit.
    let any_sel =
        Selector::parse("h1, h2, h3, h4, h5, h6, p, ul, ol, pre, table, blockquote, div").unwrap();
    // Every element with a block-level descendant, marked once: each
    // block match walks up to the root and stops at the first
    // ancestor already marked, so the pass is linear. Asking the
    // question per candidate with a descendant select re-scanned the
    // wrapper's subtree for every leaf div under it, quadratic in
    // the leaf count.
    let mut has_block = std::collections::HashSet::new();
    for b in root.select(&block_sel) {
        for a in b.ancestors() {
            if !has_block.insert(a.id()) || a.id() == root.id() {
                break;
            }
        }
    }
    // #304: one pre-order walk, not "every candidate walks every
    // ancestor". The walk descends only through wrapper divs and
    // non-candidate containers; an element it emits (or a plain div
    // it covers) has its subtree skipped, which is exactly what the
    // ancestor rule decided, once per element instead of once per
    // ancestor. 5 000 leaf divs under 4 000 wrapper divs paid a
    // 4 000-ancestor check each (~40 s on the debug profile, a
    // ~104 KB page); this walk visits every node once.
    let mut stack: Vec<ElementRef> = root.children().filter_map(ElementRef::wrap).rev().collect();
    while let Some(el) = stack.pop() {
        if crate::extract::junk::skip(el) {
            continue;
        }
        if donsetch_fetch::hydrate::is_article_detail(
            el.value(),
            el.parent().and_then(|n| n.value().as_element()),
        ) {
            let note = crate::extract::element_markdown(el, url, &body_opts);
            if !note.is_empty() {
                body.push_str(&note);
                body.push_str("\n\n");
            }
            continue;
        }
        if !any_sel.matches(&el) {
            // A container the adapter does not render: descend.
            stack.extend(el.children().filter_map(ElementRef::wrap).rev());
            continue;
        }
        let is_div = el.value().name() == "div";
        if is_div {
            // A wrapper holding block elements is skipped: its
            // blocks emit on their own and the walk descends into
            // it. A plain div renders its own markdown and covers
            // every descendant.
            if !has_block.contains(&el.id()) {
                let (m, _) = crate::extract::inline::markdown(el, url, &body_opts);
                let trimmed = m.trim();
                if !trimmed.is_empty() && !is_skip_link_text(trimmed) {
                    body.push_str(trimmed);
                    body.push_str("\n\n");
                }
                continue;
            }
            stack.extend(el.children().filter_map(ElementRef::wrap).rev());
            continue;
        }
        match el.value().name() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let t = text_of(el);
                if !t.is_empty() {
                    let level = el.value().name().as_bytes()[1] - b'0';
                    body.push_str(&format!("{} {}\n\n", "#".repeat(level as usize), t));
                }
            }
            "ul" | "ol" => {
                let (items, _) = crate::extract::blocks::list_items(el, url, &body_opts, 0);
                if !items.is_empty() {
                    crate::extract::render::push_list(&mut body, &items, true);
                }
            }
            "pre" | "table" | "blockquote" => {
                // Delegate structured blocks to DonSift's block renderer so
                // MkDocs/Pygments/Docusaurus/Sphinx code blocks preserve line
                // breaks, syntax-language info strings, and exact punctuation,
                // tables render as Markdown pipe tables, and blockquotes keep
                // their structure instead of flattening through inline markdown.
                let rendered = crate::extract::element_markdown(el, url, &body_opts);
                let trimmed = rendered.trim();
                if !trimmed.is_empty() {
                    body.push_str(trimmed);
                    body.push_str("\n\n");
                }
            }
            _ => {
                let (m, _) = crate::extract::inline::markdown(el, url, &body_opts);
                let trimmed = m.trim();
                if !trimmed.is_empty() && !is_skip_link_text(trimmed) {
                    body.push_str(trimmed);
                    body.push_str("\n\n");
                }
            }
        }
    }
    if body.trim().is_empty() {
        return None;
    }

    let full = format!("{outline}{body}");
    let total = full.len();
    let max = opts.max_chars.unwrap_or(16_000).max(200);
    let (slice, next) = crate::extract::paginate_public(&full, opts.offset, max);
    let lang_info = crate::extract::language::detect(&doc);
    Some(Extracted {
        page: None,
        tokens_est: slice.len() / 4,
        markdown: slice,
        title: doc
            .select(&Selector::parse("title").unwrap())
            .next()
            .map(text_of),
        byline: None,
        published: None,
        site: None,
        total_chars: total,
        next_offset: next,
        blocks_total: n,
        blocks_shown: n,
        focus_omitted: false,
        thin: false,
        content_kind: ContentKind::Docs,
        lang: lang_info.code.clone(),
        lang_source: lang_info.source,
        script: Some(lang_info.script),
        quality: 0.85,
        pdf_pages: None,
        images: Vec::new(),
        fingerprint: None,
        via: Some("adapter:docs-nav"),
        partial: None,
    })
}

/// Framework detection from generator meta / body classes.
fn detect(doc: &Html) -> Option<Framework> {
    let gen_sel = Selector::parse("meta[name='generator']").ok()?;
    if let Some(g) = doc.select(&gen_sel).next()
        && let Some(content) = g.value().attr("content")
    {
        let c = content.to_lowercase();
        if c.contains("mkdocs") {
            return Some(Framework::MkDocs);
        }
        if c.contains("sphinx") {
            return Some(Framework::Sphinx);
        }
        if c.contains("antora") {
            return Some(Framework::Antora);
        }
        if c.contains("docusaurus") {
            return Some(Framework::Docusaurus);
        }
    }
    // Docusaurus doesn't always declare a generator: detect by its
    // app root id. `a.menu__link` used to stand in here, but a CSS
    // class name is not a claim about the framework: any BEM menu
    // wears it, and the misfired adapter rebuilt the page from its
    // own whitelist and lost the content (#293). `div#__docusaurus`
    // is the root the framework wraps its app in: present on real
    // sites, absent from the false positive. The script-src branch
    // stays as a signal for older builds that have not hashed the
    // bundle name.
    let dq = Selector::parse("script[src*='docusaurus'], div#__docusaurus").ok()?;
    if doc.select(&dq).next().is_some() {
        return Some(Framework::Docusaurus);
    }
    None
}

/// Nav entries as (depth, text, href) : depth from class
/// markers when present, else nesting level.
fn nav_from(doc: &Html, selectors: &str) -> Vec<(usize, String, String)> {
    let sel = match Selector::parse(selectors) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let base = url::Url::parse("https://docs.invalid/").unwrap();
    let mut out = Vec::new();
    for a in doc.select(&sel) {
        let text = text_of(a);
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        if href.starts_with("http") || href.starts_with('#') || href.starts_with("mailto:") {
            continue; // external / anchor / mail
        }
        // Absolute-ize relative hrefs against a neutral base.
        let full = match base.join(href) {
            Ok(joined) => joined.path().to_string(),
            Err(_) => continue,
        };
        // Depth: mkdocs .md-nav__item--level-N classes, docusaurus
        // menu__link--sublist, sphinx toctree-lN, else DOM depth.
        let classes = a.value().classes().collect::<Vec<_>>();
        let mut depth = 0;
        for c in &classes {
            if let Some(rest) = c
                .strip_prefix("md-nav__item--level-")
                .or_else(|| c.strip_prefix("toctree-l"))
            {
                depth = rest.parse::<usize>().unwrap_or(1).saturating_sub(1);
            } else if *c == "menu__link--sublist" || c.starts_with("menu__list-item-") {
                depth = 1;
            }
        }
        if text.is_empty() {
            continue;
        }
        out.push((depth, text, full));
    }
    out
}

fn is_skip_link_text(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "skip to content" | "skip to main content" | "skip navigation"
    )
}

fn text_of(el: ElementRef) -> String {
    // Visible text only: a script/style subtree inside the element is
    // source, not content (#288).
    inline::visible_text_raw(el).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> ExtractOptions {
        ExtractOptions::default()
    }

    const MKDOCS: &str = r#"<html><head>
      <meta name="generator" content="mkdocs-1.6">
      </head><body>
      <nav>
        <a class="md-nav__item--level-1 md-nav__link" href="/">Home</a>
        <a class="md-nav__item--level-2 md-nav__link" href="/guide/">Guide</a>
        <a class="md-nav__item--level-2 md-nav__link" href="/api/">API</a>
        <a class="md-nav__item--level-3 md-nav__link" href="/api/auth/">Auth</a>
        <a class="md-nav__item--level-2 md-nav__link" href="/faq/">FAQ</a>
        <a class="md-nav__item--level-2 md-nav__link" href="/changelog/">Changelog</a>
      </nav>
      <main>
        <h1>Guide</h1>
        <p>Read the guide carefully. It has <a href="/api/">links</a>.</p>
        <pre>code sample</pre>
      </main>
      </body></html>"#;

    // A wrapper div holding many leaf divs before its first block
    // element: every leaf's ancestor check re-scanned the wrapper's
    // subtree up to that block, so the walk was quadratic in the
    // number of leaves (#293 follow-up). 20 000 leaves took minutes
    // on the extraction thread.
    #[test]
    fn many_leaf_divs_under_one_wrapper_extract_in_linear_time() {
        let n = 20_000;
        let nav: String = (0..5)
            .map(|i| format!(r#"<a class="menu__link" href="/d/{i}/">D{i}</a>"#))
            .collect();
        let page = format!(
            r#"<html><body><div id="__docusaurus"><nav>{nav}</nav>{}<p>end</p></div></body></html>"#,
            "<div>x</div>".repeat(n)
        );
        let started = std::time::Instant::now();
        let ex = extract(&page, "https://docs.example.com/", &opts()).unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "took {:?}",
            started.elapsed()
        );
        // The first page (16 000 chars by default) is all leaf
        // paragraphs; the closing <p> sits on a later page.
        let xs = ex.markdown.matches("x\n").count();
        assert!(xs >= 1_000, "the leaf divs are content: {xs} of {n}");
    }

    // #304: the ancestor walk itself, not just the wrapper scan. With
    // the wrapper set precomputed, every candidate still walked its
    // whole ancestor chain (selector match + set lookup per level),
    // so D wrapper divs around N leaf divs cost about N*D steps.
    //
    // Judged against the parse of the same page, not against the
    // clock. The parser's own cost grows with N*D too (every tag
    // walks the open-element stack), so it dominates this page and a
    // wall-clock bound measures the machine: the 20 s bound this
    // replaces took 13 s alone in a debug build and 21 to 27 s under
    // a full parallel run. The ratio holds in both: the single walk
    // extracts in about 1.2x the parse, the ancestor walk took about
    // 14x at every size tried.
    #[test]
    fn deep_wrappers_with_many_leaf_divs_walk_once() {
        let nav: String = (0..5)
            .map(|i| format!(r#"<a class="menu__link" href="/d/{i}/">D{i}</a>"#))
            .collect();
        let (depth, n) = (1_000, 4_000);
        let page = format!(
            r#"<html><body><div id="__docusaurus"><nav>{nav}</nav>{}{}<p>end</p>{}</div></body></html>"#,
            "<div>".repeat(depth),
            "<div>x</div>".repeat(n),
            "</div>".repeat(depth),
        );
        // The better of two runs each, so one preempted run does not
        // decide the ratio.
        fn best_of_two(mut run: impl FnMut()) -> std::time::Duration {
            (0..2)
                .map(|_| {
                    let started = std::time::Instant::now();
                    run();
                    started.elapsed()
                })
                .min()
                .unwrap()
        }
        let parse = best_of_two(|| drop(scraper::Html::parse_document(&page)));
        let mut xs = 0;
        let full = best_of_two(|| {
            let ex = extract(&page, "https://docs.example.com/", &opts()).unwrap();
            xs = ex.markdown.matches("x\n").count();
        });
        let ratio = full.as_secs_f64() / parse.as_secs_f64().max(1e-6);
        assert!(
            ratio < 4.0,
            "extract took {ratio:.1}x the parse ({full:?} vs {parse:?}): the walk is not linear"
        );
        assert!(xs >= 1_000, "the leaf divs are content: {xs} of {n}");
    }

    #[test]
    fn docs_notes_survive_without_dialogs_or_consent_panels() {
        let html = MKDOCS.replace(
            "</main>",
            r#"
            <aside role="note">Save a separate key.</aside>
            <div role="alert">Export the backup.</div>
            <div role="alertdialog"><p>Dismiss this dialog.</p></div>
            <div role="alert" hidden><p>Hidden status.</p></div>
            <form id="cookieConsentConfig"><p>Cookie preferences.</p></form></main>"#,
        );
        let ex = extract(&html, "https://docs.example.com/", &opts()).unwrap();
        for text in ["Save a separate key.", "Export the backup."] {
            assert_eq!(ex.markdown.matches(text).count(), 1, "{}", ex.markdown);
        }
        for noise in ["Dismiss this dialog", "Hidden status", "Cookie preferences"] {
            assert!(!ex.markdown.contains(noise), "{}", ex.markdown);
        }
    }

    #[test]
    fn mkdocs_outline_renders() {
        let ex = extract(MKDOCS, "https://docs.example.com/guide/", &opts()).unwrap();
        assert_eq!(ex.via, Some("adapter:docs-nav"));
        assert!(ex.markdown.contains("## Site outline"));
        assert!(ex.markdown.contains("- [Guide](/guide/)"));
        assert!(ex.markdown.contains("  - [Auth](/api/auth/)"));
        // Content still there.
        assert!(ex.markdown.contains("Read the guide carefully"));
        assert_eq!(ex.content_kind, ContentKind::Docs);
    }

    #[test]
    fn non_docs_rejected() {
        assert!(
            extract(
                MKDOCS.replace("mkdocs-1.6", "wordpress").as_str(),
                "https://x.com/",
                &opts()
            )
            .is_none()
        );
        // Too few nav entries.
        let thin = r#"<html><head><meta name="generator" content="mkdocs-1.6"></head>
          <body><nav><a class="md-nav__link" href="/a/">A</a><a class="md-nav__link" href="/b/">B</a></nav>
          <main><p>hi</p></main></body></html>"#;
        assert!(extract(thin, "https://docs.example.com/", &opts()).is_none());
    }

    // The block selector matched descendants, so a <p> inside a
    // <li> or <blockquote>, and a nested <ul>, were emitted once
    // as part of their parent and again on their own.
    #[test]
    fn nested_blocks_are_emitted_once() {
        let html = MKDOCS.replace(
            "<pre>code sample</pre>",
            "<ul><li><p>Step one</p><ul><li>Detail a</li></ul></li><li>Step two</li></ul>\
             <blockquote><p>Quoted note</p></blockquote>\
             <pre>code sample</pre>",
        );
        let ex = extract(&html, "https://docs.example.com/guide/", &opts()).unwrap();
        let md = &ex.markdown;
        assert_eq!(md.matches("Step one").count(), 1, "{md}");
        assert_eq!(md.matches("Detail a").count(), 1, "{md}");
        assert_eq!(md.matches("Quoted note").count(), 1, "{md}");
        assert!(
            md.contains("- Step one\n  - Detail a\n- Step two\n"),
            "{md}"
        );
    }

    // #293: the app root id is the framework's own claim; detect by
    // it, not by a class any menu can wear.
    #[test]
    fn docusaurus_detected_by_app_root() {
        let html = r#"<html><head></head><body>
          <div id="__docusaurus">
            <nav>
              <a class="menu__link" href="/docs/a/">A</a>
              <a class="menu__link" href="/docs/b/">B</a>
              <a class="menu__link" href="/docs/c/">C</a>
              <a class="menu__link" href="/docs/d/">D</a>
              <a class="menu__link" href="/docs/e/">E</a>
            </nav>
            <main><p>Real docs content.</p></main>
          </div>
        </body></html>"#;
        let ex = extract(html, "https://docs.example.com/", &opts()).unwrap();
        assert_eq!(ex.via, Some("adapter:docs-nav"));
        assert!(ex.markdown.contains("- [A](/docs/a/)"));
    }

    // #293: `a.menu__link` alone is a BEM class, not a framework
    // claim: an ordinary page must not be rebuilt by this adapter.
    #[test]
    fn menu_link_alone_is_not_docusaurus() {
        let html = r#"<html><head><title>Lyrics</title></head><body>
          <nav>
            <a class="menu__link" href="/a/">A</a>
            <a class="menu__link" href="/b/">B</a>
            <a class="menu__link" href="/c/">C</a>
            <a class="menu__link" href="/d/">D</a>
            <a class="menu__link" href="/e/">E</a>
          </nav>
          <main><p>Chrome paragraph.</p><div id="song-body">The actual song text lives here.</div></main>
        </body></html>"#;
        assert!(extract(html, "https://lyrics.example.com/song/", &opts()).is_none());
    }

    // #293: content that lives directly in divs survives the
    // adapter's own renderer (the whitelist had no div).
    #[test]
    fn div_based_content_survives() {
        let html = r#"<html><head></head><body>
          <div id="__docusaurus">
            <nav>
              <a class="menu__link" href="/docs/a/">A</a>
              <a class="menu__link" href="/docs/b/">B</a>
              <a class="menu__link" href="/docs/c/">C</a>
              <a class="menu__link" href="/docs/d/">D</a>
              <a class="menu__link" href="/docs/e/">E</a>
            </nav>
            <main>
              <p>Chrome line for the nav.</p>
              <div class="theme-doc-markdown">
                <div>Prose that lives directly in a div block.</div>
                <div>Second prose div a p-only whitelist would drop.</div>
              </div>
            </main>
          </div>
        </body></html>"#;
        let ex = extract(html, "https://docs.example.com/", &opts()).unwrap();
        assert!(
            ex.markdown
                .contains("Prose that lives directly in a div block."),
            "{}",
            ex.markdown
        );
        assert!(
            ex.markdown
                .contains("Second prose div a p-only whitelist would drop."),
            "{}",
            ex.markdown
        );
    }

    #[test]
    fn pygments_code_blocks_tables_and_blockquotes_preserve_structure() {
        let html = MKDOCS.replace(
            "<pre>code sample</pre>",
            r#"<div class="md-skip">Skip to content</div>
            <div class="language-python highlight"><pre><span></span><code><span class="k">async</span> <span class="k">with</span> <span class="n">httpx</span><span class="o">.</span><span class="n">AsyncClient</span><span class="p">()</span> <span class="k">as</span> <span class="n">client</span><span class="p">:</span>
    <span class="n">r</span> <span class="o">=</span> <span class="k">await</span> <span class="n">client</span><span class="o">.</span><span class="n">get</span><span class="p">(</span><span class="s1">'https://www.example.com/'</span><span class="p">)</span>
    <span class="nb">print</span><span class="p">(</span><span class="n">r</span><span class="p">)</span>
</code></pre></div>
            <table><thead><tr><th>Method</th><th>Mode</th></tr></thead>
            <tbody><tr><td>AsyncClient.get</td><td>async</td></tr></tbody></table>
            <blockquote><p>Keep a single client per app.</p></blockquote>"#,
        );
        let ex = extract(&html, "https://www.python-httpx.org/async/", &opts()).unwrap();
        let md = &ex.markdown;
        assert!(
            md.contains("```python\nasync with httpx.AsyncClient() as client:\n    r = await client.get('https://www.example.com/')\n    print(r)\n```"),
            "MkDocs/Pygments code block lost fence, newlines, or exact punctuation:\n{md}"
        );
        assert!(
            !md.contains("httpx . AsyncClient"),
            "spurious spaces leaked between syntax-highlight spans:\n{md}"
        );
        assert!(
            md.contains("| Method | Mode |\n| --- | --- |\n| AsyncClient.get | async |"),
            "table lost markdown pipe structure:\n{md}"
        );
        assert!(
            md.contains("> Keep a single client per app."),
            "blockquote lost quote marker:\n{md}"
        );
        assert!(
            !md.contains("Skip to content"),
            "skip link leaked into docs body:\n{md}"
        );
    }
}
