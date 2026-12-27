//! The structured error contract for the MCP tool surface:
//! stable `error_code` mapping, `next_action` guidance, the
//! escalation `Trace`, and the human-facing message builders.
//! Every tool error flows through here so codes and actions
//! stay consistent across fetch/search/crawl.

use std::borrow::Cow;

use serde_json::{Value, json};

use super::*;
pub(super) fn friendly_fetch_error(e: &FetchError) -> String {
    match e {
        FetchError::Timeout => "request timed out (the server took too long to respond)".into(),
        FetchError::SlowTransfer(received) => format!(
            "the transfer did not finish in time: {} KB arrived and more was coming (a large file or a slow link)",
            received.div_ceil(1024)
        ),
        FetchError::TooManyRedirects => "too many redirects (the URL loops)".into(),
        FetchError::InvalidUrl(u) => format!("invalid URL: {u}"),
        FetchError::Tls(msg) => {
            // Classified errors (egress interception, cert trust) carry
            // the actionable hint the user needs to fix their network;
            // pass those through verbatim. Raw SSL/BoringSSL internals
            // get flattened into short honest messages.
            if msg.contains("egress path")
                || msg.contains("certificate verification failed")
                || msg.contains("TLS handshake aborted")
                || msg.contains("TLS handshake cut short")
            {
                format!("TLS error: {msg}")
            } else {
                let msg = msg.to_lowercase();
                if msg.contains("certificate") || msg.contains("handshake") {
                    "TLS error: the server's certificate or handshake failed".into()
                } else if msg.contains("reset") || msg.contains("eof") {
                    "connection reset by server".into()
                } else {
                    "TLS connection failed".into()
                }
            }
        }
        FetchError::Io(e) => {
            let msg = e.to_string();
            if msg.contains("refused") {
                "connection refused (the server is not accepting connections)".into()
            } else if msg.contains("timed out") {
                "connection timed out".into()
            } else if msg.contains("not found") || msg.contains("no address") {
                "host not found (DNS lookup failed)".into()
            } else if msg.contains("reset") {
                "connection reset by server".into()
            } else {
                format!("network error: {e}")
            }
        }
        FetchError::Http(msg) => {
            // h1/h2 protocol errors: strip raw parser messages.
            let msg = msg.to_lowercase();
            if msg.contains("eof before headers") {
                "server closed the connection before sending a response".into()
            } else if msg.contains("read_server_hello") {
                "TLS handshake failed (server rejected the connection)".into()
            } else {
                format!("HTTP protocol error: {e}")
            }
        }
        FetchError::ProxyConfig(msg) => format!("proxy configuration error: {msg}"),
        FetchError::Browser(msg) => format!("browser automation error: {msg}"),
        // A name failure is not a policy block: the DNS variants carry
        // the honest message, and the code the agent reads comes from
        // the variant, not from this prose (#248).
        FetchError::Dns(msg) => format!("host could not be resolved (DNS): {msg}"),
        FetchError::DnsTimeout(msg) => {
            format!("DNS lookup timed out: {msg} (transient, a retry may work)")
        }
        FetchError::Ssrf(msg) => format!("blocked: {msg}"),
        // Agent-facing text keeps the key and the message; routed
        // denials do not come through here (`policy_error_value` builds
        // its own text and puts the message in next_action).
        FetchError::Denied { rule, message, .. } => {
            format!("excluded by the operator's local DonSeTch rules `{rule}`: {message}")
        }
        FetchError::NonHttpRedirect(_) => format!("HTTP protocol error: {e}"),
    }
}

/// Map a Verdict + status code to a clean, specific error message.
/// Distinguishes genuine blocks from upstream errors from SPAs.
pub(super) fn verdict_error(verdict: Verdict, status: u16, url: &str) -> String {
    match verdict {
        Verdict::AuthWall => {
            format!("authentication required at {url} (HTTP {status})")
        }
        Verdict::Paywall => format!("paywall: {url} requires payment to view content"),
        // A 2xx "not found" is the page saying so (a soft 404); naming the
        // status alone would read as a contradiction.
        Verdict::SoftNotFound if (200..300).contains(&status) => format!(
            "not found: {url} is a \"page not found\" page (the server answered HTTP {status}, but the page says the content does not exist)"
        ),
        Verdict::SoftNotFound => format!("not found: {url} returned HTTP {status}"),
        Verdict::Empty => format!("empty response: {url} returned HTTP {status} with no content"),
        Verdict::ServerError => format!("server error: {url} returned HTTP {status}"),
        Verdict::Blocked => {
            // 403/429 without challenge markers = upstream block, not a bot wall.
            match status {
                403 => format!("forbidden: {url} returned HTTP 403 (access denied)"),
                429 => format!("rate limited: {url} returned HTTP 429 (too many requests)"),
                503 => format!(
                    "service unavailable: {url} returned HTTP 503 (server overloaded or down)"
                ),
                _ => format!("blocked: {url} returned HTTP {status}"),
            }
        }
        // No vendor named: the page refused this client ("unsupported
        // browser") or challenged it, and nothing identifies whose wall it is.
        Verdict::Challenge(Vendor::Generic) => {
            format!("bot wall: {url} refuses this client or serves a challenge that did not clear")
        }
        Verdict::Challenge(v) => format!("bot wall: {url} is protected by {:?}", v),
        Verdict::ContentOk => format!("unexpected error: {url} (status {status})"),
    }
}

/// The fetch tool's deadline envelope: the call exceeded
/// `deadline_ms`; the folded trace shows what was attempted.
#[allow(clippy::field_reassign_with_default)]
pub(super) fn deadline_error(url: &str) -> Value {
    let mut trace = Trace::default();
    trace.step("clock", "deadline", "hit", 0);
    tool_error_structured(
        format!("fetch: deadline_ms exceeded at {url}"),
        "transient",
        Some(json!({
            "url": url,
            "escalation": trace.value(),
            "next_action": "retry with a higher deadline_ms",
        })),
    )
}

/// Resolve a raw url-or-handle argument to a fetchable http(s)
/// URL. Ok(URL) or Err(error Value).
pub(super) fn search_deadline_error(query: &str) -> Value {
    let mut trace = Trace::default();
    trace.step("search", "engines", "deadline", 0);
    tool_error_structured(
        format!("search: deadline_ms exceeded for \"{query}\""),
        "transient",
        Some(json!({
            "query": query,
            "escalation": trace.value(),
            "next_action": "retry with a higher deadline_ms, or without one (engines have their own timeouts)",
        })),
    )
}

pub(super) fn search_batch_deadline_error(queries: &[String]) -> Value {
    let mut trace = Trace::default();
    trace.step("search", "query-variants", "deadline", 0);
    tool_error_structured(
        format!(
            "search: deadline_ms exceeded while running {} query variants",
            queries.len()
        ),
        "transient",
        Some(json!({
            "queries": queries,
            "escalation": trace.value(),
            "next_action": "retry with a higher deadline_ms, fewer query_variants, or a single query",
        })),
    )
}

pub(super) fn search_error(
    query: &str,
    cause: &str,
    byok: &super::search_tool::ByokFailureState,
    kind: &str,
) -> Value {
    use super::search_tool::{ByokFailureState, byok_failure_source};

    if kind == "permanent" {
        // validate_query rejected the query before any engine or
        // provider was ever contacted : no escalation trace to show,
        // and retrying the same query (or adding an API key) won't
        // help, unlike the exhausted-engines case below.
        return tool_error_structured(
            format!("search: {cause}"),
            "permanent",
            Some(json!({
                "query": query,
                "next_action": "fix the query and search again",
            })),
        );
    }
    let mut trace = Trace::default();
    match byok {
        ByokFailureState::Unconfigured => {
            trace.step("search", "engines", "error", 0);
        }
        ByokFailureState::SkippedExplicitLang => {
            trace.step("search", "engines", "error", 0);
            trace.step("byok", "providers", "skipped", 0);
        }
        ByokFailureState::Failed {
            tried_first: true, ..
        } => {
            trace.step("byok", "providers", "error", 0);
            trace.step("search", "engines", "error", 0);
        }
        ByokFailureState::Failed {
            tried_first: false, ..
        } => {
            trace.step("search", "engines", "error", 0);
            trace.step("byok", "providers", "error", 0);
        }
    }
    let mut hint = String::from(
        "all engines failed : transient in most cases: retry once, then simplify the query",
    );
    match byok {
        ByokFailureState::Unconfigured => {
            hint.push_str(
                "; if repeated, add an API key provider (donsetch keys add) for a fallback path",
            );
        }
        ByokFailureState::SkippedExplicitLang => {
            hint.push_str(
                " (configured BYOK provider was skipped due to explicit lang; omit lang or configure search.searxng_url to use a provider)",
            );
        }
        ByokFailureState::Failed { .. } => {}
    }
    let mut structured = json!({
        "query": query,
        "escalation": trace.value(),
        "next_action": hint,
    });
    if let Some(src) = byok_failure_source(byok) {
        structured["sources"] = json!([src]);
    }
    tool_error_structured(format!("search: {cause}"), "transient", Some(structured))
}

