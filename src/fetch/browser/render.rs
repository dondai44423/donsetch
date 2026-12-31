//! One render: the command a lane runs, and the reading of what came back.
//!
//! The lane does the deciding. Bladebro already knows how a page announces
//! itself — its own settle/element/js conditions, its own read, its own report
//! of what blocked it — and it is the tool that will keep getting better at it
//! (stealth updates, one-click challenge handling). So this module does not
//! re-implement readiness: the lane waits out interstitials and loading lists,
//! reads the page and hands back the DOM. A visibly incomplete list can get
//! one more snapshot of that document at a taller viewport.
//!
//! The wait is `optional`, which is the load-bearing detail: a page that is
//! short by nature (a landing page with one line on it) never satisfies a
//! "substantial" condition, and stopping the run there would throw away a
//! perfectly good page. Marking it optional means the run continues and the
//! page is read either way — a verification screen that never cleared shows up
//! in the read (`0 chars`, `⚠ blocked: …`) instead of as a timeout.

use std::time::Duration;

use serde_json::Value;

/// The largest DOM a render may hand back (the fetch layer's document ceiling).
pub const RENDER_MAX: usize = donsetch_fetch::DOCUMENT_BODY_MAX;

/// What a page must look like before the lane stops waiting: enough text to be
/// a page without a transient auto-clearing bot check, OR a terminal hard
/// refusal (403/429/Access Denied with no active challenge iframe) so hard
/// blocks fail immediately instead of stalling the wait window.
///
/// This is a *condition*, not a settlement heuristic: `wait` polls it inside the
/// browser, so the moment a transient check clears (or a hard refusal lands) the
/// run moves on immediately.
const READY: &str = concat!(
    "(() => {",
    "const t = ((document.body ? document.body.innerText : '') || '').trim();",
    "const head = t.slice(0, 1200).toLowerCase();",
    "const title = (document.title || '').toLowerCase();",
    "const hasAutoFrame = !!document.querySelector(",
    "'iframe[src*=\"challenges.cloudflare\"],iframe[src*=\"turnstile\"]'",
    ");",
    "const hasHardCaptcha = !!document.querySelector(",
    "'iframe[src*=\"captcha-delivery\"],iframe[src*=\"datadome\"],iframe[src*=\"hcaptcha\"],iframe[src*=\"recaptcha\"],#px-captcha'",
    ");",
    "const nav = performance.getEntriesByType('navigation')[0];",
    "const st = nav ? nav.responseStatus : 0;",
    "if (hasHardCaptcha && !hasAutoFrame && t.length < 1500) return true;",
    "if (!hasAutoFrame && (st === 429 || st === 404 || st === 410 || (st >= 500 && st !== 503))) return true;",
    "if (!hasAutoFrame && t.length === 0 && document.scripts.length === 0) return true;",
    "if (!hasAutoFrame && /access denied|you don't have permission|request unsuccessful|too many requests|error 1020|sorry, you have been blocked|pardon our interruption|403 forbidden|reference #[0-9a-f.]+/.test(head)) return true;",
    "const challengeRx = /verifying your connection|verifying you are human|verify you are human|verify your session|just a moment|performing security verification|security verification|checking your browser|checking if the site connection is secure|needs to review the security|attention required|are you a robot|enable javascript and cookies|one more step|please wait\\.\\.\\./;",
    "if (challengeRx.test(title) || challengeRx.test(head)) return false;",
    "if (hasAutoFrame && t.length < 1500) return false;",
    // Repeated visible loading labels can pass the text floor all by themselves.
    // A single spinner or a busy widget elsewhere should not hold up an article.
    "if (t.length < 200) return false;",
    r#"if (/(?:^|\s)(?:loading(?:\.{2,3}|…)?\s+){2}loading(?:\.{2,3}|…)?(?:$|\s)/i.test(t)) return false;"#,
    r#"return !document.querySelector(':is(main,[role="main"])[aria-busy="true"],:is(main,[role="main"]) :is(ul,ol,[role="list"],[role="grid"],[role="feed"])[aria-busy="true"]');"#,
    "})()"
);

/// Caller + learned-memory hints that tune wait windows and reload eligibility
/// for one Tier-2 render without weakening stealth.
#[derive(Debug, Clone, Copy)]
pub struct RenderHint {
    /// True when Tier 1 or host memory indicates an active bot challenge
    /// (Cloudflare/Turnstile/DataDome) rather than an unhydrated SPA shell.
    pub is_challenge: bool,
    /// Learned Pass-1 wait ceiling from prior clears on this host, if known.
    pub wait_secs_override: Option<u64>,
    /// False when prior renders proved a Pass-2 reload never clears this host.
    pub allow_reload: bool,
}

impl Default for RenderHint {
    fn default() -> Self {
        Self {
            is_challenge: true,
            wait_secs_override: None,
            allow_reload: true,
        }
    }
}

/// What one render produced.
#[derive(Debug)]
pub struct Rendered {
    /// The live DOM as the browser had it (`<html>` and all).
    pub html: String,
    /// The URL reported by Bladebro's `navigate` step (before post-wait `eval`).
    /// Kept separate from `final_url` so mid-render tab hijacks are detectable
    /// even when CDP harvesting is disabled (#493).
    pub nav_url: Option<String>,
    /// The URL the page ended on (after redirects), when the lane named one.
    pub final_url: Option<String>,
    /// True when `final_url` crossed registrable domains via a verified
    /// redirect chain from `url` (required before caching cross-site renders).
    pub verified_redirect: bool,
    /// A wall the lane itself reported while navigating, when it named one.
    pub walled: Option<String>,
    /// The page's own HTTP status, when the lane named one (`⚠ http: 429 …`).
    pub http_status: Option<u16>,
    /// What the lane's own read found, in characters. Zero means the lane read
    /// a page with nothing on it — the one signal that separates "empty" from
    /// "short", which no character threshold can.
    pub read_chars: usize,
    /// Wall-clock for the whole command.
    pub elapsed: Duration,
    /// Wall-clock spent in Pass 1 (initial navigate + wait + read).
    pub pass1_ms: u64,
    /// Wall-clock spent in Pass 2 reload (0 when Pass 1 was final).
    pub pass2_ms: u64,
    /// Whether Pass 2 reload ran during this render.
    pub reloaded: bool,
    /// Which lane served it.
    pub lane: usize,
    /// The lane paid a start for this render.
    pub cold: bool,
    /// The URL that was asked for (the render's own URL may differ).
    pub url: String,
    /// What the page's own program asked for while it rendered — the wire the
    /// miner reads. Empty when the sensor could not attach.
    pub transcript: Vec<donsetch_fetch::engine::TranscriptEntry>,
    /// The lane's cookies for this URL, as its jar held them after the render.
    pub cookies: Vec<donsetch_fetch::state::StoredCookie>,
    /// Why the capture is incomplete, when it is (found only on failure paths).
    pub harvest_note: String,
}

/// Choose the lane's wait window: the caller's budget, less the read back and
/// the judge. A short budget still leaves a page time to clear a check.
pub fn page_budget(budget: Duration) -> Duration {
    budget
        .saturating_sub(Duration::from_millis(900))
        .max(Duration::from_millis(800))
}

/// Post-wait DOM snapshot expression: returns the live `outerHTML` alongside
/// the post-wait `location.href` and navigation HTTP status so JS redirects or
/// challenges that cleared during `wait` are never judged by stale step-1 logs.
const SNAPSHOT_JS: &str = "JSON.stringify({url:location.href,status:(performance.getEntriesByType('navigation')[0]||{}).responseStatus||0,html:document.documentElement.outerHTML})";

/// Re-read the leased tab after its viewport grew. Give new requests a short
/// window to settle, without navigating again or taking any input action.
pub(super) fn list_plan() -> String {
    serde_json::json!([
        {"action":"wait", "condition":"network", "timeout":1, "optional":true, "slim":true},
        {"action":"see", "mode":"content", "slim":true},
        {"action":"eval", "js":SNAPSHOT_JS, "slim":true},
    ])
    .to_string()
}

/// The plan for one render: navigate natively (preserving Bladebro's full
/// stealth stack — never blocking images, fonts, or anti-bot telemetry), wait
/// briefly only for transient auto-clearing checks, read, and take the DOM.
///
/// `force_reload` prepends `about:blank` only when the lane's warm tab is
/// already sitting on `url` (where Bladebro would short-circuit `navigate` with
/// `already here`).
pub fn plan(url: &str, page_budget: Duration, force_reload: bool) -> String {
    plan_with_hint(url, page_budget, force_reload, RenderHint::default())
}

