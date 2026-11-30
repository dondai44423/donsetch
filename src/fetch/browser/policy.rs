//! When a browser is worth starting, and what the next read learns from it.
//!
//! The gate is the cheap half of the tier: a browser that renders a site nobody
//! asked about is 8 wasted seconds and a browser's worth of RAM, so the decision
//! is made from the local engine's own classification and from what this host's
//! renders have actually produced before. The learned half is the payment: every
//! render records whether it carried content or the same wall, and a host whose
//! renders have never carried content stops being escalated instead of burning a
//! browser cycle per read.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config::BrowserTier;

/// How long a host whose renders never carried content waits before one more try.
const RETRY_AFTER_SECS: u64 = 6 * 3600;
/// Floor for a per-host learned render cache window (1 minute).
pub const MIN_RENDER_TTL_SECS: u64 = 60;
/// Base IP-health backoff when a host tightens mid-session or returns 429 (15 min).
pub const TIGHTEN_BASE_SECS: u64 = 15 * 60;
/// Hard ceiling on per-host IP-health backoff (6 hours).
pub const TIGHTEN_CAP_SECS: u64 = 6 * 3600;

/// What this host's renders have produced, kept in learned state beside the
/// identity scores. Written only by a completed escalation.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BrowserMemory {
    /// Escalations started here.
    #[serde(default)]
    pub attempts: u32,
    /// Escalations whose rendered page carried content.
    #[serde(default)]
    pub ok: u32,
    /// Escalations whose rendered page was still a wall or a shell.
    #[serde(default)]
    pub fail: u32,
    /// Consecutive renders with no content. Two in a row is a host that does not
    /// serve content to a browser either (or whose IP wall just tightened).
    #[serde(default)]
    pub fail_streak: u32,
    #[serde(default)]
    pub last_ok: u64,
    #[serde(default)]
    pub last_fail: u64,
    /// Wall-clock of the last render, and its running mean: what an escalation
    /// here costs, so a deadline can be judged before starting one.
    #[serde(default)]
    pub last_ms: u64,
    #[serde(default)]
    pub ms_ewma: f32,
    /// The wall the last render itself reported (`datadome`, `cloudflare`, …).
    #[serde(default)]
    pub wall_vendor: Option<String>,
    /// When a rendered page was last stored for reuse, with its URL hash, its
    /// normalized text hash, and the learned window it may be served for.
    #[serde(default)]
    pub render_at: u64,
    #[serde(default)]
    pub render_url_hash: u64,
    #[serde(default)]
    pub render_hash: u64,
    #[serde(default)]
    pub render_ttl: u64,
    /// Count of reads answered from the render cache without starting a browser.
    #[serde(default)]
    pub render_reused: u32,
    /// Harvest: the rung that made a local read of this host work again
    /// (`contract`, `cookies`), when it was proven, and how often a proven rung
    /// has since broken.
    #[serde(default)]
    pub harvest_rung: Option<String>,
    #[serde(default)]
    pub harvest_proven: u64,
    #[serde(default)]
    pub harvest_broken: u32,
    /// Per-host IP-health guard: unix seconds until which escalations and cold
    /// probes back off because DataDome/Akamai/429 tightened on this IP.
    #[serde(default)]
    pub tightened_until: u64,
    #[serde(default)]
    pub tightened_reason: Option<String>,
    /// Learned warm Pass-1 clear duration EWMA (ms) so future wait windows fit
    /// this host tightly without stalling on failures.
    #[serde(default)]
    pub clear_ms_ewma: f32,
    /// Pass-2 challenge reload telemetry: once a host proves reloading never
    /// clears its wall (`reload_wasted >= 1 && reload_helped == 0`), skip Pass 2
    /// automatically on subsequent attempts.
    #[serde(default)]
    pub reload_helped: u32,
    #[serde(default)]
    pub reload_wasted: u32,
    /// Times Tier 2 rescued an HTTP 200 unhydrated SPA shell on this host, plus
    /// the most recent rescue timestamp (enables learned browser-first routing
    /// for JS-only SPAs with 6h graduation recheck).
    #[serde(default)]
    pub shell_rescued: u32,
    #[serde(default)]
    pub last_shell_rescue: u64,
}