pub(super) fn tool_error(message: impl Into<String>) -> Value {
    tool_error_kind(message, "permanent")
}

/// Like `tool_error` but with an explicit `errorKind` for CLI
/// exit-code mapping. `kind` is one of: "permanent", "transient",
/// "walled". MCP clients ignore the extra field; the CLI uses it
/// to choose exit 1 / 2 / 3.
pub(super) fn tool_error_kind(message: impl Into<String>, kind: &str) -> Value {
    tool_error_structured(message, kind, None)
}

/// Message sniffing reads symptoms, never data : error text quotes
/// the URL we looked at, and the URL's own port (`:42945`), path
/// (`/dns/`), or query (`?timeout=5`) must not be read as the
/// failure. Strips every http(s) URL token before classification.
/// (V24: a Cloudflare wall on port 42945 classified as a rate limit.)
fn without_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let hit = match (rest.find("http://"), rest.find("https://")) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let Some(i) = hit else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..i]);
        out.push(' ');
        let url = &rest[i..];
        let end = url.find(|c: char| c.is_whitespace()).unwrap_or(url.len());
        rest = &url[end..];
    }
}

/// True when `needle` occurs in `text` not embedded in a longer run
/// of ASCII digits : a port (`:42945`) or a duration (`1429ms`) is
/// not an HTTP status.
fn has_standalone_digits(text: &str, needle: &str) -> bool {
    let digit = |c: Option<char>| c.is_some_and(|d| d.is_ascii_digit());
    text.match_indices(needle).any(|(i, _)| {
        !digit(text[..i].chars().next_back()) && !digit(text[i + needle.len()..].chars().next())
    })
}

/// Error with structure: the 50-case report asked for honest
/// machine-readable failure state : status, verdict, url,
/// next_action, and the escalation trace : so an agent can
/// decide its fallback without parsing prose. Human message
/// stays in content[0].text exactly as before.
/// v3 error taxonomy: stable machine-readable codes so agents
/// branch on `code`, not prose. One classifier, every tool.
///
/// | code | meaning |
/// |---|---|
/// | network.dns / network.timeout / network.ratelimit | transport |
/// | browser.transport / browser.timeout | browser automation |
/// | wall.challenge / wall.challenge_unsolved / wall.empty_shell / wall.captcha / wall.paywall / wall.auth | blocked |
/// | content.notfound / content.binary / content.oversize / content.extract / content.incomplete | body |
/// | guard.ssrf | blocked by design |
/// | `policy.denied.<reason>` | excluded by the operator's local DonSeTch rules; `<reason>` is the rule's subcode, or `unspecified`. Always three segments: prefix-match `policy.denied`, never the whole code |
/// | parse.encoding | charset-level failure |
/// | deadline.hit | time budget exhausted |
/// | crawl.seed / crawl.resume / fetch.invalid / search.invalid / crawl.invalid | input errors |
/// | crawl.robots_disallow / crawl.robots_unreachable / crawl.seed_failed | a crawl's seed failed with nothing else to fetch, for a cause with no fetch code of its own |
pub(super) fn error_code(msg: &str, structured: Option<&Value>) -> Cow<'static, str> {
    // A producer that knows its own failure type outranks the text
    // classifier. The guard KNOWS a name it could not resolve is a name
    // problem; recovering that from prose is how a typo, a dead domain or
    // a resolver hiccup came back as a policy block (#248).
    if let Some(code) = structured
        .and_then(|s| s.get("code"))
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())
    {
        return Cow::Owned(code.to_string());
    }
    let m = without_urls(&msg.to_ascii_lowercase());
    let v = structured
        .and_then(|s| s.get("verdict"))
        .and_then(Value::as_str)
        .unwrap_or("");
    Cow::Borrowed(match () {
        // First, ahead of `guard.ssrf` and `network.dns`: a site that
        // stringified a `Denied` (or a batch that joined member texts)
        // still carries the fixed Display text, possibly behind a
        // wrapper prefix, hence `contains`. Next to it may sit the rule
        // key and the operator's message, which must not pick the code.
        // Literal of `crate::rules::policy_code(None)`.
        _ if m.contains("excluded by the operator's local donsetch rules") => {
            "policy.denied.unspecified"
        }
        _ if m.contains("proxy configuration:") || m.starts_with("proxy configuration error:") => {
            "proxy.config"
        }
        _ if m.contains("ssrf")
            || m.contains("private/loopback")
            || m.contains("blocked by design") =>
        {
            "guard.ssrf"
        }
        _ if m.contains("deadline") => "deadline.hit",
        _ if m.contains("cdp timeout:")
            || m.contains("cdp connect: ws handshake timeout")
            || m.contains("devtools ws timeout") =>
        {
            "browser.timeout"
        }
        _ if m.contains("no devtools ws line")
            || m.contains("cdp link closed")
            || m.contains("cdp dropped:")
            || m.contains("cdp send:")
            || m.contains("cdp connect:") =>
        {
            "browser.transport"
        }
        _ if m.contains("dns") => "network.dns",
        _ if m.contains("timeout") || m.contains("timed out") => "network.timeout",
        _ if m.contains("rate limit") || has_standalone_digits(&m, "429") => "network.ratelimit",
        _ if m.contains("binary content") => "content.binary",
        _ if v == "Incomplete" || m.contains("browser document incomplete") => "content.incomplete",
        _ if m.contains("too large") || m.contains("oversize") => "content.oversize",
        _ if m.contains("invalid url") => "fetch.invalid",
        _ if m.contains("bad seed") => "crawl.seed",
        _ if m.contains("resume token") => "crawl.resume",
        _ if m.contains("charset") || m.contains("decode") => "parse.encoding",
        _ if m.contains("anti-bot challenge that did not clear") => "wall.challenge_unsolved",
        _ if m.contains("navigation and login chrome") => "wall.empty_shell",
        _ if m.contains("captcha") => "wall.captcha",
        _ if v == "Empty" || m.starts_with("empty response:") => "content.empty",
        _ if v == "ServerError" || m.starts_with("server error:") => "server.error",
        _ if v.starts_with("Challenge") => "wall.challenge",
        _ if v == "Blocked" => "wall.blocked",
        _ if v == "Paywall" => "wall.paywall",
        _ if v == "AuthWall" || m.contains("authentication required") => "wall.auth",
        _ if v == "SoftNotFound" || m.starts_with("not found:") => "content.notfound",
        _ if m.contains("tls error") && m.contains("certificate verification failed") => {
            "tls.verify"
        }
        _ if m.contains("tls handshake aborted") || m.contains("tls handshake cut short") => {
            "tls.egress"
        }
        _ if m.contains("tls connection failed") || m.contains("tls handshake failed") => {
            "network.tls"
        }
        _ if m.contains("connection reset")
            || m.contains("connection refused")
            || m.contains("network error:") =>
        {
            "network.io"
        }
        _ if m.contains("server closed the connection") || m.contains("http protocol error:") => {
            "network.http"
        }
        _ if m.contains("too many redirects") => "network.redirects",
        _ if m.contains("extraction failed") || m.contains("no content") => "content.extract",
        _ if m.contains("cloak") => "cloak.suspected",
        _ => "content.extract",
    })
}

