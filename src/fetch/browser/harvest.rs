//! Harvest a render: keep what the browser proved, only after a local read
//! proves it again.
//!
//! Two rungs, cheapest first. **Cookies**: the lane's jar for the host is handed
//! to the identity that will read it next, and kept only if a plain request
//! carrying them comes back as anything but a challenge. **Contract**: the
//! requests the page's own program made are mined into the same
//! `MinedContract` the V8 lane stores, and kept only when the miner can tie the
//! response to what the rendered document shows (the replay path re-checks the
//! shape on every use and drops it on a break, so a stale contract costs one
//! request, never a wrong answer).
//!
//! Nothing here is trusted on the browser's word: a rung that fails its proof is
//! forgotten, recorded as broken, and the host keeps its wall.

use donsetch_fetch::MinedContract;
use donsetch_fetch::state::StoredCookie;

use super::render::Rendered;

/// The most cookies one harvest may carry: a jar, not a dump.
const COOKIES_MAX: usize = 96;

/// What one harvest did.
pub struct Report {
    /// Canonical host that answered (`final_url`'s host, e.g. `www.reuters.com`
    /// after an apex redirect from `reuters.com`).
    pub host: String,
    /// The identity the harvested state is bound to.
    pub identity: String,
    /// Cookies taken from the lane's jar.
    pub cookies: usize,
    /// What the proof said about them.
    pub cookies_kept: bool,
    /// The contract, when one was mined and stored.
    pub contract: Option<MinedContract>,
    /// An honest line for the trace.
    pub note: String,
}

impl Report {
    /// Did anything survive its proof?
    pub fn kept(&self) -> bool {
        self.cookies_kept || self.contract.is_some()
    }

    /// The rung that survived, for the host's ledger.
    pub fn rung(&self) -> Option<&'static str> {
        match (self.contract.is_some(), self.cookies_kept) {
            (true, true) => Some("cookies+contract"),
            (true, false) => Some("contract"),
            (false, true) => Some("cookies"),
            (false, false) => None,
        }
    }
}

/// The identity a render's harvest binds to: the one the local engine would use
/// next, so the state it leaves lands on the wire that spends it.
pub fn identity_of(alpn: &str) -> Option<&'static str> {
    let name = alpn.rsplit(':').next().unwrap_or("");
    donsetch_fetch::identity::names()
        .into_iter()
        .find(|known| *known == name)
}

/// Parse `bladebro state cookies <url>`: one cookie per line,
/// `name=value domain=.host [secure] …`.
pub fn parse_cookies(text: &str) -> Vec<StoredCookie> {
    let session_exp =
        donsetch_fetch::state::now_unix().saturating_add(super::cdp::SESSION_COOKIE_TTL_SECS);
    let mut cookies = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('⚠') || line.starts_with('(') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(pair) = parts.next() else {
            continue;
        };
        // A value may itself contain `=`, so only the first one separates.
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        if name.is_empty() || name.starts_with('-') {
            continue;
        }
        let mut domain = None;
        let mut secure = false;
        for part in parts {
            if let Some(rest) = part.strip_prefix("domain=") {
                domain = Some(rest.to_string());
            } else if part == "secure" {
                secure = true;
            }
        }
        cookies.push(StoredCookie {
            name: name.to_string(),
            value: value.to_string(),
            domain,
            path: Some("/".to_string()),
            // The listing does not print expiry; bound as a 6 h session cookie
            // so expired WAF tokens never linger indefinitely on disk.
            expires_unix: Some(session_exp),
            secure,
            http_only: false,
        });
    }
    super::cdp::prioritize_cookies(&mut cookies, COOKIES_MAX);
    cookies
}

/// Mine a contract out of a render's transcript, if the document shows what the
/// wire delivered.
pub fn mine(rendered: &Rendered, identity: &str) -> Option<MinedContract> {
    if rendered.transcript.is_empty() {
        return None;
    }
    let url = rendered
        .final_url
        .clone()
        .unwrap_or_else(|| rendered.url.clone());
    donsetch_fetch::mine::mine(rendered.html.as_str(), &url, identity, &rendered.transcript)
}

/// Did the wire carry a JSON answer at all? (The miner needs one; the render
/// itself does not.)
pub fn has_json(rendered: &Rendered) -> bool {
    rendered
        .transcript
        .iter()
        .any(|entry| entry.body.is_some() && entry.status / 100 == 2)
}

