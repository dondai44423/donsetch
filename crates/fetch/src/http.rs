//! One request on the wire. No retries here, no policy here: this module knows
//! how to send a request as a given identity and how to report exactly what came
//! back. Policy lives in `fetch.rs`.

use crate::envelope::Guard;
use crate::identity::Identity;
use crate::state::State;
use futures_util::StreamExt;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wreq::header::{HeaderMap, HeaderName, HeaderValue};

pub type SetCookie = crate::state::StoredCookie;

pub(crate) fn stored_cookie(cookie: &wreq::cookie::Cookie<'_>, url: &url::Url) -> SetCookie {
    let default_path = url
        .path()
        .rsplit_once('/')
        .map(|(dir, _)| dir)
        .filter(|p| !p.is_empty())
        .unwrap_or("/");
    SetCookie {
        name: cookie.name().to_owned(),
        value: cookie.value().to_owned(),
        domain: cookie.domain().map(str::to_string),
        path: Some(
            cookie
                .path()
                .filter(|p| p.starts_with('/'))
                .unwrap_or(default_path)
                .to_owned(),
        ),
        expires_unix: match cookie.max_age() {
            Some(age) => Some(unix_now().saturating_add(age.as_secs() as i64)),
            None => cookie.expires().map(|time| {
                time.duration_since(std::time::UNIX_EPOCH)
                    .map(|delta| delta.as_secs() as i64)
                    .unwrap_or(0)
            }),
        },
        secure: cookie.secure(),
        http_only: cookie.http_only(),
    }
}

#[derive(Debug, Default, serde::Serialize)]
pub struct Response {
    pub status: u16,
    pub version: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub url: String,
    pub elapsed_ms: f64,
    pub cookies: Vec<SetCookie>,
    /// The body's own bytes when they are not UTF-8 text, so a binary payload
    /// reaches a page program or a caller unchanged.
    #[serde(skip)]
    pub raw: Option<Vec<u8>>,
}

/// What a request is to the browser it presents as: a top-level navigation, or a
/// page's own subresource (a script, `fetch`, XHR or beacon). The two carry
/// different fetch metadata and, in Chrome, a different header order; sending a
/// subresource with `sec-fetch-mode: navigate` is a request no browser makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Navigate,
    Subresource,
}

/// One request, fully described.
pub struct Call<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub cookie: Option<&'a str>,
    pub timeout: Duration,
    /// Caller headers. For a subresource these include its fetch metadata
    /// (`sec-fetch-*`, `accept`, `referer`, `origin`, `content-type`).
    pub extra: &'a [(&'a str, &'a str)],
    pub body: Option<&'a [u8]>,
    /// Refuse a response body larger than this many bytes.
    pub cap: Option<usize>,
    pub kind: Kind,
}

/// Owned request description for concurrent async subresource/module calls.
pub struct OwnedCall {
    pub method: String,
    pub url: String,
    pub cookie: Option<String>,
    pub timeout: Duration,
    pub extra: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub cap: Option<usize>,
    pub kind: Kind,
}

/// Cloneable async handle to a `Wire`'s underlying pooled HTTP/2 client.
#[derive(Clone)]
pub struct WireHandle {
    client: wreq::Client,
    max_body: Option<usize>,
    guarded: Option<Arc<Guard>>,
    policy: Policy,
}

impl WireHandle {
    /// Standalone guarded async handle that runs on the caller's Tokio runtime
    /// without allocating an extra owned runtime.
    pub fn guarded(
        identity: &Identity,
        guard: &Arc<Guard>,
        proxy: Option<&str>,
        policy: Policy,
    ) -> Result<Self, String> {
        let client = build_client(identity, Some(guard), proxy, true, false)?;
        Ok(Self {
            client,
            max_body: Some(guard.limits.response_body_max),
            guarded: Some(Arc::clone(guard)),
            policy,
        })
    }
}

/// Chrome's header order for a subresource on HTTP/2, measured from the
/// reference browser (scripts, `fetch` and XHR). Author headers sit after
/// `sec-ch-ua-platform`; `origin` sits before the fetch metadata on a request
/// with a body and after it on a CORS GET.
const CHROME_SUBRESOURCE_HEAD: &[&str] = &[
    "pragma",
    "cache-control",
    "content-length",
    "sec-ch-ua-platform",
];
const CHROME_SUBRESOURCE_TAIL: &[&str] = &[
    "user-agent",
    "sec-ch-ua",
    "content-type",
    "sec-ch-ua-mobile",
    "accept",
    "origin",
    "sec-fetch-site",
    "sec-fetch-mode",
    "sec-fetch-dest",
    "sec-fetch-storage-access",
    "referer",
    "accept-encoding",
    "accept-language",
    "cookie",
    "priority",
];

/// Headers that belong to a top-level navigation only.
const NAVIGATION_ONLY: &[&str] = &["upgrade-insecure-requests", "sec-fetch-user"];

/// Base64 (standard alphabet, padded).
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0] as u32;
        let b = chunk.get(1).copied().unwrap_or(0) as u32;
        let c = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (a << 16) | (b << 8) | c;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Base64 (standard alphabet, padded) decoded; `None` on a bad alphabet or
