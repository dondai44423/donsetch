//! A passive DevTools sensor on a lane's own browser.
//!
//! A render is the only moment a site's own program runs, so it is the only
//! moment the requests that assembled the page exist on the wire. This attaches
//! to the lane's Chrome over its DevTools socket, turns on the Network domain and
//! listens: no Runtime, no Debugger, no injected script, nothing the page can
//! see. What comes back is the same wire transcript donsetch's own miner
//! consumes from its V8 lane, so a browser render can feed the same store.
//!
//! It is a sensor, not a driver: it never navigates, clicks or evaluates. If the
//! port cannot be found the capture is empty and the render is unaffected.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use donsetch_fetch::engine::TranscriptEntry;
use donsetch_fetch::state::StoredCookie;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

/// Bodies past this are not worth carrying: a contract needs the shape of the
/// array, and a 4 MB blob is a video manifest, not a page's content.
const BODY_MAX: usize = 4 * 1024 * 1024;
/// Requests kept per render (a busy app makes hundreds; the miner only needs the
/// ones whose data the document actually shows).
const ENTRY_MAX: usize = 240;
/// Maximum cookies read from CDP per render (matches `harvest::COOKIES_MAX`).
const COOKIES_MAX: usize = 96;
/// Bounded lifetime for harvested session cookies (`expires: -1` / missing) so
/// dead WAF clearance tokens never sit forever in persisted state.
pub(crate) const SESSION_COOKIE_TTL_SECS: i64 = 6 * 3600;
/// Upper bound on drain after `finish`: exits immediately once in-flight body
/// and cookie replies land (typically a few milliseconds).
const DRAIN: Duration = Duration::from_millis(250);

/// One Document navigation observed by the passive CDP Network sensor.
/// Used to verify that the final rendered URL genuinely descended from the
/// caller's requested URL rather than a concurrent process hijacking the tab (#493).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavEvent {
    pub url: String,
    pub redirect_from: Option<String>,
    pub initiator: String,
    pub frame_id: String,
}

/// What one capture produced.
#[derive(Debug, Default)]
pub struct Captured {
    pub entries: Vec<TranscriptEntry>,
    /// Cookies read directly via CDP `Network.getCookies` on the open socket
    /// (avoids spawning an extra `bladebro state cookies` subprocess).
    pub cookies: Vec<StoredCookie>,
    /// True when CDP answered `Network.getCookies` (even if the jar was empty).
    pub cookies_captured: bool,
    /// True when the warm lane's tab was parked back on `about:blank` after
    /// reading cookies, freeing the rendered page's DOM/JS/image heap while
    /// keeping Chrome warm and its profile/cookie jar intact.
    pub tab_parked: bool,
    /// Document navigations and redirect hops observed during this render.
    pub nav_events: Vec<NavEvent>,
    /// Why it is empty, when it is: an operator reads this instead of guessing.
    pub note: String,
}

/// The DevTools port of the Chrome serving `lane_home`, when it can be found.
///
/// Primary source (Linux, macOS, and Windows): `<lane_home>/logs/chrome-last-launch.log`,
/// where Bladebro redirects Chrome's `DevTools listening on ws://...:<port>/...` line on
/// every launch. Fallback on Linux/macOS: inspect process command lines for the lane's
/// unique user-data-dir and `--remote-debugging-port`.
pub async fn port(lane_home: &Path) -> Option<u16> {
    if let Some(port) = port_from_launch_log(&lane_home.join("logs").join("chrome-last-launch.log"))
    {
        return Some(port);
    }
    let needle = lane_home.join("profiles").to_string_lossy().into_owned();
    let lines: Vec<String> = match std::env::consts::OS {
        "linux" => {
            let mut found = Vec::new();
            let entries = std::fs::read_dir("/proc").ok()?;
            for entry in entries.flatten() {
                let name = entry.file_name();
                if !name.to_string_lossy().chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                if let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) {
                    found.push(String::from_utf8_lossy(&cmdline).replace('\0', " "));
                }
            }
            found
        }
        "macos" => {
            let out = tokio::process::Command::new("ps")
                .args(["-axww", "-o", "args="])
                .output()
                .await
                .ok()?;
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::to_string)
                .collect()
        }
        _ => return None,
    };
    // The browser and its children both name the lane's profile directory; only
    // the browser itself carries the port, so every match is considered.
    lines
        .iter()
        .filter(|line| line.contains(&needle))
        .find_map(|line| {
            line.split_whitespace()
                .find_map(|arg| {
                    arg.trim_matches('"')
                        .strip_prefix("--remote-debugging-port=")
                })
                .and_then(|port| port.trim_matches('"').parse().ok())
        })
}

/// Extract the newest DevTools port from Chrome's launch log (`DevTools listening on ws://...`).
/// Works identically across Linux, macOS, and Windows with no subprocess or procfs lookup.
fn port_from_launch_log(path: &Path) -> Option<u16> {
    let raw = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&raw);
    parse_launch_log_port(&text)
}

fn parse_launch_log_ws_url(text: &str) -> Option<String> {
    text.lines().rev().find_map(|line| {
        let (_, ws_url) = line.split_once("DevTools listening on ")?;
        let token = ws_url.split_whitespace().next()?;
        let parsed = url::Url::parse(token).ok()?;
        let host = parsed.host_str()?;
        let is_loopback = matches!(host, "127.0.0.1" | "::1" | "[::1]" | "localhost");
        (matches!(parsed.scheme(), "ws" | "wss") && is_loopback && parsed.port().is_some())
            .then(|| token.to_string())
    })
}

