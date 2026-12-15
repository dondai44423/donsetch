//! `donsetch status` : one-glance overview of everything.
//!
//! Shows: version + update check, keys (count + default mode),
//! proxies (count), cache size, quick health hint. This is the
//! "I just installed it, what's the state?" command : fast, no
//! network probes, no browser launch.
//!
//! `--json` emits the same data as one JSON object for scripts and
//! agents: the human view is a rendering of these fields, so the two
//! cannot disagree. Unlike `doctor --json` (which appends its document
//! to a long human report), the JSON here is the whole of stdout, so
//! `donsetch status --json | jq .status.version` works.

use crate::DISPLAY_NAME;
use crate::cli;
use crate::cli::update::{self, Offer};
use crate::egress::proxy;
use crate::fetch::client::Fetcher;
use crate::profile::BrowserProfile;
use crate::search::byok::store::ByokConfig;
use serde_json::json;

/// Usage text, shared by `donsetch status --help` and `donsetch help status`.
pub fn help() {
    cli::init();
    cli::print_header(
        &format!("{DISPLAY_NAME} Status"),
        "fast runtime & configuration overview",
    );
    println!();
    println!(
        "  {} {}",
        cli::dim("Usage:"),
        cli::bold("donsetch status [--json]")
    );
    println!();
    println!("  Options");
    cli::print_opt(
        "--json",
        "Emit one structured JSON object on stdout for scripts and agents",
    );
    println!();
    println!(
        "  {}",
        cli::dim(
            "Reports version, search routing, MCP posture, proxy pool, cache footprint,\n  screenshot browser readiness, and local route-memory telemetry without launching a browser."
        )
    );
    println!();
    cli::print_nav(&[
        ("donsetch doctor", "full health checks"),
        ("donsetch config show", "layered config"),
    ]);
}