/// length. The engine's reported request bodies use the same alphabet.
pub fn unbase64(text: &str) -> Option<Vec<u8>> {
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

/// The largest document body read: the product's own cap on a response.
pub const DOCUMENT_BODY_MAX: usize = 64 << 20;

/// Runtime backing a [`Wire`]: either owned (standalone `Worker::new`) or
/// shared across all workers of a [`crate::Session`] so hyper's HTTP/2
/// multiplexed connection pool stays live and shares one TLS connection per
/// `(identity, proxy, guard, http1_only)` across concurrent fetches.
enum WireRuntime {
    Owned(Option<tokio::runtime::Runtime>),
    Shared(tokio::runtime::Handle),
}

/// Shared HTTP/2 connection pool + 2-thread Tokio I/O runtime owned by one
/// [`crate::Session`]. Concurrent workers share `wreq::Client` handles by
/// `(identity, proxy, guard_key, http1_only)` so parallel crawls and batch
/// fetches multiplex HTTP/2 streams over a single warm TLS connection with
/// zero per-request thread spawns or redundant handshakes.
pub struct SharedPool {
    runtime: std::sync::Mutex<Option<tokio::runtime::Runtime>>,
    clients: std::sync::Mutex<std::collections::HashMap<SharedClientKey, wreq::Client>>,
}

pub type SharedClientKey = (&'static str, Option<String>, Option<bool>, bool);

impl Default for SharedPool {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedPool {
    pub fn new() -> Self {
        Self {
            runtime: std::sync::Mutex::new(None),
            clients: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    fn handle(&self) -> Result<tokio::runtime::Handle, String> {
        let mut guard = self
            .runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(rt) = guard.as_ref() {
            return Ok(rt.handle().clone());
        }
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("donsetch-wire")
            .enable_all()
            .build()
            .map_err(|error| format!("runtime: {error}"))?;
        let handle = rt.handle().clone();
        *guard = Some(rt);
        Ok(handle)
    }

    /// Return a `Wire` backed by the shared runtime and pooled `wreq::Client`.
    /// Private-host clients are created fresh (never cached across hosts) while
    /// public-only and proxy clients stay pooled up to a bounded cap.
    pub fn wire(
        &self,
        identity: &Identity,
        guard: Option<&Arc<Guard>>,
        proxy: Option<&str>,
        private_host: Option<&str>,
        http1_only: bool,
    ) -> Result<Wire, String> {
        let handle = self.handle()?;
        let cacheable = private_host.is_none();
        let key: SharedClientKey = (
            identity.name,
            proxy.map(str::to_string),
            guard.map(|g| g.proxy_remote_dns),
            http1_only,
        );
        if cacheable {
            let clients = self
                .clients
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(client) = clients.get(&key) {
                return Ok(Wire {
                    client: client.clone(),
                    runtime: WireRuntime::Shared(handle),
                    max_body: None,
                    guarded: None,
                    remote_guard: guard.filter(|g| g.proxy_remote_dns).cloned(),
                    policy: std::sync::Mutex::new(Policy::default()),
                });
            }
        }
        let mut client = build_client(identity, guard, proxy, false, http1_only)?;
        if cacheable {
            let mut clients = self
                .clients
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            const MAX_SHARED_CLIENTS: usize = 16;
            if clients.len() >= MAX_SHARED_CLIENTS {
                clients.retain(|(_, p, _, _), _| p.is_none());
                if clients.len() >= MAX_SHARED_CLIENTS {
                    clients.clear();
                }
            }
            // If another concurrent worker won the cold-start race and inserted
            // first, adopt its pooled client so both workers multiplex over the
            // exact same HTTP/2 connection instead of holding an orphan pool.
            client = clients.entry(key).or_insert(client).clone();
        }
        Ok(Wire {
            client,
            runtime: WireRuntime::Shared(handle),
            max_body: None,
            guarded: None,
            remote_guard: guard.filter(|g| g.proxy_remote_dns).cloned(),
            policy: std::sync::Mutex::new(Policy::default()),
        })
    }
}

impl Drop for SharedPool {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.runtime.lock() {
            if let Some(rt) = guard.take() {
                rt.shutdown_background();
            }
        }
    }
}

pub struct Wire {
    client: wreq::Client,
    runtime: WireRuntime,
    /// Set on the engine's client: responses are read incrementally and refused
    /// past this many bytes, so a hostile server cannot fill memory inside the
    /// timeout. The document path leaves it unset.
    max_body: Option<usize>,
    /// The engine's client: its guard follows redirects inside the client.
    /// Every other wire follows them itself, one hop at a time, under `policy`.
    guarded: Option<Arc<Guard>>,
    /// With remote DNS the connector cannot check the destination. Enforce
    /// literal and localhost checks on each hop even for standalone callers.
    remote_guard: Option<Arc<Guard>>,
    /// How the requests of the fetch in progress treat redirects and what a
    /// navigation carries besides the identity's own headers.
    policy: std::sync::Mutex<Policy>,
}

/// Redirect hops a request follows before it fails: Chrome's own limit is 20,
/// the product's has always been 10.
pub const REDIRECTS_MAX: usize = 10;

/// A redirect hop's verdict, asked before the hop is requested.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hop {
    /// Request the next URL.
    Follow,
    /// Do not request it: the redirect response itself is the answer.
    Stop,
    /// Refuse it: the request fails with `denied: <reason>`.
    Deny(String),
}

/// Consulted with (the URL that redirected, the absolute URL it names) before
/// every hop is dialed. It runs outside the wire's runtime, so it may block.
pub type HopGuard = Arc<dyn Fn(&str, &str) -> Hop + Send + Sync>;
/// Called with the next exchange's URL before it is sent; false refuses it.
pub type RequestStart = Arc<dyn Fn(&str) -> bool + Send + Sync>;
/// Called with a response's status, URL and headers before reading its body.
pub type ResponseHead = Arc<dyn Fn(u16, &str, &[(String, String)]) + Send + Sync>;
/// Called on cross-host redirect hops (`apex -> www`, etc.) to look up the
/// `Cookie` header scoped strictly to the hop's own URL (RFC 6265 §5.1.3).
pub type CookieLookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The caller's rules for the requests of one fetch.
#[derive(Clone)]
pub struct Policy {
    /// Follow redirects (each hop asked of `hop` first); off returns the 3xx.
    pub follow: bool,
    /// Trust the selected proxy to resolve names and filter its DNS answers.
    /// Direct connections always use the normal resolver guard.
    pub proxy_remote_dns: bool,
    pub hop: Option<HopGuard>,
    /// Nonblocking URL policy for the page's own requests and redirects.
    /// The crawl navigation gate may wait on a runtime and cannot run here.
    pub engine_url: Option<RequestStart>,
    /// Called when each HTTP exchange starts, including redirect hops. False
    /// stops before sending, so callers can count and bound physical requests.
    pub request_start: Option<RequestStart>,
    /// Observes status and headers before the body is read or rejected.
    pub response_head: Option<ResponseHead>,
    /// Optional per-hop cookie lookup for redirect targets on other hosts
    /// (e.g. `reuters.com -> www.reuters.com` carrying `.reuters.com` cookies).
    pub hop_cookies: Option<CookieLookup>,
    /// Headers every navigation of this fetch carries over the identity's own
    /// (a link's `referer` and `sec-fetch-site`). Never sent on a subresource.
    pub navigation: Vec<(String, String)>,
    /// The longest one request may take, whatever its caller's budget: inside
    /// an encounter a stalled identity must leave time for the next one.
    pub request_max: Duration,
    /// Stops the fetch when flipped.
    pub cancel: Option<Cancel>,
}

impl std::fmt::Debug for Policy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Policy")
            .field("follow", &self.follow)
            .field("proxy_remote_dns", &self.proxy_remote_dns)
            .field("hop", &self.hop.as_ref().map(|_| "guard"))
            .field(
                "request_start",
                &self.request_start.as_ref().map(|_| "guard"),
            )
            .field(
                "response_head",
                &self.response_head.as_ref().map(|_| "observer"),
            )
            .field("navigation", &self.navigation)
            .field("request_max", &self.request_max)
            .field("cancel", &self.cancel)
            .finish()
    }
}

/// A caller's way to stop a fetch it no longer wants: the request in flight
/// is dropped (its connection with it) and no further request starts. Clones
/// share one switch.
#[derive(Clone, Default)]
pub struct Cancel(Arc<CancelSwitch>);

#[derive(Default)]
struct CancelSwitch {
    flipped: std::sync::atomic::AtomicBool,
    wake: tokio::sync::Notify,
}

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0
            .flipped
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.0.wake.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.flipped.load(std::sync::atomic::Ordering::SeqCst)
    }

    async fn cancelled(&self) {
        loop {
            let woken = self.0.wake.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            woken.await;
        }
    }
}

impl std::fmt::Debug for Cancel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Cancel({})", self.is_cancelled())
    }
}

/// The error a cancelled request ends with.
pub const CANCELLED: &str = "cancelled: the caller stopped waiting";

/// One request's ceiling inside an encounter.
pub const REQUEST_MAX: Duration = Duration::from_secs(8);

impl Default for Policy {
    fn default() -> Self {
        Self {
            follow: true,
            proxy_remote_dns: false,
            hop: None,
            engine_url: None,
            request_start: None,
            response_head: None,
            hop_cookies: None,
            navigation: Vec::new(),
            request_max: REQUEST_MAX,
            cancel: None,
        }
    }
}

/// The verdict on a hop no caller rule covers: the web's own schemes are
/// followed, anything else (`mailto:`, an app link) ends the chain on the 3xx.
pub fn default_hop(next: &str) -> Hop {
    match url::Url::parse(next) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => Hop::Follow,
        _ => Hop::Stop,
    }
}

/// A validated cookie recorded on one redirect hop, paired with the RFC 6265
/// storage bucket (`bucket`) and normalized domain (`None` = host-only).
struct ChainCookie {
    bucket: String,
    normalized_domain: Option<String>,
    https: bool,
    cookie: SetCookie,
}

impl ChainCookie {
    fn from_hop(url: &str, cookie: SetCookie) -> Option<Self> {
        let parsed = url::Url::parse(url).ok()?;
        let host = parsed.host_str()?.to_ascii_lowercase();
        let is_https = parsed.scheme() == "https";
        // Validate before the next hop changes the scheme. Prefix checks
        // below require Secure regardless of the spelling of either prefix.
        if !is_https && cookie.secure {
            return None;
        }
        if !crate::state::cookie_prefix_valid_parts(
            &cookie.name,
            cookie.secure,
            cookie.domain.as_deref(),
            cookie.path.as_deref(),
        ) {
            return None;
        }
        let (bucket, normalized_domain) =
            crate::state::cookie_storage_target(&host, cookie.domain.as_deref())?;
        Some(Self {
            bucket,
            normalized_domain,
            https: is_https,
            cookie,
        })
    }

    fn applies_to_host(&self, target_host: &str) -> bool {
        if self.normalized_domain.is_none() {
            self.bucket == target_host
        } else {
            crate::state::cookie_domain_matches(
                self.normalized_domain.as_deref(),
                &self.bucket,
                target_host,
            )
        }
    }
}

/// Keep the original jar read-only. Stage accepted redirect cookies locally
/// so each hop sees earlier changes, even before the final host is known.
#[derive(Default)]
struct RedirectCookies<'a> {
    original: Option<&'a State>,
    staged: Option<State>,
    accepted: Vec<ChainCookie>,
}

impl RedirectCookies<'_> {
    fn jar(&self) -> Option<&State> {
        self.staged.as_ref().or(self.original)
    }

    fn receive(&mut self, url: &str, identity: &str, cookies: Vec<SetCookie>, redirect: bool) {
        for cookie in cookies {
            let Some(entry) = ChainCookie::from_hop(url, cookie) else {
                continue;
            };
            if !entry.https
                && self.jar().is_some_and(|jar| {
                    jar.shadows_secure_cookie(&entry.bucket, identity, &entry.cookie)
                })
            {
                continue;
            }
            // Only a redirect that actually sets a cookie needs a copy.
            // Buckets are Arc-backed; writes detach only the affected host.
            if redirect {
                let jar = self.staged.get_or_insert_with(|| State {
                    cookies: self.original.map(|s| s.cookies.clone()).unwrap_or_default(),
                    ..State::default()
                });
                jar.store_cookies(&entry.bucket, identity, vec![entry.cookie.clone()]);
            }
            self.accepted.push(entry);
        }
    }
}