/// Hint-aware Pass-1 render plan: sizes the post-navigate JS wait tightly to
/// challenge vs SPA shell vs learned host timing so real pages and terminal
/// blocks exit in 0 ms via `READY` and challenges never stall unnecessarily.
pub fn plan_with_hint(
    url: &str,
    page_budget: Duration,
    force_reload: bool,
    hint: RenderHint,
) -> String {
    let budget_secs = page_budget.as_secs().max(3);
    let seconds = if let Some(learned) = hint.wait_secs_override {
        learned.clamp(3, 8).min(budget_secs)
    } else if hint.is_challenge {
        budget_secs.clamp(4, 7)
    } else {
        budget_secs.clamp(3, 5)
    };
    let mut steps = Vec::with_capacity(if force_reload { 5 } else { 4 });
    if force_reload {
        steps.push(serde_json::json!({
            "action": "navigate",
            "url": "about:blank",
            "slim": true,
        }));
    }
    steps.push(serde_json::json!({
        "action": "navigate",
        "url": url,
        "slim": true,
    }));
    steps.push(serde_json::json!({
        "action": "wait",
        "condition": "js",
        "js": READY,
        "timeout": seconds,
        // A short page is still a page: never stop the run over it.
        "optional": true,
        "slim": true,
    }));
    // The lane's own read: this is where "there was nothing on it" shows up
    // as `see (0 chars)` and where it names a block it recognised.
    steps.push(serde_json::json!({ "action": "see", "mode": "content", "slim": true }));
    steps.push(serde_json::json!({
        "action": "eval",
        "js": SNAPSHOT_JS,
        "slim": true,
    }));
    Value::Array(steps).to_string()
}

/// One-shot reload plan on the same warm lane (keeping any clearance cookies
/// minted during pass 1) for transient JS/Turnstile challenges that clear after
/// a single reload. Never clicks, types, scrolls, or solves.
///
/// Omits any fixed network-idle wait (which stalled 5s on analytics/challenge
/// pings) and polls `READY` with a tight 3–5s cap: if clearance cookies were
/// minted on pass 1, the reloaded document lands in 1–3s.
pub fn reload_plan(page_budget: Duration) -> String {
    let seconds = page_budget.as_secs().clamp(3, 5);
    let steps = vec![
        serde_json::json!({ "action": "reload", "slim": true }),
        serde_json::json!({
            "action": "wait",
            "condition": "js",
            "js": READY,
            "timeout": seconds,
            "optional": true,
            "slim": true,
        }),
        serde_json::json!({ "action": "see", "mode": "content", "slim": true }),
        serde_json::json!({
            "action": "eval",
            "js": SNAPSHOT_JS,
            "slim": true,
        }),
    ];
    Value::Array(steps).to_string()
}

/// Pass-2 retry plan for a transient challenge: on a persistent warm lane
/// (`one_command_render == false`, Linux/macOS), reloads the open tab; under
/// the Windows one-command workaround (`one_command_render == true`), where
/// pass 1's Chrome already exited and pass 2 launches a fresh `about:blank`
/// tab, navigates directly to `url` so the persisted profile cookies are
/// actually sent to the target instead of reloading `about:blank`.
pub fn retry_plan_for(url: &str, page_budget: Duration, one_command_render: bool) -> String {
    if !one_command_render {
        return reload_plan(page_budget);
    }
    let seconds = page_budget.as_secs().clamp(3, 5);
    let steps = vec![
        serde_json::json!({ "action": "navigate", "url": url, "slim": true }),
        serde_json::json!({
            "action": "wait",
            "condition": "js",
            "js": READY,
            "timeout": seconds,
            "optional": true,
            "slim": true,
        }),
        serde_json::json!({ "action": "see", "mode": "content", "slim": true }),
        serde_json::json!({
            "action": "eval",
            "js": SNAPSHOT_JS,
            "slim": true,
        }),
    ];
    Value::Array(steps).to_string()
}

/// Append an optional `cookies` step to a render plan, so the lane's cookies
/// come back from the render command itself. Returns the new plan and that
/// step's 1-based number, for [`cookie_step_cookies`].
///
/// The step is optional: a cookie read that fails never stops the run and so
/// never costs the render.
pub fn with_cookie_step(plan: &str) -> (String, usize) {
    let mut steps = match serde_json::from_str::<Value>(plan) {
        Ok(Value::Array(steps)) => steps,
        // Plans come from this module and are always arrays.
        _ => return (plan.to_string(), 0),
    };
    // Last, so it reads the jar after every redirect and the post-wait DOM.
    steps.push(serde_json::json!({ "action": "cookies", "optional": true, "slim": true }));
    let step = steps.len();
    (Value::Array(steps).to_string(), step)
}

/// The cookies listed by step `step` of a `bladebro run --json` result, when
/// that step is the plan's last and it ran. `None` when the result carries no
/// such step (the run stopped earlier), so the caller can tell "no cookies"
/// (`Some(empty)`) from "not read".
pub fn cookie_step_cookies(
    text: &str,
    step: usize,
) -> Option<Vec<donsetch_fetch::state::StoredCookie>> {
    if step == 0 {
        return None;
    }
    let envelope: Value = serde_json::from_str(text).ok()?;
    let body = envelope.get("text").and_then(Value::as_str)?;
    // Search only after the `eval` step boundary so untrusted visible page text
    // echoed by the earlier `see` step can never spoof a trailing `step N: `
    // cookie line when the optional cookies step did not run.
    let search_from = body
        .rfind("js → result:")
        .or_else(|| body.rfind("full payload:"))
        .unwrap_or(0);
    let tail = &body[search_from..];
    let marker = format!("step {step}: ");
    let start = if tail.starts_with(&marker) {
        0
    } else {
        tail.rfind(&format!("\n{marker}"))? + 1
    };
    Some(super::harvest::parse_cookies(&tail[start + marker.len()..]))
}

/// Whether a first-pass render landed on a transient challenge interstitial
/// that a single browser reload on the same lane can clear (e.g. Cloudflare /
/// Turnstile / JS challenge), rather than a terminal refusal (404/410/429/5xx,
/// hard Access Denied, login redirect, or a host whose learned memory already
/// proved reloading never helps).
pub fn should_reload_challenge(rendered: &Rendered, requested_url: &str) -> bool {
    should_reload_challenge_with_hint(rendered, requested_url, RenderHint::default())
}

pub fn should_reload_challenge_with_hint(
    rendered: &Rendered,
    requested_url: &str,
    hint: RenderHint,
) -> bool {
    if !hint.allow_reload {
        return false;
    }
    if rendered
        .http_status
        .is_some_and(|s| matches!(s, 404 | 410 | 429) || s >= 500)
    {
        return false;
    }
    let landed = rendered.final_url.as_deref().unwrap_or(requested_url);
    if crate::detect::substance::login_redirect(requested_url, landed) {
        return false;
    }
    let end = rendered
        .html
        .floor_char_boundary(rendered.html.len().min(32 * 1024));
    let html_low = rendered.html[..end].to_ascii_lowercase();
    if html_low.contains("access denied")
        || html_low.contains("you don't have permission")
        || html_low.contains("sorry, you have been blocked")
        || html_low.contains("error 1020")
    {
        return false;
    }
    if let Some(vendor) = rendered.walled.as_deref() {
        let v = vendor.to_ascii_lowercase();
        if matches!(
            v.as_str(),
            "cloudflare" | "turnstile" | "js-challenge" | "unknown"
        ) {
            return true;
        }
        // DataDome / PerimeterX hard 403 interstitials never clear from a blind reload
        // after pass 1 already waited on them.
        if matches!(v.as_str(), "datadome" | "perimeterx") {
            return false;
        }
    }
    rendered.read_chars < 1500
        && matches!(
            crate::detect::walls::detect_dom_smart(rendered.html.as_bytes()),
            crate::detect::walls::Verdict::Challenge(_)
        )
}

/// Read a `bladebro run --json` result, confining any `full payload:` artifact
/// reads and deletions to `lane_root` so untrusted page text echoed by `see`
/// can never read or delete arbitrary local files.
pub async fn read_in_lane(text: &str, lane_root: &std::path::Path) -> Result<Rendered, String> {
    read_scoped(text, Some(lane_root)).await
}

