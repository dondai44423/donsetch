//! Persistent stdio JSON-RPC 2.0 lane worker driving `bladebro mcp`.
//!
//! On Windows, Bladebro's CLI subcommands do not share a background Unix-socket
//! daemon (`cli.sock`), so spawning one-shot CLI commands launched a new Chrome
//! per command and prevented passive DevTools attachment. `bladebro mcp`, by
//! contrast, keeps its WebSocket-driven Chrome warm across calls over stdio on
//! every platform, honors `BLADE_IDLE_TIMEOUT`, writes
//! `<BLADE_HOME>/logs/chrome-last-launch.log`, and tears Chrome down cleanly
//! on stdin EOF (backed by a Windows Job Object).
//!
//! Driving one persistent `bladebro mcp` worker per leased lane gives Windows
//! full Tier-2 parity with Linux/macOS: warm repeat renders, passive CDP
//! Network sensing, `MinedContract` request harvesting, fast CDP cookies,
//! `nav_events` redirect/ownership checks, tab parking, and warm Pass-2 reloads.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use super::trace::btrace;

/// Upper bound on a single JSON-RPC response line (16 MiB; Bladebro spills
/// large DOM payloads to lane-confined artifact files, keeping frames small).
const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum recent stderr lines kept for diagnostics when a worker dies.
const STDERR_TAIL_LINES: usize = 16;

/// Spawn configuration for one persistent `bladebro mcp` lane worker.
pub(super) struct WorkerSpec<'a> {
    pub binary: &'a Path,
    pub home: &'a Path,
    pub idle_secs: u64,
    pub proxy_server: &'a str,
    pub chrome_flags: &'a str,
    pub locale: Option<&'a str>,
    pub timezone: Option<&'a str>,
    pub signature: String,
    pub stop_stamp: String,
    pub lane_id: usize,
}

/// One live `bladebro mcp` child process bound to a single lane.
pub(super) struct McpWorker {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: AtomicU64,
    /// Set while a JSON-RPC exchange is in flight; cleared only after a full
    /// response frame is read cleanly. If a caller drops/cancels the future
    /// mid-call or a transport/timeout/framing error occurs, this stays `true`
    /// so the lane tears down and respawns the worker instead of reusing a
    /// desynchronized stdio stream.
    in_flight: bool,
    live_port: Arc<AtomicU16>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    stderr_task: tokio::task::JoinHandle<()>,
    signature: String,
    stop_stamp: String,
    lane_id: usize,
}