/// Build the `Cookie` header for a redirect hop at `url`: starts from `base`
/// (pre-chain cookies for that hop) and applies every matching cookie set on
/// earlier hops of this redirect chain in chronological order, honoring RFC
/// 6265 host/domain matching (including `http -> https`, `apex -> www`, and
/// `Domain=.site.com` across subdomains), `Secure`, `Path`, and expiration.
fn chain_cookie_header(base: Option<&str>, chain: &[ChainCookie], url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok();
    let target_host = parsed
        .as_ref()
        .and_then(|u| u.host_str())
        .map(str::to_ascii_lowercase);
    let path = parsed.as_ref().map(|u| u.path()).unwrap_or("/");
    let is_https = parsed.as_ref().is_some_and(|u| u.scheme() == "https");
    let mut jar: Vec<(String, String)> = base
        .unwrap_or_default()
        .split(';')
        .filter_map(|pair| {
            let (name, value) = pair.trim().split_once('=')?;
            Some((name.to_string(), value.to_string()))
        })
        .collect();
    let now = unix_now();
    if let Some(ref host) = target_host {
        for entry in chain {
            if !entry.applies_to_host(host) {
                continue;
            }
            if entry.cookie.secure && !is_https {
                continue;
            }
            if !crate::state::path_matches(entry.cookie.path.as_deref(), path) {
                continue;
            }
            jar.retain(|(name, _)| name != &entry.cookie.name);
            if entry
                .cookie
                .expires_unix
                .is_none_or(|expires| expires > now)
            {
                jar.push((entry.cookie.name.clone(), entry.cookie.value.clone()));
            }
        }
    }
    (!jar.is_empty()).then(|| {
        jar.iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ")
    })
}

/// Cookies from `chain` that belong to the chain's final host (never leaking
/// host-only or foreign-origin cookies from earlier hops onto another host).
fn chain_cookies_for_host(chain: Vec<ChainCookie>, final_url: &str) -> Vec<SetCookie> {
    let Some(final_host) = url::Url::parse(final_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
    else {
        return Vec::new();
    };
    chain
        .into_iter()
        .filter(|entry| entry.applies_to_host(&final_host))
        .map(|entry| entry.cookie)
        .collect()
}

/// The `Cookie` header of a redirect hop: the request's own (for the initial
/// origin), with what the earlier hops of this `(host, scheme)` set applied in
/// order (a later value replaces an earlier one; an expired one removes it),
/// respecting `Secure` and RFC 6265 §5.1.4 path boundaries.
#[cfg(test)]
fn hop_cookie_header(original: Option<&str>, set: &[SetCookie], url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok();
    let host = parsed
        .as_ref()
        .and_then(|u| u.host_str())
        .map(str::to_ascii_lowercase);
    let path = parsed.as_ref().map(|u| u.path()).unwrap_or("/");
    let is_https = parsed.as_ref().is_some_and(|u| u.scheme() == "https");
    let mut jar: Vec<(String, String)> = original
        .unwrap_or_default()
        .split(';')
        .filter_map(|pair| {
            let (name, value) = pair.trim().split_once('=')?;
            Some((name.to_string(), value.to_string()))
        })
        .collect();
    let now = unix_now();
    for cookie in set {
        if !crate::state::cookie_prefix_valid_parts(
            &cookie.name,
            cookie.secure,
            cookie.domain.as_deref(),
            cookie.path.as_deref(),
        ) {
            continue;
        }
        if let Some(ref h) = host {
            if crate::state::cookie_storage_target(h, cookie.domain.as_deref()).is_none() {
                continue;
            }
        }
        if cookie.secure && !is_https {
            continue;
        }
        if !crate::state::path_matches(cookie.path.as_deref(), path) {
            continue;
        }
        jar.retain(|(name, _)| name != &cookie.name);
        if cookie.expires_unix.is_none_or(|expires| expires > now) {
            jar.push((cookie.name.clone(), cookie.value.clone()));
        }
    }
    (!jar.is_empty()).then(|| {
        jar.iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ")
    })
}

/// Headers that validate one URL's cached copy; a redirect hop never carries them.
const CONDITIONALS: &[&str] = &["if-none-match", "if-modified-since"];

/// Sensitive headers that must never be forwarded across a cross-origin redirect.
const CROSS_ORIGIN_STRIP: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "origin",
    "x-api-key",
    "api-key",
];

fn origin_tuple(url: &str) -> Option<(String, String, u16)> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let port = parsed.port_or_known_default()?;
    Some((parsed.scheme().to_ascii_lowercase(), host, port))
}

/// Recompute `Sec-Fetch-Site` across a redirect chain monotonically: once a
/// chain crosses sites it stays `cross-site`, once it crosses origins on the
/// same site it downgrades from `same-origin` to `same-site`.
fn redirect_sec_fetch_site(
    previous: Option<&str>,
    from_url: &str,
    to_url: &str,
) -> Option<&'static str> {
    let current = match previous? {
        "cross-site" => return Some("cross-site"),
        "none" => return Some("none"),
        "same-site" => "same-site",
        "same-origin" => "same-origin",
        _ => return None,
    };
    let (Ok(from), Ok(to)) = (url::Url::parse(from_url), url::Url::parse(to_url)) else {
        return Some("cross-site");
    };
    let same_origin = from.scheme() == to.scheme()
        && from.host_str().map(str::to_ascii_lowercase)
            == to.host_str().map(str::to_ascii_lowercase)
        && from.port_or_known_default() == to.port_or_known_default();
    if same_origin {
        return Some(current);
    }
    let same_site = from.scheme() == to.scheme()
        && from.host_str().zip(to.host_str()).is_some_and(|(a, b)| {
            crate::state::site_of(&a.to_ascii_lowercase())
                == crate::state::site_of(&b.to_ascii_lowercase())
        });
    if same_site {
        Some("same-site")
    } else {
        Some("cross-site")
    }
}

/// Apply `strict-origin-when-cross-origin` to a `Referer` across a redirect:
/// drop it on `https -> http` downgrade, keep only `scheme://host[:port]/` on
/// cross-origin transitions.
fn redirect_referer(referer: &str, to_url: &str) -> Option<String> {
    let (Ok(ref_u), Ok(to_u)) = (url::Url::parse(referer), url::Url::parse(to_url)) else {
        return None;
    };
    if ref_u.scheme() == "https" && to_u.scheme() != "https" {
        return None;
    }
    let same_origin = ref_u.scheme() == to_u.scheme()
        && ref_u.host_str().map(str::to_ascii_lowercase)
            == to_u.host_str().map(str::to_ascii_lowercase)
        && ref_u.port_or_known_default() == to_u.port_or_known_default();
    if same_origin {
        Some(referer.to_string())
    } else {
        let host = ref_u.host_str()?;
        let origin = match ref_u.port() {
            Some(port) => format!("{}://{host}:{port}/", ref_u.scheme()),
            None => format!("{}://{host}/", ref_u.scheme()),
        };
        Some(origin)
    }
}

fn host_and_scheme(url: &str) -> Option<(String, String)> {
    let url = url::Url::parse(url).ok()?;
    Some((
        url.host_str()?.to_ascii_lowercase(),
        url.scheme().to_string(),
    ))
}

/// Whether an error's words carry the status 407 itself, not those digits
/// inside a port or a longer number (`127.0.0.1:40789`).
fn names_407(lower: &str) -> bool {
    lower.match_indices("407").any(|(at, _)| {
        let before = lower[..at].chars().next_back();
        let after = lower[at + 3..].chars().next();
        !before.is_some_and(|c| c.is_ascii_digit() || c == ':' || c == '.')
            && !after.is_some_and(|c| c.is_ascii_digit())
    })
}

/// A transport failure as one line whose prefix names its class (`timeout:`,
/// `dns:`, `tls:`, `proxy:`, `connect:`, `body:`, `request:`), so a caller maps
/// it without guessing from prose.
fn describe(error: &wreq::Error) -> String {
    let mut chain = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        chain.push_str(": ");
        chain.push_str(&cause.to_string());
        source = cause.source();
    }
    let lower = chain.to_ascii_lowercase();
    let class = if error.is_timeout() || lower.contains("timed out") {
        "timeout"
    } else if error.is_proxy_connect()
        || lower.contains("proxy")
        || names_407(&lower)
        || lower.contains("socks")
    {
        "proxy"
    } else if error.is_dns()
        || lower.contains("dns")
        || lower.contains("failed to lookup")
        || lower.contains("resolve")
    {
        "dns"
    } else if error.is_tls() || lower.contains("certificate") || lower.contains("handshake") {
        "tls"
    } else if error.is_connect() || error.is_connection_reset() {
        "connect"
    } else if error.is_body() || error.is_decode() {
        "body"
    } else {
        "request"
    };
    // The tunnel error names a refused credential only in words; the status is
    // what a caller benches a lane on.
    if class == "proxy" && lower.contains("proxy authorization required") && !names_407(&lower) {
        return format!("proxy: 407 {chain}");
    }
    format!("{class}: {chain}")
}