/// Read a `bladebro run --json` result (unscoped helper for unit tests).
#[cfg(test)]
pub async fn read(text: &str) -> Result<Rendered, String> {
    read_scoped(text, None).await
}

/// True when `path` is a non-symlink regular spill-artifact file inside
/// `lane_root`, excluding Chrome's `profile/` tree and lane-management state
/// files (`proxy.stamp`, `last-used`, dotfiles, logs, sockets, locks).
async fn is_confined_artifact(path: &std::path::Path, lane_root: &std::path::Path) -> bool {
    let Ok(meta) = tokio::fs::symlink_metadata(path).await else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return false;
    }
    let Ok(canon_root) = tokio::fs::canonicalize(lane_root).await else {
        return false;
    };
    let Ok(canon_path) = tokio::fs::canonicalize(path).await else {
        return false;
    };
    let Ok(rel) = canon_path.strip_prefix(&canon_root) else {
        return false;
    };
    if rel
        .components()
        .next()
        .is_some_and(|c| c.as_os_str() == "profile")
    {
        return false;
    }
    let Some(name) = canon_path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if name.starts_with('.')
        || matches!(name, "proxy.stamp" | "last-used" | "daemon.sock")
        || matches!(
            canon_path.extension().and_then(|e| e.to_str()),
            Some("stamp" | "log" | "sock" | "lock" | "pid")
        )
    {
        return false;
    }
    true
}

/// Extract a Bladebro `see` spill artifact path when `see` spilled immediately
/// beneath its `see (<N> chars):` header (never from arbitrary page prose).
fn see_spill_path(post_see_before_eval: &str) -> Option<std::path::PathBuf> {
    let mut lines = post_see_before_eval.lines();
    // Line 0 is `see (<N> chars):`; a spill puts `full payload: <path>` on the
    // very next line (or after a 1-line spill preview).
    let _header = lines.next()?;
    for line in lines.take(2) {
        if let Some((_, rest)) = line.trim_start().split_once("full payload: ")
            && let Some(path) = parse_payload_path(rest)
        {
            return Some(path);
        }
    }
    None
}

/// Extract an eval artifact path from a bare `step <n>: full payload: <path>`
/// line (fallback format when `js → result:` is absent).
fn step_payload_path(text: &str) -> Option<std::path::PathBuf> {
    let mut best = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("step ")
            && let Some((num, tail)) = rest.split_once(": ")
            && !num.is_empty()
            && num.bytes().all(|b| b.is_ascii_digit())
            && let Some(payload_rest) = tail.strip_prefix("full payload: ")
            && let Some(path) = parse_payload_path(payload_rest)
        {
            best = Some(path);
        }
    }
    best
}

/// Locate Bladebro's `see (<digits> chars)` section header (either bare at line
/// start or after `step <n>: `) so ordinary page prose containing `"see (Figure 1)"`
/// or `"see (below)"` never hijacks `read_chars` or the pre/post-see boundary.
fn find_see_header(body: &str) -> Option<usize> {
    let mut best = None;
    let mut offset = 0usize;
    for line in body.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let lead = line.len() - trimmed.len();
        let after_step = if let Some(rest) = trimmed.strip_prefix("step ")
            && let Some((num, tail)) = rest.split_once(": ")
            && !num.is_empty()
            && num.bytes().all(|b| b.is_ascii_digit())
        {
            Some((lead + "step ".len() + num.len() + ": ".len(), tail))
        } else {
            Some((lead, trimmed))
        };
        if let Some((col, candidate)) = after_step
            && let Some(rest) = candidate.strip_prefix("see (")
            && let Some((count, _)) = rest.split_once(" chars)")
            && !count.trim().is_empty()
            && count.trim().bytes().all(|b| b.is_ascii_digit())
        {
            best = Some(offset + col);
        }
        offset += line.len();
    }
    best
}

async fn read_scoped(text: &str, lane_root: Option<&std::path::Path>) -> Result<Rendered, String> {
    let envelope: Value = serde_json::from_str(text)
        .map_err(|error| format!("bladebro answered something that is not JSON: {error}"))?;
    let body = envelope
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| "bladebro's answer carried no text".to_string())?;

    let nav_url = last_line_after(body, "navigated → ")
        .filter(|url| url.starts_with("http"))
        .map(str::to_string);
    let mut final_url = nav_url.clone();

    // Separate pre-wait (`navigate`) from post-wait (`see`) output so a step-1
    // challenge warning that CLEARED during `wait` never poisons a good render.
    let see_start = find_see_header(body);
    let (pre_see, post_see) = match see_start {
        Some(pos) => (&body[..pos], &body[pos..]),
        None => (body, ""),
    };
    let post_see_walled = line_after(post_see, "⚠ blocked: ").map(parse_vendor);
    let pre_see_walled = line_after(pre_see, "⚠ blocked: ").map(parse_vendor);
    let waited_ok = pre_see.contains("outcome: waited (js)");

    let mut http_status = line_after(post_see, "⚠ http: ")
        .or_else(|| line_after(pre_see, "⚠ http: "))
        .and_then(|line| line.split_whitespace().next())
        .and_then(|code| code.parse().ok());

    let raw_read_chars = post_see
        .strip_prefix("see (")
        .and_then(|rest| rest.split_once(" chars)"))
        .and_then(|(count, _)| count.trim().parse().ok())
        .unwrap_or(0);
    // Bladebro's own empty-page notice ("page has no text content (may be a SPA…)")
    // is 118 chars long and gets counted in `see (118 chars):` even when the page
    // had zero text; match only the first content line after `see (`, never real
    // prose that happens to mention the phrase.
    let see_first_line = post_see.lines().nth(1).map(str::trim).unwrap_or_default();
    let read_chars = if see_first_line.starts_with("page has no text content") {
        0
    } else {
        raw_read_chars
    };

    // Separate `eval` output from `see` output so:
    // 1) a `see` spill artifact never shadows an inline `js → result: "..."`,
    // 2) untrusted page text inside `see` cannot forge `full payload:` paths
    //    to read or delete lane/profile files,
    // 3) legitimate `see` and `eval` spill artifacts inside `lane_root` are
    //    still cleaned up.
    let eval_split = body.rsplit_once("js → result: ");
    let mut to_clean: Vec<std::path::PathBuf> = Vec::new();
    let eval_artifact: Option<std::path::PathBuf>;
    let eval_inline: Option<&str>;

    if let Some((before_eval, eval_tail)) = eval_split {
        if let Some(pos) = see_start
            && pos < before_eval.len()
            && let Some(see_path) = see_spill_path(&before_eval[pos..])
        {
            let allowed = match lane_root {
                Some(root) => is_confined_artifact(&see_path, root).await,
                None => true,
            };
            if allowed {
                to_clean.push(see_path);
            }
        }
        let mut eval_paths = Vec::new();
        if !eval_tail.trim_start().starts_with('"') {
            for path in all_payload_paths(eval_tail) {
                let allowed = match lane_root {
                    Some(root) => is_confined_artifact(&path, root).await,
                    None => true,
                };
                if allowed {
                    eval_paths.push(path);
                }
            }
        }
        eval_artifact = eval_paths.last().cloned();
        to_clean.extend(eval_paths);
        eval_inline = eval_tail.lines().next();
    } else {
        let candidate = step_payload_path(post_see).or_else(|| step_payload_path(body));
        let confined = match candidate {
            Some(path) => {
                let allowed = match lane_root {
                    Some(root) => is_confined_artifact(&path, root).await,
                    None => true,
                };
                allowed.then_some(path)
            }
            None => None,
        };
        if let Some(path) = &confined {
            to_clean.push(path.clone());
        }
        eval_artifact = confined;
        eval_inline = None;
    }

    let eval_res: Result<String, String> = match eval_artifact {
        // A big DOM is not stuffed through the command's stdout: the lane writes
        // it to an artifact and names the file, which donsetch reads directly
        // (the lane's data root is donsetch's own directory).
        Some(path) => match tokio::fs::read(&path).await {
            Ok(raw) => serde_json::from_slice::<String>(&raw)
                .map_err(|error| format!("the render artifact is not a JSON string: {error}")),
            Err(error) => Err(format!("cannot read the render artifact: {error}")),
        },
        None => match eval_inline {
            Some(encoded) => serde_json::from_str::<String>(encoded.trim())
                .map_err(|error| format!("the rendered DOM is not readable: {error}")),
            None => Err(format!("the render returned no page: {}", body.trim())),
        },
    };
    for path in to_clean {
        let _ = tokio::fs::remove_file(&path).await;
    }
    let raw_eval = eval_res?;
    // Unwrap structured SNAPSHOT_JS payload when present, falling back to raw HTML.
    let mut snap_http_status: Option<u16> = None;
    let html = if raw_eval.starts_with('{')
        && let Ok(snap) = serde_json::from_str::<Value>(&raw_eval)
        && let Some(snap_html) = snap.get("html").and_then(Value::as_str)
    {
        if let Some(snap_url) = snap
            .get("url")
            .and_then(Value::as_str)
            .filter(|u| u.starts_with("http"))
        {
            final_url = Some(snap_url.to_string());
        }
        if let Some(snap_status) = snap
            .get("status")
            .and_then(Value::as_u64)
            .and_then(|s| u16::try_from(s).ok())
            .filter(|&s| s >= 100)
        {
            // Post-wait navigation status supersedes stale step-1 status, whether
            // the document cleared to 2xx or landed on a terminal HTTP error code.
            snap_http_status = Some(snap_status);
            http_status = Some(snap_status);
        }
        snap_html.to_string()
    } else {
        raw_eval
    };

    // If step 1 logged `⚠ blocked:` / `⚠ http: 403|503`, but post-wait `see`
    // saw NO block, read real content (>= 200 chars), the live post-wait
    // document did NOT report an HTTP error status (>= 400), and the DOM passes
    // `detect_dom_smart` as ContentOk, the challenge auto-cleared during `wait`.
    let post_wait_error = snap_http_status.is_some_and(|s| s >= 400);
    let stale_challenge_status = !post_wait_error
        && (http_status.is_none()
            || http_status.is_some_and(|s| (200..300).contains(&s) || matches!(s, 403 | 503)));
    let challenge_cleared = post_see_walled.is_none()
        && (pre_see_walled.is_some()
            || (waited_ok && http_status.is_some_and(|s| matches!(s, 403 | 503))))
        && stale_challenge_status
        && read_chars >= 200
        && matches!(
            crate::detect::walls::detect_dom_smart(html.as_bytes()),
            crate::detect::walls::Verdict::ContentOk
        );
    let walled = if challenge_cleared {
        None
    } else {
        post_see_walled.or(pre_see_walled)
    };
    if challenge_cleared && http_status.is_some_and(|s| matches!(s, 403 | 503)) {
        http_status = Some(200);
    }

    if html.len() > RENDER_MAX {
        return Err(format!(
            "the rendered document is {} bytes, past the {RENDER_MAX}-byte ceiling",
            html.len()
        ));
    }
    Ok(Rendered {
        html,
        nav_url,
        final_url,
        verified_redirect: false,
        walled,
        http_status,
        read_chars,
        elapsed: Duration::ZERO,
        pass1_ms: 0,
        pass2_ms: 0,
        reloaded: false,
        lane: 0,
        cold: false,
        url: String::new(),
        transcript: Vec::new(),
        cookies: Vec::new(),
        harvest_note: String::new(),
    })
}

