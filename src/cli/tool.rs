//! CLI adapter: thin layer over the shared tool core.
//!
//! Parses argv into the same JSON args the MCP dispatcher receives,
//! calls the exact same `call_tool`, and renders the result.
//! Zero logic duplication : all behavior lives in the core.

use crate::DISPLAY_NAME;
use crate::fetch::guards::display_fetch_url;
use crate::mcp::server::{self, Daemon};
use crate::spec;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use clap::error::ErrorKind as ClapErrorKind;
use serde_json::{Value, json};
use std::sync::Arc;

// ── Exit codes ───────────────────────────────────────────────

pub const EXIT_OK: u8 = 0;
pub const EXIT_PERMANENT: u8 = 1;
pub const EXIT_TRANSIENT: u8 = 2;
pub const EXIT_WALLED: u8 = 3;

// Keep the shell's conventional 141 for a closed output pipe without
// enabling process-wide SIGPIPE for writes to child stdin.
fn output(args: std::fmt::Arguments<'_>) {
    use std::io::{self, Write};
    let mut out = io::stdout().lock();
    if let Err(e) = out.write_fmt(args).and_then(|_| out.flush()) {
        if e.kind() == io::ErrorKind::BrokenPipe {
            std::process::exit(141);
        }
        crate::diag!("donsetch: cannot write output: {e}");
        std::process::exit(EXIT_PERMANENT.into());
    }
}

// ── Entry point ──────────────────────────────────────────────

