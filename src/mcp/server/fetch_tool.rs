//! The fetch tool handler: dispatch, URL/handle resolution,
//! multi-fetch batching, single fetch + wall handling (the optional
//! unlocker), OCR, page history + link handles, and the result
//! envelope assembly.

use serde_json::{Value, json};

use super::*;
use crate::egress::request_route::RequestRoute;
use crate::fetch::browser::trace::btrace;
use crate::fetch::guards::display_fetch_url;

const LIST_TIP: &str = "If you need the full list, scroll through the results in Bladebro (if installed) or another available agent browser.";

fn unread_list_error(url: &str, trace: &Trace) -> Value {
    tool_error_structured(
        format!("No results were readable at {url}. The list may still be loading."),
        "transient",
        Some(json!({
            "url": url,
            "verdict": "Incomplete",
            "next_action": LIST_TIP,
            "escalation": trace.value(),
        })),
    )
}

/// State selected once for the whole call.
struct FetchCall {
    session_stamp: String,
    route: RequestRoute,
}

async fn fetch_with_budget(
    daemon: &Arc<Daemon>,
    args: &Value,
    url: &str,
    deadline: Option<std::time::Duration>,
    ctx: Option<&mut ToolCtx>,
) -> Value {
    let started = std::time::Instant::now();
    let witness = Arc::new(std::sync::Mutex::new(Vec::new()));
    // The encounter plans inside the caller's deadline (`fetch::v5`); without
    // one it keeps its own budget.
    let until = started + deadline.unwrap_or(std::time::Duration::from_secs(86_400));
    let fetch_id = crate::fetch::browser::trace::next_fetch_id();
    if crate::fetch::browser::trace::on() {
        crate::fetch::browser::trace::write_as(
            &format!("f{fetch_id}"),
            format_args!(
                "fetch: start {} (tier2 {:?}, deadline {:?})",
                display_fetch_url(url),
                args.get("tier2"),
                deadline
            ),
        );
    }
    let mut result = FETCH_TRACE
        .scope(
            witness.clone(),
            run_with_budget(
                Box::pin(
                    crate::fetch::browser::trace::FETCH_ID.scope(
                        fetch_id,
                        crate::fetch::layer::CALLER_DEADLINE
                            .scope(until, fetch_single(daemon, args, url)),
                    ),
                ),
                deadline,
                ctx,
                || {
                    let prior = witness
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .clone();
                    let mut result = deadline_error(display_fetch_url(url));
                    fold_trace_into_result(&mut result, prior);
                    result
                },
            ),
        )
        .await;
    let trace = witness
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    drop(trace);
    // Only the final reply knows whether a page window survived projection
    // and history processing. Never replace an existing recovery instruction.
    if let Some(state) = result.get_mut("structuredContent")
        && let Some(next) = state["next_offset"].as_u64()
        && (state.get("next_action").is_none() || state["next_action"] == LIST_TIP)
        && state["ok"] != false
        && !["focus", "section", "must_contain"]
            .iter()
            .any(|k| !args[*k].is_null())
        && args["toc"] != true
        && args["since_last"] != true
    {
        let option = if daemon.cli {
            format!("--offset {next}")
        } else {
            format!("offset={next}")
        };
        state["next_action"] = json!(if state["next_action"] == LIST_TIP {
            format!("Continue the loaded items with {option}. {LIST_TIP}")
        } else if daemon.cli {
            format!("continue with {option}, or start a new read with --focus or --toc")
        } else {
            format!("continue with {option}, or start a new read with focus or toc=true")
        });
    }
    if link_mode(args) != LinkMode::Off {
        result["structuredContent"]["budget_scope"] =
            json!("rendered markdown, including link markup");
    }
    if let Some(debug) = result.pointer_mut("/_meta/com.donsetch~1fetch-debug") {
        debug["elapsed_ms"] = json!(started.elapsed().as_millis());
    }
    result
}

pub(super) async fn fetch_tool(
    daemon: &Arc<Daemon>,
    args: &Value,
    mut ctx: Option<ToolCtx>,
) -> Value {
    let deadline = args
        .get("deadline_ms")
        .and_then(Value::as_u64)
        .map(|ms| std::time::Duration::from_millis(ms.clamp(1, 600_000)));
    // url is one URL/handle or an array of up to 12: one parallel batch
    // whose max_chars is the total across its pages.
    let urls: Vec<String> = match args.get("url") {
        Some(Value::String(s)) => vec![s.to_string()],
        Some(Value::Array(a)) => {
            if a.iter()
                .any(|value| value.as_str().is_none_or(|s| s.trim().is_empty()))
            {
                return tool_error("fetch: every url array entry must be a non-empty string");
            }
            let v: Vec<String> = a
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect();
            if v.is_empty() {
                return tool_error("fetch: url array is empty");
            }
            if v.len() > 12 {
                return tool_error("fetch: max 12 urls per batch call");
            }
            v
        }
        _ => return tool_error("fetch: url must be http(s)"),
    };
    // Argument mistakes answer before any URL is resolved or fetched.
    if let Err(error) = fetch_view(args) {
        return error;
    }
    if urls.len() == 1 {
        let url = match resolve_fetch_url(daemon, &urls[0]).await {
            Ok(u) => u,
            Err(e) => {
                return e;
            }
        };
        return fetch_with_budget(daemon, args, &url, deadline, ctx.as_mut()).await;
    }
    let budget = args
        .get("max_chars")
        .and_then(Value::as_u64)
        .map_or(BATCH_MAX_CHARS_DEFAULT, |n| {
            (n as usize).clamp(MAX_CHARS_MIN, MAX_CHARS_MAX)
        });
    fetch_multi(daemon, args, urls, budget, deadline, ctx).await
}

/// `max_chars` when the caller sets none: one page.
pub(super) const MAX_CHARS_DEFAULT: usize = 16_000;
/// `max_chars` when the caller sets none: the total of a URL batch.
pub(super) const BATCH_MAX_CHARS_DEFAULT: usize = 48_000;
const MAX_CHARS_MIN: usize = 200;
const MAX_CHARS_MAX: usize = 1_048_576;
/// The most document one read extracts before any view applies. A larger
/// document is cut here, and its views say part of it was not read.
const DOCUMENT_MAX_CHARS: usize = 8 * 1_048_576;

#[cfg(test)]
mod fetch_batch_tests {
    // Nextest isolates daemon state. Match the production runtime's 8 MiB
    // stack: the unoptimized fetch future exceeds libtest's 2 MiB default.
    #[test]
    fn report_audit_batch_keeps_each_invalid_url_as_an_individual_result() {
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(async {
                        let daemon = std::sync::Arc::new(super::Daemon::new().await.unwrap());
                        let result = super::fetch_tool(
                            &daemon,
                            &serde_json::json!({"url":["not-a-url", "also-not-a-url"]}),
                            None,
                        )
                        .await;
                        let rows = result["structuredContent"]["results"].as_array().unwrap();
                        assert_eq!(rows.len(), 2);
                        assert!(
                            rows.iter()
                                .all(|r| r["ok"] == false && r["code"] == "fetch.invalid")
                        );
                        assert_eq!(rows[0]["url"], "not-a-url");
                        assert_eq!(rows[1]["url"], "also-not-a-url");
                    });
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn stringified_arrays_get_shape_error_without_coercion_or_echo() {
        for raw in [
            "[\"https://example.com\", \"https://example.org\"]",
            "  [\"https://a.test\",\"https://b.test\"]",
            "[S88c0S5zH, SGsKUg6Lx]",
            "[x\nforged result",
            "[]",
        ] {
            let error = super::fetch_url_shape_error(raw).expect("stringified array must fail");
            assert_eq!(error["structuredContent"]["ok"], false);
            assert_eq!(error["structuredContent"]["errorKind"], "permanent");
            assert_eq!(error["structuredContent"]["code"], "fetch.invalid");
            assert!(
                error["structuredContent"]["next_action"]
                    .as_str()
                    .unwrap()
                    .contains("real JSON array"),
                "missing real JSON array guidance for {raw}: {error}"
            );
            assert!(
                error["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("stringified array"),
                "missing stringified array diagnostic for {raw}: {error}"
            );
            assert!(
                !error.to_string().contains("forged result"),
                "must not echo raw stringified payload: {error}"
            );
        }
        // Negative controls: valid URLs with brackets and handles pass the shape guard.
        for raw in [
            "https://example.com/?q=[test]",
            "http://[::1]:8080/",
            "S88c0S5zH",
            "@S88c0S5zH",
        ] {
            assert!(
                super::fetch_url_shape_error(raw).is_none(),
                "false positive on valid input: {raw}"
            );
        }
    }

    #[tokio::test]
    async fn resolve_fetch_url_surfaces_stringified_array_diagnostic() {
        let daemon = std::sync::Arc::new(super::Daemon::new().await.unwrap());
        let err = super::resolve_fetch_url(
            &daemon,
            "[\"https://example.com\", \"https://example.org\"]",
        )
        .await
        .expect_err("stringified array must be rejected");
        assert_eq!(err["structuredContent"]["code"], "fetch.invalid");
        assert_eq!(err["structuredContent"]["errorKind"], "permanent");
        assert!(
            err["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("url looks like a stringified array"),
            "got: {err}"
        );
        // Negative control: bracketed query URL still resolves.
        let ok = super::resolve_fetch_url(&daemon, "https://example.com/?q=[test]")
            .await
            .expect("bracketed URL must resolve");
        assert_eq!(ok, "https://example.com/?q=[test]");
    }
}

/// Reject a JSON array encoded inside one string without coercing or echoing
/// the raw input (#390, #488): some models serialize `anyOf: [string, array]`
/// as a single string, and pointing at the shape lets them fix the next call.
fn fetch_url_shape_error(raw: &str) -> Option<Value> {
    raw.trim_start().starts_with('[').then(|| {
        tool_error_structured(
            "fetch: url looks like a stringified array (one string, not a list)",
            "permanent",
            Some(json!({
                "code": "fetch.invalid",
                "next_action": "pass a real JSON array of up to 12 URL/handle strings, or one http(s) URL/handle per call; do not encode the array inside a string",
            })),
        )
    })
}

pub(super) async fn resolve_fetch_url(daemon: &Arc<Daemon>, raw: &str) -> Result<String, Value> {
    let raw = raw.trim();
    if let Some(error) = fetch_url_shape_error(raw) {
        return Err(error);
    }
    let raw = raw
        .strip_prefix('@')
        .filter(|id| crate::handles::is_handle(id))
        .unwrap_or(raw);
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return Ok(raw.to_string());
    }
    // v3 handles: random L/S handles resolve through the
    // handle table (L persisted, S in-memory) before anything else.
    if crate::handles::is_handle(raw) {
        if let Some(resolved) = daemon.handles.lock().await.resolve(raw) {
            if let Ok(parsed) = url::Url::parse(&resolved)
                && matches!(parsed.scheme(), "http" | "https")
            {
                return Ok(resolved);
            }
            return Err(tool_error(format!(
                "fetch: handle {raw} resolved to a non-http(s) URL : refused"
            )));
        }
        return Err(tool_error_structured(
            format!("fetch: handle {raw} is unknown or expired (24h TTL)"),
            "permanent",
            Some(json!({
                "url": raw,
                "next_action": "re-run the search/fetch that produced the handle, or pass the full URL directly",
            })),
        ));
    }
    let raw = display_fetch_url(raw);
    Err(tool_error_structured(
        format!("fetch: url must be http(s), got: {raw}"),
        "permanent",
        Some(
            json!({"url": raw, "code": "fetch.invalid", "next_action": "pass a full http(s) URL or a valid fetch handle"}),
        ),
    ))
}

/// Batch fetch: parallel single fetches composed into one result under
/// the shared `budget` of characters. Small pages stay whole; the budget
/// slices proportional to size, never below a floor. All-failed = honest
/// error; partial = composed result with per-URL status.
pub(super) async fn fetch_multi(
    daemon: &Arc<Daemon>,
    args: &Value,
    urls: Vec<String>,
    budget: usize,
    deadline: Option<std::time::Duration>,
    ctx: Option<ToolCtx>,
) -> Value {
    // Each fetch may use the whole budget; composition slices.
    let mut call_args = args.clone();
    call_args["max_chars"] = json!(budget);
    let progress_parts = ctx.as_ref().map(|c| c.progress_parts());
    // Cancellation must reach every sub-fetch: the batch used to
    // drop the ctx entirely, so a cancelled 12-URL batch kept
    // running every escalation (each holding pool slots) while the
    // client had already moved on. Each sub-fetch watches a clone
    // of the same cancel channel.
    let cancel_rx = ctx.as_ref().map(|c| c.cancel_receiver());
    let completed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n_total = urls.len();
    let futs: Vec<_> = urls
        .iter()
        .map(|u| {
            let a = call_args.clone();
            let d = Arc::clone(daemon);
            let requested = u.clone();
            let dl = deadline;
            let prog = progress_parts.clone();
            let done_counter = Arc::clone(&completed);
            let mut cancel = cancel_rx.clone();
            async move {
                let url = match resolve_fetch_url(&d, &requested).await {
                    Ok(url) => url,
                    Err(error) => {
                        return (requested, error);
                    }
                };
                let v = match cancel.as_mut() {
                    Some(rx) if *rx.borrow() => tool_error("cancelled"),
                    Some(rx) => tokio::select! {
                        v = fetch_with_budget(&d, &a, &url, dl, None) => v,
                        _ = rx.changed() => tool_error("cancelled"),
                    },
                    None => fetch_with_budget(&d, &a, &url, dl, None).await,
                };
                if let Some(p) = &prog {
                    let done = done_counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                    emit_progress(
                        p,
                        done as u64,
                        Some(n_total as u64),
                        &format!("{done}/{n_total} done"),
                    );
                }
                (url, v)
            }
        })
        .collect();
    let (urls, results): (Vec<_>, Vec<_>) = futures_util::future::join_all(futs)
        .await
        .into_iter()
        .map(|(url, result)| (display_fetch_url(&url).to_owned(), result))
        .unzip();

    let is_err = is_failure;
    let md_of = |v: &Value| {
        v.get("content")
            .and_then(Value::as_array)
            .and_then(|items| {
                items.iter().find_map(|item| {
                    (item.get("type").and_then(Value::as_str) == Some("text"))
                        .then(|| item.get("text").and_then(Value::as_str))
                        .flatten()
                })
            })
            .unwrap_or("")
            .to_string()
    };
    // Budget slicing: proportional to returned size, floor 300
    // chars, only when the sum overflows.
    let mut markdowns: Vec<Option<String>> = results
        .iter()
        .map(|r| if is_err(r) { None } else { Some(md_of(r)) })
        .collect();
    let mut sliced_flags = vec![false; results.len()];
    slice_batch_markdowns(&urls, &results, &mut markdowns, budget, &mut sliced_flags);

    render_fetch_batch(&urls, &results, &markdowns, budget, &sliced_flags)
}

/// Compose a batch without repeating page evidence or transport telemetry on
/// model-visible surfaces. Kept pure so partial and all-failed contracts are
/// deterministic unit-test inputs.
pub(super) fn render_fetch_batch(
    urls: &[String],
    results: &[Value],
    markdowns: &[Option<String>],
    budget: usize,
    sliced_flags: &[bool],
) -> Value {
    debug_assert_eq!(urls.len(), results.len());
    debug_assert_eq!(urls.len(), markdowns.len());
    debug_assert_eq!(urls.len(), sliced_flags.len());

    let is_err = is_failure;

    let mut text = String::new();
    let mut starved = vec![false; results.len()];
    let mut ok_count = 0usize;
    let mut non_err_total = 0usize;
    for (i, r) in results.iter().enumerate() {
        if let Some(md) = &markdowns[i] {
            non_err_total += 1;
            let title = batch_title(r);
            let head = if title.is_empty() {
                urls[i].as_str()
            } else {
                title.as_str()
            };
            let body = strip_source_frontmatter(
                md,
                &urls[i],
                (!title.is_empty()).then_some(title.as_str()),
            );
            if sliced_flags[i] && body.trim().is_empty() {
                starved[i] = true;
                continue;
            }
            ok_count += 1;
            text.push_str(&batch_ok_header(i, head, &urls[i]));
            text.push_str(&body);
            text.push_str(BATCH_MEMBER_SEP);
        } else {
            let msg = r
                .pointer("/content/0/text")
                .and_then(Value::as_str)
                .unwrap_or("fetch failed");
            text.push_str(&batch_error_block(i, &urls[i], msg));
        }
    }
    // If every fetched URL was starved to 0 content chars by an impossibly
    // small batch budget, refuse honestly instead of reporting ok:true with 0 chars.
    if non_err_total > 0 && ok_count == 0 {
        let min_recommended = results
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let title = batch_title(r);
                let head = if title.is_empty() {
                    urls[i].as_str()
                } else {
                    title.as_str()
                };
                batch_ok_header(i, head, &urls[i]).len() + BATCH_MEMBER_SEP.len() + 200
            })
            .sum::<usize>();
        return tool_error_structured(
            format!(
                "fetch: max_chars ({budget}) is too small for {} URLs to carry any content (need at least ~{min_recommended} chars)",
                urls.len()
            ),
            "permanent",
            Some(json!({
                "code": "input.budget",
                "budget": budget,
                "url_count": urls.len(),
                "min_recommended_max_chars": min_recommended,
                "next_action": format!(
                    "increase max_chars to at least {min_recommended}, or fetch fewer URLs per batch"
                ),
            })),
        );
    }
    let err_count = results.len() - ok_count;
    let structured_results = results
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let mut o = json!({
                "url": urls[i],
                "ok": !is_err(r) && !starved[i],
            });
            if !is_err(r) && !starved[i] {
                let state = &r["structuredContent"];
                if state.get("content_ok").and_then(Value::as_bool) == Some(false) {
                    o["content_ok"] = json!(false);
                }
                for field in ["next_offset", "next_action", "read_status", "content_complete", "partial", "partial_reason", "items_found", "items_total", "must_contain", "focus", "section", "next_page", "next_page_kind", "lang", "rendered", "transport", "replay_contract", "transcript", "transcript_available"] {
                    if let Some(value) = state.get(field)
                        && !value.is_null()
                    {
                        o[field] = value.clone();
                    }
                }
                for field in ["thin", "cloak_suspected"] {
                    if state.get(field).and_then(Value::as_bool).unwrap_or(false) {
                        o[field] = json!(true);
                    }
                }
                if let Some(changed) = state.get("changed").and_then(Value::as_str)
                    && changed != "new"
                {
                    o["changed"] = json!(changed);
                }
            }
            if starved[i] {
                o["sliced"] = json!(true);
                o["content_ok"] = json!(false);
                o["content_complete"] = json!(false);
                o["read_status"] = json!("partial");
                o["code"] = json!("input.budget");
                o["next_action"] = json!(format!(
                    "max_chars ({budget}) left 0 content chars for this URL; increase max_chars or refetch alone"
                ));
            } else if sliced_flags[i] {
                o["sliced"] = json!(true);
                o["content_complete"] = json!(false);
                o["read_status"] = json!("partial");
                o.as_object_mut().unwrap().remove("next_offset");
                o["next_action"] = json!("refetch this URL alone with the original offset to read content withheld by the batch budget");
            }
            if is_err(r) {
                o["content_ok"] = json!(false);
                o["content_complete"] = json!(false);
                for field in ["read_status", "next_action", "transport", "replay_contract"] {
                    if let Some(value) = r["structuredContent"].get(field) {
                        o[field] = value.clone();
                    }
                }
                o["code"] = r
                    .pointer("/structuredContent/code")
                    .cloned()
                    .unwrap_or_else(|| json!("content.extract"));
                // A denial's kind is the operator's choice and its rule
                // names what fired; neither is inferable from the row.
                // Policy rows only, so every other row keeps its shape.
                if o["code"]
                    .as_str()
                    .is_some_and(|code| code.starts_with("policy.denied."))
                {
                    for field in ["errorKind", "rule"] {
                        if let Some(value) = r["structuredContent"].get(field) {
                            o[field] = value.clone();
                        }
                    }
                }
            }
            o
        })
        .collect::<Vec<_>>();
    // Envelope-level ok: false only when the whole call failed
    // (the all-failed branch below returns an error envelope);
    // per-URL truth rides results[].ok.
    let mut structured = json!({
        "ok": true,
        "ok_count": ok_count,
        "errors": err_count,
        "results": structured_results,
    });
    let debug_results = results
        .iter()
        .enumerate()
        .map(|(index, result)| {
            let fetch_debug = &result["_meta"]["com.donsetch/fetch-debug"];
            let mut item = json!({"url": urls[index]});
            for field in ["fetch", "tokens_est"] {
                if let Some(value) = fetch_debug.get(field)
                    && !value.is_null()
                {
                    item[field] = value.clone();
                }
            }
            item
        })
        .collect::<Vec<_>>();
    let debug = json!({
        "count": results.len(),
        "max_chars": budget,
        "results": debug_results,
    });

    if ok_count == 0 {
        structured["next_action"] =
            json!("inspect the per-URL errors above; retry only transient failures individually");
        // The batch carries the kind its URLs agree on: an all-permanent
        // batch (12 SSRF-refused URLs) must not advertise "safe to
        // retry immediately", and an all-walled one is walled. Mixed
        // kinds, or no kind anywhere = stay conservative (transient).
        let kinds: Vec<&str> = results
            .iter()
            .filter(|v| is_err(v))
            .filter_map(|v| v.get("errorKind").and_then(Value::as_str))
            .collect();
        let kind = agreed(&kinds).unwrap_or("transient");
        // An agreeing code is set explicitly, so it skips the text
        // classifier, which would read the first keyword anywhere in
        // the joined member texts. Mixed codes keep that derivation.
        let codes: Vec<&str> = results
            .iter()
            .filter(|v| is_err(v))
            .map(|v| {
                v.pointer("/structuredContent/code")
                    .and_then(Value::as_str)
                    .unwrap_or("content.extract")
            })
            .collect();
        if let Some(code) = agreed(&codes) {
            structured["code"] = json!(code);
        }
        let mut error = tool_error_structured(
            format!(
                "fetch: all {} urls failed\n\n{}",
                results.len(),
                text.trim_end()
            ),
            kind,
            Some(structured),
        );
        error["_meta"]["com.donsetch/fetch-batch-debug"] = debug;
        return error;
    }
    json!({
        "content": [{"type": "text", "text": text.trim_end()}],
        "structuredContent": structured,
        "_meta": {"com.donsetch/fetch-batch-debug": debug},
    })
}

/// The value every item shares; `None` when the slice is empty or
/// the items differ.
fn agreed<'a>(items: &[&'a str]) -> Option<&'a str> {
    let (first, rest) = items.split_first()?;
    rest.iter().all(|item| item == first).then_some(*first)
}

/// Separator between batch members in the composed document.
const BATCH_MEMBER_SEP: &str = "\n\n---\n\n";

/// The composed header for an OK batch member.
fn batch_ok_header(index: usize, head: &str, url: &str) -> String {
    format!("## [{}] {}\n{}\n\n", index + 1, head, url)
}

/// The composed block for a failed batch member (error text verbatim).
fn batch_error_block(index: usize, url: &str, msg: &str) -> String {
    format!("## [{}] {} : ERROR\n{}\n\n---\n\n", index + 1, url, msg)
}

