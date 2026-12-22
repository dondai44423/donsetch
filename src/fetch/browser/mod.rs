//! Tier 2: an owned Bladebro browser that renders a page the local engine could
//! not read.
//!
//! The local engine stays tier 1 and the default path: it reads the site's own
//! document, API and challenge program in-process, and most reads never come
//! near this module. When it comes back with a wall or a shell — the site will
//! only serve a real browser — one owned Chromium renders the page, and the
//! rendered DOM goes back through the same extractor, wall detector and content
//! contract as any served document. The browser substitutes the transport, never
//! the judgement: a rendered challenge page is still a wall, and the result says
//! which transport it came from.
//!
//! What it does not do: drive the browser. It navigates and reads — it never
//! clicks, types, scrolls, injects a solver or signs in. The lane is a real
//! browser with its own stealth, so a check it clears by itself (a one-click
//! "verify you are human", a challenge that resolves after a redirect) is the
//! lane's work inherited here, not a wall this module beat: what comes back is
//! judged like any other document, and a page still showing a wall is a wall.
//!
//! The lanes are donsetch's own (under the cache dir), one browser each, leased
//! whole — see [`lane`]. The decision to start one is [`policy`], and what came
//! back is [`render`].

pub mod cdp;
pub mod harvest;
pub mod install;
pub mod judge;
pub mod lane;
pub mod policy;
pub mod render;
pub mod store;
pub mod trace;

use trace::btrace;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config::{BrowserTier, SeedMode};

/// A browser start that has to fit inside a caller's deadline: measured with
/// Bladebro's `.warmed` + `knowledge/` seeded, a cold lane starts in ~3–12 s
/// and a warm restart after idle takes ~3 s. The gate asks the lane's stamp.
const COLD_LAUNCH_MS: u64 = 12_000;
const WARM_RESTART_MS: u64 = 3_500;

/// Current warmth of a browser lane, shared between policy and `browser status`
/// so CLI labels can never drift from launch estimates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneWarmth {
    Warm,
    Idle,
    Cold,
}

// TEMPORARY WORKAROUND (Windows): Bladebro on Windows does not keep a lane's
// daemon, and so its Chrome, alive after the command that started it. Every
// `bladebro` command launches its own Chrome (measured 2026-12-04 on bladebro
// v4.9.0: two `bladebro state tabs` in one lane print `launching Chrome` twice,
// and nothing listens on the first one's DevTools port once it exits). A render
// used to run three commands (`state tabs` to start the browser for the
// DevTools sensor, the `run` plan, `state cookies` as a fallback), so it opened
// up to three browser windows and paid three Chrome starts, while the sensor
// never found a live port.
//
// With this on, a render is one command: no start ping, no DevTools sensor, and
// cookies come from a `cookies` step appended to the render plan. Lost
// meanwhile: the harvest of the page's API requests on Windows (the sensor never
// attached there anyway). The fix belongs in Bladebro; remove this when a second
// `bladebro state tabs` in the same lane no longer prints `launching Chrome`.
/// True where a tier-2 render must be a single Bladebro command (Windows; see
/// the comment above).
pub(crate) const ONE_COMMAND_RENDER: bool = cfg!(windows);

/// Compute a lane's warmth from its last-run stamp, idle window, socket
/// liveness, and whether the platform runs single-command renders.
///
/// Under [`ONE_COMMAND_RENDER`] (Windows), Bladebro's daemon does not outlive
/// its command, so a previously run lane is [`LaneWarmth::Idle`] (needs a
/// Chrome restart, never `Warm` with 0 ms launch cost). That keeps budget
/// reservations in `browser::policy::decide` and `browser status` honest.
fn lane_warmth_for(
    last_run: Option<u64>,
    now_unix: u64,
    idle_secs: u64,
    socket_alive: bool,
    one_command_render: bool,
) -> LaneWarmth {
    match last_run {
        None => LaneWarmth::Cold,
        Some(stamp) => {
            if one_command_render {
                return LaneWarmth::Idle;
            }
            let idle = now_unix.saturating_sub(stamp);
            // idle_secs == 0 means keep the lane alive for the process lifetime.
            let within_window = idle_secs == 0 || idle + 5 < idle_secs;
            if within_window && socket_alive {
                LaneWarmth::Warm
            } else {
                LaneWarmth::Idle
            }
        }
    }
}

