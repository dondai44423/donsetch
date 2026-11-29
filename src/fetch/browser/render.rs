//! One render: the command a lane runs, and the reading of what came back.
//!
//! The lane does the deciding. Bladebro already knows how a page announces
//! itself — its own settle/element/js conditions, its own read, its own report
//! of what blocked it — and it is the tool that will keep getting better at it
//! (stealth updates, one-click challenge handling). So this module does not
//! re-implement readiness: it sends one plan that asks the lane to wait for the
//! page to stop being an interstitial, read it, and hand back the DOM, and then
//! it reads the receipts.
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
    "const head = t.slice(0, 800).toLowerCase();",
    "const hasFrame = !!document.querySelector(",
    "'iframe[src*=\"captcha-delivery\"],iframe[src*=\"datadome\"],iframe[src*=\"challenges.cloudflare\"],iframe[src*=\"turnstile\"],iframe[src*=\"hcaptcha\"]'",
    ");",
    "const nav = performance.getEntriesByType('navigation')[0];",
    "const st = nav ? nav.responseStatus : 0;",
    "if (!hasFrame && (st === 429 || st === 404 || st === 410 || st >= 500)) return true;",
    "if (!hasFrame && t.length === 0 && document.scripts.length === 0) return true;",
    "if (!hasFrame && /access denied|you don't have permission|request unsuccessful|too many requests|error 1020|sorry, you have been blocked|pardon our interruption|403 forbidden|reference #[0-9a-f.]+/.test(head)) return true;",
    "if (t.length < 200) return false;",
    "return !/verifying you are human|verify your session|just a moment|checking your browser|attention required|are you a robot|enable javascript and cookies/.test(head);",
    "})()"
);

/// What one render produced.
#[derive(Debug)]
pub struct Rendered {
    /// The live DOM as the browser had it (`<html>` and all).
    pub html: String,
    /// The URL the page ended on (after redirects), when the lane named one.
    pub final_url: Option<String>,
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

/// The plan for one render: navigate natively (preserving Bladebro's full
/// stealth stack — never blocking images, fonts, or anti-bot telemetry), wait
/// briefly only for transient auto-clearing checks, read, and take the DOM.
///
/// `force_reload` prepends `about:blank` only when the lane's warm tab is
/// already sitting on `url` (where Bladebro would short-circuit `navigate` with
/// `already here`).
pub fn plan(url: &str, page_budget: Duration, force_reload: bool) -> String {
    // Bladebro's own `navigate` already handles load settle and native stealth
    // checks; this wait is only a tight safety net (4–7 s) for checks that clear
    // 2–5 s after first paint, while terminal hard blocks exit in 0 ms via READY.
    let seconds = page_budget.as_secs().clamp(4, 7);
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
        "js": "document.documentElement.outerHTML",
        "slim": true,
    }));
    Value::Array(steps).to_string()
}

/// Read a `bladebro run --json` result.
pub async fn read(text: &str) -> Result<Rendered, String> {
    let envelope: Value = serde_json::from_str(text)
        .map_err(|error| format!("bladebro answered something that is not JSON: {error}"))?;
    let body = envelope
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| "bladebro's answer carried no text".to_string())?;

    let final_url = last_line_after(body, "navigated → ")
        .filter(|url| url.starts_with("http"))
        .map(str::to_string);
    let walled = line_after(body, "⚠ blocked: ").map(|vendor| {
        vendor
            .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
            .next()
            .unwrap_or("unknown")
            .to_string()
    });
    let http_status = line_after(body, "⚠ http: ")
        .and_then(|line| line.split_whitespace().next())
        .and_then(|code| code.parse().ok());
    let raw_read_chars = body
        .split_once("see (")
        .and_then(|(_, rest)| rest.split_once(" chars)"))
        .and_then(|(count, _)| count.trim().parse().ok())
        .unwrap_or(0);
    // Bladebro's own empty-page notice ("page has no text content (may be a SPA…)")
    // is 118 chars long and gets counted in `see (118 chars):` even when the page
    // had zero text; treat it honestly as 0 chars.
    let read_chars = if body
        .split_once("see (")
        .is_some_and(|(_, rest)| rest.contains("page has no text content"))
    {
        0
    } else {
        raw_read_chars
    };

    // Always clean up every artifact Bladebro wrote in this run (including a
    // `see` artifact if both `see` and `eval` spilled), and read the LAST
    // `full payload:` path (which belongs to the final `eval outerHTML` step).
    let artifacts = all_payload_paths(body);
    let eval_artifact = artifacts.last().cloned();
    let html_res: Result<String, String> = match eval_artifact {
        // A big DOM is not stuffed through the command's stdout: the lane writes
        // it to an artifact and names the file, which donsetch reads directly
        // (the lane's data root is donsetch's own directory).
        Some(path) => match tokio::fs::read(&path).await {
            Ok(raw) => serde_json::from_slice::<String>(&raw)
                .map_err(|error| format!("the render artifact is not a JSON string: {error}")),
            Err(error) => Err(format!("cannot read the render artifact: {error}")),
        },
        None => match body
            .rsplit("js → result: ")
            .next()
            .map(|rest| rest.lines().next().unwrap_or_default())
        {
            Some(encoded) => serde_json::from_str::<String>(encoded.trim())
                .map_err(|error| format!("the rendered DOM is not readable: {error}")),
            None => Err(format!("the render returned no page: {}", body.trim())),
        },
    };
    for path in artifacts {
        let _ = tokio::fs::remove_file(&path).await;
    }
    let html = html_res?;

    if html.len() > RENDER_MAX {
        return Err(format!(
            "the rendered document is {} bytes, past the {RENDER_MAX}-byte ceiling",
            html.len()
        ));
    }
    Ok(Rendered {
        html,
        final_url,
        walled,
        http_status,
        read_chars,
        elapsed: Duration::ZERO,
        lane: 0,
        cold: false,
        url: String::new(),
        transcript: Vec::new(),
        cookies: Vec::new(),
        harvest_note: String::new(),
    })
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
            "the wait is a tight safety net, not a 20s stall"
        );
        assert_eq!(steps[2]["action"], "see");
        assert_eq!(steps[2]["mode"], "content");
        assert_eq!(steps[3]["action"], "eval");
        assert!(steps[3]["js"].as_str().unwrap().contains("outerHTML"));

        let reload_plan: Value = serde_json::from_str(&super::plan(
            "https://a.test/x",
            page_budget(Duration::from_secs(40)),
            true,
        ))
        .unwrap();
        let reload_steps = reload_plan.as_array().unwrap();
        assert_eq!(reload_steps.len(), 5);
        assert_eq!(reload_steps[0]["url"], "about:blank");
        assert_eq!(reload_steps[1]["url"], "https://a.test/x");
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
}