/// The member title recorded by its fetch ("" when absent).
fn batch_title(v: &Value) -> String {
    v.pointer("/_meta/com.donsetch~1fetch-debug/title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// The in-content marker appended to a budget-sliced member.
fn batch_slice_marker(cut: usize, orig: usize) -> String {
    format!("\n\n*[sliced: {cut}/{orig} chars; refetch alone for rest]*")
}

/// Slice OK batch markdowns to fit the shared budget. Pure so unit
/// tests pin the accounting (fetch_multi composes with
/// render_fetch_batch, which must agree with these helpers).
pub(super) fn slice_batch_markdowns(
    urls: &[String],
    results: &[Value],
    markdowns: &mut [Option<String>],
    budget_chars: usize,
    sliced_flags: &mut [bool],
) {
    // Strip source frontmatter before measuring so the budget accounts for the
    // exact body bytes `render_fetch_batch` emits (never slicing into stripped
    // frontmatter and leaving 0 body chars).
    for (i, m) in markdowns.iter_mut().enumerate() {
        if let Some(md) = m {
            let title = batch_title(&results[i]);
            let body = strip_source_frontmatter(
                md,
                &urls[i],
                (!title.is_empty()).then_some(title.as_str()),
            );
            *md = body;
        }
    }
    let lens: Vec<usize> = markdowns
        .iter()
        .map(|m| m.as_ref().map(|s| s.len()).unwrap_or(0))
        .collect();
    let total: usize = lens.iter().sum();
    let mut fixed = 0usize;
    for (i, r) in results.iter().enumerate() {
        if markdowns[i].is_some() {
            let title = batch_title(r);
            let head = if title.is_empty() {
                urls[i].as_str()
            } else {
                title.as_str()
            };
            fixed += batch_ok_header(i, head, &urls[i]).len() + BATCH_MEMBER_SEP.len();
        } else {
            let msg = r
                .pointer("/content/0/text")
                .and_then(Value::as_str)
                .unwrap_or("fetch failed");
            fixed += batch_error_block(i, &urls[i], msg).len();
        }
    }
    if fixed + total > budget_chars && total > 0 {
        // Charge each sliced member's marker ONCE inside its own allocation
        // (never double-charging a separate SLICE_MARKER_RESERVE in `fixed`).
        let pool = budget_chars.saturating_sub(fixed);
        let n_ok = lens.iter().filter(|&&l| l > 0).count().max(1);
        let fair = pool / n_ok;
        let floor = (pool / n_ok / 4).clamp(120, 4_000).min(fair);
        let mut alloc: Vec<usize> = lens
            .iter()
            .map(|&l| {
                if l == 0 {
                    0
                } else {
                    (pool * l / total).max(floor)
                }
            })
            .collect();
        // Trim the largest allocations down to fit the pool.
        let mut over: i128 = alloc.iter().sum::<usize>() as i128 - pool as i128;
        while over > 0 {
            let (idx, _) = alloc
                .iter()
                .enumerate()
                .filter(|(_i, a)| **a > floor)
                .max_by_key(|(i, a)| (**a as i128, std::cmp::Reverse(*i)))
                .map(|(i, a)| (i, *a))
                .unwrap_or((0, 0));
            let take = (alloc[idx] - floor).min(over as usize);
            if take == 0 {
                break;
            }
            alloc[idx] -= take;
            over -= take as i128;
        }
        for (i, m) in markdowns.iter_mut().enumerate() {
            if let Some(md) = m
                && md.len() > alloc[i]
            {
                let orig = md.len();
                let mut cut = alloc[i];
                // Reserve the marker inside the member's own share so
                // it can never push the batch past its budget.
                for _ in 0..3 {
                    let want = alloc[i].saturating_sub(batch_slice_marker(cut, orig).len());
                    if cut <= want {
                        break;
                    }
                    cut = want;
                }
                while cut > 0 && !md.is_char_boundary(cut) {
                    cut -= 1;
                }
                if cut == 0 {
                    // Never emit a fake "showing 0 of N chars" stub claiming ok:true;
                    // empty string signals `render_fetch_batch` to mark it starved.
                    *m = Some(String::new());
                } else {
                    *m = Some(format!("{}{}", &md[..cut], batch_slice_marker(cut, orig)));
                }
                sliced_flags[i] = true;
            }
        }
    }
}

fn fetch_input(url: &str) -> Result<url::Url, Value> {
    // Full parse up front: an unparseable URL would otherwise flow
    // through the whole pipeline with host="" : poisoning domain
    // profiles and producing confusing late errors.
    let parsed_url = match url::Url::parse(url) {
        Ok(u) => u,
        Err(e) => return Err(tool_error(format!("fetch: invalid URL ({e})"))),
    };
    // Validate the caller's URL before an adapter can remove credentials or
    // rewrite the host. The rewritten endpoint is independently guarded below.
    if let Err(error) = crate::fetch::guards::validate_url_basic(url) {
        // A rule denial is not an SSRF refusal: the explicit code below
        // would outrank the classifier and hide the operator's message.
        if matches!(error, FetchError::Denied { .. }) {
            return Err(policy_error_value(&error, url, None));
        }
        if !parsed_url.username().is_empty() || parsed_url.password().is_some() {
            return Err(tool_error_structured(
                "fetch: URL contains credentials. Basic Auth is unsupported",
                "permanent",
                Some(json!({
                    "code": "guard.ssrf",
                    "next_action": "remove the credentials for a public page or use a separate authenticated browser such as Bladebro",
                })),
            ));
        }
        return Err(tool_error_structured(
            error.to_string(),
            "permanent",
            Some(json!({
                "url": url, "code": "guard.ssrf",
                "next_action": "pass a public http(s) URL without embedded credentials",
            })),
        ));
    }
    Ok(parsed_url)
}

/// An argument mistake: permanent, named, before anything is fetched.
fn args_error(message: impl Into<String>, next_action: &str) -> Value {
    tool_error_structured(
        message.into(),
        "permanent",
        Some(json!({"code": "fetch.args", "next_action": next_action})),
    )
}

/// How a call wants the page's links: as text only, as short handles that
/// `url` accepts, or as the real addresses.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum LinkMode {
    Off,
    Handles,
    Urls,
}

pub(super) fn link_mode(args: &Value) -> LinkMode {
    match args.get("links") {
        Some(Value::Bool(true)) => LinkMode::Urls,
        Some(Value::String(mode)) if mode == "urls" || mode == "true" => LinkMode::Urls,
        Some(Value::String(mode)) if mode == "handles" => LinkMode::Handles,
        _ => LinkMode::Off,
    }
}

/// The extraction options and the agent's view, from the call's arguments.
/// Extraction always reads the whole document; the view projects it.
pub(super) fn fetch_view(args: &Value) -> Result<(ExtractOptions, extract::view::View), Value> {
    use extract::view::{MUST_CONTAIN_MAX_TERMS, Term, View};
    let opts = ExtractOptions {
        include_links: link_mode(args) != LinkMode::Off,
        link_urls: link_mode(args) == LinkMode::Urls,
        max_chars: Some(DOCUMENT_MAX_CHARS),
        ..ExtractOptions::default()
    };
    let text = |name: &str| {
        args.get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    let flag = |name: &str| args.get(name).and_then(Value::as_bool).unwrap_or(false);
    let raw_terms: Vec<String> = match args.get("must_contain") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(one)) => vec![one.clone()],
        Some(Value::Array(many)) => many
            .iter()
            .map(|v| v.as_str().map(String::from))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| {
                args_error(
                    "must_contain: every term must be a string",
                    "pass a string or an array of strings",
                )
            })?,
        Some(_) => {
            return Err(args_error(
                "must_contain must be a string or an array of strings",
                "pass a string or an array of strings",
            ));
        }
    };
    if raw_terms.len() > MUST_CONTAIN_MAX_TERMS {
        return Err(args_error(
            format!("must_contain takes at most {MUST_CONTAIN_MAX_TERMS} terms"),
            "split the terms over several calls",
        ));
    }
    let must_contain = raw_terms
        .iter()
        .map(|t| Term::parse(t))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| args_error(e, "fix the term: a phrase, or a /regex/ with valid syntax"))?;
    let view = View {
        focus: text("focus"),
        section: text("section"),
        toc: flag("toc"),
        must_contain,
        offset: args
            .get("offset")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(1_000_000_000) as usize,
        max_chars: args
            .get("max_chars")
            .and_then(Value::as_u64)
            .map_or(MAX_CHARS_DEFAULT, |n| {
                (n as usize).clamp(MAX_CHARS_MIN, MAX_CHARS_MAX)
            }),
    };
    // Each view answers one question; a combination that would silently
    // drop one of them is refused instead.
    let probe = !view.must_contain.is_empty();
    let conflict = |a: &str, b: &str| {
        args_error(
            format!("{a} and {b} cannot be combined"),
            &format!("drop {b}, or make a second call for it"),
        )
    };
    if probe {
        for (set, name) in [
            (view.focus.is_some(), "focus"),
            (view.toc, "toc"),
            (view.offset > 0, "offset"),
            (flag("since_last"), "since_last"),
        ] {
            if set {
                return Err(conflict("must_contain", name));
            }
        }
    }
    if view.toc && view.focus.is_some() {
        return Err(conflict("toc", "focus"));
    }
    if flag("since_last") {
        for (set, name) in [
            (view.focus.is_some(), "focus"),
            (view.section.is_some(), "section"),
            (view.toc, "toc"),
            (view.offset > 0, "offset"),
        ] {
            if set {
                return Err(conflict("since_last", name));
            }
        }
    }
    Ok((opts, view))
}

/// Fetch one live URL on a route selected once for the whole call.
pub(super) async fn fetch_single(daemon: &Arc<Daemon>, args: &Value, url: &str) -> Value {
    let parsed_url = match fetch_input(url) {
        Ok(parsed) => parsed,
        Err(error) => return error,
    };
    // Preserve persona binding before the pool pick, then freeze that route
    // for the entire call. A related adapter host cannot bind another lane.
    let route = {
        let host = parsed_url.host_str().unwrap_or_default();
        let mut state = daemon.state.lock().await;
        let caps = crate::persona::PersonaCaps::from_profile(daemon.fetcher.profile());
        state.ensure_persona(host, &caps);
        state.ensure_persona_egress(host);
        daemon.fetcher.route_for_fetch(url)
    };
    let call = FetchCall {
        route,
        session_stamp: crate::state::disk_session_stamp().unwrap_or_else(|| "legacy:0".into()),
    };
    let explicit_lang = args
        .get("lang")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let read = crate::fetch::layer::CALLER_LANG.scope(
        explicit_lang,
        Box::pin(fetch_single_inner(daemon, args, url, &call)),
    );
    if args.get("replay_contract").and_then(Value::as_str) != Some("off") {
        return read.await;
    }
    let layer = daemon.fetcher.layer();
    let before = layer.state_snapshot();
    let mut res = crate::fetch::layer::REPLAY_OFF.scope((), read).await;
    let state = &mut res["structuredContent"];
    state["replay_contract"] = json!(layer.settle_replay_off(
        &before,
        url,
        state["url"].as_str().unwrap_or(url),
        state["content_ok"] == true,
    ));
    res
}

/// Classified `rel="next"` link: distinguishes multi-page article pagination
/// (`"pagination"`, e.g. `?page=2`, `/page/2`, pure `<link rel="next">`) from
/// sequential chapter/doc/post navigation (`"navigation"`, e.g. `rel="next chapter"`,
/// `<nav>` next-chapter links on mdBook/Sphinx/arXiv).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NextLink {
    pub url: String,
    pub kind: &'static str,
}

/// v3 F3: find the rel=next pagination/navigation link (rel may carry other
/// tokens, e.g. rel="next chapter"); resolved against `<base href>` or `base`.
#[cfg(test)]
pub(super) fn find_rel_next(html: &str, base: &str) -> Option<String> {
    find_rel_next_classified(html, base).map(|n| n.url)
}

pub(super) fn find_rel_next_classified(html: &str, base: &str) -> Option<NextLink> {
    static REL_SEL: std::sync::LazyLock<scraper::Selector> = std::sync::LazyLock::new(|| {
        scraper::Selector::parse("link[rel], a[rel]").expect("static selector")
    });
    static BASE_SEL: std::sync::LazyLock<scraper::Selector> = std::sync::LazyLock::new(|| {
        scraper::Selector::parse("base[href]").expect("static selector")
    });
    let doc = scraper::Html::parse_document(html);
    let mut resolve_base = url::Url::parse(base).ok()?;
    if let Some(base_el) = doc.select(&BASE_SEL).next()
        && let Some(href) = base_el.value().attr("href")
        && let Ok(joined) = resolve_base.join(href)
        && matches!(joined.scheme(), "http" | "https")
    {
        resolve_base = joined;
    }
    for el in doc.select(&REL_SEL) {
        let rel = el.value().attr("rel").unwrap_or_default();
        let tokens: Vec<String> = rel
            .split_whitespace()
            .map(|t| t.to_ascii_lowercase())
            .collect();
        if !tokens.iter().any(|t| t == "next") {
            continue;
        }
        if let Some(href) = el.value().attr("href")
            && let Ok(joined) = resolve_base.join(href)
            && matches!(joined.scheme(), "http" | "https")
        {
            let url_str = joined.to_string();
            let kind = classify_next_link(&el, &tokens, &url_str);
            return Some(NextLink { url: url_str, kind });
        }
    }
    None
}

fn classify_next_link(
    el: &scraper::ElementRef<'_>,
    rel_tokens: &[String],
    url: &str,
) -> &'static str {
    let lower_url = url.to_ascii_lowercase();
    let url_looks_paginated = lower_url.contains("page=")
        || lower_url.contains("p=")
        || lower_url.contains("/page/")
        || lower_url.contains("/p/")
        || lower_url.contains("offset=")
        || lower_url.contains("cursor=")
        || lower_url.contains("start=");
    if url_looks_paginated {
        return "pagination";
    }
    if rel_tokens
        .iter()
        .any(|t| matches!(t.as_str(), "chapter" | "section" | "subsection"))
    {
        return "navigation";
    }
    let text = el.text().collect::<String>().trim().to_ascii_lowercase();
    let aria = el
        .value()
        .attr("aria-label")
        .or_else(|| el.value().attr("title"))
        .unwrap_or_default()
        .to_ascii_lowercase();
    let label = format!("{text} {aria}");
    if label.contains("chapter")
        || label.contains("next post")
        || label.contains("next article")
        || label.contains("next section")
        || label.contains("next topic")
    {
        return "navigation";
    }
    if label.contains("next page") || label.contains("page ") {
        return "pagination";
    }
    // `<a rel="next">` inside `<nav>`/`<footer>` without a pagination URL
    // pattern is typically sequential chapter/doc navigation (mdBook, Sphinx).
    if el.value().name() == "a" {
        let mut cur = el.parent();
        while let Some(parent) = cur {
            if let Some(pe) = parent.value().as_element()
                && matches!(pe.name(), "nav" | "footer" | "aside")
            {
                let cls = pe.attr("class").unwrap_or_default().to_ascii_lowercase();
                if cls.contains("paginat") || cls.contains("pager") {
                    return "pagination";
                }
                return "navigation";
            }
            cur = parent.parent();
        }
    }
    "pagination"
}

fn fetch_url_rewrite(url: &url::Url, no_adapter: bool) -> Option<(String, &'static str)> {
    crate::adapters::rewrite(url).filter(|_| !no_adapter)
}

/// Whether a failed verdict means the ADAPTER rewrite bought
/// nothing: every non-content verdict, a challenge included. The
/// adapter is an optimization the caller never asked for, and
/// adapter endpoints never render (a `.json` page in a browser is
/// useless), so a refusal there must retry the page the caller
/// asked for (#287: every reddit fetch died on a single `.json`
/// 403 with no second hop and a one-step trail).
fn adapter_hop_failed(verdict: Verdict, adapter_host: bool, no_adapter: bool) -> bool {
    adapter_host && !no_adapter && !matches!(verdict, Verdict::ContentOk)
}

/// Retry the caller's URL without the adapter rewrite, and fold the
/// adapter hop's trail in front of the retry's so the trail reads
/// as ONE story rather than two unrelated hops. The retry runs the
/// full generic pipeline, which handles walls on its own rules
/// (HTML fetch, cookie retry, the optional unlocker).
#[allow(clippy::too_many_arguments)]
async fn adapter_fallback(
    daemon: &Arc<Daemon>,
    args: &Value,
    orig_url: &str,
    trace: &mut Trace,
    action: &str,
    why: &str,
    call: &FetchCall,
) -> Value {
    trace.step("adapter", action, why, 0);
    // Legacy-host caller URLs retry on the content host: `old.`/`np.` serve a
    // login wall to anonymous clients, so the retry there could never succeed.
    let retry_url = url::Url::parse(orig_url)
        .ok()
        .and_then(|u| crate::adapters::reddit_content_url(&u))
        .unwrap_or_else(|| orig_url.to_string());
    let prior = match trace.value() {
        Value::Array(a) => a,
        _ => Vec::new(),
    };
    let mut args2 = args.clone();
    args2["_no_adapter"] = json!(true);
    let mut res = Box::pin(fetch_single_inner(daemon, &args2, &retry_url, call)).await;
    if let Some(sc) = res.pointer_mut("/structuredContent") {
        sc["adapter_fallback"] = json!(true);
    }
    fold_trace_into_result(&mut res, prior);
    res
}

/// Put the adapter hop's steps in front of the retry's own trail.
/// Error envelopes carry the trail in `structuredContent`; success
/// results carry it under `_meta.com.donsetch/fetch-debug`.
fn fold_trace_into_result(res: &mut Value, prior: Vec<Value>) {
    if prior.is_empty() {
        return;
    }
    if let Some(esc) = res
        .pointer_mut("/structuredContent/escalation")
        .and_then(Value::as_array_mut)
    {
        let mut combined = prior;
        combined.append(esc);
        *esc = combined;
        return;
    }
    if let Some(esc) = res
        .pointer_mut("/_meta/com.donsetch~1fetch-debug/escalation")
        .and_then(Value::as_array_mut)
    {
        let mut combined = prior;
        combined.append(esc);
        *esc = combined;
    }
}

