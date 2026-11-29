//! `donsetch browser`: the tier-2 switch, its state, and its learned ledger.
//!
//! Tier 2 is on by default: a page the local engine can only read as a wall or
//! a shell is rendered once by an owned browser, and the rendered DOM is judged
//! by the same extractor and content contract as any other answer. This command
//! is the operator's switch and the place the learned record is visible: how
//! many renders each host has cost, whether they carried content, and what a
//! render there costs.

use crate::DISPLAY_NAME;
use crate::cli;
use crate::fetch::browser;

const SUBS: &[&str] = &["on", "off", "harvest", "install", "status", "warm", "reset"];

pub async fn run(args: &[String]) {
    let rest = args.get(2..).unwrap_or(&[]);
    if rest.iter().any(|a| a == "-h" || a == "--help") {
        help();
        return;
    }
    let (sub, flag_args) = match rest.first().map(String::as_str) {
        None => ("status", &[][..]),
        Some(first) if first.starts_with('-') => ("status", rest),
        Some(first) => (first, &rest[1..]),
    };
    match sub {
        "on" => {
            cli::args::Spec::new("browser on", "donsetch browser on", &[]).reject(flag_args);
            toggle(true);
        }
        "off" => {
            cli::args::Spec::new("browser off", "donsetch browser off", &[]).reject(flag_args);
            toggle(false);
        }
        "harvest" => match flag_args.first().map(String::as_str) {
            None | Some("status") => {
                let tail = if flag_args.is_empty() {
                    &[][..]
                } else {
                    &flag_args[1..]
                };
                cli::args::Spec::new(
                    "browser harvest",
                    "donsetch browser harvest [on|off|status]",
                    &[],
                )
                .reject(tail);
                harvest_status();
            }
            Some("on") | Some("auto") => {
                cli::args::Spec::new("browser harvest on", "donsetch browser harvest on", &[])
                    .reject(&flag_args[1..]);
                toggle_harvest(true);
            }
            Some("off") => {
                cli::args::Spec::new("browser harvest off", "donsetch browser harvest off", &[])
                    .reject(&flag_args[1..]);
                toggle_harvest(false);
            }
            Some(bad) => {
                crate::diag!(
                    "donsetch browser harvest: expected 'on', 'auto', 'off', or 'status' (got '{bad}')"
                );
                std::process::exit(1);
            }
        },
        "install" => {
            cli::args::Spec::new(
                "browser install",
                "donsetch browser install [--force]",
                &["--force", "-f"],
            )
            .reject(flag_args);
            let force = flag_args.iter().any(|a| a == "--force" || a == "-f");
            install(force).await;
        }
        "status" | "show" => {
            cli::args::Spec::new(
                "browser status",
                "donsetch browser [status] [--json]",
                &["--json"],
            )
            .reject(flag_args);
            status(flag_args.iter().any(|a| a == "--json")).await;
        }
        "warm" => {
            cli::args::Spec::new("browser warm", "donsetch browser warm", &[]).reject(flag_args);
            warm().await;
        }
        "reset" | "wipe" => match flag_args {
            [] => reset(None).await,
            [target] if !target.starts_with('-') => reset(Some(target)).await,
            _ => {
                cli::args::Spec::new("browser reset", "donsetch browser reset [host]", &[])
                    .reject(flag_args);
            }
        },
        "help" => help(),
        _ => {
            crate::diag!("donsetch browser: unknown subcommand '{sub}'");
            if let Some(tip) = crate::cli::args::suggest(sub, SUBS) {
                crate::diag!("  tip: a similar subcommand exists: '{tip}'");
            }
            crate::diag!("");
            help();
            std::process::exit(1);
        }
    }
}

pub fn help() {
    println!(
        "donsetch browser — tier 2: the owned browser that renders a walled page\n\n\
USAGE\n  donsetch browser [status|on|off|harvest [on|off]|install [--force]|warm|reset [host]]\n\n\
  status              the switch, harvest mode, installed Bladebro, lanes, and\n                      what renders have learned per host (default)\n\
  on                  allow tier 2 (the default): a wall or a shell is rendered once\n\
  off                 never start a browser for a fetch; the local engine is the whole system\n\
  harvest [on|off]    enable or disable harvesting clearance cookies & API contracts\n                      from renders (off = ~0.7-2.4s faster renders matching raw\n                      Bladebro speed; on = later pages drop to sub-second plain HTTP)\n\
  install [--force]   download & SHA-256-verify the native Bladebro companion binary\n                      (bundled automatically in releases and auto-installed when missing)\n\
  warm                start one lane now, so the next escalation is milliseconds, not seconds\n\
  reset [host]        stop lanes and clear browser data, learned ledger, and harvested\n                      cookies/contracts (or pass a host to reset only that host)\n\n\
The browser navigates and reads: donsetch never clicks, types, injects a solver\n\
or signs in, and a rendered challenge page is still reported as a wall. The lane\n\
is a real browser with its own stealth, so a check it clears by itself is its\n\
own work — inherited here, not implemented here.\n"
    );
}