impl BrowserMemory {
    /// A render here has never carried content: stop spending browsers on it —
    /// for a while. A wall can be lifted and a page that was gone can come back,
    /// so the host is retried after the cooldown instead of being written off.
    pub fn exhausted(&self, now: u64) -> bool {
        self.ok == 0
            && self.fail_streak >= 2
            && self.last_fail > 0
            && self.last_fail <= now
            && now - self.last_fail < RETRY_AFTER_SECS
    }

    /// Active per-host IP-health backoff: returns `(remaining_secs, reason)` while
    /// this host is cooling off from mid-session tightening or rate limiting.
    pub fn ip_cooldown(&self, now: u64) -> Option<(u64, &str)> {
        if self.tightened_until <= now {
            return None;
        }
        let remaining = self.tightened_until - now;
        // Corrupt or far-future persisted timestamp must never create an immortal lock.
        if remaining > TIGHTEN_CAP_SECS + 60 {
            return None;
        }
        let reason = self
            .tightened_reason
            .as_deref()
            .unwrap_or("IP-health backoff");
        Some((remaining, reason))
    }

    /// True when policy currently suppresses escalation or probing on this host.
    pub fn blocked_by_policy(&self, now: u64) -> bool {
        self.exhausted(now) || self.ip_cooldown(now).is_some()
    }

    /// True when this host holds proven HTML clearance cookies (so any page on
    /// the host should try plain-HTTP tier 1 before browser-first shortcutting).
    pub fn allows_cookies_tier1(&self) -> bool {
        matches!(
            self.harvest_rung.as_deref(),
            Some("cookies" | "cookies+contract")
        )
    }

    /// True when this host holds at least one proven mined API contract.
    pub fn has_contract_rung(&self) -> bool {
        matches!(
            self.harvest_rung.as_deref(),
            Some("contract" | "cookies+contract")
        )
    }

    /// Effective render cache window for this host, bounded by the configured ceiling.
    pub fn effective_render_ttl(&self, ceiling_secs: u64) -> u64 {
        if ceiling_secs == 0 {
            return 0;
        }
        if self.render_ttl == 0 {
            return ceiling_secs;
        }
        let floor = MIN_RENDER_TTL_SECS.min(ceiling_secs);
        self.render_ttl.clamp(floor, ceiling_secs)
    }

    /// Record a cache hit so reuse is visible in `donsetch browser status`.
    pub fn note_render_reused(&mut self) {
        self.render_reused = self.render_reused.saturating_add(1);
    }