#[allow(clippy::field_reassign_with_default)]
async fn fetch_single_inner(
    daemon: &Arc<Daemon>,
    args: &Value,
    url: &str,
    call: &FetchCall,
) -> Value {
    let t0 = std::time::Instant::now();
    let parsed_url = match fetch_input(url) {
        Ok(parsed) => parsed,
        Err(error) => return error,
    };
    let url_host = parsed_url.host_str().unwrap_or("").to_string();

    // Domain intelligence (v3): the adapters registry may rewrite
    // the URL to the site's own structured endpoint (reddit .json,
    // npm/PyPI/crates/Go/RubyGems APIs) : one cheap local request
    // for structured truth. `orig_url` stays the agent-facing
    // identity: history, handles, and display key on it.
    let no_adapter = args
        .get("_no_adapter")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let orig_url = url.to_string();
    let adapter_used: Option<&'static str>;
    let url = match fetch_url_rewrite(&parsed_url, no_adapter) {
        Some((new_url, name)) => {
            adapter_used = Some(name);
            new_url
        }
        None => {
            adapter_used = None;
            url.to_string()
        }
    };
    // Adapter endpoints (registry CDNs, reddit .json) are plain
    // GET targets : never route them at the browser.
    let adapter_host = adapter_used.is_some();

    // Centralized SSRF guard (sync part): scheme, credentials, localhost/private literals.
    // DNS-resolved private addresses are checked at the transport layer.
    if let Err(e) = crate::fetch::guards::validate_url_basic(&url) {
        // A rule on the rewrite target: the SSRF advice below would
        // replace the operator's message.
        if matches!(e, FetchError::Denied { .. }) {
            return policy_error_value(&e, &url, None);
        }
        return tool_error_structured(
            format!("{e}"),
            "permanent",
            Some(json!({
                "url": url,
                "next_action": "private/loopback targets are blocked by design : use a public URL",
            })),
        );
    }
    let (opts, view) = match fetch_view(args) {
        Ok(parsed) => parsed,
        Err(error) => return error,
    };
    let image_text = args
        .get("image_text")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let since_last = args
        .get("since_last")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let transcript_req =
        match crate::adapters::youtube::parse_transcript_arg(args.get("transcript")) {
            Ok(req) => req,
            Err(error) => return tool_error(format!("fetch: {error}")),
        };

    // v5: `actions` was removed with the browser tier. The spec layer
    // answers it first (like `tier`); this guard is the layer under it.
    if args.get("actions").is_some_and(|v| !v.is_null()) {
        return tool_error(
            "fetch: actions was removed: every web_fetch runs the local engine, with no browser drive",
        );
    }

    let host = url_host;
    let tier2_mode = match args.get("tier2").and_then(Value::as_str) {
        Some("force") => CallTier2::Force,
        Some("off") => CallTier2::Off,
        _ => CallTier2::Auto,
    };
    let explicit_lang = args
        .get("lang")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some();

    // === PDF early detection ===
    // If the URL looks like a PDF, always fetch raw bytes and route
    // to the DonSheet engine. The check covers both the `.pdf`
    // suffix and the `/pdf/` path convention (arXiv serves PDFs at
    // /pdf/1706.03762 with no extension).
    let is_pdf_url = crate::fetch::guards::is_pdf_url_like(&url);
    // v4.7 V03: JSON data endpoints (`reddit .json`, API dumps) are
    // terminal at the local fetch : no further pass can improve a
    // structured payload. Same class PDFs and adapter endpoints
    // already follow.
    let is_json_url = is_json_url_like(&url);

    // === Domain state before the fetch ===
    // Remember the real origin scheme (the prober
    // probes the origin, not a guessed https upgrade).
    {
        let scheme = if url.starts_with("http://") {
            "http"
        } else {
            "https"
        };
        let port = url::Url::parse(&url)
            .ok()
            .and_then(|u| u.port_or_known_default())
            .unwrap_or(if scheme == "http" { 80 } else { 443 });
        let mut state = daemon.state.lock().await;
        state.note_origin(&host, scheme, port);
        // Longitudinal identity: mint or validate
        // the domain persona. Coherence drift or quarantine here
        // re-mints automatically.
        let caps = crate::persona::PersonaCaps::from_profile(daemon.fetcher.profile());
        state.ensure_persona(&host, &caps);
    }
    let age = daemon
        .state
        .lock()
        .await
        .human_wall_age(&host, &url, &call.route.id());
    if let Some(age) = age {
        let mut trace = Trace::default();
        trace.step("route", "human-wall-cache", "recent observed refusal", 0);
        return tool_error_structured(
            "this exact URL recently required human verification",
            "walled",
            Some(
                json!({"url":url,"code":"wall.captcha","cached":true,"observed_ago_s":age,
                    "next_action":"complete this verification in an interactive browser session; a new login or route invalidates this short-lived refusal",
                    "escalation":trace.value()}),
            ),
        );
    }
    let mut trace = Trace::default();

    // === YouTube Innertube fast-path ===
    // Fetches structured video metadata (and opt-in timestamped captions) in
    // one compact API round-trip instead of downloading a 1.5 MB HTML shell.
    // Falls back to the generic HTML fetch on any unknown error.
    let mut yt_transcript_meta: Option<Value> = None;
    let mut yt_available_tracks: Vec<String> = Vec::new();
    let mut yt_extracted: Option<extract::Extracted> = None;
    if !no_adapter
        && tier2_mode != CallTier2::Force
        && crate::config::cfg().fetch.adapters
        && crate::adapters::youtube::video_id(&parsed_url).is_some()
        && let Ok(yt_proxy) = call.route.proxy_for(&orig_url)
    {
        let yt_timeout = crate::fetch::layer::CALLER_DEADLINE
            .try_with(|until| until.saturating_duration_since(std::time::Instant::now()))
            .ok()
            .filter(|d| !d.is_zero())
            .map(|d| d.min(std::time::Duration::from_secs(20)))
            .unwrap_or(std::time::Duration::from_secs(15));
        match crate::adapters::youtube::fetch_live(
            &orig_url,
            &transcript_req,
            yt_proxy.as_ref(),
            yt_timeout,
        )
        .await
        {
            crate::adapters::youtube::LiveOutcome::Video(video) => {
                trace.step(
                    "adapter",
                    "youtube-api",
                    if video.cached { "hit" } else { "ok" },
                    video.elapsed_ms,
                );
                yt_transcript_meta = video.transcript_meta;
                yt_available_tracks = video.available_tracks;
                yt_extracted = Some(video.extracted);
            }
            crate::adapters::youtube::LiveOutcome::Unavailable {
                status,
                reason,
                auth_required,
            } => {
                let verdict = if auth_required {
                    Verdict::AuthWall
                } else {
                    Verdict::SoftNotFound
                };
                trace.step("adapter", "youtube-api", &reason, t0.elapsed().as_millis());
                return tool_error_structured(
                    format!("youtube: {reason} ({orig_url})"),
                    "permanent",
                    Some(json!({
                        "url": orig_url,
                        "status": status,
                        "verdict": format!("{verdict:?}"),
                        "next_action": next_action_for(Some(verdict), status, "permanent"),
                        "escalation": trace.value(),
                    })),
                );
            }
            crate::adapters::youtube::LiveOutcome::Fallback => {
                trace.step(
                    "adapter",
                    "youtube-api",
                    "fallback to watch page",
                    t0.elapsed().as_millis(),
                );
            }
        }
    }

    // === The local fetch ===
    let mut out: Option<crate::fetch::client::FetchOutcome> = None;

    // === v3 F1: search→fetch warm handoff ===
    // Enrichment already fetched the top search results : if
    // this URL is one of them, serve that body, skip the
    // network. One-shot (a second fetch goes to the wire for
    // freshness); the rest of the pipeline (extraction, history)
    // runs unchanged on the cached body.
    let mut prewarmed = false;
    // Bind the take() result first: a lock guard in the if-let
    // scrutinee would live across the .await below and make the
    // future !Send.
    let prewarm_entry = if yt_extracted.is_none()
        && !is_pdf_url
        && !since_last
        && !explicit_lang
        && tier2_mode != CallTier2::Force
    {
        daemon
            .searcher
            .prewarms()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take(&orig_url)
            .filter(|entry| entry.outcome.route == call.route)
            // The copy stored by the search can itself be a replay.
            .filter(|entry| !crate::fetch::layer::replay_off() || !is_replay(&entry.outcome))
    } else {
        None
    };
    if let Some(entry) = prewarm_entry {
        prewarmed = true;
        trace.step("prewarm", "search-handoff", "hit", 0);
        // law 6: make the warm handoff observable in `donsetch status`.
        daemon.state.lock().await.note_prewarm_served();
        out = Some(entry.outcome);
    }

    // Recently expanded Reddit thread hit: serves `offset > 0` pagination and
    // repeat reads inside the 5-minute TTL in milliseconds with zero network
    // roundtrips and zero Reddit rate-limit spend.
    if out.is_none()
        && yt_extracted.is_none()
        && !since_last
        && !no_adapter
        && tier2_mode != CallTier2::Force
        && crate::config::cfg().fetch.adapters
        && crate::adapters::reddit_thread::is_reddit_thread_url(&url)
        && let Some((cached_out, rep)) =
            crate::adapters::reddit_thread::cached_outcome(&url, &call.route)
    {
        trace.step(
            "adapter",
            "reddit-expand-cache",
            &format!("hit (spliced={})", rep.spliced),
            0,
        );
        out = Some(cached_out);
    }

    // A render already answered this URL inside its learned per-host window:
    // serve it in microseconds and report its age. `since_last`, `tier2="force"`,
    // sub-hops, PDFs, and proxied reads (which may target a different egress/region)
    // bypass the direct-only render cache.
    let mut rendered_age: Option<u64> = None;
    let direct_route = call.route.proxy_for(&url).ok().flatten().is_none();
    if out.is_none()
        && yt_extracted.is_none()
        && !since_last
        && !is_pdf_url
        && !explicit_lang
        && direct_route
        && crate::config::cfg().browser.tier != crate::config::BrowserTier::Off
        && tier2_mode == CallTier2::Auto
        && args.get("_noscript_hop").is_none()
    {
        let ceiling = crate::config::cfg().browser.render_ttl_secs;
        let effective_ttl = if ceiling > 0 {
            daemon
                .state
                .lock()
                .await
                .browser_memory(&host)
                .effective_render_ttl(ceiling)
        } else {
            0
        };
        if let Some(cached) = crate::fetch::browser::store::fresh(&url, effective_ttl) {
            daemon.state.lock().await.note_browser_render_reused(&host);
            trace.step(
                "tier2",
                "render-cache",
                &format!("{}s old (ttl {}s)", cached.age_secs, effective_ttl),
                0,
            );
            rendered_age = Some(cached.age_secs);
            out = Some(cached_render_outcome(call, cached));
        }
    }

    // Explicit per-call `tier2: "force"` renders directly in the owned browser,
    // bypassing tier 1 and learned host skip policies while respecting the
    // global `browser.tier = off` operator kill-switch.
    if tier2_mode == CallTier2::Force && out.is_none() && yt_extracted.is_none() {
        if crate::config::cfg().browser.tier == crate::config::BrowserTier::Off {
            return tool_error_structured(
                "fetch: tier2=force requested, but tier 2 is disabled globally",
                "permanent",
                Some(json!({
                    "url": url,
                    "code": "browser.disabled",
                    "next_action": "enable tier 2 with `donsetch browser on`, or omit tier2=\"force\"",
                    "escalation": trace.value(),
                })),
            );
        }
        let Some(tier) = crate::fetch::browser::ensure_tier().await else {
            return tool_error_structured(
                "fetch: tier2=force requested, but no Bladebro browser binary is installed",
                "permanent",
                Some(json!({
                    "url": url,
                    "code": "browser.unavailable",
                    "next_action": "install Bladebro with `donsetch browser install`, or omit tier2=\"force\"",
                    "escalation": trace.value(),
                })),
            );
        };
        trace.step(
            "tier2",
            "force",
            "caller requested direct browser render",
            0,
        );
        let budget = browser_budget();
        btrace!("fetch: tier2=force render for {url}");
        let rendered = match tier.render(&url, budget).await {
            Ok(rendered) => rendered,
            Err(error) => {
                trace.step("tier2", "render-error", &format!("failed: {error}"), 0);
                return tool_error_structured(
                    format!("browser render failed at {url}: {error}"),
                    "transient",
                    Some(json!({
                        "url": url,
                        "code": "browser.error",
                        "next_action": "retry with a higher deadline_ms, or try tier2=\"auto\"",
                        "escalation": trace.value(),
                    })),
                );
            }
        };
        if let Some(outcome) =
            finish_render(daemon, &host, &url, call, rendered, None, &mut trace).await
        {
            out = Some(outcome);
        } else if trace.ran("tier2", "empty-list") {
            return unread_list_error(&url, &trace);
        } else {
            if let Some(v3) = try_bypass(daemon, &url, &opts, &view, &mut trace).await {
                return v3;
            }
            return tool_error_structured(
                format!("blocked at {url} : forced browser render returned no usable content"),
                "walled",
                Some(json!({
                    "url": url,
                    "verdict": "Challenge(Generic)",
                    "next_action": after_tier2(
                        "the owned browser read only a wall or empty page : try another egress or source",
                        &trace,
                    ),
                    "escalation": trace.value(),
                })),
            );
        }
    }

    // A host the ledger has learned to render: local reads wall here, no proven
    // harvested state covers this URL yet, and a render carried content before —
    // go browser-first instead of burning the deadline on a doomed identity search.
    // Direct-only (never proxied), and never for PDF/adapter/JSON/sub-hop reads.
    if out.is_none()
        && yt_extracted.is_none()
        && !since_last
        && !is_pdf_url
        && !adapter_host
        && !is_json_url
        && direct_route
        && tier2_mode == CallTier2::Auto
        && args.get("_noscript_hop").is_none()
        && let Some((rendered, age)) = tier2_first(daemon, &host, &url, call, &mut trace).await
    {
        if age.is_some() {
            rendered_age = age;
        }
        out = Some(rendered);
    }
    if trace.ran("tier2", "empty-list") {
        return unread_list_error(&url, &trace);
    }
    // If browser-first just rendered and failed (429 / IP backoff, OR a wall on
    // a host already known to wall tier 1), stop cleanly instead of burning 20s
    // running a doomed tier-1 identity search from the same IP.
    if out.is_none() && trace.ran("tier2", "render") && !trace.ran("tier2", "render-error") {
        let cooldown = daemon
            .state
            .lock()
            .await
            .browser_memory(&host)
            .ip_cooldown(crate::state::now())
            .map(|(rem, reason)| (rem, reason.to_string()));
        if let Some((rem, reason)) = cooldown {
            if let Some(v3) = try_bypass(daemon, &url, &opts, &view, &mut trace).await {
                return v3;
            }
            return tool_error_structured(
                format!("rate limited at {url} : {reason}"),
                "transient",
                Some(json!({
                    "url": url,
                    "status": 429,
                    "verdict": "Blocked",
                    "retry_after_secs": rem,
                    "next_action": "the site rate-limited this egress; wait for the cooldown or route via another egress",
                    "escalation": trace.value(),
                })),
            );
        }
        let known_walled = daemon
            .state
            .lock()
            .await
            .profiles
            .get(&host)
            .is_some_and(|p| p.wall_fail_streak > 0);
        if known_walled {
            if let Some(v3) = try_bypass(daemon, &url, &opts, &view, &mut trace).await {
                return v3;
            }
            return tool_error_structured(
                format!(
                    "blocked at {url} : both tier 1 history and tier 2 browser render hit a wall"
                ),
                "walled",
                Some(json!({
                    "url": url,
                    "verdict": "Challenge(Generic)",
                    "next_action": after_tier2(
                        "the local engine and the owned browser both read only a wall : try another egress or source",
                        &trace,
                    ),
                    "escalation": trace.value(),
                })),
            );
        }
    }

    if yt_extracted.is_none() && !prewarmed && out.is_none() {
        let t0 = std::time::Instant::now();
        // Leave the browser its share of the deadline: a local attempt that eats
        // the whole budget never gets to escalate (measured: 46 s of local wall
        // on a host a render answers in 8 s).
        let reserve = if tier2_mode == CallTier2::Off {
            0
        } else {
            tier2_reserve_ms(daemon, &host)
        };
        let response = with_tier2_reserve(
            reserve,
            daemon
                .fetcher
                .fetch_persona_on_route(&url, Some(&call.route)),
        )
        .await;
        let fetched = match response {
            Ok(o) => o,
            Err(e) => {
                // A rule refused a hop (a redirect into a denied host).
                // Above the adapter branch: falling back to the original
                // URL would lose the policy error.
                if matches!(e, FetchError::Denied { .. }) {
                    return policy_error_value(&e, &url, Some(trace.value()));
                }
                if adapter_host && !no_adapter && !matches!(e, FetchError::ProxyConfig(_)) {
                    // Transport failure on the adapter endpoint :
                    // retry the caller's URL before giving up.
                    return adapter_fallback(
                        daemon,
                        args,
                        &orig_url,
                        &mut trace,
                        "fallback",
                        "transport error : retrying original URL",
                        call,
                    )
                    .await;
                }
                let kind = fetch_error_kind(&e);
                let failures = if transport_failure_evidence(&e) {
                    let mut state = daemon.state.lock().await;
                    state.record_failure(&host, crate::state::FailClass::Network);
                    state.recent_network_failures(&host)
                } else {
                    0
                };
                let next_action = if failures >= 3 {
                    "repeated transport failures from this egress in the last 10 minutes; check the host from another network or choose another source before retrying".into()
                } else {
                    transport_next_action(&e, kind)
                };
                return tool_error_structured(
                    friendly_fetch_error(&e),
                    kind,
                    Some(json!({
                        "url": url,
                        "status": 0,
                        // The error's OWN code outranks the text
                        // classifier: the guard knows a resolution failure
                        // is a DNS failure (#248).
                        "code": fetch_error_code(&e),
                        "fetch_error": transport_class(&e),
                        "next_action": next_action,
                        "recent_network_failures": failures,
                        "escalation": trace.value(),
                    })),
                );
            }
        };
        let ms = t0.elapsed().as_millis();
        let verdict_str = format!("{:?}", fetched.verdict);
        trace.step(
            "local",
            "http-fetch",
            &format!("{} status={}", verdict_str, fetched.status),
            ms,
        );
        out = Some(fetched);

        // === Observe the outcome ===
        // Counters for `donsetch status`: only CHALLENGES say anything
        // about walls. A 404, 429, paywall or auth wall is an honest
        // terminal answer from the origin. The fetch layer keeps its own
        // per-origin memory; these never route a fetch.
        let o = out.as_ref().unwrap();
        {
            let mut state = daemon.state.lock().await;
            match o.verdict {
                // An adapter endpoint's refusal is not evidence about
                // the PAGE (reddit's protected `.json` is the known
                // case, #291): recording it as a domain wall
                // mis-routed the fallback retry and every later fetch.
                // The fallback below re-probes the
                // caller's URL itself; its own verdict is what
                // records a wall. v4.7 V03: the same holds for any
                // JSON data endpoint : a `.json` challenge says
                // nothing about the human-facing pages.
                Verdict::Challenge(_) if adapter_host || is_json_url || is_json_endpoint(o) => {}
                Verdict::Challenge(vendor) => {
                    let vendor = format!("{vendor:?}").to_lowercase();
                    state.record_cold_walled(&host, Some(&vendor));
                }
                // API access does not prove the original website wall
                // cleared (v4.7 V03: nor does a JSON endpoint's success :
                // the data lane teaches counters, not page routing).
                Verdict::ContentOk if adapter_host || is_json_url || is_json_endpoint(o) => {
                    state.record_fetch(&host)
                }
                Verdict::ContentOk => state.record_cold_ok(&host),
                // Everything else (404, rate-limit, paywall, auth, hard block):
                // counters only, plus rate-limit pressure for the IP-health guard.
                _ => {
                    if o.status == 429 {
                        state.record_failure(&host, crate::state::FailClass::RateLimited);
                    }
                    state.record_fetch(&host);
                }
            }
        }
    }

    // === Tier 2 ===
    // The local engine read a wall or a shell. One owned browser renders the
    // page and hands back its live DOM; everything below judges that DOM exactly
    // as it judges a served document. Adapter endpoints and JSON payloads are
    // terminal locally: a browser cannot improve a structured answer, and an
    // adapter's refusal says nothing about the page.
    if !adapter_host && !is_json_url && !is_pdf_url && tier2_mode != CallTier2::Off {
        let escalated = match out.as_ref() {
            Some(tier1) => {
                let proxied = call.route.proxy_for(&url).ok().flatten().is_some();
                btrace!(
                    "fetch: tier-1 result class {:?}, consulting tier2_escalate for {url}",
                    tier1.class
                );
                tier2_escalate(daemon, &host, &url, tier1, call, proxied, &mut trace).await
            }
            None => None,
        };
        if let Some((rendered, age)) = escalated {
            if age.is_some() {
                rendered_age = age;
            }
            out = Some(rendered);
        }
    }

    if trace.ran("tier2", "empty-list") {
        return unread_list_error(&url, &trace);
    }

    // v4.7 V03: JSON data endpoints are terminal at the local fetch.
    // The `.json` name or a JSON content type means a structured
    // payload : nothing downstream can improve it, and it must not
    // gate the verdict.
    let json_like = is_json_url || out.as_ref().is_some_and(is_json_endpoint);

    // === Verdict gate ===
    // Everything except ContentOk is terminal at the local fetch :
    // a clean error; there is no second engine. Wall-class verdicts
    // (Challenge/Blocked) ask the optional unlocker first.
    // Adapter failures (rate-limited .json, registry hiccup)
    // first fall back to the ORIGINAL URL through the generic
    // path : the adapter is an optimization, never a dependency.
    if let Some(o) = &out {
        match o.verdict {
            Verdict::ContentOk => {}
            // A refusal on an ADAPTER endpoint (a challenge
            // included) is a failed adapter hop, never the end:
            // retry the caller's URL through the generic pipeline
            // (#287: reddit's `.json` 403 used to end every
            // fetch at exactly this point).
            _ if adapter_hop_failed(o.verdict, adapter_host, no_adapter) => {
                let why = format!("{:?} : retrying original URL", o.verdict);
                return adapter_fallback(
                    daemon, args, &orig_url, &mut trace, "fallback", &why, call,
                )
                .await;
            }
            v => {
                let kind = verdict_kind(v, o.status);
                // Record a host block failure only after tier 2 has had its
                // chance (never on normal tier-1 walls that tier 2 is about to
                // solve, which previously locked out tier 2 on 4-URL batches).
                if matches!(v, Verdict::Challenge(_))
                    && !adapter_host
                    && !is_json_url
                    && !is_json_endpoint(o)
                {
                    daemon
                        .state
                        .lock()
                        .await
                        .record_failure(&host, crate::state::FailClass::Block);
                }
                // The optional unlocker for hard walls (Challenge/
                // Blocked); skipped for AuthWall/Paywall/SoftNotFound/
                // ServerError/Empty (credentials/money/dead/5xx/empty).
                if matches!(v, Verdict::Challenge(_) | Verdict::Blocked)
                    && let Some(v3) = try_bypass(daemon, &url, &opts, &view, &mut trace).await
                {
                    return v3;
                }
                let human_wall = crate::detect::walls::human_verification_wall(&o.body, v);
                if human_wall {
                    daemon.state.lock().await.record_human_wall(
                        &host,
                        &url,
                        &call.route.id(),
                        &call.session_stamp,
                    );
                }
                return tool_error_structured(
                    if human_wall {
                        format!("interactive verification required at {}", o.url)
                    } else {
                        verdict_error(v, o.status, &o.url)
                    },
                    kind,
                    Some(mark_failed_replay(
                        json!({
                            "url": o.url,
                            "status": o.status,
                            "verdict": format!("{:?}", v),
                            "next_action": if human_wall {
                                "complete this verification in an interactive browser session; no automated solver can pass it".to_string()
                            } else { after_tier2(next_action_for(Some(v), o.status, kind), &trace) },
                            "escalation": trace.value(),
                        }),
                        Some(o),
                        &url,
                        &trace,
                        daemon.cli,
                    )),
                );
            }
        }
    }

    if adapter_used == Some("adapter:stackexchange-api")
        && let Some(o) = &out
    {
        crate::adapters::stackexchange::record_api_backoff(&o.body);
    }

    // === Adapter shape check ===
    // A 200 that isn't JSON on a rewritten endpoint (login walls,
    // HTML error interstitials) bought the adapter nothing : fall
    // back to the original URL through the full generic pipeline
    // (which still treats a shell honestly).
    if adapter_host
        && !no_adapter
        && let Some(o) = &out
        && matches!(o.verdict, Verdict::ContentOk)
        && (!matches!(
            o.body.iter().find(|b| !b.is_ascii_whitespace()),
            Some(b'{') | Some(b'[')
        ) || (adapter_used == Some("adapter:stackexchange-api")
            && !crate::adapters::stackexchange::api_payload_valid(&o.body, &o.url)))
    {
        return adapter_fallback(
            daemon,
            args,
            &orig_url,
            &mut trace,
            "shape-mismatch",
            "structured payload unavailable : retrying original URL",
            call,
        )
        .await;
    }

    // === Local extraction (when we have a body) ===
    let mut final_ex: Option<extract::Extracted> = yt_extracted;
    // What answered: the local engine, or a browser that rendered the page.
    // It travels with the result so a rendered read is never mistaken for a
    // plain HTTP one.
    // A replayed API request is named too: the page was not loaded for it.
    let mut final_fetch: String = match &out {
        Some(o) if o.alpn.starts_with("browser:") => o.alpn.clone(),
        Some(o) if is_replay(o) => REPLAY.to_string(),
        _ => "local".to_string(),
    };
    let mut final_status: u16 = if final_ex.is_some() {
        200
    } else {
        out.as_ref().map(|o| o.status).unwrap_or(0)
    };
    let mut final_url: String = url.clone();
    let mut final_verdict: String = out
        .as_ref()
        .map(|o| format!("{:?}", o.verdict))
        .unwrap_or_else(|| "ContentOk".to_string());
    let mut extraction_wall = None;

    // Reddit shreddit thread continuation (#489): follow `<faceplate-partial>`
    // more-comments POSTs and `"continue this thread"` deep-branch links on the
    // same session before extracting the thread card.
    if !no_adapter
        && crate::config::cfg().fetch.adapters
        && let Some(o) = out.as_mut()
        && matches!(o.verdict, Verdict::ContentOk)
        && o.alpn != "v5:cache:reddit-expanded"
        && crate::adapters::reddit_thread::is_reddit_thread_url(&o.url)
    {
        let exp_t0 = std::time::Instant::now();
        let lane_proxy = call.route.proxy_for(&o.url).ok().flatten();
        if let Some(rep) = crate::adapters::reddit_thread::expand_thread(
            &daemon.fetcher,
            o,
            lane_proxy.as_ref(),
            !since_last,
        )
        .await
        {
            trace.step(
                "adapter",
                "reddit-expand",
                &format!(
                    "requests={} spliced={} remaining={}+{}{}",
                    rep.requests,
                    rep.spliced,
                    rep.remaining_partials,
                    rep.remaining_deep,
                    rep.stop_reason
                        .as_deref()
                        .map(|r| format!(" stop={r}"))
                        .unwrap_or_default()
                ),
                exp_t0.elapsed().as_millis(),
            );
        }
    }

    if let Some(o) = &out
        && matches!(o.verdict, Verdict::ContentOk)
    {
        let ct = o
            .headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        // Binary content guard: direct raster images (PNG/JPEG/WebP/GIF within
        // the inline cap) are returned as native MCP image blocks so vision
        // agents can inspect image URLs directly. All other binaries (archives,
        // video, audio, oversized files) remain honest permanent errors.
        if crate::fetch::guards::is_binary(&o.body, &ct) {
            if let Some((mime, dims)) = crate::search::images::inspect_raster_image(&o.body, &ct) {
                if o.body.len() > crate::search::images::MAX_DIRECT_IMAGE_BYTES {
                    let mut detail = json!({
                        "url": o.url,
                        "mime_type": mime,
                        "bytes": o.body.len(),
                        "max_bytes": crate::search::images::MAX_DIRECT_IMAGE_BYTES,
                        "next_action": "this image exceeds the 8 MiB inline limit; look for a smaller thumbnail or resized asset",
                    });
                    if let Some((w, h)) = dims {
                        detail["width"] = json!(w);
                        detail["height"] = json!(h);
                    }
                    return tool_error_structured(
                        format!(
                            "binary image too large: {url} returned {mime} ({} bytes, limit {} bytes)",
                            o.body.len(),
                            crate::search::images::MAX_DIRECT_IMAGE_BYTES
                        ),
                        "permanent",
                        Some(detail),
                    );
                }
                if view.is_projection() {
                    return tool_error_structured(
                        format!(
                            "binary image: {url} returned {mime} ({} bytes) : text views (focus/toc/section/must_contain) do not apply to raw images",
                            o.body.len()
                        ),
                        "permanent",
                        Some(json!({
                            "url": o.url,
                            "mime_type": mime,
                            "next_action": "re-fetch this image URL without focus, toc, section, or must_contain to receive the inline image",
                        })),
                    );
                }
                use base64::Engine as _;
                use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
                let dim_text = match dims {
                    Some((w, h)) => format!(", {w}x{h}"),
                    None => String::new(),
                };
                let mut sc = json!({
                    "ok": true,
                    "url": o.url,
                    "read_status": "image",
                    "mime_type": mime,
                    "bytes": o.body.len(),
                });
                if let Some((w, h)) = dims {
                    sc["width"] = json!(w);
                    sc["height"] = json!(h);
                }
                return json!({
                    "content": [
                        {
                            "type": "image",
                            "data": BASE64_STANDARD.encode(&o.body),
                            "mimeType": mime,
                        },
                        {
                            "type": "text",
                            "text": format!(
                                "Fetched image {} ({mime}{dim_text}, {} bytes)\n",
                                o.url,
                                o.body.len()
                            ),
                        },
                    ],
                    "structuredContent": sc,
                });
            }
            let kind = ct
                .split(';')
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("unknown");
            return tool_error_structured(
                format!(
                    "binary content: {url} returned {kind} ({} bytes) : not text, cannot extract",
                    o.body.len()
                ),
                "permanent",
                Some(json!({
                    "url": url,
                    "next_action": "this URL is a raw file, not a page : if it is a PDF or raster image (<=8 MiB), fetch it directly; otherwise look for an HTML landing page via web_search",
                })),
            );
        }
        let read_opts = extract::ExtractOptions {
            verified: o.verified,
            ..opts.clone()
        };
        match extract::extract_off_worker(&o.body, &ct, &o.url, &read_opts).await {
            Ok(mut e) => {
                // A parsed PDF can legitimately contain a table of field
                // names or instructions for signing in to a website.
                if e.pdf_pages.is_none() {
                    if not_the_page(&e.markdown, o) {
                        e.thin = true;
                    } else {
                        e.markdown = strip_metric_tables(&e.markdown);
                    }
                }
                final_url = o.url.clone();
                final_ex = Some(e);
            }
            Err(extract::ExtractError::Wall(v)) => {
                extraction_wall = Some(v);
                final_verdict = format!("{v:?}");
            }
            Err(extract::ExtractError::Pdf(error)) => {
                use crate::pdf::PdfFailure;
                let (code, action) = match &error {
                    PdfFailure::TooLarge(_) => (
                        "content.oversize",
                        format!(
                            "use a smaller PDF or raise fetch.pdf_max_mb (currently {} MiB) in donsetch settings fetch",
                            crate::config::cfg().fetch.pdf_max_mb
                        ),
                    ),
                    PdfFailure::Encrypted => (
                        "content.extract",
                        "choose an unlocked copy of the PDF".into(),
                    ),
                    PdfFailure::NotPdf | PdfFailure::Corrupt(_) => (
                        "content.extract",
                        "check the PDF link or choose another copy".into(),
                    ),
                };
                return tool_error_structured(
                    error.to_string(),
                    "permanent",
                    Some(json!({"url": url, "code": code, "next_action": action})),
                );
            }
            Err(e) => {
                return tool_error_structured(
                    format!("content extraction failed: {e}"),
                    "transient",
                    Some(json!({
                        "url": url,
                        "next_action": "retry once; if it fails again, the page is too large or malformed to extract: choose another source",
                    })),
                );
            }
        }
    }

    let challenge = out
        .as_ref()
        .map(|o| crate::detect::walls::browser_recovery(o.status, &o.headers, &o.body, o.verdict))
        .unwrap_or(false)
        || extraction_wall.is_some();

    // Links fallback: listing/feed pages (Hacker News, indexes)
    // die in the prose pipeline simply for being link-dense. Try
    // links-keeping extraction before failing.
    if final_ex.as_ref().map(|e| e.thin).unwrap_or(false)
        && !opts.include_links
        && let Some(o) = &out
        && matches!(o.verdict, Verdict::ContentOk)
    {
        let ct = o
            .headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        let mut lopts = opts.clone();
        lopts.include_links = true;
        if let Ok(e3) = extract::extract_off_worker(&o.body, &ct, &o.url, &lopts).await
            && !e3.thin
            && !not_the_page(&e3.markdown, o)
        {
            final_ex = Some(e3);
            trace.step("local", "links-extract", "ok", 0);
        }
    }

    // === Walled and shell outcomes ===
    // v5: one local system, no second engine to escalate to. A
    // wall-class outcome reaches the optional unlocker once, then
    // fails honestly; a shell that never hydrated locally fails
    // honestly too, and a shell is never served as content.
    // (thin recomputed AFTER the local links fallback.)
    //
    // Exception: very small pages (< 5KB) that came back thin are
    // 404/error pages, not JS shells. JS shells are > 50KB (React
    // apps, SPAs). A 2KB page with no content is a 404, never a
    // shell class.
    let still_thin = final_ex.as_ref().map(|e| e.thin).unwrap_or(false);
    let page_size = out.as_ref().map(|o| o.body.len()).unwrap_or(0);
    // PDF detection: if the response is a PDF (content-type or magic
    // bytes), never render it : a browser PDF viewer is a JS shell
    // with no extractable text. PDFs are handled by DonSheet.
    let is_pdf_content = out
        .as_ref()
        .map(|o| {
            let ct = o
                .headers
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case("content-type"))
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            crate::fetch::guards::is_pdf(&o.body, &ct)
        })
        .unwrap_or(is_pdf_url);
    // Small 404 check: a small thin page is likely a 404/error.
    // But a small PDF is still a PDF : DonSheet handles it. And
    // it is only a 404 when the STATUS says so: a 2xx that comes
    // back with no content is a wall or a spinner shell, not a
    // 404 (live case: tiktok's "Please wait..." 12-token fetch
    // served as ok). A real error status is never a shell class.
    let status_2xx = out
        .as_ref()
        .map(|o| (200..300).contains(&o.status))
        .unwrap_or(false);
    let is_small_404 = page_size > 0
        && page_size < 5_000
        && still_thin
        && !challenge
        && !is_pdf_content
        && !status_2xx;
    // Framework-junk shells (React server dumps leak identifiers
    // as DOM text nodes): the extracted "content" is things like
    // `# is_latency_sensitive_broadcast`, `FDSTooltipDef`,
    // `[["low","normal"]]` with no prose (live case: facebook's
    // local fetch served that as a successful result). Short,
    // sentence-free, identifier-dominated text = a shell, not
    // content: fail instead of serving garbage.
    // The document's own substance verdict (`detect::substance`), read from
    // its structure at extraction: authoritative for an HTML read. The text
    // heuristics below stand in only where no verdict exists, and a
    // verdict of content overrides them (a short real page is content).
    let mut page_verdict = final_ex.as_ref().and_then(|e| e.page);
    let mut page_content = page_verdict.is_some_and(|v| v.is_content());
    let shell_text = status_2xx
        && !is_pdf_content
        && !page_content
        && final_ex.as_ref().map(is_framework_shell).unwrap_or(false);
    // #282: "the extraction is non-empty" is not a success test. A
    // challenge interstitial or a chrome-only shell must fail
    // honestly, not serve.
    let verified = out.as_ref().is_some_and(|o| o.verified);
    let challenge_text = status_2xx
        && !is_pdf_content
        && !verified
        && final_ex
            .as_ref()
            .map(|e| crate::detect::walls::challenge_text(&e.markdown))
            .unwrap_or(false);
    let chrome_text = status_2xx
        && !is_pdf_content
        && page_verdict.is_none()
        && final_ex
            .as_ref()
            .map(|e| crate::extract::quality::chrome_only(&e.markdown))
            .unwrap_or(false);
    // Wall-class: a challenge body, an extraction wall, or an
    // interstitial behind a 2xx. Shell-class: a client-rendered page
    // that never hydrated locally. Adapters, JSON payloads and PDFs
    // are excluded (they are terminal at the local fetch already).
    let sink_eligible = !is_pdf_content && !adapter_host && !json_like;
    // Wave W / D5: a scripted micro-document with near-empty extraction is a
    // throttle/block shell (bloomberg's 502-byte ok:true body), never ok.
    let micro_shell = sink_eligible
        && status_2xx
        && !page_content
        && out
            .as_ref()
            .map(|o| {
                crate::detect::walls::js_micro_shell(
                    &o.body,
                    final_ex.as_ref().map(|e| e.markdown.len()).unwrap_or(0),
                )
            })
            .unwrap_or(false);
    let mut wall_like = sink_eligible && (challenge || challenge_text);
    // A document whose structure says it is not content (an app frame, a
    // sign-in page, a loading placeholder, a notice) is not served, whatever
    // the fetch layer's contract counted: that contract counts visible
    // characters, and a navigation frame has plenty.
    let page_shell = sink_eligible && status_2xx && page_verdict.is_some() && still_thin;
    // Without a verdict, a body the fetch layer verified as content is served
    // as extracted: its contract already ruled out an empty shell.
    let mut shell_like = sink_eligible
        && !wall_like
        && (page_shell
            || (!(verified
                && final_ex
                    .as_ref()
                    .is_some_and(|e| !e.markdown.trim().is_empty()))
                && (shell_text || chrome_text || micro_shell || (still_thin && !is_small_404))));
    // An anonymous read the site redirected to its sign-in endpoint: the
    // final page is a login form, never the requested content.
    let mut login_redirected = sink_eligible
        && status_2xx
        && out
            .as_ref()
            .is_some_and(|o| crate::detect::substance::login_redirect(&url, &o.url));
    let mut auth_gate = login_redirected
        || page_verdict == Some(crate::detect::substance::Verdict::AuthGate)
        || (!is_pdf_content
            && page_verdict.is_none()
            && out
                .as_ref()
                .map(|o| crate::detect::walls::auth_shell(&o.body))
                .unwrap_or(false));
    // Post-extraction tier-2 rescue: when tier 1 returned HTTP 200 ContentOk so
    // it skipped the first gate, yet our extractor proved the document is an
    // unhydrated JS shell (e.g. Canva/Nordstrom) or an embedded challenge page,
    // record the local miss (so tier2_first can learn the host) and escalate once.
    if (wall_like || (shell_like && !auth_gate))
        && tier2_mode != CallTier2::Off
        && !trace.ran("tier2", "render")
        && !final_fetch.starts_with("browser:")
        && sink_eligible
        && let Some(prev) = out.as_ref()
    {
        {
            let vendor = extraction_wall.and_then(|v| match v {
                Verdict::Challenge(vendor) => Some(format!("{vendor:?}").to_lowercase()),
                _ => None,
            });
            daemon
                .state
                .lock()
                .await
                .record_cold_walled(&host, vendor.as_deref());
        }
        let stub = crate::fetch::client::FetchOutcome {
            route: prev.route.clone(),
            url: prev.url.clone(),
            status: prev.status,
            alpn: prev.alpn.clone(),
            headers: Vec::new(),
            body: Vec::new(),
            redirects: prev.redirects,
            cache: prev.cache,
            used_pool: prev.used_pool,
            verdict: if wall_like {
                extraction_wall.unwrap_or(Verdict::Challenge(Vendor::Generic))
            } else {
                prev.verdict
            },
            elapsed: prev.elapsed,
            verified: false,
            class: if wall_like {
                donsetch_fetch::Class::WallIdentity
            } else {
                donsetch_fetch::Class::Shell
            },
            gate: prev.gate,
        };
        let proxied = call.route.proxy_for(&url).ok().flatten().is_some();
        btrace!(
            "fetch: post-extraction rescue (wall_like {wall_like}), consulting tier2_escalate for {url}"
        );
        if let Some((rendered_out, age)) =
            tier2_escalate(daemon, &host, &url, &stub, call, proxied, &mut trace).await
        {
            if age.is_some() {
                rendered_age = age;
            }
            let read_opts = extract::ExtractOptions {
                verified: false,
                ..opts.clone()
            };
            match extract::extract_off_worker(
                &rendered_out.body,
                "text/html; charset=utf-8",
                &rendered_out.url,
                &read_opts,
            )
            .await
            {
                Ok(mut e) => {
                    if not_the_page(&e.markdown, &rendered_out) {
                        e.thin = true;
                    } else {
                        e.markdown = strip_metric_tables(&e.markdown);
                    }
                    let rendered_login =
                        crate::detect::substance::login_redirect(&url, &rendered_out.url);
                    page_verdict = e.page;
                    page_content = page_verdict.is_some_and(|v| v.is_content());
                    login_redirected = rendered_login;
                    auth_gate = rendered_login
                        || page_verdict == Some(crate::detect::substance::Verdict::AuthGate)
                        || (page_verdict.is_none()
                            && crate::detect::walls::auth_shell(&rendered_out.body));
                    final_fetch = rendered_out.alpn.clone();
                    final_status = rendered_out.status;
                    final_url = rendered_out.url.clone();
                    final_verdict = "ContentOk".to_string();
                    if !wall_like && !auth_gate && !e.thin {
                        daemon.state.lock().await.note_browser_shell_rescue(&host);
                    }
                    out = Some(rendered_out);
                    shell_like = e.thin;
                    final_ex = Some(e);
                    extraction_wall = None;
                    wall_like = false;
                }
                Err(extract::ExtractError::Wall(v)) => {
                    extraction_wall = Some(v);
                    final_verdict = format!("{v:?}");
                    wall_like = true;
                }
                Err(_) => {}
            }
        }
    }
    if trace.ran("tier2", "empty-list")
        || (!wall_like && !auth_gate && final_ex.as_ref().is_some_and(|e| e.missing_list()))
    {
        return unread_list_error(&url, &trace);
    }
    if wall_like {
        let v = extraction_wall.unwrap_or(Verdict::Challenge(Vendor::Generic));
        // The optional unlocker: a paid opt-in reached after a local
        // failure, never a tier. No key = inert.
        if matches!(v, Verdict::Challenge(_) | Verdict::Blocked)
            && let Some(v3) = try_bypass(daemon, &url, &opts, &view, &mut trace).await
        {
            return v3;
        }
        let kind = verdict_kind(v, final_status);
        let msg = match v {
            Verdict::Challenge(Vendor::Generic) => format!(
                "blocked at {url} : the page serves an anti-bot challenge that did not clear"
            ),
            _ => verdict_error(v, final_status, &url),
        };
        return tool_error_structured(
            msg,
            kind,
            Some(json!({
                "url": url,
                "status": final_status,
                "verdict": format!("{v:?}"),
                "next_action": after_tier2(next_action_for(Some(v), final_status, kind), &trace),
                "escalation": trace.value(),
            })),
        );
    }
    if shell_like || login_redirected || auth_gate {
        // A document with no content that tells script-less clients where
        // to go (`<noscript><meta http-equiv=refresh>`, duckduckgo's HTML
        // site) is followed once, on the same site: it is the site's own
        // answer for a client like this one.
        if !login_redirected
            && args.get("_noscript_hop").is_none()
            && let Some(o) = out.as_ref()
            && let Some(target) = noscript_hop(&o.body, &o.url)
        {
            trace.step("local", "noscript-redirect", &target, 0);
            let prior = match trace.value() {
                Value::Array(a) => a,
                _ => Vec::new(),
            };
            btrace!(
                "fetch: noscript hop from {url} to {target}, recursing with tier2={:?}",
                args.get("tier2")
            );
            let mut args2 = args.clone();
            args2["_noscript_hop"] = json!(true);
            let mut res = Box::pin(fetch_single_inner(daemon, &args2, &target, call)).await;
            fold_trace_into_result(&mut res, prior);
            return res;
        }
        // A thin shell whose visible content is sign-in prompts, or a read
        // redirected to a sign-in endpoint, is an authentication gate, not a
        // hydration failure: the honest answer a browser would give.
        let failed = |state| mark_failed_replay(state, out.as_ref(), &url, &trace, daemon.cli);
        if login_redirected || auth_gate {
            return tool_error_structured(
                format!(
                    "login required at {url} : the page is an authentication gate and served no public content"
                ),
                "permanent",
                Some(failed(json!({
                    "url": url,
                    "status": final_status,
                    "verdict": "AuthWall",
                    "next_action": "the page needs a signed-in session, which fetch does not carry; choose a public source for this content",
                    "escalation": trace.value(),
                }))),
            );
        }
        let (msg, kind, action) = shell_failure(&url, page_verdict, out.as_ref());
        return tool_error_structured(
            msg,
            kind,
            Some(failed(json!({
                "url": url,
                "status": final_status,
                "verdict": "Incomplete",
                "next_action": after_tier2(action, &trace),
                "escalation": trace.value(),
            }))),
        );
    }

    let Some(ex) = final_ex else {
        return tool_error_structured(
            "fetch produced no usable response",
            "permanent",
            Some(json!({
                "url": url,
                "status": 0,
                "next_action": "retry : if repeated, the site may be down",
                "escalation": trace.value(),
            })),
        );
    };

    // #282: a challenge interstitial or a chrome-only shell is not
    // content, whatever produced it. The failure is "walled" so the
    // optional unlocker can engage instead of the agent trusting
    // navigation boilerplate.
    if let Some((msg, kind, action)) =
        content_fail(&ex, &url, final_status, verified, ex.page.is_some())
    {
        return tool_error_structured(
            msg,
            kind,
            Some(json!({
                "url": url,
                "status": final_status,
                "verdict": "Challenge(Generic)",
                "next_action": after_tier2(action, &trace),
                "escalation": trace.value(),
            })),
        );
    }

    // Final shell gate: a framework dump (React server renders)
    // must never ship as successful content regardless of what
    // produced it (live case: facebook returned React internals
    // as markdown with a clean verdict). Never override documents
    // whose HTML structure already proved real content (`page_content`),
    // PDFs, or JSON payloads — short code/changelog/contact pages
    // legitimately carry paths, version numbers, and identifiers.
    if !is_pdf_content && !page_content && !json_like && is_framework_shell(&ex) {
        return tool_error_structured(
            format!(
                "blocked at {url} : the site renders an app shell without real content for non-interactive clients"
            ),
            "permanent",
            Some(json!({
                "url": url,
                "verdict": "Challenge(Generic)",
                "next_action": after_tier2(
                    "open the page in an interactive browser session; retry later".to_string(),
                    &trace,
                ),
                "escalation": trace.value(),
            })),
        );
    }

    // Small 404 page: a small error-status page with no content and
    // no wall class is "not found", not a shell. The page may not
    // exist, be deleted, or require JavaScript.
    if is_small_404 {
        return tool_error_structured(
            format!(
                "not found: {url} : page returned no content (may not exist or requires JavaScript)"
            ),
            "permanent",
            Some(json!({
                "url": url,
                "status": final_status,
                "verdict": "SoftNotFound",
                "next_action": next_action_for(Some(Verdict::SoftNotFound), final_status, "permanent"),
                "escalation": trace.value(),
            })),
        );
    }

    // v3 adapters: the agent-facing URL stays the one they asked
    // for : history, handles, and display key on it, not the
    // rewritten API endpoint.
    let display_url = if adapter_used.is_some() {
        orig_url.clone()
    } else {
        final_url.clone()
    };
    // The document is whole here; the view projects it. OCR text joins the
    // document first, so every view (a probe, focus) searches it too.
    let mut ex = ex;
    let original_len = ex.markdown.len();
    let ocr_state = if image_text {
        let (section, state) = image_ocr(daemon, &ex.images).await;
        ex.markdown.push_str(&section);
        Some(state)
    } else {
        None
    };
    let incomplete = incomplete_reason(&ex);
    let replayed = final_fetch == REPLAY;
    let rendered = extract::view::render_with_lang(
        ex.view_source(&view),
        &view,
        incomplete.as_deref(),
        Some(&ex.lang),
        replayed,
    );
    // History compares the source without optional image OCR. Reuse the
    // extraction buffer instead of copying the entire page for each view.
    let mut document = std::mem::replace(&mut ex.markdown, rendered.text);
    document.truncate(original_len);
    ex.next_offset = rendered.next_offset;
    ex.tokens_est = ex.markdown.len() / 4;

    let mut res = finish_result(
        &ex,
        &final_fetch,
        final_status,
        &final_verdict,
        &display_url,
        &trace,
        t0.elapsed().as_millis(),
    );
    // A resumed read continues text the caller already holds: the title and
    // source line belong to the first chunk, and repeating them would put a
    // second H1 into the stitched document.
    if view.offset > 0
        && let Some(cell) = res.pointer_mut("/content/0/text")
    {
        *cell = json!(ex.markdown.trim_start_matches('\n'));
    }
    if let Some(sc) = res.pointer_mut("/structuredContent") {
        if !ex.thin {
            sc["read_status"] = json!(match (rendered.status, ex.partial.is_some()) {
                ("content", true) => "partial",
                (status, _) => status,
            });
            sc["content_complete"] = json!(rendered.complete && ex.partial.is_none());
        }
        if let Some(state) = rendered.state.as_object() {
            for (key, value) in state {
                sc[key] = value.clone();
            }
        }
        if rendered.verdict.is_some()
            && let Some(object) = sc.as_object_mut()
        {
            object.remove("content_kind");
        }
        if let Some(state) = ocr_state {
            sc["image_text"] = state;
        }
        // A rendered answer is a snapshot of a live page, not a live HTTP read:
        // the caller can tell, and knows a re-read may cost another render.
        if final_fetch.starts_with("browser:") {
            sc["rendered"] = json!(true);
            sc["transport"] = json!(final_fetch);
            if let Some(age) = rendered_age {
                sc["rendered_age_ms"] = json!(age.saturating_mul(1000));
            }
        }
        if replayed {
            mark_replay(sc);
        }
        if let Some(tmeta) = yt_transcript_meta {
            sc["transcript"] = tmeta;
        } else if !yt_available_tracks.is_empty() {
            sc["transcript_available"] = json!(yt_available_tracks);
        }
        if ex.pdf_pages.is_none()
            && let Some(next) = out
                .as_ref()
                .filter(|o| o.verdict == Verdict::ContentOk && adapter_used.is_none())
                .and_then(|o| next_page(&o.body, &o.url))
        {
            sc["next_page"] = json!(next.url);
            sc["next_page_kind"] = json!(next.kind);
        }
    }
    maybe_record_agent_outcome(daemon, &host, &view, &ex, &final_verdict, rendered.verdict);
    if daemon.state.lock().await.is_flaky(&host) {
        res["structuredContent"]["stability"] = json!("flaky");
    }
    if prewarmed {
        res["_meta"]["com.donsetch/fetch-debug"]["prewarmed_by_search"] = json!(true);
    }
    if !opts.link_urls {
        apply_link_handles(daemon, &mut res).await;
    }

    // v3 freshness: the server's own Last-Modified, when it
    // deigns to tell the truth about it.
    if let Some(o) = &out
        && matches!(o.verdict, Verdict::ContentOk)
        && let Some(lm) = o
            .headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("last-modified"))
            .map(|(_, v)| v.clone())
        && let Some(sc) = res.pointer_mut("/structuredContent")
    {
        sc["server_modified"] = json!(lm);
    }
    // Every read records the page for since_last; only a since_last call
    // replaces its output with the change report. A path that builds its
    // markdown without the block extractor (text fallback, feeds, data
    // rescue) has no fingerprint of its own, so the page's text is
    // fingerprinted here: an unfingerprinted read could never be checked
    // for change, and a news front page paid full price on every call.
    let own_fingerprint = ex.fingerprint.clone().or_else(|| {
        (!ex.thin && !document.trim().is_empty())
            .then(|| crate::pages::history::PageHistory::fingerprint(&document))
    });
    apply_page_history(
        daemon,
        &mut res,
        &display_url,
        PageFacts {
            fingerprint: own_fingerprint.as_deref(),
            markdown: &document,
            title: ex.title.as_deref(),
            complete: incomplete.is_none() && !ex.thin,
            is_probe: rendered.status == "probe",
            offset: view.offset,
        },
        since_last,
    );
    if replayed {
        if let Some(state) = res["structuredContent"].as_object_mut() {
            state.remove("content_complete");
        }
        // A resumed read continues text the caller holds, note included.
        if view.offset == 0
            && let Some(cell) = res.pointer_mut("/content/0/text")
        {
            *cell = json!(format!(
                "*[rebuilt from a saved API request; the page itself was not loaded. If this looks wrong or incomplete, read again with {} to load the page]*\n\n{}",
                replay_off_option(daemon.cli),
                cell.as_str().unwrap_or_default()
            ));
        }
    }
    res
}