/// Run a tool command (fetch/search/crawl). Returns exit code.
pub async fn run(cmd: &str, args: &[String]) -> u8 {
    let Some(tool) = spec::by_cli_cmd(cmd) else {
        crate::diag!("donsetch: unknown command '{cmd}'");
        return EXIT_PERMANENT;
    };

    // Build clap command from the spec table and parse.
    // `try_get_matches_from` expects the first element to be
    // the binary name (like std::env::args).
    // CLI-only extra for the screenshot command: `--out PATH` is
    // not an MCP schema member, so clap must never see it. The
    // pair is stripped before parsing and replayed as a file write
    // after the capture on the caller's result.
    let mut out_path: Option<String> = None;
    let mut out_seen = false;
    // `crawl plan <url>` and `crawl explain <url>` are the CLI's verbs;
    // rewrite them onto the shared `--mode plan` surface before clap.
    let mut crawl_verb: Option<Vec<String>> = None;
    if cmd == "crawl"
        && let Some(verb) = args.first().map(String::as_str)
    {
        match verb {
            "plan" | "explain" => {
                let mut rewritten = args[1..].to_vec();
                rewritten.push("--mode".to_string());
                rewritten.push("plan".to_string());
                if verb == "explain" {
                    rewritten.push("--explain".to_string());
                }
                crawl_verb = Some(rewritten);
            }
            "run" => {
                let mut rewritten = args[1..].to_vec();
                rewritten.push("--mode".to_string());
                rewritten.push("run".to_string());
                crawl_verb = Some(rewritten);
            }
            "resume" => {
                let mut rewritten = vec!["--mode".to_string(), "run".to_string()];
                rewritten.push("--resume".to_string());
                rewritten.extend_from_slice(&args[1..]);
                crawl_verb = Some(rewritten);
            }
            "get" | "diff" | "sites" | "forget" => {
                let mut rewritten = args[1..].to_vec();
                rewritten.push("--mode".to_string());
                rewritten.push(verb.to_string());
                crawl_verb = Some(rewritten);
            }
            _ => {}
        }
    }
    let cleaned_out_args: Option<Vec<String>> = if matches!(cmd, "screenshot" | "search" | "fetch")
    {
        match strip_out_flag(args) {
            Ok((clean, seen, path)) => {
                out_seen = seen;
                out_path = path;
                Some(clean)
            }
            Err(msg) => {
                crate::diag!("[{cmd}] error: {msg}");
                return EXIT_PERMANENT;
            }
        }
    } else {
        None
    };
    let args_ref: &[String] = if let Some(clean) = &cleaned_out_args {
        clean
    } else if let Some(rewritten) = &crawl_verb {
        rewritten
    } else {
        args
    };
    let cli = spec::cli_command(tool);
    let mut full_args = vec![cmd.to_string()];
    full_args.extend_from_slice(args_ref);
    let matches = match cli.try_get_matches_from(&full_args) {
        Ok(m) => m,
        Err(e) => match e.kind() {
            ClapErrorKind::DisplayHelp | ClapErrorKind::DisplayVersion => {
                output(format_args!("{e}"));
                return EXIT_OK;
            }
            _ => {
                // Only advise on the flag clap actually rejected. A query can
                // legitimately contain a flag name after the -- separator.
                use clap::error::{ContextKind, ContextValue};
                let hint = match e.get(ContextKind::InvalidArg) {
                    Some(ContextValue::String(arg))
                        if e.kind() == ClapErrorKind::UnknownArgument =>
                    {
                        match (cmd, arg.as_str()) {
                            ("fetch", "--tier") => Some(
                                "remove --tier for automatic browser fallback, or use --tier2 auto. Use --tier2 off for a browserless read.",
                            ),
                            ("fetch", "--mode") => Some(
                                "use donsetch crawl --mode for a site, or fetch --max-chars to limit a page.",
                            ),
                            ("search", "--tier" | "--tier2") => Some(
                                "remove --tier or --tier2. Browser fallback applies to fetch only.",
                            ),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if let Some(hint) = hint {
                    crate::diag!("[{cmd}] error: {hint}");
                } else {
                    crate::diag!("{e}");
                }
                return EXIT_PERMANENT;
            }
        },
    };
    let json_mode = matches.get_flag("json");
    let quiet = matches.get_flag("quiet");

    // Construct the shared Daemon (same as MCP).
    let daemon = match Daemon::new().await {
        Ok(mut d) => {
            // A CLI invocation exits after this call; S-handles cannot be
            // resolved by the next process. Emit reusable URLs instead (#374).
            d.search_handles = false;
            d.background_harvest = false;
            d.cli = true;
            Arc::new(d)
        }
        Err(e) => {
            crate::diag!("[{cmd}] error: failed to initialize: {e}");
            return EXIT_PERMANENT;
        }
    };

    // Build the JSON args from parsed matches.
    let mut base_args = spec::matches_to_json(tool, &matches);
    if cmd == "search"
        && out_seen
        && base_args.get("intent").and_then(Value::as_str) == Some("image")
        && let Some(obj) = base_args.as_object_mut()
    {
        obj.insert("contact_sheet".into(), json!(true));
    }

    if tool.cli_cmd == "fetch" {
        let urls: Vec<String> = matches
            .get_many::<String>("url")
            .map(|u| u.cloned().collect())
            .unwrap_or_default();
        if urls.len() > 1 {
            let spin = (!quiet && !json_mode).then(|| {
                crate::cli::Spinner::new_tty_only(&format!("Fetching {} URLs\u{2026}", urls.len()))
            });
            let code =
                run_bulk_fetch(&daemon, tool, &base_args, &urls, json_mode, quiet, spin).await;
            daemon.shutdown().await;
            return code;
        }
    }

    // Single call with interactive TTY progress (silent on pipes, --json, or -q).
    let spin = (!quiet && !json_mode).then(|| {
        let label = tool_activity_label(cmd, &base_args);
        crate::cli::Spinner::new_tty_only(&label)
    });
    let params = json!({"name": tool.name, "arguments": base_args});
    let result = match server::call_tool(&daemon, &params).await {
        Ok(v) => {
            if let Some(s) = spin {
                s.stop();
            }
            v
        }
        Err((code, msg)) => {
            if let Some(s) = spin {
                s.stop();
            }
            crate::diag!("[{cmd}] error (code {code}): {msg}");
            daemon.shutdown().await;
            return EXIT_PERMANENT;
        }
    };
    let code = render_result(&result, json_mode, quiet, cmd);
    // CLI-only: `screenshot --out PATH` writes the PNG alongside the
    // receipt. Failures stay honest: stderr + a real exit code, never
    // a silent no-save.
    if matches!(cmd, "screenshot" | "search" | "fetch") && out_seen {
        let Some(path) = out_path else {
            crate::diag!("[{cmd}] error: --out given without a path; nothing saved");
            daemon.shutdown().await;
            return EXIT_PERMANENT;
        };
        let img = result
            .get("content")
            .and_then(|c| c.as_array())
            .and_then(|blocks| {
                blocks
                    .iter()
                    .find(|b| {
                        b.get("type").and_then(|t| t.as_str()) == Some("image")
                            && b.get("data")
                                .and_then(|d| d.as_str())
                                .map(|s| !s.is_empty())
                                .unwrap_or(false)
                    })
                    .and_then(|b| b.get("data").and_then(|d| d.as_str()))
            });
        let Some(data) = img else {
            if cmd == "search" && base_args.get("intent").and_then(Value::as_str) != Some("image") {
                crate::diag!(
                    "[search] error: --out saves an image contact sheet and requires --intent image"
                );
            } else {
                crate::diag!("[{cmd}] error: response returned no image to save");
            }
            daemon.shutdown().await;
            return EXIT_PERMANENT;
        };
        let Ok(bytes) = BASE64_STANDARD
            .decode(data)
            .map_err(|er| crate::diag!("[{cmd}] error: bad image payload: {er}"))
        else {
            daemon.shutdown().await;
            return EXIT_PERMANENT;
        };
        match std::fs::write(&path, &bytes) {
            Ok(()) => crate::diag!("[{cmd}] saved {} bytes to {}", bytes.len(), path),
            Err(er) => {
                crate::diag!("[{cmd}] error: could not write {path}: {er}");
                daemon.shutdown().await;
                return EXIT_PERMANENT;
            }
        }
    }
    daemon.shutdown().await;
    code
}

/// Parallel bulk fetch: one call_tool per URL, results in order.
async fn run_bulk_fetch(
    daemon: &Arc<Daemon>,
    tool: &spec::ToolSpec,
    base_args: &Value,
    urls: &[String],
    json_mode: bool,
    quiet: bool,
    spin: Option<crate::cli::Spinner>,
) -> u8 {
    let futures: Vec<_> = urls
        .iter()
        .map(|url| {
            let mut args = base_args.clone();
            if let Some(obj) = args.as_object_mut() {
                obj.insert("url".into(), json!(url));
            }
            let params = json!({"name": tool.name, "arguments": args});
            let daemon = daemon.clone();
            async move { server::call_tool(&daemon, &params).await }
        })
        .collect();

    let results = futures_util::future::join_all(futures).await;
    if let Some(s) = spin {
        s.stop();
    }
    let rank_exit = |code: u8, worst: &mut u8| {
        // transient(2) + walled(3) must not collapse to
        // permanent(1): an agent gating on the exit code loses
        // the retry distinction. Severity order: OK < walled <
        // transient < permanent.
        let sev = match code {
            EXIT_OK => 0,
            EXIT_WALLED => 1,
            EXIT_TRANSIENT => 2,
            _ => 3,
        };
        let cur = match *worst {
            EXIT_OK => 0,
            EXIT_WALLED => 1,
            EXIT_TRANSIENT => 2,
            _ => 3,
        };
        if sev > cur {
            *worst = code;
        }
    };
    // These labels are also printed when the server refused a URL.
    let urls: Vec<_> = urls.iter().map(|url| display_fetch_url(url)).collect();
    if json_mode {
        let mut out = Vec::new();
        let mut worst = EXIT_OK;
        for (i, result) in results.iter().enumerate() {
            match result {
                Ok(v) => {
                    let exit = exit_code_of(v);
                    rank_exit(exit, &mut worst);
                    out.push(render_json_envelope(v, urls[i]));
                }
                Err((code, msg)) => {
                    rank_exit(EXIT_PERMANENT, &mut worst);
                    out.push(json!({
                        "ok": false,
                        "url": urls[i],
                        "error": {"code": code, "message": msg},
                    }));
                }
            }
        }
        let envelope = json!({"results": out});
        output(format_args!("{envelope}\n"));
        worst
    } else {
        let mut worst_exit = EXIT_OK;
        for (i, result) in results.iter().enumerate() {
            if i > 0 {
                output(format_args!("\n"));
            }
            // Multi-fetch markers: a 12-URL batch of similar pages is
            // unparseable without an explicit per-result boundary.
            if urls.len() > 1 {
                output(format_args!("### [{}] {}\n", i + 1, urls[i]));
            }
            match result {
                Ok(v) => {
                    let code = render_result(v, false, quiet, "fetch");
                    rank_exit(code, &mut worst_exit);
                }
                Err((code, msg)) => {
                    crate::diag!("[fetch] error (code {code}): {msg}");
                    rank_exit(EXIT_PERMANENT, &mut worst_exit);
                }
            }
        }
        worst_exit
    }
}

// ── Rendering ───────────────────────────────────────────────

/// Render a single call_tool result. Returns exit code.
fn render_result(result: &Value, json_mode: bool, quiet: bool, cmd: &str) -> u8 {
    let exit = exit_code_of(result);

    // Printed in every mode and even under -q: `--dataset` JSON Lines
    // carry no denial, and -q silences only the stats line, so this is
    // the one trace on the CLI that a rule refused part of the crawl.
    if cmd == "crawl"
        && let Some(notice) = result
            .get("structuredContent")
            .and_then(crawl_denied_notice)
    {
        crate::diag!("{notice}");
    }

    if json_mode {
        let envelope = render_json_envelope(result, "");
        output(format_args!("{envelope}\n"));
        return exit;
    }

    // Extract content text. Skip [meta] blocks (metadata
    // embedded for MCP clients that drop text when
    // structuredContent is present; the CLI uses
    // structuredContent directly for its stats line).
    let content = result
        .get("content")
        .and_then(|c| c.as_array())
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                .filter(|t| !t.starts_with("[meta]"))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();

    let is_error = server::is_failure(result);

    if is_error {
        // Strip redundant tool-name prefix from core error messages
        // (e.g. "crawl: url required" → "url required" since we already
        // prefix with [cmd] error:).
        let sep = format!("{cmd}: ");
        let msg = if content.starts_with(sep.as_str()) {
            &content[sep.len()..]
        } else {
            content.as_str()
        };
        crate::diag!("[{cmd}] error: {msg}");
    } else {
        // Success: content goes to stdout.
        output(format_args!("{content}"));
    }

    if !quiet && !is_error {
        let plain = stats_line(cmd, result, content.len());
        crate::diag!("{}", style_stats_err(&plain));
    }

    exit
}

fn short_host_or_text(raw: &str, max_chars: usize) -> String {
    if let Ok(u) = url::Url::parse(raw)
        && let Some(host) = u.host_str()
    {
        let path = u.path();
        let combined = if path == "/" || path.is_empty() {
            host.to_string()
        } else {
            format!("{host}{path}")
        };
        if combined.chars().count() <= max_chars {
            return combined;
        }
        let head: String = combined.chars().take(max_chars.saturating_sub(1)).collect();
        return format!("{head}\u{2026}");
    }
    if raw.chars().count() <= max_chars {
        return raw.to_string();
    }
    let head: String = raw.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{head}\u{2026}")
}

fn tool_activity_label(cmd: &str, args: &Value) -> String {
    match cmd {
        "fetch" => {
            let target = args
                .get("url")
                .and_then(|v| {
                    v.as_str()
                        .or_else(|| v.as_array().and_then(|a| a.first()).and_then(Value::as_str))
                })
                .unwrap_or("target");
            format!(
                "Fetching {}\u{2026}",
                short_host_or_text(display_fetch_url(target), 42)
            )
        }
        "search" => {
            let q = args.get("query").and_then(Value::as_str).unwrap_or("");
            if q.is_empty() {
                "Searching sources\u{2026}".to_string()
            } else {
                format!("Searching \"{}\"\u{2026}", short_host_or_text(q, 38))
            }
        }
        "crawl" => {
            let mode = args.get("mode").and_then(Value::as_str).unwrap_or("full");
            let url = args.get("url").and_then(Value::as_str).unwrap_or("");
            if url.is_empty() {
                format!("Running crawl ({mode})\u{2026}")
            } else {
                format!("Crawling {} ({mode})\u{2026}", short_host_or_text(url, 36))
            }
        }
        "screenshot" => {
            let url = args.get("url").and_then(Value::as_str).unwrap_or("page");
            format!(
                "Capturing screenshot · {}\u{2026}",
                short_host_or_text(url, 36)
            )
        }
        _ => format!("Running {cmd}\u{2026}"),
    }
}

fn style_stats_err(plain: &str) -> String {
    if !crate::cli::colours_err() {
        return plain.to_string();
    }
    if let Some((head, tail)) = plain.split_once(" \u{00B7} ") {
        let styled_head = if head.ends_with("] ok") {
            crate::cli::green_err(head)
        } else if head.contains("thin:") {
            crate::cli::yellow_err(head)
        } else {
            crate::cli::cyan_err(head)
        };
        format!(
            "{styled_head} {} {}",
            crate::cli::dim_err("\u{00B7}"),
            crate::cli::dim_err(tail)
        )
    } else {
        crate::cli::dim_err(plain)
    }
}

/// Read a field from model state first, then from the client-only
/// debug payload. Compact MCP contracts move transport telemetry to
/// `_meta`; the CLI still surfaces it.
fn pick<'a>(sc: &'a Value, dbg: &'a Value, name: &str) -> Option<&'a Value> {
    sc.get(name).or_else(|| dbg.get(name))
}

/// Build the compact one-line stats string for stderr.
fn stats_line(cmd: &str, result: &Value, content_len: usize) -> String {
    let sc = result.get("structuredContent").cloned().unwrap_or_default();
    let dbg = result
        .pointer("/_meta")
        .cloned()
        .map(|meta| {
            let ns = match cmd {
                "fetch" => "com.donsetch/fetch-debug",
                "search" => "com.donsetch/search-debug",
                "crawl" => "com.donsetch/crawl-debug",
                _ => "",
            };
            meta.get(ns).cloned().unwrap_or_default()
        })
        .unwrap_or_default();
    match cmd {
        "fetch" => {
            if sc.get("read_status").and_then(|v| v.as_str()) == Some("image") {
                let mime = sc
                    .get("mime_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("image");
                let bytes = sc.get("bytes").and_then(|v| v.as_u64()).unwrap_or(0);
                let mut parts = vec![mime.to_string()];
                if let (Some(w), Some(h)) = (
                    sc.get("width").and_then(|v| v.as_u64()),
                    sc.get("height").and_then(|v| v.as_u64()),
                ) {
                    parts.push(format!("{w}x{h}"));
                }
                parts.push(format!("{bytes} bytes"));
                return format!("[{cmd}] ok · {}", parts.join(" · "));
            }
            let tokens_est = pick(&sc, &dbg, "tokens_est")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let fetch = pick(&sc, &dbg, "fetch")
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            let verdict = pick(&sc, &dbg, "verdict")
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            let mut parts = vec![
                format!("{content_len} chars"),
                format!("~{tokens_est} tokens"),
                format!("fetch: {fetch}"),
                verdict.to_string(),
            ];
            if let Some(off) = sc.get("next_offset").and_then(|v| v.as_u64())
                && off > 0
            {
                parts.push(format!("next_offset {off}"));
            }
            if let Some(reason) = sc.get("partial_reason").and_then(Value::as_str) {
                parts.push(reason.to_owned());
            }
            if let Some(action) = sc.get("next_action").and_then(Value::as_str) {
                parts.push(action.to_owned());
            }
            // The outcome for the saved contract after `--replay-contract off`.
            // "used" marks a replay, for which the line has `fetch: replay`.
            if let Some(fate) = sc.get("replay_contract").and_then(Value::as_str)
                && fate != "used"
            {
                parts.push(format!("replay contract: {fate}"));
            }
            // A page the fetch read but found (almost) nothing on is not "ok":
            // the headline says what the meta says (`content_ok: false`).
            if sc.get("thin").and_then(|v| v.as_bool()).unwrap_or(false) {
                return format!(
                    "[{cmd}] thin: little or no readable content · {}",
                    parts.join(" · ")
                );
            }
            let status = if sc["partial"] == true {
                "partial"
            } else {
                "ok"
            };
            format!("[{cmd}] {status} · {}", parts.join(" · "))
        }
        "search" => {
            let n = sc
                .get("results")
                .and_then(|r| r.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            let ms = pick(&sc, &dbg, "elapsed_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let provider = pick(&sc, &dbg, "provider")
                .and_then(|v| v.as_str())
                .unwrap_or("local");
            let mut parts = vec![
                format!("{n} results"),
                format!("{:.1}s", ms as f64 / 1000.0),
                format!("provider {provider}"),
            ];
            if sc.get("intent").and_then(|v| v.as_str()) == Some("image")
                && let (Some(tiles), Some(attempted)) = (
                    sc.get("sheet_tiles").and_then(|v| v.as_u64()),
                    sc.get("sheet_attempted").and_then(|v| v.as_u64()),
                )
                && attempted > 0
            {
                parts.push(format!("sheet {tiles}/{attempted}"));
            }
            // Surface retrieval state in plain mode: the sources that did not
            // answer, and what they said. `ok` and `thin` answered; an
            // `off-query` answer is named too, because a 200 full of unrelated
            // items is a fact about retrieval, not a success.
            if let Some(engines) = pick(&sc, &dbg, "engines").and_then(|e| e.as_array()) {
                // One line per source, not per attempt: a lane can appear twice
                // in a report (a retry, a second ask), and the footer used to
                // say "yahoo not-asked, yahoo not-asked".
                let mut worst: std::collections::BTreeMap<&str, &str> =
                    std::collections::BTreeMap::new();
                for e in engines {
                    let Some(status) = e.get("status").and_then(|s| s.as_str()) else {
                        continue;
                    };
                    let Some(name) = e.get("engine").and_then(|n| n.as_str()) else {
                        continue;
                    };
                    if matches!(status, "ok" | "thin" | "cached") {
                        continue;
                    }
                    let slot = worst.entry(name).or_insert(status);
                    // Keep the more informative of the two: a wall beats a
                    // scheduling outcome.
                    if crate::search::rank_state(slot) < crate::search::rank_state(status) {
                        *slot = status;
                    }
                }
                let degraded: Vec<String> = worst
                    .into_iter()
                    .map(|(name, status)| {
                        let short = if let Some(code) = status.strip_prefix("blocked:") {
                            code.to_string()
                        } else if let Some(rest) = status.strip_prefix("rate-limited:") {
                            format!("rate-limited {rest}")
                        } else {
                            status.to_string()
                        };
                        format!("{name} {short}")
                    })
                    .collect();
                if !degraded.is_empty() {
                    parts.push(format!("unanswered: {}", degraded.join(", ")));
                }
            }
            format!("[{cmd}] ok · {}", parts.join(" · "))
        }
        "crawl" => {
            // Dataset mode carries row counts in structured["rows"] and
            // a summed "chars"; JSON mode carries pages[] (debug) arrays.
            let n = sc
                .get("pages")
                .and_then(|r| r.as_array())
                .map(|a| a.len())
                .or_else(|| sc.get("rows").and_then(|r| r.as_u64()).map(|v| v as usize))
                .unwrap_or(0);
            let total: u64 = dbg
                .get("pages")
                .and_then(|r| r.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|p| p.get("chars").and_then(|c| c.as_u64()))
                        .sum()
                })
                .or_else(|| sc.get("read_chars").and_then(|c| c.as_u64()))
                .or_else(|| sc.get("chars").and_then(|c| c.as_u64()))
                .or_else(|| {
                    sc.get("pages").and_then(|r| r.as_array()).map(|a| {
                        a.iter()
                            .filter_map(|p| p.get("chars").and_then(|c| c.as_u64()))
                            .sum()
                    })
                })
                .unwrap_or(0);
            let elapsed = pick(&sc, &dbg, "elapsed_s")
                .and_then(|v| v.as_f64())
                .or_else(|| {
                    sc.get("run")
                        .and_then(|r| r.get("elapsed_ms"))
                        .and_then(|v| v.as_f64())
                        .map(|ms| ms / 1000.0)
                })
                .unwrap_or(0.0);
            let stop = pick(&sc, &dbg, "stop")
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            let mut parts = vec![
                format!("{n} page{}", if n == 1 { "" } else { "s" }),
                format!("{total} chars"),
                format!("{elapsed:.1}s"),
                format!("stop {stop}"),
            ];
            if let Some(r) = sc.get("resume").and_then(|v| v.as_str())
                && !r.is_empty()
            {
                parts.push(format!("resume {r}"));
            }
            format!("[{cmd}] ok · {}", parts.join(" · "))
        }
        _ => format!("[{cmd}] ok"),
    }
}

/// The stderr line for a crawl that local rules refused URLs in, e.g.
/// `[crawl] 16 URLs excluded by the operator's local DonSeTch rules (1 rule)`, read from
/// `denied_by_local_rules` in the crawl's structured content. `None`
/// when nothing was denied.
fn crawl_denied_notice(structured: &Value) -> Option<String> {
    let denied = structured.get("denied_by_local_rules")?;
    let count = denied.get("count").and_then(Value::as_u64)?;
    if count == 0 {
        return None;
    }
    let rules = denied
        .get("groups")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    Some(format!(
        "[crawl] {count} URL{} excluded by the operator's local DonSeTch rules ({rules} rule{})",
        if count == 1 { "" } else { "s" },
        if rules == 1 { "" } else { "s" },
    ))
}

/// Extract exit code from a call_tool result Value.
fn exit_code_of(result: &Value) -> u8 {
    let is_error = server::is_failure(result);
    if !is_error {
        return EXIT_OK;
    }
    match result.get("errorKind").and_then(|v| v.as_str()) {
        Some("walled") => EXIT_WALLED,
        Some("transient") => EXIT_TRANSIENT,
        _ => EXIT_PERMANENT,
    }
}

/// Build the --json envelope for a single result.
fn render_json_envelope(result: &Value, url: &str) -> Value {
    let is_error = server::is_failure(result);
    let content = result
        .get("content")
        .and_then(|c| c.as_array())
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                .filter(|t| !t.starts_with("[meta]"))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();
    let sc = result
        .get("structuredContent")
        .cloned()
        .unwrap_or(Value::Null);
    if is_error {
        let kind = result
            .get("errorKind")
            .and_then(|v| v.as_str())
            .unwrap_or("permanent");
        let mut envelope = json!({
            "ok": false,
            "error": {"kind": kind, "message": content},
        });
        // Errors carry structure too (next_action, escalation
        // trace, url, status) : surface it, don't drop it.
        if !sc.is_null() {
            envelope["meta"] = sc;
        }
        if !url.is_empty() {
            envelope["url"] = json!(url);
        }
        envelope
    } else {
        let mut envelope = json!({
            "ok": true,
            "content": content,
            "meta": machine_meta(result, &sc),
        });
        if !url.is_empty() {
            envelope["url"] = json!(url);
        }
        envelope
    }
}

/// Machine meta for the --json channel: the compact model surface
/// (structuredContent) plus the full machine view re-materialized
/// from the client-only debug namespace when the tool carries one
/// (search). The MCP contract keeps _meta out of the model's
/// context by design; the CLI channel is FOR machines, so it loses
/// nothing (the compact-contract PR had silently broken every
/// script that reads meta.results[].snippet; the live bench
/// caught it).
fn machine_meta(result: &Value, sc: &Value) -> Value {
    const SEARCH_MACHINE_FIELDS: &[&str] = &[
        "intent",
        "cached",
        "elapsed_ms",
        "provider",
        "instant",
        "results",
        "engines",
        "stage_ms",
    ];
    let debug = result
        .get("_meta")
        .and_then(|m| m.get("com.donsetch/search-debug"))
        .filter(|p| p.is_object());
    let mut meta = sc.clone();
    if let Some(dbg) = debug.and_then(|p| p.as_object())
        && let Some(meta_obj) = meta.as_object_mut()
    {
        for field in SEARCH_MACHINE_FIELDS {
            if let Some(v) = dbg.get(*field) {
                meta_obj.insert((*field).to_string(), v.clone());
            }
        }
    }
    meta
}

// ── Top-level help ───────────────────────────────────────────

/// Print top-level help (when no subcommand given or --help).
pub fn print_top_help() {
    use crate::cli;
    cli::init();
    cli::print_header(
        &format!("{DISPLAY_NAME} v{}", env!("CARGO_PKG_VERSION")),
        "web tools for AI agents · search, fetch, crawl, screenshot",
    );
    println!();
    println!(
        "  {} {}",
        cli::dim("Usage:"),
        cli::bold("donsetch <command> [options]")
    );

    cli::print_section("Quick Start");
    for (cmd_ex, note) in [
        (
            "donsetch setup",
            "# connect your AI agent (interactive setup UI)",
        ),
        (
            "donsetch search \"async site:doc.rust-lang.org/book\"",
            "# search one section",
        ),
        (
            "donsetch fetch https://example.com --focus \"api\"",
            "# focused passages",
        ),
        ("donsetch settings fetch", "# PDF size, page and OCR limits"),
        (
            "donsetch crawl https://docs.python.org/3/ --topic io",
            "# planned digest + handles",
        ),
    ] {
        let padded = format!("{:<54}", cmd_ex);
        println!("    {}  {}", cli::cyan(&padded), cli::dim(note));
    }

    cli::print_section("Agent Tools");
    for tool in spec::TOOLS {
        let padded = format!("{:<14}", tool.cli_cmd);
        println!("    {} {}", cli::cyan(&padded), tool.summary);
    }

    cli::print_section("Discovery & Diagnostics");
    let disc: &[(&str, &str)] = &[
        (
            "status",
            "Fast overview of version, keys, proxies, cache, and memory",
        ),
        (
            "doctor",
            "Full health suite with live probes (--deep) and repairs (--fix)",
        ),
        (
            "tools",
            "Print MCP tool schemas as JSON (same as tools/list)",
        ),
        (
            "search --doctor",
            "Verify search sources (--sources, --doctor, --explain <query>)",
        ),
    ];
    for (name, summary) in disc {
        let padded = format!("{:<16}", name);
        println!("    {} {}", cli::cyan(&padded), summary);
    }

    cli::print_section("Configuration & Upkeep");
    let mgmt: &[(&str, &str)] = &[
        (
            "settings",
            "Interactive Control Center TUI & editor (`settings [tab]`: browser, search, keys, proxies, rules)",
        ),
        (
            "setup",
            "Connect AI agents safely (interactive UI, connect, remove, status, snippet, test)",
        ),
        (
            "mcp",
            "Start the MCP server daemon (stdio, --supervised, or --http)",
        ),
        (
            "config",
            "Inspect layered settings (config show [--markdown])",
        ),
        (
            "proxy",
            "Manage HTTP/SOCKS5 proxies and check DNS routing (settings proxies)",
        ),
        (
            "keys",
            "Manage optional BYOK search & unlocker keys and plugins",
        ),
        (
            "rules",
            "Trace local per-host policy rules offline (rules test <url>)",
        ),
        (
            "adapters",
            "Inspect built-in URL rewrite adapters and user plugins",
        ),
        (
            "browser",
            "Browser fallback (manage, status, on, off, harvest, install, warm, reset). New installs work without restarting MCP. See browser --help for BLADE_CHROME_FLAGS.",
        ),
        (
            "stop",
            "Terminate orphaned browser processes and sweep stale locks",
        ),
        (
            "update",
            "Self-update over 8-lane parallel HTTP (-u, --check, --force)",
        ),
        (
            "rollback",
            "Atomically swap back to previous version (--check)",
        ),
        (
            "version",
            "Show build target, wire profile, and release status (-V)",
        ),
    ];
    for (name, summary) in mgmt {
        let padded = format!("{:<16}", name);
        println!("    {} {}", cli::cyan(&padded), summary);
    }

    println!();
    cli::print_footer();
    println!(
        "  {} {}  \u{00B7}  {}  \u{00B7}  {}",
        cli::dim("Help:"),
        cli::cyan("donsetch <command> --help"),
        cli::cyan("donsetch help <command>"),
        cli::cyan("donsetch -V")
    );
    println!(
        "  {}",
        cli::dim(
            "Exit codes: 0 success · 1 permanent error · 2 transient (retry) · 3 walled (try different source)"
        )
    );
}

/// Print the tools/list JSON (for `donsetch tools`).
pub fn print_tools_json() {
    let list = crate::mcp::tools::list();
    println!("{list}");
}

/// Strip CLI-only `--out PATH` / `--out=PATH` before clap sees tool args,
/// rejecting missing or flag-like values before any network work begins.
fn strip_out_flag(args: &[String]) -> Result<(Vec<String>, bool, Option<String>), &'static str> {
    let mut clean: Vec<String> = Vec::with_capacity(args.len());
    let mut out_seen = false;
    let mut out_path: Option<String> = None;
    let mut skip = false;
    for (i, a) in args.iter().enumerate() {
        if skip {
            skip = false;
            continue;
        }
        if a == "--out" {
            let Some(next) = args.get(i + 1) else {
                return Err("--out given without a path; nothing saved");
            };
            if next.is_empty() || next.starts_with('-') {
                return Err(
                    "--out requires a file path (use --out=<path> for names starting with '-')",
                );
            }
            skip = true;
            out_seen = true;
            out_path = Some(next.clone());
            continue;
        }
        if let Some(p) = a.strip_prefix("--out=") {
            if p.is_empty() {
                return Err("--out= given without a path; nothing saved");
            }
            out_seen = true;
            out_path = Some(p.to_string());
            continue;
        }
        clean.push(a.clone());
    }
    Ok((clean, out_seen, out_path))
}

// ── Tests ───────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_code_success() {
        let v = json!({"content": [{"type": "text", "text": "ok"}], "isError": false});
        assert_eq!(exit_code_of(&v), EXIT_OK);
    }

    #[test]
    fn exit_code_permanent() {
        let v = json!({
            "content": [{"type": "text", "text": "bad url"}],
            "isError": false,
            "errorKind": "permanent",
            "structuredContent": {"ok": false}
        });
        assert_eq!(exit_code_of(&v), EXIT_PERMANENT);
    }

    #[test]
    fn exit_code_transient() {
        let v = json!({
            "content": [{"type": "text", "text": "timeout"}],
            "isError": false,
            "errorKind": "transient",
            "structuredContent": {"ok": false}
        });
        assert_eq!(exit_code_of(&v), EXIT_TRANSIENT);
    }

    #[test]
    fn exit_code_walled() {
        let v = json!({
            "content": [{"type": "text", "text": "captcha wall"}],
            "isError": false,
            "errorKind": "walled",
            "structuredContent": {"ok": false}
        });
        assert_eq!(exit_code_of(&v), EXIT_WALLED);
    }

    #[test]
    fn exit_code_no_kind_defaults_permanent() {
        let v = json!({
            "content": [{"type": "text", "text": "error"}],
            "isError": false,
            "structuredContent": {"ok": false}
        });
        assert_eq!(exit_code_of(&v), EXIT_PERMANENT);
    }

    // A local-rule denial reaches the exit code through the same
    // top-level errorKind as any other failure: the rule's kind picks
    // walled (3) or permanent (1).
    #[test]
    fn exit_code_follows_a_policy_denial_kind() {
        let denial = |kind: &str| {
            json!({
                "content": [{"type": "text", "text": "excluded by the operator's local DonSeTch rules `banned.example` (another source may have this content)"}],
                "isError": true,
                "errorKind": kind,
                "structuredContent": {
                    "ok": false,
                    "errorKind": kind,
                    "code": "policy.denied.ip_ban",
                    "rule": "banned.example",
                    "next_action": "use BladeBrowser"
                }
            })
        };
        assert_eq!(exit_code_of(&denial("walled")), EXIT_WALLED);
        assert_eq!(exit_code_of(&denial("permanent")), EXIT_PERMANENT);
    }

    #[test]
    fn crawl_denied_notice_counts_urls_and_rules() {
        let sc = json!({
            "pages": [],
            "denied_by_local_rules": {
                "count": 16,
                "groups": [{"rule": "banned.example", "errorKind": "walled",
                            "next_action": "x", "count": 16, "urls": []}]
            }
        });
        assert_eq!(
            crawl_denied_notice(&sc).as_deref(),
            Some("[crawl] 16 URLs excluded by the operator's local DonSeTch rules (1 rule)")
        );
        let sc = json!({
            "denied_by_local_rules": {
                "count": 1,
                "groups": [{"count": 1}, {"count": 0}]
            }
        });
        assert_eq!(
            crawl_denied_notice(&sc).as_deref(),
            Some("[crawl] 1 URL excluded by the operator's local DonSeTch rules (2 rules)")
        );
    }

    #[test]
    fn crawl_denied_notice_is_none_when_nothing_was_denied() {
        assert_eq!(
            crawl_denied_notice(&json!({"pages": [], "stop": "FrontierEmpty"})),
            None
        );
        assert_eq!(
            crawl_denied_notice(&json!({"denied_by_local_rules": {"count": 0, "groups": []}})),
            None
        );
    }

    #[test]
    fn stats_line_fetch() {
        let v = json!({
            "structuredContent": {
                "total_chars": 15853,
                "next_offset": 15923,
                "thin": false
            },
            "_meta": {
                "com.donsetch/fetch-debug": {
                    "tokens_est": 4000,
                    "fetch": "local",
                    "verdict": "ContentOk"
                }
            }
        });
        let s = stats_line("fetch", &v, 15853);
        assert!(s.contains("15853 chars"));
        assert!(s.contains("~4000 tokens"));
        assert!(s.contains("fetch: local"));
        assert!(s.contains("ContentOk"));
        assert!(s.contains("next_offset 15923"));
    }

    #[test]
    fn a_thin_fetch_does_not_say_ok() {
        let v = json!({
            "structuredContent": {"content_ok": false, "read_status": "thin", "thin": true},
            "_meta": {"com.donsetch/fetch-debug": {"tokens_est": 85, "fetch": "local", "verdict": "ContentOk"}}
        });
        let s = stats_line("fetch", &v, 339);
        assert!(s.starts_with("[fetch] thin:"), "{s}");
        assert!(!s.contains("] ok"), "{s}");
    }

    #[test]
    fn stats_line_fetch_prefers_model_state() {
        // Field present in both surfaces: model state wins over debug.
        let v = json!({
            "structuredContent": { "fetch": "unlocker", "verdict": "ContentOk" },
            "_meta": { "com.donsetch/fetch-debug": { "fetch": "local", "verdict": "Blocked" } }
        });
        let s = stats_line("fetch", &v, 0);
        assert!(s.contains("fetch: unlocker"));
        assert!(s.contains("ContentOk"));
    }

    #[test]
    fn stats_line_search() {
        let v = json!({
            "structuredContent": {"results": [{"rank": 1}, {"rank": 2}]},
            "_meta": {
                "com.donsetch/search-debug": {"elapsed_ms": 2100, "provider": null}
            }
        });
        let s = stats_line("search", &v, 0);
        assert!(s.contains("2 results"));
        assert!(!s.contains("weak"));
    }

    #[test]
    fn stats_line_search_degraded_engines() {
        let v = json!({
            "structuredContent": {"results": [{"rank": 1}]},
            "_meta": {
                "com.donsetch/search-debug": {
                    "elapsed_ms": 5000,
                    "provider": null,
                    "engines": [
                        {"engine": "bing", "status": "ok", "hits": 5, "ms": 800},
                        {"engine": "mojeek", "status": "blocked:429", "hits": 0, "ms": 100},
                        {"engine": "brave", "status": "timeout", "hits": 0, "ms": 5000}
                    ]
                }
            }
        });
        let s = stats_line("search", &v, 0);
        assert!(s.contains("unanswered"));
        assert!(s.contains("mojeek 429"));
        assert!(s.contains("brave timeout"));
        assert!(!s.contains("bing")); // healthy engine not mentioned
    }

    #[test]
    fn stats_line_search_all_engines_ok() {
        let sc = json!({
            "results": [{"title": "a"}],
            "elapsed_ms": 2000,
            "provider": null,
            "engines": [
                {"engine": "bing", "status": "ok", "hits": 5, "ms": 800},
                {"engine": "ddg", "status": "ok", "hits": 3, "ms": 600}
            ]
        });
        let s = stats_line("search", &sc, 0);
        assert!(!s.contains("unanswered"));
    }

    #[test]
    fn stats_line_crawl() {
        let v = json!({
            "structuredContent": {
                "pages": [{"url": "https://e.com/1"}, {"url": "https://e.com/2"}],
                "stop": "MaxPages",
                "resume": "abc123"
            },
            "_meta": {
                "com.donsetch/crawl-debug": {
                    "pages": [{"chars": 5000}, {"chars": 3000}],
                    "elapsed_s": 12.3
                }
            }
        });
        let s = stats_line("crawl", &v, 0);
        assert!(s.contains("2 pages"));
        assert!(s.contains("8000 chars"));
        assert!(s.contains("stop MaxPages"));
        assert!(s.contains("resume abc123"));

        // v6 digest/run structuredContent carries read_chars and run.elapsed_ms.
        let v6 = json!({
            "structuredContent": {
                "pages": [{"url": "https://e.com/1", "chars": 1200}, {"url": "https://e.com/2", "chars": 800}],
                "read_chars": 14500,
                "run": { "elapsed_ms": 1850 },
                "stop": "budget",
                "resume": "j0123456789abcdef"
            }
        });
        let s6 = stats_line("crawl", &v6, 0);
        assert!(s6.contains("2 pages"), "{s6}");
        assert!(s6.contains("14500 chars"), "{s6}");
        assert!(s6.contains("1.9s"), "{s6}");
        assert!(s6.contains("stop budget"), "{s6}");
    }

    #[test]
    fn json_envelope_success() {
        let v = json!({
            "content": [{"type": "text", "text": "# Title\nContent"}],
            "structuredContent": {"ok": true, "verdict": "ContentOk"},
            "isError": false
        });
        let env = render_json_envelope(&v, "");
        assert_eq!(env["ok"], json!(true));
        assert_eq!(env["content"], json!("# Title\nContent"));
        assert_eq!(env["meta"]["verdict"], json!("ContentOk"));
    }

    #[test]
    fn json_envelope_error() {
        let v = json!({
            "content": [{"type": "text", "text": "blocked by captcha"}],
            "isError": false,
            "errorKind": "walled",
            "structuredContent": {"ok": false}
        });
        let env = render_json_envelope(&v, "https://example.com");
        assert_eq!(env["ok"], json!(false));
        assert_eq!(env["error"]["kind"], json!("walled"));
        assert_eq!(env["url"], json!("https://example.com"));
    }

    #[test]
    fn strip_out_flag_rejects_missing_or_flag_path_upfront() {
        let s = |xs: &[&str]| xs.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
        assert!(strip_out_flag(&s(&["https://example.com", "--out"])).is_err());
        assert!(strip_out_flag(&s(&["https://example.com", "--out", "--json"])).is_err());
        assert!(strip_out_flag(&s(&["https://example.com", "--out="])).is_err());

        let (clean, seen, path) =
            strip_out_flag(&s(&["https://example.com", "--out", "shot.png", "--json"])).unwrap();
        assert!(seen);
        assert_eq!(path.as_deref(), Some("shot.png"));
        assert_eq!(clean, s(&["https://example.com", "--json"]));

        // Explicit `--out=-weird.png` still allows a leading-dash filename.
        let (clean2, seen2, path2) =
            strip_out_flag(&s(&["https://example.com", "--out=-weird.png"])).unwrap();
        assert!(seen2);
        assert_eq!(path2.as_deref(), Some("-weird.png"));
        assert_eq!(clean2, s(&["https://example.com"]));
    }
}