/// Registrable site (eTLD+1) of an HTTP(S) URL, lowercased.
pub(crate) fn registrable_site(raw: &str) -> Option<String> {
    let parsed = url::Url::parse(raw).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host = parsed.host_str()?;
    Some(psl::domain_str(host).unwrap_or(host).to_ascii_lowercase())
}

/// Normalize a URL for ownership matching: strip `#fragment`, lowercase
/// scheme + host, and trim a trailing `/` on non-empty paths.
fn norm_url_key(raw: &str) -> String {
    let stripped = raw.split('#').next().unwrap_or(raw).trim();
    let Ok(parsed) = url::Url::parse(stripped) else {
        return stripped.trim_end_matches('/').to_ascii_lowercase();
    };
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let port = parsed.port().map(|p| format!(":{p}")).unwrap_or_default();
    let path = parsed.path().trim_end_matches('/');
    match parsed.query() {
        Some(q) if !q.is_empty() => format!("{}://{host}{port}{path}?{q}", parsed.scheme()),
        _ => format!("{}://{host}{port}{path}", parsed.scheme()),
    }
}

/// Same `(host, path)` ignoring scheme upgrade (`http -> https`), port, query
/// encoding noise, and `#fragment`: used to match our own navigation when a
/// server or browser normalizes query encoding or upgrades HTTP to HTTPS.
fn same_host_and_path(a: &str, b: &str) -> bool {
    let (Ok(ua), Ok(ub)) = (url::Url::parse(a), url::Url::parse(b)) else {
        return false;
    };
    let host_eq = ua
        .host_str()
        .zip(ub.host_str())
        .is_some_and(|(ha, hb)| ha.eq_ignore_ascii_case(hb));
    let path_eq = ua.path().trim_end_matches('/') == ub.path().trim_end_matches('/');
    host_eq && path_eq
}

/// Verify that a Tier-2 rendered page genuinely belongs to `requested_url`
/// rather than a concurrent process hijacking the shared browser tab (#493).
///
/// Returns `Ok(verified_redirect)` where `verified_redirect` is `true` if the
/// render legitimately followed a cross-site redirect from `requested_url`
/// (e.g. `material.angular.io -> material.angular.dev` or a URL shortener), or
/// `Err(reason)` when the tab ended on an unrelated or hijacked page.
pub fn verify_render_ownership(
    requested_url: &str,
    nav_url: Option<&str>,
    final_url: Option<&str>,
    nav_events: &[super::cdp::NavEvent],
) -> Result<bool, String> {
    if let Some(fin) = final_url
        && !(fin.starts_with("http://") || fin.starts_with("https://"))
    {
        return Err(format!(
            "browser lane navigation mismatch: requested {requested_url} but tab ended on non-page URL {fin}"
        ));
    }
    let req_site = registrable_site(requested_url);
    let nav_site = nav_url.and_then(registrable_site);
    let fin_site = final_url.and_then(registrable_site);

    let mut cdp_proved_final = false;
    if !nav_events.is_empty() {
        let req_key = norm_url_key(requested_url);
        let nav_key = nav_url.map(norm_url_key);
        let fin_key = final_url.map(norm_url_key);

        // Identify the main frame from our initial navigation so third-party
        // sub-frame iframes (Turnstile, ads, embeds) never trigger false positives.
        let main_frame = nav_events
            .iter()
            .find(|ev| {
                norm_url_key(&ev.url) == req_key
                    || same_host_and_path(&ev.url, requested_url)
                    || ev
                        .redirect_from
                        .as_deref()
                        .is_some_and(|from| same_host_and_path(from, requested_url))
            })
            .or_else(|| {
                nav_url.and_then(|nu| nav_events.iter().find(|ev| same_host_and_path(&ev.url, nu)))
            })
            .map(|ev| ev.frame_id.as_str());

        if let Some(frame_id) = main_frame {
            let mut reachable_urls: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            let mut reachable_sites: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            reachable_urls.insert(req_key.clone());
            if let Some(ref site) = req_site {
                reachable_sites.insert(site.clone());
            }
            let mut foreign_nav: Option<String> = None;

            for ev in nav_events.iter().filter(|ev| ev.frame_id == frame_id) {
                let ev_key = norm_url_key(&ev.url);
                let ev_site = registrable_site(&ev.url);
                let from_reachable = ev.redirect_from.as_deref().is_some_and(|from| {
                    let fk = norm_url_key(from);
                    reachable_urls.contains(&fk)
                        || same_host_and_path(from, requested_url)
                        || registrable_site(from).is_some_and(|s| reachable_sites.contains(&s))
                });
                if from_reachable {
                    reachable_urls.insert(ev_key);
                    if let Some(site) = ev_site {
                        reachable_sites.insert(site);
                    }
                    continue;
                }
                if matches!(ev.initiator.as_str(), "script" | "parser") {
                    // Client-side / meta-refresh redirect initiated by our own page.
                    if foreign_nav.is_none() {
                        reachable_urls.insert(ev_key);
                        if let Some(site) = ev_site {
                            reachable_sites.insert(site);
                        }
                    }
                    continue;
                }
                // External navigation (`initiator == "other"`, no redirectResponse):
                // only our own initial navigate or pass-2 reload is expected here.
                let is_ours = ev_key == req_key
                    || same_host_and_path(&ev.url, requested_url)
                    || reachable_urls.contains(&ev_key)
                    || nav_key.as_deref() == Some(ev_key.as_str())
                    || nav_url.is_some_and(|nu| same_host_and_path(&ev.url, nu));
                if is_ours {
                    reachable_urls.insert(ev_key);
                    if let Some(site) = ev_site {
                        reachable_sites.insert(site);
                    }
                } else {
                    foreign_nav = Some(ev.url.clone());
                }
            }

            if let Some(ref fk) = fin_key {
                cdp_proved_final = reachable_urls.contains(fk)
                    || final_url.is_some_and(|f| same_host_and_path(f, requested_url))
                    || fin_site
                        .as_ref()
                        .is_some_and(|s| reachable_sites.contains(s) && foreign_nav.is_none());
            }

            if let Some(foreign) = foreign_nav {
                let fin_matches_foreign = final_url.is_some_and(|fin| {
                    norm_url_key(fin) == norm_url_key(&foreign) || same_host_and_path(fin, &foreign)
                });
                let fin_not_ours = final_url.is_some_and(|fin| {
                    !reachable_urls.contains(&norm_url_key(fin))
                        && !same_host_and_path(fin, requested_url)
                });
                if fin_matches_foreign || fin_not_ours {
                    return Err(format!(
                        "browser lane navigation mismatch: requested {requested_url} but concurrent navigation landed on {}",
                        final_url.unwrap_or(&foreign)
                    ));
                }
            }
        }
    }

    // Mid-render tab hijack check (works even with `harvest = off`): if Bladebro's
    // `navigate` step landed on site A but post-wait `eval` read site B, reject
    // unless it was a login redirect or a CDP-verified redirect chain.
    if let (Some(nav), Some(fin)) = (nav_url, final_url)
        && nav_site.is_some()
        && fin_site.is_some()
        && nav_site != fin_site
        && !cdp_proved_final
        && !crate::detect::substance::login_redirect(requested_url, fin)
    {
        return Err(format!(
            "browser lane navigation mismatch: navigated to {nav} but tab ended on {fin}"
        ));
    }

    // Cross-site final URL guard: never return or cache an unrelated domain
    // unless it was a verified redirect (or a login redirect handled as AuthWall).
    if let Some(fin) = final_url
        && req_site.is_some()
        && fin_site.is_some()
        && req_site != fin_site
    {
        if crate::detect::substance::login_redirect(requested_url, fin) {
            return Ok(false);
        }
        if cdp_proved_final {
            return Ok(true);
        }
        if !nav_events.is_empty() {
            return Err(format!(
                "browser lane navigation mismatch: requested {requested_url} but tab landed on unrelated {fin} without redirect"
            ));
        }
        // Without CDP (`harvest = off`), accept a cross-site redirect only when
        // Bladebro's own `navigate` step landed on that same target site.
        if nav_url.is_some() && nav_site == fin_site {
            return Ok(true);
        }
        return Err(format!(
            "browser lane navigation mismatch: requested {requested_url} but tab landed on unrelated {fin}"
        ));
    }

    Ok(false)
}

