//! HTTP transport for the MCP server.
//!
//! POST /mcp speaks JSON-RPC 2.0 exactly like stdio: every request is
//! dispatched through the same daemon handler, so initialize
//! negotiation, tools/list and full tool calls behave identically on
//! both transports. GET /health is a liveness probe for orchestrators
//! and load balancers.
//!
//! GET /mcp opens the server-initiated SSE stream that streamable-HTTP
//! clients expect after initialize (OpenCode among them fails the whole
//! connection on a bare 405 here). DonSeTch never pushes unsolicited
//! messages : no server tools, no sampling requests : so the stream
//! carries keep-alive comments only. It ends just inside SESSION_TTL,
//! or as soon as the server starts to stop; clients reconnect per SSE
//! convention, and each reconnect refreshes the session's idle timer.
//! DELETE /mcp terminates a session per the spec.
//!
//! Sessions: the server assigns an `Mcp-Session-Id` response header on
//! `initialize`. Clients that echo it back get a dedicated cancellation
//! registry, so a `notifications/cancelled` posted while a tool call is
//! in flight reaches it (mirroring stdio's shared registry). Clients
//! that ignore sessions : curl, simple integrators : share one default
//! registry; cancellation still works, they just share a request-id
//! namespace with other session-less clients. Unknown or expired
//! session ids get a 404, per the MCP streamable-HTTP convention.
//!
//! Hardening: optional bearer auth via `DONSETCH_HTTP_TOKEN`, a
//! configurable per-request timeout via `DONSETCH_HTTP_TIMEOUT_SECS`
//! (default 300), and JSON-RPC error envelopes for malformed bodies.
//!
//! Stopping: the first SIGTERM or SIGINT stops accepting connections,
//! ends the open GET streams and waits for the POST requests in flight
//! to be answered, then shuts the daemon down. A second signal stops
//! the wait and shuts the daemon down without those answers.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, StatusCode, header::AUTHORIZATION},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use futures_util::Stream;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tower_http::{
    cors::{Any, CorsLayer},
    trace::TraceLayer,
};

use crate::mcp::server::{CancelMap, Daemon, cancel_key, handle};

/// Idle sessions are dropped after this long, so cancelled-tool
/// registries cannot leak forever for clients that vanish mid-call.
const SESSION_TTL: Duration = Duration::from_secs(30 * 60);
/// Upper bound on tracked sessions; the oldest are evicted beyond it.
const MAX_SESSIONS: usize = 1024;
/// The GET /mcp SSE stream closes itself after this long (just inside
/// SESSION_TTL), unless the server stops first: a closed stream is a
/// routine reconnect for SSE clients : one that usefully refreshes the
/// session idle timer.
const SSE_MAX_LIFETIME: Duration = Duration::from_secs(25 * 60);

struct Session {
    cancels: CancelMap,
    /// Issue #27 compat mode for this session: set by the session's
    /// `initialize` handshake, read by every tool call it makes.
    mode: Arc<crate::mcp::compat::ModeCell>,
    last_seen: Instant,
}

/// Session-id → cancellation-registry table with idle-TTL GC and a
/// bounded size. Split out of the server state so the registry logic
/// can be tested without constructing a Daemon.
struct SessionTable {
    sessions: Mutex<HashMap<String, Session>>,
}

/// Shared HTTP server state.
#[derive(Clone)]
struct HttpState {
    daemon: Arc<Daemon>,
    sessions: Arc<SessionTable>,
    /// When set, requests must carry `Authorization: Bearer <token>`.
    auth_token: Option<String>,
    timeout: Duration,
    cors_enabled: bool,
    bound: Bound,
    /// Turns true once the server starts to stop; GET streams end on it.
    stopping: watch::Receiver<bool>,
}