/// The identity a harvest binds to: browser cookies and TLS-bound clearance
/// tokens were minted by Chrome, so prefer a proven Chrome identity for `host`
/// if one exists, otherwise the local first-contact browser profile (`chrome-local`)
/// — never binding Chrome clearance cookies onto `plain` or `okhttp`.
pub fn identity_for(
    layer: &crate::fetch::layer::LayerFetcher,
    host: &str,
    alpn: Option<&str>,
) -> Option<&'static str> {
    let state = layer.state_snapshot();
    if let Some(chosen) = state
        .origins
        .get(host)
        .and_then(|origin| origin.chosen.as_deref())
        .filter(|chosen| chosen.starts_with("chrome"))
        .and_then(|chosen| {
            donsetch_fetch::identity::names()
                .into_iter()
                .find(|known| *known == chosen)
        })
    {
        return Some(chosen);
    }
    if let Some(chrome) = donsetch_fetch::identity::first_contact()
        .into_iter()
        .find(|name| name.starts_with("chrome"))
    {
        return Some(chrome);
    }
    if let Some(chrome) = donsetch_fetch::identity::names()
        .into_iter()
        .find(|name| name.starts_with("chrome"))
    {
        return Some(chrome);
    }
    alpn.and_then(identity_of)
}

/// Keep only cookies valid for `host`, preserving Chrome CDP host-only semantics:
/// - `domain: None` or blank → host-only cookie for `host`;
/// - `domain: Some(".example.com")` (leading dot) → domain cookie kept only when
///   `host` domain-matches it (never crossing sites);
/// - `domain: Some("example.com")` (no leading dot, CDP host-only representation)
///   → kept only on exact host match and normalized to `domain: None` so host-only
///   cookies (including `__Host-` tokens) are never promoted to subdomain-wide cookies.
pub(crate) fn cookies_for_host(cookies: &[StoredCookie], host: &str) -> Vec<StoredCookie> {
    let host_lc = host.to_ascii_lowercase();
    let is_ip = host_lc.parse::<std::net::IpAddr>().is_ok() || host_lc.starts_with('[');
    cookies
        .iter()
        .filter_map(|cookie| match cookie.domain.as_deref().map(str::trim) {
            None | Some("") => Some(cookie.clone()),
            Some(raw) if raw.starts_with('.') => {
                let norm = raw.trim_start_matches('.').to_ascii_lowercase();
                if is_ip {
                    return None;
                }
                if norm.contains('.') && (host_lc == norm || host_lc.ends_with(&format!(".{norm}")))
                {
                    Some(cookie.clone())
                } else {
                    None
                }
            }
            Some(raw) => {
                // No leading dot: CDP / `bladebro state cookies` host-only cookie.
                let norm = raw.to_ascii_lowercase();
                let matches = if is_ip {
                    norm.trim_matches(['[', ']']) == host_lc.trim_matches(['[', ']'])
                } else {
                    norm == host_lc
                };
                if matches {
                    let mut c = cookie.clone();
                    c.domain = None;
                    Some(c)
                } else {
                    None
                }
            }
        })
        .collect()
}