    /// Arm or extend a per-host IP-health backoff when WAF blocks or 429s tighten
    /// mid-session on the local IP.
    pub fn note_ip_tightening(&mut self, reason: &str, backoff_secs: u64, now: u64) {
        let bounded = backoff_secs.min(TIGHTEN_CAP_SECS);
        let until = now.saturating_add(bounded);
        if until > self.tightened_until {
            self.tightened_until = until;
            self.tightened_reason = Some(reason.to_string());
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn note_render(
        &mut self,
        ok: bool,
        ms: u64,
        wall: Option<&str>,
        http_status: Option<u16>,
        url_hash: u64,
        text_hash: Option<u64>,
        prev_obs: Option<(u64, u64)>,
        ceiling_secs: u64,
        now: u64,
    ) {
        self.attempts = self.attempts.saturating_add(1);
        self.last_ms = ms;
        let ms = ms as f32;
        self.ms_ewma = if self.attempts <= 1 {
            ms
        } else {
            self.ms_ewma * 0.7 + ms * 0.3
        };
        if ok {
            self.ok = self.ok.saturating_add(1);
            self.fail_streak = 0;
            self.last_ok = now;
            self.tightened_until = 0;
            self.tightened_reason = None;
            if ceiling_secs > 0 {
                let floor = MIN_RENDER_TTL_SECS.min(ceiling_secs);
                if let Some(hash) = text_hash {
                    // Prefer the exact URL's previous on-disk observation (works
                    // across interleaved multi-page browsing); fall back to the
                    // host's last single-URL slot when no disk file existed.
                    let previous = prev_obs
                        .filter(|&(prev_at, prev_hash)| {
                            prev_at > 0 && prev_hash != 0 && now >= prev_at
                        })
                        .or_else(|| {
                            (self.render_url_hash == url_hash
                                && self.render_hash != 0
                                && self.render_at > 0
                                && now >= self.render_at)
                                .then_some((self.render_at, self.render_hash))
                        });
                    if let Some((prev_at, prev_hash)) = previous {
                        let gap = now - prev_at;
                        let current = if self.render_ttl > 0 {
                            self.render_ttl
                        } else {
                            ceiling_secs
                        };
                        if hash == prev_hash {
                            // Unchanged across a meaningful gap: expand toward ceiling.
                            if gap >= 30 {
                                self.render_ttl = current
                                    .max(gap)
                                    .saturating_add(current / 2)
                                    .clamp(floor, ceiling_secs);
                            } else if self.render_ttl == 0 {
                                self.render_ttl = ceiling_secs;
                            }
                        } else {
                            // Content changed within `gap`: shrink window to match real churn.
                            let observed = if gap > 0 { gap / 2 } else { current / 2 };
                            self.render_ttl = observed.min(current / 2).clamp(floor, ceiling_secs);
                        }
                    } else if self.render_ttl == 0 {
                        self.render_ttl = ceiling_secs;
                    }
                    self.render_at = now;
                    self.render_url_hash = url_hash;
                    self.render_hash = hash;
                } else {
                    self.render_at = now;
                }
            }
        } else {
            self.fail = self.fail.saturating_add(1);
            self.fail_streak = self.fail_streak.saturating_add(1);
            self.last_fail = now;
            self.wall_vendor = wall.map(str::to_string);
            if http_status == Some(429) {
                // Explicit rate limit on the browser lane: back off immediately so
                // repeated renders do not burn this IP harder.
                let shift = self.fail_streak.saturating_sub(1).min(4);
                let backoff = (TIGHTEN_BASE_SECS << shift).min(TIGHTEN_CAP_SECS);
                self.note_ip_tightening("rate limited (429) on this IP", backoff, now);
            } else if self.ok > 0 && self.fail_streak >= 2 {
                // A host that previously rendered content now failed twice in a row:
                // WAF tightened on this IP mid-session.
                let shift = self.fail_streak.saturating_sub(2).min(4);
                let backoff = (TIGHTEN_BASE_SECS << shift).min(TIGHTEN_CAP_SECS);
                let reason = match wall {
                    Some(v) => format!("{v} tightened on this IP"),
                    None => "wall tightened on this IP".to_string(),
                };
                self.note_ip_tightening(&reason, backoff, now);
            }
        }
    }

    /// What an escalation here has been costing, when it is known.
    pub fn expected_ms(&self) -> Option<u64> {
        (self.attempts > 0 && self.ms_ewma > 0.0).then_some(self.ms_ewma as u64)
    }

    /// Whether a Pass-2 challenge reload is still worth trying on this host:
    /// false once a prior reload already failed with zero reload wins.
    pub fn allow_reload(&self) -> bool {
        !(self.reload_wasted >= 1 && self.reload_helped == 0)
    }

    /// Learned Pass-1 wait ceiling (seconds) from warm Pass-1 clears on this
    /// host, keeping repeat renders tight while giving slow auto-clearing sites
    /// enough room.
    pub fn learned_wait_secs(&self) -> Option<u64> {
        if self.ok < 2 || self.clear_ms_ewma <= 0.0 || !self.clear_ms_ewma.is_finite() {
            return None;
        }
        // Pass-1 total includes navigate (~2-4s) + wait; give ~1.5x margin capped to [4, 7]s.
        let secs = ((self.clear_ms_ewma / 1000.0).ceil() as u64).clamp(4, 7);
        Some(secs)
    }

    /// Build a render hint for this host from its learned memory.
    pub fn render_hint(&self, is_challenge: bool) -> super::render::RenderHint {
        super::render::RenderHint {
            is_challenge,
            wait_secs_override: self.learned_wait_secs(),
            allow_reload: self.allow_reload(),
        }
    }

    /// Record Pass-1 timing and whether a Pass-2 reload helped or wasted time.
    pub fn note_reload_outcome(&mut self, reloaded: bool, ok: bool, pass1_ms: u64, cold: bool) {
        if ok && !reloaded && !cold && pass1_ms > 0 {
            let ms = pass1_ms as f32;
            self.clear_ms_ewma = if self.clear_ms_ewma <= 0.0 {
                ms
            } else {
                self.clear_ms_ewma * 0.7 + ms * 0.3
            };
        }
        if reloaded {
            if ok {
                self.reload_helped = self.reload_helped.saturating_add(1);
            } else {
                self.reload_wasted = self.reload_wasted.saturating_add(1);
            }
        }
    }

    /// Record that Tier 2 rescued an HTTP 200 unhydrated SPA shell on this host.
    pub fn note_shell_rescue(&mut self, now: u64) {
        self.shell_rescued = self.shell_rescued.saturating_add(1);
        self.last_shell_rescue = now;
    }

    /// True when this host is a learned JS-shell SPA whose Tier-2 renders
    /// succeed and whose shell observation is still fresh (inside `recheck_secs`).
    pub fn is_learned_shell_host(&self, now: u64, recheck_secs: u64) -> bool {
        self.shell_rescued > 0
            && self.ok > 0
            && self.fail_streak == 0
            && self.last_shell_rescue > 0
            && self.last_shell_rescue <= now
            && now - self.last_shell_rescue < recheck_secs
    }
}

/// The escalation decision, with the reason it will be reported under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub go: bool,
    pub why: std::borrow::Cow<'static, str>,
}

impl Decision {
    fn no(why: &'static str) -> Self {
        Self {
            go: false,
            why: why.into(),
        }
    }
    fn no_owned(why: String) -> Self {
        Self {
            go: false,
            why: why.into(),
        }
    }
    fn yes(why: std::borrow::Cow<'static, str>) -> Self {
        Self { go: true, why }
    }
}

/// Everything the gate looks at. A struct, not a dozen arguments, so the reasons
/// stay readable at the call site.
pub struct Ask<'a> {
    pub tier: BrowserTier,
    /// A Bladebro binary was found.
    pub available: bool,
    /// The caller's remaining deadline.
    pub budget: Duration,
    /// What a browser start costs here (`0` when a lane is warm).
    pub launch_ms: u64,
    /// The read rides a proxy lane. The browser lane is direct-only: a render
    /// through a proxy is a different egress and a different identity.
    pub proxied: bool,
    /// The local engine's class for the answer.
    pub class: donsetch_fetch::Class,
    pub status: u16,
    /// The local engine's verdict said wall, whatever its class said: a
    /// challenge served with status 200 is still a challenge (measured: DataDome
    /// answers 200 with the interstitial, and the class alone called it content).
    pub walled: bool,
    /// The vendor the local engine named, if it named one.
    pub vendor: Option<&'a str>,
    pub memory: &'a BrowserMemory,
    /// Unix seconds; the cooldown on a host whose renders never carried content
    /// is measured against this.
    pub now: u64,
}