/// The `transport` and `fetch` value of a reply built from a replayed API
/// request.
const REPLAY: &str = "replay";

fn is_replay(out: &crate::fetch::client::FetchOutcome) -> bool {
    out.alpn.starts_with("v5:replay:")
}

/// Mark the state of a reply whose content came from a replay.
fn mark_replay(state: &mut Value) {
    state["transport"] = json!(REPLAY);
    state["replay_contract"] = json!("used");
}

/// The `state` of a failed read of `url` that ended on `out`. If `out` is a
/// replay, mark it and make loading the page the next action. The given action
/// stays after a browser render or a redirect to a sign-in address.
fn mark_failed_replay(
    mut state: Value,
    out: Option<&crate::fetch::client::FetchOutcome>,
    url: &str,
    trace: &Trace,
    cli: bool,
) -> Value {
    if let Some(out) = out.filter(|out| is_replay(out)) {
        mark_replay(&mut state);
        if !trace.ran("tier2", "render") && !crate::detect::substance::login_redirect(url, &out.url)
        {
            state["next_action"] = json!(format!(
                "a saved API request was replayed and the page itself was not loaded: read again with {} to load the page",
                replay_off_option(cli)
            ));
        }
    }
    state
}

/// How the caller writes `replay_contract="off"`.
fn replay_off_option(cli: bool) -> &'static str {
    if cli {
        "--replay-contract off"
    } else {
        "replay_contract=\"off\""
    }
}

/// The same-host page an HTML document names as its next one
/// (`rel="next"`), classified as `"pagination"` vs `"navigation"`.
fn next_page(body: &[u8], base: &str) -> Option<NextLink> {
    static REL_NEXT: std::sync::LazyLock<regex::bytes::Regex> = std::sync::LazyLock::new(|| {
        regex::bytes::Regex::new(r#"(?i)<(?:link|a)\b[^>]*\brel\s*=\s*["']?[^"'>]*\bnext\b"#)
            .expect("static regex")
    });
    if !REL_NEXT.is_match(body) {
        return None;
    }
    let html = String::from_utf8_lossy(body);
    let next = find_rel_next_classified(&html, base)?;
    let host = |u: &str| {
        url::Url::parse(u)
            .ok()
            .and_then(|u| u.host_str().map(String::from))
    };
    (next.url != base && host(&next.url).is_some() && host(&next.url) == host(base)).then_some(next)
}

/// Tier 2: one owned browser renders a page the local engine could only read as
/// a wall or a shell.
///
/// The rendered DOM replaces the transport, never the judgement: the caller's
/// extraction, wall detector and content contract run on it exactly as they run
/// on a served document, so a rendered challenge page is still reported as a
/// wall and `[meta]` names the browser as what answered. A render that produces
/// no content is recorded as one, which is what stops this host from costing a
/// browser cycle again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CallTier2 {
    Auto,
    Force,
    Off,
}

async fn tier2_escalate(
    daemon: &Arc<Daemon>,
    host: &str,
    url: &str,
    tier1: &crate::fetch::client::FetchOutcome,
    call: &FetchCall,
    proxied: bool,
    trace: &mut Trace,
) -> Option<(crate::fetch::client::FetchOutcome, Option<u64>)> {
    use crate::fetch::browser;

    // Never render the same request twice (e.g. if tier2_first already tried
    // and fell back to tier 1).
    if trace.ran("tier2", "render") {
        return None;
    }
    // An anonymous request redirected to a sign-in endpoint cannot be solved by
    // an owned browser (user logins are never seeded into lanes).
    if crate::detect::substance::login_redirect(url, &tier1.url) {
        trace.step("tier2", "skip", "login redirect", 0);
        return None;
    }
    if crate::config::cfg().browser.tier == crate::config::BrowserTier::Off {
        trace.step("tier2", "skip", "off", 0);
        return None;
    }
    let Some(tier) = browser::ensure_tier().await else {
        trace.step("tier2", "skip", "no bladebro installed", 0);
        return None;
    };
    let budget = browser_budget();
    let memory = daemon.state.lock().await.browser_memory(host);
    let vendor = match tier1.verdict {
        crate::detect::walls::Verdict::Challenge(v) => Some(format!("{v:?}").to_lowercase()),
        _ => None,
    };
    let decision = browser::policy::decide(&browser::policy::Ask {
        tier: crate::config::cfg().browser.tier,
        available: true,
        budget,
        launch_ms: tier.launch_ms_worst(),
        proxied,
        class: tier1.class,
        status: tier1.status,
        walled: match tier1.verdict {
            crate::detect::walls::Verdict::Challenge(_)
            | crate::detect::walls::Verdict::Blocked => true,
            // HTTP 401 on bot-protected sites (e.g. Reuters DataDome) is often a
            // bot wall rather than a sign-in form; skip real login pages so we
            // never waste a browser render where no credentials exist.
            crate::detect::walls::Verdict::AuthWall => {
                tier1.status == 401 && !crate::detect::walls::auth_shell(&tier1.body)
            }
            _ => false,
        },
        vendor: vendor.as_deref(),
        memory: &memory,
        now: crate::state::now(),
    });
    if !decision.go {
        trace.step("tier2", "skip", decision.why.as_ref(), 0);
        return None;
    }
    // If tier 1 walled or shelled even though we held a proven harvest rung
    // covering THIS URL (HTML cookies, or a contract matching this URL shape),
    // record the break honestly and drop dead harvested cookies before rendering.
    let harvest_covered = memory.allows_cookies_tier1()
        || (memory.has_contract_rung() && daemon.fetcher.layer().has_contract_for(host, url));
    if harvest_covered {
        if memory.allows_cookies_tier1()
            && let Some(id) =
                browser::harvest::identity_for(daemon.fetcher.layer(), host, Some(&tier1.alpn))
        {
            daemon.fetcher.layer().forget_cookies(host, id);
        }
        daemon.state.lock().await.note_browser_harvest_broken(host);
        trace.step(
            "tier2",
            "harvest-broke",
            "previously harvested state did not clear tier 1",
            0,
        );
    }
    // Single-flight per canonical URL: if another concurrent request is already
    // rendering this exact URL, wait inside our budget and reuse its cache entry.
    let flight = render_flight_lock(url);
    let Ok(_flight_guard) = tokio::time::timeout(budget, flight.lock()).await else {
        trace.step(
            "tier2",
            "skip",
            "deadline exhausted waiting on sibling render",
            0,
        );
        return None;
    };
    let ceiling = crate::config::cfg().browser.render_ttl_secs;
    let effective_ttl = if ceiling > 0 {
        daemon
            .state
            .lock()
            .await
            .browser_memory(host)
            .effective_render_ttl(ceiling)
    } else {
        0
    };
    if let Some(cached) = browser::store::fresh(url, effective_ttl) {
        let age = cached.age_secs;
        daemon.state.lock().await.note_browser_render_reused(host);
        trace.step(
            "tier2",
            "render-cache",
            &format!("coalesced ({age}s old)"),
            0,
        );
        return Some((cached_render_outcome(call, cached), Some(age)));
    }
    let remaining_budget = browser_budget();
    let is_challenge = matches!(
        tier1.verdict,
        crate::detect::walls::Verdict::Challenge(_) | crate::detect::walls::Verdict::Blocked
    ) || matches!(
        tier1.class,
        donsetch_fetch::Class::WallState
            | donsetch_fetch::Class::WallProgram
            | donsetch_fetch::Class::WallContract
            | donsetch_fetch::Class::WallIdentity
    );
    let hint = memory.render_hint(is_challenge);
    btrace!("fetch: tier2_escalate renders {url} (challenge {is_challenge})");
    let rendered = match tier.render_with_hint(url, remaining_budget, hint).await {
        Ok(rendered) => rendered,
        Err(error) => {
            trace.step("tier2", "render-error", &format!("failed: {error}"), 0);
            return None;
        }
    };
    finish_render(daemon, host, url, call, rendered, Some(&tier1.alpn), trace)
        .await
        .map(|o| (o, None))
}