/// True when a render on a lane with this launch estimate starts its browser
/// first: always under the one-command render, otherwise when the lane is not
/// warm.
fn render_is_cold(one_command_render: bool, launch_ms: u64) -> bool {
    // Under the one-command render every command launches its own Chrome, so
    // the lane's recorded warmth says nothing about this render.
    one_command_render || launch_ms > 0
}

/// Most time pass 2 may take out of `left`, the caller's remaining budget:
/// at most 9 s, or all of `left` under the one-command render.
fn pass2_ceiling(left: Duration, one_command_render: bool) -> Duration {
    // A reload in a running browser lands in seconds; under the one-command
    // render pass 2 starts its own Chrome and takes about as long as pass 1.
    if one_command_render {
        left
    } else {
        left.min(Duration::from_secs(9))
    }
}

/// One tier-2 escalation's answer (what a lane returned, plus what it cost).
pub use render::Rendered;

/// Is the sensor riding along on renders? (The switch is the same one the CLI
/// and settings expose; `off` removes the capture and every rung it feeds.)
pub fn harvest_configured() -> bool {
    crate::config::cfg().browser.harvest == crate::config::HarvestMode::Auto
}

/// The tier: a pool of owned lanes, or nothing when there is no browser to drive.
pub struct Tier2 {
    pool: lane::Pool,
    /// The binary's reported version, read once, for `doctor` and `[meta]`.
    version: Mutex<Option<Option<String>>>,
}

impl Tier2 {
    /// Build the tier from configuration. `None` when the operator turned it off
    /// or no Bladebro binary is installed: the local engine is then the whole
    /// system, and nothing here is ever started.
    pub fn discover() -> Option<Arc<Tier2>> {
        let cfg = &crate::config::cfg().browser;
        if cfg.tier == BrowserTier::Off {
            return None;
        }
        let binary = find_binary(&cfg.bladebro_path)?;
        let lanes = cfg.lanes.clamp(1, 4);
        Some(Arc::new(Tier2 {
            pool: lane::Pool::new(lane::LaneConfig {
                binary,
                root: root(),
                idle_secs: cfg.idle_secs,
                seed: cfg.seed,
                lanes,
            }),
            version: Mutex::new(None),
        }))
    }

    pub fn lanes(&self) -> usize {
        self.pool.lanes()
    }

    pub fn idle_secs(&self) -> u64 {
        crate::config::cfg().browser.idle_secs
    }

    pub fn root(&self) -> &Path {
        self.pool.root()
    }

    /// The Bladebro binary this tier drives.
    pub fn binary(&self) -> &Path {
        self.pool.binary()
    }

    /// Whether this lane is currently warm (live socket inside idle window),
    /// idle (seeded, needs ~3 s restart), or cold (never launched yet).
    pub fn lane_warmth(&self, id: usize) -> LaneWarmth {
        lane_warmth_for(
            self.pool.last_run(id),
            now(),
            self.idle_secs(),
            self.lane_socket_alive(id),
            ONE_COMMAND_RENDER,
        )
    }

    fn lane_socket_alive(&self, id: usize) -> bool {
        #[cfg(unix)]
        {
            self.pool
                .root()
                .join(format!("lane{id}"))
                .join("cli.sock")
                .exists()
        }
        #[cfg(not(unix))]
        {
            let _ = id;
            true
        }
    }

    /// What a start costs in this lane right now: nothing when it is warm, a
    /// restart when its window has lapsed or its daemon exited, a first launch
    /// when it never ran.
    pub fn launch_ms(&self, id: usize) -> u64 {
        match self.lane_warmth(id) {
            LaneWarmth::Warm => 0,
            LaneWarmth::Idle => WARM_RESTART_MS,
            LaneWarmth::Cold => COLD_LAUNCH_MS,
        }
    }

    /// Launch estimate for the next lane a caller is likely to receive: prefers
    /// currently free lanes so a parallel batch accounts for a cold second lane
    /// when lane 0 is busy.
    pub fn launch_ms_worst(&self) -> u64 {
        let free = self.pool.free_lane_ids();
        if !free.is_empty() {
            return free
                .into_iter()
                .map(|id| self.launch_ms(id))
                .min()
                .unwrap_or(COLD_LAUNCH_MS);
        }
        (0..self.lanes())
            .map(|id| self.launch_ms(id))
            .min()
            .unwrap_or(COLD_LAUNCH_MS)
    }