fn parse_launch_log_port(text: &str) -> Option<u16> {
    let ws = parse_launch_log_ws_url(text)?;
    url::Url::parse(&ws).ok()?.port()
}

/// Politely ask an idle lane's browser to exit via its loopback DevTools
/// browser WebSocket (`Browser.close`). Best-effort: used on Windows during
/// cross-process `stop` / `reset` so another process's idle lane releases its
/// profile files cleanly without OS process-kill calls.
pub(super) async fn close_lane_browser(lane_home: &Path) -> bool {
    let log = lane_home.join("logs").join("chrome-last-launch.log");
    let Ok(raw) = tokio::fs::read(&log).await else {
        return false;
    };
    let text = String::from_utf8_lossy(&raw);
    let Some(ws_url) = parse_launch_log_ws_url(&text) else {
        return false;
    };
    let Ok(Ok((mut ws, _))) = tokio::time::timeout(
        Duration::from_millis(400),
        tokio_tungstenite::connect_async(ws_url.as_str()),
    )
    .await
    else {
        return false;
    };
    let sent = tokio::time::timeout(
        Duration::from_millis(400),
        ws.send(Message::Text(
            json!({ "id": 1, "method": "Browser.close" })
                .to_string()
                .into(),
        )),
    )
    .await;
    let _ = tokio::time::timeout(Duration::from_millis(200), ws.close(None)).await;
    matches!(sent, Ok(Ok(())))
}

/// A live capture. Drop it without [`Sensor::finish`] and the task stops on its
/// own; finish requests cookies on the open socket, drains any in-flight JSON
/// replies, optionally parks the warm tab on `about:blank` to reclaim renderer
/// RAM, and hands back what was seen.
pub struct Sensor {
    stop: tokio::sync::oneshot::Sender<(Vec<String>, bool)>,
    task: tokio::task::JoinHandle<Captured>,
}

/// Upper bound on parking the warm tab to `about:blank` + GC (typically 10-25 ms).
const PARK_TIMEOUT: Duration = Duration::from_millis(180);