/// Run the HTTP MCP server until SIGTERM/SIGINT.
pub async fn run(host: String, port: u16) -> Result<(), Box<dyn std::error::Error>> {
    let t = crate::config::cfg().transport.clone();
    let auth_token = crate::config::configured_http_token(&t.token).map(str::to_owned);
    let auth_enabled = auth_token.is_some();
    let timeout = Duration::from_secs(t.timeout_secs);

    // CORS is off by default: MCP clients are processes, not browsers,
    // and a permissive layer would let any webpage open in a local
    // browser POST to a localhost instance and read the responses.
    // Browser-based clients can opt in with [transport] cors = true.
    let cors_enabled = t.cors;
    validate_http_config(cors_enabled, auth_enabled)?;

    // Configuration must fail before daemon construction starts background
    // work or touches persistent state.
    let daemon = Arc::new(Daemon::new().await.map_err(|e| e.to_string())?);
    daemon.start_prober();

    let listener = tokio::net::TcpListener::bind((host.as_str(), port)).await?;
    let bound_port = listener.local_addr()?.port();

    let (stop_streams, stopping) = watch::channel(false);
    let state = HttpState {
        daemon: Arc::clone(&daemon),
        sessions: Arc::new(SessionTable {
            sessions: Mutex::new(HashMap::new()),
        }),
        auth_token,
        timeout,
        cors_enabled,
        bound: Bound::new(&host, bound_port),
        stopping,
    };

    let app = Router::new()
        .route("/health", get(health_handler))
        .route(
            "/mcp",
            post(mcp_handler).get(sse_handler).delete(delete_handler),
        )
        .layer(TraceLayer::new_for_http());
    let app = if cors_enabled {
        app.layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any)
                .expose_headers([axum::http::header::HeaderName::from_static(
                    "mcp-session-id",
                )]),
        )
    } else {
        app
    };
    let app = app.with_state(state);

    if auth_enabled {
        crate::diag!(
            "[mcp] HTTP server listening on http://{host}:{bound_port} (bearer auth enabled)"
        );
    } else {
        crate::diag!("[mcp] HTTP server listening on http://{host}:{bound_port}");
    }

    let signals = stop_signals();
    let mut first = signals.clone();
    let drain = axum::serve(listener, app).with_graceful_shutdown(async move {
        signals_reach(&mut first, 1).await;
        crate::diag!(
            "[mcp] shutdown signal received; draining in-flight requests \
             (a second signal stops waiting)"
        );
        // The drain waits for every open connection, a GET stream's
        // too, and a stream carries nothing: end them, so the drain
        // waits for the tool calls.
        stop_streams.send_replace(true);
    });
    let mut second = signals;
    tokio::select! {
        served = drain.into_future() => {
            served?;
            crate::diag!("[mcp] draining complete, shutting daemon down");
        }
        () = signals_reach(&mut second, 2) => {
            crate::diag!(
                "[mcp] second signal received; shutting daemon down \
                 without the requests still in flight"
            );
        }
    }

    // Stop the daemon so no orphan browsers survive.
    daemon.shutdown().await;
    Ok(())
}

/// The stop signals delivered, counted for the life of the runtime. On
/// Unix: SIGTERM and SIGINT, counted from this call on. Off Unix:
/// Ctrl-C, counted from the spawned task's first run through a listener
/// made anew on each pass, so a press between two passes is not counted.
fn stop_signals() -> watch::Receiver<u32> {
    let (count, counted) = watch::channel(0u32);
    // Registered here, not in the task, so a signal that lands before
    // the task first runs is counted too.
    #[cfg(unix)]
    let (mut term, mut int) = {
        use tokio::signal::unix::{SignalKind, signal};
        (
            signal(SignalKind::terminate()).ok(),
            signal(SignalKind::interrupt()).ok(),
        )
    };
    tokio::spawn(async move {
        loop {
            #[cfg(unix)]
            tokio::select! {
                () = next_signal(&mut term) => {}
                () = next_signal(&mut int) => {}
            }
            #[cfg(not(unix))]
            if tokio::signal::ctrl_c().await.is_err() {
                std::future::pending::<()>().await;
            }
            count.send_modify(|n| *n += 1);
        }
    });
    counted
}

/// The next delivery of `sig`; pending forever when it could not be
/// registered or its driver is gone.
#[cfg(unix)]
async fn next_signal(sig: &mut Option<tokio::signal::unix::Signal>) {
    if let Some(sig) = sig
        && sig.recv().await.is_some()
    {
        return;
    }
    std::future::pending().await
}