// A runtime dropped inside an async context panics (tokio refuses to block
// there), and a caller may drop its session anywhere: shut down without waiting.
impl Drop for Wire {
    fn drop(&mut self) {
        if let WireRuntime::Owned(slot) = &mut self.runtime {
            if let Some(runtime) = slot.take() {
                runtime.shutdown_background();
            }
        }
    }
}

/// Chrome's document-request header order, measured from the reference browser's
/// own request (`sec-fetch-site` before `mode`, hints before the UA, and so on).
/// The profile ships a different order; the set was the same, the order was not.
const CHROME_DOCUMENT_ORDER: &[&str] = &[
    "sec-ch-ua",
    "sec-ch-ua-mobile",
    "sec-ch-ua-platform",
    "upgrade-insecure-requests",
    "user-agent",
    "accept",
    "sec-fetch-site",
    "sec-fetch-mode",
    "sec-fetch-user",
    "sec-fetch-dest",
    "accept-encoding",
    "accept-language",
    "priority",
];

/// The identity's own TLS options, so changing one flag keeps the rest.
fn builder_options(identity: &Identity) -> wreq::tls::TlsOptions {
    identity
        .emulation()
        .and_then(|emulation| emulation.tls_options)
        .unwrap_or_default()
}

/// Extra trust roots, PEM, a caller adds before the first request: an owner's
/// own configured CA bundle (the product's `[tls] cert_file`/`cert_dir`).
static EXTRA_ROOTS: std::sync::Mutex<Vec<Vec<u8>>> = std::sync::Mutex::new(Vec::new());

/// Trust the PEM certificates in `pem` too, on top of the bundled and OS
/// roots. Takes effect for clients built after the first call that builds the
/// store, so it belongs before the first request.
pub fn add_trust_pem(pem: Vec<u8>) {
    EXTRA_ROOTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push(pem);
}

/// The roots a server's chain is verified against: the bundled Mozilla set,
/// which is the same everywhere, plus what the OS itself trusts (Windows' ROOT
/// store, the macOS keychain, the Linux bundle, `SSL_CERT_FILE`/`SSL_CERT_DIR`),
/// as Chrome trusts the OS store: an enterprise's inspection root or a private
/// CA installed the OS's way is trusted here too, and so is what the owner added
/// with [`add_trust_pem`]. Read once per process. A bundle that does not parse
/// is left out, never the whole store; `None` (the store could not be built)
/// leaves BoringSSL's default paths.
fn trust_roots() -> Option<wreq::tls::trust::CertStore> {
    static ROOTS: std::sync::LazyLock<Option<wreq::tls::trust::CertStore>> =
        std::sync::LazyLock::new(|| {
            let native = rustls_native_certs::load_native_certs().certs;
            let base = || {
                wreq::tls::trust::CertStore::builder()
                    .add_der_certs(
                        webpki_root_certs::TLS_SERVER_ROOT_CERTS
                            .iter()
                            .map(|cert| cert.as_ref()),
                    )
                    .add_der_certs(native.iter().map(|cert| cert.as_ref()))
            };
            let extra = EXTRA_ROOTS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            let mut builder = base();
            for pem in &extra {
                // Each bundle alone first: one that does not parse is dropped
                // and named, and the rest of the store stands.
                if base().add_stack_pem_certs(pem).build().is_ok() {
                    builder = builder.add_stack_pem_certs(pem);
                } else {
                    use std::io::Write;
                    let _ = writeln!(
                        std::io::stderr(),
                        "[trust] an added CA bundle is not PEM certificates; left out"
                    );
                }
            }
            builder.build().ok().or_else(|| base().build().ok())
        });
    ROOTS.clone()
}

/// Returns true when headers or magic bytes indicate a binary media payload
/// (PDF, raster image, archive, audio/video, font, octet-stream) so we skip
/// allocating a multi-megabyte lossy UTF-8 string copy of the bytes.
fn is_binary_payload(headers: &[(String, String)], bytes: &[u8]) -> bool {
    if let Some((_, ct)) = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
    {
        let media = ct
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if media.starts_with("image/")
            || media.starts_with("audio/")
            || media.starts_with("video/")
            || media.starts_with("font/")
            || matches!(
                media.as_str(),
                "application/pdf"
                    | "application/octet-stream"
                    | "application/zip"
                    | "application/gzip"
                    | "application/x-gzip"
                    | "application/wasm"
            )
        {
            // SVG is XML text, not binary.
            if media != "image/svg+xml" {
                return true;
            }
        }
    }
    bytes.starts_with(b"%PDF-")
        || bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
        || bytes.starts_with(b"PK\x03\x04")
}

/// The proxy schemes the transport dials.
const PROXY_SCHEMES: &[&str] = &["http", "https", "socks4", "socks4a", "socks5", "socks5h"];

/// `raw` read as a proxy URL and written back out as the URL a client is
/// handed for it (scheme in lowercase, user name and password
/// percent-encoded), so the endpoint dialed is the endpoint read. Readable
/// means `scheme://[user[:password]@]host[:port][/]` with a proxy scheme
/// (`http`, `https`, `socks4`, `socks4a`, `socks5`, `socks5h`, in any case).
/// Anything else is a one-line error that names the proxy with its user name
/// and password masked.
pub fn proxy_url(raw: &str) -> Result<String, String> {
    let refuse = |why: &str| {
        // A '/', '?' or '#' inside the credentials ends the address early,
        // and the reason a parser gives for that ("invalid port number")
        // does not point at the credentials.
        let hint = if userinfo(raw).is_some_and(|span| raw[span].contains(['/', '?', '#'])) {
            "; a '/', '?' or '#' in the user name or password must be percent-encoded"
        } else {
            ""
        };
        format!("cannot read proxy URL {:?}: {why}{hint}", masked(raw))
    };
    let url = url::Url::parse(raw).map_err(|error| refuse(&error.to_string()))?;
    if !PROXY_SCHEMES.contains(&url.scheme()) {
        // The scheme is not echoed: in "user:pass@host:port" it is the user name.
        return Err(refuse(&format!(
            "not a proxy scheme ({})",
            PROXY_SCHEMES.join(", ")
        )));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(refuse("no host"));
    }
    if !matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some() {
        return Err(refuse("a path, query or fragment after host:port"));
    }
    Ok(url.into())
}

/// Where a user name and password sit in `raw`, however the rest of the URL
/// breaks: from after a leading `scheme://` to the last `@`.
fn userinfo(raw: &str) -> Option<std::ops::Range<usize>> {
    let at = raw.rfind('@')?;
    let start = raw[..at]
        .find("://")
        .filter(|&end| {
            let scheme = &raw[..end];
            scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        })
        .map_or(0, |end| end + 3);
    Some(start..at)
}

/// `raw` with its user name and password replaced by `***`.
fn masked(raw: &str) -> String {
    match userinfo(raw) {
        Some(span) => format!("{}***{}", &raw[..span.start], &raw[span.end..]),
        None => raw.to_string(),
    }
}