impl McpWorker {
    /// Spawn `bladebro mcp` for a lane and complete the lightweight JSON-RPC
    /// `initialize` handshake (does not launch Chrome yet; Chrome starts lazily
    /// on the first `tools/call`).
    pub(super) async fn spawn(spec: WorkerSpec<'_>, timeout: Duration) -> Result<Self, String> {
        let mut cmd = Command::from(super::lane::lane_command(spec.binary, spec.home));
        cmd.arg("mcp")
            .env("BLADE_NO_COMPRESS", "1")
            .env("BLADE_NO_ACTIVATE", "1")
            .env("BLADE_AUDIO", "0")
            .env("BLADE_IDLE_TIMEOUT", spec.idle_secs.to_string())
            .env("BLADE_PROXY", spec.proxy_server)
            .env("BLADE_CHROME_FLAGS", spec.chrome_flags)
            // Always use WebSocket transport (default in Bladebro) so the
            // passive CDP sensor can attach on loopback without pipe fds.
            .env_remove("BLADE_TRANSPORT")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        if let Some(locale) = spec.locale {
            cmd.env("BLADE_LOCALE", locale);
        }
        if let Some(tz) = spec.timezone
            && !tz.is_empty()
        {
            cmd.env("BLADE_TZ", tz);
        }
        #[cfg(windows)]
        {
            // CREATE_NO_WINDOW: keep the persistent stdio worker windowless.
            cmd.creation_flags(0x0800_0000);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("bladebro mcp did not start: {e}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "bladebro mcp had no stdin pipe".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "bladebro mcp had no stdout pipe".to_string())?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "bladebro mcp had no stderr pipe".to_string())?;

        let live_port = Arc::new(AtomicU16::new(0));
        let stderr_tail = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_TAIL_LINES)));
        let port_sink = Arc::clone(&live_port);
        let tail_sink = Arc::clone(&stderr_tail);
        let lane_id = spec.lane_id;
        let stderr_task = tokio::spawn(async move {
            let mut reader = BufReader::new(stderr);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        if let Some(port) = parse_stderr_launch_port(trimmed) {
                            port_sink.store(port, Ordering::Release);
                        } else if stderr_indicates_browser_closed(trimmed) {
                            port_sink.store(0, Ordering::Release);
                        }
                        btrace!("mcp-lane{lane_id} stderr: {trimmed}");
                        let mut tail = tail_sink
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        if tail.len() >= STDERR_TAIL_LINES {
                            tail.pop_front();
                        }
                        tail.push_back(trimmed.to_string());
                    }
                }
            }
            port_sink.store(0, Ordering::Release);
        });

        let mut worker = Self {
            child,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
            next_id: AtomicU64::new(1),
            in_flight: false,
            live_port,
            stderr_tail,
            stderr_task,
            signature: spec.signature,
            stop_stamp: spec.stop_stamp,
            lane_id,
        };

        // Lightweight initialize verifies the JSON-RPC stdio pipe immediately.
        let init_timeout = timeout.min(Duration::from_secs(10));
        if let Err(err) = worker
            .rpc(
                "initialize",
                json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": {
                        "name": "donsetch",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }),
                init_timeout,
            )
            .await
        {
            worker.shutdown().await;
            return Err(format!("bladebro mcp handshake failed: {err}"));
        }
        Ok(worker)
    }

    pub(super) fn matches(&self, signature: &str, stop_stamp: &str) -> bool {
        self.signature == signature && self.stop_stamp == stop_stamp
    }

    /// True while the `bladebro mcp` child process has not exited.
    pub(super) fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// True when the child process is alive and its stdio JSON-RPC stream is
    /// synchronized (no cancelled, timed-out, or broken exchange left in flight).
    pub(super) fn is_healthy(&mut self) -> bool {
        !self.in_flight && self.is_alive()
    }

    /// The Chrome DevTools port currently held by this worker, if Chrome has
    /// launched and has not shut down for idle.
    pub(super) fn live_port(&self) -> Option<u16> {
        let port = self.live_port.load(Ordering::Acquire);
        (port != 0).then_some(port)
    }

    /// Call one Bladebro MCP tool (`act`, `run`, `state`) and return its text
    /// output. Tool-level `isError: true` responses are returned as `Err(text)`
    /// matching the CLI error contract.
    pub(super) async fn call_tool(
        &mut self,
        name: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<String, String> {
        let result = self
            .rpc(
                "tools/call",
                json!({
                    "name": name,
                    "arguments": arguments,
                }),
                timeout,
            )
            .await?;

        let text = extract_tool_text(&result);
        if result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Err(if text.trim().is_empty() {
                format!("bladebro mcp tool '{name}' failed")
            } else {
                text
            });
        }
        Ok(text)
    }

    async fn rpc(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))
        .map_err(|e| format!("encode mcp request: {e}"))?;
        line.push('\n');

        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| "bladebro mcp stdin is closed".to_string())?;
        self.in_flight = true;
        tokio::time::timeout(timeout, async {
            stdin.write_all(line.as_bytes()).await?;
            stdin.flush().await
        })
        .await
        .map_err(|_| {
            format!(
                "bladebro mcp did not accept {method} in {}s",
                timeout.as_secs()
            )
        })?
        .map_err(|e| format!("write to bladebro mcp failed: {e}{}", self.stderr_suffix()))?;

        let deadline = tokio::time::Instant::now() + timeout;
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                return Err(format!("bladebro did not answer in {}s", timeout.as_secs()));
            }
            let read = tokio::time::timeout(left, read_line_capped(&mut self.stdout, &mut buf))
                .await
                .map_err(|_| format!("bladebro did not answer in {}s", timeout.as_secs()))?
                .map_err(|e| {
                    format!("read from bladebro mcp failed: {e}{}", self.stderr_suffix())
                })?;
            if read == 0 {
                return Err(format!(
                    "bladebro mcp closed stdout unexpectedly{}",
                    self.stderr_suffix()
                ));
            }
            let raw = std::str::from_utf8(&buf)
                .map_err(|e| format!("bladebro mcp returned invalid UTF-8: {e}"))?
                .trim();
            if raw.is_empty() {
                continue;
            }
            let msg: Value = match serde_json::from_str(raw) {
                Ok(v) => v,
                Err(_) => continue, // ignore stray non-JSON diagnostic line
            };
            if msg.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            self.in_flight = false;
            if let Some(err) = msg.get("error") {
                let message = err
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown JSON-RPC error");
                return Err(message.to_string());
            }
            return msg
                .get("result")
                .cloned()
                .ok_or_else(|| "bladebro mcp reply carried no result".to_string());
        }
    }

    fn stderr_suffix(&self) -> String {
        let tail = self
            .stderr_tail
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if tail.is_empty() {
            return String::new();
        }
        let joined: Vec<&str> = tail
            .iter()
            .rev()
            .take(4)
            .rev()
            .map(String::as_str)
            .collect();
        format!(" ({})", joined.join(" | "))
    }

    /// Gracefully shut down the worker: close stdin so `bladebro mcp` closes
    /// Chrome cleanly and syncs its profile, wait briefly, then kill if stuck.
    pub(super) async fn shutdown(mut self) {
        btrace!("mcp-lane{}: shutting down worker", self.lane_id);
        drop(self.stdin.take());
        let exited = tokio::time::timeout(Duration::from_secs(3), self.child.wait()).await;
        if !matches!(exited, Ok(Ok(_))) {
            let _ = self.child.kill().await;
            let _ = tokio::time::timeout(Duration::from_secs(1), self.child.wait()).await;
        }
        self.live_port.store(0, Ordering::Release);
        self.stderr_task.abort();
    }
}