/// Take the rungs a render offers, prove them in isolation, and commit ONLY
/// what holds.
///
/// Both proofs run on a cloned worker snapshot so unproven cookies never
/// pollute the live shared jar or race across concurrent tasks.
///
/// 1. **Cookies**: proved against the canonical landed URL (`final_url`); must
///    answer HTTP 2xx AND pass the generic content contract (`Class::Content`,
///    no wall, no login redirect, no 200 SPA shell).
/// 2. **Contract**: mined from the CDP wire transcript and proved over plain
///    HTTP with the browser's cookies staged on the isolated worker — so
///    cookie-gated SPA APIs (GraphQL / JSON) succeed even when the HTML page
///    itself is an unhydrated shell.
pub async fn run(
    layer: &crate::fetch::layer::LayerFetcher,
    host: &str,
    rendered: &Rendered,
    alpn: Option<&str>,
    proof_timeout: std::time::Duration,
) -> Option<Report> {
    let proof_url = rendered
        .final_url
        .as_deref()
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        .unwrap_or(&rendered.url);
    let proof_host = url::Url::parse(proof_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .unwrap_or_else(|| host.to_ascii_lowercase());
    let identity = match identity_for(layer, &proof_host, alpn) {
        Some(identity) => identity,
        None => {
            return Some(Report {
                host: proof_host,
                identity: String::new(),
                cookies: rendered.cookies.len(),
                cookies_kept: false,
                contract: None,
                note: "no identity to bind the harvest to".into(),
            });
        }
    };
    let scoped_cookies = cookies_for_host(&rendered.cookies, &proof_host);
    let mut report = Report {
        host: proof_host.clone(),
        identity: identity.to_string(),
        cookies: scoped_cookies.len(),
        cookies_kept: false,
        contract: None,
        note: String::new(),
    };
    if !scoped_cookies.is_empty() {
        let proof = layer
            .prove_cookies(
                proof_url,
                &proof_host,
                identity,
                &scoped_cookies,
                proof_timeout,
            )
            .await;
        let clean_wall = matches!(
            crate::detect::walls::detect(proof.status, &proof.headers, &proof.body),
            crate::detect::walls::Verdict::ContentOk
        );
        let not_login = !crate::detect::substance::login_redirect(proof_url, &proof.final_url)
            && !crate::detect::walls::auth_shell(&proof.body);
        report.cookies_kept = proof.ok && clean_wall && not_login;
        if report.cookies_kept {
            layer.learn_cookies(&proof_host, identity, scoped_cookies.clone());
            layer.prefer_identity(&proof_host, identity);
            if !proof_host.eq_ignore_ascii_case(host) {
                layer.prefer_identity(host, identity);
            }
            report.note = format!("{} cookies kept", scoped_cookies.len());
        }
    }
    // Only mine a replay contract when plain HTTP with the harvested cookies
    // did NOT already unlock the real HTML document (#498): when cookies alone
    // pass `Class::Content` + `ContentOk`, keeping the full HTML read avoids
    // replacing real pages with a `# replay <host>` subset and saves a proof hop.
    if !report.cookies_kept
        && let Some(contract) = mine(rendered, identity)
    {
        let summary = describe(&contract);
        let proof = layer
            .prove_contract(proof_url, &contract, &scoped_cookies, proof_timeout)
            .await;
        if proof.ok {
            // If HTML cookie proof failed (e.g. unhydrated SPA shell) yet the
            // mined API contract needed the browser's CSRF/clearance cookies,
            // commit those cookies alongside the contract so replay carries them.
            if proof.sent_cookie && !scoped_cookies.is_empty() {
                layer.learn_cookies(&proof_host, identity, scoped_cookies.clone());
            }
            layer.learn_contract(contract.clone());
            report.contract = Some(contract);
            report.note = format!("contract proven: {summary}");
        } else {
            report.note = format!("contract mined but broke local proof: {summary}");
        }
    }
    if report.note.is_empty() {
        report.note = if rendered.harvest_note.is_empty() {
            "nothing usable to harvest".into()
        } else {
            rendered.harvest_note.clone()
        };
    }
    Some(report)
}

/// One line describing a contract, for the trace and the operator.
pub fn describe(contract: &MinedContract) -> String {
    format!(
        "{} {:?} {} (>= {} items)",
        contract.method, contract.kind, contract.url, contract.min_items
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn line(name: &str) -> String {
        format!("{name}=abc domain=.a.test secure")
    }

    #[test]
    fn a_cookie_list_parses_into_the_state_shape() {
        let text = format!(
            "{}\n_ga=GA1.1.123.456 domain=.a.test\nempty=\n",
            line("cf_clearance")
        );
        let cookies = parse_cookies(&text);
        assert_eq!(cookies.len(), 3);
        assert_eq!(cookies[0].name, "cf_clearance");
        assert_eq!(cookies[0].domain.as_deref(), Some(".a.test"));
        assert!(cookies[0].secure);
        assert_eq!(cookies[1].value, "GA1.1.123.456");
        assert!(!cookies[1].secure);
        assert_eq!(cookies[2].value, "");
    }

    #[test]
    fn a_jar_with_nothing_in_it_parses_to_nothing() {
        assert!(parse_cookies("(no cookies)").is_empty());
        assert!(parse_cookies("").is_empty());
    }

    #[test]
    fn a_value_that_contains_equals_survives() {
        let cookies = parse_cookies("x=a=b=c domain=.a.test");
        assert_eq!(cookies[0].value, "a=b=c");
    }

    #[test]
    fn the_identity_is_read_out_of_the_alpn_witness() {
        let names = donsetch_fetch::identity::names();
        let known = names[0];
        assert_eq!(identity_of(&format!("v5:program:{known}")), Some(known));
        assert_eq!(identity_of("v5:program:-"), None);
        assert_eq!(identity_of("browser:lane0"), None);
    }

    #[test]
    fn a_render_with_no_transcript_mines_nothing() {
        let rendered = Rendered {
            url: "https://a.test/x".into(),
            html: "<html><body><p>hi</p></body></html>".into(),
            nav_url: Some("https://a.test/x".into()),
            final_url: Some("https://a.test/x".into()),
            verified_redirect: false,
            walled: None,
            http_status: None,
            read_chars: 2,
            elapsed: Duration::ZERO,
            pass1_ms: 0,
            pass2_ms: 0,
            reloaded: false,
            lane: 0,
            cold: false,
            transcript: Vec::new(),
            cookies: Vec::new(),
            harvest_note: String::new(),
        };
        assert!(mine(&rendered, "chrome-local").is_none());
        assert!(!has_json(&rendered));
    }

    #[test]
    fn a_contract_is_mined_out_of_a_render_transcript() {
        // The document shows a title the JSON delivered, which is what ties the
        // response to the page the browser produced.
        let body = r#"{"items":[{"name":"Ceramic Mug","url":"https://a.test/p/1"},
                                  {"name":"Blue Mug","url":"https://a.test/p/2"}],
                       "total":2}"#;
        let rendered = Rendered {
            url: "https://a.test/search?q=mug".into(),
            html: "<html><body><ul><li><a href=\"/p/1\">Ceramic Mug</a></li>\
                   <li><a href=\"/p/2\">Blue Mug</a></li></ul></body></html>"
                .into(),
            nav_url: Some("https://a.test/search?q=mug".into()),
            final_url: Some("https://a.test/search?q=mug".into()),
            verified_redirect: false,
            walled: None,
            http_status: None,
            read_chars: 22,
            elapsed: Duration::ZERO,
            pass1_ms: 0,
            pass2_ms: 0,
            reloaded: false,
            lane: 0,
            cold: false,
            transcript: vec![donsetch_fetch::engine::TranscriptEntry {
                method: "GET".into(),
                url: "https://a.test/api/search?q=mug".into(),
                status: 200,
                bytes: body.len(),
                kind: "xhr".into(),
                body: Some(body.into()),
                request_headers: vec![("x-app".into(), "1".into())],
                request_body: None,
            }],
            cookies: Vec::new(),
            harvest_note: String::new(),
        };
        let contract = mine(&rendered, "chrome-local").expect("a contract");
        assert_eq!(contract.identity, "chrome-local");
        assert!(!contract.item_keys.is_empty());
        assert!(describe(&contract).contains("items"));
    }

    #[test]
    fn cookies_for_host_isolates_foreign_hosts_and_preserves_host_only_cdp_cookies() {
        let cookies = vec![
            StoredCookie {
                name: "foreign".into(),
                value: "1".into(),
                domain: Some(".a.example".into()),
                path: Some("/".into()),
                expires_unix: None,
                secure: true,
                http_only: true,
            },
            StoredCookie {
                name: "apex_host_only".into(),
                value: "2".into(),
                domain: Some("b.example".into()),
                path: Some("/".into()),
                expires_unix: None,
                secure: true,
                http_only: false,
            },
            StoredCookie {
                name: "__Host-csrf".into(),
                value: "3".into(),
                domain: Some("www.b.example".into()),
                path: Some("/".into()),
                expires_unix: None,
                secure: true,
                http_only: true,
            },
            StoredCookie {
                name: "shared".into(),
                value: "4".into(),
                domain: Some(".b.example".into()),
                path: Some("/".into()),
                expires_unix: None,
                secure: true,
                http_only: false,
            },
        ];
        let filtered = cookies_for_host(&cookies, "www.b.example");
        let names: Vec<&str> = filtered.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["__Host-csrf", "shared"]);
        assert_eq!(
            filtered[0].domain, None,
            "non-dotted CDP host-only cookie must stay host-only (domain: None)"
        );
        assert_eq!(filtered[1].domain.as_deref(), Some(".b.example"));
    }
}