pub(super) fn tool_error_structured(
    message: impl Into<String>,
    kind: &str,
    mut structured: Option<Value>,
) -> Value {
    let mut text = message.into();
    let code = error_code(&text, structured.as_ref());
    let kind = if matches!(code.as_ref(), "browser.transport" | "browser.timeout") {
        let state = structured.get_or_insert_with(|| json!({}));
        if state["retry_safe"] == false {
            state["next_action"] = json!(
                "inspect the result with a plain fetch without actions; earlier actions may have completed, so do not replay them automatically"
            );
            "permanent"
        } else {
            state["next_action"] = json!(
                "retry the read once; if it repeats, inspect browser diagnostics and available resources"
            );
            "transient"
        }
    } else if code == "proxy.config" {
        let state = structured.get_or_insert_with(|| json!({}));
        state["next_action"] = json!(
            "correct the selected proxy in config or the proxy environment variable, then retry; run donsetch doctor to inspect proxy configuration"
        );
        state["retry_safe"] = json!(false);
        "permanent"
    } else {
        kind
    };
    // Fold next_action from structured into the text for clients
    // (Claude Code, VSCode) that drop text when structuredContent
    // is present. next_action is critical for agent recovery.
    if let Some(ref s) = structured
        && let Some(action) = s.get("next_action").and_then(Value::as_str)
        && !action.is_empty()
    {
        text.push_str(&format!("\n\nNext action: {action}"));
    }
    let mut v = json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false,
        "errorKind": kind,
        "code": code
    });
    {
        let mut s = structured.unwrap_or_else(|| json!({
            "next_action": if kind == "permanent" { "correct the request before retrying" } else { "retry once; if the failure repeats, inspect the reported cause" }
        }));
        if s.get("next_action")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        {
            s["next_action"] = json!(if kind == "permanent" {
                "correct the request before retrying"
            } else {
                "retry once; if the failure repeats, inspect the reported cause"
            });
        }
        // The stable code lives where agents read it (inside
        // structuredContent so it survives the TextOnly [meta] fold,
        // which clones structuredContent). : a
        // classified failure is a RETURNED result, never a throw :
        // `ok:false` is the machine failure flag every consumer and
        // client branches on.
        s["code"] = json!(code);
        s["errorKind"] = json!(kind);
        s["ok"] = json!(false);
        if s.get("url").is_some() {
            s["content_ok"] = json!(false);
            s["read_status"] = json!(if kind == "walled" {
                "walled"
            } else if code == "content.notfound" {
                "notfound"
            } else if code == "content.incomplete" {
                "incomplete"
            } else {
                "error"
            });
            s["content_complete"] = json!(false);
            if code == "content.notfound"
                && let Some(query) = s["url"].as_str().and_then(moved_page_query)
            {
                s["suggested_query"] = json!(query);
            }
        }
        v["structuredContent"] = s;
    }
    v
}

/// The one place a local rule's denial becomes a tool result.
///
/// For `FetchError::Denied` the text is
/// ``excluded by the operator's local DonSeTch rules `<rule>` (<kind phrase>)``, the
/// rule's `kind` is the `errorKind` (top level and in
/// `structuredContent`), and `structuredContent` carries `code`
/// (`policy.denied.<reason>`), `url`, `rule` and the operator's
/// message verbatim as `next_action`, plus `escalation` only when one
/// is passed. Any other error falls back to the generic fetch error
/// (debug builds assert instead).
pub(super) fn policy_error_value(e: &FetchError, url: &str, escalation: Option<Value>) -> Value {
    // Local rules: a change to this contract or its routing sites needs the
    // same change in docs/rules-architecture.md (and docs/rules.md when
    // operators can see it).
    debug_assert!(
        matches!(e, FetchError::Denied { .. }),
        "policy_error_value called with {e:?}"
    );
    let FetchError::Denied {
        rule,
        message,
        kind,
        reason,
        ..
    } = e
    else {
        let mut structured = json!({ "url": url, "code": fetch_error_code(e) });
        if let Some(trace) = escalation {
            structured["escalation"] = trace;
        }
        return tool_error_structured(
            friendly_fetch_error(e),
            fetch_error_kind(e),
            Some(structured),
        );
    };
    let mut structured = json!({
        "code": crate::rules::policy_code(reason.as_deref()),
        "url": url,
        "rule": rule,
        // The operator's text, verbatim: donsetch does not know the
        // escape hatch, so it adds no next_action of its own.
        "next_action": message,
    });
    if let Some(trace) = escalation {
        structured["escalation"] = trace;
    }
    tool_error_structured(
        format!(
            "excluded by the operator's local DonSeTch rules `{rule}` ({})",
            crate::rules::kind_phrase(kind)
        ),
        kind,
        Some(structured),
    )
}

/// Use readable path words to locate a moved page. Never echo credentials,
/// query parameters, fragments, or opaque percent-encoded path segments.
fn moved_page_query(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw).ok()?;
    let host = url.host_str()?;
    let words: Vec<_> = url
        .path_segments()?
        .filter(|part| !part.contains('%'))
        .flat_map(|part| part.split(|c: char| !c.is_alphanumeric()))
        .filter(|word| {
            word.chars().any(char::is_alphabetic)
                && word.len() <= 64
                && !["html", "htm", "php", "aspx", "index"]
                    .iter()
                    .any(|noise| word.eq_ignore_ascii_case(noise))
        })
        .take(12)
        .collect();
    (!words.is_empty()).then(|| format!("site:{host} {}", words.join(" ")))
}

/// : a classified failure is a NORMAL tool
/// result whose envelope carries `ok:false`; nothing raises. Lives on
/// structuredContent so it survives the TextOnly `[meta]` fold. The
/// one predicate every consumer branches on (MCP wire, batch
/// renderers, CLI exit codes).
pub(crate) fn is_failure(result: &Value) -> bool {
    result
        .pointer("/structuredContent/ok")
        .and_then(Value::as_bool)
        == Some(false)
}

/// The tool error for a call whose arguments fall outside the
/// spec, with code `<cli_cmd>.invalid` (`fetch.invalid`, …). `None`
/// when the arguments pass or the spec does not list the tool.
pub(super) fn invalid_args_error(name: &str, args: &Value) -> Option<Value> {
    let tool = crate::spec::TOOLS.iter().find(|t| t.name == name)?;
    let problem = crate::spec::check_args(tool, args).err()?;
    let cmd = tool.cli_cmd;
    Some(tool_error_structured(
        format!("{cmd}: {problem}"),
        "permanent",
        Some(json!({
            "code": format!("{cmd}.invalid"),
            "next_action": "correct the parameter using the current tools/list schema, or omit an optional parameter",
        })),
    ))
}

/// What should the agent DO next, given this failure? One line,
/// actionable, derived from verdict + kind. The report's core
/// ask: "make failures unambiguous."
pub(super) fn next_action_for(verdict: Option<Verdict>, status: u16, kind: &str) -> String {
    match verdict {
        Some(Verdict::AuthWall) => {
            "requires login credentials : no keyless automated path; use an interactive browser with your session".into()
        }
        Some(Verdict::Paywall) => {
            "paid content : no automated path; look for an open preprint/copy via web_search".into()
        }
        Some(Verdict::SoftNotFound) => {
            "verify the URL (typo? deleted page?) : or web_search the page title to find the moved copy".into()
        }
        Some(Verdict::Empty) => {
            "endpoint returned an empty body (no extractable content) : verify the URL or use an endpoint that returns a document".into()
        }
        Some(Verdict::ServerError) => {
            "upstream server error (5xx) : transient origin failure, retry later or check another source".into()
        }
        // A human check is answered before this (it has its own message):
        // here the site refused every client identity tried, or served a
        // challenge none of them cleared.
        Some(Verdict::Challenge(_)) if kind == "walled" => {
            "this site does not serve its content to this client : open it in an interactive browser, or web_search for another copy".into()
        }
        Some(Verdict::Challenge(_)) => {
            "retry later : this challenge may clear on its own".into()
        }
        Some(Verdict::Blocked) => match status {
            429 => "rate limited : wait 30-60s and retry".into(),
            403 => "access denied : retry later or from a different network; this server refuses bots".into(),
            _ => "server rejected the request : retrying later sometimes works".into(),
        },
        _ if kind == "transient" => {
            "network failure : a retry may work; if repeated, check this host from another network or choose another source".into()
        }
        _ if kind == "walled" => {
            "no extractable content behind the wall : use an interactive browser session for this site".into()
        }
        _ if kind == "tls.verify" => {
            "the interception CA is not trusted: export SSL_CERT_FILE pointing at the network's CA bundle and retry (donsetch doctor reports both trust stores)".into()
        }
        _ if kind == "tls.egress" => {
            "the egress path is intercepting HTTPS: export HTTPS_PROXY/HTTP_PROXY to route fetches through the network proxy (env-proxy convention, DONSETCH_NO_ENV_PROXY to disable) and retry".into()
        }
        _ => "check the URL and retry; if repeated, the site may be down or blocking".into(),
    }
}

/// `next_action` for a transport failure of kind `kind`: the
/// `next_action_for` advice, except for a chain refused by the
/// compromised-CA blocklist, which gets advice of its own.
pub(super) fn transport_next_action(e: &FetchError, kind: &str) -> String {
    if let Some(hint) = crate::fetch::layer::proxy_dns_hint(e) {
        return hint.into();
    }
    match e {
        FetchError::SlowTransfer(_) => {
            "the server is sending: retry with a larger deadline_ms (up to 600000) so the transfer can finish".into()
        }
        // Still kind tls.verify, but its advice (trust another CA
        // bundle) is the one thing that must not be done here.
        FetchError::Tls(msg) if crate::error::is_blocked_ca_failure(msg) => {
            "the server's certificate chain uses a CA key known to be compromised: do not retry or change the trust store; choose another source".into()
        }
        _ => next_action_for(None, 0, kind),
    }
}

