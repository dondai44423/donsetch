//! The fetch layer as a library: carried identity and state, and a challenge
//! engine that runs the site's own program in-process (V8) when a wall demands it.
//! No browser is linked and none is launched.
//!
//! The entry point is [`Session`]: `Session::fetch(&Request) -> Outcome`. It is
//! `Send + Sync` and blocking; an async caller runs it under
//! `tokio::task::spawn_blocking`. Concurrent calls each get a [`fetch::Worker`]
//! (its own clients and a snapshot of the learned state) and fold what they
//! learned back into the session's state, which is written to disk once per
//! call when the session persists.

mod ca_blocklist;
pub mod cache;
mod challenge;
pub mod classify;
pub mod contract;
mod datapath;
pub mod engine;
mod engine_cookies;
pub mod envelope;
pub mod fetch;
mod http;
pub mod hydrate;
pub mod identity;
pub mod mine;
mod splash;
pub mod state;
mod synthesize;
mod webcrypto;

#[cfg(test)]
mod cache_tests;
#[cfg(test)]
mod content_tests;
#[cfg(test)]
mod engine_tests;
#[cfg(test)]
mod fixture_tests;
#[cfg(test)]
mod redirect_tests;
#[cfg(test)]
mod replay_tests;
#[cfg(test)]
mod revalidation_tests;
#[cfg(test)]
mod session_tests;
#[cfg(test)]
mod surface_tests;
#[cfg(test)]
mod testkit;

pub use classify::{Class, Wall};
pub use contract::Contract;
pub use fetch::{Attempt, ContractProof, CookieProof, Outcome};
pub use http::{
    add_trust_pem, base64, default_hop, proxy_url, Cancel, Hop, HopGuard, Kind, Policy,
    RequestStart, ResponseHead, CANCELLED, DOCUMENT_BODY_MAX, REDIRECTS_MAX,
};
pub use mine::{BlueprintKind, MinedContract};

use std::sync::Mutex;
use std::time::Duration;

/// One URL to fetch and the policy for it.
#[derive(Clone, Debug)]
pub struct Request {
    pub url: String,
    /// Force one identity by name (`identity::names()`); `None` lets the session
    /// choose from what this origin and its vendor have accepted before.
    pub identity: Option<String>,
    /// Egress proxy URL (`http://user:pass@host:port`, `socks5://...`); the
    /// challenge engine leaves through it too. `None` is a direct connection,
    /// whatever proxy the environment names.
    pub proxy: Option<String>,
    /// Spend and earn learned state (scores, cookies, credentials). Off is a
    /// cold probe: nothing is read from or written to the session's state.
    pub learn: bool,
    /// Wall-clock budget for the encounter, challenge included.
    pub deadline: Duration,
    /// What the answer must contain; `None` accepts any verified document.
    pub contract: Option<Contract>,
    /// Keep the final response's body, headers and bytes on the outcome.
    pub keep_body: bool,
    /// Minimum spacing between two requests to one origin.
    pub pace: Duration,
    /// Use the page cache: a fresh page is served without a request, a stale
    /// one is revalidated. Ignored on a cold probe (`learn: false`).
    pub cache: bool,
    /// Ask the server even when the cached page is fresh.
    pub revalidate: bool,
    /// Redirects (followed or not; every hop asked of the caller's guard before
    /// it is dialed) and the headers a navigation carries besides the identity's
    /// own (a link's `referer` and `sec-fetch-site`).
    pub policy: Policy,
    /// The explicit private-egress opt-out for the engine's network guard.
    /// Production passes `false`; a deliberate private read passes `true`.
    pub allow_private: bool,
    /// Replay no saved contract: the page itself is loaded. Saved contracts stay
    /// ([`Session::settle_replay_off`] removes them); a newly mined one is saved
    /// as usual.
    pub replay_off: bool,
}

impl Request {
    fn proof(url: &str, allow_private: bool, deadline: std::time::Duration) -> Self {
        Self {
            allow_private,
            deadline,
            ..Self::new(url)
        }
    }