    /// Render `url` in a leased lane. Bounded by `budget`; a lane that does not
    /// answer inside it is killed and reported, never left running.
    pub async fn render(&self, url: &str, budget: Duration) -> Result<Rendered, String> {
        self.render_with_hint(url, budget, render::RenderHint::default())
            .await
    }

    /// Render `url` with caller + learned-host hints (adaptive wait window,
    /// reload eligibility, per-call retry ceiling, and post-render tab parking
    /// to reclaim renderer RAM while keeping Chrome 100% warm).
    pub async fn render_with_hint(
        &self,
        url: &str,
        budget: Duration,
        hint: render::RenderHint,
    ) -> Result<Rendered, String> {
        let started = Instant::now();
        btrace!("render: start {url} (budget {}ms)", budget.as_millis());
        crate::fetch::guards::validate_url_basic(url).map_err(|e| e.to_string())?;
        let lease = self.pool.lease_within(budget).await?;
        let left = budget.saturating_sub(started.elapsed());
        tokio::time::timeout(left, self.pool.guard(&lease, left))
            .await
            .map_err(|_| "browser proxy check timed out")??;
        let cold = render_is_cold(ONE_COMMAND_RENDER, self.launch_ms(lease.id()));
        btrace!(
            "render: lane{} warmth {:?}, leased after {}ms",
            lease.id(),
            self.lane_warmth(lease.id()),
            started.elapsed().as_millis()
        );
        // Harvest rides along: the browser is already running for this render, and
        // the wire the page's own program uses only exists now. Fast path for a
        // warm lane: attach directly to the already-open DevTools port (~3 ms)
        // without spawning a `bladebro state tabs` subprocess. Fall back to `ping`
        // only when the lane is cold and needs Chrome booted first.
        let harvesting = harvest_configured();
        let mut sensor = None;
        let mut harvest_note = String::new();
        if harvesting && ONE_COMMAND_RENDER {
            // Workaround (see ONE_COMMAND_RENDER): no browser outlives a command,
            // so there is nothing to attach to before the render's own command.
            harvest_note =
                "network capture is off on Windows: each Bladebro command starts its own browser"
                    .into();
        } else if harvesting {
            let left = budget.saturating_sub(started.elapsed());
            if left < Duration::from_secs(2) {
                return Err(format!(
                    "caller deadline exhausted before lane{} started",
                    lease.id()
                ));
            }
            let known_port = cdp::port(&lease.home()).await;
            let direct = match known_port {
                Some(port) => cdp::Sensor::attach(port).await.map_err(|error| {
                    btrace!("render: attach to recorded port {port} failed: {error}");
                }),
                None => {
                    btrace!("render: no recorded DevTools port for lane{}", lease.id());
                    Err(())
                }
            };
            if let Ok(attached) = direct {
                btrace!("render: attached to running browser on port {known_port:?}");
                sensor = Some(attached);
            } else {
                btrace!("render: falling back to ping (bladebro state tabs) to start the browser");
                let ping_budget = left.min(Duration::from_secs(20));
                match self.pool.ping(&lease, ping_budget).await {
                    Ok(_) => match cdp::port(&lease.home()).await {
                        Some(port) => match cdp::Sensor::attach(port).await {
                            Ok(attached) => sensor = Some(attached),
                            Err(error) => harvest_note = error,
                        },
                        None => harvest_note = "the lane's DevTools port was not found".into(),
                    },
                    Err(error) => harvest_note = format!("the lane did not start: {error}"),
                }
            }
        }
        let remaining = budget.saturating_sub(started.elapsed());
        if remaining < Duration::from_secs(2) {
            if let Some(sensor) = sensor {
                let _ = sensor.finish(Vec::new(), false).await;
            }
            return Err(format!(
                "caller deadline left {}ms after lane{} start",
                remaining.as_millis(),
                lease.id()
            ));
        }
        let page = render::page_budget(remaining);
        let norm_req = url.split('#').next().unwrap_or(url).trim_end_matches('/');
        let force_reload = self.pool.last_url(lease.id()).is_some_and(|prev| {
            prev.split('#')
                .next()
                .unwrap_or(&prev)
                .trim_end_matches('/')
                == norm_req
        });
        let plan = render::plan_with_hint(url, page, force_reload, hint);
        // Workaround (see ONE_COMMAND_RENDER): read cookies inside the render.
        let plan_cookies = harvesting && ONE_COMMAND_RENDER;
        let (plan, cookie_step) = if plan_cookies {
            render::with_cookie_step(&plan)
        } else {
            (plan, 0)
        };
        btrace!(
            "render: pass 1 (force_reload {force_reload}, sensor {}, harvest note {harvest_note:?})",
            sensor.is_some()
        );
        // The command must not outlive the caller's deadline: a lane that cannot
        // start inside the budget is a wall reported on time, not a read that
        // arrives after the caller stopped waiting.
        let ceiling = remaining.max(Duration::from_millis(500));
        let pass1_started = Instant::now();
        let raw = match self
            .pool
            .run_with_stdin(
                &lease,
                &["run", "-", "--json"],
                Some(plan.as_bytes()),
                ceiling,
            )
            .await
        {
            Ok(raw) => raw,
            Err(error) => {
                btrace!("render: pass 1 failed: {error}");
                // Clear last_url so a subsequent retry of this URL forces a
                // fresh navigation instead of hitting Bladebro's `already here`.
                self.pool.set_last_url(lease.id(), None);
                if let Some(sensor) = sensor {
                    let _ = sensor.finish(Vec::new(), true).await;
                }
                return Err(error);
            }
        };
        let pass1_ms = pass1_started.elapsed().as_millis() as u64;
        let text = String::from_utf8_lossy(&raw).into_owned();
        let mut rendered = match render::read_in_lane(&text, &lease.home()).await {
            Ok(r) => r,
            Err(error) => {
                self.pool.set_last_url(lease.id(), None);
                if let Some(sensor) = sensor {
                    let _ = sensor.finish(Vec::new(), true).await;
                }
                return Err(error);
            }
        };
        rendered.pass1_ms = pass1_ms;
        let mut cookies_captured = false;
        if let Some(cookies) = render::cookie_step_cookies(&text, cookie_step) {
            btrace!("render: plan's cookies step read {} cookies", cookies.len());
            rendered.cookies = cookies;
            cookies_captured = true;
        }

        // Reject an obvious mid-render tab mismatch before deciding whether to
        // reload, so we never reload another process's page. When a CDP sensor
        // is active, defer rejection to the post-`sensor.finish()` ownership
        // check below (which has real CDP `nav_events` to prove legitimate
        // JS/meta-refresh cross-site redirects), but still suppress Pass-2 reload.
        let pre_ownership_ok = render::verify_render_ownership(
            url,
            rendered.nav_url.as_deref(),
            rendered.final_url.as_deref(),
            &[],
        );
        if sensor.is_none()
            && let Err(mismatch) = pre_ownership_ok
        {
            self.pool.set_last_url(lease.id(), None);
            return Err(mismatch);
        }

        // Per-call retry budget: if pass 1 landed on a transient JS/Turnstile
        // challenge and both the caller budget and per-call retry ceiling allow
        // it, run ONE tight reload on the same warm lane (keeping any clearance
        // cookies minted on pass 1, never clicking/typing/solving).
        let elapsed_after_p1 = started.elapsed();
        let post_pass1_left = budget.saturating_sub(elapsed_after_p1);
        let retry_elapsed_ceiling = Duration::from_secs(if cold { 20 } else { 16 });
        let wants_reload = pre_ownership_ok.is_ok()
            && render::should_reload_challenge_with_hint(&rendered, url, hint);
        btrace!(
            "render: pass 1 done in {pass1_ms}ms, read_chars {}, walled {:?}, wants reload {wants_reload}, left {}ms",
            rendered.read_chars,
            rendered.walled,
            post_pass1_left.as_millis()
        );
        if post_pass1_left >= Duration::from_secs(4)
            && elapsed_after_p1 <= retry_elapsed_ceiling
            && wants_reload
        {
            btrace!("render: pass 2 (reload)");
            let pass2_started = Instant::now();
            let pass2_ceiling = pass2_ceiling(post_pass1_left, ONE_COMMAND_RENDER);
            let retry_plan =
                render::retry_plan_for(url, render::page_budget(pass2_ceiling), ONE_COMMAND_RENDER);
            let (retry_plan, retry_cookie_step) = if plan_cookies {
                render::with_cookie_step(&retry_plan)
            } else {
                (retry_plan, 0)
            };
            rendered.reloaded = true;
            if let Ok(retry_raw) = self
                .pool
                .run_with_stdin(
                    &lease,
                    &["run", "-", "--json"],
                    Some(retry_plan.as_bytes()),
                    pass2_ceiling,
                )
                .await
            {
                let pass2_ms = pass2_started.elapsed().as_millis() as u64;
                let retry_text = String::from_utf8_lossy(&retry_raw);
                if let Ok(mut retried) = render::read_in_lane(&retry_text, &lease.home()).await
                    && (retried.read_chars > rendered.read_chars
                        || (retried.walled.is_none() && rendered.walled.is_some()))
                {
                    retried.nav_url = retried.nav_url.or(rendered.nav_url);
                    // The reloaded page's jar, when its plan read one; else
                    // pass 1's (the reload keeps pass 1's cookies anyway).
                    match render::cookie_step_cookies(&retry_text, retry_cookie_step) {
                        Some(cookies) => {
                            retried.cookies = cookies;
                            cookies_captured = true;
                        }
                        None => retried.cookies = std::mem::take(&mut rendered.cookies),
                    }
                    retried.pass1_ms = pass1_ms;
                    retried.pass2_ms = pass2_ms;
                    retried.reloaded = true;
                    rendered = retried;
                } else {
                    rendered.pass2_ms = pass2_ms;
                }
            } else {
                rendered.pass2_ms = pass2_started.elapsed().as_millis() as u64;
            }
        }

        let landed = rendered
            .final_url
            .clone()
            .unwrap_or_else(|| url.to_string());
        rendered.elapsed = started.elapsed();
        rendered.lane = lease.id();
        rendered.cold = cold;
        rendered.url = url.to_string();
        // Workaround (see ONE_COMMAND_RENDER): the render's Chrome exited with
        // its command, so there is no tab to park, and trying costs a ~2 s
        // DevTools connect to a dead port. Counted as already parked.
        let mut tab_parked = ONE_COMMAND_RENDER;
        let mut nav_events = Vec::new();
        if let Some(sensor) = sensor {
            // Query only the canonical landed URL so a cross-host redirect
            // never mixes pre-redirect site A's cookies into site B's jar.
            let cookie_urls = vec![landed.clone()];
            // Read cookies first on the open CDP socket, then park the warm tab
            // back on `about:blank` + GC so the site's DOM/images/JS heap are
            // freed while Chrome, its profile, cookies, and stealth stay warm.
            let captured = sensor.finish(cookie_urls, true).await;
            rendered.transcript = captured.entries;
            nav_events = captured.nav_events;
            tab_parked = captured.tab_parked;
            if captured.cookies_captured {
                rendered.cookies = captured.cookies;
                cookies_captured = true;
            }
            if rendered.transcript.is_empty() && !captured.note.is_empty() {
                harvest_note = captured.note;
            }
        }
        // Full render ownership verification (including CDP main-frame redirect
        // chain): reject and never return/cache/harvest a tab hijack (#493).
        match render::verify_render_ownership(
            url,
            rendered.nav_url.as_deref(),
            rendered.final_url.as_deref(),
            &nav_events,
        ) {
            Ok(verified_redirect) => rendered.verified_redirect = verified_redirect,
            Err(mismatch) => {
                if !tab_parked {
                    let _ = cdp::park_lane_tab(&lease.home()).await;
                }
                self.pool.set_last_url(lease.id(), None);
                return Err(mismatch);
            }
        }
        // SSRF & local-rule gate on every main-frame URL the render actually
        // reached (HTTP redirects, meta-refresh, or script navigations): never
        // return, cache, or harvest a private/loopback/metadata/denied target.
        // Scope CDP nav events to the main frame so third-party ad/Turnstile
        // iframes blocked in /etc/hosts never cause false positives.
        let mut reached_urls: Vec<&str> = vec![landed.as_str()];
        if let Some(nav) = rendered.nav_url.as_deref()
            && nav != landed
            && (nav.starts_with("http://") || nav.starts_with("https://"))
        {
            reached_urls.push(nav);
        }
        let main_frame_id = nav_events
            .iter()
            .find(|ev| {
                ev.url == url
                    || ev.url == landed
                    || rendered.nav_url.as_deref() == Some(ev.url.as_str())
            })
            .map(|ev| ev.frame_id.as_str());
        if let Some(fid) = main_frame_id {
            for ev in nav_events.iter().filter(|ev| ev.frame_id == fid) {
                if (ev.url.starts_with("http://") || ev.url.starts_with("https://"))
                    && !reached_urls.contains(&ev.url.as_str())
                {
                    reached_urls.push(ev.url.as_str());
                }
            }
        }
        for target in reached_urls {
            if let Err(err) = crate::fetch::guards::ensure_url_safe(target).await {
                if !tab_parked {
                    let _ = cdp::park_lane_tab(&lease.home()).await;
                }
                self.pool.set_last_url(lease.id(), None);
                return Err(format!("tier-2 redirect blocked: {err}"));
            }
        }
        // Never under the workaround: a separate command would start one more
        // browser just to read a jar the render plan already tried to read.
        if harvesting && !cookies_captured && !ONE_COMMAND_RENDER {
            btrace!("render: CDP gave no cookies, running bladebro state cookies");
            // Fallback only when CDP did not attach: read cookies via CLI from
            // the canonical landed URL so apex->www redirects capture the right jar.
            let cookie_budget = budget
                .saturating_sub(started.elapsed())
                .clamp(Duration::from_secs(2), Duration::from_secs(5));
            match self
                .pool
                .text(&lease, &["state", "cookies", &landed], cookie_budget)
                .await
            {
                Ok(text) => rendered.cookies = harvest::parse_cookies(&text),
                Err(error) => {
                    if harvest_note.is_empty() {
                        harvest_note = format!("cookies not read: {error}");
                    }
                }
            }
        }
        if !tab_parked {
            let _ = cdp::park_lane_tab(&lease.home()).await;
        }
        // Keep `landed` in `last_url` even after CDP tab parking: Bladebro's
        // daemon tracks its own last-navigated URL in memory and would
        // short-circuit a repeat render of the exact same URL with `already here`
        // unless `force_reload` resets through Bladebro's own `about:blank` step.
        btrace!(
            "render: done in {}ms on lane{}, landed {landed}, tab parked {tab_parked}",
            started.elapsed().as_millis(),
            lease.id()
        );
        self.pool.set_last_url(lease.id(), Some(landed));
        rendered.harvest_note = harvest_note;
        Ok(rendered)
    }