/// `donsetch browser harvest [status]`: explain current mode and speed/learning trade-off.
fn harvest_status() {
    let enabled = browser::harvest_configured();
    cli::print_title(&format!("{DISPLAY_NAME} Browser harvest"));
    println!();
    if enabled {
        cli::check_pass(
            "harvest",
            "auto — captures clearance cookies & API contracts from renders",
        );
    } else {
        cli::check_pass(
            "harvest",
            "off — raw Bladebro render speed, no DevTools sensor or proofs",
        );
    }
    cli::print_kv(
        "off gains",
        "~0.7-2.4s faster renders, skips cold ping, lower Chromium RAM, zero extra proof requests",
    );
    cli::print_kv(
        "off loses",
        "sibling pages on walled sites & crawls stay on browser instead of dropping to sub-second HTTP",
    );
    cli::print_kv(
        "still works",
        "per-host render cache (~50ms hits), browser-first shortcut, IP backoff, full Bladebro stealth",
    );
    cli::print_kv(
        "toggle",
        if enabled {
            "donsetch browser harvest off"
        } else {
            "donsetch browser harvest on"
        },
    );
}

/// `donsetch browser harvest on|off`: flip `[browser] harvest` in the TOML file layer.
fn toggle_harvest(on: bool) {
    let value = if on { "auto" } else { "off" };
    match crate::config::set_file_values(&[(
        "browser",
        "harvest",
        crate::config::TomlEditValue::Str(value.to_string()),
    )]) {
        Ok(path) => {
            cli::print_title(&format!("{DISPLAY_NAME} Browser harvest"));
            println!();
            if on {
                cli::check_pass(
                    "harvest",
                    "auto — renders harvest proven cookies & API contracts for faster plain-HTTP follow-ups",
                );
                cli::print_kv(
                    "trade-off",
                    "adds ~0.7-2.4s DevTools capture during renders; unlocks sub-second HTTP on sibling pages & crawls",
                );
            } else {
                cli::check_pass(
                    "harvest",
                    "off — DevTools network sensor and harvest proofs disabled",
                );
                cli::print_kv(
                    "gains",
                    "~0.7-2.4s faster renders (matches raw Bladebro speed), skips cold ping, lower Chromium RAM",
                );
                cli::print_kv(
                    "loses",
                    "sibling pages on walled sites & crawls will not drop down to plain HTTP via harvested cookies/contracts",
                );
                cli::print_kv(
                    "still works",
                    "render cache (~50ms same-URL hits), browser-first shortcut, IP backoff, native Bladebro stealth",
                );
            }
            cli::print_kv("config", &path.display().to_string());
            cli::print_kv("applies", "next donsetch run / MCP server restart");
        }
        Err(error) => {
            crate::diag!("{} {error}", cli::icon_fail());
            std::process::exit(1);
        }
    }
}

/// `donsetch browser on|off`: flip `[browser] tier` in the TOML file layer.
fn toggle(on: bool) {
    let value = if on { "auto" } else { "off" };
    match crate::config::set_file_values(&[(
        "browser",
        "tier",
        crate::config::TomlEditValue::Str(value.to_string()),
    )]) {
        Ok(path) => {
            cli::print_title(&format!("{DISPLAY_NAME} Browser tier"));
            println!();
            if on {
                cli::check_pass(
                    "tier 2",
                    "on — a wall or a shell is rendered once, then judged like any page",
                );
                if browser::find_installed_binary().is_none() {
                    cli::print_kv(
                        "bladebro",
                        "auto-installs on first walled fetch (or run `donsetch browser install` now)",
                    );
                }
            } else {
                cli::check_pass("tier 2", "off — the local engine is the whole system");
            }
            cli::print_kv("config", &path.display().to_string());
            cli::print_kv("applies", "next donsetch run / MCP server restart");
        }
        Err(error) => {
            crate::diag!("{} {error}", cli::icon_fail());
            std::process::exit(1);
        }
    }
}