    /// A learning, direct fetch that keeps the body.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            identity: None,
            proxy: None,
            learn: true,
            deadline: Duration::from_millis(15_000),
            contract: None,
            keep_body: true,
            pace: Duration::from_millis(900),
            cache: true,
            revalidate: false,
            policy: Policy::default(),
            allow_private: false,
            replay_off: false,
        }
    }
}

/// One request exactly as described: no identity search, no page cache, no
/// engine. For a resource the caller already knows how to ask for (an API, a
/// search page, a file), where the answer is the reply, whatever it is.
#[derive(Clone, Debug)]
pub struct Once {
    pub url: String,
    /// HTTP method (`None` defaults to `"GET"`).
    pub method: Option<String>,
    /// The identity to present (`identity::names()`); `None` is `chrome-local`,
    /// the reference browser's own.
    pub identity: Option<String>,
    pub proxy: Option<String>,
    /// A page load or a page's own request (an API call, a script, an image):
    /// they carry different fetch metadata, and a subresource sends none of a
    /// navigation's own headers.
    pub kind: Kind,
    /// Sent over the identity's own headers (a subresource's fetch metadata, a
    /// conditional, a referer). On `plain`, a `user-agent` here is the client.
    pub headers: Vec<(String, String)>,
    /// Spend and keep this identity's cookies for the URL's host.
    pub cookies: bool,
    /// The request body (a form POST's fields); `None` sends none.
    pub body: Option<Vec<u8>>,
    /// The whole request, redirects included.
    pub timeout: Duration,
    /// Refuse a body larger than this (default: [`DOCUMENT_BODY_MAX`]).
    pub cap: Option<usize>,
    pub policy: Policy,
    /// Allow dialing private/loopback addresses on direct connections.
    /// Production leaves this `false`; explicit private-egress opt-ins and
    /// local test fixtures set `true`.
    pub allow_private: bool,
    /// Force HTTP/1.1 (disables HTTP/2 ALPN/ALPS negotiation). Used for origins
    /// such as Yahoo Search that close HTTP/2 connections with protocol errors
    /// or empty 500s on slow/proxied routes (#494).
    pub http1_only: bool,
}

impl Once {
    /// A GET navigation as `chrome-local`, no cookies, direct, 15 s.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            method: None,
            identity: None,
            proxy: None,
            kind: Kind::Navigate,
            headers: Vec::new(),
            cookies: false,
            body: None,
            timeout: Duration::from_secs(15),
            cap: None,
            policy: Policy {
                request_max: Duration::MAX,
                ..Policy::default()
            },
            allow_private: false,
            http1_only: false,
        }
    }
}

/// What one request came back with.
#[derive(Clone, Debug)]
pub struct Reply {
    pub status: u16,
    /// The URL that answered (after the redirects followed).
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// Unexpired `(name, value)` cookies accumulated for the final origin across
    /// all hops of this request (last value wins per cookie name).
    pub cookies: Vec<(String, String)>,
    pub bytes: Vec<u8>,
    pub identity: &'static str,
    pub version: String,
    pub elapsed_ms: f64,
}

/// The state file as this session last read or wrote it, and which version of
/// the file that was.
#[derive(Default)]
struct Disk {
    base: state::State,
    stamp: Option<state::FileStamp>,
}

/// A fetching session: learned state and the page cache shared by every call,
/// workers pooled.
pub struct Session {
    state: Mutex<state::State>,
    /// The state file as last read or written: what a save merges from, so two
    /// processes on one file keep each other's learning.
    disk: Mutex<Disk>,
    idle: Mutex<Vec<fetch::Worker>>,
    pool: std::sync::Arc<http::SharedPool>,
    cache: std::sync::Arc<cache::PageCache>,
    /// The state file, when the session persists.
    path: Option<std::path::PathBuf>,
}

/// Maximum warm idle workers kept pooled per session: keeps warm HTTP/2
/// connection pools ready for steady traffic while reclaiming burst workers
/// (and their Tokio runtimes + BoringSSL client contexts) after parallel
/// searches, batch fetches, or crawls.
const MAX_IDLE_WORKERS: usize = 4;