impl Sensor {
    /// Attach to the browser on `port` and start listening. The render's own
    /// command runs while this is attached.
    pub async fn attach(port: u16) -> Result<Self, String> {
        let socket = page_socket(port).await?;
        let (stop, mut stopped) = tokio::sync::oneshot::channel::<(Vec<String>, bool)>();
        let task = tokio::spawn(async move {
            let mut captured = Captured::default();
            let Ok(Ok((mut ws, _))) = tokio::time::timeout(
                Duration::from_secs(2),
                tokio_tungstenite::connect_async(socket.as_str()),
            )
            .await
            else {
                captured.note = "the lane's DevTools socket refused the sensor".into();
                return captured;
            };
            if !matches!(
                tokio::time::timeout(
                    Duration::from_secs(2),
                    ws.send(Message::Text(
                        json!({
                            "id": 0,
                            "method": "Network.enable",
                            "params": {
                                "maxTotalBufferSize": 12 * 1024 * 1024,
                                "maxResourceBufferSize": BODY_MAX,
                            }
                        })
                        .to_string()
                        .into(),
                    )),
                )
                .await,
                Ok(Ok(()))
            ) {
                captured.note = "the lane's DevTools socket closed on enable".into();
                return captured;
            }
            let mut wire = Wire::default();
            let mut draining: Option<tokio::time::Instant> = None;
            let mut cookie_req_id: Option<u64> = None;
            let mut should_park = false;
            loop {
                if draining.is_some() && wire.pending.is_empty() && cookie_req_id.is_none() {
                    break;
                }
                let (frame, stop_msg) = match draining {
                    None => {
                        tokio::select! {
                            frame = ws.next() => (frame, None),
                            res = &mut stopped => match res {
                                Ok(msg) => (None, Some(msg)),
                                // Caller dropped `Sensor` without `finish()` (early error):
                                // exit immediately without issuing CDP commands or draining.
                                Err(_) => break,
                            },
                        }
                    }
                    Some(until) => {
                        let left = until.saturating_duration_since(tokio::time::Instant::now());
                        if left.is_zero() {
                            break;
                        }
                        match tokio::time::timeout(left, ws.next()).await {
                            Ok(frame) => (frame, None),
                            Err(_) => break,
                        }
                    }
                };
                if let Some((cookie_urls, park_tab)) = stop_msg
                    && draining.is_none()
                {
                    should_park = park_tab;
                    // Ask for any JSON responses whose `loadingFinished` did not
                    // arrive before the render finished, plus the tab's cookies
                    // over this same already-open WebSocket (~2 ms vs spawning a
                    // separate `bladebro state cookies` subprocess).
                    for (id, request_id) in wire.flush_unrequested() {
                        let ask = json!({
                            "id": id,
                            "method": "Network.getResponseBody",
                            "params": { "requestId": request_id },
                        });
                        if ws
                            .send(Message::Text(ask.to_string().into()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    if !cookie_urls.is_empty() {
                        let id = wire.alloc_id();
                        let ask = json!({
                            "id": id,
                            "method": "Network.getCookies",
                            "params": { "urls": cookie_urls },
                        });
                        if ws.send(Message::Text(ask.to_string().into())).await.is_ok() {
                            cookie_req_id = Some(id);
                        }
                    }
                    draining = Some(tokio::time::Instant::now() + DRAIN);
                    continue;
                }
                let Some(Ok(message)) = frame else {
                    // Stream closed or errored: leave the loop instead of spinning.
                    break;
                };
                let Message::Text(text) = message else {
                    continue;
                };
                let Ok(event) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                if let Some(id) = event.get("id").and_then(Value::as_u64) {
                    if cookie_req_id == Some(id) {
                        cookie_req_id = None;
                        if let Some(list) = parse_cdp_cookies(&event) {
                            captured.cookies = list;
                            captured.cookies_captured = true;
                        }
                    } else {
                        wire.take_body(id, &event);
                    }
                    continue;
                }
                match event.get("method").and_then(Value::as_str) {
                    Some("Network.requestWillBeSent") => wire.request(&event),
                    Some("Network.responseReceived") => wire.note_json_response(&event),
                    Some("Network.loadingFinished") => {
                        if let Some((id, request_id)) = wire.on_loading_finished(&event) {
                            let ask = json!({
                                "id": id,
                                "method": "Network.getResponseBody",
                                "params": { "requestId": request_id },
                            });
                            let _ = ws.send(Message::Text(ask.to_string().into())).await;
                        }
                    }
                    Some("Network.loadingFailed") => wire.on_loading_failed(&event),
                    _ => {}
                }
            }
            // Drop Chrome's 12 MiB Network buffer before parking/closing.
            let dis_id = wire.alloc_id();
            let _ = tokio::time::timeout(
                Duration::from_millis(500),
                ws.send(Message::Text(
                    json!({ "id": dis_id, "method": "Network.disable" })
                        .to_string()
                        .into(),
                )),
            )
            .await;
            if should_park {
                captured.tab_parked = park_over_ws(&mut ws, || wire.alloc_id()).await;
            }
            captured.nav_events = std::mem::take(&mut wire.nav_events);
            captured.entries = wire.finish();
            captured.note = if captured.entries.is_empty() {
                "no JSON response was captured".into()
            } else {
                format!("{} responses captured", captured.entries.len())
            };
            let _ = tokio::time::timeout(Duration::from_millis(500), ws.close(None)).await;
            captured
        });
        Ok(Self { stop, task })
    }

    /// Stop listening, read cookies for `cookie_urls` on the open socket, and
    /// optionally park the warm tab on `about:blank` to reclaim renderer RAM
    /// without shutting down Chrome.
    pub async fn finish(self, cookie_urls: Vec<String>, park_tab: bool) -> Captured {
        let _ = self.stop.send((cookie_urls, park_tab));
        let mut task = self.task;
        match tokio::time::timeout(Duration::from_secs(3), &mut task).await {
            Ok(Ok(captured)) => captured,
            Ok(Err(error)) => Captured {
                entries: Vec::new(),
                cookies: Vec::new(),
                cookies_captured: false,
                tab_parked: false,
                nav_events: Vec::new(),
                note: format!("the sensor task ended: {error}"),
            },
            Err(_) => {
                task.abort();
                Captured {
                    entries: Vec::new(),
                    cookies: Vec::new(),
                    cookies_captured: false,
                    tab_parked: false,
                    nav_events: Vec::new(),
                    note: "the sensor timed out waiting on DevTools".into(),
                }
            }
        }
    }
}

/// Navigate an already-open page target to `about:blank`, reset navigation
/// history (evicting BFCache snapshots), trigger V8 GC, and send Chromium's
/// native critical memory-pressure notification so Blink image/font caches,
/// PartitionAlloc freelists, V8 old space, and idle spare renderers are
/// reclaimed immediately while the browser process, profile, cookies, and
/// stealth seal stay 100% warm.
async fn park_over_ws<S, F>(ws: &mut S, mut alloc_id: F) -> bool
where
    S: futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
    F: FnMut() -> u64,
{
    // Clear navigation history (evicting BFCache snapshots) while the rendered
    // page is still active, before navigating away to `about:blank`.
    let reset_id = alloc_id();
    let _ = ws
        .send(Message::Text(
            json!({
                "id": reset_id,
                "method": "Page.resetNavigationHistory",
            })
            .to_string()
            .into(),
        ))
        .await;
    let nav_id = alloc_id();
    let nav = json!({
        "id": nav_id,
        "method": "Page.navigate",
        "params": { "url": "about:blank" },
    });
    if ws
        .send(Message::Text(nav.to_string().into()))
        .await
        .is_err()
    {
        return false;
    }
    let gc_id = alloc_id();
    let _ = ws
        .send(Message::Text(
            json!({
                "id": gc_id,
                "method": "HeapProfiler.collectGarbage",
            })
            .to_string()
            .into(),
        ))
        .await;
    let purge_id = alloc_id();
    let _ = ws
        .send(Message::Text(
            json!({
                "id": purge_id,
                "method": "Memory.forciblyPurgeJavaScriptMemory",
            })
            .to_string()
            .into(),
        ))
        .await;
    let pressure_id = alloc_id();
    let _ = ws
        .send(Message::Text(
            json!({
                "id": pressure_id,
                "method": "Memory.simulatePressureNotification",
                "params": { "level": "critical" },
            })
            .to_string()
            .into(),
        ))
        .await;
    let deadline = tokio::time::Instant::now() + PARK_TIMEOUT;
    let mut parked = false;
    let mut pressure_done = false;
    while let Some(left) = deadline.checked_duration_since(tokio::time::Instant::now()) {
        match tokio::time::timeout(left, ws.next()).await {
            Ok(Some(Ok(Message::Text(text)))) => {
                if let Ok(val) = serde_json::from_str::<Value>(&text) {
                    let id = val.get("id").and_then(Value::as_u64);
                    if id == Some(nav_id) {
                        parked = val.get("error").is_none();
                    } else if id == Some(pressure_id) {
                        pressure_done = true;
                    }
                    if parked && pressure_done {
                        break;
                    }
                }
            }
            _ => break,
        }
    }
    parked
}

/// Standalone tab-park helper for lanes rendered without a CDP harvest sensor
/// (e.g. `browser.harvest = off`).
pub async fn park_lane_tab(lane_home: &Path) -> bool {
    let Some(port) = port(lane_home).await else {
        return false;
    };
    let Ok(socket) = page_socket(port).await else {
        return false;
    };
    let Ok(Ok((mut ws, _))) = tokio::time::timeout(
        Duration::from_millis(250),
        tokio_tungstenite::connect_async(socket.as_str()),
    )
    .await
    else {
        return false;
    };
    let mut next_id = 1u64;
    let parked = park_over_ws(&mut ws, || {
        let id = next_id;
        next_id += 1;
        id
    })
    .await;
    let _ = ws.close(None).await;
    parked
}

/// The page target's WebSocket URL on a DevTools port.
pub(super) async fn page_socket(port: u16) -> Result<String, String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let mut stream = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::net::TcpStream::connect(("127.0.0.1", port)),
    )
    .await
    .map_err(|_| format!("DevTools port {port} connect timed out"))?
    .map_err(|error| format!("no DevTools port {port}: {error}"))?;
    let request =
        format!("GET /json/list HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    tokio::time::timeout(Duration::from_secs(2), stream.write_all(request.as_bytes()))
        .await
        .map_err(|_| format!("DevTools port {port} request write timed out"))?
        .map_err(|error| format!("DevTools port {port} did not take a request: {error}"))?;
    // The endpoint ignores `Connection: close` and keeps the socket open, so the
    // reply is read by its own `Content-Length`, not by waiting for EOF.
    let mut raw = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            break;
        }
        match tokio::time::timeout(left, stream.read(&mut chunk)).await {
            Ok(Ok(0)) | Err(_) => break,
            Ok(Ok(read)) => {
                raw.extend_from_slice(&chunk[..read]);
                if let Some(body) = http_body(&raw) {
                    return targets(body);
                }
                if raw.len() > 1024 * 1024 {
                    break;
                }
            }
            Ok(Err(error)) => return Err(format!("DevTools port {port} closed: {error}")),
        }
    }
    match http_body(&raw) {
        Some(body) => targets(body),
        None => Err(format!(
            "DevTools port {port} answered {} bytes with no body",
            raw.len()
        )),
    }
}