fn build_client(
    identity: &Identity,
    guard: Option<&Arc<Guard>>,
    proxy: Option<&str>,
    guard_redirects: bool,
    http1_only: bool,
) -> Result<wreq::Client, String> {
    let mut builder = wreq::Client::builder()
        // Hops are followed by `Wire::call`, one request each, so every hop
        // is asked of the caller's guard before it is dialed and a cached
        // page's validators never ride one. The engine's client overrides
        // this with its guard's policy below.
        .redirect(wreq::redirect::Policy::none())
        // No hidden retries: a 429 is information the fetcher acts on, not
        // something a library should hide behind a backoff.
        .retry(wreq::retry::Policy::never())
        .connect_timeout(Duration::from_millis(2500))
        .timeout(Duration::from_secs(8))
        // Keep the peer chain on the response: the compromised-CA list is
        // checked after the handshake because wreq exposes no verify hook.
        .tls_info(true)
        // One identity, one shared pool: HTTP/2 multiplexes all concurrent
        // streams over one TLS connection, while 6 idle connections per host
        // keep concurrent HTTP/1.1 origins warm and reclaim after 45s.
        .pool_max_idle_per_host(6)
        .pool_idle_timeout(Duration::from_secs(45));
    if let Some(roots) = trust_roots() {
        builder = builder.tls_cert_store(roots);
    }
    if let Some(guard) = guard {
        if guard_redirects {
            builder = builder.redirect(guard.redirect_policy());
        }
        // With proxy DNS only the operator's proxy endpoint needs a local lookup.
        if proxy.is_none() || !guard.proxy_remote_dns {
            builder = builder.dns_resolver(guard.resolver());
        }
    }
    if let Some(proxy) = proxy {
        // The guarded default pins the CONNECT or SOCKS target, preserving TLS names.
        // wreq accepts a proxy URL its matcher cannot read, keeps no proxy
        // for it and dials the target direct, so it is only ever handed
        // the URL `proxy_url` read. Its own error is stripped of the URL,
        // which carries the credentials.
        let url = proxy_url(proxy).map_err(|error| format!("proxy: {error}"))?;
        let proxy =
            wreq::Proxy::all(url).map_err(|error| format!("proxy: {}", error.without_uri()))?;
        builder = builder.proxy(proxy);
    } else {
        // wreq's builder otherwise reads HTTP_PROXY, HTTPS_PROXY and
        // ALL_PROXY itself (auto_sys_proxy, on unless proxy() or
        // no_proxy() is called). The caller chose the route: with none
        // handed over, the client is direct.
        builder = builder.no_proxy();
    }
    if let Some(mut emulation) = identity.emulation() {
        if identity.name.starts_with("chrome") {
            let mut ordered = wreq::header::OrigHeaderMap::new();
            for name in CHROME_DOCUMENT_ORDER {
                ordered.insert(*name);
            }
            // Anything the profile carries beyond that list keeps its place,
            // appended in its own order.
            ordered.extend(std::mem::take(&mut emulation.orig_headers));
            emulation.orig_headers = ordered;
        }
        builder = builder.emulation(emulation);
        // Chrome (and only Chrome) permutes ClientHello extension order on
        // every connection: BoringSSL's permute_extensions. Without it our
        // JA3 is one fixed hash — a stable fingerprint no real Chrome has.
        // Firefox and Safari send a fixed order, so permuting them would be
        // its own lie.
        if identity.name.starts_with("chrome") || http1_only {
            let mut options = builder_options(identity);
            if identity.name.starts_with("chrome") {
                options.permute_extensions = Some(true);
            }
            if http1_only {
                options.alpn_protocols = Some(std::borrow::Cow::Borrowed(&[
                    wreq::tls::AlpnProtocol::HTTP1,
                ]));
                options.alps_protocols = None;
            }
            builder = builder.tls_options(options);
        }
    }
    if http1_only {
        builder = builder.http1_only();
    }
    builder.build().map_err(|error| format!("client: {error}"))
}

impl Wire {
    /// A client that presents `identity` coherently, through an egress proxy (`http://`, `https://`,
    /// `socks5://` URL, credentials in the userinfo), or direct when `None`: the proxy variables of
    /// the environment are not read.
    pub fn via(identity: &Identity, proxy: Option<&str>) -> Result<Self, String> {
        Self::build(identity, None, proxy, false, false)
    }

    /// Like [`Wire::via`], forcing HTTP/1.1 ALPN (no HTTP/2 negotiation).
    pub fn via_http1(identity: &Identity, proxy: Option<&str>) -> Result<Self, String> {
        Self::build(identity, None, proxy, false, true)
    }

    /// The document client: every resolved address is validated against
    /// `guard`, but redirects stay with the caller's hop loop so local rules
    /// and robots gates still run.
    pub fn resolved(
        identity: &Identity,
        guard: &Arc<Guard>,
        proxy: Option<&str>,
    ) -> Result<Self, String> {
        Self::build(identity, Some(guard), proxy, false, false)
    }

    /// Like [`Wire::resolved`], forcing HTTP/1.1 ALPN (no HTTP/2 negotiation).
    pub fn resolved_http1(
        identity: &Identity,
        guard: &Arc<Guard>,
        proxy: Option<&str>,
    ) -> Result<Self, String> {
        Self::build(identity, Some(guard), proxy, false, true)
    }

    /// The same client for a page program's own requests: every redirect hop and
    /// every resolved address is validated against `guard`, and bodies are capped.
    /// It leaves through the same egress as the document, since a vendor binds
    /// what it issues to the address that asked.
    pub fn guarded(
        identity: &Identity,
        guard: &Arc<Guard>,
        proxy: Option<&str>,
    ) -> Result<Self, String> {
        Self::build(identity, Some(guard), proxy, true, false)
    }

    fn build(
        identity: &Identity,
        guard: Option<&Arc<Guard>>,
        proxy: Option<&str>,
        guard_redirects: bool,
        http1_only: bool,
    ) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| format!("runtime: {error}"))?;
        let client = build_client(identity, guard, proxy, guard_redirects, http1_only)?;
        Ok(Self {
            client,
            runtime: WireRuntime::Owned(Some(runtime)),
            // Only the engine's subresource wire enforces the 8 MiB per-op
            // response cap. A document wire with a DNS resolver guard keeps the
            // full DOCUMENT_BODY_MAX (64 MiB) so large PDFs/images are not
            // silently truncated at 8 MiB.
            max_body: guard_redirects
                .then(|| guard.map(|guard| guard.limits.response_body_max))
                .flatten(),
            // Only the engine's client follows redirects inside the client.
            // A document client with a resolver guard still returns each 3xx
            // to the caller's hop loop.
            guarded: guard.cloned().filter(|_| guard_redirects),
            remote_guard: guard
                .filter(|g| !guard_redirects && g.proxy_remote_dns)
                .cloned(),
            policy: std::sync::Mutex::new(Policy::default()),
        })
    }

    /// The rules the next requests on this wire follow (one fetch's).
    pub fn set_policy(&self, policy: Policy) {
        *self
            .policy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = policy;
    }

    /// Cloneable async handle sharing this wire's pooled client and policy.
    pub fn handle(&self) -> WireHandle {
        let policy = self
            .policy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        WireHandle {
            client: self.client.clone(),
            max_body: self.max_body,
            guarded: self.guarded.clone(),
            policy,
        }
    }

    pub fn call(&self, identity: &Identity, call: Call<'_>) -> Result<Response, String> {
        self.with_jar(None).call(identity, call)
    }

    #[cfg(test)]
    pub fn subresource(&self, identity: &Identity, call: Call<'_>) -> Result<Response, String> {
        self.with_jar(None).subresource(identity, call)
    }

    pub(crate) fn with_jar<'a>(&'a self, jar: Option<&'a State>) -> Exchange<'a> {
        Exchange { wire: self, jar }
    }
}

/// A wire borrows the current session snapshot only while it is in use.
/// A flattened header does not retain Secure, domain, path or expiry.
pub(crate) struct Exchange<'a> {
    wire: &'a Wire,
    jar: Option<&'a State>,
}