/// After a browser has already rendered the page, the old "open it in an
/// interactive browser" advice is stale: the owned browser is exactly what just
/// read it. The honest next move changes with the fact.
fn after_tier2(action: impl Into<String>, trace: &Trace) -> String {
    if trace.ran("tier2", "render") {
        return "the local engine and the owned browser both read only this : try another egress, \
                or web_search for another copy"
            .to_string();
    }
    action.into()
}

/// The caller's remaining deadline for a render, capped: a browser that cannot
/// start and read inside it is skipped by the gate, never allowed to overrun the
/// caller's own deadline.
fn browser_budget() -> std::time::Duration {
    const DEFAULT: std::time::Duration = std::time::Duration::from_secs(25);
    const CAP: std::time::Duration = std::time::Duration::from_secs(45);
    crate::fetch::layer::CALLER_DEADLINE
        .try_with(|until| until.saturating_duration_since(std::time::Instant::now()))
        .map(|left| left.min(CAP))
        .unwrap_or(DEFAULT)
}

/// How long a learned `tier2_first` host skips plain HTTP before letting one
/// cheap local attempt check whether the site dropped its bot wall (matches the
/// background prober's 6 h cadence so CLI-only users graduate back to tier 1 too).
const TIER2_FIRST_RECHECK_SECS: u64 = 6 * 3600;

/// Convert a fresh cached render snapshot into the shared `FetchOutcome` shape.
fn cached_render_outcome(
    call: &FetchCall,
    cached: crate::fetch::browser::store::Cached,
) -> crate::fetch::client::FetchOutcome {
    crate::fetch::client::FetchOutcome {
        route: call.route.clone(),
        url: cached.final_url,
        status: 200,
        alpn: "browser:cache".to_string(),
        headers: vec![(
            "content-type".to_string(),
            "text/html; charset=utf-8".to_string(),
        )],
        body: cached.html.into_bytes(),
        redirects: 0,
        cache: crate::fetch::client::CacheState::None,
        used_pool: false,
        verdict: Verdict::ContentOk,
        elapsed: std::time::Duration::ZERO,
        verified: false,
        class: donsetch_fetch::Class::Content,
        gate: false,
    }
}

/// Per-URL single-flight lock using weak references so idle entries reclaim
/// automatically over long-lived MCP sessions.
fn render_flight_lock(url: &str) -> Arc<tokio::sync::Mutex<()>> {
    use std::collections::HashMap;
    use std::sync::{Mutex as StdMutex, OnceLock, Weak};
    type RenderKey = (String, Option<String>);
    type Flights = HashMap<RenderKey, Weak<tokio::sync::Mutex<()>>>;
    static FLIGHTS: OnceLock<StdMutex<Flights>> = OnceLock::new();
    let key = (
        crate::fetch::browser::store::canonical_url(url).to_string(),
        crate::fetch::layer::active_locale(),
    );
    let mut map = FLIGHTS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if map.len() > 64 {
        map.retain(|_, w| w.strong_count() > 0);
    }
    if let Some(existing) = map.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    map.insert(key, Arc::downgrade(&lock));
    lock
}

/// Shared active set for [`HarvestSlot`] so `try_acquire` and `Drop` operate on
/// the same table (previously two function-local statics leaked every host forever).
static HARVEST_ACTIVE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
    std::sync::OnceLock::new();

/// RAII per-host guard preventing redundant concurrent background harvests on
/// the same host during parallel batches.
struct HarvestSlot(String);

impl HarvestSlot {
    fn try_acquire(host: &str) -> Option<Self> {
        let key = host.to_ascii_lowercase();
        let inserted = {
            let mut set = HARVEST_ACTIVE
                .get_or_init(Default::default)
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            set.insert(key.clone())
        };
        if inserted { Some(Self(key)) } else { None }
    }
}

impl Drop for HarvestSlot {
    fn drop(&mut self) {
        if let Some(mutex) = HARVEST_ACTIVE.get() {
            let mut set = mutex
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            set.remove(&self.0);
        }
    }
}

/// Tier 2, first pass: this host's local reads have been failing and a render
/// has carried content here before, so the browser goes first and the local
/// engine is the fallback.
///
/// This is the learned half of the tier doing its job: a site with a slow wall
/// can burn the caller's whole deadline in the local identity search, and then
/// there is no budget left for the one thing that works. The ledger knows which
/// hosts those are — `wall_fail_streak` says the local reads are failing,
/// `browser.ok` says a render worked — and only those take this shortcut.
async fn tier2_first(
    daemon: &Arc<Daemon>,
    host: &str,
    url: &str,
    call: &FetchCall,
    trace: &mut Trace,
) -> Option<(crate::fetch::client::FetchOutcome, Option<u64>)> {
    let cfg = &crate::config::cfg().browser;
    if cfg.tier == crate::config::BrowserTier::Off {
        return None;
    }
    let tier = crate::fetch::browser::ensure_tier().await?;
    let now_s = crate::state::now();
    let (profile, local_failing, last_wall_fail) = {
        let state = daemon.state.lock().await;
        let profile = state.browser_memory(host);
        let (failing, last_wall) = state.wall_failure_state(host);
        (profile, failing, last_wall)
    };
    // If we hold proven HTML cookies, OR a mined API contract matching THIS
    // specific URL shape, let tier 1 spend it first so the browser is used less
    // over time (while non-matching URLs on contract-only SPAs still go browser-first!).
    if profile.allows_cookies_tier1()
        || (profile.has_contract_rung() && daemon.fetcher.layer().has_contract_for(host, url))
    {
        return None;
    }
    if profile.blocked_by_policy(now_s) {
        return None;
    }
    let learned_shell = profile.is_learned_shell_host(now_s, TIER2_FIRST_RECHECK_SECS);
    if !(profile.ok > 0 && profile.fail_streak == 0 && (local_failing || learned_shell)) {
        return None;
    }
    // Natural graduation: if the last local wall observation is older than 6 h,
    // let tier 1 try once so a site that dropped its wall graduates back to plain HTTP.
    if local_failing
        && !learned_shell
        && last_wall_fail > 0
        && now_s.saturating_sub(last_wall_fail) >= TIER2_FIRST_RECHECK_SECS
    {
        trace.step(
            "tier2",
            "recheck",
            "wall memory >6h old; letting tier 1 probe first",
            0,
        );
        return None;
    }
    let budget = browser_budget();
    if budget < std::time::Duration::from_millis(cfg.deadline_floor_ms + tier.launch_ms_worst()) {
        return None;
    }
    // Single-flight per canonical URL so parallel requests coalesce onto one render.
    let flight = render_flight_lock(url);
    let Ok(_flight_guard) = tokio::time::timeout(budget, flight.lock()).await else {
        return None;
    };
    let effective_ttl = profile.effective_render_ttl(cfg.render_ttl_secs);
    if let Some(cached) = crate::fetch::browser::store::fresh(url, effective_ttl) {
        let age = cached.age_secs;
        daemon.state.lock().await.note_browser_render_reused(host);
        trace.step(
            "tier2",
            "render-cache",
            &format!("coalesced ({age}s old)"),
            0,
        );
        return Some((cached_render_outcome(call, cached), Some(age)));
    }
    trace.step(
        "tier2",
        "first",
        if learned_shell && !local_failing {
            "learned: local reads return unhydrated shell here, a render works"
        } else {
            "learned: local reads wall here, a render works"
        },
        0,
    );
    let remaining_budget = browser_budget();
    let hint = profile.render_hint(local_failing);
    btrace!("fetch: tier2_first renders {url} (learned host, local failing {local_failing})");
    let rendered = match tier.render_with_hint(url, remaining_budget, hint).await {
        Ok(rendered) => rendered,
        Err(error) => {
            trace.step("tier2", "render-error", &format!("failed: {error}"), 0);
            return None;
        }
    };
    finish_render(daemon, host, url, call, rendered, None, trace)
        .await
        .map(|o| (o, None))
}

/// Record what a render produced and turn it into the answer the caller's
/// pipeline expects. Shared by both escalation paths so they cannot drift.
async fn finish_render(
    daemon: &Arc<Daemon>,
    host: &str,
    url: &str,
    call: &FetchCall,
    rendered: crate::fetch::browser::Rendered,
    alpn: Option<&str>,
    trace: &mut Trace,
) -> Option<crate::fetch::client::FetchOutcome> {
    let judge_url = rendered
        .final_url
        .clone()
        .unwrap_or_else(|| url.to_string());
    let judged = crate::fetch::browser::judge::judge(&rendered, &judge_url).await;
    let ms = rendered.elapsed.as_millis() as u64;
    let status_note = rendered
        .http_status
        .map(|code| format!(", http {code}"))
        .unwrap_or_default();
    let wall_note = rendered
        .walled
        .as_deref()
        .map(|vendor| format!(", blocked: {vendor}"))
        .unwrap_or_default();
    let reload_note = if rendered.reloaded {
        format!(
            ", pass1 {}ms + reload {}ms",
            rendered.pass1_ms, rendered.pass2_ms
        )
    } else {
        String::new()
    };
    trace.step(
        "tier2",
        "render",
        &format!(
            "lane{} {} {} bytes, lane read {} chars{status_note}{wall_note}{reload_note}",
            rendered.lane,
            if rendered.cold { "cold" } else { "warm" },
            rendered.html.len(),
            rendered.read_chars,
        ),
        ms as u128,
    );
    // A list still loading is not proof of an access block. Do not
    // penalize the host, persist a bad snapshot, or trigger paid recovery.
    if judged.list_incomplete && !judged.ok {
        trace.step("tier2", "empty-list", "no readable items", 0);
        return None;
    }
    trace.step(
        "tier2",
        "judge",
        if judged.login_redirected {
            "login redirect"
        } else if judged.ok {
            "content"
        } else {
            "no content"
        },
        0,
    );
    let ceiling = crate::config::cfg().browser.render_ttl_secs;
    let url_hash = crate::fetch::browser::store::url_hash(url);
    let prev_obs = crate::fetch::browser::store::previous_observation(url);
    let canonical_host = url::Url::parse(&judge_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase));
    let effective_ttl = if judged.login_redirected {
        // Redirecting to a sign-in endpoint is neither content nor a browser failure:
        // skip cache, skip harvest, and let the caller's login_redirected gate return AuthWall.
        0
    } else {
        let mut state = daemon.state.lock().await;
        state.note_browser_render(
            host,
            judged.ok,
            ms,
            rendered.walled.as_deref(),
            rendered.http_status,
            url_hash,
            judged.text_hash,
            prev_obs,
            ceiling,
        );
        state.note_browser_reload_outcome(
            host,
            canonical_host.as_deref(),
            rendered.reloaded,
            judged.ok,
            rendered.pass1_ms,
            rendered.cold,
        );
        if let Some(ref canon) = canonical_host
            && !canon.eq_ignore_ascii_case(host)
            && crate::state::GhostState::sibling_host(host).eq_ignore_ascii_case(canon)
        {
            state.note_browser_render(
                canon,
                judged.ok,
                ms,
                rendered.walled.as_deref(),
                rendered.http_status,
                url_hash,
                judged.text_hash,
                prev_obs,
                ceiling,
            );
        }
        state.browser_memory(host).effective_render_ttl(ceiling)
    };
    // A render that produced no content (blocked, 429, empty, or extractor wall)
    // must never overwrite tier 1's honest wall with a fake 200 ContentOk.
    if !judged.ok {
        return None;
    }
    // A render our own extractor could read is what the next read of this URL
    // gets, until its learned host window lapses: the browser pays once per page,
    // not once per read.
    if judged.cacheable {
        crate::fetch::browser::store::put_verified(
            url,
            Some(&judge_url),
            &rendered.html,
            judged.text_hash,
            effective_ttl,
            rendered.verified_redirect,
        );
    }
    // Harvest: what the render proved, kept only where a local read proves it
    // again. In a persistent MCP server, run the live HTTP proofs in the
    // background so the rendered page returns with zero extra latency; in
    // one-shot CLI commands, run bounded 2.5 s proofs inline before exiting.
    let html_bytes = rendered.html.as_bytes().to_vec();
    let lane = rendered.lane;
    let elapsed = rendered.elapsed;
    if !judged.login_redirected
        && !judged.list_incomplete
        && crate::fetch::browser::harvest_configured()
    {
        if daemon.background_harvest {
            if let Some(slot) = HarvestSlot::try_acquire(host) {
                let fetcher = Arc::clone(&daemon.fetcher);
                let state = Arc::clone(&daemon.state);
                let host_owned = host.to_string();
                let alpn_owned = alpn.map(str::to_string);
                trace.step("tier2", "harvest", "scheduled (background)", 0);
                tokio::spawn(async move {
                    let _slot = slot;
                    if let Some(report) = crate::fetch::browser::harvest::run(
                        fetcher.layer(),
                        &host_owned,
                        &rendered,
                        alpn_owned.as_deref(),
                        // Background MCP proofs add 0 ms to caller latency, so give
                        // high-RTT origins 4.5 s to answer cleanly.
                        std::time::Duration::from_millis(4500),
                    )
                    .await
                    {
                        let mut st = state.lock().await;
                        st.note_browser_harvest(&host_owned, report.rung(), report.kept());
                        if report.kept() && !report.host.eq_ignore_ascii_case(&host_owned) {
                            st.note_browser_harvest(&report.host, report.rung(), true);
                        }
                    }
                });
            } else {
                trace.step("tier2", "harvest", "skipped (already running for host)", 0);
            }
        } else {
            let harvest_t0 = std::time::Instant::now();
            let report = crate::fetch::browser::harvest::run(
                daemon.fetcher.layer(),
                host,
                &rendered,
                alpn,
                std::time::Duration::from_millis(2500),
            )
            .await;
            if let Some(report) = report {
                trace.step(
                    "tier2",
                    "harvest",
                    &format!("{} ({})", report.note, report.identity),
                    harvest_t0.elapsed().as_millis(),
                );
                let mut st = daemon.state.lock().await;
                st.note_browser_harvest(host, report.rung(), report.kept());
                if report.kept() && !report.host.eq_ignore_ascii_case(host) {
                    st.note_browser_harvest(&report.host, report.rung(), true);
                }
            }
        }
    }
    Some(crate::fetch::client::FetchOutcome {
        route: call.route.clone(),
        url: judge_url,
        status: 200,
        alpn: format!("browser:lane{lane}"),
        headers: vec![(
            "content-type".to_string(),
            "text/html; charset=utf-8".to_string(),
        )],
        body: html_bytes,
        redirects: 0,
        cache: crate::fetch::client::CacheState::None,
        used_pool: false,
        verdict: crate::detect::walls::Verdict::ContentOk,
        elapsed,
        // Not verified: nothing has read this body against a contract yet, so the
        // extractor's own wall detection stays armed on it. That is the rule that
        // keeps a rendered challenge page from ever shipping as content.
        verified: false,
        class: donsetch_fetch::Class::Content,
        gate: false,
    })
}

/// Run a future under a deadline that leaves the browser its share.
///
/// A local attempt with no reserve can spend the caller's whole deadline in the
/// identity search, and then the one thing that would have worked has no time
/// left (measured: a 46 s local wall on an escalatable host). The reserve is the
/// lane's start plus the floor, taken off the local attempt only; the caller's
/// deadline is never extended.
async fn with_tier2_reserve<F: std::future::Future>(reserve_ms: u64, future: F) -> F::Output {
    let Ok(left) = crate::fetch::layer::CALLER_DEADLINE
        .try_with(|deadline| deadline.saturating_duration_since(std::time::Instant::now()))
    else {
        return future.await;
    };
    let reserve = std::time::Duration::from_millis(reserve_ms);
    if reserve.is_zero() {
        return future.await;
    }
    let local_cap = if left > reserve + std::time::Duration::from_secs(2) {
        left - reserve
    } else if left >= std::time::Duration::from_secs(6) {
        // Under a tight caller deadline (e.g. 10-17s with a cold lane), still
        // bound tier 1 so tier 2 retains enough budget to attempt a render.
        (left / 3).max(std::time::Duration::from_secs(2))
    } else {
        return future.await;
    };
    let until = std::time::Instant::now() + local_cap;
    crate::fetch::layer::CALLER_DEADLINE
        .scope(until, future)
        .await
}

/// What the local attempt must leave for the browser: nothing when tier 2 cannot
/// run here or has given up on this host.
fn tier2_reserve_ms(daemon: &Arc<Daemon>, host: &str) -> u64 {
    let cfg = &crate::config::cfg().browser;
    if cfg.tier == crate::config::BrowserTier::Off {
        return 0;
    }
    let Some(tier) = crate::fetch::browser::tier() else {
        return 0;
    };
    let memory = daemon
        .state
        .try_lock()
        .map(|state| state.browser_memory(host))
        .unwrap_or_default();
    if memory.blocked_by_policy(crate::state::now()) {
        return 0;
    }
    cfg.deadline_floor_ms + tier.launch_ms_worst()
}

/// Decide completeness before a reading view replaces the source offset.
fn incomplete_reason(ex: &extract::Extracted) -> Option<String> {
    ex.partial
        .as_ref()
        .map(|p| match p.items_total {
            Some(total) => format!("{}: {} of {total} items loaded", p.reason, p.items_found),
            None => format!("{}: {} items loaded", p.reason, p.items_found),
        })
        .or_else(|| {
            ex.next_offset
                .map(|_| "the document exceeded the read limit".to_string())
        })
}

/// The optional unlocker (Bright Data Web Unlocker): when a local fetch hits a
/// hard wall (Challenge/Blocked), hand the URL to the paid API once. Opt-in via
/// `donsetch keys add unlocker <key>`; no key = inert, returns None. A challenge
/// or empty shell that comes back stays a failed fetch. Skipped when tier 2
/// already paid for this page: a browser that rendered the same wall is the
/// answer, and a second, paid attempt buys the same wall twice.
pub(super) async fn try_bypass(
    daemon: &Arc<Daemon>,
    url: &str,
    opts: &ExtractOptions,
    view: &extract::view::View,
    trace: &mut Trace,
) -> Option<Value> {
    let cfg = crate::fetch::bypass::BypassConfig::from_env();
    if !cfg.enabled {
        return None;
    }
    let byok = crate::search::byok::store::ByokConfig::load();
    let key = crate::fetch::bypass::active_unlocker_key(&byok)?;
    let cache_dir = crate::paths::cache_dir();
    let t0 = std::time::Instant::now();
    let outcome = match crate::fetch::bypass::unlock(&key, url, &cfg, &cache_dir).await {
        Ok(o) => o,
        Err(e) => {
            crate::fetch::bypass::apply_key_state("unlocker", &key, &e);
            // Every failure class carries its own recovery hint;
            // the trace is the channel agents (and users) can see.
            let msg = format!("{e} [hint: {}]", e.guidance());
            trace.step("bypass", "unlocker", &msg, t0.elapsed().as_millis());
            return None;
        }
    };
    if crate::fetch::guards::is_binary(&outcome.body, &outcome.content_type) {
        trace.step(
            "bypass",
            "unlocker",
            "binary content",
            t0.elapsed().as_millis(),
        );
        return None;
    }
    // The unlocker hands the page over inside a JSON string, so the body
    // is UTF-8 whatever charset the target's Content-Type names: extract
    // gets the target's MIME type with charset=utf-8. An empty MIME type
    // becomes text/html, the type parse_response gives a target that sent
    // no Content-Type; extract routes it as it routes an empty type.
    let mime = match outcome
        .content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
    {
        "" => "text/html",
        mime => mime,
    };
    let unlocked_ct = format!("{mime}; charset=utf-8");
    let mut ex = match extract::extract_off_worker(&outcome.body, &unlocked_ct, url, opts).await {
        Ok(e) => e,
        Err(e) => {
            trace.step(
                "bypass",
                "extract",
                &format!("{e}"),
                t0.elapsed().as_millis(),
            );
            return None;
        }
    };
    let failure = if ex.missing_list() {
        Some(extract::listings::EMPTY_REASON.to_owned())
    } else if ex.blocks_total == 0 || ex.markdown.trim().is_empty() {
        Some("unlocker returned no extracted content".to_string())
    } else {
        content_fail(&ex, url, outcome.status, false, false).map(|(msg, _, _)| msg)
    };
    if let Some(msg) = failure {
        crate::fetch::bypass::invalidate_cached(&cache_dir, url, cfg.render);
        trace.step("bypass", "unlocker", &msg, t0.elapsed().as_millis());
        return None;
    }
    // The provider may have delivered a full response that extraction
    // could only read in part. Missing terms then remain unverified.
    let rendered = extract::view::render_with_lang(
        ex.view_source(view),
        view,
        incomplete_reason(&ex).as_deref(),
        Some(&ex.lang),
        false,
    );
    ex.markdown = rendered.text;
    ex.next_offset = rendered.next_offset;
    ex.tokens_est = ex.markdown.len() / 4;
    trace.step(
        "bypass",
        "unlocker",
        &format!(
            "{} status={} body={}KB",
            if outcome.cached { "cache hit" } else { "ok" },
            outcome.status,
            outcome.body.len() / 1024
        ),
        t0.elapsed().as_millis(),
    );
    let mut res = finish_result(
        &ex,
        "unlocker",
        outcome.status,
        "ContentOk",
        url,
        trace,
        t0.elapsed().as_millis(),
    );
    if view.offset > 0
        && let Some(cell) = res.pointer_mut("/content/0/text")
    {
        *cell = json!(ex.markdown.trim_start_matches('\n'));
    }
    if let Some(sc) = res.pointer_mut("/structuredContent") {
        if !ex.thin {
            sc["read_status"] = json!(rendered.status);
            sc["content_complete"] = json!(rendered.complete);
        }
        if let Some(state) = rendered.state.as_object() {
            for (key, value) in state {
                sc[key] = value.clone();
            }
        }
        if rendered.verdict.is_some()
            && let Some(object) = sc.as_object_mut()
        {
            object.remove("content_kind");
        }
    }
    res["_meta"]["com.donsetch/fetch-debug"]["bypass"] = json!({
        "provider": "brightdata",
        "cache": outcome.cached,
    });
    if !opts.link_urls {
        apply_link_handles(daemon, &mut res).await;
    }
    Some(res)
}

/// The same-site page a contentless document sends script-less clients
/// to: its `<noscript>` refresh, or, for a document with no text at all,
/// its declared English alternate (where its script would send a
/// browser). None when it leads nowhere new.
fn noscript_hop(body: &[u8], page_url: &str) -> Option<String> {
    let page = crate::detect::substance::assess_html(body, page_url);
    if page.verdict.is_content() {
        return None;
    }
    let target = page.noscript_redirect.or(page.language_hop)?;
    let (from, to) = (
        url::Url::parse(page_url).ok()?,
        url::Url::parse(&target).ok()?,
    );
    let site = |u: &url::Url| {
        u.host_str()
            .map(|h| psl::domain_str(h).unwrap_or(h).to_ascii_lowercase())
    };
    (matches!(to.scheme(), "http" | "https")
        && site(&from).is_some()
        && site(&from) == site(&to)
        && !same_fetch_url(&target, page_url))
    .then_some(target)
}

/// The honest failure for a document that carries no content: what it is,
/// quoted where it says so itself, and what to do instead. Not "retry": the
/// same document comes back.
fn shell_failure(
    url: &str,
    verdict: Option<crate::detect::substance::Verdict>,
    out: Option<&crate::fetch::client::FetchOutcome>,
) -> (String, &'static str, &'static str) {
    use crate::detect::substance::Verdict as V;
    const ELSEWHERE: &str = "the content renders in a browser after scripts run: look for the same content in a server-rendered page, a feed or an API of this site, or another source (web_search)";
    let notice = match verdict {
        Some(V::Notice | V::Loading | V::Shell) => {
            out.and_then(|o| crate::detect::substance::assess_html(&o.body, &o.url).notice)
        }
        _ => None,
    };
    match (verdict, notice) {
        (Some(V::Notice), Some(text)) => {
            let transient = {
                let l = text.to_lowercase();
                l.contains("try again") || l.contains("temporar")
            };
            (
                format!(
                    "no readable content at {url} : the page shows a notice instead of its content: \"{text}\""
                ),
                if transient { "transient" } else { "permanent" },
                if transient {
                    "the site reports a temporary failure: retry later, or choose another source"
                } else {
                    "the notice is the site's answer for this client: choose another source for this content (web_search)"
                },
            )
        }
        (Some(V::Loading), _) => (
            format!(
                "no readable content at {url} : the page is a loading placeholder; its content is fetched by scripts in a browser"
            ),
            "permanent",
            ELSEWHERE,
        ),
        (Some(V::Empty), _) => (
            format!(
                "no readable content at {url} : the document has no visible text; the page is built by scripts in a browser"
            ),
            "permanent",
            ELSEWHERE,
        ),
        (Some(_), _) => (
            format!(
                "no readable content at {url} : the page is a client-side app frame (navigation, labels, legal lines) without its content"
            ),
            "permanent",
            ELSEWHERE,
        ),
        (None, _) => (
            format!(
                "no readable content at {url} : the page renders client-side and did not hydrate"
            ),
            "transient",
            "retry later, or choose another source for this page",
        ),
    }
}

/// Short, sentence-free, identifier-dominated extraction = a
/// framework shell (React server dumps leak identifiers as DOM
/// text nodes). Real prose has sentences.
fn is_framework_shell(ex: &extract::Extracted) -> bool {
    ex.via.is_none() && looks_like_shell_text(&ex.markdown)
}