/// The body of an HTTP/1.1 reply once all of it has arrived.
fn http_body(raw: &[u8]) -> Option<&[u8]> {
    let split = raw.windows(4).position(|window| window == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let body = &raw[split + 4..];
    let length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())?
        })
        .unwrap_or(body.len());
    (body.len() >= length).then(|| &body[..length])
}

/// The page target's socket out of a `/json/list` answer.
fn targets(body: &[u8]) -> Result<String, String> {
    let targets: Vec<Value> = serde_json::from_slice(body)
        .map_err(|error| format!("DevTools target list is not JSON: {error}"))?;
    targets
        .iter()
        .find(|target| target.get("type").and_then(Value::as_str) == Some("page"))
        .and_then(|target| target.get("webSocketDebuggerUrl"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "the lane's browser has no page target".to_string())
}

/// What the loop accumulates: the request of each id, and the answers read.
#[derive(Default)]
struct Wire {
    requests: HashMap<String, Value>,
    /// JSON 2xx responses seen in `Network.responseReceived`, waiting for
    /// `Network.loadingFinished` so `Network.getResponseBody` sees the full body.
    ready: HashMap<String, Request>,
    pending: HashMap<u64, Request>,
    answers: Vec<TranscriptEntry>,
    /// Document navigations & redirect hops recorded from `Network.requestWillBeSent`.
    nav_events: Vec<NavEvent>,
    next_id: u64,
}

struct Request {
    id: String,
    method: String,
    url: String,
    status: u16,
    headers: Vec<(String, String)>,
    body: Option<String>,
}

/// Resource types that never carry a page's structured API data: ignoring them
/// on `Network.requestWillBeSent` keeps Chrome's static assets out of the
/// request map so chatty pages never crowd out real JSON API calls.
fn skip_resource_type(kind: Option<&str>) -> bool {
    matches!(
        kind,
        Some(
            "Image"
                | "Stylesheet"
                | "Font"
                | "Media"
                | "Script"
                | "Ping"
                | "Beacon"
                | "WebSocket"
                | "Manifest"
                | "CSPViolationReport"
        )
    )
}

/// Third-party telemetry/ad/analytics endpoints that never hold page content
/// and would otherwise waste `Network.getResponseBody` IPC calls mid-render.
fn is_noise_url(url: &str) -> bool {
    let low = url.to_ascii_lowercase();
    const NOISE: &[&str] = &[
        "doubleclick.net",
        "googlesyndication.com",
        "google-analytics.com",
        "googletagmanager.com",
        "analytics.google.com",
        "segment.io",
        "segment.com",
        "datadoghq.com",
        "sentry.io",
        "facebook.com/tr",
        "connect.facebook.net",
        "bat.bing.com",
        "ads-twitter.com",
        "hotjar.com",
        "fullstory.com",
        "newrelic.com",
        "nr-data.net",
        "optimizely.com",
        "omtrdc.net",
        "demdex.net",
        "adnxs.com",
        "pubmatic.com",
        "rubiconproject.com",
        "criteo.com",
        "taboola.com",
        "outbrain.com",
        "clarity.ms",
        "amplitude.com",
    ];
    NOISE.iter().any(|needle| low.contains(needle))
}

impl Wire {
    fn request(&mut self, event: &Value) {
        let params = &event["params"];
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let resource_type = params.get("type").and_then(Value::as_str);
        if skip_resource_type(resource_type) {
            return;
        }
        let request = &params["request"];
        let url = request
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return;
        }
        if resource_type == Some("Document") && self.nav_events.len() < 64 {
            let redirect_from = params
                .get("redirectResponse")
                .and_then(|r| r.get("url"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let initiator = params
                .get("initiator")
                .and_then(|i| i.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("other")
                .to_string();
            let frame_id = params
                .get("frameId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            self.nav_events.push(NavEvent {
                url: url.to_string(),
                redirect_from,
                initiator,
                frame_id,
            });
        }
        if is_noise_url(url) {
            return;
        }
        // Bound the request map on chatty SPAs.
        if self.requests.len() >= ENTRY_MAX * 4 {
            return;
        }
        self.requests
            .insert(request_id.to_string(), request.clone());
    }

    /// Record a JSON 2xx response once headers arrive; body retrieval waits for
    /// `loadingFinished` so chunked/large bodies are complete when fetched.
    fn note_json_response(&mut self, event: &Value) {
        let params = &event["params"];
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        // Always drain `self.requests` on response so non-JSON entries never
        // accumulate and block later API calls on chatty pages.
        let request = self.requests.remove(request_id);
        let response = &params["response"];
        let status = response.get("status").and_then(Value::as_u64).unwrap_or(0) as u16;
        let mime = response
            .get("mimeType")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !(200..300).contains(&status) || !mime.to_ascii_lowercase().contains("json") {
            return;
        }
        if self.answers.len() + self.pending.len() + self.ready.len() >= ENTRY_MAX {
            return;
        }
        let request = request.unwrap_or_default();
        let url = request
            .get("url")
            .and_then(Value::as_str)
            .or_else(|| response.get("url").and_then(Value::as_str))
            .unwrap_or_default()
            .to_string();
        if is_noise_url(&url) {
            return;
        }
        self.ready.insert(
            request_id.to_string(),
            Request {
                id: request_id.to_string(),
                method: request
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or("GET")
                    .to_string(),
                url,
                status,
                headers: header_pairs(request.get("headers")),
                body: encoded_post_data(&request),
            },
        );
    }

    /// When a tracked JSON response finishes loading, issue `getResponseBody`
    /// (skipping tiny `< 64`-byte status pings that cannot hold mined items).
    fn on_loading_finished(&mut self, event: &Value) -> Option<(u64, String)> {
        let params = &event["params"];
        let request_id = params.get("requestId").and_then(Value::as_str)?;
        let req = self.ready.remove(request_id)?;
        if let Some(len) = params.get("encodedDataLength").and_then(Value::as_f64)
            && len > 0.0
            && len < 64.0
        {
            return None;
        }
        self.next_id += 1;
        let id = self.next_id;
        let rid = req.id.clone();
        self.pending.insert(id, req);
        Some((id, rid))
    }

    fn on_loading_failed(&mut self, event: &Value) {
        if let Some(request_id) = event["params"].get("requestId").and_then(Value::as_str) {
            self.ready.remove(request_id);
            self.requests.remove(request_id);
        }
    }

    /// At drain time, ask for any JSON responses that already received headers
    /// even if `loadingFinished` raced with shutdown.
    fn flush_unrequested(&mut self) -> Vec<(u64, String)> {
        let mut out = Vec::with_capacity(self.ready.len());
        for (_, req) in self.ready.drain() {
            self.next_id += 1;
            let id = self.next_id;
            let rid = req.id.clone();
            self.pending.insert(id, req);
            out.push((id, rid));
        }
        out
    }

    fn take_body(&mut self, id: u64, event: &Value) {
        let Some(request) = self.pending.remove(&id) else {
            return;
        };
        let Some(result) = event.get("result") else {
            return;
        };
        if result.get("base64Encoded").and_then(Value::as_bool) == Some(true) {
            return;
        }
        let Some(body) = result.get("body").and_then(Value::as_str) else {
            return;
        };
        if body.len() > BODY_MAX {
            return;
        }
        self.answers.push(TranscriptEntry {
            method: request.method,
            url: request.url,
            status: request.status,
            bytes: body.len(),
            kind: "xhr".to_string(),
            body: Some(body.to_string()),
            request_headers: request.headers,
            request_body: request.body,
        });
    }

    fn alloc_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn finish(self) -> Vec<TranscriptEntry> {
        self.answers
    }
}

/// Parse a CDP `Network.getCookies` response into `donsetch-fetch`'s cookie
/// shape, preserving real domain, path, expiry, secure, and httpOnly flags.
/// Drops already-expired cookies, bounds session cookies to `SESSION_COOKIE_TTL_SECS`,
/// and prioritizes clearance/security cookies before the `COOKIES_MAX` cap so
/// cookie-heavy sites never drop their WAF token past slot 96.
fn parse_cdp_cookies(event: &Value) -> Option<Vec<StoredCookie>> {
    let items = event.pointer("/result/cookies")?.as_array()?;
    let now = donsetch_fetch::state::now_unix();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(name) = item.get("name").and_then(Value::as_str) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let raw_expires = item
            .get("expires")
            .and_then(Value::as_f64)
            .filter(|&exp| exp > 0.0 && exp.is_finite())
            .map(|exp| exp as i64);
        if raw_expires.is_some_and(|exp| exp <= now) {
            continue;
        }
        let expires_unix =
            raw_expires.or_else(|| Some(now.saturating_add(SESSION_COOKIE_TTL_SECS)));
        let value = item
            .get("value")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let domain = item
            .get("domain")
            .and_then(Value::as_str)
            .map(str::to_string);
        let path = item
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| Some("/".to_string()));
        let secure = item.get("secure").and_then(Value::as_bool).unwrap_or(false);
        let http_only = item
            .get("httpOnly")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        out.push(StoredCookie {
            name: name.to_string(),
            value,
            domain,
            path,
            expires_unix,
            secure,
            http_only,
        });
    }
    prioritize_cookies(&mut out, COOKIES_MAX);
    Some(out)
}