impl Exchange<'_> {
    pub fn get(
        &self,
        url: &str,
        cookie_header: Option<&str>,
        identity: &Identity,
        timeout: Duration,
    ) -> Result<Response, String> {
        self.request("GET", url, cookie_header, identity, timeout, &[], None)
    }

    /// A page request that carries the arrival headers a browser would send when
    /// it navigates within a site it has already been on.
    pub fn get_arriving(
        &self,
        url: &str,
        cookie_header: Option<&str>,
        identity: &Identity,
        timeout: Duration,
        referer: &str,
    ) -> Result<Response, String> {
        let extra = [
            ("referer", referer),
            ("sec-fetch-site", "same-origin"),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-dest", "document"),
        ];
        self.request("GET", url, cookie_header, identity, timeout, &extra, None)
    }

    /// One request with the identity's headers plus the caller's own. Used for
    /// requests that are not a page load: an app's XHR, a GQL post.
    #[allow(clippy::too_many_arguments)]
    pub fn request(
        &self,
        method: &str,
        url: &str,
        cookie_header: Option<&str>,
        identity: &Identity,
        timeout: Duration,
        extra: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<Response, String> {
        self.request_capped(
            method,
            url,
            cookie_header,
            identity,
            timeout,
            extra,
            body,
            self.wire.max_body,
        )
    }

    /// `request`, refusing a response body larger than `cap` bytes.
    #[allow(clippy::too_many_arguments)]
    pub fn request_capped(
        &self,
        method: &str,
        url: &str,
        cookie_header: Option<&str>,
        identity: &Identity,
        timeout: Duration,
        extra: &[(&str, &str)],
        body: Option<&str>,
        cap: Option<usize>,
    ) -> Result<Response, String> {
        self.call(
            identity,
            Call {
                method,
                url,
                cookie: cookie_header,
                timeout,
                extra,
                body: body.map(str::as_bytes),
                cap,
                kind: Kind::Navigate,
            },
        )
    }

    /// A page's own request (script, `fetch`, XHR, beacon, or an app's API call):
    /// the identity's client hints and UA, the caller's fetch metadata, and, for a
    /// Chrome identity, Chrome's own subresource header order. No navigation-only
    /// header is sent.
    pub fn subresource(&self, identity: &Identity, call: Call<'_>) -> Result<Response, String> {
        self.call(
            identity,
            Call {
                kind: Kind::Subresource,
                ..call
            },
        )
    }

    /// One request exactly as described, its redirects followed hop by hop under
    /// the wire's policy: each hop asked of the hop guard before it is dialed,
    /// a cached page's validators sent on the first hop only, cookies scoped
    /// to each hop and only accepted cookies for the final host returned.
    pub fn call(&self, identity: &Identity, call: Call<'_>) -> Result<Response, String> {
        let policy = self
            .wire
            .policy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        // The request ceiling bounds the wait for an answer and any silence
        // inside one; a body that keeps arriving may use the caller's whole
        // budget, since another client would not make the link faster.
        let budget = call.timeout;
        let call = Call {
            timeout: call.timeout.min(policy.request_max),
            ..call
        };
        if self.wire.guarded.is_some() {
            return self.wire.send(identity, call, budget);
        }
        let started = Instant::now();
        let first = host_and_scheme(call.url);
        let first_origin = origin_tuple(call.url);
        let mut extra: Vec<(&str, &str)> = call.extra.to_vec();
        if call.kind == Kind::Navigate {
            for (name, value) in &policy.navigation {
                if !extra
                    .iter()
                    .any(|(known, _)| known.eq_ignore_ascii_case(name))
                {
                    extra.push((name.as_str(), value.as_str()));
                }
            }
        }
        let mut url = call.url.to_string();
        let mut method = call.method.to_string();
        let mut body = call.body;
        let mut chain = RedirectCookies {
            original: self.jar,
            ..RedirectCookies::default()
        };
        // Standalone callers can supply a header without a session. Even
        // after staging a redirect cookie, keep that original header in scope.
        let header_only =
            self.jar.is_none() && (call.cookie.is_some() || policy.hop_cookies.is_some());
        let mut downgraded_to_get = false;
        let mut hop_sec_fetch_site: Option<&str> = extra
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("sec-fetch-site"))
            .map(|(_, v)| *v);
        let mut hop_referer: Option<String> = extra
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("referer"))
            .map(|(_, v)| (*v).to_string());
        for hop in 0..=REDIRECTS_MAX {
            if let Some(guard) = &self.wire.remote_guard {
                guard
                    .check_url(&url)
                    .map_err(|reason| format!("denied: {reason}"))?;
                if policy.engine_url.as_ref().is_some_and(|check| !check(&url)) {
                    return Err(format!("denied: {url}"));
                }
            }
            let here = host_and_scheme(&url);
            let same = here.is_some() && here == first;
            let same_origin = first_origin.is_some() && origin_tuple(&url) == first_origin;
            // A browser's next hop carries pre-existing cookies for that target
            // overlaid with matching RFC 6265 cookies set on earlier hops of
            // this redirect chain — preserving cookies across `http -> https`,
            // `apex -> www`, and subdomain hops without leaking across origins.
            let hop_cookie = if hop == 0 {
                call.cookie.map(str::to_string)
            } else if header_only {
                let base = if same {
                    call.cookie.map(str::to_string)
                } else {
                    policy.hop_cookies.as_ref().and_then(|lookup| lookup(&url))
                };
                chain_cookie_header(base.as_deref(), &chain.accepted, &url)
            } else {
                chain
                    .jar()
                    .and_then(|jar| jar.cookie_header_for(&url, identity.name))
            };
            let mut owned_headers: Vec<(String, String)> = Vec::new();
            let headers: Vec<(&str, &str)> = if hop == 0 {
                extra.clone()
            } else {
                for &(name, value) in &extra {
                    if CONDITIONALS
                        .iter()
                        .any(|conditional| name.eq_ignore_ascii_case(conditional))
                    {
                        continue;
                    }
                    if downgraded_to_get
                        && (name.eq_ignore_ascii_case("content-type")
                            || name.eq_ignore_ascii_case("content-length"))
                    {
                        continue;
                    }
                    if !same_origin
                        && CROSS_ORIGIN_STRIP
                            .iter()
                            .any(|sensitive| name.eq_ignore_ascii_case(sensitive))
                    {
                        continue;
                    }
                    if name.eq_ignore_ascii_case("sec-fetch-site") {
                        if let Some(site) = hop_sec_fetch_site {
                            owned_headers.push((name.to_string(), site.to_string()));
                        }
                        continue;
                    }
                    if name.eq_ignore_ascii_case("referer") {
                        if let Some(ref_val) = &hop_referer {
                            owned_headers.push((name.to_string(), ref_val.clone()));
                        }
                        continue;
                    }
                    owned_headers.push((name.to_string(), value.to_string()));
                }
                owned_headers
                    .iter()
                    .map(|(n, v)| (n.as_str(), v.as_str()))
                    .collect()
            };
            let left = budget.saturating_sub(started.elapsed());
            let mut response = self.wire.send(
                identity,
                Call {
                    method: &method,
                    url: &url,
                    cookie: hop_cookie.as_deref(),
                    timeout: left.min(policy.request_max),
                    extra: &headers,
                    body,
                    cap: call.cap,
                    kind: call.kind,
                },
                left,
            )?;
            let location = response
                .headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("location"))
                .map(|(_, value)| value.clone());
            let next = match (
                matches!(response.status, 301 | 302 | 303 | 307 | 308) && policy.follow,
                location,
            ) {
                (true, Some(location)) => url::Url::parse(&url)
                    .and_then(|base| base.join(&location))
                    .ok()
                    .map(|next| next.to_string()),
                _ => None,
            };
            chain.receive(&url, identity.name, response.cookies, next.is_some());
            let Some(next) = next else {
                response.cookies = chain_cookies_for_host(chain.accepted, &response.url);
                response.elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
                return Ok(response);
            };
            let verdict = match &policy.hop {
                Some(guard) => match default_hop(&next) {
                    Hop::Follow => guard(&url, &next),
                    other => other,
                },
                None => default_hop(&next),
            };
            match verdict {
                Hop::Follow => {}
                Hop::Stop => {
                    response.cookies = chain_cookies_for_host(chain.accepted, &response.url);
                    response.elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
                    return Ok(response);
                }
                Hop::Deny(reason) => return Err(format!("denied: {reason}")),
            }
            // A 303, and a 301/302 answering a POST, turn the next hop into a GET
            // without a body, as every browser does; 307/308 keep both.
            if response.status == 303
                || (matches!(response.status, 301 | 302) && method.eq_ignore_ascii_case("POST"))
            {
                method = "GET".to_string();
                body = None;
                downgraded_to_get = true;
            }
            hop_sec_fetch_site = redirect_sec_fetch_site(hop_sec_fetch_site, &url, &next);
            hop_referer = hop_referer
                .as_deref()
                .and_then(|r| redirect_referer(r, &next));
            url = next;
        }
        Err(format!("redirect: more than {REDIRECTS_MAX} redirects"))
    }
}

impl Wire {
    /// One request. `timeout` bounds the wait for the response's head and
    /// any silence while its body arrives; `budget` (never less than
    /// `timeout`) bounds the whole exchange.
    fn send(
        &self,
        identity: &Identity,
        call: Call<'_>,
        budget: Duration,
    ) -> Result<Response, String> {
        let policy = self
            .policy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let request = prepare_request(&self.client, identity, &call, budget)?;
        let url_owned = call.url.to_string();
        let timeout = call.timeout;
        let cap = call.cap;
        let guard = self.guarded.clone();
        match &self.runtime {
            WireRuntime::Shared(handle) => {
                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                handle.spawn(async move {
                    let res = execute_prepared_request(
                        request, url_owned, timeout, budget, cap, policy, guard,
                    )
                    .await;
                    let _ = tx.send(res);
                });
                rx.recv()
                    .unwrap_or_else(|_| Err("request: shared wire worker dropped".to_string()))
            }
            WireRuntime::Owned(slot) => {
                let runtime = slot.as_ref().expect("a wire's runtime lives until drop");
                if tokio::runtime::Handle::try_current().is_ok() {
                    let client_fut = execute_prepared_request(
                        request, url_owned, timeout, budget, cap, policy, guard,
                    );
                    std::thread::scope(|scope| {
                        scope
                            .spawn(|| runtime.block_on(client_fut))
                            .join()
                            .unwrap_or_else(|_| Err("request: sync worker panicked".to_string()))
                    })
                } else {
                    runtime.block_on(execute_prepared_request(
                        request, url_owned, timeout, budget, cap, policy, guard,
                    ))
                }
            }
        }
    }
}