fn looks_like_shell_text(markdown: &str) -> bool {
    if markdown.len() > 1500 {
        return false;
    }
    let sentences = markdown
        .split(['.', '!', '?', '\n'])
        .filter(|s| s.split(' ').filter(|w| w.chars().count() > 3).count() >= 6)
        .count();
    if sentences >= 2 {
        return false;
    }
    let tokens: Vec<&str> = markdown.split_whitespace().collect();
    if tokens.len() < 8 {
        // A tiny fragment is a shell only when it is a spinner
        // prompt; a short real profile card ("cristiano / 679M
        // followers") must not be killed by bare smallness.
        let lower = markdown.to_ascii_lowercase();
        return lower.contains("please wait") || lower.contains("one moment");
    }
    let ident = tokens
        .iter()
        .filter(|t| {
            // A prose word = plain letters. Everything else (version
            // strings, paths, bracket arrays, snake_case, camelCase,
            // scheme:// tokens) is framework residue.
            let t = t.trim_matches(|c: char| !c.is_alphanumeric() && c != '_');
            !t.is_empty()
                && (t.contains('_')
                    || t.contains('/')
                    || t.contains('[')
                    || t.contains(':')
                    || (t.chars().any(|c| c.is_ascii_digit())
                        && t.chars().any(|c| !c.is_alphanumeric()))
                    || t.char_indices().skip(1).any(|(i, ch)| {
                        ch.is_uppercase() && t[..i].chars().last().is_some_and(|c| c.is_lowercase())
                    }))
        })
        .count();
    ident * 100 / tokens.len() >= 40
}

/// Remove vertical key/value metric tables (a WAF quota blob fused beside a
/// real page) from a document that is otherwise prose. The table is noise the
/// page never showed a reader; the prose is what they came for.
/// Authored documentation tables (e.g. `| Parameter | Default |` or prose
/// descriptions in column 2) are preserved intact.
fn strip_metric_tables(markdown: &str) -> String {
    if crate::extract::metric_table(markdown) {
        return markdown.to_string();
    }
    fn flush<'a>(block: &mut Vec<&'a str>, out: &mut Vec<&'a str>) {
        let authored_header = block
            .iter()
            .find(|line| line.trim_start().starts_with('|'))
            .is_some_and(|first| {
                let cells: Vec<&str> = first
                    .trim()
                    .trim_matches('|')
                    .split('|')
                    .map(str::trim)
                    .collect();
                cells.len() == 2
                    && !crate::extract::is_metric_kv_row(&cells)
                    && cells[0]
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_uppercase())
            });
        let metric = !authored_header
            && block
                .iter()
                .filter(|line| line.trim_start().starts_with('|'))
                .filter(|line| {
                    let cells: Vec<&str> = line
                        .trim()
                        .trim_matches('|')
                        .split('|')
                        .map(str::trim)
                        .collect();
                    crate::extract::is_metric_kv_row(&cells)
                })
                .count()
                >= 3;
        if !metric {
            out.append(block);
        }
        block.clear();
    }
    let mut out: Vec<&str> = Vec::new();
    let mut block: Vec<&str> = Vec::new();
    for line in markdown.lines() {
        if line.trim_start().starts_with('|') {
            block.push(line);
        } else {
            flush(&mut block, &mut out);
            out.push(line);
        }
    }
    flush(&mut block, &mut out);
    out.join("\n")
}

fn not_the_page(markdown: &str, outcome: &crate::fetch::client::FetchOutcome) -> bool {
    let chars = markdown.chars().count();
    // A shell whose extraction carries a real document (server-rendered JSON)
    // is content; a shell with a short extraction is not. A failed contract is
    // only a gate when the contract named one, so a short ordinary page keeps
    // its own (thin) verdict.
    let short_shell = outcome.class == donsetch_fetch::Class::Shell && chars < 800;
    outcome.gate
        || short_shell
        || crate::extract::metric_table(markdown)
        || donsetch_fetch::contract::locale_picker_text(markdown)
}

/// Reject interstitials that survived extraction. A verified page can
/// discuss bot walls, and a PDF can print the instructions verbatim.
fn content_fail(
    ex: &extract::Extracted,
    url: &str,
    status: u16,
    verified: bool,
    has_verdict: bool,
) -> Option<(String, &'static str, &'static str)> {
    if ex.pdf_pages.is_some() {
        return None;
    }
    let markdown = &ex.markdown;
    if let Some(wall) = crate::detect::walls::text_wall(markdown)
        && !(verified && matches!(wall, Verdict::Challenge(_) | Verdict::Blocked))
    {
        if wall == Verdict::AuthWall {
            return Some((
                format!("login required at {url}"),
                "walled",
                "the page needs a signed-in session, which fetch does not carry; use an accessible source",
            ));
        }
        return Some((
            format!(
                "blocked at {url} : the page is an anti-bot challenge that did not clear (the extracted text is the interstitial, not content)"
            ),
            "walled",
            "retry later : the challenge may clear; a configured unlocker can try this class",
        ));
    }
    // A document verdict already judged the frame; the markdown test is
    // for reads without one.
    if !has_verdict
        && (200..300).contains(&status)
        && crate::extract::quality::chrome_only(markdown)
    {
        return Some((
            format!(
                "blocked at {url} : the page rendered only navigation and login chrome (an empty shell or a login wall), no content"
            ),
            "walled",
            "use an interactive browser session for sites like these : the page may be a client-rendered shell or a login wall",
        ));
    }
    None
}

/// v4.7 V03: JSON data-endpoint URL check : the path names a `.json`
/// document (reddit `.json`, API dumps; query and fragment stripped,
/// case-insensitive). A structured payload is terminal at the local
/// fetch : a rendered document cannot improve it.
pub(super) fn is_json_url_like(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_lowercase();
    path.ends_with(".json")
}

/// A response whose content type declares JSON (application/json,
/// application/ld+json, application/problem+json, ...).
fn ct_is_json(headers: &[(String, String)]) -> bool {
    headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("content-type") && value.to_lowercase().contains("json")
    })
}

/// A fetched outcome that is a JSON data endpoint : its URL names a
/// `.json` document or the response itself is JSON.
fn is_json_endpoint(o: &crate::fetch::client::FetchOutcome) -> bool {
    is_json_url_like(&o.url) || ct_is_json(&o.headers)
}

/// OCR the page's first content images (up to 4, 5 MB each,
/// SSRF-guarded): the `image text` section to append to the document,
/// and the state for the structured result. Runs only when asked.
pub(super) async fn image_ocr(
    daemon: &Arc<Daemon>,
    images: &[(String, String)],
) -> (String, Value) {
    #[cfg(not(feature = "ocr"))]
    {
        let _ = (daemon, images);
        (
            String::new(),
            json!("unavailable : this build lacks the ocr feature"),
        )
    }
    #[cfg(feature = "ocr")]
    {
        const MAX_IMAGES: usize = 4;
        const MAX_BYTES: usize = 5 * 1024 * 1024;
        if images.is_empty() {
            return (String::new(), json!({"images": 0, "ocred": 0}));
        }
        let mut section = String::from("\n## image text (OCR)\n");
        let mut ocred = 0usize;
        use futures_util::{StreamExt, stream};
        let candidates = images.iter().take(MAX_IMAGES).cloned().collect::<Vec<_>>();
        let downloads = stream::iter(candidates.into_iter().map(|(alt, src)| {
            let fetcher = Arc::clone(&daemon.fetcher);
            async move {
                if !src.starts_with("http://") && !src.starts_with("https://") {
                    return (alt, src, None);
                }
                // The fetcher's DNS/redirect guards also apply after this fast guard.
                if url::Url::parse(&src)
                    .ok()
                    .and_then(|u| u.host_str().map(String::from))
                    .is_none_or(|h| crate::fetch::guards::is_ssrf_host(&h))
                {
                    return (alt, src, None);
                }
                // Cookie-less, wire-capped (5 MiB), SSRF- and rule-guarded fetch
                // so untrusted <img> URLs never receive session cookies or buffer 64 MiB.
                let bytes = match tokio::time::timeout(
                    std::time::Duration::from_secs(12),
                    fetcher.layer().fetch_image_bounded(
                        &src,
                        MAX_BYTES,
                        std::time::Duration::from_secs(12),
                    ),
                )
                .await
                {
                    Ok(Ok(body)) if body.len() <= MAX_BYTES => Some(body),
                    _ => None,
                };
                (alt, src, bytes)
            }
        }))
        .buffered(2)
        .collect::<Vec<_>>()
        .await;
        // Keep document order and serialize inference through the existing
        // engine; only independent network waits overlap.
        for (alt, src, bytes) in downloads {
            let Some(bytes) = bytes else {
                section.push_str(&format!("- {src}: [unavailable]\n"));
                continue;
            };
            let ocr_result = tokio::task::spawn_blocking(move || {
                let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
                    .with_guessed_format()
                    .map_err(|e| e.to_string())?;
                let mut limits = image::Limits::default();
                limits.max_alloc = Some(128 * 1024 * 1024);
                limits.max_image_width = Some(16_384);
                limits.max_image_height = Some(16_384);
                reader.limits(limits);
                let img = reader.decode().map_err(|e| e.to_string())?;
                let rgba = img.into_rgba8();
                let (w, h) = (rgba.width() as usize, rgba.height() as usize);
                let bitmap = crate::pdf::pixels::PageBitmap {
                    w,
                    h,
                    // PDF's bitmap contract is BGRA; image decoders return RGBA.
                    buf: {
                        let mut pixels = rgba.into_raw();
                        for pixel in pixels.as_chunks_mut::<4>().0 {
                            pixel.swap(0, 2);
                        }
                        pixels
                    },
                    page_w_pt: w as f32,
                    page_h_pt: h as f32,
                };
                let (lines, _kind) = crate::pdf::ocr::ocr_page(&bitmap, "auto")?;
                let text: String = lines
                    .iter()
                    .map(|l| l.text.trim())
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<_>>()
                    .join("  ");
                Ok::<String, String>(text)
            })
            .await;
            match ocr_result {
                Ok(Ok(text)) if !text.trim().is_empty() => {
                    ocred += 1;
                    let t: String = text.chars().take(400).collect();
                    if alt.is_empty() {
                        section.push_str(&format!("- {src}: {t}\n"));
                    } else {
                        section.push_str(&format!("- {alt} ({src}): {t}\n"));
                    }
                }
                Ok(Ok(_)) => section.push_str(&format!("- {src}: [no text detected]\n")),
                Ok(Err(error)) => section.push_str(&format!("- {src}: [OCR failed: {error}]\n")),
                Err(error) => section.push_str(&format!("- {src}: [OCR task failed: {error}]\n")),
            }
        }
        (
            section,
            json!({ "images": images.len().min(MAX_IMAGES), "ocred": ocred }),
        )
    }
}

/// How this read was obtained, in the words written into the change notice:
/// a fresh browser render, a cached browser render, a replayed API request, or a
/// local read with no browser.
fn read_route(res: &Value) -> &'static str {
    match res
        .pointer("/structuredContent/transport")
        .and_then(Value::as_str)
    {
        Some(REPLAY) => REPLAY,
        Some("browser:cache") => "browser cache",
        Some(t) if t.starts_with("browser:") => "browser",
        _ => "no browser",
    }
}

/// v3 page history: record the fingerprint, compare with the
/// previous fetch, and stamp the change verdict into the result.
/// With `since_last`, collapse the output to the delta (or the
/// unchanged verdict) instead of the full content.
/// What the extractor learned about one fetched page : the
/// page-history record input.
pub(super) struct PageFacts<'a> {
    fingerprint: Option<&'a str>,
    markdown: &'a str,
    title: Option<&'a str>,
    /// Full page was rendered (not cut by pagination).
    complete: bool,
    /// True when the response is a `must_contain` probe rather than page text.
    is_probe: bool,
    /// Pagination offset of the returned view (`0` for the first chunk).
    offset: usize,
}

pub(super) fn apply_page_history(
    daemon: &Arc<Daemon>,
    res: &mut Value,
    url: &str,
    facts: PageFacts<'_>,
    since_last: bool,
) {
    let (ex_fingerprint, ex_markdown, ex_title, complete, is_probe, offset) = (
        facts.fingerprint,
        facts.markdown,
        facts.title,
        facts.complete,
        facts.is_probe,
        facts.offset,
    );
    let Some(fp) = ex_fingerprint else {
        // No fingerprint: nothing about this read is change-trackable
        // (adapter/fallback/probe paths). Say so in the verdict field
        // instead of omitting it; a since_last check additionally gets
        // the note, since a full page would otherwise read as if the
        // check had run.
        if let Some(sc) = res.pointer_mut("/structuredContent")
            && (since_last || !is_probe)
        {
            sc["changed"] = json!("no_baseline");
        }
        if since_last
            && let Some(cell) = res.pointer_mut("/content/0/text")
            && let Some(md) = cell.as_str().map(String::from)
        {
            *cell = json!(format!(
                "*[since_last: no prior snapshot (change tracking is unavailable for this read) : returning full content]*\n\n{md}"
            ));
        }
        return;
    };
    // The text of a replay has another layout than that of the loaded page, so the
    // two would always differ: replays are recorded under a key of their own.
    let (record, earlier) = if read_route(res) == REPLAY {
        (format!("{REPLAY} {url}"), REPLAY)
    } else {
        (url.to_string(), "read")
    };
    let mut hist = daemon
        .history
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let prev = hist.record(
        &record,
        fp,
        ex_markdown.len(),
        ex_title,
        if complete { ex_markdown } else { "" },
    );
    hist.flush();
    drop(hist);

    let (changed, delta, excerpt, ago) = match &prev {
        Some(p) if p.fingerprint == fp => (
            "unchanged".to_string(),
            None,
            None,
            now_unix().saturating_sub(p.at),
        ),
        Some(p) if complete && p.text.is_some() => {
            let old = p.text.as_deref().unwrap_or("");
            let (kind, delta, excerpt) =
                crate::pages::history::compare(old, ex_markdown, since_last);
            (
                kind.label().to_string(),
                delta,
                excerpt,
                now_unix().saturating_sub(p.at),
            )
        }
        Some(p) => (
            "changed".to_string(),
            None,
            None,
            now_unix().saturating_sub(p.at),
        ),
        None => ("new".to_string(), None, None, 0),
    };

    // since_last: collapse the payload to the verdict. When there is
    // nothing to compare against (a first read, or a copy too large to
    // keep) the page itself is the answer, so the agent never pays a
    // second call for what this one already fetched. When the changed
    // block is small or the whole document is one block (e.g. JSON / UUID),
    // include the bounded new content / diff directly.
    if since_last {
        let title_line = ex_title.map(|t| format!("# {t}\n")).unwrap_or_default();
        let collapsed = match (changed.as_str(), &delta) {
            ("unchanged", _) => Some(format!(
                "{title_line}{url}\n\n*unchanged since last fetch ({ago}s ago)*\n"
            )),
            (_, Some(d)) => {
                let mut report = format!(
                    "{title_line}{url}\n\n*changed since last fetch ({changed}, {ago}s ago):*\n\n- {d}\n"
                );
                match &excerpt {
                    Some((body, truncated)) => {
                        report.push('\n');
                        report.push_str(body);
                        report.push('\n');
                        if *truncated {
                            report.push_str(
                                "\n*(truncated — refetch without since_last for full content)*\n",
                            );
                        }
                    }
                    None => {
                        report.push_str("\n*(full content: refetch without since_last)*\n");
                    }
                }
                Some(report)
            }
            _ => None,
        };
        if let Some(body) = &collapsed {
            // The answer is a change report, not the page: no cut-off to
            // resume, and the size is the report's.
            if let Some(sc) = res.pointer_mut("/structuredContent") {
                if let Some(object) = sc.as_object_mut() {
                    object.remove("next_offset");
                }
                sc["read_status"] = json!("change_report");
                sc["content_complete"] = json!(false);
            }
            res["_meta"]["com.donsetch/fetch-debug"]["tokens_est"] = json!(body.len() / 4);
        }
        if let Some(cell) = res.pointer_mut("/content/0/text") {
            match collapsed {
                Some(body) => *cell = json!(body),
                None => {
                    let note = if changed == "new" {
                        format!("no earlier {earlier} of this URL to compare with")
                    } else {
                        format!(
                            "changed since last fetch ({changed}, {ago}s ago), and no stored copy to compare with"
                        )
                    };
                    let md = cell.as_str().unwrap_or_default().to_string();
                    *cell = json!(format!(
                        "*[since_last: {note} : full content follows]*\n\n{md}"
                    ));
                }
            }
        }
    } else if changed != "new" && !is_probe && offset == 0 {
        // A change note in the content: ONE line, never the delta
        // body. The section-level diff belongs to `since_last` (and
        // to structuredContent.changed_sections); the unasked prepend
        // repeated every extracted fragment into the header and was
        // 34% of a product-page answer (#289).
        // Read before `cell` borrows `res` mutably below.
        let route = read_route(res);
        if delta.is_some()
            && let Some(cell) = res.pointer_mut("/content/0/text")
            && let Some(md) = cell.as_str().map(String::from)
        {
            // The fingerprint of this read's markdown is compared with this
            // server's previous read of the URL, whichever route produced
            // either: a browser render after a local read differs while the
            // site serves the same content. This read's route is in the line
            // so the reader can attribute the difference to it; the line is
            // short because it is prepended to every changed read.
            let ago_part = if ago > 0 {
                format!(" {ago}s ago")
            } else {
                String::new()
            };
            *cell = json!(format!(
                "*[differs vs donsetch read{ago_part}; this read: {route}; to get only changed sections: since_last=true]*\n\n{md}"
            ));
        }
    }

    // Change state affects the next model decision. Opaque fingerprints and
    // observation age are client diagnostics.
    if let Some(sc) = res.pointer_mut("/structuredContent") {
        if since_last || !is_probe {
            sc["changed"] = json!(changed);
        }
        if let Some(d) = &delta
            && (since_last || !is_probe)
        {
            sc["changed_sections"] = json!(d);
        }
    }
    res["_meta"]["com.donsetch/fetch-debug"]["fingerprint"] = json!(fp);
    if ago > 0 {
        res["_meta"]["com.donsetch/fetch-debug"]["history_age_s"] = json!(ago);
    }
}

pub(super) fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// v3 reference handles: rewrite markdown links in a fetch result
/// to `L{n}` handles and expose the count as compact machine state.
/// Mutates `res` in place; no-op when links aren't in the output.
pub(super) async fn apply_link_handles(daemon: &Arc<Daemon>, res: &mut Value) {
    // When handles are disabled, links keep their hrefs.
    if !crate::handles::handles_enabled() {
        return;
    }
    let Some(text) = res
        .pointer("/content/0/text")
        .and_then(Value::as_str)
        .map(String::from)
    else {
        return;
    };
    let mut ht = daemon.handles.lock().await;
    let (new_md, n) = ht.replace_link_urls(&text);
    if n == 0 {
        return;
    }
    ht.flush();
    if let Some(cell) = res.pointer_mut("/content/0/text") {
        *cell = json!(new_md);
    }
    if let Some(sc) = res.pointer_mut("/structuredContent") {
        sc["link_handles"] = json!(n);
    }
}

/// Remove only frontmatter represented by the wrapper's canonical source
/// header. Byline, publication date and summaries remain evidence.
pub(super) fn strip_source_frontmatter(markdown: &str, url: &str, title: Option<&str>) -> String {
    const FRONTMATTER_LINES: usize = 8;
    let mut dropped_title = false;
    let mut dropped_url = false;
    let mut lines = Vec::new();
    for (index, line) in markdown.lines().enumerate() {
        let is_same_title = title.is_some_and(|title| {
            line.strip_prefix("# ")
                .is_some_and(|candidate| candidate.trim() == title.trim())
        });
        if index < FRONTMATTER_LINES && !dropped_title && is_same_title {
            dropped_title = true;
            continue;
        }
        if index < FRONTMATTER_LINES && !dropped_url && same_fetch_url(line.trim(), url) {
            dropped_url = true;
            continue;
        }
        lines.push(line);
    }
    lines.join("\n").trim().to_string()
}

pub(super) fn same_fetch_url(candidate: &str, expected: &str) -> bool {
    match (url::Url::parse(candidate), url::Url::parse(expected)) {
        (Ok(candidate), Ok(expected)) => candidate == expected,
        _ => candidate == expected,
    }
}

/// Present one canonical title and source URL followed by the evidence body.
pub(super) fn format_fetch_markdown(
    ex: &extract::Extracted,
    source_url: &str,
    display_url: &str,
) -> String {
    let body = strip_source_frontmatter(&ex.markdown, source_url, ex.title.as_deref());
    let mut markdown = String::new();
    if let Some(title) = &ex.title {
        markdown.push_str(&format!("# {title}\n"));
    }
    markdown.push_str(display_url);
    if !body.is_empty() {
        markdown.push_str("\n\n");
        markdown.push_str(&body);
    }
    markdown
}

/// B4 agent-outcome feedback (default off). Soft-demote the
/// (class, host) when the agent's own verification failed:
/// must_contain returned NO MATCH, or the page was unreadable
/// (thin / SoftNotFound). Walls never count: a challenge is a
/// routing fact, not a quality fact. Never fetches anything.
fn maybe_record_agent_outcome(
    daemon: &Daemon,
    host: &str,
    view: &extract::view::View,
    ex: &extract::Extracted,
    verdict: &str,
    probe: Option<extract::view::Verdict>,
) {
    if !crate::config::cfg().search.outcome_feedback {
        return;
    }
    // Wall family (Debug format carries the vendor): routing, not
    // quality. SoftNotFound is a real content failure and falls through.
    if verdict.starts_with("Challenge") || matches!(verdict, "AuthWall" | "Paywall" | "Blocked") {
        return;
    }
    let class = crate::search::outcome_class(
        !view.must_contain.is_empty(),
        view.focus.is_some() || view.toc || view.section.is_some(),
    );
    let probe_miss = probe == Some(extract::view::Verdict::NoMatch);
    let unreadable = ex.thin || verdict == "SoftNotFound";
    if probe_miss || unreadable {
        daemon.searcher.observe_outcome_miss(class, host);
    }
}

pub(super) fn finish_result(
    ex: &extract::Extracted,
    fetch: &str,
    status: u16,
    verdict: &str,
    url: &str,
    trace: &Trace,
    elapsed_ms: u128,
) -> Value {
    // PDF per-page stats: chars, ocr flag, per-page confidence.
    // Cap at 50 pages to avoid blowing up the response on large
    // PDFs (a 1000-page PDF produces 60K of per-page JSON alone).
    // The summary (total pages, ocr pages, mean confidence) is
    // always included; per_page detail is capped.
    let pdf = ex.pdf_pages.as_ref().map(|pages| {
        let ocr_pages = pages.iter().filter(|p| p.ocr).count();
        let mean_conf = if pages.is_empty() {
            0.0
        } else {
            pages.iter().map(|p| p.confidence).sum::<f32>() / pages.len() as f32
        };
        let capped: Vec<_> = pages.iter().take(50).collect();
        json!({
            "pages": pages.len(),
            "ocr_pages": ocr_pages,
            "mean_confidence": mean_conf,
            "per_page": capped,
            "per_page_capped": pages.len() > 50,
        })
    });
    // The model-facing object contains only state that can alter its next
    // action. Evidence itself appears once in the text block below.
    let mut structured = json!({
        "ok": true,
        "url": url,
        "content_ok": !ex.thin && verdict == "ContentOk",
        "content_kind": format!("{:?}", ex.content_kind),
        "read_status": if ex.thin { "thin" } else if ex.next_offset.is_some() || ex.markdown.len() < ex.total_chars { "partial" } else { "content" },
        "content_complete": !ex.thin && ex.next_offset.is_none() && ex.markdown.len() == ex.total_chars && ex.blocks_shown == ex.blocks_total && !ex.focus_omitted,
    });
    if let Some(partial) = &ex.partial {
        structured["partial"] = json!(true);
        structured["read_status"] = json!("partial");
        structured["content_complete"] = json!(false);
        structured["partial_reason"] = json!(partial.reason);
        structured["items_found"] = json!(partial.items_found);
        if ex.list_incomplete() {
            structured["next_action"] = json!(LIST_TIP);
        }
        if let Some(total) = partial.items_total {
            structured["items_total"] = json!(total);
        }
    }
    if ex.thin {
        structured["thin"] = json!(true);
    }
    // #292: repeated blocks/sections were omitted and marked in
    // place; the count makes the omission auditable without reading
    // the whole page.
    let omitted = ex
        .markdown
        .matches(crate::extract::render::REPEATED_MARKER_PREFIX)
        .count();
    if omitted > 0 {
        structured["omitted_repeats"] = json!(omitted);
    }
    if !matches!(ex.lang.as_str(), "" | "und" | "unknown") {
        structured["lang"] = json!(ex.lang);
    }
    if let Some(script) = ex.script
        && !matches!(script.as_str(), "" | "latin" | "other")
    {
        structured["script"] = json!(script.as_str());
    }
    if let Some(next_offset) = ex.next_offset {
        structured["next_offset"] = json!(next_offset);
    }
    if let Some(pdf) = &pdf {
        structured["pdf"] = json!({
            "pages": pdf["pages"],
            "ocr_pages": pdf["ocr_pages"],
        });
    }

    // Transport and extraction telemetry remains available to MCP clients but
    // no longer competes with source evidence in model context.
    let debug = json!({
        "status": (status != 0).then_some(status),
        "fetch": fetch,
        "verdict": verdict,
        "quality": ex.quality,
        "title": ex.title,
        "byline": ex.byline,
        "published": ex.published,
        "site": ex.site,
        "blocks_shown": ex.blocks_shown,
        "blocks_total": ex.blocks_total,
        "total_chars": ex.total_chars,
        "tokens_est": ex.tokens_est,
        "elapsed_ms": elapsed_ms,
        "escalation": trace.value(),
        "via": ex.via,
        "pdf": pdf,
    });
    json!({
        "content": [{"type": "text", "text": format_fetch_markdown(ex, url, url)}],
        "structuredContent": structured,
        "_meta": {"com.donsetch/fetch-debug": debug},
    })
}

