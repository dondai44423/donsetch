//! What a rendered page is, judged by what the page and the lane reported.
//!
//! There is no "thin shell" in tier 2. A shell is a *tier-1* finding: the local
//! engine got markup whose content never materialised because no layout or
//! script ran. A browser ran everything, so a rendered DOM with little text is
//! one of two honest things — a page whose content really is one line (a landing
//! page, a hero, a status page), or a bot check that has not cleared yet. The
//! lane already tells the two apart: it read N characters, and it names a block
//! when it recognises one (`⚠ blocked: datadome`), so that report — not a size
//! threshold invented here — is what this judgement uses.
//!
//! A rendered challenge page therefore stays a wall (the lane says so, and the
//! extractor's own wall detector agrees), and a short real page is content.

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
            login_redirected: false,
            text_hash: None,
        };
    }
    let login_redirected = crate::detect::substance::login_redirect(&rendered.url, url);
    if login_redirected {
        return Judgement {
            ok: true,
            cacheable: false,
            login_redirected: true,
            text_hash: None,
        };
    }
    // `verified: false` on purpose: nothing has read this page against a
    // contract yet, so the extractor's own wall detection stays armed. What it
    // must *not* do is decide substance — that is the lane's report above.
    let options = ExtractOptions {
        focus: None,
        max_chars: Some(120_000),
        offset: 0,
        include_links: false,
        link_urls: false,
        verified: false,
    };
    let mut cacheable = false;
    let mut text_hash = None;
    let extractor_walled =
        match extract::extract_off_worker(rendered.html.as_bytes(), "text/html", url, &options)
            .await
        {
            Ok(extracted) => {
                cacheable = true;
                text_hash = content_hash(&extracted.markdown);
                false
            }
            Err(extract::ExtractError::Wall(_)) => true,
            Err(_) => false,
        };
    let ok = lane_says_content && !extractor_walled;
    Judgement {
        ok,
        cacheable: ok && cacheable,
        login_redirected: false,
        text_hash: ok.then_some(text_hash).flatten(),
    }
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
            final_url: Some("https://a.test/x".into()),
            walled: walled.map(str::to_string),
            http_status: None,
            read_chars,
            elapsed: Duration::ZERO,
            lane: 0,
            url: "https://a.test/x".into(),
            transcript: Vec::new(),
            cookies: Vec::new(),
            harvest_note: String::new(),
            cold: false,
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
}