/// The fetch trace: the ordered record of what DonSeTch tried :
/// route → local fetch → wall handling : with stage, action,
/// outcome and per-step latency. Successes expose it through client-only
/// `_meta`; errors retain actionable state on the model surface.
#[derive(Default)]
pub(super) struct Trace {
    steps: Vec<Value>,
}

tokio::task_local! {
    /// A per-call witness survives cancellation of the fetch future. Ordinary
    /// traces keep their own ordered steps; recursive adapters cannot replace
    /// the evidence already observed by a deadline-bound caller.
    pub(super) static FETCH_TRACE: std::sync::Arc<std::sync::Mutex<Vec<Value>>>;
}

impl Trace {
    pub(super) fn step(&mut self, stage: &str, action: &str, outcome: &str, ms: u128) {
        let step = json!({
            "stage": stage,
            "action": action,
            "outcome": outcome,
            "ms": ms,
        });
        let _ = FETCH_TRACE.try_with(|witness| {
            witness
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(step.clone());
        });
        self.steps.push(step);
    }

    pub(super) fn value(&self) -> Value {
        Value::Array(self.steps.clone())
    }

    /// Did this call already record `stage`/`action`? Used to keep a second,
    /// paid attempt from repeating an answer a browser already produced.
    pub(super) fn ran(&self, stage: &str, action: &str) -> bool {
        self.steps.iter().any(|step| {
            step.get("stage").and_then(Value::as_str) == Some(stage)
                && step.get("action").and_then(Value::as_str) == Some(action)
        })
    }
}

/// Classify a wall verdict into an errorKind for CLI exit codes.
pub(super) fn verdict_kind(v: Verdict, status: u16) -> &'static str {
    match v {
        Verdict::Challenge(_) | Verdict::AuthWall | Verdict::Paywall => "walled",
        Verdict::ServerError => "transient",
        Verdict::Empty => "permanent",
        Verdict::Blocked if status == 429 || (500..=599).contains(&status) => "transient",
        _ => "permanent",
    }
}

/// Classify a network/fetch error into an errorKind.
/// Which failure class a batch-level error collapses to, when a
/// batch carries mixed outcomes. Sibling of the single error codes.
pub(super) fn batch_failure_kind<'a>(kinds: impl Iterator<Item = &'a str>) -> &'static str {
    if kinds.into_iter().all(|k| k == "permanent") {
        "permanent"
    } else {
        "transient"
    }
}

// Execute explicit query variants concurrently and keep every result set
// separate. Grouped evidence lets the calling model compare formulations
// while each query retains DonSeTch's established ranking semantics.

pub(super) fn fetch_error_kind(e: &FetchError) -> &'static str {
    match e {
        // A resolver that did not answer is as retryable as a connect
        // that did not: the same name can resolve a second later. A name
        // that does not exist (Dns) stays permanent, like an Ssrf block.
        FetchError::Timeout
        | FetchError::SlowTransfer(_)
        | FetchError::Io(_)
        | FetchError::DnsTimeout(_) => "transient",
        // Match on the classifier's own leading sentences, never on
        // hint text : "SSL_CERT_FILE" appears in BOTH hints, and
        // with it in the verify arm (checked first) every egress
        // failure classified as tls.verify; the egress arm was dead.
        FetchError::Tls(msg)
            if msg.starts_with("TLS handshake aborted")
                || msg.starts_with("TLS handshake cut short") =>
        {
            "tls.egress"
        }
        FetchError::Tls(msg) if crate::error::is_cert_verify_failure(msg) => "tls.verify",
        FetchError::Tls(msg)
            if {
                let low = msg.to_ascii_lowercase();
                low.contains("eof") || low.contains("reset") || low.contains("broken pipe")
            } =>
        {
            "transient"
        }
        FetchError::Http(msg)
            if {
                let low = msg.to_ascii_lowercase();
                low.contains("eof")
                    || low.contains("closed")
                    || low.contains("reset")
                    || low.contains("broken pipe")
                    || low.contains("stream")
            } =>
        {
            "transient"
        }
        // The operator chose the kind; the default below would silently
        // turn a `walled` rule into `permanent`.
        FetchError::Denied { kind, .. } => kind,
        _ => "permanent",
    }
}

/// Wire-level evidence for the per-host repeated-failure advice
/// (`recent_network_failures`). The retryable kinds qualify outright;
/// the `Http` protocol variant is the pipe itself dying mid-exchange
/// (headers never arrived, message truncated), the same story for the
/// caller. Policy (`Ssrf`, `Denied`, `InvalidUrl`), name (`Dns`) and site
/// (`TooManyRedirects`) failures never count: the wire delivered an
/// answer, the answer was "no".
pub(super) fn transport_failure_evidence(e: &FetchError) -> bool {
    // A slow transfer reached the server and kept receiving: the route works.
    !matches!(e, FetchError::SlowTransfer(_))
        && (fetch_error_kind(e) == "transient" || matches!(e, FetchError::Http(_)))
}

/// The stable machine code for a transport failure, taken from the
/// error's own variant instead of its prose. `None` means the variant
/// carries no code of its own and the text classifier decides. A
/// `Denied` yields its runtime `policy.denied.<reason>` code, the only
/// owned value; every other code is a borrowed literal.
///
/// This exists because prose-matching is a trap (#248): the guard's DNS
/// messages ended in "fail-closed SSRF guard", so a host that does not
/// exist came back as `guard.ssrf`, and an agent branching on that code
/// concluded the target was forbidden by policy.
pub(super) fn fetch_error_code(e: &FetchError) -> Option<Cow<'static, str>> {
    match e {
        // A name that does not resolve and a resolver that does not
        // answer are both name failures; the KIND carries the retry
        // signal (DnsTimeout is transient).
        FetchError::Dns(_) | FetchError::DnsTimeout(_) => Some(Cow::Borrowed("network.dns")),
        FetchError::Ssrf(_) => Some(Cow::Borrowed("guard.ssrf")),
        FetchError::Timeout | FetchError::SlowTransfer(_) => Some(Cow::Borrowed("network.timeout")),
        FetchError::ProxyConfig(_) => Some(Cow::Borrowed("proxy.config")),
        FetchError::TooManyRedirects => Some(Cow::Borrowed("network.redirects")),
        FetchError::InvalidUrl(_) => Some(Cow::Borrowed("fetch.invalid")),
        FetchError::Tls(msg)
            if msg.starts_with("TLS handshake aborted")
                || msg.starts_with("TLS handshake cut short") =>
        {
            Some(Cow::Borrowed("tls.egress"))
        }
        FetchError::Tls(msg) if crate::error::is_cert_verify_failure(msg) => {
            Some(Cow::Borrowed("tls.verify"))
        }
        FetchError::Tls(_) => Some(Cow::Borrowed("network.tls")),
        FetchError::Io(_) => Some(Cow::Borrowed("network.io")),
        FetchError::Http(_) => Some(Cow::Borrowed("network.http")),
        FetchError::Browser(_) => Some(Cow::Borrowed("browser.error")),
        FetchError::Denied { reason, .. } => {
            Some(Cow::Owned(crate::rules::policy_code(reason.as_deref())))
        }
        FetchError::NonHttpRedirect(_) => None,
    }
}

/// Machine class for a transport-level fetch failure, recorded in
/// the result state so callers can distinguish site failures from network
/// failures. Mirrors friendly_fetch_error; the strings are API surface.
pub(super) fn transport_class(e: &FetchError) -> &'static str {
    match e {
        FetchError::Timeout | FetchError::SlowTransfer(_) => "timeout",
        FetchError::TooManyRedirects => "too_many_redirects",
        FetchError::Dns(_) => "dns",
        FetchError::DnsTimeout(_) => "dns_timeout",
        FetchError::Ssrf(_) => "ssrf",
        FetchError::InvalidUrl(_) => "invalid_url",
        FetchError::Browser(_) => "browser",
        FetchError::Http(_) | FetchError::NonHttpRedirect(_) => "protocol",
        FetchError::ProxyConfig(_) => "configuration",
        // Not a transport class: no transport failed, a local rule
        // refused the URL before any request.
        FetchError::Denied { .. } => "policy",
        FetchError::Tls(msg) => {
            let m = msg.to_lowercase();
            if m.contains("reset") || m.contains("eof") {
                "reset"
            } else {
                "tls"
            }
        }
        FetchError::Io(err) => {
            let m = err.to_string().to_lowercase();
            if m.contains("refused") {
                "refused"
            } else if m.contains("timed out") {
                "timeout"
            } else if m.contains("not found") || m.contains("no address") || m.contains("not known")
            {
                // getaddrinfo: "Name or service not known" (Linux),
                // "nodename nor servname provided, or not known" (macOS).
                "dns"
            } else if m.contains("reset") {
                "reset"
            } else {
                "network"
            }
        }
    }
}
#[cfg(test)]
mod stitch_tests {
    use super::*;