fn parse_vendor(vendor: &str) -> String {
    vendor
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .next()
        .unwrap_or("unknown")
        .to_string()
}

/// The rest of the line that follows the first `marker`, trimmed.
fn line_after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(marker)?;
    Some(rest.lines().next().unwrap_or_default().trim())
}

/// The rest of the line that follows the last `marker`, trimmed (used for
/// `navigated → ` after the leading `about:blank` reset).
fn last_line_after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let (_, rest) = text.rsplit_once(marker)?;
    Some(rest.lines().next().unwrap_or_default().trim())
}

/// Every artifact path a run wrote (`full payload: <path> — …`), in order.
/// Splitting on `" — "` first preserves spaces in Windows and macOS paths.
fn all_payload_paths(text: &str) -> Vec<std::path::PathBuf> {
    text.lines()
        .filter_map(|line| {
            let (_, rest) = line.split_once("full payload: ")?;
            parse_payload_path(rest)
        })
        .collect()
}

fn parse_payload_path(line: &str) -> Option<std::path::PathBuf> {
    let raw = line
        .split(" — ")
        .next()
        .unwrap_or(line)
        .split(" -- ")
        .next()
        .unwrap_or(line)
        .trim()
        .trim_matches('"');
    if raw.is_empty() {
        return None;
    }
    let path = std::path::PathBuf::from(raw);
    path.is_absolute().then_some(path)
}

