//! web_fetch's views, end to end: the real binary over MCP stdio and the
//! CLI, against a docs site on loopback. Each view is checked on what the
//! agent receives ([meta] state and the evidence text), and every
//! argument mistake is checked to answer before anything is fetched.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use serde_json::{Value, json};

const GUIDE: &str = r#"<html><head><title>Widget Guide</title>
<link rel="next" href="/guide?page=2"></head><body><main><article>
<h1>Widget Guide</h1>
<p>This guide covers installing widgets, the limits that apply to every account, and the answers to common questions about them.</p>
<h2>Install</h2>
<p>Download the installer from the release page and run it with administrator rights on the target machine.</p>
<h3>Linux</h3>
<p>On Linux, unpack the tarball into /opt/widget and add the bin directory to your PATH before starting the daemon.</p>
<h3>Windows</h3>
<p>On Windows, run the MSI package; it registers the widget service and starts it automatically after installation.</p>
<h2>Limits</h2>
<p>Every account is subject to a <strong>rate</strong> limit of 100 requests per minute; bursts above it return HTTP 429.</p>
<table><tr><th>Plan</th><th>Requests per minute</th></tr><tr><td>Free</td><td>100</td></tr><tr><td>Enterprise</td><td>10000</td></tr></table>
<h2>FAQ</h2>
<p>Why is my request slow? Requests are served from the nearest region; check the region setting in your profile first.</p>
</article></main></body></html>"#;

const OTHER: &str = r#"<html><head><title>Changelog</title></head><body><main><article>
<h1>Changelog</h1>
<h2>2.0</h2>
<p>Breaking change: the v1 endpoints are removed and every client must move to the v2 API before upgrading.</p>
<h2>1.9</h2>
<p>Fixed CVE-2026-12345, a path traversal in the archive extractor that affected every earlier release.</p>
</article></main></body></html>"#;

// Reduced from Evoliz and Astro (#534). Only the callouts contain the answers.
const CALLOUTS: &str = r#"<html><body><main><article>
<h1>Export a file</h1>
<p>Select the journals to include in your export. After downloading the file, check the list at the end for a description of each journal and the codes used in the report.</p>
<div class="alert alert-warning" role="alert"><p><strong>Bon à savoir :</strong> Export a partial file.</p><ul><li>Journal de banque</li></ul></div>
<aside aria-label="Caution" class="starlight-aside starlight-aside--caution"><p aria-hidden="true">Caution</p><p>Configuration files cannot load secrets.</p></aside>
<aside class="starlight-aside"><p>Install the helper separately.</p></aside>
<aside class="right-sidebar-container"><p>Sidebar promotion</p></aside>
<div role="alert" hidden>Invisible toast</div>
<div role="alertdialog">Dismiss this dialog</div>
</article></main></body></html>"#;

// XenForo places the consent controls outside the page wrapper (#535).
const CONSENT: &str = r#"<li class="notice js-notice notice--cookieAdvanced">
<div class="cookies-main"><p>We use essential cookies to make this site work.</p></div>
<form id="cookieConsentConfig"><ul class="cookies-options">
<li>Essential cookies. These cookies are required to enable core functionality such as security, network management, and accessibility.</li>
<li>Optional cookies. We deliver enhanced functionality for your browsing experience by setting these cookies.</li>
<li>Third-party cookies. Cookies set by third parties may be required to power functionality in conjunction with our captcha service provider.</li>
</ul></form></li>"#;