pub async fn run(args: &[String]) {
    cli::args::Spec::new("status", "donsetch status [--json]", &["--json"]).reject(&args[2..]);
    let as_json = args[2..].iter().any(|a| a == "--json");
    if !as_json {
        cli::init();
    }
    let current = env!("CARGO_PKG_VERSION");

    // ── Version + update (bounded timeout so blackhole networks stay fast) ──

    let spin = (!as_json).then(|| cli::Spinner::new_tty_only("Gathering status\u{2026}"));
    let skip_update_check =
        std::env::var_os("DONSETCH_NO_UPDATE_CHECK").is_some() || std::env::var_os("CI").is_some();
    let feed = if skip_update_check {
        None
    } else {
        let fetcher = Fetcher::new(BrowserProfile::host_default());
        match &fetcher {
            Ok(f) => tokio::time::timeout(
                std::time::Duration::from_millis(1_800),
                update::fetch_feed(f),
            )
            .await
            .ok()
            .and_then(Result::ok),
            Err(_) => None,
        }
    };

    // "update state" is the machine value; the human line renders it.
    let (latest, update_state) = update_fields(current, feed.as_deref());
    let version_human = match (update_state, latest.as_deref()) {
        ("up_to_date", _) => format!("{} (up to date)", cli::green(current)),
        ("ahead", Some(latest)) => format!("{} (ahead of {latest})", cli::green(current)),
        ("update_available", Some(latest)) => {
            format!("{} (update available: {latest})", cli::yellow(current))
        }
        _ => format!("{} (offline)", cli::green(current)),
    };

    // ── Search (BYOK keys, plugins & SearXNG) ────────────────

    let cfg = ByokConfig::load();
    let plugins = crate::search::byok::plugin::PluginConfig::load();
    let searxng_url = crate::search::byok::searxng::configured_url();
    let searxng_masked = searxng_url
        .as_deref()
        .map(crate::config::mask_url_credentials);
    let search_providers = cfg
        .providers
        .iter()
        .filter(|p| !p.keys.is_empty() && !crate::search::byok::store::is_fetch_side(&p.name))
        .count();
    let n_keys: usize = cfg
        .providers
        .iter()
        .filter(|p| !crate::search::byok::store::is_fetch_side(&p.name))
        .map(|p| p.keys.len())
        .sum();
    let n_plugins = plugins.plugins.len();
    let total_search_backends = search_providers + n_plugins + usize::from(searxng_url.is_some());
    let (search_mode, search_default, search_human) = if total_search_backends > 0 {
        let active_default = if cfg.is_local_default() {
            None
        } else if !cfg.default.is_empty() {
            Some(cfg.default.clone())
        } else if searxng_url.is_some() && search_providers == 0 && n_plugins == 0 {
            Some("searxng".to_string())
        } else {
            None
        };
        let (mode, rendered) = if cfg.is_local_default() {
            (
                "local",
                format!("{} (local-first, configured fallback)", cli::green("local")),
            )
        } else if let Some(ref def) = active_default {
            (
                if def == "searxng" && search_providers == 0 && n_plugins == 0 {
                    "searxng"
                } else {
                    "byok_first"
                },
                format!("{} (primary, local fallback)", cli::green(def)),
            )
        } else {
            (
                "byok_first",
                format!("{} (BYOK-first, local fallback)", cli::green("auto")),
            )
        };
        let mut parts = Vec::new();
        if search_providers > 0 {
            parts.push(format!("{search_providers} provider(s), {n_keys} key(s)"));
        }
        if n_plugins > 0 {
            parts.push(format!("{n_plugins} plugin(s)"));
        }
        if let Some(ref masked) = searxng_masked {
            parts.push(format!("searxng ({masked})"));
        }
        (
            mode,
            active_default,
            format!("{}, default: {}", parts.join(" · "), rendered),
        )
    } else {
        (
            "local",
            None,
            format!("{} (no BYOK keys, local engine)", cli::green("local")),
        )
    };

    // ── Proxies ──────────────────────────────────────────────

    let (proxies, skipped_proxy_lines) = proxy::load_config_verbose();
    let proxies_human = if proxies.is_empty() {
        if skipped_proxy_lines > 0 {
            format!(
                "{} ({} invalid line(s) ignored in {})",
                cli::yellow("warn"),
                skipped_proxy_lines,
                cli::dim("proxies.txt")
            )
        } else {
            format!("{} (direct connection)", cli::dim("none"))
        }
    } else {
        let n = proxies.len();
        let word = if n == 1 { "proxy" } else { "proxies" };
        let skipped = if skipped_proxy_lines > 0 {
            format!(", {} invalid line(s) ignored", skipped_proxy_lines)
        } else {
            String::new()
        };
        format!("{} {} configured{}", n, word, skipped)
    };

    // ── Cache ────────────────────────────────────────────────

    let cache = crate::paths::cache_dir();
    let cache_bytes = cache.exists().then(|| dir_size(&cache));
    let cache_human = match cache_bytes {
        Some(bytes) => format_size(bytes),
        None => "not created yet".to_string(),
    };

    // Resolution may probe a browser; keep that blocking operation off the
    // async executor. Status never triggers a public binary download.
    let remote_cdp =
        crate::browser::configured_cdp_url().map(|u| crate::config::mask_url_credentials(&u));
    let (browser_ready, browser_human, browser_json) = if let Some(ref cdp) = remote_cdp {
        (
            true,
            format!("external CDP ({cdp})"),
            json!({
                "available": true,
                "source": "cdp_url",
                "cdp_url": cdp,
            }),
        )
    } else {
        let browser = tokio::task::spawn_blocking(crate::browser::resolve_browser_without_download)
            .await
            .unwrap_or_else(|e| Err(format!("browser resolution task failed: {e}")));
        let ready = browser.is_ok();
        let human = match &browser {
            Ok(info) => info.describe(),
            Err(error) => format!("unavailable: {error}"),
        };
        let json = match &browser {
            Ok(info) => json!({
                "available": true,
                "source": info.source,
                "path": info.path.display().to_string(),
                "version": info.version,
            }),
            Err(error) => json!({ "available": false, "detail": error.to_string() }),
        };
        (ready, human, json)
    };

    let state = crate::state::GhostState::load();
    let domains = state.profiles.len();

    let (health_state, health_human) = if browser_ready && domains > 0 {
        (
            "good",
            format!(
                "{} browser ready, {} domain profile(s)",
                cli::green("good"),
                domains
            ),
        )
    } else if browser_ready {
        (
            "good",
            format!("{} browser ready, no profiles yet", cli::green("good")),
        )
    } else {
        (
            "warn",
            format!(
                "{} browser unavailable: screenshot will not work",
                cli::red("warn")
            ),
        )
    };

    // route-memory visibility (the self-improvement
    // loop must be observable, never magic).
    let route_memory_off =
        crate::config::cfg().state.route_memory == crate::config::RouteMemory::Off;
    let route_read_only =
        crate::config::cfg().state.route_memory == crate::config::RouteMemory::ReadOnly;
    let (hosts, walled, warm, cooldowns, flaky) = state.route_stats();
    let route_line = if route_memory_off {
        "off (state.route_memory = off)".to_string()
    } else {
        let ro = if route_read_only { " · read-only" } else { "" };
        if hosts == 0 {
            format!("learning (no hosts yet){ro}")
        } else {
            let mut line = format!("{hosts} hosts · {walled} walled · {warm} warm");
            if !state.personas.is_empty() {
                line.push_str(&format!(" · {} personas", state.personas.len()));
            }
            if state.probes_total > 0 {
                line.push_str(&format!(" · {} probes", state.probes_total));
            }
            if state.prewarmed_served_total > 0 {
                line.push_str(&format!(" · {} prewarmed", state.prewarmed_served_total));
            }
            if cooldowns > 0 {
                line.push_str(&format!(" · {cooldowns} in cooldown"));
            }
            if flaky > 0 {
                line.push_str(&format!(" · {flaky} flaky-wall"));
            }
            line.push_str(ro);
            line
        }
    };

    // v4 B5 Improve receipts: the self-improvement loop must be
    // observable, never magic. Warm-hit + cooldown + trust health.
    let warm_hits = state.prewarmed_served_total;
    let low_trust = {
        // Local search-trust snapshot without spinning a Searcher.
        let (t, ti, f) = crate::search::persist_load_for_status();
        t.values().filter(|&&x| x < 0.5).count()
            + ti.values().filter(|&&x| x < 0.5).count()
            + f.len()
    };
    let (q_hosts, q_high, q_low) = crate::search::persist_load_quality_for_status();
    let (o_keys, o_demoted) = crate::search::persist_load_outcome_for_status();
    let improve_human = if hosts == 0
        && warm_hits == 0
        && low_trust == 0
        && q_hosts == 0
        && o_keys == 0
    {
        "learning (nothing recorded yet)".to_string()
    } else {
        format!(
            "{warm} warm-ready · {warm_hits} warm-hits · {walled} walled · {cooldowns} cooldowns · {flaky} flaky · {low_trust} low-trust/quarantined · quality {q_high}+/{q_low}-/{q_hosts} · outcome {o_demoted}/{o_keys}"
        )
    };

    if let Some(s) = spin {
        s.stop();
    }

    if as_json {
        let doc = json!({
            "status": {
                "version": current,
                "latest": latest,
                "update_state": update_state,
                "search": {
                    "mode": search_mode,
                    "providers": search_providers,
                    "keys": n_keys,
                    "plugins": n_plugins,
                    "searxng_url": searxng_masked,
                    "default": search_default,
                },
                "proxies": { "count": proxies.len(), "skipped_lines": skipped_proxy_lines },
                "cache_bytes": cache_bytes,
                "browser": browser_json,
                "profiles": domains,
                "health": { "state": health_state },
                "route_memory": {
                    "enabled": !route_memory_off,
                    "read_only": route_read_only,
                    "hosts": hosts,
                    "walled": walled,
                    "warm_lanes": warm,
                    "cooldowns": cooldowns,
                    "flaky": flaky,
                    "personas": state.personas.len(),
                    "probes": state.probes_total,
                },
                "improve": {
                    "warm_ready": warm,
                    "warm_hits": warm_hits,
                    "low_trust": low_trust,
                    "quality_high": q_high,
                    "quality_low": q_low,
                    "quality_hosts": q_hosts,
                    "outcome_demoted": o_demoted,
                    "outcome_keys": o_keys,
                },
                "mcp": cli::mcp_output_status(),
                "deep_fingerprint": "not_probed",
            }
        });
        println!("{}", serde_json::to_string_pretty(&doc).unwrap_or_default());
        return;
    }

    cli::print_header(&format!("{DISPLAY_NAME} Status"), &format!("v{current}"));

    cli::print_section("Runtime");
    cli::print_kv("version", &version_human);
    cli::print_kv("health", &health_human);
    cli::print_kv("browser", &browser_human);
    cli::print_kv("cache", &cache_human);

    cli::print_section("Routing & Search");
    cli::print_kv("search", &search_human);
    cli::print_kv("proxies", &proxies_human);
    cli::print_kv("MCP output", &cli::mcp_output_summary());

    cli::print_section("Adaptive Memory");
    cli::print_kv("route memory", &route_line);
    cli::print_kv("improve", &improve_human);
    cli::print_kv(
        "deep fingerprint",
        &cli::dim("not probed (run `donsetch doctor --deep`)"),
    );

    println!();
    cli::print_footer();
    cli::print_nav(&[
        ("donsetch doctor", "diagnostics"),
        ("donsetch config show", "settings"),
        ("donsetch update", "upgrade"),
    ]);
}

