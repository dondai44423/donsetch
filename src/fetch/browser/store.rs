//! Rendered pages kept for the next read.
//!
//! A render is expensive (a browser start and a page load), so what it produced
//! is kept: the live DOM, the moment it was taken, and the window it may be
//! served for. The next read of that URL inside the window answers from the
//! stored render in microseconds and says so — `transport: browser:cache` and
//! the age of the snapshot — instead of starting a browser again.
//!
//! This is not a lie about freshness. A rendered page is a snapshot by nature:
//! the window is bounded by configuration, the age travels with every answer,
//! and a read that asks for live data (`since_last`, a revalidation) bypasses
//! this store entirely. What it replaces is a second render, not a second read.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Hard cap on stored renders on disk so `<cache>/browser/renders` never grows
/// without bound across long sessions.
const RENDER_CAP: usize = 256;
/// Maximum HTML size for one cached render snapshot (8 MiB).
const STORE_HTML_MAX: usize = 8 * 1024 * 1024;
/// Total on-disk byte budget for `<cache>/browser/renders` (64 MiB).
const STORE_DISK_BUDGET: u64 = 64 * 1024 * 1024;
/// Minimum interval between best-effort directory sweeps.
const SWEEP_INTERVAL_SECS: u64 = 60;

/// One stored render.
pub struct Cached {
    pub html: String,
    /// Canonical post-redirect URL recorded when this snapshot was rendered
    /// (preserves relative link resolution on cache hits).
    pub final_url: String,
    /// When the render was taken (unix seconds).
    pub at: u64,
    pub age_secs: u64,
}