/// v3 F2: per-result route hints from the self-improving store :
/// domains that consistently wall automated fetches carry the cost
/// in the open so the agent can budget or pick a faster source.
pub(super) async fn route_hints(
    daemon: &Arc<Daemon>,
    out: &crate::search::SearchOutcome,
) -> Vec<Option<String>> {
    let state = daemon.state.lock().await;
    out.results
        .iter()
        .map(|r| {
            let host = crate::search::rank::host_of(&r.url);
            state
                .is_known_walled(&host)
                .then(|| "· ⚠ often walled; the fetch may fail".to_string())
        })
        .collect()
}

pub(super) async fn bind_search_handles(
    daemon: &Arc<Daemon>,
    out: &crate::search::SearchOutcome,
) -> Vec<String> {
    let urls: Vec<String> = out.results.iter().map(|r| r.url.clone()).collect();
    bind_search_urls(daemon, &urls).await
}

pub(super) async fn bind_search_urls(daemon: &Arc<Daemon>, urls: &[String]) -> Vec<String> {
    // When handles are disabled (DONSETCH_URL_HANDLES=off), return
    // empty vec : search results show raw URLs instead.
    if !daemon.search_handles || !crate::handles::handles_enabled() {
        return Vec::new();
    }
    let mut ht = daemon.handles.lock().await;
    let hs = ht.set_search_results(urls);
    // Search handles are in-memory only : no flush.
    hs
}