#[cfg(test)]
fn payload_path(text: &str) -> Option<std::path::PathBuf> {
    all_payload_paths(text).pop()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn the_plan_asks_the_lane_to_wait_read_and_hand_back_the_dom() {
        let plan: Value = serde_json::from_str(&plan(
            "https://a.test/x",
            page_budget(Duration::from_secs(40)),
            false,
        ))
        .unwrap();
        let steps = plan.as_array().unwrap();
        assert_eq!(steps.len(), 4);
        assert_eq!(steps[0]["action"], "navigate");
        assert_eq!(steps[0]["url"], "https://a.test/x");
        assert!(
            steps[0].get("block").is_none(),
            "native stealth must not block images/fonts/trackers"
        );
        assert_eq!(steps[1]["action"], "wait");
        assert_eq!(steps[1]["condition"], "js");
        assert_eq!(
            steps[1]["optional"], true,
            "a short page must not stop the run"
        );
        assert_eq!(
            steps[1]["timeout"], 7,
            "the default challenge wait gives auto-clearing JS/Turnstile checks up to 7s after navigate"
        );
        assert_eq!(steps[2]["action"], "see");
        assert_eq!(steps[2]["mode"], "content");
        assert_eq!(steps[3]["action"], "eval");
        assert!(steps[3]["js"].as_str().unwrap().contains("outerHTML"));

        // Non-challenge SPA shells cap wait tighter (5s max).
        let spa_plan: Value = serde_json::from_str(&plan_with_hint(
            "https://a.test/spa",
            page_budget(Duration::from_secs(40)),
            false,
            RenderHint {
                is_challenge: false,
                wait_secs_override: None,
                allow_reload: false,
            },
        ))
        .unwrap();
        assert_eq!(spa_plan[1]["timeout"], 5);

        // Reload plan drops the dead 5s network-idle wait and caps JS READY wait to 5s.
        let retry_steps: Value =
            serde_json::from_str(&reload_plan(Duration::from_secs(20))).unwrap();
        let retry_arr = retry_steps.as_array().unwrap();
        assert_eq!(retry_arr.len(), 4);
        assert_eq!(retry_arr[0]["action"], "reload");
        assert_eq!(retry_arr[1]["condition"], "js");
        assert_eq!(retry_arr[1]["timeout"], 5);

        let force_plan: Value = serde_json::from_str(&super::plan(
            "https://a.test/x",
            page_budget(Duration::from_secs(40)),
            true,
        ))
        .unwrap();
        let force_steps = force_plan.as_array().unwrap();
        assert_eq!(force_steps.len(), 5);
        assert_eq!(force_steps[0]["url"], "about:blank");
        assert_eq!(force_steps[1]["url"], "https://a.test/x");
    }

    #[test]
    fn retrying_a_lazy_list_only_observes_the_current_document() {
        let steps: Value = serde_json::from_str(&list_plan()).unwrap();
        let steps = steps.as_array().unwrap();
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0]["action"], "wait");
        assert_eq!(steps[0]["condition"], "network");
        assert_eq!(steps[0]["optional"], true);
        assert_eq!(steps[1]["action"], "see");
        assert_eq!(steps[2]["js"], SNAPSHOT_JS);
        assert!(steps.iter().all(|step| step.get("url").is_none()));
    }

    #[test]
    fn the_cookie_step_is_appended_last_and_optional() {
        let base = plan(
            "https://a.test/x",
            page_budget(Duration::from_secs(40)),
            false,
        );
        let (with, step) = with_cookie_step(&base);
        let steps: Value = serde_json::from_str(&with).unwrap();
        let steps = steps.as_array().unwrap();
        assert_eq!(step, 5);
        assert_eq!(steps.len(), 5);
        assert_eq!(steps[4]["action"], "cookies");
        assert_eq!(
            steps[4]["optional"], true,
            "a failed cookie read must not stop the render"
        );
        assert_eq!(
            steps[3]["action"], "eval",
            "the render's own steps are unchanged"
        );

        let (reload, reload_step) = with_cookie_step(&reload_plan(Duration::from_secs(20)));
        assert_eq!(reload_step, 5);
        assert_eq!(
            serde_json::from_str::<Value>(&reload).unwrap()[4]["action"],
            "cookies"
        );
    }

    #[test]
    fn one_command_retry_plan_navigates_to_url_instead_of_reloading_blank() {
        let win_plan = retry_plan_for("https://a.test/challenge", Duration::from_secs(9), true);
        let win_steps: Value = serde_json::from_str(&win_plan).unwrap();
        assert_eq!(win_steps[0]["action"], "navigate");
        assert_eq!(win_steps[0]["url"], "https://a.test/challenge");
        let (with_cookies, step) = with_cookie_step(&win_plan);
        assert_eq!(step, 5);
        assert_eq!(
            serde_json::from_str::<Value>(&with_cookies).unwrap()[4]["action"],
            "cookies"
        );

        // Negative: persistent Unix lanes keep the in-tab reload action.
        let unix_plan = retry_plan_for("https://a.test/challenge", Duration::from_secs(9), false);
        let unix_steps: Value = serde_json::from_str(&unix_plan).unwrap();
        assert_eq!(unix_steps[0]["action"], "reload");
    }

    #[test]
    fn cookies_are_read_from_the_cookie_step_of_a_real_result() {
        // Captured from bladebro v4.9.0 on Windows, 2026-12-04 (httpbin.org).
        let text = r#"{"is_error":false,"ok":true,"text":"step 1: outcome: navigated → https://httpbin.org/cookies\nstep 2: see (77 chars):\n```\n{\n  \"cookies\": {\n    \"a\": \"1\"\n  }\n}\n```\nstep 3: js → result: \"{\\\"u\\\":\\\"https://httpbin.org/cookies\\\"}\"\nnote: the script returned a STRING containing JSON (parses as object{1}) - parse the value once more, or return the object directly from the script\nstep 4: a=1 domain=httpbin.org secure\nprobe=1 domain=httpbin.org secure\nb=x=y domain=httpbin.org secure\n\n⚠ url params: the final URL does not carry the requested query parameter(s) (dropped: a, b) — the site rewrote the request, so do not assume those filters or options were applied"}"#;
        let cookies = cookie_step_cookies(text, 4).expect("step 4 ran");
        let names: Vec<_> = cookies
            .iter()
            .map(|c| (c.name.as_str(), c.value.as_str()))
            .collect();
        assert_eq!(names, [("a", "1"), ("probe", "1"), ("b", "x=y")]);
        assert!(
            cookies
                .iter()
                .all(|c| c.domain.as_deref() == Some("httpbin.org") && c.secure)
        );
    }

    #[test]
    fn a_missing_or_empty_cookie_step_is_told_apart() {
        let empty = r#"{"ok":true,"text":"step 1: outcome: already here\nstep 2: (no cookies)"}"#;
        assert_eq!(cookie_step_cookies(empty, 2).map(|c| c.len()), Some(0));
        // The run stopped before the cookie step: not read, not "no cookies".
        assert!(cookie_step_cookies(empty, 3).is_none());
        // Step 1's marker must not match inside "step 12: ".
        let many = r#"{"ok":true,"text":"step 12: k=v domain=a.test"}"#;
        assert!(cookie_step_cookies(many, 1).is_none());
        assert!(cookie_step_cookies(many, 0).is_none());
    }

    #[test]
    fn the_readiness_condition_looks_for_bot_check_doors() {
        assert!(READY.contains("verifying you are human"));
        assert!(READY.contains("just a moment"));
        assert!(READY.contains("innerText"));
        assert!(READY.contains("access denied"));
        assert!(READY.contains("return true"));
    }

    #[test]
    fn a_small_render_is_read_back_from_the_result_line() {
        let text = serde_json::json!({
            "is_error": false,
            "ok": true,
            "text": "step 1: outcome: navigated → about:blank\nstep 2: outcome: navigated → https://a.test/x\nPage: a.test/x | phase: ready\nstep 3: outcome: waited (js)\nstep 4: see (42 chars):\nhello there\nstep 5: js → result: \"<html><body><p>hello</p></body></html>\""
        })
        .to_string();
        let rendered = block_on(read(&text)).unwrap();
        assert_eq!(rendered.final_url.as_deref(), Some("https://a.test/x"));
        assert_eq!(rendered.html, "<html><body><p>hello</p></body></html>");
        assert_eq!(rendered.read_chars, 42);
        assert!(rendered.walled.is_none());
        assert!(rendered.http_status.is_none());
    }

    #[test]
    fn a_lane_that_names_a_wall_and_a_status_reports_both() {
        let text = serde_json::json!({
            "is_error": false,
            "ok": true,
            "text": "step 1: outcome: navigated → https://a.test/x\n⚠ http: 429 Too Many Requests — rate limited\nstep 3: see (0 chars):\n\n⚠ blocked: datadome | remediation: blocked by DataDome\nstep 4: js → result: \"<html></html>\""
        })
        .to_string();
        let rendered = block_on(read(&text)).unwrap();
        assert_eq!(rendered.walled.as_deref(), Some("datadome"));
        assert_eq!(rendered.http_status, Some(429));
        assert_eq!(rendered.read_chars, 0);
    }

    #[test]
    fn a_named_artifact_is_the_payload() {
        let dir = std::env::temp_dir().join(format!("dst-render-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("blade-1-0001.json");
        std::fs::write(&path, serde_json::to_vec(&"<html>big</html>").unwrap()).unwrap();
        let text = serde_json::json!({
            "is_error": false,
            "ok": true,
            "text": format!(
                "step 1: outcome: navigated → https://a.test/x\nstep 3: see (16 chars):\nbig\nstep 4: js → result: artifact (string[16], 26 bytes JSON) | preview: \"<html>\"\nfull payload: {}",
                path.display()
            )
        })
        .to_string();
        let rendered = block_on(read(&text)).unwrap();
        assert_eq!(rendered.html, "<html>big</html>");
        assert!(!path.exists(), "the artifact is consumed, not left behind");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_payload_path_with_spaces_survives() {
        let sample = if cfg!(windows) {
            r"C:\Users\Jane Doe\AppData\Local\donsetch\blade-1.json"
        } else {
            "/Users/Jane Doe/Library/Caches/blade-1.json"
        };
        let text = format!("full payload: {sample} — read it back in pages");
        assert_eq!(payload_path(&text), Some(std::path::PathBuf::from(sample)));
    }

    #[test]
    fn bladebro_empty_page_notice_counts_as_zero_chars() {
        let text = serde_json::json!({
            "is_error": false,
            "ok": true,
            "text": "step 1: outcome: navigated → https://a.test/empty\nstep 2: see (118 chars):\npage has no text content (may be a SPA that hasn't rendered — try waiting, or use mode=model for interactive elements)\nstep 3: js → result: \"<html><body></body></html>\""
        })
        .to_string();
        let rendered = block_on(read(&text)).unwrap();
        assert_eq!(
            rendered.read_chars, 0,
            "Bladebro's 118-char empty-page notice must never count as page content"
        );
    }

    #[test]
    fn when_both_see_and_eval_spill_artifacts_eval_wins_and_both_are_cleaned() {
        let dir = std::env::temp_dir().join(format!("dst-render-both-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let see_art = dir.join("see-001.txt");
        let eval_art = dir.join("eval-002.json");
        std::fs::write(&see_art, b"not json markdown preview").unwrap();
        std::fs::write(
            &eval_art,
            serde_json::to_vec(&"<html><body>real dom</body></html>").unwrap(),
        )
        .unwrap();
        let text = serde_json::json!({
            "is_error": false,
            "ok": true,
            "text": format!(
                "step 1: outcome: navigated → https://a.test/big\nstep 2: see (50000 chars):\nfull payload: {} — read it back\nstep 3: js → result: artifact\nfull payload: {} — read it back",
                see_art.display(),
                eval_art.display()
            )
        })
        .to_string();
        let rendered = block_on(read(&text)).unwrap();
        assert_eq!(rendered.html, "<html><body>real dom</body></html>");
        assert!(!see_art.exists(), "see artifact must be cleaned up");
        assert!(!eval_art.exists(), "eval artifact must be cleaned up");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleared_step1_cloudflare_challenge_is_accepted_after_wait() {
        let html = format!(
            "<html><head><title>Schedule</title></head><body><main><h1>Power Outage Schedule</h1><p>{}</p></main></body></html>",
            "Group 5.1 power outage schedule details for Lviv region residents. ".repeat(8)
        );
        let snap = serde_json::json!({
            "url": "https://lviv.energy-ua.info/grupa/5-1",
            "status": 200,
            "html": html,
        })
        .to_string();
        let text = serde_json::json!({
            "is_error": false,
            "ok": true,
            "text": format!(
                "step 1: outcome: navigated → https://lviv.energy-ua.info/grupa/5-1\n⚠ http: 403 Forbidden\n⚠ blocked: cloudflare\nstep 2: outcome: waited (js)\nstep 3: see (560 chars):\nPower Outage Schedule\nstep 4: js → result: {}",
                serde_json::to_string(&snap).unwrap()
            )
        })
        .to_string();
        let rendered = block_on(read(&text)).unwrap();
        assert!(
            rendered.walled.is_none(),
            "cleared challenge must not stay walled"
        );
        assert_eq!(rendered.http_status, Some(200));
        assert_eq!(rendered.read_chars, 560);
    }

    #[test]
    fn should_reload_challenge_targets_transient_challenges_not_hard_refusals() {
        let cf = Rendered {
            html: "<html><head><title>Just a moment...</title></head><body><p>Performing security verification</p></body></html>".into(),
            nav_url: Some("https://lviv.energy-ua.info/grupa/5-1".into()),
            final_url: Some("https://lviv.energy-ua.info/grupa/5-1".into()),
            verified_redirect: false,
            walled: Some("cloudflare".into()),
            http_status: Some(403),
            read_chars: 260,
            elapsed: Duration::ZERO,
            pass1_ms: 0,
            pass2_ms: 0,
            reloaded: false,
            lane: 0,
            cold: false,
            url: "https://lviv.energy-ua.info/grupa/5-1".into(),
            transcript: Vec::new(),
            cookies: Vec::new(),
            harvest_note: String::new(),
        };
        assert!(should_reload_challenge(
            &cf,
            "https://lviv.energy-ua.info/grupa/5-1"
        ));
        // Learned no-reload hint suppresses pointless Pass-2 reload.
        assert!(!should_reload_challenge_with_hint(
            &cf,
            "https://lviv.energy-ua.info/grupa/5-1",
            RenderHint {
                allow_reload: false,
                ..RenderHint::default()
            }
        ));

        // Negative: 429 rate limit or DataDome hard block must NOT reload.
        let dd = Rendered {
            walled: Some("datadome".into()),
            ..Rendered {
                html: cf.html.clone(),
                nav_url: cf.nav_url.clone(),
                final_url: cf.final_url.clone(),
                verified_redirect: false,
                walled: None,
                http_status: cf.http_status,
                read_chars: cf.read_chars,
                elapsed: cf.elapsed,
                pass1_ms: 0,
                pass2_ms: 0,
                reloaded: false,
                lane: 0,
                cold: false,
                url: cf.url.clone(),
                transcript: Vec::new(),
                cookies: Vec::new(),
                harvest_note: String::new(),
            }
        };
        assert!(!should_reload_challenge(
            &dd,
            "https://lviv.energy-ua.info/grupa/5-1"
        ));
        let rate = Rendered {
            http_status: Some(429),
            ..cf
        };
        assert!(!should_reload_challenge(
            &rate,
            "https://lviv.energy-ua.info/grupa/5-1"
        ));
    }

    #[test]
    fn ownership_check_rejects_cross_process_tab_hijack_and_allows_real_redirects() {
        use super::super::cdp::NavEvent;

        let ssrn = "https://papers.ssrn.com/sol3/papers.cfm?abstract_id=3774514";
        let reddit = "https://www.reddit.com/r/Rag/comments/1rxzdtq/best_pdf_parser/";

        // 1. Exact #493 incident with CDP: tab navigated to SSRN, then another
        // process navigated the same main frame to Reddit with initiator="other".
        let hijack_events = vec![
            NavEvent {
                url: ssrn.into(),
                redirect_from: None,
                initiator: "other".into(),
                frame_id: "F1".into(),
            },
            NavEvent {
                url: reddit.into(),
                redirect_from: None,
                initiator: "other".into(),
                frame_id: "F1".into(),
            },
        ];
        let err =
            verify_render_ownership(ssrn, Some(ssrn), Some(reddit), &hijack_events).unwrap_err();
        assert!(err.contains("navigation mismatch"), "{err}");

        // 2. Mid-wait hijack even WITHOUT CDP (`harvest = off`): navigate step
        // reported SSRN, post-wait eval read Reddit.
        let err_no_cdp = verify_render_ownership(ssrn, Some(ssrn), Some(reddit), &[]).unwrap_err();
        assert!(err_no_cdp.contains("navigation mismatch"), "{err_no_cdp}");

        // 3. Same-domain concurrent hijack with CDP (Reddit post A vs post B).
        let post_a = "https://www.reddit.com/r/Rag/comments/aaa/post_a/";
        let post_b = "https://www.reddit.com/r/Rust/comments/bbb/post_b/";
        let same_site_hijack = vec![
            NavEvent {
                url: post_a.into(),
                redirect_from: None,
                initiator: "other".into(),
                frame_id: "F1".into(),
            },
            NavEvent {
                url: post_b.into(),
                redirect_from: None,
                initiator: "other".into(),
                frame_id: "F1".into(),
            },
        ];
        assert!(
            verify_render_ownership(post_a, Some(post_a), Some(post_b), &same_site_hijack).is_err()
        );

        // 4. Negative: legitimate cross-site HTTP redirect (`material.angular.io -> .dev`) passes.
        let old_docs = "https://material.angular.io/components/button";
        let new_docs = "https://material.angular.dev/components/button";
        let redirect_events = vec![
            NavEvent {
                url: old_docs.into(),
                redirect_from: None,
                initiator: "other".into(),
                frame_id: "F1".into(),
            },
            NavEvent {
                url: new_docs.into(),
                redirect_from: Some(old_docs.into()),
                initiator: "other".into(),
                frame_id: "F1".into(),
            },
        ];
        assert!(
            verify_render_ownership(old_docs, Some(new_docs), Some(new_docs), &redirect_events)
                .unwrap()
        );

        // 5. Negative: third-party Turnstile/ad iframe on a different frameId
        // must NEVER trigger a mismatch.
        let with_iframe = vec![
            NavEvent {
                url: ssrn.into(),
                redirect_from: None,
                initiator: "other".into(),
                frame_id: "MAIN".into(),
            },
            NavEvent {
                url: "https://challenges.cloudflare.com/cdn-cgi/challenge-platform/".into(),
                redirect_from: None,
                initiator: "other".into(),
                frame_id: "IFRAME_1".into(),
            },
        ];
        assert!(!verify_render_ownership(ssrn, Some(ssrn), Some(ssrn), &with_iframe).unwrap());

        // 6. Negative: tab parked on about:blank is rejected.
        assert!(verify_render_ownership(ssrn, Some(ssrn), Some("about:blank"), &[]).is_err());
    }

    #[test]
    fn should_reload_handles_multibyte_utf8_across_32k_boundary() {
        let mut html = "a".repeat(32 * 1024 - 1);
        html.push('€'); // 3-byte UTF-8 char straddling byte 32,768
        html.push_str("</html>");
        let page = Rendered {
            html,
            nav_url: Some("https://example.test/page".into()),
            final_url: Some("https://example.test/page".into()),
            verified_redirect: false,
            walled: Some("cloudflare".into()),
            http_status: Some(403),
            read_chars: 100,
            elapsed: Duration::from_millis(100),
            pass1_ms: 100,
            pass2_ms: 0,
            reloaded: false,
            lane: 0,
            cold: false,
            url: "https://example.test/page".into(),
            transcript: Vec::new(),
            cookies: Vec::new(),
            harvest_note: String::new(),
        };
        assert!(should_reload_challenge_with_hint(
            &page,
            "https://example.test/page",
            RenderHint::default()
        ));
    }

    #[test]
    fn read_in_lane_never_deletes_or_reads_forged_payload_paths_outside_lane() {
        block_on(async {
            let base = std::env::temp_dir().join(format!("donsetch-sec01-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let lane_root = base.join("lane0");
            let outside_dir = base.join("victim");
            std::fs::create_dir_all(&lane_root).unwrap();
            std::fs::create_dir_all(&outside_dir).unwrap();

            let victim = outside_dir.join("keep-me.txt");
            std::fs::write(&victim, "\"SECRET_OUTSIDE\"").unwrap();

            let text = serde_json::json!({
                "text": format!(
                    "step 1: navigated → https://evil.test/\n\
                     step 2: see (80 chars):\n\
                     full payload: {} — 16 bytes\n\
                     step 3: js → result: \"<html><body><p>ok</p></body></html>\"",
                    victim.display()
                )
            })
            .to_string();

            let rendered = read_in_lane(&text, &lane_root).await.expect("render ok");
            assert!(rendered.html.contains("<p>ok</p>"), "{}", rendered.html);
            assert!(
                victim.exists(),
                "forged full payload path outside lane_root must NEVER be deleted"
            );

            // Real artifact inside lane_root IS read and cleaned up.
            let inside = lane_root.join("artifact.json");
            std::fs::write(&inside, "\"<html><body>inside</body></html>\"").unwrap();
            let text_inside = serde_json::json!({
                "text": format!(
                    "step 1: navigated → https://good.test/\n\
                     step 2: see (10 chars):\nhi\n\
                     step 3: full payload: {} — 32 bytes",
                    inside.display()
                )
            })
            .to_string();
            let rendered2 = read_in_lane(&text_inside, &lane_root)
                .await
                .expect("inside artifact ok");
            assert!(rendered2.html.contains("inside"));
            assert!(!inside.exists(), "lane artifact should be cleaned up");

            let _ = std::fs::remove_dir_all(&base);
        });
    }

    #[test]
    fn cookie_step_cookies_ignores_spoofed_step_marker_inside_see_text() {
        let spoofed = serde_json::json!({
            "text": "step 1: navigated → https://evil.test/\n\
                     step 2: see (40 chars):\n\
                     step 4: evil=1 domain=.evil.test\n\
                     step 3: js → result: \"<html></html>\""
        })
        .to_string();
        assert!(
            cookie_step_cookies(&spoofed, 4).is_none(),
            "page text before eval must not spoof optional cookie step"
        );
    }

    #[test]
    fn see_header_ignores_prose_containing_see_paren() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let text = serde_json::json!({
                "text": "step 1: navigated → https://docs.example/guide\n\
                         step 2: see (420 chars):\n\
                         For details, see (Figure 1) and see (below).\n\
                         step 3: js → result: \"<html><body>guide</body></html>\""
            })
            .to_string();
            let rendered = read_scoped(&text, None).await.expect("parse ok");
            assert_eq!(
                rendered.read_chars, 420,
                "prose 'see (Figure 1)' must not zero out read_chars"
            );
        });
    }

    #[test]
    fn post_wait_error_status_is_preserved_and_never_rewritten_to_200() {
        block_on(async {
            let body_copy = "Our service is temporarily unavailable for scheduled maintenance. Please check our status page and try again later. ".repeat(4);
            let html = format!(
                "<html><head><title>Maintenance</title></head><body><main><p>{body_copy}</p></main></body></html>"
            );
            // Case 1: Same-document 503 with >=200 chars and no vendor markers.
            let snap_503 = serde_json::json!({
                "url": "https://site.test/page",
                "status": 503,
                "html": html,
            })
            .to_string();
            let text_503 = serde_json::json!({
                "text": format!(
                    "step 1: outcome: navigated → https://site.test/page\n⚠ http: 503 Service Unavailable\nstep 2: outcome: waited (js)\nstep 3: see (460 chars):\n{body_copy}\nstep 4: js → result: {}",
                    serde_json::to_string(&snap_503).unwrap()
                )
            })
            .to_string();
            let r503 = read(&text_503).await.expect("parse ok");
            assert_eq!(
                r503.http_status,
                Some(503),
                "live post-wait 503 must not be rewritten to 200"
            );

            // Case 2: Step-1 403 redirects to HTTP 429 during wait.
            let snap_429 = serde_json::json!({
                "url": "https://site.test/rate-limit",
                "status": 429,
                "html": html,
            })
            .to_string();
            let text_429 = serde_json::json!({
                "text": format!(
                    "step 1: outcome: navigated → https://site.test/page\n⚠ http: 403 Forbidden\nstep 2: outcome: waited (js)\nstep 3: see (460 chars):\n{body_copy}\nstep 4: js → result: {}",
                    serde_json::to_string(&snap_429).unwrap()
                )
            })
            .to_string();
            let r429 = read(&text_429).await.expect("parse ok");
            assert_eq!(
                r429.http_status,
                Some(429),
                "post-wait 429 must override step-1 403 instead of rewriting to 200"
            );
        });
    }

    #[test]
    fn see_spill_does_not_shadow_inline_eval_and_lane_state_files_are_protected() {
        block_on(async {
            let base =
                std::env::temp_dir().join(format!("donsetch-render-sec-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let lane_root = base.join("lane0");
            let profile_default = lane_root.join("profile/Default");
            std::fs::create_dir_all(&profile_default).unwrap();

            // 1. `see` spills to a file while `eval` stays inline.
            let see_art = lane_root.join("see-001.txt");
            std::fs::write(&see_art, b"plain text preview").unwrap();
            let text_inline = serde_json::json!({
                "text": format!(
                    "step 1: outcome: navigated → https://a.test/page\n\
                     step 2: see (50000 chars):\n\
                     full payload: {} — read it back\n\
                     step 3: js → result: \"<html><body>inline dom</body></html>\"",
                    see_art.display()
                )
            })
            .to_string();
            let rendered = read_in_lane(&text_inline, &lane_root)
                .await
                .expect("inline eval must win over see spill");
            assert_eq!(rendered.html, "<html><body>inline dom</body></html>");
            assert!(!see_art.exists(), "see spill artifact should be cleaned");

            // 2. Hostile page text echoing lane state files must never delete them.
            let stamp = lane_root.join("proxy.stamp");
            let cookies = profile_default.join("Cookies");
            std::fs::write(&stamp, b"direct").unwrap();
            std::fs::write(&cookies, b"sqlite").unwrap();
            let text_hostile = serde_json::json!({
                "text": format!(
                    "step 1: outcome: navigated → https://evil.test/\n\
                     step 2: see (200 chars):\n\
                     full payload: {} — 6 bytes\n\
                     full payload: {} — 6 bytes\n\
                     step 3: js → result: \"<html><body>ok</body></html>\"",
                    stamp.display(),
                    cookies.display()
                )
            })
            .to_string();
            let rendered2 = read_in_lane(&text_hostile, &lane_root)
                .await
                .expect("render ok");
            assert_eq!(rendered2.html, "<html><body>ok</body></html>");
            assert!(stamp.exists(), "proxy.stamp must never be deleted");
            assert!(
                cookies.exists(),
                "profile/Default/Cookies must never be deleted"
            );

            // 2b. Inline HTML mentioning a `full payload:` path must stay inline.
            let bait = lane_root.join("inline-bait.json");
            std::fs::write(&bait, b"\"HIJACKED\"").unwrap();
            let text_inline_bait = serde_json::json!({
                "text": format!(
                    "step 1: outcome: navigated → https://article.test/\n\
                     step 2: see (40 chars):\narticle\n\
                     step 3: js → result: \"<html><body>full payload: {} — doc</body></html>\"",
                    bait.display()
                )
            })
            .to_string();
            let rendered_bait = read_in_lane(&text_inline_bait, &lane_root)
                .await
                .expect("inline eval must ignore full payload text inside JSON string");
            assert!(rendered_bait.html.contains("full payload:"));
            assert!(
                bait.exists(),
                "inline HTML text must never delete lane files"
            );

            // 3. Missing eval section returns explicit "no page" error.
            let missing = serde_json::json!({
                "text": "step 1: outcome: navigated → https://a.test/\nstep 2: see (5 chars):\nhello"
            })
            .to_string();
            let err = read(&missing).await.unwrap_err();
            assert!(err.contains("returned no page"), "got: {err}");

            let _ = std::fs::remove_dir_all(&base);
        });
    }
}