/// The docs site: every request counted, so a refused call can prove it
/// fetched nothing.
fn site() -> (String, Arc<AtomicUsize>) {
    let listener = (0..5)
        .find_map(|_| TcpListener::bind("127.0.0.1:0").ok())
        .expect("no free port");
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&hits);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let counter = Arc::clone(&counter);
            std::thread::spawn(move || {
                let mut s = stream;
                let mut buf = [0u8; 8192];
                let n = s.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                counter.fetch_add(1, Ordering::SeqCst);
                let large;
                let (mime, body) = match path.as_str() {
                    "/search?q=coffee" | "/search?q=pending" | "/search?q=filters" => {
                        let rows = match path.as_str() {
                            "/search?q=coffee" => (0..10).map(|i| format!(
                                "<article class='product-card'><h2><a href='/coffee/{i}'>Steel coffee brewer model {i}</a></h2><p>Capacity 500 ml. Price ${i}9.</p></article>"
                            )).collect::<String>() + &"<article class='product-card-placeholder'></article>".repeat(50),
                            "/search?q=pending" => "<li>Loading...</li>".repeat(60),
                            _ => String::new(),
                        };
                        large = format!(
                            "<html><body><main><h1>Search results</h1><div class='filters'><p>No selected filters. Filter by size, material, capacity or brand. Sort by best match. Price $8 $620+</p><p>Choose a category to see other available sizes. Shipping options and delivery dates may vary by location. Select your preferred stores and check in-store availability.</p></div><div class='product-grid'>{rows}</div></main></body></html>"
                        );
                        ("text/html; charset=utf-8", large.as_str())
                    }
                    "/callouts" => ("text/html; charset=utf-8", CALLOUTS),
                    "/thread" => {
                        large = format!(
                            r#"<html><body><div class="p-pageWrapper" id="top">
                            <article><p>The console stopped working after updating my Mac. Other browsers work fine, and I have checked that all of the certificates are valid.</p></article>
                            <article><p>Safari 26.1 breaks WebSockets in some cases. Try the latest update and check your network settings.</p></article>
                            <article><p>The update fixed it.</p></article>
                            </div><ul>{CONSENT}</ul></body></html>"#
                        );
                        ("text/html; charset=utf-8", large.as_str())
                    }
                    "/consent" => ("text/html; charset=utf-8", CONSENT),
                    "/valid.pdf" => ("application/pdf", include_str!("../fixtures/worker.pdf")),
                    "/signin.pdf" | "/blank.pdf" | "/rotated.pdf" => {
                        // Keep the stream length and all xref offsets intact.
                        let pdf = include_str!("../fixtures/worker.pdf");
                        let stream = pdf.lines().find(|l| l.starts_with("BT ")).unwrap();
                        let content = match path.as_str() {
                            "/signin.pdf" => {
                                "BT /F1 18 Tf 72 700 Td (Sign in to continue your tutorial.) Tj ET"
                            }
                            "/rotated.pdf" => {
                                "BT /F1 18 Tf 0 1 -1 0 72 72 Tm (Vertical text) Tj ET"
                            }
                            _ => "",
                        };
                        let width = stream.len();
                        assert!(content.len() <= width);
                        large = pdf.replace(stream, &format!("{content:<width$}"));
                        ("application/pdf", large.as_str())
                    }
                    "/broken.pdf" => ("application/pdf", "%PDF-1.4\ntruncated"),
                    "/large.pdf" => {
                        large = format!("%PDF-{}", "x".repeat(2 << 20));
                        ("application/pdf", large.as_str())
                    }
                    p if p.starts_with("/changelog") => ("text/html; charset=utf-8", OTHER),
                    _ => ("text/html; charset=utf-8", GUIDE),
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes());
            });
        }
    });
    (format!("http://{addr}"), hits)
}

pub(crate) fn hermetic(cmd: &mut Command, dir: &std::path::Path) {
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("DONSETCH_") {
            cmd.env_remove(&k);
        }
    }
    cmd.env("DONSETCH_NO_CONFIG_FILE", "1")
        .env("DONSETCH_ALLOW_PRIVATE_EGRESS", "1")
        .env("DONSETCH_BROWSER__TIER", "off")
        .env("DONSETCH_CACHE_DIR", dir);
}

/// One MCP session over stdio.
pub(crate) struct Session {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
    next_id: u64,
}