/// Resolves once `signals` has counted `n`; pending forever if the
/// counter is gone.
async fn signals_reach(signals: &mut watch::Receiver<u32>, n: u32) {
    if signals.wait_for(|&seen| seen >= n).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Liveness probe for orchestrators and load balancers.
async fn health_handler() -> impl IntoResponse {
    Json(json!({ "status": "ok", "transport": "http" }))
}

/// Refuse the classic "localhost server + permissive CORS = drive-by"
/// footgun: `DONSETCH_HTTP_CORS` and `DONSETCH_HTTP_TOKEN` are
/// independently optional, so nothing stopped a user from enabling
/// permissive CORS (any origin) while leaving auth off. With that
/// combination, any webpage open in the same local browser could
/// POST arbitrary MCP tool calls (fetch, search, crawl, screenshot) to
/// this server with no authentication. Fail closed instead of just
/// warning: a startup error is impossible to miss, unlike an
/// crate::diag! in a background daemon's log.
fn validate_http_config(cors_enabled: bool, auth_enabled: bool) -> Result<(), String> {
    if cors_enabled && !auth_enabled {
        return Err(
            "DONSETCH_HTTP_CORS is enabled without DONSETCH_HTTP_TOKEN: any \
             webpage open in a local browser could drive this MCP server \
             with no authentication. Set DONSETCH_HTTP_TOKEN to a random \
             secret before enabling CORS, or leave DONSETCH_HTTP_CORS unset \
             if you don't need browser-based clients."
                .into(),
        );
    }
    Ok(())
}

/// Where the server listens, as the request checks need it.
#[derive(Clone, Debug)]
struct Bound {
    loopback: bool,
    port: u16,
}

impl Bound {
    fn new(host: &str, port: u16) -> Self {
        Self {
            loopback: is_loopback_name(host),
            port,
        }
    }
}

/// True for the names a loopback server answers to: `localhost`,
/// `127.0.0.1` (any 127/8 literal), `::1`, with or without brackets.
fn is_loopback_name(host: &str) -> bool {
    let h = host.trim().trim_start_matches('[').trim_end_matches(']');
    if h.eq_ignore_ascii_case("localhost") || h == "::1" {
        return true;
    }
    h.parse::<std::net::Ipv4Addr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
        || h.parse::<std::net::Ipv6Addr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false)
}

/// Splits `host[:port]` as it appears in a Host header or an Origin
/// authority, bracketed IPv6 included. `None` when the port is not a
/// number.
fn split_host_port(authority: &str) -> Option<(&str, Option<u16>)> {
    let a = authority.trim();
    if let Some(rest) = a.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        return match &rest[end + 1..] {
            "" => Some((host, None)),
            p => Some((host, Some(p.strip_prefix(':')?.parse().ok()?))),
        };
    }
    match a.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => Some((host, Some(port.parse().ok()?))),
        _ => Some((a, None)),
    }
}

/// The request checks that run before auth on every /mcp route.
///
/// - `Origin`: a browser sets it on every cross-site request, a
///   native MCP client never does. With CORS off (auth may be off
///   too) only a loopback page is admitted; CORS mode, which
///   `validate_http_config` allows only with auth, admits any.
/// - `Host`: a server bound to loopback answers only to loopback
///   names on its own port, so a page whose name resolves to
///   127.0.0.1 (DNS rebinding) is refused; a request without a Host
///   header is not a browser's; a server the operator bound to a
///   reachable address answers to any name.
///
/// `Err` carries the word for the refusal.
fn request_allowed(
    headers: &HeaderMap,
    cors_enabled: bool,
    bound: &Bound,
) -> Result<(), &'static str> {
    for origin in headers.get_all("origin") {
        let origin = origin.to_str().unwrap_or("");
        let loopback_origin = origin
            .split_once("://")
            .filter(|(scheme, _)| {
                scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
            })
            .and_then(|(_, rest)| split_host_port(rest))
            .is_some_and(|(host, _)| is_loopback_name(host));
        if !cors_enabled && !loopback_origin {
            return Err("origin not allowed");
        }
    }
    // A browser always sends Host and a rebound name needs one, so
    // only a Host that is present and foreign is refused.
    if bound.loopback {
        let mut seen_host = false;
        for raw in headers.get_all("host") {
            if seen_host {
                return Err("host not allowed");
            }
            seen_host = true;
            let Some((host, port)) = raw.to_str().ok().and_then(split_host_port) else {
                return Err("host not allowed");
            };
            if !is_loopback_name(host) || port.is_some_and(|p| p != bound.port) {
                return Err("host not allowed");
            }
        }
    }
    Ok(())
}

/// Consumes a tool call's progress lines for the life of the call.
///
/// The HTTP transport has nowhere to deliver progress (a POST gets
/// one response), but the tool's forwarder still sends every line
/// into the bounded channel and `handle` awaits that forwarder after
/// the tool returns. Without a reader, the 257th line blocked the
/// forwarder, the await never finished, and a call that had
/// completed timed out. Drained here from the start instead.
fn spawn_progress_sink(mut rx: mpsc::Receiver<String>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move { while rx.recv().await.is_some() {} })
}