impl Drop for McpWorker {
    fn drop(&mut self) {
        drop(self.stdin.take());
        self.live_port.store(0, Ordering::Release);
        self.stderr_task.abort();
    }
}

/// Read one `\n`-terminated line up to [`MAX_LINE_BYTES`] bytes.
async fn read_line_capped<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    out: &mut Vec<u8>,
) -> std::io::Result<usize> {
    let mut total = 0usize;
    loop {
        let buf = reader.fill_buf().await?;
        if buf.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = memchr::memchr(b'\n', buf) {
            let take = pos + 1;
            if total + take > MAX_LINE_BYTES {
                return Err(std::io::Error::other(format!(
                    "JSON-RPC line exceeded {MAX_LINE_BYTES} bytes"
                )));
            }
            out.extend_from_slice(&buf[..take]);
            reader.consume(take);
            return Ok(total + take);
        }
        let n = buf.len();
        if total + n > MAX_LINE_BYTES {
            return Err(std::io::Error::other(format!(
                "JSON-RPC line exceeded {MAX_LINE_BYTES} bytes"
            )));
        }
        out.extend_from_slice(buf);
        reader.consume(n);
        total += n;
    }
}

/// Extract concatenated text blocks from an MCP `tools/call` `result` object.
pub(super) fn extract_tool_text(result: &Value) -> String {
    let Some(items) = result.get("content").and_then(Value::as_array) else {
        return String::new();
    };
    let mut parts = Vec::new();
    for item in items {
        if item.get("type").and_then(Value::as_str) == Some("text")
            && let Some(t) = item.get("text").and_then(Value::as_str)
        {
            parts.push(t);
        }
    }
    parts.join("\n")
}

/// Parse `[bladebro] launching Chrome from <path> on port <N> (...)` emitted on
/// `bladebro mcp`'s stderr whenever Chrome starts or relaunches after idle.
pub(super) fn parse_stderr_launch_port(line: &str) -> Option<u16> {
    if !line.contains("[bladebro]") || !line.contains("launching Chrome") {
        return None;
    }
    let (_, after) = line.rsplit_once(" on port ")?;
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    digits.parse::<u16>().ok().filter(|&p| p > 0)
}