    /// Start a lane's browser without rendering anything, so the next escalation
    /// is warm. Used by `donsetch browser warm`.
    pub async fn warm(&self) -> Result<(), String> {
        let lease = self.pool.lease_within(Duration::from_secs(60)).await?;
        self.pool.guard(&lease, Duration::from_secs(60)).await?;
        self.pool
            .run(
                &lease,
                &["nav", "about:blank", "--json"],
                Duration::from_secs(60),
            )
            .await
            .map(|_| ())
    }

    /// True when another DonSeTch process currently holds `lane{id}`'s OS lock.
    pub fn lane_in_use(&self, id: usize) -> bool {
        self.pool.is_locked_elsewhere(id)
    }

    /// The installed binary's version, probed once.
    pub fn version(&self) -> Option<String> {
        let mut cached = self
            .version
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cached.is_none() {
            *cached = Some(self.pool.probe_version());
        }
        cached.clone().flatten()
    }

    /// Stop every lane's browser. `wipe` deletes the lanes' data too.
    pub async fn shutdown(&self, wipe: bool) {
        self.pool.shutdown(wipe).await;
    }
}

fn tier_slot() -> &'static Mutex<Option<Option<Arc<Tier2>>>> {
    static TIER: OnceLock<Mutex<Option<Option<Arc<Tier2>>>>> = OnceLock::new();
    TIER.get_or_init(|| Mutex::new(None))
}