fn root() -> PathBuf {
    crate::paths::cache_dir().join("browser").join("renders")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Strip `#fragment` before hashing or matching cache keys: fragments are
/// client-side only and never change what the server renders.
pub fn canonical_url(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

/// Stable URL and locale key shared by snapshots and per-host TTL learning.
/// The separator also invalidates old entries of unknown language.
pub fn url_hash(url: &str) -> u64 {
    let url = canonical_url(url);
    let locale = crate::fetch::layer::active_locale().unwrap_or_default();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in url.bytes().chain([0]).chain(locale.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash.max(1)
}

/// The stored URL and locale are also checked on read in case of a collision.
fn name(url: &str) -> String {
    let url = canonical_url(url);
    format!("{:016x}-{:x}.json", url_hash(url), url.len())
}

/// Read the previous `(rendered_at, text_hash)` recorded for `url` (even if
/// expired), so per-host adaptive `render_ttl` learns accurately across ALL
/// URLs on multi-page hosts instead of only the last single URL rendered.
pub fn previous_observation(url: &str) -> Option<(u64, u64)> {
    let canon = canonical_url(url);
    let raw = std::fs::read(root().join(name(canon))).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    if !matches_snapshot(&value, canon) {
        return None;
    }
    let at = value.get("at").and_then(serde_json::Value::as_u64)?;
    let text_hash = value.get("text_hash").and_then(serde_json::Value::as_u64)?;
    (at > 0 && text_hash != 0).then_some((at, text_hash))
}

fn matches_snapshot(value: &serde_json::Value, url: &str) -> bool {
    value["schema"] == 3
        && value["url"] == url
        && value
            .get("locale")
            .is_some_and(|stored| match crate::fetch::layer::active_locale() {
                Some(locale) => stored.as_str() == Some(locale.as_str()),
                None => stored.is_null(),
            })
}

/// The stored render of `url`, when it is still inside `ttl_secs`.
pub fn fresh(url: &str, ttl_secs: u64) -> Option<Cached> {
    if ttl_secs == 0 {
        return None;
    }
    let canon = canonical_url(url);
    let path = root().join(name(canon));
    let raw = std::fs::read(&path).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    if !matches_snapshot(&value, canon) {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    let at = value.get("at").and_then(serde_json::Value::as_u64)?;
    let age = now().saturating_sub(at);
    // The page's own window, learned per host when it is known, never longer than
    // the configured ceiling.
    let window = value
        .get("ttl_secs")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(ttl_secs)
        .min(ttl_secs);
    if age > window {
        return None;
    }
    let final_url = value
        .get("final_url")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(canon)
        .to_string();
    let verified_redirect = value
        .get("verified_redirect")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    // Defense-in-depth (#493): refuse to serve a cached snapshot whose final URL
    // belongs to a different registrable domain unless it was recorded as a
    // verified redirect, or whose final URL is non-HTTP(S).
    if !cache_urls_compatible(canon, &final_url, verified_redirect) {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    // Best-effort LRU touch so hot snapshots stay ahead of cold ones on sweep.
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&path) {
        let _ = file.set_modified(SystemTime::now());
    }
    Some(Cached {
        html: value
            .get("html")
            .and_then(serde_json::Value::as_str)?
            .to_string(),
        final_url,
        at,
        age_secs: age,
    })
}

/// True when `final_url` is safe to cache or serve under `requested_url`:
/// both must be HTTP(S), and if their registrable domains differ then the
/// caller must have verified a genuine redirect chain (#493).
fn cache_urls_compatible(requested_url: &str, final_url: &str, verified_redirect: bool) -> bool {
    let Some(req_site) = super::render::registrable_site(requested_url) else {
        return false;
    };
    let Some(fin_site) = super::render::registrable_site(final_url) else {
        return false;
    };
    req_site == fin_site || verified_redirect
}

/// Store the render of `url`. Best-effort: a read that cannot store is still a
/// correct read. Refuses to cache an unverified cross-site `final_url` (#493).
pub fn put(url: &str, final_url: Option<&str>, html: &str, text_hash: Option<u64>, ttl_secs: u64) {
    put_verified(url, final_url, html, text_hash, ttl_secs, false);
}

/// Store the render of `url`, recording whether a cross-site `final_url` was
/// verified as a genuine redirect from `url`.
pub fn put_verified(
    url: &str,
    final_url: Option<&str>,
    html: &str,
    text_hash: Option<u64>,
    ttl_secs: u64,
    verified_redirect: bool,
) {
    if ttl_secs == 0 || html.is_empty() || html.len() > STORE_HTML_MAX {
        return;
    }
    let canon = canonical_url(url);
    let landed = final_url.unwrap_or(canon);
    if !cache_urls_compatible(canon, landed, verified_redirect) {
        return;
    }
    let dir = root();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let body = serde_json::json!({
        "schema": 3,
        "locale": crate::fetch::layer::active_locale(),
        "url": canon,
        "final_url": landed,
        "verified_redirect": verified_redirect,
        "at": now(),
        "ttl_secs": ttl_secs,
        "text_hash": text_hash.unwrap_or(0),
        "html": html,
    });
    let Ok(bytes) = serde_json::to_vec(&body) else {
        return;
    };
    write_private(&dir.join(name(canon)), &bytes);
    maybe_sweep(&dir);
}

/// 0600: a stored render is a page the operator read. Per-write unique tmp name
/// prevents concurrent lanes or processes from clobbering each other's temp file.
fn write_private(path: &Path, bytes: &[u8]) {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}.{seq}.tmp", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut open = match opts.open(&tmp) {
        Ok(file) => file,
        Err(_) => return,
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = open.set_permissions(std::fs::Permissions::from_mode(0o600));
    }
    use std::io::Write as _;
    if open.write_all(bytes).is_err() {
        drop(open);
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    drop(open);
    let mut renamed = false;
    for attempt in 0..4 {
        if std::fs::rename(&tmp, path).is_ok() {
            renamed = true;
            break;
        }
        if !cfg!(windows) || attempt == 3 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(15 * (attempt + 1)));
    }
    if !renamed {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Best-effort periodic sweep keeping at most `RENDER_CAP` stored renders on disk.
fn maybe_sweep(dir: &Path) {
    static LAST_SWEEP: AtomicU64 = AtomicU64::new(0);
    let current = now();
    let prev = LAST_SWEEP.load(Ordering::Relaxed);
    if current.saturating_sub(prev) < SWEEP_INTERVAL_SECS
        || LAST_SWEEP
            .compare_exchange(prev, current, Ordering::AcqRel, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut live: Vec<(u64, u64, PathBuf)> = Vec::new();
    let mut total_bytes: u64 = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let meta = entry.metadata().ok();
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let modified = meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        total_bytes = total_bytes.saturating_add(size);
        live.push((modified, size, path));
    }
    if live.len() <= RENDER_CAP && total_bytes <= STORE_DISK_BUDGET {
        return;
    }
    // Evict expired snapshots first so stale entries never displace fresh ones.
    let mut still_fresh: Vec<(u64, u64, PathBuf)> = Vec::with_capacity(live.len());
    let mut fresh_bytes: u64 = 0;
    for (modified, size, path) in live {
        let expired = std::fs::read(&path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok())
            .is_some_and(|v| {
                let at = v.get("at").and_then(serde_json::Value::as_u64).unwrap_or(0);
                let ttl = v
                    .get("ttl_secs")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0);
                current.saturating_sub(at) > ttl
            });
        if expired {
            let _ = std::fs::remove_file(&path);
        } else {
            fresh_bytes = fresh_bytes.saturating_add(size);
            still_fresh.push((modified, size, path));
        }
    }
    if still_fresh.len() <= RENDER_CAP && fresh_bytes <= STORE_DISK_BUDGET {
        return;
    }
    still_fresh.sort_unstable_by_key(|(t, _, _)| *t);
    let mut kept_count = still_fresh.len();
    for (_, size, path) in &still_fresh {
        if kept_count <= RENDER_CAP && fresh_bytes <= STORE_DISK_BUDGET {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            kept_count = kept_count.saturating_sub(1);
            fresh_bytes = fresh_bytes.saturating_sub(*size);
        }
    }
}

/// Forget every stored render. `donsetch browser reset` calls this with the rest
/// of the lane data; it is also what a "give me live pages again" does.
pub fn clear() {
    let _ = std::fs::remove_dir_all(root());
}

/// Forget every stored render belonging to `host` (case-insensitive). Used by
/// surgical `donsetch browser reset <host>` without touching other hosts.
pub fn clear_host(host: &str) -> usize {
    let target = host.to_ascii_lowercase();
    let Ok(entries) = std::fs::read_dir(root()) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let matches = std::fs::read(&path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok())
            .and_then(|v| {
                v.get("url")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|u| url::Url::parse(u).ok())
                    .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
            })
            .is_some_and(|h| h == target);
        if matches && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Count cached render snapshots per host (lowercased) in `<cache>/browser/renders`.
pub fn host_render_counts() -> std::collections::BTreeMap<String, usize> {
    let mut counts = std::collections::BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(root()) else {
        return counts;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Some(host) = std::fs::read(&path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok())
            .and_then(|v| {
                v.get("url")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|u| url::Url::parse(u).ok())
                    .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
            })
        {
            *counts.entry(host).or_insert(0) += 1;
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Sandbox(std::path::PathBuf);

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// One test at a time per process: these share the process's cache root.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn sandbox(tag: &str) -> (Sandbox, std::sync::MutexGuard<'static, ()>) {
        let guard = LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = std::env::temp_dir().join(format!("dst-renders-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // SAFETY: every case in this module holds `LOCK`, so no other case reads
        // or writes the cache root while this one runs.
        unsafe { std::env::set_var("DONSETCH_CACHE_DIR", &dir) };
        (Sandbox(dir), guard)
    }

    #[test]
    fn render_snapshots_and_freshness_observations_are_per_locale() {
        let (_sandbox, _guard) = sandbox("locale");
        let url = "https://a.test/news";
        let lang = &crate::fetch::layer::CALLER_LANG;
        put(url, None, "default", Some(1), 900);
        lang.sync_scope(Some("fr-FR".into()), || {
            assert!(fresh(url, 900).is_none());
            assert!(previous_observation(url).is_none());
            put(url, None, "bonjour", Some(2), 900);
        });
        lang.sync_scope(Some("de-DE".into()), || assert!(fresh(url, 900).is_none()));
        assert_eq!(fresh(url, 900).unwrap().html, "default");
        assert_eq!(previous_observation(url).unwrap().1, 1);
        lang.sync_scope(Some("fr-FR".into()), || {
            assert_eq!(fresh(url, 900).unwrap().html, "bonjour");
            assert_eq!(previous_observation(url).unwrap().1, 2);
        });
        assert_eq!(clear_host("a.test"), 2);
    }

    #[test]
    fn a_render_inside_its_window_is_served_and_one_past_it_is_not() {
        let (_sandbox, _guard) = sandbox("fresh");
        put(
            "https://a.test/x#top",
            Some("https://a.test/x"),
            "<html>one</html>",
            Some(0x1234),
            900,
        );
        let cached = fresh("https://a.test/x#other", 900).expect("fragments share one slot");
        assert_eq!(cached.html, "<html>one</html>");
        assert_eq!(cached.final_url, "https://a.test/x");
        assert!(cached.age_secs < 5);
        assert_eq!(
            previous_observation("https://a.test/x").map(|(_, h)| h),
            Some(0x1234)
        );
        assert!(
            fresh("https://a.test/other", 900).is_none(),
            "one URL per slot"
        );
        assert!(
            fresh("https://a.test/x", 0).is_none(),
            "a zero window serves nothing"
        );
    }

    #[test]
    fn an_expired_render_is_not_served() {
        let (_sandbox, _guard) = sandbox("expired");
        // Write a snapshot dated far in the past through the same code path the
        // tool would use, then ask for it with a one-second window.
        put("https://a.test/y", None, "<html>old</html>", Some(77), 900);
        let path = root().join(name("https://a.test/y"));
        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        value["at"] = serde_json::json!(now().saturating_sub(3600));
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(
            fresh("https://a.test/y", 900).is_none(),
            "an hour-old render is stale"
        );
        // Even expired snapshots retain their previous observation for TTL learning.
        assert_eq!(
            previous_observation("https://a.test/y").map(|(_, h)| h),
            Some(77)
        );
    }

    #[test]
    fn a_stored_window_never_exceeds_the_configured_ceiling() {
        let (_sandbox, _guard) = sandbox("ceiling");
        put("https://a.test/z", None, "<html>z</html>", None, 3600);
        assert!(
            fresh("https://a.test/z", 60).is_some(),
            "inside the smaller ceiling"
        );
        let path = root().join(name("https://a.test/z"));
        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        value["at"] = serde_json::json!(now().saturating_sub(120));
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(
            fresh("https://a.test/z", 60).is_none(),
            "the configured ceiling wins over the stored window"
        );
    }

    #[test]
    fn clear_host_removes_only_matching_host_snapshots() {
        let (_sandbox, _guard) = sandbox("clear-host");
        put(
            "https://alpha.test/p1",
            None,
            "<html>a1</html>",
            Some(1),
            900,
        );
        put(
            "https://alpha.test/p2",
            None,
            "<html>a2</html>",
            Some(2),
            900,
        );
        put(
            "https://beta.test/p1",
            None,
            "<html>b1</html>",
            Some(3),
            900,
        );
        assert_eq!(clear_host("alpha.test"), 2);
        assert!(fresh("https://alpha.test/p1", 900).is_none());
        assert!(fresh("https://alpha.test/p2", 900).is_none());
        assert!(
            fresh("https://beta.test/p1", 900).is_some(),
            "unrelated host snapshot must stay cached"
        );
    }

    #[test]
    fn unverified_cross_site_render_is_never_cached_or_served() {
        let (_sandbox, _guard) = sandbox("cross-site");
        let ssrn = "https://papers.ssrn.com/sol3/papers.cfm?abstract_id=3774514";
        let reddit = "https://www.reddit.com/r/Rag/comments/1rxzdtq/best_pdf_parser/";

        // Unverified cross-site snapshot is refused on write (#493).
        put(
            ssrn,
            Some(reddit),
            "<html>reddit thread</html>",
            Some(11),
            900,
        );
        assert!(
            fresh(ssrn, 900).is_none(),
            "unverified cross-site render must never be written to cache"
        );

        // Even if an older binary left a poisoned cross-site entry on disk,
        // `fresh` refuses to serve it and purges it.
        let dir = root();
        std::fs::create_dir_all(&dir).unwrap();
        let poisoned = serde_json::json!({
            "schema": 2,
            "url": ssrn,
            "final_url": reddit,
            "at": now(),
            "ttl_secs": 900,
            "text_hash": 11,
            "html": "<html>poisoned</html>",
        });
        let path = dir.join(name(ssrn));
        std::fs::write(&path, serde_json::to_vec(&poisoned).unwrap()).unwrap();
        assert!(
            fresh(ssrn, 900).is_none(),
            "poisoned cross-site cache entry must be rejected on read"
        );
        assert!(!path.exists(), "poisoned cache entry must be purged");

        // Negative: a verified cross-site redirect IS stored and served.
        let old_docs = "https://material.angular.io/components/button";
        let new_docs = "https://material.angular.dev/components/button";
        put_verified(
            old_docs,
            Some(new_docs),
            "<html>angular docs</html>",
            Some(22),
            900,
            true,
        );
        let cached = fresh(old_docs, 900).expect("verified redirect must stay cached");
        assert_eq!(cached.final_url, new_docs);
        assert_eq!(cached.html, "<html>angular docs</html>");
    }
}