/// Decide whether to start a browser for this answer.
pub fn decide(ask: &Ask<'_>) -> Decision {
    use donsetch_fetch::Class;

    if ask.tier == BrowserTier::Off {
        return Decision::no("off");
    }
    if !ask.available {
        return Decision::no("no bladebro");
    }
    if ask.proxied {
        return Decision::no("proxied read");
    }
    // Empty 2xx (204/0-byte 200) and plain 5xx server errors (500/502/504) are
    // terminal origin states, never bot walls that a browser render can solve.
    if ask.class == Class::Empty
        || matches!(ask.status, 204 | 205)
        || (ask.class == Class::HttpError && !ask.walled)
    {
        return Decision::no("non-wall origin status");
    }
    // What the local engine made of the answer. A page it read as content is
    // never escalated, whatever a later stage thinks: the caller owns that call.
    // A refusal status alone is not enough either — 403 on a page the engine
    // read as content is a page that answered.
    let escalatable = ask.walled
        || matches!(
            ask.class,
            Class::WallState
                | Class::WallProgram
                | Class::WallContract
                | Class::WallIdentity
                | Class::Shell
                | Class::Incomplete
        )
        || (!matches!(ask.class, Class::Content | Class::Network | Class::Empty)
            && matches!(ask.status, 403 | 429 | 503));
    if !escalatable {
        return Decision::no("local engine did not report a wall");
    }
    if ask.memory.exhausted(ask.now) {
        return Decision::no("renders here have never carried content");
    }
    if let Some((remaining, reason)) = ask.memory.ip_cooldown(ask.now) {
        return Decision::no_owned(format!(
            "IP-health backoff: {reason} (retry in {}m)",
            remaining.div_ceil(60)
        ));
    }
    // The floor is what a browser start costs plus the page: with a warm lane a
    // render is worth starting on three seconds, cold it needs its launch too.
    let floor = Duration::from_millis(
        crate::config::cfg()
            .browser
            .deadline_floor_ms
            .saturating_add(if ask.launch_ms > 0 { ask.launch_ms } else { 0 }),
    );
    if ask.budget < floor {
        return Decision::no("deadline floor");
    }
    match ask.vendor {
        Some(vendor) => Decision::yes(format!("{vendor} wall").into()),
        None => Decision::yes("wall".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use donsetch_fetch::Class;

    fn ask<'a>(class: Class, memory: &'a BrowserMemory) -> Ask<'a> {
        Ask {
            tier: BrowserTier::Auto,
            available: true,
            budget: Duration::from_secs(30),
            launch_ms: 0,
            proxied: false,
            class,
            status: 403,
            walled: false,
            vendor: Some("datadome"),
            memory,
            now: 100,
        }
    }

    #[test]
    fn a_challenge_served_as_200_with_a_content_class_is_still_escalated() {
        // The live case: DataDome answers 200 with its interstitial and the
        // headless class says content. The verdict says otherwise.
        let memory = BrowserMemory::default();
        let mut a = ask(Class::Content, &memory);
        a.status = 200;
        a.walled = true;
        assert!(decide(&a).go);
        a.walled = false;
        assert!(
            !decide(&a).go,
            "without the verdict there is no wall to answer"
        );
    }

    #[test]
    fn a_wall_is_escalated_and_a_content_page_is_not() {
        let memory = BrowserMemory::default();
        assert!(decide(&ask(Class::WallIdentity, &memory)).go);
        assert!(decide(&ask(Class::Shell, &memory)).go);
        assert!(!decide(&ask(Class::Content, &memory)).go);
        assert!(!decide(&ask(Class::Network, &memory)).go);
    }

    #[test]
    fn off_never_starts_a_browser() {
        let memory = BrowserMemory::default();
        let mut a = ask(Class::WallIdentity, &memory);
        a.tier = BrowserTier::Off;
        assert_eq!(
            decide(&a),
            Decision {
                go: false,
                why: "off".into()
            }
        );
    }

    #[test]
    fn a_host_whose_renders_never_worked_stops_being_escalated() {
        let mut memory = BrowserMemory::default();
        memory.note_render(false, 8000, Some("datadome"), None, 1, None, None, 900, 1);
        assert!(
            decide(&ask(Class::WallIdentity, &memory)).go,
            "one failure is a data point"
        );
        memory.note_render(false, 8000, Some("datadome"), None, 1, None, None, 900, 2);
        let decision = decide(&ask(Class::WallIdentity, &memory));
        assert!(!decision.go);
        assert_eq!(decision.why, "renders here have never carried content");
        // A single content render resets the judgement.
        memory.note_render(true, 4000, None, None, 1, Some(42), None, 900, 3);
        assert!(decide(&ask(Class::WallIdentity, &memory)).go);
    }

    #[test]
    fn a_previously_working_host_backs_off_when_ip_wall_tightens() {
        let mut memory = BrowserMemory::default();
        memory.note_render(true, 3000, None, None, 1, Some(10), None, 900, 100);
        // First failure after working is tolerated (transient blip).
        memory.note_render(false, 4000, Some("akamai"), None, 1, None, None, 900, 120);
        assert!(memory.ip_cooldown(125).is_none());
        // Second consecutive failure arms per-host IP-health backoff even though ok > 0.
        memory.note_render(false, 4000, Some("akamai"), None, 1, None, None, 900, 130);
        assert!(memory.ip_cooldown(135).is_some());
        let mut a = ask(Class::WallIdentity, &memory);
        a.now = 135;
        let d = decide(&a);
        assert!(!d.go);
        assert!(d.why.contains("akamai tightened on this IP"), "{}", d.why);
        // After cooldown lapses, host gets another honest try.
        a.now = 130 + TIGHTEN_BASE_SECS + 1;
        assert!(decide(&a).go);
    }

    #[test]
    fn an_explicit_429_immediately_triggers_ip_health_backoff() {
        let mut memory = BrowserMemory::default();
        memory.note_render(false, 2000, None, Some(429), 1, None, None, 900, 1000);
        assert!(memory.ip_cooldown(1005).is_some());
        let mut a = ask(Class::WallIdentity, &memory);
        a.now = 1005;
        let d = decide(&a);
        assert!(!d.go);
        assert!(d.why.contains("429"), "{}", d.why);
    }

    #[test]
    fn render_ttl_learns_from_same_url_change_and_stability() {
        let mut memory = BrowserMemory::default();
        // First render initializes learned TTL to ceiling (900s).
        memory.note_render(true, 3000, None, None, 111, Some(0xAAA), None, 900, 1000);
        assert_eq!(memory.effective_render_ttl(900), 900);
        // Same URL changes 200s later -> shrinks TTL to observed churn (100s).
        memory.note_render(true, 3000, None, None, 111, Some(0xBBB), None, 900, 1200);
        assert_eq!(memory.effective_render_ttl(900), 100);
        // Same URL stays identical 150s later -> expands TTL toward ceiling (150 + 50 = 200).
        memory.note_render(true, 3000, None, None, 111, Some(0xBBB), None, 900, 1350);
        assert_eq!(memory.effective_render_ttl(900), 200);
        // Different URL on the same host does not corrupt the learned TTL.
        memory.note_render(true, 3000, None, None, 222, Some(0xCCC), None, 900, 1360);
        assert_eq!(memory.effective_render_ttl(900), 200);
        // Returning to URL 111 after interleaving URL 222 still learns via per-URL prev_obs!
        memory.note_render(
            true,
            3000,
            None,
            None,
            111,
            Some(0xBBB),
            Some((1350, 0xBBB)),
            900,
            1650,
        );
        assert_eq!(
            memory.effective_render_ttl(900),
            400,
            "interleaved multi-page browsing must still expand TTL when URL 111 stayed static"
        );
        // Respects smaller configured ceiling.
        assert_eq!(memory.effective_render_ttl(120), 120);
        // Zero ceiling disables caching without wiping learned value.
        assert_eq!(memory.effective_render_ttl(0), 0);
    }

    #[test]
    fn a_cold_lane_needs_its_launch_inside_the_deadline() {
        let memory = BrowserMemory::default();
        let mut a = ask(Class::WallIdentity, &memory);
        a.budget = Duration::from_secs(10);
        a.launch_ms = 15_000;
        assert_eq!(decide(&a).why, "deadline floor");
        a.launch_ms = 0;
        assert!(decide(&a).go);
    }

    #[test]
    fn adaptive_reload_and_wait_and_shell_rescue_learning() {
        let mut memory = BrowserMemory::default();
        assert!(memory.allow_reload());
        assert_eq!(memory.learned_wait_secs(), None);

        // One wasted Pass-2 reload with zero reload wins disables future reloads.
        memory.note_reload_outcome(true, false, 9_500, false);
        assert!(!memory.allow_reload());
        assert!(!memory.render_hint(true).allow_reload);

        // A host where reload actually helped keeps reload enabled.
        let mut cf = BrowserMemory::default();
        cf.note_reload_outcome(true, true, 7_000, false);
        cf.note_reload_outcome(true, false, 7_000, false);
        assert!(cf.allow_reload());

        // Two warm Pass-1 clears learn a tight wait window.
        let mut fast = BrowserMemory::default();
        fast.note_render(true, 3_200, None, Some(200), 1, Some(10), None, 900, 100);
        fast.note_reload_outcome(false, true, 3_200, false);
        fast.note_render(true, 3_400, None, Some(200), 2, Some(20), None, 900, 120);
        fast.note_reload_outcome(false, true, 3_400, false);
        assert_eq!(fast.learned_wait_secs(), Some(4));

        // Shell rescue marks SPA host for learned browser-first inside recheck window.
        fast.note_shell_rescue(200);
        assert!(fast.is_learned_shell_host(250, 3600));
        assert!(!fast.is_learned_shell_host(4000, 3600));
    }
}
