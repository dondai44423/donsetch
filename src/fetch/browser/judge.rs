//! What a rendered page is, judged by what the page and the lane reported.
//!
//! A short status update can be the whole page. A long cookie panel can
//! hide an empty one. Check both the lane's wall report and the content
//! left after controls are removed before trusting or caching the DOM.

use crate::extract::{self, ExtractOptions};

use super::render::Rendered;

pub struct Judgement {
    /// The render carried content: the lane read something, saw no blocking HTTP
    /// status (401/403/429/503), and named no wall.
    pub ok: bool,
    /// The DOM was readable by our own extractor, so it is worth keeping for the
    /// next read. A render we cannot parse is the site's page and our problem —
    /// it is not cached and it does not count against the host.
    pub cacheable: bool,
    /// Pending lists need a fresh read. Never learn a replay from a filter
    /// panel, loading slots, or the first few cards of a longer page.
    pub list_incomplete: bool,
    /// The browser followed a redirect to a sign-in endpoint the caller did not
    /// ask for: never cache or harvest a login page under a content URL.
    pub login_redirected: bool,
    /// Stable 64-bit hash of whitespace-normalized extracted markdown, used to
    /// learn whether repeat renders of the same URL changed or stayed static.
    pub text_hash: Option<u64>,
}

/// Stable FNV-1a hash over whitespace-normalized text (non-zero when non-empty).
pub fn content_hash(text: &str) -> Option<u64> {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut seen = false;
    for word in text.split_whitespace() {
        if seen {
            hash ^= u64::from(b' ');
            hash = hash.wrapping_mul(0x100_0000_01b3);
        }
        seen = true;
        for byte in word.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100_0000_01b3);
        }
    }
    seen.then_some(hash.max(1))
}

/// Judge a rendered page.
pub async fn judge(rendered: &Rendered, url: &str) -> Judgement {
    // The lane's own report first: it sees the page as a browser. Any HTTP
    // error status (>= 400: 400/401/403/404/429/500/502/503/504) is never
    // content, even when the error body has visible text (live cases: Chewy
    // 429 rate-limit, origin 502 Bad Gateway pages).
    let http_blocked = rendered.http_status.is_some_and(|s| s >= 400);
    let lane_says_content = rendered.walled.is_none() && !http_blocked && rendered.read_chars > 0;
    if !lane_says_content {
        return Judgement {
            ok: false,
            cacheable: false,
            list_incomplete: false,
            login_redirected: false,
            text_hash: None,
        };
    }
    let login_redirected = crate::detect::substance::login_redirect(&rendered.url, url)
        || crate::detect::walls::auth_shell(rendered.html.as_bytes());
    if login_redirected {
        return Judgement {
            ok: true,
            cacheable: false,
            list_incomplete: false,
            login_redirected: true,
            text_hash: None,
        };
    }
    // Never accept or cache transient outage / error / cookie-gate pages that
    // returned HTTP 200 with short visible error text.
    if is_transient_error_dom(&rendered.html, rendered.read_chars) {
        return Judgement {
            ok: false,
            cacheable: false,
            list_incomplete: false,
            login_redirected: false,
            text_hash: None,
        };
    }
    // `verified: false` on purpose: nothing has read this page against a
    // contract yet, so the extractor's own wall detection stays armed.
    let options = ExtractOptions {
        focus: None,
        max_chars: Some(120_000),
        offset: 0,
        include_links: false,
        link_urls: false,
        verified: false,
    };
    let mut cacheable = false;
    let mut list_incomplete = false;
    let mut text_hash = None;
    let rejected =
        match extract::extract_off_worker(rendered.html.as_bytes(), "text/html", url, &options)
            .await
        {
            Ok(extracted) => {
                // A lane may read hundreds of characters from a consent
                // panel. Judge the DOM before caching or learning from it.
                list_incomplete = extracted.list_incomplete();
                cacheable = !extracted.thin && !list_incomplete;
                if cacheable {
                    text_hash = content_hash(&extracted.markdown);
                }
                matches!(
                    extracted.page,
                    Some(
                        crate::detect::substance::Verdict::Empty
                            | crate::detect::substance::Verdict::Shell
                    )
                )
            }
            Err(extract::ExtractError::Wall(_)) => true,
            Err(_) => false,
        };
    let ok = lane_says_content && !rejected;
    Judgement {
        ok,
        cacheable: ok && cacheable,
        list_incomplete,
        login_redirected: false,
        text_hash: ok.then_some(text_hash).flatten(),
    }
}