/// Sort cookies so WAF clearance, CSRF, session, `HttpOnly`, and `Secure`
/// cookies always survive truncation on cookie-heavy sites (>96 cookies).
pub(crate) fn prioritize_cookies(cookies: &mut Vec<StoredCookie>, cap: usize) {
    if cookies.len() <= cap {
        return;
    }
    cookies.sort_by_key(|c| std::cmp::Reverse(cookie_priority(c)));
    cookies.truncate(cap);
}

fn cookie_priority(c: &StoredCookie) -> u8 {
    let low = c.name.to_ascii_lowercase();
    const CLEARANCE: &[&str] = &[
        "datadome",
        "cf_clearance",
        "__cf_bm",
        "cf_chl",
        "_abck",
        "bm_sz",
        "bm_s",
        "bm_sv",
        "ak_bmsc",
        "_px",
        "pxvid",
        "aws-waf",
        "kpsdk",
        "reese84",
        "incap_ses",
        "visid_incap",
        "nlbi_",
    ];
    if CLEARANCE.iter().any(|needle| low.contains(needle)) {
        return 4;
    }
    if low.contains("csrf")
        || low.contains("xsrf")
        || low.contains("session")
        || low.contains("token")
        || low.contains("auth")
    {
        return 3;
    }
    if c.http_only {
        return 2;
    }
    if c.secure { 1 } else { 0 }
}