impl Session {
    pub(crate) fn open(dir: &std::path::Path) -> Session {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_donsetch"));
        cmd.arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        hermetic(&mut cmd, dir);
        let mut child = cmd.spawn().expect("mcp daemon spawns");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut session = Session {
            child,
            stdin,
            lines,
            next_id: 1,
        };
        session.send(&json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"cli","version":"2.0.16"}}}));
        session.wait(0);
        session.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        session
    }

    fn send(&mut self, msg: &Value) {
        self.stdin.write_all(msg.to_string().as_bytes()).unwrap();
        self.stdin.write_all(b"\n").unwrap();
        self.stdin.flush().unwrap();
    }

    fn wait(&mut self, id: u64) -> Value {
        while let Ok(line) = self.lines.recv_timeout(Duration::from_secs(60)) {
            let reply: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
            if reply["id"] == id {
                return reply;
            }
        }
        panic!("no answer to request {id}");
    }

    /// Call web_fetch: the [meta] state and the evidence text.
    pub(crate) fn fetch(&mut self, arguments: Value) -> (Value, String) {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":"web_fetch","arguments":arguments}}));
        let reply = self.wait(id);
        let content = reply["result"]["content"]
            .as_array()
            .unwrap_or_else(|| panic!("no content: {reply}"));
        let first = content[0]["text"].as_str().unwrap();
        let (meta, rest) = match first.strip_prefix("[meta] ") {
            Some(tail) => tail.split_once('\n').unwrap_or((tail, "")),
            None => panic!("no [meta] line: {reply}"),
        };
        let mut text = rest.to_string();
        for block in &content[1..] {
            text.push('\n');
            text.push_str(block["text"].as_str().unwrap_or(""));
        }
        (serde_json::from_str(meta).unwrap(), text)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("donsetch-views-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn incomplete_list_keeps_cards_and_never_confirms_absence() {
    let (base, _) = site();
    let dir = temp_dir("partial-list");
    let mut s = Session::open(&dir);
    let url = format!("{base}/search?q=coffee");
    let (meta, body) = s.fetch(json!({"url":url, "max_chars":200}));
    assert_eq!(meta["content_ok"], true, "{meta}");
    assert_eq!(meta["content_complete"], false);
    assert_eq!(meta["items_found"], 10);
    assert_eq!(meta["items_total"], 60);
    assert!(body.contains("Steel coffee brewer"), "{body}");
    let action = meta["next_action"].as_str().unwrap();
    assert!(
        action.contains("offset=") && action.contains("Bladebro"),
        "{action}"
    );
    let (probe, _) = s.fetch(json!({"url":url, "must_contain":"Porcelain brewer"}));
    assert_eq!(probe["must_contain"]["verdict"], "unverified", "{probe}");
    assert!(
        probe["next_action"]
            .as_str()
            .unwrap()
            .contains("agent browser")
    );
}

#[test]
fn empty_results_do_not_turn_filters_or_placeholders_into_an_answer() {
    for q in ["pending", "filters"] {
        let (base, _) = site();
        let dir = temp_dir(q);
        let mut s = Session::open(&dir);
        let (meta, _) = s.fetch(json!({"url":format!("{base}/search?q={q}")}));
        assert_eq!(meta["ok"], false, "{q}: {meta}");
        assert_eq!(meta["content_ok"], false);
        assert_eq!(meta["content_complete"], false);
        assert_eq!(meta["code"], "content.incomplete", "{meta}");
    }
}

#[test]
fn callout_probes_search_visible_notes_and_ignore_page_controls() {
    let (base, _) = site();
    let dir = temp_dir("callouts");
    let mut s = Session::open(&dir);
    let url = format!("{base}/callouts");
    let (meta, text) = s.fetch(json!({
        "url": url,
        "must_contain": ["Bon à savoir", "Journal de banque", "Configuration files cannot load secrets", "Install the helper separately"]
    }));
    assert_eq!(meta["must_contain"]["verdict"], "match", "{meta} {text}");
    let (_, text) = s.fetch(json!({"url": url}));
    assert!(text.contains("**Caution:** Configuration files"), "{text}");
    for noise in [
        "Sidebar promotion",
        "Invisible toast",
        "Dismiss this dialog",
    ] {
        assert!(!text.contains(noise), "{text}");
    }
    drop(s);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn thread_posts_survive_page_anchors_and_consent_alone_is_not_an_answer() {
    let (base, _) = site();
    let dir = temp_dir("thread");
    let mut s = Session::open(&dir);
    let (meta, text) = s.fetch(json!({"url": format!("{base}/thread")}));
    assert_eq!(meta["content_ok"], true, "{meta}");
    for post in [
        "The console stopped",
        "breaks WebSockets",
        "The update fixed it",
    ] {
        assert!(text.contains(post), "{text}");
    }
    assert!(!text.contains("Essential cookies"), "{text}");
    let (meta, text) = s.fetch(json!({
        "url": format!("{base}/consent"), "must_contain": "The update fixed it"
    }));
    assert_eq!(meta["ok"], false, "{meta} {text}");
    assert!(!text.contains("NO MATCH"), "{text}");
    drop(s);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pdf_worker_errors_do_not_become_matches_or_break_the_mcp_session() {
    let (base, _) = site();
    let dir = temp_dir("pdf-mcp");
    let mut s = Session::open(&dir);
    let (meta, text) = s.fetch(json!({
        "url": format!("{base}/broken.pdf"), "must_contain": "needle"
    }));
    assert_eq!(meta["ok"], false, "{meta}");
    assert_eq!(meta["code"], "content.extract", "{meta}");
    assert_eq!(meta["errorKind"], "permanent", "{meta}");
    assert!(!text.contains("NO MATCH"), "{text}");
    let (meta, text) = s.fetch(json!({"url": format!("{base}/valid.pdf")}));
    assert_eq!(meta["pdf"]["pages"], 1, "{meta}");
    assert_eq!(meta["content_complete"], true, "{meta}");
    assert!(
        text.contains("The PDF worker read this sentence."),
        "{text}"
    );
    drop(s);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pdf_sign_in_instructions_are_readable() {
    let (base, _) = site();
    let dir = temp_dir("pdf-signin");
    let mut s = Session::open(&dir);
    let (meta, text) = s.fetch(json!({
        "url": format!("{base}/signin.pdf"), "must_contain": "Sign in to continue"
    }));
    assert_eq!(meta["must_contain"]["verdict"], "match", "{meta} {text}");
    assert!(text.contains("your tutorial"), "{text}");
    drop(s);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pdf_empty_notice_is_visible_but_does_not_answer_queries() {
    let (base, _) = site();
    let dir = temp_dir("pdf-notes");
    let mut s = Session::open(&dir);
    let blank = format!("{base}/blank.pdf");
    let (_, text) = s.fetch(json!({"url": blank}));
    assert!(text.contains("no extractable text"), "{text}");
    assert!(text.contains("no extractable content"), "{text}");
    let (meta, text) = s.fetch(json!({
        "url": blank, "must_contain": ["no extractable text", "no extractable content"]
    }));
    assert_eq!(meta["must_contain"]["found"], 0, "{meta} {text}");
    drop(s);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pdf_views_find_printed_words_and_skip_the_rotation_note() {
    let (base, _) = site();
    let dir = temp_dir("pdf-rotated");
    let mut s = Session::open(&dir);
    let rotated = format!("{base}/rotated.pdf");
    let (meta, text) = s.fetch(json!({
        "url": rotated, "must_contain": ["Vertical text", "orientation handled transparently", "rotated.pdf"]
    }));
    assert_eq!(meta["url"], rotated);
    assert_eq!(meta["must_contain"]["found"], 1, "{meta} {text}");
    assert!(text.contains("+ \"Vertical text\""), "{text}");
    let (meta, text) = s.fetch(json!({"url": rotated, "focus": "orientation"}));
    assert_eq!(meta["focus"]["passages"], 0, "{meta} {text}");
    drop(s);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pdf_size_limit_preserves_the_rest_of_a_cli_batch() {
    let (base, _) = site();
    let dir = temp_dir("pdf-cli");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_donsetch"));
    hermetic(&mut cmd, &dir);
    let out = cmd
        .env("DONSETCH_FETCH__PDF_MAX_MB", "1")
        .args([
            "fetch",
            "--json",
            &format!("{base}/large.pdf"),
            &format!("{base}/valid.pdf"),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    let rows = &value["results"];
    assert_eq!(rows[0]["meta"]["code"], "content.oversize", "{value}");
    assert_eq!(rows[1]["meta"]["pdf"]["pages"], 1, "{value}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn every_view_answers_its_question_over_mcp() {
    let (base, hits) = site();
    let dir = temp_dir("mcp");
    let mut s = Session::open(&dir);
    let guide = format!("{base}/guide");

    // must_contain: per-term answers, never the page.
    let (meta, text) = s.fetch(
        json!({"url": guide, "must_contain": ["rate limit", "/HTTP\\s+\\d{3}/", "GraphQL"]}),
    );
    assert_eq!(meta["read_status"], "probe", "{meta}");
    assert_eq!(
        meta["must_contain"],
        json!({"verdict": "partial", "found": 2, "of": 3}),
        "{meta}"
    );
    assert!(text.contains("must_contain: PARTIAL 2/3"), "{text}");
    assert!(text.contains("+ \"rate limit\" ×1 in §s"), "{text}");
    assert!(text.contains("- \"GraphQL\": not found"), "{text}");
    assert!(
        !text.contains("administrator rights"),
        "the page leaked into a probe: {text}"
    );
    assert!(text.len() < 900, "{text}");

    // focus: the passage that answers, under its section path.
    let (meta, text) = s.fetch(json!({"url": guide, "focus": "enterprise plan requests"}));
    assert_eq!(meta["read_status"], "focus", "{meta}");
    assert!(meta["focus"]["passages"].as_u64().unwrap() >= 1, "{meta}");
    assert!(text.contains("| Enterprise | 10000 |"), "{text}");
    assert!(text.contains("› Limits"), "{text}");
    assert!(!text.contains("MSI package"), "{text}");

    // A focus miss: the outline and the absent words, not the page.
    let (meta, text) = s.fetch(json!({"url": guide, "focus": "kubernetes helm"}));
    assert_eq!(meta["focus"]["passages"], 0, "{meta}");
    assert!(
        text.contains("not on the page: \"kubernetes\", \"helm\""),
        "{text}"
    );
    assert!(text.contains("] Limits"), "{text}");
    assert!(!text.contains("administrator rights"), "{text}");

    // toc, then one section by its id.
    let (meta, text) = s.fetch(json!({"url": guide, "toc": true}));
    assert_eq!(meta["read_status"], "outline", "{meta}");
    let windows = text
        .lines()
        .find(|l| l.contains("] Windows"))
        .unwrap_or_else(|| panic!("{text}"));
    let id = windows
        .split('[')
        .nth(1)
        .unwrap()
        .split(']')
        .next()
        .unwrap();
    let (meta, text) = s.fetch(json!({"url": guide, "section": id}));
    assert_eq!(meta["section"], id, "{meta}");
    assert!(text.contains("MSI package"), "{text}");
    assert!(!text.contains("tarball"), "{text}");
    assert_eq!(meta["content_complete"], false, "{meta}");

    // A section that is not there: the outline.
    let (meta, text) = s.fetch(json!({"url": guide, "section": "Billing"}));
    assert_eq!(meta["section"], "not_found", "{meta}");
    assert!(text.contains("no heading matches"), "{text}");

    // The page, its window and continuation, and the next part.
    let (meta, first) = s.fetch(json!({"url": guide, "max_chars": 400}));
    assert_eq!(meta["read_status"], "partial", "{meta}");
    assert_eq!(meta["next_page"], format!("{base}/guide?page=2"), "{meta}");
    let next = meta["next_offset"].as_u64().unwrap();
    let (meta, rest) = s.fetch(json!({"url": guide, "offset": next, "max_chars": 100000}));
    assert!(rest.contains("nearest region"), "{rest}");
    assert!(meta.get("next_offset").is_none(), "{meta}");
    assert!(!first.contains("nearest region"));

    // A batch: one verdict per page.
    let (meta, text) = s.fetch(
        json!({"url": [guide, format!("{base}/changelog")], "must_contain": "/CVE-\\d{4}-\\d+/"}),
    );
    let rows = meta["results"].as_array().unwrap();
    assert_eq!(rows[0]["must_contain"]["verdict"], "no_match", "{meta}");
    assert_eq!(rows[1]["must_contain"]["verdict"], "match", "{meta}");
    assert!(text.contains("CVE-2026-12345"), "{text}");

    // Argument mistakes answer before any request is made.
    let before = hits.load(Ordering::SeqCst);
    for (arguments, expect) in [
        (
            json!({"url": guide, "must_contain": "x", "focus": "y"}),
            "must_contain and focus cannot be combined",
        ),
        (
            json!({"url": guide, "must_contain": "/([bad/"}),
            "not a valid regex",
        ),
        (
            json!({"url": guide, "since_last": true, "section": "s1"}),
            "since_last and section cannot be combined",
        ),
        (
            json!({"url": guide, "toc": true, "focus": "y"}),
            "toc and focus cannot be combined",
        ),
        (
            json!({"url": guide, "budget_tokens": 900}),
            "budget_tokens was removed",
        ),
        (
            json!({"url": guide, "selector": "main"}),
            "selector was removed",
        ),
        (
            json!({"url": guide, "must_contain": ["a","b","c","d","e","f","g","h","i"]}),
            "must_contain",
        ),
    ] {
        let id = s.next_id;
        s.next_id += 1;
        s.send(&json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"web_fetch","arguments":arguments}}));
        let reply = s.wait(id).to_string();
        assert!(reply.contains(expect), "{arguments}: {reply}");
    }
    assert_eq!(
        hits.load(Ordering::SeqCst),
        before,
        "a refused call fetched"
    );

    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_cli_speaks_the_same_views() {
    let (base, _) = site();
    let dir = temp_dir("cli");
    let run = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_donsetch"));
        cmd.arg("fetch").args(args).arg("--quiet");
        hermetic(&mut cmd, &dir);
        let out = cmd.output().expect("cli runs");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    let guide = format!("{base}/guide");
    let (ok, out, err) = run(&[
        &guide,
        "--must-contain",
        "rate limit",
        "--must-contain",
        "MSI",
    ]);
    assert!(ok, "{err}");
    assert!(out.contains("must_contain: MATCH 2/2"), "{out}");
    let (ok, out, err) = run(&[&guide, "--focus", "linux tarball", "--json"]);
    assert!(ok, "{err}");
    let envelope: Value = serde_json::from_str(&out).unwrap();
    let text = envelope.to_string();
    assert!(text.contains("unpack the tarball"), "{out}");
    let (ok, out, err) = run(&[&guide, "--toc"]);
    assert!(ok, "{err}");
    assert!(out.contains("] Install"), "{out}");
    let (ok, _, err) = run(&[&guide, "--stitch"]);
    assert!(!ok && err.contains("--stitch"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stale_options_point_to_the_right_tool_before_fetching() {
    let (base, hits) = site();
    let dir = temp_dir("stale-options");
    let mut session = Session::open(&dir);
    for (args, hint) in [
        (json!({"url": base, "tier": "1"}), "tier2"),
        (json!({"url": base, "mode": "map"}), "web_crawl"),
    ] {
        let (meta, text) = session.fetch(args);
        assert_eq!(meta["code"], "fetch.invalid");
        assert!(text.contains(hint), "{text}");
    }
    for (cmd, flag, hint) in [
        ("fetch", "--tier", "--tier2 auto"),
        ("fetch", "--mode", "crawl"),
        ("search", "--tier", "remove --tier"),
    ] {
        let mut cli = Command::new(env!("CARGO_BIN_EXE_donsetch"));
        hermetic(&mut cli, &dir);
        let out = cli.args([cmd, &base, flag, "1"]).output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(stderr.contains(hint), "{stderr}");
    }
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    let (meta, _) = session.fetch(json!({"url": base, "tier2": "auto", "max_chars": 400}));
    let next = meta["next_offset"].as_u64().unwrap();
    let action = meta["next_action"].as_str().unwrap();
    assert!(action.contains(&format!("offset={next}")) && action.contains("focus"));
    let (last, _) = session.fetch(json!({"url": base, "offset": next}));
    assert!(last.get("next_action").is_none(), "{last}");
    drop(session);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn fetch_refuses_url_credentials_without_echoing_them() {
    let (base, hits) = site();
    let dir = temp_dir("url-credentials");
    let mut session = Session::open(&dir);
    let private = base.replace("://", "://fixture-user:fixture-pass@");
    let (meta, text) = session.fetch(json!({"url": private}));
    assert_eq!(meta["code"], "guard.ssrf");
    assert!(text.contains("Basic Auth"), "{text}");
    assert!(!format!("{meta}{text}").contains("fixture-"));
    let (batch, text) = session.fetch(json!({"url": [private, "invalid"]}));
    assert_eq!(batch["results"][0]["code"], "guard.ssrf");
    assert!(!format!("{batch}{text}").contains("fixture-"));
    for flag in ["--json", "--quiet"] {
        let mut cli = Command::new(env!("CARGO_BIN_EXE_donsetch"));
        hermetic(&mut cli, &dir);
        let out = cli
            .args(["fetch", &private, &private, flag])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        for bytes in [out.stdout, out.stderr] {
            assert!(!String::from_utf8(bytes).unwrap().contains("fixture-"));
        }
    }
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    let public = format!("{base}/@user/guide");
    let (meta, _) = session.fetch(json!({"url": public}));
    assert_eq!(meta["url"], public);
    assert!(hits.load(Ordering::SeqCst) > 0);
    drop(session);
    std::fs::remove_dir_all(dir).unwrap();
}