impl WireHandle {
    /// Execute a guarded subresource/module request asynchronously on the caller's
    /// Tokio runtime, sharing the wire's pooled HTTP/2 connections concurrently.
    pub async fn call_async(
        &self,
        identity: &Identity,
        call: OwnedCall,
    ) -> Result<Response, String> {
        let budget = call.timeout;
        let timeout = call.timeout.min(self.policy.request_max);
        let extra_refs: Vec<(&str, &str)> = call
            .extra
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let borrowed = Call {
            method: &call.method,
            url: &call.url,
            cookie: call.cookie.as_deref(),
            timeout,
            extra: &extra_refs,
            body: call.body.as_deref(),
            cap: call.cap.or(self.max_body),
            kind: call.kind,
        };
        let request = prepare_request(&self.client, identity, &borrowed, budget)?;
        let cap = borrowed.cap;
        execute_prepared_request(
            request,
            call.url,
            timeout,
            budget,
            cap,
            self.policy.clone(),
            self.guarded.clone(),
        )
        .await
    }
}

fn prepare_request(
    client: &wreq::Client,
    identity: &Identity,
    call: &Call<'_>,
    budget: Duration,
) -> Result<wreq::RequestBuilder, String> {
    let Call {
        method,
        url,
        cookie: cookie_header,
        timeout,
        extra,
        body,
        cap: _,
        kind,
    } = *call;
    let mut headers = HeaderMap::new();
    let put = |headers: &mut HeaderMap, name: &str, value: &str| {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.to_ascii_lowercase().as_bytes()),
            HeaderValue::from_str(value),
        ) {
            headers.insert(name, value);
        }
    };
    let emulation = identity.emulation();
    let explicit =
        kind == Kind::Subresource && identity.name.starts_with("chrome") && emulation.is_some();
    let mut order: Option<wreq::header::OrigHeaderMap> = None;
    if explicit {
        let defaults = &emulation.as_ref().expect("checked").headers;
        for name in [
            "user-agent",
            "sec-ch-ua",
            "sec-ch-ua-mobile",
            "sec-ch-ua-platform",
            "accept-language",
        ] {
            if let Some(value) = defaults.get(name).and_then(|value| value.to_str().ok()) {
                put(&mut headers, name, value);
            }
        }
        put(&mut headers, "accept-encoding", "gzip, deflate, br, zstd");
        put(&mut headers, "accept", "*/*");
        put(&mut headers, "priority", "u=1, i");
        for (name, value) in extra {
            put(&mut headers, name, value);
        }
        let late_origin = method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD");
        let known: Vec<&str> = CHROME_SUBRESOURCE_HEAD
            .iter()
            .chain(CHROME_SUBRESOURCE_TAIL.iter())
            .copied()
            .collect();
        let mut ordered = wreq::header::OrigHeaderMap::new();
        for name in CHROME_SUBRESOURCE_HEAD {
            ordered.insert(*name);
        }
        for (name, _) in extra {
            let lower = name.to_ascii_lowercase();
            if !known.contains(&lower.as_str()) && !lower.starts_with("sec-fetch-") {
                ordered.insert(lower);
            }
        }
        for name in CHROME_SUBRESOURCE_TAIL {
            if *name == "origin" && late_origin {
                continue;
            }
            ordered.insert(*name);
            if *name == "sec-fetch-dest" && late_origin {
                ordered.insert("origin");
            }
        }
        order = Some(ordered);
    } else {
        for (name, value) in identity.headers() {
            if kind == Kind::Subresource && NAVIGATION_ONLY.contains(&name) {
                continue;
            }
            put(&mut headers, name, value);
        }
        for (name, value) in extra {
            put(&mut headers, name, value);
        }
    }
    if let Some(cookies) = cookie_header {
        put(&mut headers, "cookie", cookies);
    }
    let mut request = client
        .request(
            wreq::Method::from_bytes(method.as_bytes())
                .map_err(|error| format!("request: {error}"))?,
            url,
        )
        .headers(headers)
        .timeout(budget.max(timeout) + WIRE_BACKSTOP_SLACK);
    if let Some(order) = order {
        request = request.default_headers(false).orig_headers(order);
    }
    if let Some(body) = body {
        request = request.body(body.to_vec()).header(
            HeaderName::from_bytes(b"content-length").unwrap(),
            HeaderValue::from_str(&body.len().to_string()).unwrap(),
        );
    }
    Ok(request)
}

async fn execute_prepared_request(
    request: wreq::RequestBuilder,
    url: String,
    timeout: Duration,
    budget: Duration,
    cap: Option<usize>,
    policy: Policy,
    guard: Option<Arc<Guard>>,
) -> Result<Response, String> {
    let started = Instant::now();
    let cancel = policy.cancel.clone();
    if cancel.as_ref().is_some_and(Cancel::is_cancelled) {
        return Err(CANCELLED.to_string());
    }
    let budget = budget.max(timeout);
    let received = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let progress = std::sync::Arc::clone(&received);
    let request_start = policy.request_start.clone();
    let response_head = policy.response_head.clone();
    let exchange = async move {
        let _permit = match &guard {
            Some(g) => {
                let permit = g.transfers.acquire().await.map_err(|_| "engine closed")?;
                if g.body_allowance() == 0 {
                    return Err("blocked: response byte budget spent".to_string());
                }
                Some(permit)
            }
            None => None,
        };
        if request_start.is_some_and(|start| !start(&url)) {
            return Err("budget: request ceiling reached".to_string());
        }
        let response = tokio::time::timeout(timeout, request.send())
            .await
            .map_err(|_| "timeout: operation timed out".to_string())?
            .map_err(|error| describe(&error))?;
        if let Some(info) = response.extensions().get::<wreq::tls::TlsInfo>() {
            if let Some(chain) = info.peer_certificate_chain() {
                if chain.into_iter().any(crate::ca_blocklist::blocked_der) {
                    return Err(
                        "tls: the certificate chain uses a CA key publicly known to be compromised"
                            .to_string(),
                    );
                }
            }
        }
        let status = response.status().as_u16();
        let version = format!("{:?}", response.version());
        let final_url = response.uri().to_string();
        let parsed = url::Url::parse(&final_url).map_err(|e| e.to_string())?;
        let cookies: Vec<SetCookie> = response
            .cookies()
            .map(|c| stored_cookie(&c, &parsed))
            .collect();
        let headers: Vec<(String, String)> = response
            .headers()
            .iter()
            .filter(|(name, _)| {
                guard.is_none() || !matches!(name.as_str(), "set-cookie" | "set-cookie2")
            })
            .filter_map(|(name, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|value| (name.as_str().to_string(), value.to_string()))
            })
            .collect();
        if let Some(observe) = response_head {
            observe(status, &final_url, &headers);
        }
        let cap = cap.unwrap_or(DOCUMENT_BODY_MAX);
        if response
            .content_length()
            .is_some_and(|len| len > cap as u64)
        {
            return Err(format!("body: response larger than {cap} bytes"));
        }
        let mut stream = response.bytes_stream();
        let mut collected: Vec<u8> = Vec::new();
        loop {
            let Ok(next) = tokio::time::timeout(timeout, stream.next()).await else {
                return Err(format!(
                    "timeout: the response went silent after {} bytes",
                    collected.len()
                ));
            };
            let Some(chunk) = next else {
                break;
            };
            let chunk = chunk.map_err(|error| describe(&error))?;
            if collected.len() + chunk.len() > cap {
                return Err(format!("body: response larger than {cap} bytes"));
            }
            if guard.as_ref().is_some_and(|g| !g.charge(chunk.len())) {
                return Err("blocked: response byte budget spent".to_string());
            }
            collected.extend_from_slice(&chunk);
            progress.store(collected.len(), std::sync::atomic::Ordering::Relaxed);
        }
        if let Some(g) = &guard {
            g.delivered(collected.len());
        }
        let (body, raw) = if is_binary_payload(&headers, &collected) {
            // Avoid allocating a 2–3x lossy UTF-8 string for large binary bodies
            // (PDFs, images, archives). Keep a tiny non-empty prefix so generic
            // contract checks see the body is present while `raw` holds the
            // exact payload bytes.
            let sample = &collected[..collected.len().min(256)];
            let mut preview = String::from_utf8_lossy(sample).into_owned();
            if !collected.is_empty() && preview.trim().is_empty() {
                preview.push_str("binary");
            }
            (preview, Some(collected))
        } else {
            match String::from_utf8(collected) {
                Ok(text) => (text, None),
                Err(error) => {
                    let bytes = error.into_bytes();
                    (String::from_utf8_lossy(&bytes).into_owned(), Some(bytes))
                }
            }
        };
        Ok::<_, String>((status, version, final_url, headers, body, cookies, raw))
    };
    let exchange = async move {
        tokio::time::timeout(budget, exchange)
            .await
            .unwrap_or_else(
                |_| match received.load(std::sync::atomic::Ordering::Relaxed) {
                    0 => Err("timeout: operation timed out".to_string()),
                    bytes => Err(format!(
                        "timeout: the transfer was still arriving after {bytes} bytes"
                    )),
                },
            )
    };
    let outcome = match cancel {
        Some(cancel) => tokio::select! {
            outcome = exchange => outcome,
            () = cancel.cancelled() => Err(CANCELLED.to_string()),
        },
        None => exchange.await,
    };
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    match outcome {
        Ok((status, version, url, headers, body, cookies, raw)) => Ok(Response {
            status,
            version,
            headers,
            body,
            url,
            elapsed_ms,
            cookies,
            raw,
        }),
        Err(error) => Err(error),
    }
}