/// Bearer-auth check shared by every /mcp method (health stays open).
fn authorized(state: &HttpState, headers: &HeaderMap) -> bool {
    token_ok(state.auth_token.as_deref(), headers)
}

/// Pure form of the bearer check so tests don't need server state.
fn token_ok(expected: Option<&str>, headers: &HeaderMap) -> bool {
    let Some(expected) = expected else {
        return true; // no token configured: auth is off
    };
    match headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    {
        Some(presented) => constant_time_eq(presented.as_bytes(), expected.as_bytes()),
        None => false,
    }
}

/// Constant-time equality (XOR fold, no early exit on the bytes). The
/// length check up front is deliberate: token length is not a secret
/// worth protecting, and folding equal-length buffers without a
/// byte-wise early exit removes the timing oracle on the token itself.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A stream that stays silent and ends after `max`, or once `stopping`
/// is true (at once if it already is). While silent, the SSE body emits
/// keep-alive comments; ending triggers the client's routine reconnect.
fn silent_stream(
    max: Duration,
    stopping: watch::Receiver<bool>,
) -> impl Stream<Item = Result<Event, Infallible>> {
    futures_util::stream::unfold(stopping, move |mut stopping| async move {
        tokio::select! {
            () = tokio::time::sleep(max) => {}
            // Err: the sender went with the server, so it is stopping too.
            _ = stopping.wait_for(|&stop| stop) => {}
        }
        None
    })
}

/// Server-initiated stream half of the streamable-HTTP transport.
///
/// DonSeTch has nothing server-initiated to say, so this exists purely
/// so clients that open the stream after initialize (per spec they MAY)
/// get a live SSE connection instead of a 405 that some clients :
/// OpenCode notably : treat as fatal. See the module docs for the
/// lifetime/reconnect reasoning.
async fn sse_handler(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if request_allowed(&headers, state.cors_enabled, &state.bound).is_err() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    // Unknown or expired session ids get a 404, per the same convention
    // as POST. No header (curl, plain probes) opens an anonymous stream.
    if let Some(sid) = headers.get("mcp-session-id").and_then(|v| v.to_str().ok())
        && !sid.is_empty()
        && state.sessions.registry(sid).is_none()
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    Sse::new(silent_stream(SSE_MAX_LIFETIME, state.stopping.clone()))
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keep-alive"),
        )
        .into_response()
}

/// Session termination: drop the cancellation registry so a vanished
/// client's entry cannot linger until the idle TTL collects it.
async fn delete_handler(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if request_allowed(&headers, state.cors_enabled, &state.bound).is_err() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !authorized(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let status = match headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
    {
        Some(sid) => {
            let removed = state.sessions.remove(sid);
            if removed {
                StatusCode::NO_CONTENT
            } else {
                StatusCode::NOT_FOUND
            }
        }
        None => StatusCode::NO_CONTENT, // nothing to terminate
    };
    status.into_response()
}

fn rpc_error(status: StatusCode, code: i32, message: &str) -> Response {
    (
        status,
        Json(json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": { "code": code, "message": message }
        })),
    )
        .into_response()
}

/// Generate an opaque, unguessable session id: 16 base62 chars (~95
/// bits) from the same entropy pool as handle IDs. Sequential or
/// timestamp-derived ids would let a client guess other sessions' ids;
/// the id is not itself an auth token, but unpredictability costs
/// nothing and removes the question.
fn new_session_id() -> String {
    crate::handles::random_base62(16)
}

impl SessionTable {
    /// Registry for an existing session id, or None if unknown.
    fn registry(&self, id: &str) -> Option<CancelMap> {
        self.session_handles(id).map(|(c, _)| c)
    }