    // fetch_error_kind's tls.verify arm matched on "SSL_CERT_FILE" :
    // text that also appears in the egress hint appended to every
    // aborted/cut-short handshake message, so ALL egress failures
    // classified as tls.verify and the tls.egress arm was dead code
    // (wrong next_action: "export SSL_CERT_FILE" instead of the
    // proxy-routing hint the interception fix exists to give).
    // Classify against the REAL classifier output, not hand-written
    // strings, so the two files cannot drift apart again.
    #[test]
    pub(super) fn tls_error_kinds_match_the_real_classifier_output() {
        #[derive(Debug)]
        struct E(&'static str);
        impl std::fmt::Display for E {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.0)
            }
        }
        impl std::error::Error for E {}
        let classified =
            |raw: &'static str| FetchError::Tls(crate::error::classify_handshake_error(&E(raw)));
        // Middlebox kills the handshake: reset / early EOF.
        assert_eq!(
            fetch_error_kind(&classified("connection reset by peer")),
            "tls.egress"
        );
        assert_eq!(
            fetch_error_kind(&classified("unexpected EOF during handshake")),
            "tls.egress"
        );
        // Re-signed cert from an untrusted interception CA.
        assert_eq!(
            fetch_error_kind(&classified("certificate verify failed: unknown ca")),
            "tls.verify"
        );
        // Unclassified boring text stays permanent.
        assert_eq!(
            fetch_error_kind(&classified("some exotic library error")),
            "permanent"
        );
    }

    // A blocklist refusal is a verify failure on every surface (kind,
    // code, message passed through) but never gets the tls.verify
    // advice to trust another bundle.
    #[test]
    fn blocked_ca_failure_keeps_tls_verify_but_not_its_advice() {
        let blocked = FetchError::Tls(crate::error::BLOCKED_CA_FAILURE.into());
        assert_eq!(fetch_error_kind(&blocked), "tls.verify");
        let message = friendly_fetch_error(&blocked);
        assert!(
            message.contains("publicly known to be compromised"),
            "{message}"
        );
        assert_eq!(error_code(&message, None).as_ref(), "tls.verify");
        let advice = transport_next_action(&blocked, "tls.verify");
        assert!(advice.contains("compromised"), "{advice}");
        assert!(!advice.contains("export SSL_CERT_FILE"), "{advice}");

        let untrusted = FetchError::Tls(crate::error::classify_handshake_error(
            &std::io::Error::other("certificate verify failed: unknown ca"),
        ));
        assert_eq!(
            transport_next_action(&untrusted, "tls.verify"),
            next_action_for(None, 0, "tls.verify")
        );
    }

    // The repeated-failure advice counts wire evidence, not only the
    // retryable kinds: a connection that dies mid-exchange is `Http`
    // (the live broken-wire fixture), while policy and name failures
    // are answers from the wire, not evidence about it (#248 family).
    #[test]
    pub(super) fn wire_failures_feed_the_repeated_failure_advice() {
        assert!(transport_failure_evidence(&FetchError::Http(
            "eof before headers".into()
        )));
        assert!(transport_failure_evidence(&FetchError::Timeout));
        assert!(transport_failure_evidence(&FetchError::DnsTimeout(
            "the resolver did not answer".into()
        )));
        assert!(transport_failure_evidence(&FetchError::Io(
            std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset by peer")
        )));
        assert!(!transport_failure_evidence(&FetchError::Ssrf(
            "10.0.0.1 is a private/loopback address".into()
        )));
        assert!(!transport_failure_evidence(&FetchError::Dns(
            "no such host".into()
        )));
        assert!(!transport_failure_evidence(&FetchError::InvalidUrl(
            "not a url".into()
        )));
        assert!(!transport_failure_evidence(&FetchError::TooManyRedirects));
    }

    #[test]
    fn stealth_v3_invalid_proxy_is_configuration_not_network_evidence() {
        // Nextest owns the process-global configuration for this test.
        let directory =
            std::env::temp_dir().join(format!("donsetch-proxy-errors-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let config = directory.join("config.toml");
        std::fs::write(&config, "[proxy]\nfrom_environment=true\n").unwrap();
        unsafe {
            std::env::set_var("DONSETCH_CONFIG", config);
            std::env::remove_var("DONSETCH_NO_ENV_PROXY");
            std::env::set_var(
                "HTTP_PROXY",
                "socks4://alice:private-token@broken.invalid:1080",
            );
            std::env::set_var("NO_PROXY", "");
            std::env::remove_var("no_proxy");
        }
        let error = crate::egress::proxy::from_env_for("http://example.com/").unwrap_err();
        assert!(
            !transport_failure_evidence(&error),
            "a configuration error must not teach a network failure"
        );
        assert_eq!(fetch_error_code(&error).as_deref(), Some("proxy.config"));
        let response = tool_error_structured(
            friendly_fetch_error(&error),
            fetch_error_kind(&error),
            Some(json!({"url":"http://example.com/", "code":fetch_error_code(&error)})),
        );
        assert_eq!(response["errorKind"], "permanent");
        assert_eq!(response["structuredContent"]["code"], "proxy.config");
        assert_eq!(response["structuredContent"]["retry_safe"], false);
        let action = response["structuredContent"]["next_action"]
            .as_str()
            .unwrap();
        assert!(
            action.contains("proxy") && action.contains("config"),
            "{action}"
        );
        assert!(
            !response.to_string().contains("private-token")
                && !response.to_string().contains("alice")
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    // search_error used to hardcode errorKind: "transient" for every
    // failure, including validate_query rejections (empty/oversized
    // query) that never contact an engine -- contradicting its own
    // caller's comment ("a bad query is a permanent-shaped failure")
    // and, via exit_code_of in cli/tool.rs, handing scripts the wrong
    // exit code for a non-retryable input error.
    #[test]
    pub(super) fn search_error_permanent_has_no_false_escalation_trace() {
        use super::super::search_tool::ByokFailureState;
        let v = search_error(
            "",
            "empty query : pass a non-empty query string",
            &ByokFailureState::Unconfigured,
            "permanent",
        );
        assert_eq!(v["errorKind"], "permanent");
        assert!(
            v["structuredContent"].get("escalation").is_none(),
            "a validation failure never contacted an engine: no escalation trace to show"
        );
    }

    #[test]
    pub(super) fn search_error_transient_keeps_engine_escalation_trace() {
        use super::super::search_tool::ByokFailureState;
        let v = search_error(
            "q",
            "all engines timed out",
            &ByokFailureState::Unconfigured,
            "transient",
        );
        assert_eq!(v["errorKind"], "transient");
        assert!(v["structuredContent"].get("escalation").is_some());
    }

    #[test]
    pub(super) fn batch_failure_kind_permanent_only_when_every_variant_is() {
        assert_eq!(
            batch_failure_kind(["permanent", "permanent"].into_iter()),
            "permanent"
        );
        assert_eq!(batch_failure_kind(["permanent"].into_iter()), "permanent");
    }

    #[test]
    pub(super) fn batch_failure_kind_transient_if_any_variant_is() {
        // One transient variant means a retry could still succeed :
        // the batch as a whole should be reported retryable.
        assert_eq!(
            batch_failure_kind(["permanent", "transient"].into_iter()),
            "transient"
        );
        assert_eq!(
            batch_failure_kind(["transient", "transient"].into_iter()),
            "transient"
        );
    }

    #[test]
    pub(super) fn rel_next_found_and_resolved() {
        let html = r#"<html><head>
            <link rel="prev" href="/p1">
            <link rel="next chapter" href="/p3?page=2">
        </head><body></body></html>"#;
        // "/p3" is root-absolute: joins against the origin.
        assert_eq!(
            find_rel_next(html, "https://example.com/story/p2"),
            Some("https://example.com/p3?page=2".to_string())
        );
    }

    #[test]
    pub(super) fn anchor_rel_next_works() {
        let html = r#"<a rel="next" href="page-3.html">Next</a>"#;
        assert_eq!(
            find_rel_next(html, "https://example.com/book/page-2.html"),
            Some("https://example.com/book/page-3.html".to_string())
        );
    }

    #[test]
    pub(super) fn no_next_is_none() {
        assert!(find_rel_next("<html></html>", "https://example.com/").is_none());
    }
}
#[cfg(test)]
mod error_code_tests {
    #[test]
    fn a_wall_no_vendor_names_is_not_called_a_captcha() {
        use super::*;
        // Teams answers every identity with an "unsupported browser" page:
        // a refusal, not a human check, and no vendor's.
        let v = Verdict::Challenge(Vendor::Generic);
        let msg = verdict_error(v, 200, "https://teams.microsoft.com/v2/");
        assert!(!msg.contains("Generic"), "{msg}");
        assert!(msg.starts_with("bot wall: "), "{msg}");
        let next = next_action_for(Some(v), 200, verdict_kind(v, 200));
        assert!(!next.contains("captcha"), "{next}");
        // A named vendor is still named.
        let named = verdict_error(
            Verdict::Challenge(Vendor::Cloudflare),
            403,
            "https://a.test/",
        );
        assert!(named.contains("Cloudflare"), "{named}");
    }

    #[test]
    fn report_audit_all_errors_supply_machine_state_and_next_action() {
        let raw = tool_error("invalid URL: not-a-url");
        assert_eq!(raw["isError"], false);
        assert_eq!(raw["structuredContent"]["ok"], false);
        assert_eq!(raw["structuredContent"]["code"], "fetch.invalid");
        assert!(
            !raw["structuredContent"]["next_action"]
                .as_str()
                .unwrap()
                .is_empty()
        );
        let auth = tool_error("authentication required at https://example.com (HTTP 200)");
        assert_eq!(auth["structuredContent"]["code"], "wall.auth");
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn stealth_v3_incomplete_document_is_retryable_without_invented_notfound() {
        let result = tool_error_structured(
            "browser document incomplete: content did not settle",
            "transient",
            Some(json!({"url":"https://owned.test/empty", "status":200,
                "verdict":"Incomplete"})),
        );
        assert_eq!(result["isError"], false);
        assert_eq!(result["structuredContent"]["ok"], false);
        assert_eq!(result["errorKind"], "transient");
        assert_eq!(result["code"], "content.incomplete");
        let state = &result["structuredContent"];
        assert_eq!(state["read_status"], "incomplete");
        assert_eq!(state["status"], 200);
        assert_eq!(state["content_ok"], false);
        assert_eq!(state["content_complete"], false);
        assert!(state.get("suggested_query").is_none());
        assert!(!state["next_action"].as_str().unwrap().is_empty());
        assert_eq!(error_code("not found: /missing", None), "content.notfound");
        assert_eq!(
            error_code("walled", Some(&json!({"verdict":"Challenge"}))),
            "wall.challenge"
        );
    }

    #[test]
    fn stealth_v3_browser_transport_failure_is_not_content_or_previous_http_wall() {
        for (message, expected) in [
            (
                "browser navigation error: ghost: cdp link closed while reading browser DOM: transport=websocket protocol error, browser=signal: 5 (SIGTRAP), generation=4",
                "browser.transport",
            ),
            (
                "browser navigation error: ghost: cdp dropped: Page.navigate (websocket eof)",
                "browser.transport",
            ),
            (
                "browser automation error: ghost: cdp send: Connection reset",
                "browser.transport",
            ),
            (
                "browser navigation error: ghost: cdp timeout: Page.navigate",
                "browser.timeout",
            ),
            (
                "browser launch failed: ghost: cdp connect: IO error: Connection refused",
                "browser.transport",
            ),
            (
                "browser launch failed: ghost: cdp connect: ws handshake timeout",
                "browser.timeout",
            ),
            (
                "web_screenshot: no browser: ghost: devtools ws timeout (browser said nothing)",
                "browser.timeout",
            ),
            (
                "browser launch failed: ghost: no devtools ws line (browser exited)",
                "browser.transport",
            ),
        ] {
            let result = tool_error_structured(
                message,
                "permanent",
                Some(
                    json!({"url":"https://owned.test/", "status":null, "verdict":"Challenge(Cloudflare)", "next_action":"check the URL; the site may be blocking"}),
                ),
            );
            assert_eq!(result["code"], expected, "{message}");
            assert_eq!(result["structuredContent"]["code"], expected);
            assert_eq!(result["structuredContent"]["read_status"], "error");
            assert_eq!(result["structuredContent"]["content_ok"], false);
            assert_eq!(result["errorKind"], "transient");
            let action = result["structuredContent"]["next_action"].as_str().unwrap();
            assert!(action.contains("browser"), "{action}");
            let text = result["content"][0]["text"].as_str().unwrap();
            assert!(text.contains(action));
            assert!(!text.contains("site may be blocking"));
        }
        assert_eq!(
            error_code("interactive captcha requires a human", None),
            "wall.captcha"
        );
        assert_eq!(
            error_code("SSRF guard: private/loopback", None),
            "guard.ssrf"
        );
        let action_failure = tool_error_structured(
            "actions[0] failed: ghost: cdp link closed",
            "transient",
            Some(json!({"url":"https://owned.test/", "retry_safe":false})),
        );
        assert_eq!(action_failure["errorKind"], "permanent");
        assert_eq!(action_failure["structuredContent"]["retry_safe"], false);
        assert!(
            action_failure["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("do not replay")
        );
    }

    #[test]
    pub(super) fn codes_are_stable() {
        assert_eq!(
            error_code(
                "blocked: 10.0.0.1 is a private/loopback address : SSRF guard",
                None
            ),
            "guard.ssrf"
        );
        assert_eq!(
            error_code("deadline: exceeded 2000ms", None),
            "deadline.hit"
        );
        assert_eq!(error_code("dns: resolve failed", None), "network.dns");
        assert_eq!(
            error_code("walled", Some(&json!({"verdict": "Challenge"}))),
            "wall.challenge"
        );
        assert_eq!(
            error_code("walled", Some(&json!({"verdict": "Paywall"}))),
            "wall.paywall"
        );
        assert_eq!(
            error_code("binary content: image/png", None),
            "content.binary"
        );
        assert_eq!(error_code("crawl: bad seed URL", None), "crawl.seed");
        assert_eq!(
            error_code("crawl: resume token expired", None),
            "crawl.resume"
        );
        assert_eq!(error_code("fetch: invalid URL", None), "fetch.invalid");
    }

    // V24: sniffing reads symptoms, never data : a wall error quoting
    // its URL made the classifier read a rate limit out of the wall's
    // own PORT (live case: the V03 fixture server answered on 42945).
    #[test]
    pub(super) fn a_url_port_is_not_a_rate_limit() {
        let wall = json!({"verdict": "Challenge(Cloudflare)", "status": 403});
        assert_eq!(
            error_code(
                "bot wall: http://127.0.0.1:42945/wall is protected by Cloudflare",
                Some(&wall)
            ),
            "wall.challenge"
        );
        // A status that is not glued to other digits still classifies.
        assert_eq!(
            error_code("server answered HTTP 429", None),
            "network.ratelimit"
        );
        assert_eq!(
            error_code("rate limited: too many requests", None),
            "network.ratelimit"
        );
    }

    #[test]
    pub(super) fn url_words_are_not_failure_signal() {
        let wall = json!({"verdict": "Challenge(Cloudflare)", "status": 403});
        assert_eq!(
            error_code(
                "bot wall: https://dns.example.com/x is protected by Cloudflare",
                Some(&wall)
            ),
            "wall.challenge"
        );
        assert_eq!(
            error_code(
                "blocked: https://x.example/retry?timeout=5 returned a wall",
                Some(&wall)
            ),
            "wall.challenge"
        );
        // Genuine transport prose still classifies.
        assert_eq!(
            error_code("dns error: failed to lookup address information", None),
            "network.dns"
        );
        assert_eq!(
            error_code("request timed out after 30s", None),
            "network.timeout"
        );
    }

    #[test]
    pub(super) fn off_list_enum_args_are_a_tool_error() {
        let args = json!({ "url": "https://example.com", "tier": "3" });
        let v = invalid_args_error("web_fetch", &args).expect("tier must be refused");
        assert_eq!(v["isError"], false);
        assert_eq!(v["structuredContent"]["ok"], false);
        assert_eq!(v["errorKind"], "permanent");
        assert_eq!(v["code"], "fetch.invalid");
        assert_eq!(v["structuredContent"]["code"], "fetch.invalid");
        let text = v["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("fetch: tier was removed"), "{text}");
        assert!(text.contains("Next action:"), "{text}");

        let args = json!({ "url": "https://example.com", "mode": "asdf" });
        let v = invalid_args_error("web_fetch", &args).expect("mode=asdf must be refused");
        assert_eq!(v["code"], "fetch.invalid");
        let args = json!({ "query": "q", "intent": "asdf" });
        let v = invalid_args_error("web_search", &args).expect("intent=asdf must be refused");
        assert_eq!(v["code"], "search.invalid");
        let args = json!({ "url": "https://example.com", "mode": "asdf" });
        let v = invalid_args_error("web_crawl", &args).expect("mode=asdf must be refused");
        assert_eq!(v["code"], "crawl.invalid");
    }

    #[test]
    fn v47_failures_are_returned_envelopes_not_thrown() {
        let v = tool_error_structured(
            "fetch: deadline_ms exceeded at https://owned.test/",
            "transient",
            Some(json!({"url": "https://owned.test/", "code": "deadline.hit"})),
        );
        // Returned, never thrown: the wire shape stays a normal
        // result; the envelope is the failure channel.
        assert_eq!(v["isError"], false);
        assert_eq!(v["structuredContent"]["ok"], false);
        assert_eq!(v["structuredContent"]["code"], "deadline.hit");
        assert_eq!(v["structuredContent"]["errorKind"], "transient");
        assert!(is_failure(&v));
        let ok = json!({"content": [{"type": "text", "text": "page"}], "structuredContent": {"ok": true}});
        assert!(!is_failure(&ok));
        // A success envelope without the field is not a failure either.
        let bare = json!({"content": [{"type": "text", "text": "x"}]});
        assert!(!is_failure(&bare));
    }

    #[test]
    pub(super) fn listed_enum_args_and_unknown_tools_pass_through() {
        let args = json!({ "query": "x", "intent": "web" });
        assert!(invalid_args_error("web_search", &args).is_none());
        assert!(
            invalid_args_error("web_fetch", &json!({ "url": "https://example.com" })).is_none()
        );
        // An unknown tool is the dispatcher's protocol error, not this one.
        assert!(invalid_args_error("web_nope", &json!({ "tier": "3" })).is_none());
    }

    // #248: a host that does not resolve is a NAME failure, and a
    // resolver that does not answer is retryable. Both used to reach the
    // agent as `guard.ssrf` (which reads as "forbidden by policy") and
    // `permanent`, so a name that would resolve on the next try was not
    // retried. The guard's own error variant now sets the code, and the
    // classifier reads that code instead of matching prose.
    #[tokio::test]
    #[ignore = "network: needs a resolver that answers NXDOMAIN"]
    pub(super) async fn a_host_that_does_not_resolve_is_not_a_policy_block() {
        let err =
            crate::fetch::guards::ensure_url_safe("https://no-such-host-for-donsetch.invalid/")
                .await
                .unwrap_err();
        let v = tool_error_structured(
            friendly_fetch_error(&err),
            fetch_error_kind(&err),
            Some(json!({
                "code": fetch_error_code(&err),
                "fetch_error": transport_class(&err),
            })),
        );
        assert_eq!(v["code"], "network.dns", "got {v}");
        assert_eq!(v["errorKind"], "permanent");
        assert_eq!(v["structuredContent"]["fetch_error"], json!("dns"));
        assert!(
            !v["content"][0]["text"].as_str().unwrap().contains("SSRF"),
            "the message must not read as a policy block: {v}"
        );
    }

    // The same classification, offline: a name failure is permanent, a network
    // failure, and never a policy block (#248). The live twin above proves the guard
    // raises it; this pins what the agent is told, on a box whose resolver answers
    // NXDOMAIN and on one whose resolver drops the query.
    #[test]
    pub(super) fn a_dns_name_failure_is_permanent_and_not_a_policy_block() {
        let err = crate::error::FetchError::Dns("no such host: no-such-host.invalid".into());
        let v = tool_error_structured(
            friendly_fetch_error(&err),
            fetch_error_kind(&err),
            Some(json!({
                "code": fetch_error_code(&err),
                "fetch_error": transport_class(&err),
            })),
        );
        assert_eq!(v["code"], "network.dns", "got {v}");
        assert_eq!(v["errorKind"], "permanent", "got {v}");
        assert_eq!(v["structuredContent"]["fetch_error"], json!("dns"));
        assert!(
            !v["content"][0]["text"].as_str().unwrap().contains("SSRF"),
            "the message must not read as a policy block: {v}"
        );
    }
    #[test]
    pub(super) fn a_resolver_timeout_is_transient() {
        let err = FetchError::DnsTimeout("the resolver did not answer within 5s".into());
        let v = tool_error_structured(
            friendly_fetch_error(&err),
            fetch_error_kind(&err),
            Some(json!({ "code": fetch_error_code(&err) })),
        );
        assert_eq!(v["code"], "network.dns");
        assert_eq!(v["errorKind"], "transient", "a retry can work: {v}");
        assert_eq!(transport_class(&err), "dns_timeout");
    }

    // The SSRF block keeps its code: this is the case `guard.ssrf` is for.
    #[test]
    pub(super) fn a_private_address_is_still_a_policy_block() {
        let err = FetchError::Ssrf("10.0.0.1 is a private/loopback address : SSRF guard".into());
        let v = tool_error_structured(
            friendly_fetch_error(&err),
            fetch_error_kind(&err),
            Some(json!({ "code": fetch_error_code(&err) })),
        );
        assert_eq!(v["code"], "guard.ssrf");
        assert_eq!(v["errorKind"], "permanent");
        assert_eq!(transport_class(&err), "ssrf");
    }

    // The text classifier is the fallback for every error that carries no
    // code of its own, so both paths must read the same failure the same
    // way: a DNS failure is network.dns, a policy block is guard.ssrf.
    #[test]
    pub(super) fn the_text_fallback_agrees_with_the_typed_code() {
        let dns = FetchError::Dns("could not resolve x.invalid: no such host".into());
        assert_eq!(
            error_code(&friendly_fetch_error(&dns), None).as_ref(),
            "network.dns"
        );
        let ssrf = FetchError::Ssrf("10.0.0.1 is a private/loopback address : SSRF guard".into());
        assert_eq!(
            error_code(&friendly_fetch_error(&ssrf), None).as_ref(),
            "guard.ssrf"
        );
    }

    // #282: the two content-quality failures keep their own codes so
    // an agent can tell "the page is a shell/login wall" from "the
    // challenge never cleared".
    #[test]
    pub(super) fn content_quality_walls_get_distinct_codes() {
        assert_eq!(
            error_code(
                "blocked at https://x : the page is an anti-bot challenge that did not clear (the extracted text is the interstitial, not content)",
                None
            )
            .as_ref(),
            "wall.challenge_unsolved"
        );
        assert_eq!(
            error_code(
                "blocked at https://x : the page rendered only navigation and login chrome (an empty shell or a login wall), no content",
                None
            )
            .as_ref(),
            "wall.empty_shell"
        );
    }
}

#[cfg(test)]
mod v471_tests {
    use super::*;
    #[test]
    fn v471_dead_page_suggests_topic_without_url_secrets() {
        let url = "https://docs.example.com/guides/rust-async.html?token=secret#private";
        let result = tool_error_structured(
            format!("not found: {url} returned HTTP 404"),
            "permanent",
            Some(json!({"url":url})),
        );
        let query = result["structuredContent"]["suggested_query"]
            .as_str()
            .expect("useful topic query");
        assert_eq!(query, "site:docs.example.com guides rust async");
        assert!(!query.contains("secret") && !query.contains("private"));
    }
}

#[cfg(test)]
mod boundary_tests {
    use super::*;
    #[test]
    fn v471_argument_types_and_unknown_keys_are_rejected() {
        for args in [
            json!([]),
            json!({"deadline_ms":"500"}),
            json!({"deadline_ms":-1}),
            json!({"focus":true}),
            json!({"toc":"false"}),
            json!({"url":[1]}),
            json!({"actions":{}}),
            json!({"archive":"only"}),
            json!({"url":vec!["https://example.com";13]}),
        ] {
            let result = invalid_args_error("web_fetch", &args)
                .expect("invalid arguments must not silently use defaults");
            assert_eq!(result["structuredContent"]["code"], "fetch.invalid");
            assert_eq!(result["structuredContent"]["ok"], false);
        }
        assert!(
            invalid_args_error(
                "web_fetch",
                &json!({"url":"https://example.com","deadline_ms":500,"toc":false,"focus":null})
            )
            .is_none()
        );
    }
    #[test]
    fn v471_topic_hint_is_absent_for_roots_and_opaque_paths() {
        for url in [
            "https://example.com/?token=secret",
            "https://example.com/index.html",
            "https://user:secret@example.com/INDEX.HTML?token=secret#private",
            "https://example.com/%E6%97%A5?token=secret",
        ] {
            assert_eq!(moved_page_query(url), None);
        }
    }
}

#[cfg(test)]
mod policy_tests {
    use super::*;

    const MESSAGE: &str = "use BladeBrowser for this site (a real browser at human pace), or ask the human operator to download the file";

    fn denied(rule: &str, message: &str, kind: &'static str, reason: Option<&str>) -> FetchError {
        FetchError::Denied {
            rule: rule.into(),
            message: message.into(),
            kind,
            reason: reason.map(Into::into),
            url: format!("https://{rule}/"),
        }
    }

    #[test]
    fn a_policy_error_carries_the_rule_and_the_operator_message() {
        let url = "https://www.banned.example/publication/123_Example";
        let e = denied("banned.example", MESSAGE, "walled", Some("ip_ban"));
        let v = policy_error_value(&e, url, None);
        assert_eq!(v["isError"], false);
        assert_eq!(v["code"], "policy.denied.ip_ban");
        assert_eq!(v["errorKind"], "walled");
        let s = &v["structuredContent"];
        assert_eq!(s["ok"], false);
        assert_eq!(s["code"], "policy.denied.ip_ban");
        assert_eq!(s["errorKind"], "walled");
        assert_eq!(s["url"], url);
        assert_eq!(s["rule"], "banned.example");
        assert_eq!(s["next_action"], MESSAGE);
        assert_eq!(s["read_status"], "walled");
        assert_eq!(s["content_ok"], false);
        assert!(s.get("escalation").is_none(), "no trace was passed: {v}");
        assert!(
            s.get("kind").is_none(),
            "the kind travels as errorKind only: {v}"
        );
        // The CLI exit code reads errorKind once ok:false marks a failure.
        assert!(is_failure(&v));
        let text = v["content"][0]["text"].as_str().unwrap();
        assert_eq!(
            text,
            format!(
                "excluded by the operator's local DonSeTch rules `banned.example` (another source may have this content)\n\nNext action: {MESSAGE}"
            )
        );
    }

    #[test]
    fn a_permanent_rule_without_a_reason_keeps_its_kind_and_the_trace() {
        let url = "https://intranet.example/x";
        let e = denied(
            "intranet.example",
            "do not fetch this host",
            "permanent",
            None,
        );
        let trace = json!([{"stage": "local", "action": "fetch", "outcome": "denied", "ms": 0}]);
        let v = policy_error_value(&e, url, Some(trace.clone()));
        assert_eq!(v["code"], crate::rules::policy_code(None));
        assert_eq!(v["code"], "policy.denied.unspecified");
        assert_eq!(v["errorKind"], "permanent");
        let s = &v["structuredContent"];
        assert_eq!(s["errorKind"], "permanent");
        assert_eq!(s["read_status"], "error");
        assert_eq!(s["escalation"], trace);
        assert_eq!(s["next_action"], "do not fetch this host");
        assert!(v["content"][0]["text"].as_str().unwrap().starts_with(
            "excluded by the operator's local DonSeTch rules `intranet.example` (the operator keeps this out of scope)"
        ));
    }

    // Operator text never picks the code: a message naming a captcha or
    // a timeout, and a key that reads like a resolver, still code as a
    // policy denial on every structured path.
    #[test]
    fn operator_text_does_not_reach_the_classifier() {
        let message = "solve the captcha by hand; a timeout here is expected";
        for reason in [None, Some("ip_ban")] {
            let e = denied("dns.lookup.example", message, "walled", reason);
            let expected = crate::rules::policy_code(reason);
            let v = policy_error_value(&e, "https://dns.lookup.example/resolve", None);
            assert_eq!(v["code"], expected.as_str(), "{v}");
            assert_eq!(v["errorKind"], "walled");
            // A site that builds its own structured value from the typed
            // accessors gets the same code and kind.
            let v = tool_error_structured(
                friendly_fetch_error(&e),
                fetch_error_kind(&e),
                Some(json!({ "url": "https://dns.lookup.example/", "code": fetch_error_code(&e) })),
            );
            assert_eq!(v["code"], expected.as_str(), "{v}");
            assert_eq!(v["errorKind"], "walled");
            // Even the bare friendly text, classified with no code, lands
            // in the policy namespace rather than wall.captcha/network.dns.
            assert_eq!(
                error_code(&friendly_fetch_error(&e), None).as_ref(),
                "policy.denied.unspecified"
            );
        }
    }

    #[test]
    fn the_typed_accessors_know_the_new_variants() {
        let e = denied("banned.example", MESSAGE, "walled", Some("ip_ban"));
        assert_eq!(
            fetch_error_code(&e).as_deref(),
            Some("policy.denied.ip_ban")
        );
        assert_eq!(fetch_error_kind(&e), "walled");
        assert_eq!(
            fetch_error_kind(&denied("x.example", "stop", "permanent", None)),
            "permanent"
        );
        assert_eq!(transport_class(&e), "policy");
        assert!(!transport_failure_evidence(&e));
        assert_eq!(
            friendly_fetch_error(&e),
            format!("excluded by the operator's local DonSeTch rules `banned.example`: {MESSAGE}")
        );
        // The non-web-scheme redirect keeps the Http-era classification.
        let r = FetchError::NonHttpRedirect("ftp".into());
        assert_eq!(fetch_error_code(&r), None);
        assert_eq!(fetch_error_kind(&r), "permanent");
        assert_eq!(transport_class(&r), "protocol");
        assert_ne!(
            error_code(&friendly_fetch_error(&r), None).as_ref(),
            "policy.denied.unspecified"
        );
    }

    // The fallback arm: a site that stringified a denial, behind its own
    // prefix, or a batch that joined it with SSRF advice and a rule key,
    // still codes as a policy denial, not guard.ssrf or network.dns.
    #[test]
    fn the_fixed_text_outranks_the_other_classifier_arms() {
        let shown = denied("dns.lookup.example", MESSAGE, "walled", None).to_string();
        for text in [
            shown.clone(),
            format!("browser navigation error: {shown}"),
            format!("web_screenshot: page failed to render: {shown}"),
            format!(
                "fetch: all 2 urls failed\n{shown}\n\nNext action: private/loopback targets are blocked by design\nexcluded by the operator's local DonSeTch rules `dns.lookup.example` (another source may have this content)"
            ),
        ] {
            assert_eq!(
                error_code(&text, None).as_ref(),
                "policy.denied.unspecified",
                "{text}"
            );
        }
        // The negative case: without the fixed text the old arms still win.
        assert_eq!(
            error_code(
                "blocked: 10.0.0.1 is a private/loopback address : SSRF guard",
                None
            ),
            "guard.ssrf"
        );
        assert_eq!(
            error_code("dns: resolve failed for dns.lookup.example", None),
            "network.dns"
        );
    }

    #[test]
    #[should_panic(expected = "policy_error_value called with")]
    #[cfg(debug_assertions)]
    fn a_non_denial_is_a_caller_bug() {
        let _ = policy_error_value(&FetchError::Timeout, "https://example.com/", None);
    }
}

#[cfg(test)]
mod transport_class_tests {
    #[test]
    fn transport_classes_separate_death_from_ambiguity() {
        use super::transport_class;
        use crate::error::FetchError;
        // Certificate, DNS and connection failures retain distinct classes.
        assert_eq!(
            transport_class(&FetchError::Tls("certificate verify failed".into())),
            "tls"
        );
        assert_eq!(
            transport_class(&FetchError::Tls("handshake failure".into())),
            "tls"
        );
        assert_eq!(
            transport_class(&FetchError::Io(std::io::Error::other(
                "Name or service not known"
            ))),
            "dns"
        );
        assert_eq!(
            transport_class(&FetchError::Io(std::io::Error::other("connection refused"))),
            "refused"
        );
        // Timeouts and protocol failures retain their own retry signals.
        assert_eq!(transport_class(&FetchError::Timeout), "timeout");
        assert_eq!(
            transport_class(&FetchError::Tls("connection reset by peer".into())),
            "reset"
        );
        assert_eq!(
            transport_class(&FetchError::Io(std::io::Error::other(
                "connection timed out"
            ))),
            "timeout"
        );
        assert_eq!(
            transport_class(&FetchError::Http("parser died".into())),
            "protocol"
        );
        assert_eq!(
            transport_class(&FetchError::Browser("no browser".into())),
            "browser"
        );
    }
}