/// How far past the exchange's own bound the HTTP client's timeout sits.
const WIRE_BACKSTOP_SLACK: Duration = Duration::from_secs(1);

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|delta| delta.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod describe_tests {
    use super::names_407;

    #[test]
    fn a_407_is_a_status_and_not_a_port() {
        assert!(names_407("proxy: 407 proxy authentication required"));
        assert!(names_407("unsuccessful tunnel (407)"));
        assert!(!names_407(
            "error sending request for uri (http://127.0.0.1:40789/)"
        ));
        assert!(!names_407("http://127.0.0.1:4070/"));
        assert!(!names_407("body of 14070 bytes"));
        assert!(!names_407("version 1.407"));
    }

    #[test]
    fn hop_cookie_enforces_path_boundaries_and_secure_flag() {
        use super::{hop_cookie_header, SetCookie};
        let set = vec![
            SetCookie {
                name: "docs".into(),
                value: "1".into(),
                domain: None,
                path: Some("/docs".into()),
                expires_unix: None,
                secure: false,
                http_only: false,
            },
            SetCookie {
                name: "sec".into(),
                value: "2".into(),
                domain: None,
                path: Some("/".into()),
                expires_unix: None,
                secure: true,
                http_only: true,
            },
        ];
        // /docsearch must not receive a Path=/docs cookie; http:// must not receive Secure.
        assert_eq!(
            hop_cookie_header(None, &set, "http://a.test/docsearch"),
            None
        );
        assert_eq!(
            hop_cookie_header(None, &set, "https://a.test/docs/guide").as_deref(),
            Some("docs=1; sec=2")
        );
    }

    #[test]
    fn redirect_chain_preserves_cookies_across_scheme_and_subdomain_hops_without_cross_site_leaks()
    {
        use super::{chain_cookie_header, chain_cookies_for_host, ChainCookie, SetCookie};
        let mk = |name: &str, value: &str, domain: Option<&str>, secure: bool| SetCookie {
            name: name.into(),
            value: value.into(),
            domain: domain.map(str::to_string),
            path: Some("/".into()),
            expires_unix: None,
            secure,
            http_only: false,
        };
        let mut chain = Vec::new();
        // 1. http -> https on same host keeps host-only cookie, rejects __Secure- on http.
        if let Some(c) =
            ChainCookie::from_hop("http://example.com/", mk("http_sid", "a1", None, false))
        {
            chain.push(c);
        }
        assert!(
            ChainCookie::from_hop(
                "http://example.com/",
                mk("__Secure-forged", "bad", None, true)
            )
            .is_none(),
            "plain HTTP hop must not mint __Secure- cookies"
        );
        // 2. apex -> www and auth -> www share Domain=.example.com cookie.
        if let Some(c) = ChainCookie::from_hop(
            "https://auth.example.com/login",
            mk("sso", "tok9", Some(".example.com"), true),
        ) {
            chain.push(c);
        }
        // Host-only cookie on auth.example.com must NOT leak to www.example.com.
        if let Some(c) = ChainCookie::from_hop(
            "https://auth.example.com/login",
            mk("auth_only", "priv", None, true),
        ) {
            chain.push(c);
        }

        assert_eq!(
            chain_cookie_header(None, &chain, "https://example.com/home").as_deref(),
            Some("http_sid=a1; sso=tok9")
        );
        assert_eq!(
            chain_cookie_header(None, &chain, "https://www.example.com/home").as_deref(),
            Some("sso=tok9")
        );
        // Plain HTTP must not receive Secure sso cookie.
        assert_eq!(
            chain_cookie_header(None, &chain, "http://www.example.com/home"),
            None
        );
        // Unrelated site receives nothing.
        assert_eq!(chain_cookie_header(None, &chain, "https://evil.org/"), None);

        let returned = chain_cookies_for_host(chain, "https://www.example.com/home");
        let names: Vec<&str> = returned.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["sso"]);
    }

    #[test]
    fn redirect_jar_compares_live_secure_scopes_before_forwarding_or_returning_changes() {
        use super::{chain_cookies_for_host, RedirectCookies, SetCookie};
        let cookie = |value: &str, path: &str, secure: bool| SetCookie {
            name: "sid".into(),
            value: value.into(),
            domain: Some(".example.com".into()),
            path: Some(path.into()),
            expires_unix: None,
            secure,
            http_only: true,
        };
        let mut chain = RedirectCookies::default();
        let target = "https://shop.example.com/docs/page";
        chain.receive(
            target,
            "chrome",
            vec![cookie("protected", "/docs", true)],
            true,
        );
        let mut child = cookie("blocked", "/docs/page", false);
        child.domain = None;
        chain.receive(
            "http://shop.example.com/",
            "chrome",
            vec![
                child,
                cookie("broader", "/", false),
                cookie("other", "/docsearch", false),
            ],
            true,
        );
        let jar = chain.jar().unwrap();
        assert_eq!(
            jar.cookie_header_for(target, "chrome").as_deref(),
            Some("sid=protected; sid=broader")
        );
        assert_eq!(
            jar.cookie_header_for("http://shop.example.com/docsearch", "chrome")
                .as_deref(),
            Some("sid=other; sid=broader")
        );
        chain.receive(
            target,
            "chrome",
            vec![cookie("updated", "/docs", false)],
            false,
        );
        let accepted = chain_cookies_for_host(chain.accepted, target);
        assert_eq!(
            accepted
                .iter()
                .map(|c| c.value.as_str())
                .collect::<Vec<_>>(),
            ["protected", "broader", "other", "updated"]
        );
    }

    #[test]
    fn redirect_keeps_distinct_cookie_scopes_with_the_same_name_and_path() {
        let mut chain = super::RedirectCookies::default();
        let target = "https://shop.example.com/";
        let host = super::SetCookie {
            name: "lang".into(),
            value: "local".into(),
            domain: None,
            path: Some("/".into()),
            expires_unix: None,
            secure: true,
            http_only: false,
        };
        let domain = super::SetCookie {
            value: "shared".into(),
            domain: Some(".example.com".into()),
            secure: false,
            ..host.clone()
        };
        chain.receive(target, "chrome", vec![host], true);
        chain.receive("https://example.com/", "chrome", vec![domain], true);
        let jar = chain.jar().unwrap();
        assert_eq!(
            jar.cookie_header_for(target, "chrome").as_deref(),
            Some("lang=local; lang=shared")
        );
        assert_eq!(
            jar.cookie_header_for("http://shop.example.com/", "chrome")
                .as_deref(),
            Some("lang=shared")
        );
    }

    #[test]
    fn redirect_headers_downgrade_sec_fetch_site_and_referer_monotonically() {
        use super::{redirect_referer, redirect_sec_fetch_site};
        assert_eq!(
            redirect_sec_fetch_site(
                Some("same-origin"),
                "https://a.example.com/start",
                "https://b.example.com/next"
            ),
            Some("same-site")
        );
        assert_eq!(
            redirect_sec_fetch_site(
                Some("same-site"),
                "https://b.example.com/next",
                "https://other.org/target"
            ),
            Some("cross-site")
        );
        // Never upgrades back to same-origin even if redirected back.
        assert_eq!(
            redirect_sec_fetch_site(
                Some("cross-site"),
                "https://other.org/target",
                "https://a.example.com/done"
            ),
            Some("cross-site")
        );
        assert_eq!(
            redirect_referer(
                "https://a.example.com/secret/path",
                "http://a.example.com/next"
            ),
            None
        );
        assert_eq!(
            redirect_referer(
                "https://a.example.com/secret/path",
                "https://other.org/next"
            )
            .as_deref(),
            Some("https://a.example.com/")
        );
    }
}