    /// Cancels + mode cell for an existing session, refreshing idle.
    fn session_handles(&self, id: &str) -> Option<(CancelMap, Arc<crate::mcp::compat::ModeCell>)> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.gc_locked(&mut sessions);
        let s = sessions.get_mut(id)?;
        s.last_seen = Instant::now();
        Some((Arc::clone(&s.cancels), Arc::clone(&s.mode)))
    }

    /// Registry + mode cell for `id`, creating it on first use. The
    /// empty id is the shared default registry for session-less
    /// clients; it is never a candidate for MAX_SESSIONS eviction.
    fn registry_or_create(&self, id: &str) -> (CancelMap, Arc<crate::mcp::compat::ModeCell>) {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.gc_locked(&mut sessions);
        if let Some(s) = sessions.get_mut(id) {
            s.last_seen = Instant::now();
            return (Arc::clone(&s.cancels), Arc::clone(&s.mode));
        }
        if sessions.len() >= MAX_SESSIONS && !id.is_empty() {
            // Evict the oldest session to bound memory.
            if let Some(oldest) = sessions
                .iter()
                .filter(|(k, _)| !k.is_empty())
                .min_by_key(|(_, s)| s.last_seen)
                .map(|(k, _)| k.clone())
            {
                sessions.remove(&oldest);
            }
        }
        let cancels: CancelMap = Arc::new(Mutex::new(HashMap::new()));
        let mode = Arc::new(crate::mcp::compat::ModeCell::new());
        sessions.insert(
            id.to_string(),
            Session {
                cancels: Arc::clone(&cancels),
                mode: Arc::clone(&mode),
                last_seen: Instant::now(),
            },
        );
        (cancels, mode)
    }

    /// Remove a session; true if it existed.
    fn remove(&self, id: &str) -> bool {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id)
            .is_some()
    }

    /// Drop sessions idle beyond TTL. Called with the lock held.
    fn gc_locked(&self, sessions: &mut HashMap<String, Session>) {
        self.gc_locked_with(sessions, SESSION_TTL);
    }

    /// TTL-parameterized form so tests can sweep with a tiny window
    /// (production TTLs are longer than a fresh host's uptime, which
    /// makes backdating an `Instant` by the real TTL unrepresentable).
    fn gc_locked_with(&self, sessions: &mut HashMap<String, Session>, ttl: Duration) {
        sessions.retain(|_, s| s.last_seen.elapsed() < ttl);
    }
}

impl HttpState {
    /// Registry + mode for session-less clients; created on first use.
    fn default_handles(&self) -> (CancelMap, Arc<crate::mcp::compat::ModeCell>) {
        self.sessions.registry_or_create("")
    }
}

async fn read_request(body: Body, deadline: Duration) -> Result<Bytes, StatusCode> {
    tokio::time::timeout(deadline, axum::body::to_bytes(body, 2 << 20))
        .await
        .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)
}