/// The process-wide tier: discovered once, shared by every read in this process
/// (the MCP daemon's concurrent calls lease the same pool). Refreshed live via
/// [`refresh_tier`] when native Bladebro is auto-installed mid-process.
pub fn tier() -> Option<Arc<Tier2>> {
    let mut slot = tier_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(cached) = slot.as_ref() {
        return cached.clone();
    }
    let discovered = Tier2::discover();
    *slot = Some(discovered.clone());
    discovered
}

/// Re-probe the installed Bladebro binary and refresh the process-wide tier
/// singleton (used after `install::install_native` lands a fresh binary).
pub fn refresh_tier() -> Option<Arc<Tier2>> {
    let discovered = Tier2::discover();
    let mut slot = tier_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *slot = Some(discovered.clone());
    discovered
}

/// Return the active tier-2 pool, installing Bladebro with explicit opt-in on
/// first need when tier 2 is enabled and no binary is present yet.
pub async fn ensure_tier() -> Option<Arc<Tier2>> {
    if let Some(existing) = tier() {
        return Some(existing);
    }
    if crate::config::cfg().browser.tier == BrowserTier::Off {
        return None;
    }
    install::ensure_auto_installed().await?;
    refresh_tier()
}

/// Locate an installed Bladebro binary using the configured path and default
/// search locations (read-only; never downloads anything).
pub fn find_installed_binary() -> Option<PathBuf> {
    find_binary(&crate::config::cfg().browser.bladebro_path)
}