fn return_worker(idle: &Mutex<Vec<fetch::Worker>>, worker: fetch::Worker) {
    let mut pool = lock(idle);
    if pool.len() < MAX_IDLE_WORKERS {
        pool.push(worker);
    }
    // Excess burst workers drop outside the lock once `worker` goes out of scope.
}

/// Counts reported by `Session::reset_host_opts` / `reset_host_contracts` (#496).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct HostResetCounts {
    pub cookies_removed: usize,
    pub cookies_kept: usize,
    pub contracts_removed: usize,
}

impl Session {
    /// `persist` keeps state at the default path ([`state::state_path`]): loaded
    /// now, written after every learning call. Otherwise state and page cache
    /// live in memory, for the session's life.
    pub fn new(persist: bool) -> Self {
        match persist.then(state::state_path).flatten() {
            Some(path) => Self::at(path),
            None => Self::build(None),
        }
    }

    /// A persisting session whose state is the file `path`; its page cache is
    /// the `pages` directory beside it. Processes sharing one path merge what
    /// they learn.
    pub fn at(path: impl Into<std::path::PathBuf>) -> Self {
        Self::build(Some(path.into()))
    }

    fn build(path: Option<std::path::PathBuf>) -> Self {
        let state = path
            .as_deref()
            .map(state::State::load_from)
            .unwrap_or_default();
        let cache = match path.as_deref().and_then(std::path::Path::parent) {
            Some(dir) => cache::PageCache::on_disk(dir.join("pages")),
            None => cache::PageCache::in_memory(),
        };
        let stamp = path.as_deref().and_then(state::FileStamp::of);
        Self {
            disk: Mutex::new(Disk {
                base: state.clone(),
                stamp,
            }),
            state: Mutex::new(state),
            idle: Mutex::new(Vec::new()),
            pool: std::sync::Arc::new(http::SharedPool::new()),
            cache: std::sync::Arc::new(cache),
            path,
        }
    }

    /// The page cache this session reads and writes.
    pub fn cache(&self) -> &cache::PageCache {
        &self.cache
    }

    /// The cached copy of `url` as `identity` through `proxy` stores it, if any.
    pub fn cache_entry(
        &self,
        identity: &str,
        proxy: Option<&str>,
        url: &str,
    ) -> Option<cache::Entry> {
        self.cache.get(&cache::key(identity, proxy, url))
    }

    /// Forget every cached page (learned state is kept).
    pub fn clear_cache(&self) {
        self.cache.clear();
    }

    /// Fetch one URL. Blocking: call it from a thread, or `spawn_blocking`.
    pub fn fetch(&self, request: &Request) -> Outcome {
        let mut options = fetch::Options {
            capture_body: request.keep_body,
            deadline: request.deadline,
            contract: request.contract.clone(),
            persist: request.learn,
            identity: request.identity.clone(),
            proxy: request.proxy.clone(),
            pace_ms: request.pace.as_millis() as i64,
            cache: request.cache,
            revalidate: request.revalidate,
            policy: request.policy.clone(),
            allow_private: request.allow_private,
            ..fetch::Options::default()
        };
        // The engine shares the encounter's deadline: a mint never outlives it.
        options.engine.wall = options.engine.wall.min(request.deadline);

        let mut worker = lock(&self.idle).pop().unwrap_or_else(|| {
            fetch::Worker::learning_pooled(
                state::State::default(),
                std::sync::Arc::clone(&self.cache),
                std::sync::Arc::clone(&self.pool),
            )
        });
        let before = if request.learn {
            lock(&self.state).clone()
        } else {
            state::State::default()
        };
        worker.swap_state(before.clone());
        worker.replay_off = request.replay_off;
        let outcome = worker.fetch(&request.url, &options);
        let after = worker.swap_state(state::State::default());
        if request.learn {
            self.learn(&before, &after);
        }
        return_worker(&self.idle, worker);
        outcome
    }