/// JSON-RPC request handler.
///
/// Accepts MCP JSON-RPC requests via POST and returns responses. Every
/// request is routed through the same daemon handler as stdio, so
/// initialize, ping, tools/list and tools/call (fetch, search, crawl)
/// all work identically on both transports. See the module docs for
/// the session and cancellation model.
async fn mcp_handler(State(state): State<HttpState>, headers: HeaderMap, body: Body) -> Response {
    // Origin and Host first: a browser page or a rebound name gets a
    // 403 before anything is parsed. Then the auth gate: applies to
    // /mcp only; /health stays open for probes.
    if let Err(why) = request_allowed(&headers, state.cors_enabled, &state.bound) {
        return rpc_error(StatusCode::FORBIDDEN, -32000, why);
    }
    if !authorized(&state, &headers) {
        return rpc_error(StatusCode::UNAUTHORIZED, -32000, "unauthorized");
    }

    // Body is a stream. Extracting Bytes in the signature would let unauthenticated
    // clients allocate and hold the full buffer before any of the checks above.
    static READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(16);
    let Ok(slot) = READS.try_acquire() else {
        return rpc_error(
            StatusCode::SERVICE_UNAVAILABLE,
            -32000,
            "request capacity reached",
        );
    };
    let body = match read_request(body, Duration::from_secs(10)).await {
        Ok(body) => body,
        Err(status) => return rpc_error(status, -32000, "could not read request body"),
    };
    // Parse before dispatch: malformed bodies get a JSON-RPC -32700
    // envelope instead of a bare transport-layer 400.
    let req: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return rpc_error(StatusCode::BAD_REQUEST, -32700, "Parse error"),
    };
    drop(body);
    drop(slot);
    let line = req.to_string();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let is_notification = req.get("id").is_none();
    let sid_header = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    // Cancellation notifications are handled inline : they must reach
    // the running tool NOW, not after a full dispatch round-trip.
    // Mirrors the stdio transport's inline handling.
    if is_notification && method == "notifications/cancelled" {
        let cancels = resolve_cancels(&state, sid_header.as_deref());
        if let Some(rid) = req.pointer("/params/requestId").and_then(cancel_key)
            && let Some(sender) = cancels
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&rid)
        {
            let _ = sender.send(true);
        }
        // 202 Accepted, not 204: the streamable-HTTP spec mandates 202
        // for notification-only POSTs.
        return StatusCode::ACCEPTED.into_response();
    }

    // Session resolution: header wins; unknown ids are expired per
    // streamable-HTTP convention. initialize without a header mints a
    // new session echoed back on the response. Each session carries
    // its own issue-#27 compat mode; session-less clients share the
    // default (env override still applies per call).
    let mut new_session: Option<String> = None;
    let (cancels, mode_cell) = match sid_header.as_deref() {
        Some(sid) if !sid.is_empty() => match state.sessions.session_handles(sid) {
            Some(h) => h,
            None => return rpc_error(StatusCode::NOT_FOUND, -32001, "session expired or unknown"),
        },
        _ => {
            if method == "initialize" {
                let sid = new_session_id();
                new_session = Some(sid.clone());
                state.sessions.registry_or_create(&sid)
            } else {
                state.default_handles()
            }
        }
    };

    // Progress notifications have no reader on a POST: a sink drains
    // them for the life of the call so the forwarder never blocks.
    let (progress_tx, progress_rx) = mpsc::channel::<String>(256);
    let _sink = spawn_progress_sink(progress_rx);

    let outcome = tokio::time::timeout(
        state.timeout,
        handle(&state.daemon, &line, &cancels, &progress_tx, &mode_cell),
    )
    .await;

    let mut response = match outcome {
        Err(_) => {
            // Dropping the handler cancels only its own registration.
            let id = req.get("id").cloned().unwrap_or(Value::Null);
            (
                StatusCode::GATEWAY_TIMEOUT,
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32603,
                        "message": format!("request timed out after {}s", state.timeout.as_secs())
                    }
                })),
            )
                .into_response()
        }
        Ok(Some(resp_line)) => {
            let resp: Value = serde_json::from_str(&resp_line).unwrap_or_else(|_| {
                json!({
                    "jsonrpc": "2.0", "id": null,
                    "error": { "code": -32603, "message": "internal error" }
                })
            });
            Json(resp).into_response()
        }
        Ok(None) => {
            // Notification: no body, 202 Accepted per the streamable-HTTP
            // spec (204 would also be "no content", but the spec names
            // 202 for notification-only POSTs). The progress sink has
            // been reading since before the call, so nothing waits here.
            StatusCode::ACCEPTED.into_response()
        }
    };

    if let Some(sid) = new_session
        && let Ok(hv) = sid.parse()
    {
        response.headers_mut().insert("mcp-session-id", hv);
    }
    response
}