/// Detect short HTTP-200 error/outage/cookie-gate interstitials that must never
/// be accepted as good content or cached in the render store.
fn is_transient_error_dom(html: &str, read_chars: usize) -> bool {
    if read_chars >= 600 {
        return false;
    }
    let end = html.floor_char_boundary(html.len().min(16 * 1024));
    let sample = &html[..end];
    let low = sample.to_ascii_lowercase();
    const PATTERNS: &[&str] = &[
        "this page is currently unavailable",
        "temporarily unavailable",
        "something went wrong on our end",
        "please enable cookies",
        "cookies must be enabled",
        "502 bad gateway",
        "503 service unavailable",
        "504 gateway time-out",
        "access to this page has been denied",
    ];
    PATTERNS.iter().any(|p| low.contains(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    fn rendered(html: &str, read_chars: usize, walled: Option<&str>) -> Rendered {
        Rendered {
            html: html.to_string(),
            nav_url: Some("https://a.test/x".into()),
            final_url: Some("https://a.test/x".into()),
            verified_redirect: false,
            walled: walled.map(str::to_string),
            http_status: None,
            read_chars,
            elapsed: Duration::ZERO,
            pass1_ms: 0,
            pass2_ms: 0,
            reloaded: false,
            lane: 0,
            url: "https://a.test/x".into(),
            transcript: Vec::new(),
            cookies: Vec::new(),
            harvest_note: String::new(),
            cold: false,
        }
    }

    #[test]
    fn a_consent_form_is_not_a_cacheable_render_even_when_the_browser_read_it() {
        let page = rendered(
            &format!(
                "<html><head><title>Forum</title></head><body><h1>Forum</h1><form id='cookieConsentConfig'>{}</form></body></html>",
                "These cookies are required for site functionality. ".repeat(20)
            ),
            1000,
            None,
        );
        let judged = block_on(judge(&page, "https://a.test/x"));
        assert!(!judged.ok && !judged.cacheable && judged.text_hash.is_none());
    }

    #[test]
    fn a_partly_filled_list_is_usable_but_neither_snapshot_is_reusable() {
        for (loaded, expected_ok) in [(0, false), (4, true)] {
            let cards = "<article><h2>Premium coffee brewers</h2><p>Capacity 450 ml.</p></article>"
                .repeat(loaded);
            let html = format!(
                "<main><h1>Search results</h1><p>Filter by price, brand or size. Prices from $25.00 to $199.00.</p><div class='product-grid'>{cards}{}</div></main>",
                "<article class='placeholder'>Loading...</article>".repeat(10)
            );
            let page = rendered(&html, 450, None);
            let j = block_on(judge(&page, "https://shop.test/search?q=coffee"));
            assert_eq!(j.ok, expected_ok);
            assert!(j.list_incomplete && !j.cacheable && j.text_hash.is_none());
        }
    }

    #[test]
    fn a_short_real_page_is_content() {
        // A landing page with one hero line: the old shell rule called this empty.
        let page = rendered(
            "<html><body><main><h1>Food in your door</h1><p>Order delivery.</p></main></body></html>",
            24,
            None,
        );
        let judged = block_on(judge(&page, "https://a.test/x"));
        assert!(judged.ok, "a rendered short page is a page");
        assert!(judged.cacheable);
    }

    #[test]
    fn apage_the_lane_read_nothing_from_is_not_content() {
        let page = rendered("<html><body></body></html>", 0, None);
        assert!(!block_on(judge(&page, "https://a.test/x")).ok);
    }

    #[test]
    fn a_wall_the_lane_named_is_not_content() {
        let page = rendered(
            &format!(
                "<html><body><main><p>{}</p></main></body></html>",
                "some text that was behind the check ".repeat(20)
            ),
            800,
            Some("datadome"),
        );
        assert!(!block_on(judge(&page, "https://a.test/x")).ok);
    }

    #[test]
    fn a_rendered_challenge_page_is_not_content_even_when_the_lane_stayed_quiet() {
        let page = rendered(
            "<html><head><title>Just a moment...</title></head><body><div id=\"challenge-platform\"></div><p>Checking your browser before accessing the site.</p></body></html>",
            70,
            None,
        );
        let judged = block_on(judge(&page, "https://a.test/x"));
        assert!(!judged.ok, "the extractor's own wall detector still holds");
        assert!(!judged.cacheable);
        assert!(judged.text_hash.is_none());
    }

    #[test]
    fn an_http_429_rate_limit_is_never_content_or_cacheable() {
        let mut page = rendered(
            "<html><body><main><p>Too many requests from your network. Please try again later.</p></main></body></html>",
            72,
            None,
        );
        page.http_status = Some(429);
        let judged = block_on(judge(&page, "https://a.test/x"));
        assert!(
            !judged.ok,
            "HTTP 429 from the lane must never ship as content"
        );
        assert!(!judged.cacheable, "HTTP 429 must never be cached");
    }

    #[test]
    fn content_hash_ignores_whitespace_layout_noise() {
        assert_eq!(
            content_hash("Hello   world\n\tfoo"),
            content_hash("Hello world foo")
        );
        assert_ne!(content_hash("Hello world"), content_hash("Hello earth"));
        assert_eq!(content_hash("   \n\t  "), None);
    }

    #[test]
    fn login_redirect_is_never_cacheable() {
        let mut page = rendered(
            "<html><body><main><h1>Sign in</h1><form><input type=\"password\"></form></main></body></html>",
            40,
            None,
        );
        page.url = "https://site.test/settings/profile".into();
        page.final_url = Some("https://site.test/login?next=%2Fsettings%2Fprofile".into());
        let judged = block_on(judge(
            &page,
            "https://site.test/login?next=%2Fsettings%2Fprofile",
        ));
        assert!(judged.login_redirected);
        assert!(
            !judged.cacheable,
            "a login redirect must never be stored in the render cache"
        );
    }

    #[test]
    fn http_5xx_and_404_error_pages_are_never_accepted_or_cached() {
        for status in [400, 404, 500, 502, 503, 504] {
            let mut page = rendered(
                "<html><body><h1>502 Bad Gateway</h1><p>The upstream server failed to respond.</p></body></html>",
                64,
                None,
            );
            page.http_status = Some(status);
            let judged = block_on(judge(&page, "https://a.test/x"));
            assert!(!judged.ok, "HTTP {status} must never pass judge as ok");
            assert!(!judged.cacheable, "HTTP {status} must never be cached");
        }
    }

    #[test]
    fn transient_http_200_outage_and_cookie_gate_pages_are_never_cached() {
        let outage = rendered(
            "<html><body><main><h1>Oops</h1><p>This page is currently unavailable. Please try again later.</p></main></body></html>",
            68,
            None,
        );
        let judged = block_on(judge(&outage, "https://shop.test/item/1"));
        assert!(!judged.ok, "transient 200 outage page must not pass as ok");
        assert!(
            !judged.cacheable,
            "transient 200 outage page must not be cached"
        );

        // Negative: a long real article mentioning "temporarily unavailable" in prose passes!
        let article = rendered(
            &format!(
                "<html><body><article><h1>Status Report</h1><p>Yesterday the API was temporarily unavailable during maintenance. {}</p></article></body></html>",
                "Detailed postmortem notes and metrics for engineering teams. ".repeat(15)
            ),
            950,
            None,
        );
        let ok_judged = block_on(judge(&article, "https://blog.test/postmortem"));
        assert!(ok_judged.ok, "long real article must not false-positive");
        assert!(ok_judged.cacheable);
    }

    #[test]
    fn transient_error_dom_handles_multibyte_utf8_across_16k_boundary() {
        let mut html = "a".repeat(16 * 1024 - 1);
        html.push('中'); // 3-byte UTF-8 char straddling byte 16,384
        assert!(!is_transient_error_dom(&html, 100));
    }
}