async fn install(force: bool) {
    cli::init();
    cli::print_title(&format!("{DISPLAY_NAME} Bladebro install"));
    println!();
    match browser::install::install_native(force, true).await {
        Ok(browser::install::InstallOutcome::Installed {
            path, tag, bytes, ..
        }) => {
            cli::check_pass(
                "installed",
                &format!(
                    "native Bladebro {tag} ({}) -> {}",
                    cli::format_bytes(bytes),
                    path.display()
                ),
            );
            cli::print_kv("tier 2", "ready (bundled stealth browser active)");
        }
        Ok(browser::install::InstallOutcome::AlreadyInstalled { path }) => {
            cli::check_pass(
                "already installed",
                &format!("{} (pass --force to refresh)", path.display()),
            );
        }
        Err(err) => {
            cli::check_fail(
                "bladebro install",
                &err,
                "Check network/proxy settings (`donsetch doctor`) or retry `donsetch browser install`.",
            );
            std::process::exit(1);
        }
    }
}

async fn warm() {
    let Some(tier) = browser::ensure_tier().await else {
        unavailable();
        return;
    };
    cli::print_title(&format!("{DISPLAY_NAME} Browser tier"));
    println!();
    let started = std::time::Instant::now();
    match tier.warm().await {
        Ok(()) => cli::check_pass(
            "lane",
            &format!("warm in {:.1}s", started.elapsed().as_secs_f64()),
        ),
        Err(error) => {
            cli::check_fail(
                "lane",
                &format!("warm failed: {error}"),
                "Run `donsetch browser status` or `donsetch browser install --force` to inspect the lane.",
            );
            std::process::exit(1);
        }
    }
}

fn normalize_reset_host(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Ok(parsed) = url::Url::parse(trimmed)
        && let Some(host) = parsed.host_str()
    {
        return host.to_ascii_lowercase();
    }
    trimmed
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or(trimmed)
        .split(':')
        .next()
        .unwrap_or(trimmed)
        .to_ascii_lowercase()
}

async fn reset(host: Option<&str>) {
    cli::print_title(&format!("{DISPLAY_NAME} Browser tier"));
    println!();
    if let Some(raw_host) = host {
        let target = normalize_reset_host(raw_host);
        if target.is_empty() {
            crate::diag!("{} invalid host '{raw_host}'", cli::icon_fail());
            std::process::exit(1);
        }
        let renders = browser::store::clear_host(&target);
        let mut ghost = crate::state::GhostState::load();
        ghost.reset_browser_host(&target);
        crate::fetch::layer::reset_persisted_hosts(std::slice::from_ref(&target));
        cli::check_pass(
            "reset",
            &format!(
                "cleared learned browser state, backoff, harvested cookies/contracts, and {renders} cached render(s) for {target}"
            ),
        );
        cli::print_kv("lanes", "kept warm (other hosts untouched)");
        return;
    }
    let root = crate::paths::cache_dir().join("browser");
    browser::reset().await;
    let mut ghost = crate::state::GhostState::load();
    let affected = ghost.reset_browser_all();
    crate::fetch::layer::reset_persisted_hosts(&affected);
    cli::check_pass(
        "reset",
        &format!(
            "every lane stopped; profiles, renders, learned ledger, and harvested state cleared ({} host(s))",
            affected.len()
        ),
    );
    cli::print_kv("path", &root.display().to_string());
}

fn unavailable() {
    cli::print_title(&format!("{DISPLAY_NAME} Browser tier"));
    println!();
    if crate::config::cfg().browser.tier == crate::config::BrowserTier::Off {
        cli::check_pass("tier 2", "off (`donsetch browser on` to allow it)");
    } else {
        let warn = cli::icon_warn();
        cli::print_kv(
            "bladebro",
            &format!("{warn} not installed yet — installs automatically on first walled fetch"),
        );
        cli::print_kv("install now", "donsetch browser install");
    }
}