/// Extract a CDP request's POST body and base64-encode it into the format
/// `donsetch_fetch::mine::template` expects (matching the V8 lane's `reqBody`).
/// Handles both inline `postData` and chunked `postDataEntries[].bytes`.
fn encoded_post_data(request: &Value) -> Option<String> {
    if let Some(post_data) = request.get("postData").and_then(Value::as_str) {
        if post_data.is_empty() || post_data.len() > BODY_MAX {
            return None;
        }
        return Some(donsetch_fetch::base64(post_data.as_bytes()));
    }
    let entries = request.get("postDataEntries").and_then(Value::as_array)?;
    let mut combined = Vec::new();
    for entry in entries {
        let Some(chunk) = entry.get("bytes").and_then(Value::as_str) else {
            continue;
        };
        let bytes = decode_base64_loose(chunk)?;
        if combined.len().saturating_add(bytes.len()) > BODY_MAX {
            return None;
        }
        combined.extend_from_slice(&bytes);
    }
    (!combined.is_empty()).then(|| donsetch_fetch::base64(&combined))
}

fn decode_base64_loose(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut chunk = 0u32;
    let mut bits = 0;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return None,
        } as u32;
        chunk = (chunk << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((chunk >> bits) as u8);
        }
    }
    Some(out)
}