/// Resolve the cancellation registry for a cancellation notification.
/// Unknown session ids fall back to the shared default registry: a
/// notification cannot carry a JSON-RPC error, so it is absorbed.
fn resolve_cancels(state: &HttpState, sid: Option<&str>) -> CancelMap {
    match sid {
        Some(s) if !s.is_empty() => state
            .sessions
            .registry(s)
            .unwrap_or_else(|| state.default_handles().0),
        _ => state.default_handles().0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[tokio::test]
    async fn admission_bounds_size_and_read_time() {
        let slow =
            Body::from_stream(futures_util::stream::pending::<Result<Bytes, std::io::Error>>());
        assert_eq!(
            read_request(slow, Duration::from_millis(5))
                .await
                .unwrap_err(),
            StatusCode::REQUEST_TIMEOUT
        );
        let budget = Duration::from_secs(1);
        assert_eq!(
            read_request(Body::from(vec![0; (2 << 20) + 1]), budget)
                .await
                .unwrap_err(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        assert_eq!(read_request(Body::from("{}"), budget).await.unwrap(), "{}");
    }

    fn headers_with_bearer(token: Option<&str>) -> HeaderMap {
        let mut h = HeaderMap::new();
        if let Some(t) = token {
            h.insert(
                AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {t}")).unwrap(),
            );
        }
        h
    }

    #[test]
    fn cors_without_auth_is_refused() {
        assert!(validate_http_config(true, false).is_err());
    }

    #[test]
    fn cors_with_auth_is_allowed() {
        assert!(validate_http_config(true, true).is_ok());
    }

    #[test]
    fn no_cors_is_always_allowed_regardless_of_auth() {
        assert!(validate_http_config(false, false).is_ok());
        assert!(validate_http_config(false, true).is_ok());
    }

    // Browser pages are the one client class the server never asked
    // for: with auth off (the default) a page in a local browser can
    // POST a JSON-RPC body as a "simple request" that no CORS
    // preflight stops, and with DNS rebinding it reads the answer.
    // Native clients send no Origin and pass; a loopback page passes;
    // CORS mode (auth required) admits any origin on purpose.
    #[test]
    fn a_browser_origin_is_refused_unless_loopback_or_cors_mode() {
        let bound = Bound::new("127.0.0.1", 8765);
        let with = |name: &'static str, v: &str| {
            let mut h = HeaderMap::new();
            h.insert(name, HeaderValue::from_str(v).unwrap());
            h
        };
        let none = HeaderMap::new();
        assert!(
            request_allowed(&none, false, &bound).is_ok(),
            "no Origin: a native client"
        );
        for origin in [
            "https://evil.example",
            "http://evil.example:8765",
            "null",
            "http://127.0.0.1.evil.example",
            "http://localhost.evil.example:8765",
        ] {
            assert!(
                request_allowed(&with("origin", origin), false, &bound).is_err(),
                "{origin} must be refused"
            );
            assert!(
                request_allowed(&with("origin", origin), true, &bound).is_ok(),
                "{origin} is admitted in CORS mode, which requires auth"
            );
        }
        for origin in [
            "http://localhost",
            "http://localhost:3000",
            "http://127.0.0.1:8765",
            "https://127.0.0.1",
            "http://[::1]:8765",
            "HTTP://LOCALHOST:8765",
        ] {
            assert!(
                request_allowed(&with("origin", origin), false, &bound).is_ok(),
                "{origin} is a loopback page"
            );
        }
    }

    // The Host header is what DNS rebinding forges: a page at
    // attacker.example resolving to 127.0.0.1 reaches the server
    // with `Host: attacker.example`. A server bound to loopback only
    // answers to loopback names on its own port.
    #[test]
    fn a_loopback_server_refuses_a_foreign_host_header() {
        let bound = Bound::new("127.0.0.1", 8765);
        let host = |v: &str| {
            let mut h = HeaderMap::new();
            h.insert("host", HeaderValue::from_str(v).unwrap());
            h
        };
        for ok in [
            "127.0.0.1:8765",
            "localhost:8765",
            "[::1]:8765",
            "LOCALHOST:8765",
            "127.0.0.1",
            "localhost",
        ] {
            assert!(request_allowed(&host(ok), false, &bound).is_ok(), "{ok}");
        }
        for bad in [
            "attacker.example",
            "attacker.example:8765",
            "127.0.0.1:9999",
            "127.0.0.1.attacker.example:8765",
            "",
        ] {
            assert!(
                request_allowed(&host(bad), false, &bound).is_err(),
                "{bad:?}"
            );
        }
        // Bound to every interface on purpose: the operator chose a
        // reachable server, and no single name is the right one.
        let wide = Bound::new("0.0.0.0", 8765);
        assert!(request_allowed(&host("attacker.example:8765"), false, &wide).is_ok());
        // A loopback Origin still cannot come with a foreign Host.
        let mut both = host("attacker.example:8765");
        both.insert("origin", HeaderValue::from_static("http://localhost:8765"));
        assert!(request_allowed(&both, false, &bound).is_err());
    }

    // A crawl with a progress token beats once every 2 s for up to
    // 600 s: past the channel's 256 slots the forwarder used to block
    // and the finished call timed out.
    #[tokio::test]
    async fn progress_is_drained_while_a_tool_runs() {
        let (tx, rx) = mpsc::channel::<String>(256);
        let sink = spawn_progress_sink(rx);
        let pushed = tokio::time::timeout(Duration::from_secs(2), async {
            for i in 0..1_000 {
                tx.send(format!("progress {i}")).await.unwrap();
            }
        })
        .await;
        assert!(
            pushed.is_ok(),
            "1 000 progress lines must not block the tool"
        );
        drop(tx);
        tokio::time::timeout(Duration::from_secs(2), sink)
            .await
            .expect("the sink ends with its sender")
            .unwrap();
    }

    #[test]
    fn token_ok_no_token_configured_allows_all() {
        assert!(token_ok(None, &HeaderMap::new()));
        assert!(token_ok(None, &headers_with_bearer(Some("anything"))));
        // The pure matcher treats Some as auth-on; configured_http_token is
        // the single boundary that maps an exact empty value to None.
        assert!(!token_ok(Some(""), &HeaderMap::new()));
    }

    #[test]
    fn legacy_token_is_compared_without_trimming() {
        let expected = crate::config::configured_http_token(" padded token ");
        assert!(token_ok(
            expected,
            &headers_with_bearer(Some(" padded token "))
        ));
        assert!(!token_ok(
            expected,
            &headers_with_bearer(Some("padded token"))
        ));
    }

    #[test]
    fn token_ok_requires_bearer_when_configured() {
        let expected = Some("s3cret-token");
        assert!(!token_ok(expected, &HeaderMap::new()));
        assert!(!token_ok(expected, &headers_with_bearer(Some("wrong"))));
        assert!(token_ok(
            expected,
            &headers_with_bearer(Some("s3cret-token"))
        ));
        // Non-Bearer schemes don't match.
        let mut h = HeaderMap::new();
        h.insert(
            AUTHORIZATION,
            HeaderValue::from_str("Basic czM6Y3JldA==").unwrap(),
        );
        assert!(!token_ok(expected, &h));
        // Length mismatch is rejected by the length check.
        assert!(!token_ok(
            expected,
            &headers_with_bearer(Some("s3cret-token "))
        ));
    }

    #[test]
    fn constant_time_eq_basics() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(constant_time_eq(b"", b""));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(!constant_time_eq(b"ab", b"abc"));
    }

    #[test]
    fn session_ids_are_base62_and_unique() {
        let ids: std::collections::HashSet<String> = (0..1000).map(|_| new_session_id()).collect();
        assert_eq!(ids.len(), 1000, "session ids must not repeat");
        for id in &ids {
            assert_eq!(id.len(), 16);
            assert!(id.bytes().all(|b| b.is_ascii_alphanumeric()));
        }
    }

    fn backdate(table: &SessionTable, id: &str, by: Duration) -> bool {
        // False when the host booted more recently than `by` (Instant
        // arithmetic would underflow); callers skip such assertions.
        let Some(old) = Instant::now().checked_sub(by) else {
            return false;
        };
        table
            .sessions
            .lock()
            .unwrap()
            .get_mut(id)
            .unwrap()
            .last_seen = old;
        true
    }

    fn table_with(ids: &[&str]) -> SessionTable {
        let table = SessionTable {
            sessions: Mutex::new(HashMap::new()),
        };
        for id in ids {
            table.registry_or_create(id);
        }
        table
    }

    #[test]
    fn registry_unknown_is_none_known_roundtrips() {
        let table = table_with(&["sess-1"]);
        assert!(table.registry("sess-1").is_some());
        assert!(table.registry("nope").is_none());
        // Same registry comes back on the second lookup.
        let a = table.registry("sess-1").unwrap();
        let b = table.registry("sess-1").unwrap();
        assert!(Arc::ptr_eq(&a, &b));
    }

    #[test]
    fn remove_reports_existence() {
        let table = table_with(&["sess-1"]);
        assert!(table.remove("sess-1"));
        assert!(!table.remove("sess-1"));
        assert!(table.registry("sess-1").is_none());
    }

    #[test]
    fn gc_drops_idle_sessions() {
        let table = table_with(&["old", "fresh"]);
        if !backdate(&table, "old", Duration::from_secs(2)) {
            return; // host booted <2s ago; underflow, skip
        }
        let mut sessions = table
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        table.gc_locked_with(&mut sessions, Duration::from_secs(1));
        drop(sessions);
        assert!(table.registry("old").is_none(), "idle session must be GC'd");
        assert!(table.registry("fresh").is_some());
    }

    #[test]
    fn eviction_bounds_table_and_spares_default() {
        let table = table_with(&[""]);
        // Fill with one more than MAX_SESSIONS named sessions, oldest
        // first so eviction order is deterministic.
        for i in 0..=MAX_SESSIONS {
            table.registry_or_create(&format!("s{i:04}"));
        }
        // The oldest named entries were evicted as the table filled.
        let live = table
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(
            live.len() <= MAX_SESSIONS,
            "table must stay bounded, has {}",
            live.len()
        );
        assert!(live.contains_key(""), "default registry is never evicted");
        assert!(!live.contains_key("s0000"), "oldest named entry evicted");
        assert!(live.contains_key(&format!("s{MAX_SESSIONS:04}")));
    }
}