    /// One request as described by `once`. Blocking. With `once.cookies`, the
    /// identity's cookies for the host are sent and what the reply sets is kept
    /// (and written, when the session persists). Errors are one line whose
    /// prefix names the class: `timeout:`, `dns:`, `tls:`, `proxy:`, `connect:`,
    /// `body:`, `request:`, `redirect:`, `denied:`, `identity:`.
    pub fn once(&self, once: &Once) -> Result<Reply, String> {
        let mut worker = lock(&self.idle).pop().unwrap_or_else(|| {
            fetch::Worker::learning_pooled(
                state::State::default(),
                std::sync::Arc::clone(&self.cache),
                std::sync::Arc::clone(&self.pool),
            )
        });
        let before = if once.cookies {
            lock(&self.state).clone()
        } else {
            state::State::default()
        };
        worker.swap_state(before.clone());
        let reply = worker.once(once);
        let after = worker.swap_state(state::State::default());
        if once.cookies {
            self.learn(&before, &after);
        }
        return_worker(&self.idle, worker);
        reply
    }

    /// Fold what one call learned (`before` → `after`) into the shared state,
    /// and write it when the session persists. Saves are taken in turn (the
    /// disk lock, always before the state's), but the file is written outside
    /// the shared state's lock, so other calls start while one saves; what the
    /// merge brings back (another process's learning, pruning) is folded in
    /// after, over whatever they learned meanwhile.
    fn learn(&self, before: &state::State, after: &state::State) {
        let Some(path) = &self.path else {
            lock(&self.state).absorb(before, after);
            return;
        };
        let mut disk = lock(&self.disk);
        let snapshot = {
            let mut shared = lock(&self.state);
            shared.absorb(before, after);
            shared.clone()
        };
        let (merged, stamp) = snapshot.save_merged_known(&disk.base, path, disk.stamp);
        lock(&self.state).absorb(&snapshot, &merged);
        *disk = Disk {
            base: merged,
            stamp,
        };
    }

    /// The names of the cookies `identity` holds for `host` (unexpired). A
    /// caller reads whether a session-shaped cookie exists, never its value.
    pub fn cookie_names(&self, host: &str, identity: &str) -> Vec<String> {
        lock(&self.state)
            .spendable(&host.to_ascii_lowercase(), identity)
            .into_iter()
            .map(|cookie| cookie.name)
            .collect()
    }

    /// A copy of what the session has learned so far.
    pub fn state(&self) -> state::State {
        lock(&self.state).clone()
    }

    /// Store cookies harvested outside this session's own wire — a browser
    /// render — for `(host, identity)`, and write them when the session
    /// persists. What is stored is what that identity's next request sends, so
    /// the caller proves them with a real request (see [`Session::forget_cookies`]
    /// for the failure path) rather than trusting the render's word.
    pub fn learn_cookies(&self, host: &str, identity: &str, cookies: Vec<state::StoredCookie>) {
        if cookies.is_empty() {
            return;
        }
        let host = host.to_ascii_lowercase();
        self.mutate(move |state| state.store_cookies(&host, identity, cookies));
    }

    /// Drop every cookie `identity` holds for `host`: a harvested set whose
    /// proof did not hold is worse than none.
    pub fn forget_cookies(&self, host: &str, identity: &str) {
        let host = host.to_ascii_lowercase();
        self.mutate(move |state| state.forget_cookies(&host, identity));
    }

    /// Remember `identity` as the preferred first-contact identity for `host`
    /// once harvested cookies have been proven on a real local request.
    pub fn prefer_identity(&self, host: &str, identity: &str) {
        let host = host.to_ascii_lowercase();
        let identity = identity.to_string();
        self.mutate(move |state| {
            state.origin_mut(&host).chosen = Some(identity);
        });
    }