fn stderr_indicates_browser_closed(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("[bladebro]")
        && (lower.contains("idle timeout")
            || lower.contains("idle — closing")
            || lower.contains("shutting down chrome"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stderr_port_parser_extracts_port_and_ignores_unrelated_lines() {
        assert_eq!(
            parse_stderr_launch_port(
                r"[bladebro] launching Chrome from C:\Program Files\Google\Chrome\Application\chrome.exe on port 51234 (headful)"
            ),
            Some(51234)
        );
        assert_eq!(
            parse_stderr_launch_port(
                "[bladebro] launching Chrome from /usr/bin/chromium on port 40921 (headful (Xvfb))"
            ),
            Some(40921)
        );
        assert_eq!(parse_stderr_launch_port("[bladebro] Chrome ready"), None);
        assert_eq!(
            parse_stderr_launch_port("page text mentioning launching Chrome on port 9999"),
            None
        );
    }

    #[test]
    fn extract_tool_text_joins_text_blocks_and_ignores_non_text() {
        let res = json!({
            "content": [
                { "type": "text", "text": "step 1: navigated → https://example.com/" },
                { "type": "image", "data": "AAAA" },
                { "type": "text", "text": "step 2: see (42 chars):" }
            ]
        });
        assert_eq!(
            extract_tool_text(&res),
            "step 1: navigated → https://example.com/\nstep 2: see (42 chars):"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn persistent_worker_serves_multiple_calls_tracks_port_and_recovers_errors() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("dst-mcp-lane-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-bladebro");
        std::fs::write(
            &script,
            r#"#!/usr/bin/env python3
import json, sys

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        resp = {"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": "2024-11-05", "capabilities": {}}}
    elif method == "tools/call":
        name = msg["params"]["name"]
        args = msg["params"]["arguments"]
        if name == "act":
            sys.stderr.write("[bladebro] launching Chrome from /usr/bin/chrome on port 43210 (headful)\n")
            sys.stderr.flush()
            resp = {"jsonrpc": "2.0", "id": mid, "result": {"content": [{"type": "text", "text": "navigated → " + args.get("url", "")}]}}
        elif name == "run":
            steps = args.get("steps", [])
            resp = {"jsonrpc": "2.0", "id": mid, "result": {"content": [{"type": "text", "text": f"ran {len(steps)} steps"}]}}
        elif name == "state" and args.get("op") == "fail":
            resp = {"jsonrpc": "2.0", "id": mid, "result": {"isError": True, "content": [{"type": "text", "text": "✗ error: bad op"}]}}
        else:
            resp = {"jsonrpc": "2.0", "id": mid, "result": {"content": [{"type": "text", "text": "tab0"}]}}
    else:
        resp = {"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "not found"}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#,
        )
        .unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();

        let mut worker = McpWorker::spawn(
            WorkerSpec {
                binary: &script,
                home: &dir,
                idle_secs: 300,
                proxy_server: "http://127.0.0.1:1",
                chrome_flags: "",
                locale: Some("en-US"),
                timezone: None,
                signature: "gen1:en-US:".into(),
                stop_stamp: String::new(),
                lane_id: 0,
            },
            Duration::from_secs(5),
        )
        .await
        .expect("spawn fake mcp worker");

        assert!(worker.is_alive());
        assert_eq!(worker.live_port(), None);

        let nav = worker
            .call_tool(
                "act",
                json!({"action": "navigate", "url": "https://example.test/", "slim": true}),
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert!(nav.contains("https://example.test/"));

        // Wait briefly for the stderr reader task to observe the port line.
        for _ in 0..20 {
            if worker.live_port() == Some(43210) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert_eq!(worker.live_port(), Some(43210));

        // Second call reuses the exact same live worker process.
        let run = worker
            .call_tool(
                "run",
                json!({"steps": [{"action": "reload"}, {"action": "see"}]}),
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_eq!(run, "ran 2 steps");

        // Tool-level isError propagates as Err without killing or tainting the worker.
        let err = worker
            .call_tool("state", json!({"op": "fail"}), Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(err.contains("bad op"), "{err}");
        assert!(worker.is_alive());
        assert!(worker.is_healthy());

        // Cancelling a call mid-flight (or timing out) leaves the worker unhealthy
        // so the lane tears it down instead of reading a stale response on reuse.
        worker.shutdown().await;

        let slow_script = dir.join("slow-bladebro");
        std::fs::write(
            &slow_script,
            r#"#!/usr/bin/env python3
import json, sys, time

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    mid = msg.get("id")
    if msg.get("method") == "initialize":
        resp = {"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": "2024-11-05", "capabilities": {}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    else:
        time.sleep(0.35)
        sys.exit(0)
"#,
        )
        .unwrap();
        let mut perms = std::fs::metadata(&slow_script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&slow_script, perms).unwrap();
        let mut slow_worker = McpWorker::spawn(
            WorkerSpec {
                binary: &slow_script,
                home: &dir,
                idle_secs: 300,
                proxy_server: "http://127.0.0.1:1",
                chrome_flags: "",
                locale: None,
                timezone: None,
                signature: "gen1::".into(),
                stop_stamp: String::new(),
                lane_id: 1,
            },
            Duration::from_secs(5),
        )
        .await
        .expect("spawn slow mcp worker");
        assert!(slow_worker.is_healthy());
        let cancelled = tokio::time::timeout(
            Duration::from_millis(50),
            slow_worker.call_tool("act", json!({"action": "navigate"}), Duration::from_secs(5)),
        )
        .await;
        assert!(
            cancelled.is_err(),
            "outer timeout should cancel in-flight rpc"
        );
        assert!(
            !slow_worker.is_healthy(),
            "cancelled mid-flight worker must be marked unhealthy for respawn"
        );
        slow_worker.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