// ── Helpers ──────────────────────────────────────────────────

fn dir_size(path: &std::path::Path) -> u64 {
    fn walk(path: &std::path::Path, total: &mut u64, visited: &mut usize) {
        if *total > 2_000_000_000 || *visited >= 50_000 {
            return;
        }
        if let Ok(entries) = std::fs::read_dir(path) {
            for entry in entries.flatten() {
                *visited += 1;
                if *visited >= 50_000 {
                    return;
                }
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_symlink() {
                    continue;
                }
                if ft.is_dir() {
                    walk(&entry.path(), total, visited);
                } else if let Ok(meta) = entry.metadata() {
                    *total += meta.len();
                }
            }
        }
    }
    let mut total = 0u64;
    let mut visited = 0usize;
    walk(path, &mut total, &mut visited);
    total
}

fn format_size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1}GB", bytes as f64 / 1_000_000_000.0)
    } else if bytes >= 1_000_000 {
        format!("{:.1}MB", bytes as f64 / 1_000_000.0)
    } else if bytes >= 1_000 {
        format!("{:.1}KB", bytes as f64 / 1_000.0)
    } else {
        format!("{bytes}B")
    }
}

/// `latest` and `update_state` for an install at `current`, from a
/// releases.atom `feed` body (None: no answer, "offline"). The state
/// is what `donsetch update` would do: "update_available" only when it
/// would install `latest`, and "up_to_date" also when `latest` is a
/// prerelease that a stable install stays off.
fn update_fields(current: &str, feed: Option<&str>) -> (Option<String>, &'static str) {
    match feed.map(|body| update::check_feed(body, current)) {
        Some(Ok((latest, offer))) => {
            let state = match offer {
                Offer::UpToDate | Offer::Prerelease => "up_to_date",
                Offer::Ahead => "ahead",
                Offer::Newer => "update_available",
            };
            (Some(latest), state)
        }
        Some(Err(_)) | None => (None, "offline"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::update::tests::feed;

    // `update` keeps a stable install on the newest stable release
    // when a prerelease tops the feed. Agents act on update_state, so
    // it must not say update_available for the prerelease.
    #[test]
    fn a_stable_install_is_not_told_to_update_to_a_prerelease() {
        let body = feed(&["v5.1.0-beta.1", "v5.0.0", "v4.10.5"]);
        assert_eq!(
            update_fields("5.0.0", Some(body.as_str())),
            (Some("5.0.0".to_string()), "up_to_date")
        );
        let body = feed(&["v5.1.0-beta.1", "v5.0.1", "v5.0.0"]);
        assert_eq!(
            update_fields("5.0.0", Some(body.as_str())),
            (Some("5.0.1".to_string()), "update_available")
        );
        let body = feed(&["v5.1.0-beta.2", "v5.1.0-beta.1"]);
        assert_eq!(
            update_fields("5.0.0", Some(body.as_str())),
            (Some("5.1.0-beta.2".to_string()), "up_to_date")
        );
    }

    #[test]
    fn a_newer_release_the_install_follows_is_update_available() {
        let body = feed(&["v5.0.1", "v5.0.0"]);
        assert_eq!(
            update_fields("5.0.0", Some(body.as_str())),
            (Some("5.0.1".to_string()), "update_available")
        );
        let body = feed(&["v5.1.0-beta.1", "v5.0.0"]);
        assert_eq!(
            update_fields("5.0.0-beta.1", Some(body.as_str())),
            (Some("5.1.0-beta.1".to_string()), "update_available")
        );
        assert_eq!(update_fields("5.0.0", None), (None, "offline"));
    }
}