/// CDP header objects are arrays of `{name, value}`; accept both shapes.
fn header_pairs(value: Option<&Value>) -> Vec<(String, String)> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| {
                Some((
                    item.get("name")?.as_str()?.to_string(),
                    item.get("value")?.as_str()?.to_string(),
                ))
            })
            .collect(),
        Some(Value::Object(map)) => map
            .iter()
            .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_string())))
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_port_is_read_out_of_a_command_line() {
        let line = "/usr/lib/chromium/chromium --ozone-platform=x11 \
                    --remote-debugging-port=43017 --user-data-dir=/l/profiles/s1";
        let port = line
            .split_whitespace()
            .find_map(|arg| arg.strip_prefix("--remote-debugging-port="))
            .and_then(|port| port.parse::<u16>().ok());
        assert_eq!(port, Some(43017));
    }

    #[test]
    fn a_child_process_names_the_profile_but_has_no_port() {
        // The zygote carries the same user-data-dir; taking the first match would
        // return nothing.
        let zygote = "/usr/lib/chromium/chromium --type=zygote --user-data-dir=/l/profiles/s1";
        assert!(
            zygote
                .split_whitespace()
                .find_map(|arg| arg.strip_prefix("--remote-debugging-port="))
                .is_none()
        );
    }

    #[test]
    fn a_quoted_argument_still_yields_its_port() {
        let line = "chrome \"--remote-debugging-port=43017\" --user-data-dir=\"/l/profiles/s1\"";
        let port = line
            .split_whitespace()
            .find_map(|arg| {
                arg.trim_matches('"')
                    .strip_prefix("--remote-debugging-port=")
            })
            .and_then(|port| port.trim_matches('"').parse::<u16>().ok());
        assert_eq!(port, Some(43017));
    }

    #[test]
    fn a_port_is_read_out_of_chrome_launch_log_across_all_platforms() {
        let log = "\r\nDevTools listening on ws://127.0.0.1:41001/devtools/browser/old-id\r\n\
                   [123:123] ERROR: some gl warning\r\n\
                   DevTools listening on ws://127.0.0.1:42961/devtools/browser/new-id\r\n";
        assert_eq!(parse_launch_log_port(log), Some(42961));
        let ipv6 = "DevTools listening on ws://[::1]:55123/devtools/browser/v6\n";
        assert_eq!(parse_launch_log_port(ipv6), Some(55123));
        assert_eq!(parse_launch_log_port("no devtools line here\n"), None);
    }

    #[test]
    fn a_json_answer_becomes_one_transcript_entry() {
        let mut wire = Wire::default();
        wire.request(&json!({
            "params": {
                "requestId": "7",
                "request": {
                    "method": "POST",
                    "url": "https://a.test/api/search",
                    "headers": { "x-app": "1", "content-type": "application/json" },
                    "postData": "{\"q\":\"mug\"}"
                }
            }
        }));
        wire.note_json_response(&json!({
            "params": {
                "requestId": "7",
                "response": { "status": 201, "mimeType": "application/json" }
            }
        }));
        let (id, request_id) = wire
            .on_loading_finished(&json!({ "params": { "requestId": "7" } }))
            .unwrap();
        assert_eq!(request_id, "7");
        wire.take_body(
            id,
            &json!({ "result": { "body": "{\"items\":[1,2]}", "base64Encoded": false } }),
        );
        let entries = wire.finish();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].method, "POST");
        assert_eq!(
            entries[0].request_body.as_deref(),
            Some(donsetch_fetch::base64(b"{\"q\":\"mug\"}").as_str())
        );
        assert_eq!(entries[0].status, 201);
    }

    #[test]
    fn a_challenge_or_a_binary_body_is_not_a_contract_source() {
        let mut wire = Wire::default();
        wire.request(
            &json!({"params": {"requestId": "1", "request": {"url": "https://a.test/x"}}}),
        );
        wire.note_json_response(&json!({
            "params": { "requestId": "1", "response": { "status": 403, "mimeType": "application/json" } }
        }));
        assert!(
            wire.on_loading_finished(&json!({ "params": { "requestId": "1" } }))
                .is_none()
        );
        wire.note_json_response(&json!({
            "params": { "requestId": "1", "response": { "status": 200, "mimeType": "text/html" } }
        }));
        assert!(
            wire.on_loading_finished(&json!({ "params": { "requestId": "1" } }))
                .is_none()
        );
    }

    #[test]
    fn cdp_cookies_preserve_domain_path_expiry_and_flags() {
        let event = json!({
            "id": 42,
            "result": {
                "cookies": [
                    {
                        "name": "cf_clearance",
                        "value": "tok=123",
                        "domain": ".example.com",
                        "path": "/",
                        "expires": 1893456000.0,
                        "httpOnly": true,
                        "secure": true
                    },
                    {
                        "name": "session",
                        "value": "abc",
                        "domain": "example.com",
                        "expires": -1.0,
                        "httpOnly": false,
                        "secure": false
                    }
                ]
            }
        });
        let cookies = parse_cdp_cookies(&event).unwrap();
        assert_eq!(cookies.len(), 2);
        assert_eq!(cookies[0].name, "cf_clearance");
        assert_eq!(cookies[0].value, "tok=123");
        assert_eq!(cookies[0].domain.as_deref(), Some(".example.com"));
        assert_eq!(cookies[0].expires_unix, Some(1_893_456_000));
        assert!(cookies[0].http_only);
        assert!(cookies[0].secure);
        // Session cookies receive a bounded TTL so stale WAF tokens expire cleanly.
        let now = donsetch_fetch::state::now_unix();
        let sess_exp = cookies[1]
            .expires_unix
            .expect("session cookie gets bounded TTL");
        assert!(sess_exp > now && sess_exp <= now + SESSION_COOKIE_TTL_SECS + 5);
        assert!(!cookies[1].http_only);
    }

    #[test]
    fn static_assets_noise_hosts_and_non_json_responses_never_bloat_wire() {
        let mut wire = Wire::default();
        // Static assets skipped up front.
        wire.request(&json!({
            "params": { "requestId": "img1", "type": "Image", "request": { "url": "https://a.test/pic.png" } }
        }));
        // Telemetry JSON skipped up front.
        wire.request(&json!({
            "params": { "requestId": "ga1", "type": "Fetch", "request": { "url": "https://www.google-analytics.com/g/collect" } }
        }));
        // HTML document entered, then drained on non-JSON response (no map leak).
        wire.request(&json!({
            "params": { "requestId": "doc1", "type": "Document", "request": { "url": "https://a.test/" } }
        }));
        assert_eq!(wire.requests.len(), 1);
        wire.note_json_response(&json!({
            "params": { "requestId": "doc1", "response": { "status": 200, "mimeType": "text/html" } }
        }));
        assert!(
            wire.requests.is_empty(),
            "non-JSON response must drain requests map"
        );

        // Tiny < 64-byte JSON ping skipped on loadingFinished.
        wire.request(&json!({
            "params": { "requestId": "ping1", "type": "XHR", "request": { "url": "https://a.test/api/ok" } }
        }));
        wire.note_json_response(&json!({
            "params": { "requestId": "ping1", "response": { "status": 200, "mimeType": "application/json" } }
        }));
        assert!(
            wire.on_loading_finished(
                &json!({ "params": { "requestId": "ping1", "encodedDataLength": 12.0 } })
            )
            .is_none()
        );
    }

    #[test]
    fn post_graphql_from_cdp_mines_and_materializes_sibling_post_body() {
        let mut wire = Wire::default();
        let graphql_req = r#"{"operationName":"Catalog","variables":{"slug":"ceramic-mugs"}}"#;
        wire.request(&json!({
            "params": {
                "requestId": "gql1",
                "type": "Fetch",
                "request": {
                    "method": "POST",
                    "url": "https://shop.test/graphql",
                    "headers": { "content-type": "application/json", "x-app": "web" },
                    "postData": graphql_req
                }
            }
        }));
        wire.note_json_response(&json!({
            "params": {
                "requestId": "gql1",
                "response": { "status": 200, "mimeType": "application/json" }
            }
        }));
        let (id, _) = wire
            .on_loading_finished(
                &json!({ "params": { "requestId": "gql1", "encodedDataLength": 512.0 } }),
            )
            .unwrap();
        let resp_body = r#"{"data":{"products":[
            {"name":"Blue Ceramic Mug","url":"https://shop.test/p/1"},
            {"name":"Green Ceramic Mug","url":"https://shop.test/p/2"}
        ]}}"#;
        wire.take_body(
            id,
            &json!({ "result": { "body": resp_body, "base64Encoded": false } }),
        );
        let entries = wire.finish();
        let html = "<html><body><ul>\
            <li><a href=\"https://shop.test/p/1\">Blue Ceramic Mug</a></li>\
            <li><a href=\"https://shop.test/p/2\">Green Ceramic Mug</a></li>\
        </ul></body></html>";
        let contract = donsetch_fetch::mine::mine(
            html,
            "https://shop.test/c/ceramic-mugs",
            "chrome-local",
            &entries,
        )
        .expect("POST GraphQL contract must mine from CDP transcript");
        let (_, _, sibling_body) = contract
            .materialize(
                "https://shop.test/c/espresso-cups",
                "https://shop.test/c/espresso-cups",
            )
            .expect("sibling URL materializes");
        let body_str = String::from_utf8(sibling_body.expect("POST body preserved")).unwrap();
        assert!(
            body_str.contains("espresso-cups"),
            "POST body must parameterize sibling slug, got: {body_str}"
        );
        assert!(
            !body_str.contains("ceramic-mugs"),
            "old slug must be replaced, got: {body_str}"
        );
    }

    #[test]
    fn cookie_priority_preserves_waf_clearance_tokens_past_ninety_six_cap() {
        let now = donsetch_fetch::state::now_unix() as f64;
        let mut raw_cookies = Vec::new();
        for i in 0..115 {
            raw_cookies.push(json!({
                "name": format!("_track_{i}"),
                "value": "junk",
                "domain": ".shop.test",
                "expires": now + 3600.0,
                "httpOnly": false,
                "secure": false
            }));
        }
        // Expired cookie must be dropped completely.
        raw_cookies.push(json!({
            "name": "expired_old",
            "value": "dead",
            "domain": ".shop.test",
            "expires": 1000.0,
            "httpOnly": true,
            "secure": true
        }));
        // Critical clearance cookies appended past slot 115 must survive truncation to 96!
        for name in ["datadome", "cf_clearance", "_abck", "csrf_token"] {
            raw_cookies.push(json!({
                "name": name,
                "value": "tok",
                "domain": ".shop.test",
                "expires": -1.0,
                "httpOnly": true,
                "secure": true
            }));
        }
        let parsed = parse_cdp_cookies(&json!({ "result": { "cookies": raw_cookies } })).unwrap();
        assert_eq!(parsed.len(), COOKIES_MAX);
        for critical in ["datadome", "cf_clearance", "_abck", "csrf_token"] {
            assert!(
                parsed.iter().any(|c| c.name == critical),
                "missing critical cookie {critical}"
            );
        }
        assert!(
            !parsed.iter().any(|c| c.name == "expired_old"),
            "already-expired cookie must be filtered out"
        );
    }

    #[test]
    fn wire_records_document_navigations_and_redirects_for_ownership_checks() {
        let mut wire = Wire::default();
        wire.request(&json!({
            "params": {
                "requestId": "1",
                "type": "Document",
                "frameId": "MAIN",
                "initiator": { "type": "other" },
                "request": { "url": "https://material.angular.io/components" }
            }
        }));
        wire.request(&json!({
            "params": {
                "requestId": "1",
                "type": "Document",
                "frameId": "MAIN",
                "initiator": { "type": "other" },
                "redirectResponse": { "url": "https://material.angular.io/components", "status": 301 },
                "request": { "url": "https://material.angular.dev/components" }
            }
        }));
        // Non-Document requests are ignored by nav_events.
        wire.request(&json!({
            "params": {
                "requestId": "2",
                "type": "XHR",
                "frameId": "MAIN",
                "initiator": { "type": "script" },
                "request": { "url": "https://material.angular.dev/api/data.json" }
            }
        }));
        assert_eq!(wire.nav_events.len(), 2);
        assert_eq!(
            wire.nav_events[0].url,
            "https://material.angular.io/components"
        );
        assert_eq!(wire.nav_events[0].redirect_from, None);
        assert_eq!(
            wire.nav_events[1].url,
            "https://material.angular.dev/components"
        );
        assert_eq!(
            wire.nav_events[1].redirect_from.as_deref(),
            Some("https://material.angular.io/components")
        );
    }
}