#[cfg(test)]
mod bypass_content_tests {
    use super::*;
    use crate::search::byok::store::{ByokConfig, KeyEntry, KeyState, ProviderConfig};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // Nextest isolates the process-wide key store and daemon state.
    #[tokio::test]
    async fn unlocker_rejects_and_evicts_shells_but_returns_real_content() {
        let cache = crate::paths::cache_dir();
        ByokConfig {
            default: "local".into(),
            providers: vec![ProviderConfig {
                name: "unlocker".into(),
                keys: vec![KeyEntry {
                    key: "fixture-token::fixture-zone".into(),
                    state: KeyState::Active,
                    ts: 0,
                }],
            }],
        }
        .save();
        let daemon = Arc::new(Daemon::new().await.unwrap());
        for (name, html, accepted) in [
            (
                "shell",
                "<html><body><nav>Home Login Sign up Menu Privacy Terms</nav></body></html>",
                false,
            ),
            (
                "article",
                "<html><body><article><h1>Reliable delivery</h1><p>A delivery system records each attempt before contacting the provider. Its deadline covers the complete operation and cancellation releases resources immediately. The next request can then continue without inheriting a stale pending operation.</p></article></body></html>",
                true,
            ),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = format!("http://{}/request", listener.local_addr().unwrap());
            let body =
                json!({"status_code":200,"headers":{"content-type":"text/html"},"body":html})
                    .to_string();
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 4096];
                assert!(socket.read(&mut request).await.unwrap() > 0);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            });
            let cfg = crate::fetch::bypass::BypassConfig {
                endpoint,
                ..Default::default()
            };
            let url = format!("https://fixture.example/{name}");
            crate::fetch::bypass::unlock("fixture-token::fixture-zone", &url, &cfg, &cache)
                .await
                .unwrap();
            server.await.unwrap();
            assert!(
                crate::fetch::bypass::unlock("fixture-token::fixture-zone", &url, &cfg, &cache)
                    .await
                    .unwrap()
                    .cached
            );
            let mut trace = Trace::default();
            let result = try_bypass(
                &daemon,
                &url,
                &ExtractOptions::default(),
                &extract::view::View {
                    max_chars: 16_000,
                    ..Default::default()
                },
                &mut trace,
            )
            .await;
            assert_eq!(
                result.is_some(),
                accepted,
                "{name}: unlocker content contract: {result:?}"
            );
            if accepted {
                assert!(
                    result.unwrap()["content"][0]["text"]
                        .as_str()
                        .unwrap()
                        .contains("Reliable delivery")
                );
                // Simulate hitting the document limit before projection. The
                // phrase is absent in the prefix and present in the complete page.
                for (limit, verdict) in [(200, "unverified"), (16_000, "match")] {
                    let (mut opts, view) =
                        fetch_view(&json!({"must_contain": "stale pending operation"})).unwrap();
                    opts.max_chars = Some(limit);
                    let reply = try_bypass(&daemon, &url, &opts, &view, &mut trace)
                        .await
                        .unwrap();
                    assert_eq!(
                        reply["structuredContent"]["must_contain"]["verdict"], verdict,
                        "{reply}"
                    );
                }
            } else {
                // The fixture listener is gone: a stale cache would return Ok.
                assert!(
                    crate::fetch::bypass::unlock("fixture-token::fixture-zone", &url, &cfg, &cache)
                        .await
                        .is_err(),
                    "rejected shell remained cached"
                );
            }
        }
    }

    // The unlocker's answer carries the page inside a JSON string, so its
    // bytes are UTF-8 whatever charset the target's Content-Type names.
    // Nextest isolates the process-wide key store and daemon state.
    #[tokio::test]
    async fn an_unlocked_page_reads_as_utf8_whatever_charset_the_target_names() {
        let cache = crate::paths::cache_dir();
        ByokConfig {
            default: "local".into(),
            providers: vec![ProviderConfig {
                name: "unlocker".into(),
                keys: vec![KeyEntry {
                    key: "fixture-token::fixture-zone".into(),
                    state: KeyState::Active,
                    ts: 0,
                }],
            }],
        }
        .save();
        let daemon = Arc::new(Daemon::new().await.unwrap());
        let ru = "Привет, мир! Это обычная страница из разблокировщика, в ней достаточно \
                  текста, чтобы извлечение не сочло её пустой оболочкой. Съешь же ещё этих \
                  мягких французских булок да выпей чаю. Вторая фраза тоже на русском языке.";
        let text = format!("{ru}\n{ru}\n");
        let article = format!("<article><h1>Заголовок страницы</h1><p>{ru}</p></article>");
        let html =
            format!("<html><head><title>Страница</title></head><body>{article}</body></html>");
        let feed = format!(
            "<?xml version=\"1.0\" encoding=\"windows-1251\"?><rss version=\"2.0\"><channel>\
             <title>Новости</title><link>https://news.example/</link><item>\
             <title>Первая новость дня</title><link>https://news.example/1</link>\
             <description>{ru}</description></item></channel></rss>"
        );
        // The last two are negatives: a UTF-8 label, and an empty type, which
        // must still take the HTML route (a body without <html> is not shown
        // as raw markup).
        let doc = format!("<body>{article}</body>");
        let mut wrong = Vec::new();
        for (name, ct, body) in [
            ("text-1251", "text/plain; charset=windows-1251", &text),
            (
                "feed-1251",
                "application/rss+xml; charset=windows-1251",
                &feed,
            ),
            ("html-1251", "text/html; charset=windows-1251", &html),
            ("text-utf8", "text/plain; charset=utf-8", &text),
            ("doc-no-type", "", &doc),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = format!("http://{}/request", listener.local_addr().unwrap());
            let answer =
                json!({"status_code":200,"headers":{"content-type":ct},"body":body}).to_string();
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 4096];
                assert!(socket.read(&mut request).await.unwrap() > 0);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            });
            let cfg = crate::fetch::bypass::BypassConfig {
                endpoint,
                ..Default::default()
            };
            let url = format!("https://fixture.example/{name}");
            // Primes the solve cache; try_bypass reads the page from it.
            crate::fetch::bypass::unlock("fixture-token::fixture-zone", &url, &cfg, &cache)
                .await
                .unwrap();
            server.await.unwrap();
            let mut trace = Trace::default();
            match try_bypass(
                &daemon,
                &url,
                &ExtractOptions::default(),
                &extract::view::View {
                    max_chars: 16_000,
                    ..Default::default()
                },
                &mut trace,
            )
            .await
            {
                None => wrong.push(format!("{name}: refused: {}", trace.value())),
                Some(result) => {
                    let shown = result["content"][0]["text"].as_str().unwrap_or_default();
                    if !shown.contains("Привет, мир!") || shown.contains("<article>") {
                        wrong.push(format!(
                            "{name} ({ct}): {} {shown}",
                            result["structuredContent"]
                        ));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}

#[cfg(test)]
mod page_history_signal_tests {
    use super::*;

    // V08: a read with no fingerprint (adapter/fallback/probe paths)
    // can never answer a since_last check; it must say so instead of
    // silently returning a full page with no verdict and no signal.
    #[tokio::test]
    async fn since_last_without_a_fingerprint_signals_no_baseline() {
        let daemon = Arc::new(Daemon::new().await.unwrap());
        let mut res = json!({
            "content": [{"type": "text", "text": "# T\nhttps://x.test/\n\nbody"}],
            "structuredContent": {"ok": true},
        });
        apply_page_history(
            &daemon,
            &mut res,
            "https://x.test/no-fingerprint",
            PageFacts {
                fingerprint: None,
                markdown: "body",
                title: Some("T"),
                complete: true,
                is_probe: false,
                offset: 0,
            },
            true,
        );
        assert_eq!(res["structuredContent"]["changed"], "no_baseline");
        let text = res["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("no prior snapshot"), "got: {text}");
    }

    // V08: a first-seen URL (fingerprint present, no prior record) is
    // labeled, not told "new since last fetch (0s ago)".
    #[tokio::test]
    async fn since_last_on_a_first_seen_url_says_no_prior_snapshot() {
        let daemon = Arc::new(Daemon::new().await.unwrap());
        let mut res = json!({
            "content": [{"type": "text", "text": "# T\nhttps://x.test/\n\nbody"}],
            "structuredContent": {"ok": true},
        });
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        apply_page_history(
            &daemon,
            &mut res,
            &format!("https://x.test/first-seen-{unique}"),
            PageFacts {
                fingerprint: Some("deadbeef"),
                markdown: "body",
                title: Some("T"),
                complete: true,
                is_probe: false,
                offset: 0,
            },
            true,
        );
        assert_eq!(res["structuredContent"]["changed"], "new");
        // The page is the answer on a first read: one call, not two.
        let text = res["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("no earlier read"), "got: {text}");
        assert!(text.contains("full content follows"), "got: {text}");
        assert!(text.contains("\nbody"), "got: {text}");
    }

    // An unchanged page collapses to one line on the second since_last
    // read, whatever path produced it; a page with no fingerprint of its
    // own (a text fallback, a feed) is fingerprinted from its text.
    #[tokio::test]
    async fn since_last_collapses_an_unchanged_page_on_the_second_read() {
        let daemon = Arc::new(Daemon::new().await.unwrap());
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let url = format!("https://x.test/second-read-{unique}");
        let fp = crate::pages::history::PageHistory::fingerprint("body of the page");
        let mut texts = Vec::new();
        let mut statuses = Vec::new();
        let mut has_next = Vec::new();
        for _ in 0..2 {
            let mut res = json!({
                "content": [{"type": "text", "text": "# T\nhttps://x.test/\n\nbody of the page"}],
                "structuredContent": {"ok": true, "read_status": "partial", "next_offset": 15706},
            });
            apply_page_history(
                &daemon,
                &mut res,
                &url,
                PageFacts {
                    fingerprint: Some(&fp),
                    markdown: "body of the page",
                    title: Some("T"),
                    complete: true,
                    is_probe: false,
                    offset: 0,
                },
                true,
            );
            texts.push(res["content"][0]["text"].as_str().unwrap().to_string());
            statuses.push(
                res["structuredContent"]["read_status"]
                    .as_str()
                    .unwrap_or("")
                    .to_string(),
            );
            has_next.push(res["structuredContent"].get("next_offset").is_some());
        }
        assert_eq!(statuses[1], "change_report");
        assert!(!has_next[1], "a change report has nothing to resume");
        assert!(
            texts[0].contains("full content follows"),
            "got: {}",
            texts[0]
        );
        assert!(
            texts[1].contains("unchanged since last fetch"),
            "got: {}",
            texts[1]
        );
        assert!(!texts[1].contains("body of the page"), "got: {}", texts[1]);
    }

    /// Two plain (non-since_last) reads of one URL; returns the second read's
    /// text. `second_transport` is the second read's route, or None for a
    /// local read, which carries no `transport` field.
    async fn second_read_text(first: &str, second: &str, second_transport: Option<&str>) -> String {
        let daemon = Arc::new(Daemon::new().await.unwrap());
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let url = format!("https://x.test/route-note-{unique}");
        let mut last = String::new();
        for (body, transport) in [(first, None), (second, second_transport)] {
            let fp = crate::pages::history::PageHistory::fingerprint(body);
            let mut sc = json!({"ok": true});
            if let Some(t) = transport {
                sc["transport"] = json!(t);
            }
            let mut res = json!({
                "content": [{"type": "text", "text": format!("# T\nhttps://x.test/\n\n{body}")}],
                "structuredContent": sc,
            });
            apply_page_history(
                &daemon,
                &mut res,
                &url,
                PageFacts {
                    fingerprint: Some(&fp),
                    markdown: body,
                    title: Some("T"),
                    complete: true,
                    is_probe: false,
                    offset: 0,
                },
                false,
            );
            last = res["content"][0]["text"].as_str().unwrap().to_string();
        }
        last
    }

    // A changed read with no `transport` field (a local read): the notice
    // carries `this read: no browser` instead of the words "changed since last fetch".
    #[tokio::test]
    async fn change_notice_names_a_local_read() {
        let text = second_read_text("## A\n\none", "## A\n\ntwo", None).await;
        assert!(
            text.starts_with("*[differs vs donsetch read"),
            "got: {text}"
        );
        assert!(text.contains("this read: no browser;"), "got: {text}");
        assert!(
            text.contains("to get only changed sections: since_last=true]*"),
            "got: {text}"
        );
        assert!(!text.contains("changed since last fetch"), "got: {text}");
    }

    #[tokio::test]
    async fn page_history_does_not_inject_change_banner_into_probes_or_resumed_chunks() {
        let daemon = Arc::new(Daemon::new().await.unwrap());
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let url = format!("https://x.test/probe-offset-{unique}");
        let fp1 = crate::pages::history::PageHistory::fingerprint("## A\n\none");
        let fp2 = crate::pages::history::PageHistory::fingerprint("## A\n\ntwo");
        let mut first = json!({
            "content": [{"type": "text", "text": "# T\nhttps://x.test/\n\n## A\n\none"}],
            "structuredContent": {"ok": true},
        });
        apply_page_history(
            &daemon,
            &mut first,
            &url,
            PageFacts {
                fingerprint: Some(&fp1),
                markdown: "## A\n\none",
                title: Some("T"),
                complete: true,
                is_probe: false,
                offset: 0,
            },
            false,
        );

        // Probe read on changed document: no banner and no changed/changed_sections clutter.
        let mut probe_res = json!({
            "content": [{"type": "text", "text": "must_contain (1/1 matched):\n\n[MATCH] \"two\""}],
            "structuredContent": {"ok": true, "read_status": "probe"},
        });
        apply_page_history(
            &daemon,
            &mut probe_res,
            &url,
            PageFacts {
                fingerprint: Some(&fp2),
                markdown: "## A\n\ntwo",
                title: Some("T"),
                complete: true,
                is_probe: true,
                offset: 0,
            },
            false,
        );
        let probe_text = probe_res["content"][0]["text"].as_str().unwrap();
        assert!(
            probe_text.starts_with("must_contain"),
            "probe must not get a change banner: {probe_text}"
        );
        assert!(probe_res["structuredContent"].get("changed").is_none());
        assert!(
            probe_res["structuredContent"]
                .get("changed_sections")
                .is_none()
        );

        // Resumed pagination chunk (offset > 0) on changed document: no banner prepended mid-doc.
        let fp3 = crate::pages::history::PageHistory::fingerprint("## A\n\nthree");
        let mut chunk_res = json!({
            "content": [{"type": "text", "text": "continuation chunk"}],
            "structuredContent": {"ok": true},
        });
        apply_page_history(
            &daemon,
            &mut chunk_res,
            &url,
            PageFacts {
                fingerprint: Some(&fp3),
                markdown: "## A\n\nthree",
                title: Some("T"),
                complete: true,
                is_probe: false,
                offset: 16000,
            },
            false,
        );
        assert_eq!(
            chunk_res["content"][0]["text"].as_str().unwrap(),
            "continuation chunk"
        );
    }

    #[tokio::test]
    async fn change_notice_names_browser_and_cache_routes() {
        let fresh = second_read_text("## A\n\none", "## A\n\ntwo", Some("browser:lane0")).await;
        assert!(fresh.contains("this read: browser;"), "got: {fresh}");
        let cached = second_read_text("## A\n\none", "## A\n\ntwo", Some("browser:cache")).await;
        assert!(
            cached.contains("this read: browser cache;"),
            "got: {cached}"
        );
    }

    // Negative: an unchanged second read carries no notice at all.
    #[tokio::test]
    async fn unchanged_read_gets_no_change_notice() {
        let text = second_read_text("## A\n\nsame", "## A\n\nsame", Some("browser:cache")).await;
        assert!(!text.contains("differs vs donsetch read"), "got: {text}");
        assert!(text.starts_with("# T"), "got: {text}");
    }
}

#[cfg(test)]
mod link_mode_tests {
    use super::{LinkMode, link_mode};
    use serde_json::json;

    #[test]
    fn links_are_off_handles_or_urls() {
        assert_eq!(link_mode(&json!({})), LinkMode::Off);
        assert_eq!(link_mode(&json!({"links": false})), LinkMode::Off);
        assert_eq!(link_mode(&json!({"links": true})), LinkMode::Urls);
        assert_eq!(link_mode(&json!({"links": "handles"})), LinkMode::Handles);
        assert_eq!(link_mode(&json!({"links": "urls"})), LinkMode::Urls);
        assert_eq!(link_mode(&json!({"links": "nonsense"})), LinkMode::Off);
    }

    #[test]
    fn a_quoted_boolean_means_the_boolean_and_a_bad_value_is_told_the_names() {
        let tool = crate::spec::by_cli_cmd("fetch").unwrap();
        let read = |links: &str| {
            let args = json!({"url": "https://e.test/", "links": links});
            crate::spec::check_args(tool, &args).map(|()| link_mode(&args))
        };
        assert_eq!(read("true"), Ok(LinkMode::Urls));
        assert_eq!(read("false"), Ok(LinkMode::Off));
        assert_eq!(
            read("yes"),
            Err(r#"links must be one of true, false, "urls", "handles"; got "yes""#.into())
        );
    }
}

#[cfg(test)]
mod batch_budget_tests {
    use super::{render_fetch_batch, slice_batch_markdowns};
    use serde_json::{Value, json};

    // V09: the composed batch never exceeds the shared budget. The
    // old accounting left member headers and the slicing marker
    // uncounted (measured ~9% over on a real batch).
    #[test]
    fn a_batch_stays_within_its_max_chars() {
        let urls: Vec<String> = (0..6).map(|i| format!("https://ex.test/{i}")).collect();
        let big = "x".repeat(9_000);
        let results: Vec<Value> = urls
            .iter()
            .map(|_| {
                json!({
                    "content": [{"type": "text", "text": big.clone()}],
                    "_meta": {"com.donsetch/fetch-debug": {"title": "T"}},
                    "structuredContent": {"ok": true},
                })
            })
            .collect();
        let mut markdowns: Vec<Option<String>> =
            results.iter().map(|_| Some(big.clone())).collect();
        let mut flags = vec![false; urls.len()];
        slice_batch_markdowns(&urls, &results, &mut markdowns, 8_000, &mut flags);
        assert!(
            flags.iter().all(|f| *f),
            "every over-share member gets sliced"
        );
        let out = render_fetch_batch(&urls, &results, &markdowns, 8_000, &flags);
        let text = out["content"][0]["text"].as_str().unwrap();
        assert!(
            text.len() <= 8_000,
            "batch output {} bytes exceeds its 8000-char budget",
            text.len()
        );
    }

    #[test]
    fn batch_900_chars_for_three_urls_delivers_content_and_impossible_budget_fails_honestly() {
        let urls = vec![
            "https://httpbin.org/json".to_string(),
            "https://httpbin.org/html".to_string(),
            "https://httpbin.org/xml".to_string(),
        ];
        let body = "A".repeat(413);
        let results: Vec<Value> = urls
            .iter()
            .map(|_| {
                json!({
                    "content": [{"type": "text", "text": body.clone()}],
                    "_meta": {"com.donsetch/fetch-debug": {"title": "Sample"}},
                    "structuredContent": {"ok": true},
                })
            })
            .collect();
        let mut markdowns: Vec<Option<String>> =
            results.iter().map(|_| Some(body.clone())).collect();
        let mut flags = vec![false; 3];
        slice_batch_markdowns(&urls, &results, &mut markdowns, 900, &mut flags);
        let out = render_fetch_batch(&urls, &results, &markdowns, 900, &flags);
        assert_eq!(out["structuredContent"]["ok"], true);
        let text = out["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains("AAA"),
            "must deliver real body chars, got: {text}"
        );
        assert!(
            !text.contains("0/413"),
            "must never deliver 0 chars with ok:true"
        );
        assert!(
            text.len() <= 900,
            "rendered batch {} exceeds 900",
            text.len()
        );

        // Impossibly tiny budget (150 chars for 3 URLs) must fail honestly with input.budget.
        let mut tiny_mds: Vec<Option<String>> =
            results.iter().map(|_| Some(body.clone())).collect();
        let mut tiny_flags = vec![false; 3];
        slice_batch_markdowns(&urls, &results, &mut tiny_mds, 150, &mut tiny_flags);
        let tiny_out = render_fetch_batch(&urls, &results, &tiny_mds, 150, &tiny_flags);
        assert_eq!(tiny_out["structuredContent"]["ok"], false);
        assert_eq!(tiny_out["structuredContent"]["code"], "input.budget");
    }

    #[test]
    fn next_link_distinguishes_pagination_from_chapter_navigation() {
        let paginated = r#"<html><head><link rel="next" href="/articles/1?page=2"></head></html>"#;
        let next =
            super::find_rel_next_classified(paginated, "https://site.test/articles/1").unwrap();
        assert_eq!(next.url, "https://site.test/articles/1?page=2");
        assert_eq!(next.kind, "pagination");

        let book = r#"<html><body><nav class="nav-wrapper"><a rel="next" href="ch02-00-guessing-game.html">Next chapter</a></nav></body></html>"#;
        let nav =
            super::find_rel_next_classified(book, "https://doc.rust-lang.org/book/ch01-00.html")
                .unwrap();
        assert_eq!(nav.kind, "navigation");
    }

    #[test]
    fn harvest_slot_releases_on_drop() {
        let host = "harvest-slot-release-test.example";
        {
            let first = super::HarvestSlot::try_acquire(host);
            assert!(first.is_some());
            assert!(super::HarvestSlot::try_acquire(host).is_none());
        }
        assert!(
            super::HarvestSlot::try_acquire(host).is_some(),
            "HarvestSlot must release its host on Drop"
        );
    }
}

#[cfg(test)]
mod fetch_output_contract_tests {
    use super::{Trace, finish_result, format_fetch_markdown};
    use crate::extract::{ContentKind, Extracted};

    #[test]
    fn stealth_v3_unavailable_browser_status_is_null_not_success_200() {
        let output = finish_result(
            &extracted("# Owned document\n\nActual evidence."),
            "ghost-dom",
            0,
            "ContentOk",
            "https://owned.test/final",
            &Trace::default(),
            0,
        );
        assert_eq!(
            output["structuredContent"]["url"],
            "https://owned.test/final"
        );
        assert!(output["_meta"]["com.donsetch/fetch-debug"]["status"].is_null());
        assert!(
            output["_meta"]["com.donsetch/fetch-debug"]
                .as_object()
                .unwrap()
                .contains_key("status")
        );
        let observed = finish_result(
            &extracted("# Owned document\n\nActual evidence."),
            "ghost-dom",
            201,
            "ContentOk",
            "https://owned.test/final",
            &Trace::default(),
            0,
        );
        assert_eq!(observed["_meta"]["com.donsetch/fetch-debug"]["status"], 201);
    }

    #[test]
    fn focused_rows_do_not_claim_the_whole_source_is_complete() {
        let mut ex = extracted("| Rule | Details |\n| --- | --- |\n| Audit | Seven years |\n");
        ex.blocks_shown = ex.blocks_total;
        ex.focus_omitted = true;
        let output = finish_result(
            &ex,
            "1",
            200,
            "ContentOk",
            "https://owned.test/table",
            &Trace::default(),
            0,
        );
        assert_eq!(output["structuredContent"]["content_complete"], false);
        ex.focus_omitted = false;
        let output = finish_result(
            &ex,
            "1",
            200,
            "ContentOk",
            "https://owned.test/table",
            &Trace::default(),
            0,
        );
        assert_eq!(output["structuredContent"]["content_complete"], true);
    }

    pub(super) fn extracted(markdown: &str) -> Extracted {
        Extracted {
            page: None,
            markdown: markdown.into(),
            title: Some("Example".into()),
            byline: Some("A. Author".into()),
            published: Some("2026-09-04".into()),
            site: Some("Example Site".into()),
            total_chars: markdown.len(),
            next_offset: None,
            blocks_total: 4,
            blocks_shown: 3,
            focus_omitted: false,
            tokens_est: markdown.len() / 4,
            thin: false,
            content_kind: ContentKind::Article,
            lang: "en".into(),

            lang_source: None,
            script: None,
            quality: 0.91,
            pdf_pages: None,
            images: Vec::new(),
            fingerprint: Some("opaque".into()),
            via: None,
            partial: None,
        }
    }

    #[test]
    pub(super) fn fetch_renders_identity_once_and_hides_diagnostics_from_model_state() {
        let mut trace = Trace::default();
        trace.step("local", "http-fetch", "ok", 12);
        let output = finish_result(
            &extracted("https://example.com/page\n\n# Example\n\nEvidence."),
            "local",
            200,
            "ContentOk",
            "https://example.com/page",
            &trace,
            14,
        );

        assert_eq!(output["content"].as_array().unwrap().len(), 1);
        let text = output["content"][0]["text"].as_str().unwrap();
        assert_eq!(text.matches("# Example").count(), 1);
        assert_eq!(text.matches("https://example.com/page").count(), 1);
        assert!(!text.starts_with("[meta]"));
        let state = output["structuredContent"].as_object().unwrap();
        for absent in [
            "title",
            "fetch",
            "quality",
            "tokens_est",
            "escalation",
            "status",
        ] {
            assert!(
                !state.contains_key(absent),
                "{absent} leaked to model state"
            );
        }
        assert_eq!(state["url"], "https://example.com/page");
        assert_eq!(
            output["_meta"]["com.donsetch/fetch-debug"]["fetch"],
            "local"
        );

        let unrelated = extracted("# Actual first section\n\nEvidence.");
        assert!(
            format_fetch_markdown(
                &unrelated,
                "https://example.com/page",
                "https://example.com/page"
            )
            .contains("# Actual first section")
        );
    }

    // Framework-junk shells must never ship as successful content:
    // the classifier that gates the shell class (live case:
    // facebook's markdown was React internals).
    #[test]
    fn shell_text_classifier_rejects_react_dumps_and_flags_spinners() {
        let fb = "# is_latency_sensitive_broadcast\n# Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
AppleWebKit/537.36 (KHTML, like Gecko) Chrome/151.0.0.0 Safari/537.36\nFDSTooltipDef\n\
[[\"low\",\"normal\"]]\n__isReceiptEnd\nfdi_dispatch\npage_logging_framework";
        assert!(
            super::looks_like_shell_text(fb),
            "identifier-dominated junk must classify as a shell"
        );
        assert!(
            super::looks_like_shell_text("Please wait..."),
            "a spinner fragment must classify as a shell"
        );
        let real = "Cristiano Ronaldo is a Portuguese footballer who has won the \
Champions League five times. He remains the most followed athlete \
across every major social platform today.";
        assert!(
            !super::looks_like_shell_text(real),
            "real prose must never classify as a shell"
        );
        let hn = "1. Rust 2.0 released (crates.io)\n2. Show HN: my parser (github.com)\n";
        assert!(
            !super::looks_like_shell_text(hn),
            "short legit listings must not classify as a shell"
        );
    }
}

#[cfg(test)]
mod batch_output_contract_tests {
    use super::fetch_output_contract_tests::extracted;
    use super::{Trace, finish_result, render_fetch_batch};
    use serde_json::json;

    #[test]
    pub(super) fn batch_keeps_evidence_order_and_per_url_failure_codes() {
        let urls: Vec<String> = vec![
            "https://example.com/a".into(),
            "https://example.com/b".into(),
        ];
        let success = finish_result(
            &extracted("# Example\nhttps://example.com/a\n\nAlpha."),
            "local",
            200,
            "ContentOk",
            &urls[0],
            &Trace::default(),
            1,
        );
        let failure = json!({
            "content": [{"type": "text", "text": "request timed out"}],
            "structuredContent": {"ok": false, "code": "network.timeout"},
            "isError": false,
        });
        let results = vec![success, failure];
        let markdowns = vec![
            Some(
                results[0]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            ),
            None,
        ];
        let output = render_fetch_batch(&urls, &results, &markdowns, 8_000, &[false, false]);
        assert_eq!(output["content"].as_array().unwrap().len(), 1);
        let text = output["content"][0]["text"].as_str().unwrap();
        assert!(text.find("Alpha.").unwrap() < text.find("request timed out").unwrap());
        assert_eq!(
            output["structuredContent"]["results"][1]["code"],
            "network.timeout"
        );
        let first = &output["structuredContent"]["results"][0];
        assert_eq!(first["ok"], true);
        assert!(first.get("content_ok").is_none());
        assert!(first.get("content_kind").is_none());
        assert!(first.get("thin").is_none());
        assert!(first.get("changed").is_none());
        assert!(first.get("fetch").is_none());
        let first_debug = &output["_meta"]["com.donsetch/fetch-batch-debug"]["results"][0];
        assert_eq!(first_debug["fetch"], "local");
        assert!(first_debug.get("tokens_est").is_some());
        assert!(first_debug.get("quality").is_none());
        assert!(first_debug.get("escalation").is_none());

        let flagged = json!({
            "content": [{"type": "text", "text": "# Thin\nhttps://example.com/a"}],
            "structuredContent": {
                "content_ok": false,
                "content_kind": "Page",
                "thin": true,
                "changed": "major",
                "next_offset": 16000,
                "cloak_suspected": true
            }
        });
        let flagged_output = render_fetch_batch(
            &urls[..1],
            &[flagged],
            &[Some("# Thin\nhttps://example.com/a".into())],
            48_000,
            &[false],
        );
        let flagged_state = &flagged_output["structuredContent"]["results"][0];
        assert_eq!(flagged_state["content_ok"], false);
        assert!(flagged_state.get("content_kind").is_none());
        assert_eq!(flagged_state["thin"], true);
        assert_eq!(flagged_state["changed"], "major");
        assert_eq!(flagged_state["next_offset"], 16000);
        assert_eq!(flagged_state["cloak_suspected"], true);
    }
}

#[cfg(test)]
mod budget_tests {

    #[test]
    fn wave450_registry_card_is_not_a_framework_dump() {
        let payload = json!({"info":{"name":"requests","version":"2.34.2","summary":"Python HTTP for Humans.","license":"Apache-2.0", "requires_dist":["charset-normalizer>=2","idna>=2.5","urllib3>=1.21","certifi>=2017.4.17"]},"releases":{
            "2.34.2":[], "2.34.1":[], "2.33.0":[], "2.32.5":[], "2.32.4":[], "2.32.3":[], "2.32.2":[], "2.32.1":[], "2.32.0":[], "2.31.0":[]
        }});
        let ex = extract::extract(
            payload.to_string().as_bytes(),
            "application/json",
            "https://pypi.org/pypi/requests/json",
            &ExtractOptions::default(),
        )
        .unwrap();
        assert_eq!(ex.via, Some("adapter:pypi-json"));
        assert!(ex.markdown.contains("requests 2.34.2"));
        assert!(!is_framework_shell(&ex), "{}", ex.markdown);
    }

    #[test]
    fn wave450_batch_preserves_partial_state_and_never_skips_sliced_content() {
        let url = "https://example.org/".to_string();
        let result = json!({"content":[{"type":"text","text":"evidence"}], "structuredContent":{"content_ok":true,"partial":true,"content_complete":false,"read_status":"partial","items_found":3,"next_offset":16000}});
        let batch = render_fetch_batch(&[url], &[result], &[Some("evidence".into())], 800, &[true]);
        let sc = &batch["structuredContent"]["results"][0];
        assert_eq!(sc["partial"], true);
        assert_eq!(sc["items_found"], 3);
        assert_eq!(sc["content_complete"], false);
        assert!(
            sc.get("next_offset").is_none(),
            "the original offset skips newly budget-sliced evidence"
        );
        assert!(sc["next_action"].as_str().unwrap().contains("refetch"));
    }

    #[test]
    fn wave450_reddit_partial_listing_is_machine_readable() {
        let html = "<html><body><shreddit-post post-title='A real post' subreddit-prefixed-name='r/rust'></shreddit-post><faceplate-partial src='/svc/shreddit/community-more-posts/top/'></faceplate-partial></body></html>";
        let ex = crate::adapters::reddit_html::extract(
            html,
            "https://www.reddit.com/r/rust/",
            &ExtractOptions::default(),
        )
        .unwrap();
        let result = finish_result(
            &ex,
            "1",
            200,
            "ContentOk",
            "https://www.reddit.com/r/rust/",
            &Trace::default(),
            5,
        );
        let sc = &result["structuredContent"];
        assert_eq!(
            sc["ok"], true,
            "success envelopes carry the machine ok flag"
        );
        assert_eq!(sc["content_ok"], true);
        assert_eq!(sc["content_complete"], false);
        assert_eq!(sc["partial"], true);
        assert_eq!(sc["items_found"], 1);
        assert!(
            sc["items_total"].is_null(),
            "do not invent an unknown feed size"
        );
    }
    use super::*;

    #[tokio::test]
    async fn wave450_deadline_retains_observed_escalation() {
        let witness = Arc::new(std::sync::Mutex::new(Vec::new()));
        let work = async {
            let mut trace = Trace::default();
            trace.step("1", "http-fetch", "Challenge(Cloudflare)", 7);
            trace.step("2", "browser-launch", "started", 0);
            std::future::pending::<Value>().await
        };
        let result = FETCH_TRACE
            .scope(
                witness.clone(),
                run_with_budget(
                    work,
                    Some(std::time::Duration::from_millis(10)),
                    None,
                    || {
                        let prior = witness.lock().unwrap().clone();
                        let mut result = deadline_error("https://wall.example/");
                        fold_trace_into_result(&mut result, prior);
                        result
                    },
                ),
            )
            .await;
        assert_eq!(result["structuredContent"]["code"], "deadline.hit");
        let steps = result["structuredContent"]["escalation"]
            .as_array()
            .unwrap();
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0]["outcome"], "Challenge(Cloudflare)");
        assert_eq!(steps[1]["action"], "browser-launch");
        assert_eq!(steps[2]["action"], "deadline");
    }
}

#[cfg(test)]
mod adapter_hop_tests {
    use super::*;
    use crate::detect::walls::Vendor;

    #[test]
    fn the_adapter_rewrite_runs_unless_the_read_is_its_own_fallback() {
        // Views apply to the adapter's markdown like any other, so no view
        // argument turns the rewrite off; only the adapter fallback does.
        let url = url::Url::parse("https://stackoverflow.com/questions/42917566/example").unwrap();
        assert!(fetch_url_rewrite(&url, false).is_some());
        assert!(fetch_url_rewrite(&url, true).is_none());
    }

    #[test]
    fn json_endpoints_are_detected_by_url_and_content_type() {
        assert!(is_json_url_like("https://api.example.com/items.json"));
        assert!(is_json_url_like("https://www.reddit.com/r/rust.json"));
        assert!(is_json_url_like("https://api.example.com/items.JSON?v=2"));
        assert!(is_json_url_like("https://api.example.com/items.json#frag"));
        assert!(!is_json_url_like("https://api.example.com/json"));
        assert!(!is_json_url_like("https://api.example.com/items.jsonl"));
        assert!(!is_json_url_like("https://api.example.com/docs.json/page"));
        let json_ct = vec![(
            "content-type".to_string(),
            "application/json; charset=utf-8".to_string(),
        )];
        assert!(ct_is_json(&json_ct));
        let problem = vec![(
            "Content-Type".to_string(),
            "application/problem+json".to_string(),
        )];
        assert!(ct_is_json(&problem));
        let html = vec![("content-type".to_string(), "text/html".to_string())];
        assert!(!ct_is_json(&html));
        assert!(!ct_is_json(&[]));
    }

    // #287: a challenge (or any non-content verdict) on an adapter
    // endpoint must retry the caller's URL. Before this, the
    // adapter's refusal ended the whole fetch after one HTTP
    // request.
    #[test]
    fn a_refusal_on_an_adapter_endpoint_falls_back() {
        assert!(adapter_hop_failed(
            Verdict::Challenge(Vendor::Generic),
            true,
            false
        ));
        assert!(adapter_hop_failed(Verdict::Blocked, true, false));
        assert!(adapter_hop_failed(Verdict::AuthWall, true, false));
        // Served JSON is a good adapter hop: no fallback.
        assert!(!adapter_hop_failed(Verdict::ContentOk, true, false));
        // Non-adapter fetches keep their own escalation rules.
        assert!(!adapter_hop_failed(
            Verdict::Challenge(Vendor::Generic),
            false,
            false
        ));
        // The retry itself must not bounce (`_no_adapter`).
        assert!(!adapter_hop_failed(Verdict::Blocked, true, true));
    }

    // The adapter hop's steps fold in FRONT of the retry's own trail
    // so the escalation reads as one ladder.
    #[test]
    fn adapter_steps_are_folded_in_front_of_the_retry_trail() {
        let mut res = serde_json::json!({
            "structuredContent": {"escalation": [{"action": "route"}]}
        });
        fold_trace_into_result(&mut res, vec![serde_json::json!({"action": "http-fetch"})]);
        let esc = res.pointer("/structuredContent/escalation").unwrap();
        assert_eq!(esc[0]["action"], "http-fetch");
        assert_eq!(esc[1]["action"], "route");
    }

    // Success results carry the trail under _meta; the fold reaches
    // it there too.
    #[test]
    fn fold_reaches_the_success_meta_trail() {
        let mut res = serde_json::json!({
            "_meta": {"com.donsetch/fetch-debug": {"escalation": [{"action": "route"}]}}
        });
        fold_trace_into_result(&mut res, vec![serde_json::json!({"action": "adapter"})]);
        let esc = res
            .pointer("/_meta/com.donsetch~1fetch-debug/escalation")
            .unwrap();
        assert_eq!(esc[0]["action"], "adapter");
        assert_eq!(esc[1]["action"], "route");
    }
}

#[cfg(test)]
mod rules_tests {
    use super::*;
    use crate::rules::{RuleAction, RulesSection, UrlRule};

    const MESSAGE: &str = "ask the human operator to download the file";

    fn section(rules: &[(&str, UrlRule)]) -> RulesSection {
        let mut section = RulesSection::default();
        for (key, rule) in rules {
            section.url.insert((*key).to_string(), rule.clone());
        }
        section
    }

    fn deny(reason: Option<&str>) -> UrlRule {
        UrlRule {
            action: RuleAction::Deny,
            message: Some(MESSAGE.into()),
            reason: reason.map(String::from),
            ..UrlRule::default()
        }
    }

    fn denial(kind: &'static str) -> FetchError {
        FetchError::Denied {
            rule: "banned.example".into(),
            message: MESSAGE.into(),
            kind,
            reason: Some("ip_ban".into()),
            url: "https://www.banned.example/".into(),
        }
    }

    #[test]
    fn batch_rows_carry_the_rule_and_kind_of_a_policy_error_only() {
        let urls = vec![
            "https://example.com/ok".to_string(),
            "https://www.banned.example/x".to_string(),
            "https://example.com/slow".to_string(),
        ];
        let results = vec![
            json!({
                "content": [{"type": "text", "text": "# Ok\nhttps://example.com/ok\n\nBody."}],
                "structuredContent": {"ok": true},
            }),
            policy_error_value(&denial("permanent"), &urls[1], None),
            tool_error_structured(
                "request timed out",
                "transient",
                Some(json!({"url": urls[2], "code": "network.timeout"})),
            ),
        ];
        let markdowns: Vec<Option<String>> = vec![
            Some("# Ok\nhttps://example.com/ok\n\nBody.".into()),
            None,
            None,
        ];
        let out = render_fetch_batch(&urls, &results, &markdowns, 48_000, &[false; 3]);
        let rows = &out["structuredContent"]["results"];
        assert_eq!(rows[1]["code"], "policy.denied.ip_ban");
        assert_eq!(rows[1]["errorKind"], "permanent");
        assert_eq!(rows[1]["rule"], "banned.example");
        assert_eq!(rows[1]["next_action"], MESSAGE);
        // Every other failed row keeps its shape.
        assert_eq!(rows[2]["code"], "network.timeout");
        assert!(rows[2].get("errorKind").is_none(), "{}", rows[2]);
        assert!(rows[2].get("rule").is_none(), "{}", rows[2]);
        assert!(rows[0].get("errorKind").is_none(), "{}", rows[0]);
    }

    #[test]
    fn an_all_failed_batch_carries_the_code_and_kind_its_urls_agree_on() {
        let urls: Vec<String> = (0..3)
            .map(|i| format!("https://www.banned.example/{i}"))
            .collect();
        let denied: Vec<Value> = urls
            .iter()
            .map(|u| policy_error_value(&denial("walled"), u, None))
            .collect();
        let out = render_fetch_batch(&urls, &denied, &[None, None, None], 48_000, &[false; 3]);
        assert_eq!(out["structuredContent"]["ok"], false);
        assert_eq!(out["structuredContent"]["code"], "policy.denied.ip_ban");
        assert_eq!(out["errorKind"], "walled");

        // No rule involved: three walls are a walled batch with the wall code.
        let walled: Vec<Value> = urls
            .iter()
            .map(|u| {
                tool_error_structured(
                    "blocked at the site",
                    "walled",
                    Some(json!({"url": u, "code": "wall.blocked"})),
                )
            })
            .collect();
        let out = render_fetch_batch(&urls, &walled, &[None, None, None], 48_000, &[false; 3]);
        assert_eq!(out["structuredContent"]["code"], "wall.blocked");
        assert_eq!(out["errorKind"], "walled");

        // Disagreeing members: no explicit code, and the kind stays transient.
        let mixed = vec![
            denied[0].clone(),
            tool_error_structured(
                "page not found",
                "permanent",
                Some(json!({"url": urls[1], "code": "content.notfound"})),
            ),
            walled[2].clone(),
        ];
        let out = render_fetch_batch(&urls, &mixed, &[None, None, None], 48_000, &[false; 3]);
        assert_ne!(out["structuredContent"]["code"], "policy.denied.ip_ban");
        assert_eq!(out["errorKind"], "transient");
        let rows = &out["structuredContent"]["results"];
        assert_eq!(
            rows[0]["code"], "policy.denied.ip_ban",
            "the rows stay right"
        );
        assert_eq!(rows[1]["code"], "content.notfound");
    }

    /// Installs `rules`, then runs `fetch_single` once per call through two
    /// owned proxy lanes. Returns each result and every request target the
    /// lanes saw. A target containing `/hop` answers with a redirect to
    /// `http://www.banned.example/publication/2`, a `.json` target with
    /// 429, anything else with a complete article.
    fn fetch_through_owned_lanes(
        rules: RulesSection,
        calls: Vec<(Value, &'static str)>,
    ) -> (Vec<Value>, Vec<String>) {
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(async move {
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    let mut config = crate::config::DonsetchConfig::default();
                    config.proxy.from_environment = false;
                    config.proxy.fetch_rotate = true;
                    config.fetch.allow_private_egress = true;
                    config.browser.route_probes = false;
                    config.rules = rules;
                    crate::config::install(config).unwrap();
                    let a = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                    let b = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                    let proxies = [&a, &b].map(|listener| {
                        crate::egress::proxy::Proxy::parse(&format!(
                            "http://{}",
                            listener.local_addr().unwrap()
                        ))
                        .unwrap()
                    });
                    let pool = Arc::new(crate::search::egress::EgressPool::new(proxies.to_vec()));
                    crate::search::egress::install_global(Arc::clone(&pool));
                    let targets = Arc::new(std::sync::Mutex::new(Vec::new()));
                    let (stop, stopped) = tokio::sync::watch::channel(false);
                    let mut servers = Vec::new();
                    for listener in [a, b] {
                        let targets = Arc::clone(&targets);
                        let mut stopped = stopped.clone();
                        servers.push(tokio::spawn(async move {
                            loop {
                                let mut socket = tokio::select! {
                                    _ = stopped.changed() => break,
                                    accepted = listener.accept() => accepted.unwrap().0,
                                };
                                let mut head = Vec::new();
                                while !head.ends_with(b"\r\n\r\n") {
                                    assert!(head.len() < 16384);
                                    head.push(socket.read_u8().await.unwrap());
                                }
                                let request = String::from_utf8(head).unwrap();
                                let target = request.split_whitespace().nth(1).unwrap().to_owned();
                                targets.lock().unwrap().push(target.clone());
                                let response = if target.contains("/hop") {
                                    "HTTP/1.1 302 Found\r\nLocation: http://www.banned.example/publication/2\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                                } else {
                                    let (status, body) = if target.contains(".json") {
                                        (429, "<html><body>Too many requests</body></html>".to_string())
                                    } else {
                                        (200, format!(
                                            "<article><h1>Owned page</h1><p>{}</p></article>",
                                            "This complete research document is served by an owned test lane. ".repeat(40)
                                        ))
                                    };
                                    format!(
                                        "HTTP/1.1 {status} Owned\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                        body.len()
                                    )
                                };
                                socket.write_all(response.as_bytes()).await.unwrap();
                            }
                        }));
                    }
                    let mut daemon = Daemon::new().await.unwrap();
                    daemon.fetcher = Arc::new(
                        Fetcher::new(daemon.fetcher.profile().clone())
                            .unwrap()
                            .with_egress(Arc::clone(&pool)),
                    );
                    let daemon = Arc::new(daemon);
                    let mut results = Vec::new();
                    for (args, target) in calls {
                        results.push(
                            tokio::time::timeout(
                                std::time::Duration::from_secs(8),
                                fetch_single(&daemon, &args, target),
                            )
                            .await
                            .unwrap(),
                        );
                    }
                    stop.send(true).unwrap();
                    for server in servers {
                        tokio::time::timeout(std::time::Duration::from_secs(2), server)
                            .await
                            .unwrap()
                            .unwrap();
                    }
                    let targets = targets.lock().unwrap().clone();
                    (results, targets)
                })
            })
            .unwrap()
            .join()
            .unwrap()
    }

    // Installs a ruleset into the process config: depends on nextest's
    // process-per-test.
    #[test]
    fn a_denied_url_returns_its_policy_error_and_sends_nothing() {
        let (results, targets) = fetch_through_owned_lanes(
            section(&[("banned.example", deny(Some("ip_ban")))]),
            vec![
                (json!({}), "http://www.banned.example/publication/1"),
                (json!({}), "http://allowed.example/doc"),
                (json!({}), "http://allowed.example/hop"),
            ],
        );
        let denied = &results[0]["structuredContent"];
        assert_eq!(denied["ok"], false, "{}", results[0]);
        assert_eq!(
            denied["code"], "policy.denied.ip_ban",
            "not guard.ssrf: {}",
            results[0]
        );
        assert_eq!(denied["errorKind"], "walled");
        assert_eq!(denied["rule"], "banned.example");
        assert_eq!(denied["next_action"], MESSAGE);
        // The allowed host passes unchanged (the negative case).
        assert_eq!(
            results[1]["structuredContent"]["ok"], true,
            "{}",
            results[1]
        );
        // A redirect from an allowed URL into the denied host: the rule's
        // error, with the trail that shows how the call got there.
        let hop = &results[2]["structuredContent"];
        assert_eq!(hop["code"], "policy.denied.ip_ban", "{}", results[2]);
        assert_eq!(hop["rule"], "banned.example");
        assert!(hop["escalation"].is_array(), "{}", results[2]);
        assert!(
            targets.iter().all(|t| !t.contains("banned.example")),
            "nothing reaches the denied host: {targets:?}"
        );
        assert!(
            targets.iter().any(|t| t.contains("allowed.example/doc")),
            "{targets:?}"
        );
    }

    // Installs a ruleset into the process config: depends on nextest's
    // process-per-test.
    #[test]
    fn a_reddit_rewrite_into_a_denied_host_sends_nothing() {
        let (results, targets) = fetch_through_owned_lanes(
            section(&[("www.reddit.com", deny(None))]),
            vec![
                // The adapter sends a legacy-host URL to the content host. That
                // host is denied, and the rewrite's target is judged before
                // anything leaves: the caller's host is never even dialled.
                (json!({}), "http://old.reddit.com/r/owned/"),
            ],
        );
        let denied = &results[0]["structuredContent"];
        assert_eq!(
            denied["code"], "policy.denied.unspecified",
            "{}",
            results[0]
        );
        assert_eq!(denied["rule"], "www.reddit.com");
        assert_eq!(denied["next_action"], MESSAGE);
        assert!(
            targets.iter().all(|t| !t.contains("www.reddit.com")),
            "nothing reaches the denied host: {targets:?}"
        );
    }

    #[test]
    fn strip_metric_tables_drops_waf_quota_dumps_but_keeps_docs_parameter_tables() {
        let docs_page = "\
# PostgreSQL Configuration

Tune memory and connection limits for production workloads carefully.

| Parameter | Default |
| --- | --- |
| max_connections | 100 |
| shared_buffers | 128MB |
| work_mem | 4MB |

| max_retries | Sets the maximum number of retry attempts before failing the call. |
| connect_timeout | Sets the TCP handshake timeout in seconds for upstream dials. |
| read_timeout | Sets the socket read timeout in seconds for response bodies. |";
        let kept = strip_metric_tables(docs_page);
        assert!(kept.contains("max_connections"), "{kept}");
        assert!(kept.contains("max_retries"), "{kept}");
        assert!(!crate::extract::metric_table(docs_page));

        // Real WAF/telemetry key/value dump alongside prose is stripped, and a
        // standalone GraphQL/WAF identifier table is classified as metric_table.
        let with_waf_dump = "\
# Article Title

Real editorial prose explaining the release changes in full detail across several clear sentences so this document is undeniably content.

| user_id | 85bc5744-77f3-d04f-2ed3-54edabbc644f |
| quota_rate | 1 |
| refresh_after | 86400 |
| updated_at | 1793675972000 |";
        let stripped = strip_metric_tables(with_waf_dump);
        assert!(stripped.contains("Real editorial prose"), "{stripped}");
        assert!(!stripped.contains("quota_rate"), "{stripped}");

        let id_dump = "\
## Something went wrong
| __typename | Tweet |
| rest_id | 1617979122625712128 |
| __isTweetResult | Tweet |
| id | VhdlZXQ6MTYx |";
        assert!(crate::extract::metric_table(id_dump));
    }
}