async fn status(json: bool) {
    let cfg = &crate::config::cfg().browser;
    let tier = browser::tier();
    let ghost = crate::state::GhostState::load();
    let mut hosts: Vec<(&String, &crate::state::DomainProfile)> = ghost
        .profiles
        .iter()
        .filter(|(_, profile)| profile.browser.attempts > 0)
        .collect();
    hosts.sort_by_key(|(_, profile)| std::cmp::Reverse(profile.browser.attempts));

    if json {
        let lanes: Vec<serde_json::Value> = match tier.as_ref() {
            Some(tier) => (0..tier.lanes())
                .map(|id| {
                    serde_json::json!({
                        "lane": id,
                        "launch_ms": tier.launch_ms(id),
                        "profile": tier.root().join(format!("lane{id}")).join("profile").display().to_string(),
                    })
                })
                .collect(),
            None => Vec::new(),
        };
        let learned: Vec<serde_json::Value> = hosts
            .iter()
            .take(40)
            .map(|(host, profile)| {
                let n = crate::state::now();
                let cooldown = profile.browser.ip_cooldown(n).map(
                    |(rem, reason)| serde_json::json!({ "remaining_secs": rem, "reason": reason }),
                );
                serde_json::json!({
                    "host": host,
                    "attempts": profile.browser.attempts,
                    "ok": profile.browser.ok,
                    "no_content": profile.browser.fail,
                    "fail_streak": profile.browser.fail_streak,
                    "last_ms": profile.browser.last_ms,
                    "wall": profile.browser.wall_vendor,
                    "render_ttl": profile.browser.render_ttl,
                    "render_reused": profile.browser.render_reused,
                    "harvest_rung": profile.browser.harvest_rung,
                    "harvest_proven": profile.browser.harvest_proven,
                    "harvest_broken": profile.browser.harvest_broken,
                    "ip_cooldown": cooldown,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::json!({
                "tier": if cfg.tier == crate::config::BrowserTier::Off { "off" } else { "auto" },
                "harvest": if cfg.harvest == crate::config::HarvestMode::Off { "off" } else { "auto" },
                "available": tier.is_some(),
                "bladebro": tier.as_ref().map(|t| t.binary().display().to_string()),
                "version": tier.as_ref().and_then(|t| t.version()),
                "lanes": tier.as_ref().map(|t| t.lanes()).unwrap_or(0),
                "idle_secs": cfg.idle_secs,
                "seed": format!("{:?}", cfg.seed).to_lowercase(),
                "root": crate::paths::cache_dir().join("browser").display().to_string(),
                "lane_state": lanes,
                "learned": learned,
            })
        );
        return;
    }

    cli::print_title(&format!("{DISPLAY_NAME} Browser tier"));
    println!();
    match (cfg.tier, tier) {
        (crate::config::BrowserTier::Off, _) => {
            cli::print_kv("tier", "off — the local engine is the whole system");
        }
        (_, Some(tier)) => {
            cli::print_kv("tier", "auto — a wall or a shell is rendered once");
            cli::print_kv("bladebro", &tier.binary().display().to_string());
            if let Some(version) = tier.version() {
                cli::print_kv("version", &version);
            }
            cli::print_kv(
                "lanes",
                &format!("{} (idle {}s)", tier.lanes(), cfg.idle_secs),
            );
            cli::print_kv(
                "harvest",
                if cfg.harvest == crate::config::HarvestMode::Off {
                    "off — raw Bladebro speed, no DevTools sensor (`donsetch browser harvest on`)"
                } else {
                    "auto — captures cookies & API contracts (`donsetch browser harvest off` for max speed)"
                },
            );
            cli::print_kv("seed", &format!("{:?}", cfg.seed).to_lowercase());
            cli::print_kv("root", &tier.root().display().to_string());
            for id in 0..tier.lanes() {
                let state = match tier.lane_warmth(id) {
                    browser::LaneWarmth::Warm => "warm",
                    browser::LaneWarmth::Idle => "idle (restart ~3s)",
                    browser::LaneWarmth::Cold => "cold (first start ~3-12s)",
                };
                cli::print_kv(&format!("lane {id}"), state);
            }
        }
        (_, None) => unavailable(),
    }
    println!();
    if hosts.is_empty() {
        cli::print_kv("learned", "no host has needed a render yet");
        return;
    }
    let total: u32 = hosts.iter().map(|(_, p)| p.browser.attempts).sum();
    let ok: u32 = hosts.iter().map(|(_, p)| p.browser.ok).sum();
    cli::print_kv(
        "learned",
        &format!(
            "{total} renders over {} hosts, {ok} carried content",
            hosts.len()
        ),
    );
    for (host, profile) in hosts.iter().take(15) {
        let memory = &profile.browser;
        let now_s = crate::state::now();
        let verdict = if memory.exhausted(now_s) {
            "no content: no longer escalated".to_string()
        } else if let Some((rem, reason)) = memory.ip_cooldown(now_s) {
            format!("backoff ({}m): {reason}", rem.div_ceil(60))
        } else {
            format!("{}/{} content", memory.ok, memory.attempts)
        };
        let wall = memory
            .wall_vendor
            .as_deref()
            .map(|vendor| format!(" · {vendor}"))
            .unwrap_or_default();
        let ttl = if memory.render_ttl > 0 || memory.render_reused > 0 {
            format!(
                "  cache: {}s (reused ×{})",
                memory.render_ttl, memory.render_reused
            )
        } else {
            String::new()
        };
        let harvest = match (memory.harvest_rung.as_deref(), memory.harvest_proven) {
            (Some(rung), proven) => {
                format!(
                    "  harvest: {rung} ×{proven} (broken {})",
                    memory.harvest_broken
                )
            }
            (None, proven) if proven > 0 => format!("  harvest: lost ×{}", memory.harvest_broken),
            _ => String::new(),
        };
        println!(
            "    {host:<34} {verdict:<28} {:.1}s{wall}{ttl}{harvest}",
            memory.ms_ewma as f64 / 1000.0
        );
    }
}