    /// Store a request contract mined outside this session's own lane — from a
    /// browser render — and write it when the session persists. Marks the host's
    /// route as `"replay"` so the next encounter tries the mined contract before
    /// hitting a walled HTML shell; the replay path verifies it structurally on
    /// every use and drops it on a break, so a stale contract costs one request,
    /// never a wrong answer.
    pub fn learn_contract(&self, contract: MinedContract) {
        let host = contract.host.to_ascii_lowercase();
        self.mutate(move |state| {
            state.store_contract(contract);
            state.origin_mut(&host).route = Some("replay".into());
        });
    }

    /// True when the session holds a mined request contract matching `(host, url)`.
    pub fn has_contract_for(&self, host: &str, url: &str) -> bool {
        let host = host.to_ascii_lowercase();
        lock(&self.state).contract_any(&host, url).is_some()
    }

    /// Finish a read of `url` made with [`Request::replay_off`] that ended on
    /// `final_url`; `before` is [`Session::state`] from before it. With `loaded`
    /// (the page was read as content), remove the contracts a later read of these
    /// URLs could replay, except those saved since `before`. Returns what became of
    /// them: `saved`, `dropped`, `kept` or `none`.
    pub fn settle_replay_off(
        &self,
        before: &state::State,
        url: &str,
        final_url: &str,
        loaded: bool,
    ) -> &'static str {
        let host = |raw: &str| {
            url::Url::parse(raw)
                .ok()
                .and_then(|parsed| parsed.host_str().map(str::to_ascii_lowercase))
                .unwrap_or_default()
        };
        // The same pairs of host and page in which a replay looks for a contract.
        let pages = [
            (host(url), url),
            (host(final_url), final_url),
            (host(url), final_url),
        ];
        let (mut saved, mut older) = (false, false);
        self.mutate(|state| {
            for (host, page) in &pages {
                let Some(origin) = state.origin_get_mut(host) else {
                    continue;
                };
                let known = before.origins.get(host).map(|origin| &origin.contracts);
                origin.contracts.retain(|contract| {
                    if contract.fill(page).is_none() {
                        return true;
                    }
                    // A replay in another call changes only the counters.
                    let new = !known.into_iter().flatten().any(|known| {
                        known.identity == contract.identity
                            && known.shape == contract.shape
                            && known.mined_unix == contract.mined_unix
                    });
                    saved |= new;
                    older |= !new;
                    new || !loaded
                });
            }
            if loaded && older && !saved {
                for (host, _) in &pages {
                    if let Some(origin) = state.origin_get_mut(host) {
                        origin.route.take_if(|route| route == "replay");
                    }
                }
            }
        });
        match (saved, older) {
            (true, _) => "saved",
            (_, true) if loaded => "dropped",
            (_, true) => "kept",
            _ => "none",
        }
    }

    /// Clear all cookies and replay contracts stored for `host` (used by
    /// `donsetch browser reset [host]`), persisting when the session persists.
    pub fn reset_host(&self, host: &str) {
        let _ = self.reset_host_opts(host, false);
    }

    /// Clear learned contracts and (unless `keep_cookies`) cookies for `host`,
    /// returning exact counts of what was removed vs preserved (#496).
    pub fn reset_host_opts(&self, host: &str, keep_cookies: bool) -> HostResetCounts {
        let host = host.to_ascii_lowercase();
        let out = std::sync::Arc::new(Mutex::new(HostResetCounts::default()));
        let out_c = std::sync::Arc::clone(&out);
        self.mutate(move |state| {
            let contracts_removed = state.forget_contracts_for_host(&host);
            let (cookies_removed, cookies_kept) = if keep_cookies {
                (0, state.count_cookies_for_host(&host))
            } else {
                (state.forget_all_cookies_for_host(&host), 0)
            };
            *lock(&out_c) = HostResetCounts {
                cookies_removed,
                cookies_kept,
                contracts_removed,
            };
        });
        let counts = *lock(&out);
        counts
    }

    /// Clear only mined replay contracts for `host`, leaving all cookies intact (#496).
    pub fn reset_host_contracts(&self, host: &str) -> HostResetCounts {
        self.reset_host_opts(host, true)
    }

    /// Clear all mined replay contracts across every origin, leaving all cookies
    /// intact (#496).
    pub fn reset_all_contracts(&self) -> HostResetCounts {
        let out = std::sync::Arc::new(Mutex::new(HostResetCounts::default()));
        let out_c = std::sync::Arc::clone(&out);
        self.mutate(move |state| {
            let contracts_removed = state.forget_all_contracts();
            let cookies_kept: usize = state
                .cookies
                .values()
                .flat_map(|per_id| per_id.values())
                .map(Vec::len)
                .sum();
            *lock(&out_c) = HostResetCounts {
                cookies_removed: 0,
                cookies_kept,
                contracts_removed,
            };
        });
        let counts = *lock(&out);
        counts
    }

    /// Count mined replay contracts currently stored for `host`.
    pub fn contract_count_for_host(&self, host: &str) -> usize {
        lock(&self.state).count_contracts_for_host(host)
    }

    /// Count cookies currently stored for `host` (including covering parent domains).
    pub fn cookie_count_for_host(&self, host: &str) -> usize {
        lock(&self.state).count_cookies_for_host(host)
    }

    /// Inventory of `(cookies, contracts)` per host currently stored in this session.
    pub fn host_inventory(&self) -> std::collections::BTreeMap<String, (usize, usize)> {
        lock(&self.state).host_inventory()
    }

    /// Prove candidate cookies in complete isolation (cloned worker state; never
    /// mutates the live shared jar). Returns a [`CookieProof`] checked against
    /// the generic content contract (`Class::Content`).
    pub fn prove_cookies(
        &self,
        url: &str,
        host: &str,
        identity: &str,
        cookies: &[state::StoredCookie],
        allow_private: bool,
        timeout: std::time::Duration,
    ) -> CookieProof {
        self.prove_cookies_via(
            &Request::proof(url, allow_private, timeout),
            host,
            identity,
            cookies,
        )
    }

    /// Test cookies using the document's route, URL guard and deadline.
    pub fn prove_cookies_via(
        &self,
        request: &Request,
        host: &str,
        identity: &str,
        cookies: &[state::StoredCookie],
    ) -> CookieProof {
        self.with_proof_worker(|worker| worker.prove_cookies_via(request, host, identity, cookies))
    }

    /// Prove a mined contract against the session's current cookie jar (plus any
    /// candidate `extra_cookies` on the isolated worker snapshot) with one
    /// bounded plain-HTTP call before deciding whether to store it.
    pub fn prove_contract(
        &self,
        doc_url: &str,
        contract: &MinedContract,
        extra_cookies: &[state::StoredCookie],
        allow_private: bool,
        timeout: std::time::Duration,
    ) -> ContractProof {
        self.prove_contract_via(
            &Request::proof(doc_url, allow_private, timeout),
            contract,
            extra_cookies,
        )
    }

    /// Test a saved request using the document's route, URL guard and deadline.
    pub fn prove_contract_via(
        &self,
        request: &Request,
        contract: &MinedContract,
        extra_cookies: &[state::StoredCookie],
    ) -> ContractProof {
        self.with_proof_worker(|worker| worker.prove_contract_via(request, contract, extra_cookies))
    }

    fn with_proof_worker<T>(&self, run: impl FnOnce(&mut fetch::Worker) -> T) -> T {
        let mut worker = lock(&self.idle).pop().unwrap_or_else(|| {
            fetch::Worker::learning_pooled(
                state::State::default(),
                std::sync::Arc::clone(&self.cache),
                std::sync::Arc::clone(&self.pool),
            )
        });
        let snapshot = lock(&self.state).clone();
        worker.swap_state(snapshot);
        let proof = run(&mut worker);
        let _ = worker.swap_state(state::State::default());
        return_worker(&self.idle, worker);
        proof
    }

    /// Apply one change to the shared state the way a learning call does:
    /// diff against the prior copy, fold in, and write when persisting.
    fn mutate(&self, change: impl FnOnce(&mut state::State)) {
        let before = lock(&self.state).clone();
        let mut after = before.clone();
        change(&mut after);
        self.learn(&before, &after);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