/// Whether tier 2 can run at all here, with the reason it cannot.
pub fn availability() -> Result<u64, &'static str> {
    match tier() {
        Some(tier) => Ok(tier.lanes() as u64),
        None => {
            if crate::config::cfg().browser.tier == BrowserTier::Off {
                Err("off")
            } else {
                Err("no bladebro")
            }
        }
    }
}

/// `<cache>/browser`: the lanes' data root, private to this install.
pub(super) fn root() -> PathBuf {
    crate::paths::cache_dir().join("browser")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Find the `bladebro` binary:
/// 1. Explicit `[browser] bladebro_path` (always wins);
/// 2. `DONSETCH_BLADEBRO_INSTALL_DIR` when explicitly set;
/// 3. Bundled sibling beside `donsetch` (`<exe_dir>/bladebro(.exe)`);
/// 4. DonSeTch-managed fallback bin (`<cache_dir>/bin/bladebro(.exe)`);
/// 5. `PATH` and standard user/system install directories.
fn find_binary(configured: &str) -> Option<PathBuf> {
    let configured = configured.trim();
    if !configured.is_empty() {
        let path = PathBuf::from(configured);
        return is_executable(&path).then_some(path);
    }
    let names: &[&str] = if cfg!(windows) {
        &["bladebro.exe", "bladebro.cmd"]
    } else {
        &["bladebro"]
    };
    let mut dirs_to_search: Vec<PathBuf> = Vec::new();
    if let Some(override_dir) = install::install_dir_override() {
        dirs_to_search.push(override_dir);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Ok(canonical) = std::fs::canonicalize(&exe)
            && let Some(dir) = canonical.parent()
        {
            dirs_to_search.push(dir.to_path_buf());
        }
        if let Some(dir) = exe.parent()
            && !dirs_to_search.iter().any(|existing| existing == dir)
        {
            dirs_to_search.push(dir.to_path_buf());
        }
    }
    dirs_to_search.push(install::managed_bin_dir());
    if let Some(path) = std::env::var_os("PATH") {
        dirs_to_search.extend(std::env::split_paths(&path));
    }
    if let Some(home) = dirs::home_dir() {
        dirs_to_search.push(home.join(".local/bin"));
        dirs_to_search.push(home.join(".cargo/bin"));
        dirs_to_search.push(home.join(".npm-global/bin"));
    }
    #[cfg(windows)]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        dirs_to_search.push(PathBuf::from(appdata).join("npm"));
    }
    #[cfg(target_os = "macos")]
    dirs_to_search.push(PathBuf::from("/opt/homebrew/bin"));
    #[cfg(unix)]
    {
        dirs_to_search.push(PathBuf::from("/usr/local/bin"));
        dirs_to_search.push(PathBuf::from("/usr/bin"));
    }
    for dir in dirs_to_search {
        for name in names {
            let candidate = dir.join(name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

pub(super) fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// `donsetch stop`: shut every lane down without deleting what they learned.
pub async fn stop_all() {
    if let Some(tier) = tier() {
        tier.shutdown(false).await;
    }
}

/// The same, synchronously: a crashed or exited donsetch leaves the lane's
/// daemon holding a Chromium, and `donsetch stop` may not be running on a
/// runtime. Every lane directory that exists is asked to stop, whether or not
/// this process ever used it.
pub fn stop_lanes_blocking() -> usize {
    let cfg = &crate::config::cfg().browser;
    let Some(binary) = find_binary(&cfg.bladebro_path) else {
        return 0;
    };
    let mut stopped = 0;
    for id in 0..4 {
        let home = root().join(format!("lane{id}"));
        if !home.is_dir() {
            continue;
        }
        let status = std::process::Command::new(&binary)
            .arg("stop")
            .env("BLADE_HOME", &home)
            .env("BLADE_NO_UPDATE_CHECK", "1")
            .env("BLADE_PLAIN", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        if status.map(|s| s.success()).unwrap_or(false) {
            stopped += 1;
        }
    }
    stopped
}

/// `donsetch browser reset`: shut every lane down and delete its data (profile,
/// cookies, artifacts, mined state). Stops all existing lane dirs (`0..4`) even
/// when `browser.tier == Off` or `browser.lanes` was lowered.
pub async fn reset() {
    if let Some(tier) = tier() {
        tier.shutdown(true).await;
    }
    let _ = tokio::task::spawn_blocking(stop_lanes_blocking).await;
    let _ = tokio::fs::remove_dir_all(root()).await;
}

/// The seed mode, for status output.
pub fn seed_mode() -> SeedMode {
    crate::config::cfg().browser.seed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_binary_is_not_an_installed_binary() {
        assert!(!is_executable(Path::new("/nonexistent/bladebro")));
        assert!(is_executable(Path::new("/bin/sh")) || cfg!(windows));
    }

    #[test]
    fn the_lane_root_lives_under_the_cache_dir() {
        let root = root();
        assert!(root.ends_with("browser"), "{}", root.display());
    }

    #[test]
    fn a_one_command_render_is_cold_even_on_a_warm_lane() {
        assert!(render_is_cold(true, 0));
        assert!(render_is_cold(true, WARM_RESTART_MS));
        // Negative: a persistent lane keeps its recorded warmth.
        assert!(!render_is_cold(false, 0));
        assert!(render_is_cold(false, WARM_RESTART_MS));
        assert!(render_is_cold(false, COLD_LAUNCH_MS));
    }

    #[test]
    fn a_one_command_pass_2_gets_the_whole_remaining_budget() {
        let left = Duration::from_millis(23_145);
        assert_eq!(pass2_ceiling(left, true), left);
        // Negative: a reload in a running browser stays capped at 9 s, and
        // never exceeds what is left.
        assert_eq!(pass2_ceiling(left, false), Duration::from_secs(9));
        let short = Duration::from_secs(5);
        assert_eq!(pass2_ceiling(short, false), short);
    }

    #[test]
    fn one_command_lane_never_reports_warm_even_within_idle_window() {
        let t = 1_000_000;
        // Never launched -> Cold on both platforms.
        assert_eq!(lane_warmth_for(None, t, 300, true, true), LaneWarmth::Cold);
        assert_eq!(lane_warmth_for(None, t, 300, true, false), LaneWarmth::Cold);
        // Previously launched on Windows (one_command_render=true) -> Idle,
        // so launch_ms/launch_ms_worst still reserve Chrome restart time.
        assert_eq!(
            lane_warmth_for(Some(t - 10), t, 300, true, true),
            LaneWarmth::Idle
        );
        // Negative: persistent Unix lane with live socket inside idle window stays Warm.
        assert_eq!(
            lane_warmth_for(Some(t - 10), t, 300, true, false),
            LaneWarmth::Warm
        );
        assert_eq!(
            lane_warmth_for(Some(t - 10), t, 300, false, false),
            LaneWarmth::Idle
        );
    }
}
