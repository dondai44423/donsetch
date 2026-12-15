//! Interactive Crimson-Noir MCP Setup & Connect TUI (`donsetch setup`).
//!
//! Reuses `crate::cli::settings::term` for zero-dependency, flicker-free
//! Linux/macOS/Windows raw-mode rendering with DonSeTch's exact Crimson-Noir theme.
//!
//! Safety invariants:
//! - Only `Enter` initiates a connect on the agent list (`Space` does nothing).
//! - Every write (`Enter`, `a`, `x`/`d`/`Delete`) opens a scrollable confirmation
//!   modal naming the file path, what will change or be lost, and requires an
//!   explicit `y` to write (`n`/`Esc` cancels; `Enter`/`Space` cannot confirm).
//! - Identical existing entries are a no-op (no prompt, no backup, no write).
//! - Every existing file is backed up once per session before its first write.

use std::io;
use std::time::{Duration, Instant};

use crate::DISPLAY_NAME;
use crate::cli::settings::term::{self, KeyEvent, TerminalGuard};

use super::SelfTestResult;
use super::harnesses::{
    self, ActionOutcome, BackupSession, CommandStyle, ConnectPlan, DisconnectPlan, EnvPaths,
    HarnessId, HarnessStatus, PlanKind, Scope,
};

#[derive(Debug, Clone)]
enum Modal {
    ConfirmConnect {
        plan: Box<ConnectPlan>,
        scroll: usize,
    },
    HermesInstallAnim {
        replace_builtin_web: bool,
        summary: String,
        backup_note: String,
        started_at: Instant,
    },
    ConfirmConnectAll {
        plans: Vec<ConnectPlan>,
        unchanged: Vec<String>,
        errors: Vec<String>,
        scroll: usize,
    },
    ConfirmRemove {
        plan: Box<DisconnectPlan>,
        scroll: usize,
    },
    Snippet {
        title: String,
        path_line: String,
        lines: Vec<String>,
        scroll: usize,
    },
    ManualGuide {
        scroll: usize,
    },
    Help,
}

impl Modal {
    fn is_confirmation(&self) -> bool {
        matches!(
            self,
            Self::ConfirmConnect { .. }
                | Self::ConfirmConnectAll { .. }
                | Self::ConfirmRemove { .. }
        )
    }
}

struct Toast {
    text: String,
    is_error: bool,
    expires_at: Instant,
}

struct SetupApp {
    env: EnvPaths,
    scope: Scope,
    style: CommandStyle,
    items: Vec<HarnessStatus>,
    selected: usize,
    scroll: usize,
    modal: Option<Modal>,
    toast: Option<Toast>,
    backups: BackupSession,
    changes: Vec<ActionOutcome>,
    last_test: Option<SelfTestResult>,
    tick: usize,
    boot_sweep: usize,
    flash_row: Option<(usize, Instant)>,
}

impl SetupApp {
    fn new(env: EnvPaths, scope: Scope, style: CommandStyle) -> Self {
        let items = harnesses::inspect_all(&env, scope);
        // Start cursor on the first detected-but-not-yet-connected harness if any,
        // else first detected, else Hermes (index 0).
        let selected = items
            .iter()
            .position(|h| h.detected && !h.connected)
            .or_else(|| items.iter().position(|h| h.detected))
            .unwrap_or(0);
        Self {
            env,
            scope,
            style,
            items,
            selected,
            scroll: 0,
            modal: None,
            toast: None,
            backups: BackupSession::new(),
            changes: Vec::new(),
            last_test: None,
            tick: 0,
            boot_sweep: 0,
            flash_row: None,
        }
    }

    fn refresh(&mut self) {
        self.items = harnesses::inspect_all(&self.env, self.scope);
        if self.selected >= self.items.len() {
            self.selected = self.items.len().saturating_sub(1);
        }
    }

    fn set_toast(&mut self, text: impl Into<String>, is_error: bool) {
        self.toast = Some(Toast {
            text: text.into(),
            is_error,
            expires_at: Instant::now() + Duration::from_secs(if is_error { 7 } else { 5 }),
        });
    }

    fn request_connect_selected(&mut self) {
        let Some(item) = self.items.get(self.selected) else {
            return;
        };
        let id = item.id;
        let cmd = harnesses::resolve_mcp_command(&self.style);
        match harnesses::plan_connect(&self.env, id, self.scope, &cmd) {
            Ok(plan) => match plan.kind {
                PlanKind::Unchanged => {
                    self.set_toast(
                        format!("✓ {} is already up to date — no changes needed", plan.name),
                        false,
                    );
                }
                PlanKind::Add | PlanKind::Replace(_) => {
                    self.modal = Some(Modal::ConfirmConnect {
                        plan: Box::new(plan),
                        scroll: 0,
                    });
                }
            },
            Err(e) => {
                self.set_toast(format!("✗ {e}"), true);
            }
        }
    }

    fn apply_confirmed_connect(&mut self, plan: &ConnectPlan) {
        if matches!(plan.kind, PlanKind::Unchanged) {
            self.set_toast(
                format!("✓ {} is already up to date — no changes needed", plan.name),
                false,
            );
            return;
        }
        match harnesses::apply_connect_plan(&self.env, plan, &mut self.backups) {
            Ok(outcome) => {
                self.flash_row = Some((self.selected, Instant::now() + Duration::from_millis(450)));
                let backup_note = outcome
                    .backup_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| format!(" (backup: {})", n.to_string_lossy()))
                    .unwrap_or_default();
                let summary = outcome.summary.clone();
                self.set_toast(format!("✓ {summary}{backup_note}"), false);
                self.record_change(outcome);
                self.refresh();
                if plan.harness == HarnessId::Hermes {
                    self.modal = Some(Modal::HermesInstallAnim {
                        replace_builtin_web: plan.hermes_replace_builtin_web.unwrap_or(true),
                        summary,
                        backup_note,
                        started_at: Instant::now(),
                    });
                }
            }
            Err(e) => {
                self.set_toast(format!("✗ {e}"), true);
            }
        }
    }

    fn request_disconnect_selected(&mut self) {
        let Some(item) = self.items.get(self.selected) else {
            return;
        };
        let id = item.id;
        match harnesses::plan_disconnect(&self.env, id, self.scope) {
            Ok(plan) => {
                if !plan.present {
                    self.set_toast(
                        format!("DonSeTch is not registered in {}", plan.name),
                        false,
                    );
                } else {
                    self.modal = Some(Modal::ConfirmRemove {
                        plan: Box::new(plan),
                        scroll: 0,
                    });
                }
            }
            Err(e) => {
                self.set_toast(format!("✗ {e}"), true);
            }
        }
    }

    fn apply_confirmed_remove(&mut self, plan: &DisconnectPlan) {
        match harnesses::apply_disconnect_plan(plan, &mut self.backups) {
            Ok(outcome) => {
                if outcome.action == "removed" {
                    self.flash_row =
                        Some((self.selected, Instant::now() + Duration::from_millis(450)));
                    let backup_note = outcome
                        .backup_path
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .map(|n| format!(" (backup: {})", n.to_string_lossy()))
                        .unwrap_or_default();
                    self.set_toast(format!("✓ {}{backup_note}", outcome.summary), false);
                    self.record_change(outcome);
                } else {
                    self.set_toast(outcome.summary, false);
                }
                self.refresh();
            }
            Err(e) => {
                self.set_toast(format!("✗ {e}"), true);
            }
        }
    }

    fn request_connect_all(&mut self) {
        let targets: Vec<HarnessId> = self
            .items
            .iter()
            .filter(|h| h.detected && h.id != HarnessId::McpJson)
            .map(|h| h.id)
            .collect();
        if targets.is_empty() {
            self.set_toast(
                "No installed agents auto-detected — select any harness and press Enter to review & configure",
                false,
            );
            return;
        }
        let cmd = harnesses::resolve_mcp_command(&self.style);
        let mut plans = Vec::new();
        let mut unchanged = Vec::new();
        let mut errors = Vec::new();
        for id in targets {
            match harnesses::plan_connect(&self.env, id, self.scope, &cmd) {
                Ok(plan) => match plan.kind {
                    PlanKind::Unchanged => unchanged.push(plan.name.to_string()),
                    PlanKind::Add | PlanKind::Replace(_) => plans.push(plan),
                },
                Err(e) => errors.push(format!("{}: {e}", id.display_name())),
            }
        }
        if plans.is_empty() {
            if !errors.is_empty() {
                self.set_toast(format!("✗ {}", errors.join("; ")), true);
            } else {
                self.set_toast(
                    format!(
                        "✓ All {} detected agent{} already up to date — no changes needed",
                        unchanged.len(),
                        if unchanged.len() == 1 { "" } else { "s" }
                    ),
                    false,
                );
            }
            return;
        }
        self.modal = Some(Modal::ConfirmConnectAll {
            plans,
            unchanged,
            errors,
            scroll: 0,
        });
    }

    fn apply_confirmed_connect_all(&mut self, plans: &[ConnectPlan]) {
        let mut ok_count = 0usize;
        let mut backup_count = 0usize;
        let mut errs: Vec<String> = Vec::new();
        for plan in plans {
            match harnesses::apply_connect_plan(&self.env, plan, &mut self.backups) {
                Ok(outcome) => {
                    ok_count += 1;
                    if outcome.backup_path.is_some() {
                        backup_count += 1;
                    }
                    self.record_change(outcome);
                }
                Err(e) => errs.push(format!("{}: {e}", plan.name)),
            }
        }
        self.refresh();
        if errs.is_empty() {
            let backup_note = if backup_count > 0 {
                format!(
                    " ({backup_count} backup{} saved)",
                    if backup_count == 1 { "" } else { "s" }
                )
            } else {
                String::new()
            };
            self.set_toast(
                format!(
                    "✓ Configured {ok_count} agent{}{backup_note} — restart them to activate DonSeTch",
                    if ok_count == 1 { "" } else { "s" }
                ),
                false,
            );
        } else {
            self.set_toast(
                format!("Configured {ok_count}; error: {}", errs.join("; ")),
                true,
            );
        }
    }

    fn open_snippet_modal(&mut self) {
        let Some(item) = self.items.get(self.selected) else {
            return;
        };
        let cmd = harnesses::resolve_mcp_command(&self.style);
        let existing = std::fs::read_to_string(&item.config_path).ok();
        let snippet = harnesses::manual_snippet(item.id, &cmd, existing.as_deref());
        let mut lines: Vec<String> = snippet.lines().map(String::from).collect();
        lines.push(String::new());
        lines.push(format!("After saving: {}", item.id.restart_hint()));
        self.modal = Some(Modal::Snippet {
            title: format!("{} ({}) — Manual Config", item.name, item.format),
            path_line: format!("File: {}", item.config_path.display()),
            lines,
            scroll: 0,
        });
    }

    fn run_self_test(&mut self) {
        let res = super::run_mcp_self_test();
        if res.ok {
            self.set_toast(
                format!(
                    "✓ Live MCP handshake OK — {} tools ready ({} ms): {}",
                    res.tools.len(),
                    res.elapsed_ms,
                    res.tools.join(", ")
                ),
                false,
            );
        } else {
            self.set_toast(
                format!(
                    "✗ MCP self-test failed: {}",
                    res.error.as_deref().unwrap_or("unknown error")
                ),
                true,
            );
        }
        self.last_test = Some(res);
    }

    fn record_change(&mut self, outcome: ActionOutcome) {
        self.changes.retain(|c| c.harness != outcome.harness);
        self.changes.push(outcome);
    }

    /// Process one key event. Returns `true` when the TUI should exit.
    fn handle_key(&mut self, key: KeyEvent) -> bool {
        if let Some(modal) = self.modal.take() {
            match modal {
                Modal::ConfirmConnect {
                    mut plan,
                    mut scroll,
                } => match key {
                    KeyEvent::Char('y') | KeyEvent::Char('Y') => {
                        self.apply_confirmed_connect(&plan);
                    }
                    KeyEvent::Tab
                    | KeyEvent::Char('w')
                    | KeyEvent::Char('W')
                    | KeyEvent::Left
                    | KeyEvent::Right
                        if plan.harness == HarnessId::Hermes =>
                    {
                        let next_replace = !plan.hermes_replace_builtin_web.unwrap_or(true);
                        if let Ok(updated) =
                            harnesses::plan_connect_hermes(&self.env, self.scope, next_replace)
                        {
                            *plan = updated;
                        }
                        self.modal = Some(Modal::ConfirmConnect { plan, scroll });
                    }
                    KeyEvent::Esc
                    | KeyEvent::Char('n')
                    | KeyEvent::Char('N')
                    | KeyEvent::Char('q') => {
                        self.set_toast("Cancelled — no files changed", false);
                    }
                    KeyEvent::Ctrl('c') => return true,
                    KeyEvent::Up | KeyEvent::Char('k') => {
                        scroll = scroll.saturating_sub(1);
                        self.modal = Some(Modal::ConfirmConnect { plan, scroll });
                    }
                    KeyEvent::Down | KeyEvent::Char('j') => {
                        scroll = scroll.saturating_add(1);
                        self.modal = Some(Modal::ConfirmConnect { plan, scroll });
                    }
                    KeyEvent::PageUp => {
                        scroll = scroll.saturating_sub(6);
                        self.modal = Some(Modal::ConfirmConnect { plan, scroll });
                    }
                    KeyEvent::PageDown => {
                        scroll = scroll.saturating_add(6);
                        self.modal = Some(Modal::ConfirmConnect { plan, scroll });
                    }
                    // Enter, Space, and other keys deliberately do NOT confirm a write.
                    _ => {
                        self.modal = Some(Modal::ConfirmConnect { plan, scroll });
                    }
                },
                Modal::HermesInstallAnim { .. } => {
                    // Any key dismisses the completion animation cleanly.
                    if let KeyEvent::Ctrl('c') = key {
                        return true;
                    }
                }
                Modal::ConfirmConnectAll {
                    mut plans,
                    unchanged,
                    errors,
                    mut scroll,
                } => match key {
                    KeyEvent::Char('y') | KeyEvent::Char('Y') => {
                        self.apply_confirmed_connect_all(&plans);
                    }
                    KeyEvent::Tab | KeyEvent::Char('w') | KeyEvent::Char('W') => {
                        for plan in &mut plans {
                            if plan.harness == HarnessId::Hermes {
                                let next_replace = !plan.hermes_replace_builtin_web.unwrap_or(true);
                                if let Ok(updated) = harnesses::plan_connect_hermes(
                                    &self.env,
                                    self.scope,
                                    next_replace,
                                ) {
                                    *plan = updated;
                                }
                            }
                        }
                        self.modal = Some(Modal::ConfirmConnectAll {
                            plans,
                            unchanged,
                            errors,
                            scroll,
                        });
                    }
                    KeyEvent::Esc
                    | KeyEvent::Char('n')
                    | KeyEvent::Char('N')
                    | KeyEvent::Char('q') => {
                        self.set_toast("Cancelled — no files changed", false);
                    }
                    KeyEvent::Ctrl('c') => return true,
                    KeyEvent::Up | KeyEvent::Char('k') => {
                        scroll = scroll.saturating_sub(1);
                        self.modal = Some(Modal::ConfirmConnectAll {
                            plans,
                            unchanged,
                            errors,
                            scroll,
                        });
                    }
                    KeyEvent::Down | KeyEvent::Char('j') => {
                        scroll = scroll.saturating_add(1);
                        self.modal = Some(Modal::ConfirmConnectAll {
                            plans,
                            unchanged,
                            errors,
                            scroll,
                        });
                    }
                    KeyEvent::PageUp => {
                        scroll = scroll.saturating_sub(6);
                        self.modal = Some(Modal::ConfirmConnectAll {
                            plans,
                            unchanged,
                            errors,
                            scroll,
                        });
                    }
                    KeyEvent::PageDown => {
                        scroll = scroll.saturating_add(6);
                        self.modal = Some(Modal::ConfirmConnectAll {
                            plans,
                            unchanged,
                            errors,
                            scroll,
                        });
                    }
                    _ => {
                        self.modal = Some(Modal::ConfirmConnectAll {
                            plans,
                            unchanged,
                            errors,
                            scroll,
                        });
                    }
                },
                Modal::ConfirmRemove { plan, mut scroll } => match key {
                    KeyEvent::Char('y') | KeyEvent::Char('Y') => {
                        self.apply_confirmed_remove(&plan);
                    }
                    KeyEvent::Esc
                    | KeyEvent::Char('n')
                    | KeyEvent::Char('N')
                    | KeyEvent::Char('q') => {
                        self.set_toast("Cancelled — no files changed", false);
                    }
                    KeyEvent::Ctrl('c') => return true,
                    KeyEvent::Up | KeyEvent::Char('k') => {
                        scroll = scroll.saturating_sub(1);
                        self.modal = Some(Modal::ConfirmRemove { plan, scroll });
                    }
                    KeyEvent::Down | KeyEvent::Char('j') => {
                        scroll = scroll.saturating_add(1);
                        self.modal = Some(Modal::ConfirmRemove { plan, scroll });
                    }
                    KeyEvent::PageUp => {
                        scroll = scroll.saturating_sub(6);
                        self.modal = Some(Modal::ConfirmRemove { plan, scroll });
                    }
                    KeyEvent::PageDown => {
                        scroll = scroll.saturating_add(6);
                        self.modal = Some(Modal::ConfirmRemove { plan, scroll });
                    }
                    _ => {
                        self.modal = Some(Modal::ConfirmRemove { plan, scroll });
                    }
                },
                Modal::Snippet {
                    title,
                    path_line,
                    lines,
                    mut scroll,
                } => match key {
                    KeyEvent::Esc | KeyEvent::Enter | KeyEvent::Char('q') => {}
                    KeyEvent::Ctrl('c') => return true,
                    KeyEvent::Up | KeyEvent::Char('k') => {
                        scroll = scroll.saturating_sub(1);
                        self.modal = Some(Modal::Snippet {
                            title,
                            path_line,
                            lines,
                            scroll,
                        });
                    }
                    KeyEvent::Down | KeyEvent::Char('j') => {
                        scroll = scroll.saturating_add(1);
                        self.modal = Some(Modal::Snippet {
                            title,
                            path_line,
                            lines,
                            scroll,
                        });
                    }
                    _ => {
                        self.modal = Some(Modal::Snippet {
                            title,
                            path_line,
                            lines,
                            scroll,
                        });
                    }
                },
                Modal::ManualGuide { mut scroll } => match key {
                    KeyEvent::Esc | KeyEvent::Enter | KeyEvent::Char('q') => {}
                    KeyEvent::Ctrl('c') => return true,
                    KeyEvent::Up | KeyEvent::Char('k') => {
                        scroll = scroll.saturating_sub(1);
                        self.modal = Some(Modal::ManualGuide { scroll });
                    }
                    KeyEvent::Down | KeyEvent::Char('j') => {
                        scroll = scroll.saturating_add(1);
                        self.modal = Some(Modal::ManualGuide { scroll });
                    }
                    _ => {
                        self.modal = Some(Modal::ManualGuide { scroll });
                    }
                },
                Modal::Help => match key {
                    KeyEvent::Esc | KeyEvent::Enter | KeyEvent::Char('q') | KeyEvent::Char('?') => {
                    }
                    KeyEvent::Ctrl('c') => return true,
                    _ => {
                        self.modal = Some(Modal::Help);
                    }
                },
            }
            return false;
        }

        match key {
            KeyEvent::Char('q') | KeyEvent::Esc | KeyEvent::Ctrl('c') => return true,
            KeyEvent::Up | KeyEvent::Char('k') => {
                if self.selected > 0 {
                    self.selected -= 1;
                } else {
                    self.selected = self.items.len().saturating_sub(1);
                }
            }
            KeyEvent::Down | KeyEvent::Char('j') => {
                if !self.items.is_empty() {
                    self.selected = (self.selected + 1) % self.items.len();
                }
            }
            KeyEvent::Home => self.selected = 0,
            KeyEvent::End => self.selected = self.items.len().saturating_sub(1),
            // Only Enter starts a connect (and always opens a confirmation modal first).
            // Space deliberately does nothing on the agent list.
            KeyEvent::Enter => self.request_connect_selected(),
            KeyEvent::Char('x') | KeyEvent::Char('d') | KeyEvent::Delete => {
                self.request_disconnect_selected();
            }
            KeyEvent::Char('a') => self.request_connect_all(),
            KeyEvent::Char('v') => self.open_snippet_modal(),
            KeyEvent::Char('m') => {
                self.modal = Some(Modal::ManualGuide { scroll: 0 });
            }
            KeyEvent::Char('s') => {
                self.scope = match self.scope {
                    Scope::Global => Scope::Project,
                    Scope::Project => Scope::Global,
                };
                self.refresh();
                self.set_toast(
                    format!("Switched config scope to {}", self.scope.label()),
                    false,
                );
            }
            KeyEvent::Char('c') => {
                self.style = self.style.cycle_next();
                self.set_toast(format!("Command style: {}", self.style.label()), false);
            }
            KeyEvent::Char('t') => self.run_self_test(),
            KeyEvent::Char('r') => {
                self.refresh();
                self.set_toast("Refreshed agent detection", false);
            }
            KeyEvent::Char('?') | KeyEvent::Char('h') => {
                self.modal = Some(Modal::Help);
            }
            _ => {}
        }
        false
    }

    fn render(&mut self) -> Vec<String> {
        let (cols, rows) = term::term_size();
        let inner = cols.saturating_sub(4).max(56);
        let mut out: Vec<String> = Vec::with_capacity(rows);

        // ── Header ──
        let sweep_pos = if self.boot_sweep <= inner + 6 {
            Some(self.boot_sweep)
        } else {
            None
        };
        let connected_n = self.items.iter().filter(|h| h.connected).count();
        let detected_n = self.items.iter().filter(|h| h.detected).count();

        let left_title = format!(
            "  {} {} {}",
            term::fg_crimson("\u{25C6}"),
            term::fg_white_bold(&format!("{DISPLAY_NAME} v{}", env!("CARGO_PKG_VERSION"))),
            term::fg_muted("\u{00B7} Agent Setup & Connect")
        );
        let right_scanner = format!(
            "{}  {}",
            if connected_n > 0 {
                term::pill_badge_ok(&format!(" {connected_n} CONNECTED "))
            } else {
                term::pill_badge_crimson(" SETUP ")
            },
            term::comet_scanner(self.tick)
        );
        let pad = cols
            .saturating_sub(term::visible_len(&left_title) + term::visible_len(&right_scanner) + 2);
        out.push(format!("{left_title}{}{right_scanner}", " ".repeat(pad)));
        out.push(format!("  {}", term::sweep_rule(inner, sweep_pos)));

        // ── Control summary bar ──
        let scope_pill = if self.scope == Scope::Global {
            term::fg_cyan("Global")
        } else {
            term::fg_gold("Project")
        };
        let cmd_preview = harnesses::resolve_mcp_command(&self.style).program;
        let cmd_short = term::truncate_plain(&cmd_preview, inner.saturating_sub(46).max(16));
        let bar = format!(
            "  {} {} {}  {} {}  {} {}",
            term::fg_dim("Scope [s]:"),
            scope_pill,
            term::fg_dim("\u{00B7}"),
            term::fg_dim("Detected:"),
            term::fg_white_bold(&format!("{detected_n}/{}", self.items.len())),
            term::fg_dim("\u{00B7} Command [c]:"),
            term::fg_muted(&cmd_short),
        );
        out.push(bar);
        out.push(String::new());

        // ── Modal overlay or main harness list + inspector ──
        let body_budget = rows.saturating_sub(7);
        if let Some(modal) = &self.modal {
            self.render_modal(modal, inner, body_budget, &mut out);
        } else {
            self.render_main(inner, body_budget, &mut out);
        }

        // Pad to keep footer anchored at bottom.
        while out.len() + 3 < rows {
            out.push(String::new());
        }

        // ── Toast / Status line ──
        let now = Instant::now();
        if let Some(toast) = &self.toast
            && now >= toast.expires_at
        {
            self.toast = None;
        }
        if let Some(toast) = &self.toast {
            let msg = term::truncate_plain(&toast.text, inner);
            let styled = if toast.is_error {
                term::fg_ember(&msg)
            } else {
                term::fg_emerald(&msg)
            };
            out.push(format!("  {styled}"));
        } else if let Some(test) = &self.last_test {
            let line = if test.ok {
                term::fg_emerald(&format!(
                    "\u{2713} MCP server verified: {} tools ready in {} ms",
                    test.tools.len(),
                    test.elapsed_ms
                ))
            } else {
                term::fg_ember(&format!(
                    "\u{2717} MCP self-test failed: {}",
                    test.error.as_deref().unwrap_or("error")
                ))
            };
            out.push(format!("  {line}"));
        } else {
            out.push(format!(
                "  {}",
                term::fg_dim(
                    "Select your AI agent and press Enter to review changes before writing (backups automatic)."
                )
            ));
        }

        // ── Footer key hints ──
        out.push(format!("  {}", term::fg_muted(&"\u{2500}".repeat(inner))));
        let footer = match &self.modal {
            Some(modal) if modal.is_confirmation() => {
                let confirm_label = match modal {
                    Modal::ConfirmConnect { plan, .. }
                        if matches!(plan.kind, PlanKind::Replace(_)) =>
                    {
                        "replace entry"
                    }
                    Modal::ConfirmRemove { .. } => "confirm remove",
                    Modal::ConfirmConnectAll { .. } => "apply all",
                    _ => "confirm & write",
                };
                format!(
                    "  {} {confirm_label}  {} cancel  {} scroll",
                    term::fg_crimson("[y]"),
                    term::fg_cyan("[n/Esc]"),
                    term::fg_cyan("[\u{2191}/\u{2193}]")
                )
            }
            Some(_) => format!(
                "  {} scroll  {} close",
                term::fg_cyan("[\u{2191}/\u{2193}]"),
                term::fg_cyan("[Esc/Enter/q]")
            ),
            None => format!(
                "  {} connect  {} remove  {} all detected  {} preview  {} manual  {} self-test  {} help  {} done",
                term::fg_crimson("[Enter]"),
                term::fg_cyan("[x]"),
                term::fg_cyan("[a]"),
                term::fg_cyan("[v]"),
                term::fg_cyan("[m]"),
                term::fg_cyan("[t]"),
                term::fg_cyan("[?]"),
                term::fg_cyan("[q]")
            ),
        };
        out.push(footer);
        out
    }

    fn render_main(&mut self, inner: usize, budget: usize, out: &mut Vec<String>) {
        // Reserve 6 rows for the inspector card below the list.
        let inspector_rows = 6usize.min(budget.saturating_sub(4));
        let list_rows = budget.saturating_sub(inspector_rows + 2).max(4);

        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + list_rows {
            self.scroll = self.selected + 1 - list_rows;
        }

        // Section label
        out.push(format!(
            "  {}",
            term::fg_crimson("AI Agent Harnesses  (press Enter to review & confirm)")
        ));

        let now = Instant::now();
        let name_col = 24usize;
        let badge_col = 14usize;
        let fmt_col = 11usize;
        let path_col = inner
            .saturating_sub(name_col + badge_col + fmt_col + 6)
            .max(12);

        for idx in self.scroll..(self.scroll + list_rows).min(self.items.len()) {
            let item = &self.items[idx];
            let is_sel = idx == self.selected;
            let flashing = self
                .flash_row
                .is_some_and(|(r, until)| r == idx && now < until);

            let cursor = if is_sel {
                term::fg_crimson("\u{25B8}")
            } else {
                " ".to_string()
            };
            let name_txt = term::truncate_plain(item.name, name_col);
            let name_padded = format!("{name_txt:<name_col$}");
            let name_styled = if flashing {
                term::fg_gold(&name_padded)
            } else if is_sel {
                term::fg_white_bold(&name_padded)
            } else {
                name_padded
            };

            let badge = if item.connected {
                if item.warning.is_some() {
                    term::fg_gold("\u{25CF} Disabled    ")
                } else {
                    term::fg_emerald("\u{25CF} Connected   ")
                }
            } else if item.detected {
                term::fg_cyan("\u{25CB} Detected    ")
            } else {
                term::fg_muted("\u{00B7} Available   ")
            };

            let fmt_txt = format!("{:<fmt_col$}", item.format);
            let fmt_styled = term::fg_dim(&fmt_txt);

            let path_display = shorten_home(&item.config_path, &self.env.home);
            let path_txt = term::truncate_plain(&path_display, path_col);
            let path_styled = if is_sel {
                term::fg_muted(&path_txt)
            } else {
                term::fg_dim(&path_txt)
            };

            let line = format!("  {cursor} {name_styled} {badge} {fmt_styled} {path_styled}");
            if is_sel {
                let padded = term::pad_right_styled(&line, inner + 2);
                out.push(term::bg_row_selected(&padded));
            } else {
                out.push(line);
            }
        }

        // Fill remaining list space cleanly
        let rendered_items = (self.scroll + list_rows).min(self.items.len()) - self.scroll;
        for _ in rendered_items..list_rows {
            out.push(String::new());
        }

        // ── Inspector card ──
        out.push(format!("  {}", term::fg_muted(&"\u{2500}".repeat(inner))));
        if let Some(item) = self.items.get(self.selected) {
            let scope_note = if item.id.supports_project_scope() {
                format!("scope: {} (press [s] to switch)", item.scope.label())
            } else {
                "scope: Global only".to_string()
            };
            out.push(format!(
                "  {}  {}",
                term::fg_white_bold(item.name),
                term::fg_dim(&format!("\u{00B7} {scope_note}"))
            ));
            out.push(format!(
                "  {}",
                term::fg_muted(&term::truncate_plain(item.id.short_tagline(), inner))
            ));
            let path_line = format!(
                "Config: {} ({})",
                item.config_path.display(),
                item.detected_via
            );
            out.push(format!(
                "  {}",
                term::fg_dim(&term::truncate_plain(&path_line, inner))
            ));
            if let Some(warn) = &item.warning {
                out.push(format!(
                    "  {}",
                    term::fg_gold(&term::truncate_plain(&format!("Note: {warn}"), inner))
                ));
            } else if let Some(cmd) = &item.configured_command {
                out.push(format!(
                    "  {}",
                    term::fg_emerald(&term::truncate_plain(&format!("Active: {cmd}"), inner))
                ));
            } else {
                let action_msg = match item.id {
                    HarnessId::Hermes => {
                        "Press [Enter] to install the native Hermes plugin (choose replace/keep built-in web tools)."
                    }
                    HarnessId::Pi => {
                        "Press [Enter] to review and install the native Pi extension (`pi install npm:donsetch`)."
                    }
                    HarnessId::Codex => {
                        "Press [Enter] to review changes and register DonSeTch (preserves comments; backs up existing file)."
                    }
                    _ => {
                        "Press [Enter] to review changes and register DonSeTch (backs up existing file before writing)."
                    }
                };
                out.push(format!(
                    "  {}",
                    term::fg_cyan(&term::truncate_plain(action_msg, inner))
                ));
            }
            out.push(format!(
                "  {}",
                term::fg_dim(&term::truncate_plain(
                    &format!("After setup: {}", item.id.restart_hint()),
                    inner
                ))
            ));
        }
    }

    fn render_modal(&self, modal: &Modal, inner: usize, budget: usize, out: &mut Vec<String>) {
        match modal {
            Modal::ConfirmConnect { plan, scroll } => {
                let (title, styled_lines) = build_confirm_connect_lines(plan, inner);
                out.push(format!("  {title}"));
                out.push(format!("  {}", term::fg_muted(&"\u{2500}".repeat(inner))));
                render_scrollable_lines(&styled_lines, *scroll, budget.saturating_sub(3), out);
            }
            Modal::HermesInstallAnim {
                replace_builtin_web,
                summary,
                backup_note,
                started_at,
            } => {
                let elapsed_ms = started_at.elapsed().as_millis() as usize;
                let step_done = (elapsed_ms / 180).min(4);
                let spinner_frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
                let spin = spinner_frames[self.tick % spinner_frames.len()];
                let bar_w = inner.min(44);
                let filled = ((elapsed_ms.min(720) * bar_w) / 720).min(bar_w);
                let bar = format!(
                    "{}{}",
                    term::fg_crimson(&"━".repeat(filled)),
                    term::fg_muted(&"─".repeat(bar_w.saturating_sub(filled)))
                );
                let title = if step_done >= 4 {
                    term::fg_emerald("✓ Hermes Agent Native Plugin Installed")
                } else {
                    term::fg_crimson(&format!("{spin} Installing DonSeTch for Hermes Agent..."))
                };
                out.push(format!("  {title}"));
                out.push(format!("  {}", term::fg_muted(&"\u{2500}".repeat(inner))));
                out.push(String::new());
                out.push(format!(
                    "  {bar}  {}%",
                    ((elapsed_ms.min(720) * 100) / 720).min(100)
                ));
                out.push(String::new());

                let steps = [
                    "Install native plugin into ~/.hermes/plugins/donsetch",
                    "Back up & enable `donsetch` in ~/.hermes/config.yaml",
                    if *replace_builtin_web {
                        "Replace Hermes built-in `web` tools (agent.disabled_toolsets: [web])"
                    } else {
                        "Keep Hermes built-in `web` tools alongside DonSeTch"
                    },
                    "Seed one-time editable starter skill (~/.hermes/skills/donsetch/SKILL.md)",
                ];
                for (i, label) in steps.iter().enumerate() {
                    let line = if i < step_done {
                        format!(
                            "  {}  {}",
                            term::fg_emerald("✓"),
                            term::fg_white_bold(label)
                        )
                    } else if i == step_done {
                        format!("  {}  {}", term::fg_gold(spin), term::fg_cyan(label))
                    } else {
                        format!("  {}  {}", term::fg_dim("○"), term::fg_dim(label))
                    };
                    out.push(line);
                }
                if step_done >= 4 {
                    out.push(String::new());
                    out.push(format!(
                        "  {}",
                        term::fg_emerald(&term::truncate_plain(
                            &format!("{summary}{backup_note}"),
                            inner
                        ))
                    ));
                    out.push(format!(
                        "  {}",
                        term::fg_dim("Next: start a new `hermes` session (or run `/donsetch status` in chat).")
                    ));
                    out.push(String::new());
                    out.push(format!(
                        "  {} Continue",
                        term::pill_badge_crimson(" Any key ")
                    ));
                }
            }
            Modal::ConfirmConnectAll {
                plans,
                unchanged,
                errors,
                scroll,
            } => {
                let (title, styled_lines) =
                    build_confirm_all_lines(plans, unchanged, errors, inner);
                out.push(format!("  {title}"));
                out.push(format!("  {}", term::fg_muted(&"\u{2500}".repeat(inner))));
                render_scrollable_lines(&styled_lines, *scroll, budget.saturating_sub(3), out);
            }
            Modal::ConfirmRemove { plan, scroll } => {
                let (title, styled_lines) = build_confirm_remove_lines(plan, inner);
                out.push(format!("  {title}"));
                out.push(format!("  {}", term::fg_muted(&"\u{2500}".repeat(inner))));
                render_scrollable_lines(&styled_lines, *scroll, budget.saturating_sub(3), out);
            }
            Modal::Snippet {
                title,
                path_line,
                lines,
                scroll,
            } => {
                out.push(format!("  {}", term::fg_crimson(title)));
                out.push(format!(
                    "  {}",
                    term::fg_dim(&term::truncate_plain(path_line, inner))
                ));
                out.push(format!("  {}", term::fg_muted(&"\u{2500}".repeat(inner))));
                let view_rows = budget.saturating_sub(4).max(4);
                let start = (*scroll).min(lines.len().saturating_sub(1));
                for line in lines.iter().skip(start).take(view_rows) {
                    out.push(format!(
                        "    {}",
                        term::fg_white_bold(&term::truncate_plain(line, inner.saturating_sub(2)))
                    ));
                }
            }
            Modal::ManualGuide { scroll } => {
                let cmd = harnesses::resolve_mcp_command(&self.style);
                let guide = super::build_manual_guide_lines(&cmd);
                out.push(format!(
                    "  {}",
                    term::fg_crimson("Manual Setup — Any MCP Client, HTTP, or Docker")
                ));
                out.push(format!("  {}", term::fg_muted(&"\u{2500}".repeat(inner))));
                let view_rows = budget.saturating_sub(3).max(4);
                let start = (*scroll).min(guide.len().saturating_sub(1));
                for line in guide.iter().skip(start).take(view_rows) {
                    let styled = if line.starts_with('#') {
                        term::fg_gold(line)
                    } else {
                        term::fg_muted(&term::truncate_plain(line, inner))
                    };
                    out.push(format!("  {styled}"));
                }
            }
            Modal::Help => {
                out.push(format!(
                    "  {}",
                    term::fg_crimson("DonSeTch Agent Setup — Quick Guide")
                ));
                out.push(format!("  {}", term::fg_muted(&"\u{2500}".repeat(inner))));
                let help_lines = [
                    "  What this does:",
                    "    Registers DonSeTch inside your AI agent's config file (4 tools: web_fetch, web_search, web_crawl, web_screenshot).",
                    "    Every write asks for confirmation first, warns before replacing custom settings, and backs up existing files.",
                    "",
                    "  Shortcuts:",
                    "    ↑ / ↓  or  j / k   Move between harnesses",
                    "    Enter              Review and confirm connecting the selected harness (Space does nothing)",
                    "    x  or  d  or  Del  Review and confirm removing DonSeTch from the selected harness",
                    "    a                  Review and confirm connecting all detected harnesses in one batch",
                    "    v                  Preview the exact manual config snippet for this harness",
                    "    m                  View manual setup for any MCP client, HTTP mode, or Docker",
                    "    s                  Toggle Global (user-wide) vs Project (current directory) scope",
                    "    c                  Cycle command style (Pinned path / PATH / npx)",
                    "    t                  Run a live MCP handshake self-test right now",
                    "    r                  Re-scan this machine for installed agents",
                    "    q      or  Esc     Exit",
                    "",
                    "  Scriptable CLI equivalents:",
                    "    donsetch setup connect <agent|all> [--replace] [--dry-run] [--json]",
                    "    donsetch setup remove <agent>   ·   donsetch setup status   ·   donsetch setup test",
                ];
                for line in help_lines.iter().take(budget.saturating_sub(2)) {
                    out.push(format!(
                        "  {}",
                        term::fg_muted(&term::truncate_plain(line, inner))
                    ));
                }
            }
        }
    }
}

fn render_scrollable_lines(lines: &[String], scroll: usize, budget: usize, out: &mut Vec<String>) {
    let view_rows = budget.max(4);
    let max_start = lines.len().saturating_sub(view_rows);
    let start = scroll.min(max_start);
    for line in lines.iter().skip(start).take(view_rows) {
        out.push(format!("  {line}"));
    }
    if lines.len() > view_rows {
        let shown_end = (start + view_rows).min(lines.len());
        out.push(format!(
            "  {}",
            term::fg_dim(&format!(
                "(showing lines {}-{shown_end} of {} — use ↑/↓ or PgUp/PgDn to scroll)",
                start + 1,
                lines.len()
            ))
        ));
    }
}

fn build_confirm_connect_lines(plan: &ConnectPlan, inner: usize) -> (String, Vec<String>) {
    let mut lines: Vec<String> = Vec::new();
    let title = match &plan.kind {
        PlanKind::Replace(_) => term::fg_gold(&format!(
            "Confirm Replace — {} (Existing `donsetch` Entry Differs)",
            plan.name
        )),
        _ => term::fg_crimson(&format!("Confirm Connect — {}", plan.name)),
    };

    lines.push(format!(
        "{} {}",
        term::fg_dim("File:  "),
        term::fg_white_bold(&term::truncate_plain(
            &plan.config_path.display().to_string(),
            inner.saturating_sub(8)
        ))
    ));

    match &plan.kind {
        PlanKind::Add => {
            let verb = if plan.file_exists {
                "ADD new `donsetch` entry to existing file"
            } else {
                "CREATE new config file with `donsetch` entry"
            };
            lines.push(format!(
                "{} {}",
                term::fg_dim("Action:"),
                term::fg_cyan(verb)
            ));
        }
        PlanKind::Replace(_) => {
            lines.push(format!(
                "{} {}",
                term::fg_dim("Action:"),
                term::fg_gold("REPLACE existing `donsetch` entry")
            ));
        }
        PlanKind::Unchanged => {}
    }

    if plan.file_exists {
        let fname = plan
            .config_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "config".into());
        lines.push(format!(
            "{} {}",
            term::fg_dim("Backup:"),
            term::fg_emerald(&term::truncate_plain(
                &format!(
                    "existing file will be copied to {fname}.donsetch-backup-<timestamp> first"
                ),
                inner.saturating_sub(8)
            ))
        ));
    }

    if plan.has_jsonc_comments {
        for wrapped in term::wrap_plain(
            "Note: this JSONC file contains comments; saving reformats JSON (original comments are preserved in the backup).",
            inner,
        ) {
            lines.push(term::fg_gold(&wrapped));
        }
    }

    if plan.harness == HarnessId::Hermes {
        let replace_web = plan.hermes_replace_builtin_web.unwrap_or(true);
        lines.push(String::new());
        lines.push(format!(
            "{}  {}",
            term::fg_white_bold("Hermes Built-in Web Tools"),
            term::fg_dim("[Tab / W to toggle]")
        ));
        if replace_web {
            lines.push(format!(
                "  {} {}",
                term::fg_emerald("●"),
                term::fg_white_bold(
                    "Replace Hermes built-in web tools with DonSeTch  (recommended · zero overlap)"
                )
            ));
            lines.push(format!(
                "  {} {}",
                term::fg_dim("○"),
                term::fg_dim("Keep Hermes built-in web tools enabled alongside DonSeTch")
            ));
        } else {
            lines.push(format!(
                "  {} {}",
                term::fg_dim("○"),
                term::fg_dim(
                    "Replace Hermes built-in web tools with DonSeTch  (recommended · zero overlap)"
                )
            ));
            lines.push(format!(
                "  {} {}",
                term::fg_cyan("●"),
                term::fg_white_bold("Keep Hermes built-in web tools enabled alongside DonSeTch")
            ));
        }
    }

    if let PlanKind::Replace(diff) = &plan.kind {
        lines.push(String::new());
        if let Some((old_bin, new_bin)) = &diff.binary_change {
            let msg =
                format!("⚠ This entry currently runs `{old_bin}`; replace it with `{new_bin}`?");
            for wrapped in term::wrap_plain(&msg, inner) {
                lines.push(term::fg_gold(&wrapped));
            }
        }
        if !diff.dropped.is_empty() {
            lines.push(term::fg_ember("Replacing will lose / change:"));
            for item in &diff.dropped {
                for wrapped in term::wrap_plain(&format!("  • {item}"), inner) {
                    lines.push(term::fg_gold(&wrapped));
                }
            }
        }
        lines.push(String::new());
        lines.push(term::fg_ember("--- Current `donsetch` entry ---"));
        for l in diff.current_entry.lines() {
            lines.push(format!(
                "  {}",
                term::fg_muted(&term::truncate_plain(l, inner.saturating_sub(2)))
            ));
        }
        lines.push(String::new());
        lines.push(term::fg_emerald("+++ New `donsetch` entry +++"));
        for l in diff.new_entry.lines() {
            lines.push(format!(
                "  {}",
                term::fg_white_bold(&term::truncate_plain(l, inner.saturating_sub(2)))
            ));
        }
    } else {
        lines.push(String::new());
        lines.push(term::fg_emerald("Entry to write:"));
        for l in plan.new_entry.lines() {
            lines.push(format!(
                "  {}",
                term::fg_white_bold(&term::truncate_plain(l, inner.saturating_sub(2)))
            ));
        }
    }

    lines.push(String::new());
    if plan.harness == HarnessId::Hermes {
        lines.push(format!(
            "{} Confirm & install    {} Toggle built-in web    {} Cancel",
            term::pill_badge_crimson(" Y "),
            term::pill_inactive_tab(" Tab / W "),
            term::pill_inactive_tab(" N / Esc ")
        ));
    } else {
        lines.push(format!(
            "{} Confirm & write    {} Cancel",
            term::pill_badge_crimson(" Y "),
            term::pill_inactive_tab(" N / Esc ")
        ));
    }
    (title, lines)
}

fn build_confirm_all_lines(
    plans: &[ConnectPlan],
    unchanged: &[String],
    errors: &[String],
    inner: usize,
) -> (String, Vec<String>) {
    let replace_n = plans
        .iter()
        .filter(|p| matches!(p.kind, PlanKind::Replace(_)))
        .count();
    let title = if replace_n > 0 {
        term::fg_gold(&format!(
            "Confirm Connect All — {} File(s) ({replace_n} Replacing Existing Entry)",
            plans.len()
        ))
    } else {
        term::fg_crimson(&format!(
            "Confirm Connect All — {} Agent(s) Will Be Updated",
            plans.len()
        ))
    };

    let mut lines: Vec<String> = Vec::new();
    lines.push(term::fg_emerald(
        "Backup: every existing file will be backed up next to the original before writing.",
    ));
    lines.push(String::new());

    for plan in plans {
        let tag = match &plan.kind {
            PlanKind::Add => term::fg_cyan("[ADD]    "),
            PlanKind::Replace(_) => term::fg_gold("[REPLACE]"),
            PlanKind::Unchanged => term::fg_dim("[KEEP]   "),
        };
        let path_str = plan.config_path.display().to_string();
        lines.push(format!(
            "{tag} {}  {}",
            term::fg_white_bold(plan.name),
            term::fg_dim(&term::truncate_plain(
                &path_str,
                inner.saturating_sub(plan.name.len() + 14).max(16)
            ))
        ));
        if plan.has_jsonc_comments {
            lines.push(format!(
                "          {}",
                term::fg_gold("Note: JSONC comments will be reformatted (saved in backup)")
            ));
        }
        if plan.harness == HarnessId::Hermes {
            let replace_web = plan.hermes_replace_builtin_web.unwrap_or(true);
            lines.push(String::new());
            lines.push(format!(
                "{}  {}",
                term::fg_white_bold("Hermes Built-in Web Tools"),
                term::fg_dim("[Tab / W to toggle]")
            ));
            if replace_web {
                lines.push(format!(
                "  {} {}",
                term::fg_emerald("●"),
                term::fg_white_bold(
                    "Replace Hermes built-in web tools with DonSeTch  (recommended · zero overlap)"
                )
            ));
                lines.push(format!(
                    "  {} {}",
                    term::fg_dim("○"),
                    term::fg_dim("Keep Hermes built-in web tools enabled alongside DonSeTch")
                ));
            } else {
                lines.push(format!(
                "  {} {}",
                term::fg_dim("○"),
                term::fg_dim(
                    "Replace Hermes built-in web tools with DonSeTch  (recommended · zero overlap)"
                )
            ));
                lines.push(format!(
                    "  {} {}",
                    term::fg_cyan("●"),
                    term::fg_white_bold(
                        "Keep Hermes built-in web tools enabled alongside DonSeTch"
                    )
                ));
            }
        }

        if let PlanKind::Replace(diff) = &plan.kind {
            if let Some((old_bin, new_bin)) = &diff.binary_change {
                for wrapped in term::wrap_plain(
                    &format!("⚠ Runs `{old_bin}` -> `{new_bin}`"),
                    inner.saturating_sub(10),
                ) {
                    lines.push(format!("          {}", term::fg_gold(&wrapped)));
                }
            }
            for item in &diff.dropped {
                for wrapped in term::wrap_plain(&format!("• {item}"), inner.saturating_sub(10)) {
                    lines.push(format!("          {}", term::fg_ember(&wrapped)));
                }
            }
        }
    }

    if !unchanged.is_empty() {
        lines.push(String::new());
        lines.push(term::fg_dim(&term::truncate_plain(
            &format!("Already up to date (untouched): {}", unchanged.join(", ")),
            inner,
        )));
    }
    if !errors.is_empty() {
        lines.push(String::new());
        for err in errors {
            lines.push(term::fg_ember(&term::truncate_plain(
                &format!("Skipped (error): {err}"),
                inner,
            )));
        }
    }

    lines.push(String::new());
    lines.push(format!(
        "{} Apply all {} change{}    {} Cancel",
        term::pill_badge_crimson(" Y "),
        plans.len(),
        if plans.len() == 1 { "" } else { "s" },
        term::pill_inactive_tab(" N / Esc ")
    ));
    (title, lines)
}

fn build_confirm_remove_lines(plan: &DisconnectPlan, inner: usize) -> (String, Vec<String>) {
    let title = term::fg_crimson(&format!("Confirm Remove — {}", plan.name));
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!(
        "{} {}",
        term::fg_dim("File:  "),
        term::fg_white_bold(&term::truncate_plain(
            &plan.config_path.display().to_string(),
            inner.saturating_sub(8)
        ))
    ));
    lines.push(format!(
        "{} {}",
        term::fg_dim("Action:"),
        term::fg_ember("REMOVE `donsetch` entry (other servers and settings stay intact)")
    ));
    let fname = plan
        .config_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config".into());
    lines.push(format!(
        "{} {}",
        term::fg_dim("Backup:"),
        term::fg_emerald(&term::truncate_plain(
            &format!("existing file will be copied to {fname}.donsetch-backup-<timestamp> first"),
            inner.saturating_sub(8)
        ))
    ));
    if plan.has_jsonc_comments {
        for wrapped in term::wrap_plain(
            "Note: this JSONC file contains comments; saving reformats JSON (original comments are preserved in the backup).",
            inner,
        ) {
            lines.push(term::fg_gold(&wrapped));
        }
    }
    if !plan.notes.is_empty() {
        lines.push(String::new());
        lines.push(term::fg_gold("Current entry details:"));
        for n in &plan.notes {
            lines.push(format!(
                "  {}",
                term::fg_gold(&term::truncate_plain(
                    &format!("• {n}"),
                    inner.saturating_sub(2)
                ))
            ));
        }
    }
    if let Some(entry) = &plan.current_entry {
        lines.push(String::new());
        lines.push(term::fg_ember("Entry to remove:"));
        for l in entry.lines() {
            lines.push(format!(
                "  {}",
                term::fg_muted(&term::truncate_plain(l, inner.saturating_sub(2)))
            ));
        }
    }
    lines.push(String::new());
    lines.push(format!(
        "{} Confirm remove    {} Cancel",
        term::pill_badge_crimson(" Y "),
        term::pill_inactive_tab(" N / Esc ")
    ));
    (title, lines)
}

fn shorten_home(path: &std::path::Path, home: &std::path::Path) -> String {
    if let Ok(rel) = path.strip_prefix(home) {
        if cfg!(windows) {
            format!("~\\{}", rel.display())
        } else {
            format!("~/{}", rel.display())
        }
    } else {
        path.display().to_string()
    }
}

/// Launch the interactive Crimson-Noir MCP Setup TUI (manages its own
/// [`TerminalGuard`]). Returns all changes applied during the session so the
/// caller can print a concise post-exit summary.
pub fn run(scope: Scope, style: CommandStyle) -> io::Result<Vec<ActionOutcome>> {
    let mut guard = TerminalGuard::enter()?;
    let result = run_embedded(scope, style);
    guard.leave();
    result
}

/// Run the MCP Setup TUI inside an already-entered [`TerminalGuard`] (used
/// when launched from `donsetch settings` -> Server -> Connect AI Agents).
pub fn run_embedded(scope: Scope, style: CommandStyle) -> io::Result<Vec<ActionOutcome>> {
    let mut app = SetupApp::new(EnvPaths::detect(), scope, style);

    loop {
        let frame = app.render();
        term::flush_frame(&frame)?;

        if let Some(key) = term::poll_key(90)
            && app.handle_key(key)
        {
            break;
        }

        app.tick = app.tick.wrapping_add(1);
        if app.boot_sweep < 200 {
            app.boot_sweep += 4;
        }
        // Auto-close Hermes install animation cleanly after completion pause (~1.6 s).
        if let Some(Modal::HermesInstallAnim { started_at, .. }) = &app.modal
            && started_at.elapsed() >= Duration::from_millis(1600)
        {
            app.modal = None;
        }
    }

    Ok(app.changes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::mcp_setup::harnesses::TargetOs;
    use std::fs;
    use std::path::PathBuf;

    fn temp_env() -> (PathBuf, EnvPaths) {
        let unique = format!(
            "donsetch-setup-tui-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let root = std::env::temp_dir().join(unique);
        let home = root.join("home");
        let cwd = root.join("workspace");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&cwd).unwrap();
        let env = EnvPaths {
            xdg_config: home.join(".config"),
            appdata: home.join("AppData").join("Roaming"),
            local_appdata: home.join("AppData").join("Local"),
            hermes_home: home.join(".hermes"),
            codex_home: home.join(".codex"),
            claude_config_dir: home.clone(),
            omp_agent_dir: home.join(".omp").join("agent"),
            pi_agent_dir: home.join(".pi").join("agent"),
            home,
            cwd,
            os: TargetOs::Linux,
        };
        (root, env)
    }

    fn select_harness(app: &mut SetupApp, id: HarnessId) {
        app.selected = app.items.iter().position(|h| h.id == id).unwrap();
    }

    #[test]
    fn space_does_nothing_and_enter_confirms_before_writing() {
        let (root, env) = temp_env();
        let style = CommandStyle::Custom("/opt/donsetch".into());
        let mut app = SetupApp::new(env.clone(), Scope::Global, style);
        select_harness(&mut app, HarnessId::ClaudeCode);
        let claude_path = env.config_path(HarnessId::ClaudeCode, Scope::Global);

        // Space must NEVER open a modal or write anything.
        assert!(!app.handle_key(KeyEvent::Char(' ')));
        assert!(app.modal.is_none());
        assert!(!claude_path.exists());

        // Enter opens ConfirmConnect modal WITHOUT writing yet.
        assert!(!app.handle_key(KeyEvent::Enter));
        assert!(matches!(app.modal, Some(Modal::ConfirmConnect { .. })));
        assert!(!claude_path.exists());

        // Second Enter or Space inside confirmation modal must NOT confirm.
        assert!(!app.handle_key(KeyEvent::Enter));
        assert!(matches!(app.modal, Some(Modal::ConfirmConnect { .. })));
        assert!(!claude_path.exists());
        assert!(!app.handle_key(KeyEvent::Char(' ')));
        assert!(matches!(app.modal, Some(Modal::ConfirmConnect { .. })));
        assert!(!claude_path.exists());

        // `n` cancels cleanly with zero writes.
        assert!(!app.handle_key(KeyEvent::Char('n')));
        assert!(app.modal.is_none());
        assert!(!claude_path.exists());

        // Enter then `y` confirms and writes.
        assert!(!app.handle_key(KeyEvent::Enter));
        assert!(!app.handle_key(KeyEvent::Char('y')));
        assert!(app.modal.is_none());
        assert!(claude_path.exists());
        assert_eq!(app.changes.len(), 1);

        // Re-pressing Enter when already identical is a no-op: no modal, no write.
        assert!(!app.handle_key(KeyEvent::Enter));
        assert!(app.modal.is_none());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn replace_modal_warns_on_customized_entry_and_creates_single_session_backup() {
        let (root, env) = temp_env();
        let claude_path = env.config_path(HarnessId::ClaudeCode, Scope::Global);
        let original = r#"{
  "mcpServers": {
    "donsetch": {
      "type": "stdio",
      "command": "/stable/donsetch",
      "args": ["mcp", "--supervised"],
      "env": {
        "DONSETCH_CACHE_DIR": "/var/donsetch-stable"
      }
    }
  }
}
"#;
        fs::write(&claude_path, original).unwrap();

        let style = CommandStyle::Custom("/new/donsetch5".into());
        let mut app = SetupApp::new(env.clone(), Scope::Global, style);
        select_harness(&mut app, HarnessId::ClaudeCode);

        // Enter opens Replace confirmation modal with binary_change + dropped env.
        app.handle_key(KeyEvent::Enter);
        match &app.modal {
            Some(Modal::ConfirmConnect { plan, .. }) => match &plan.kind {
                PlanKind::Replace(diff) => {
                    assert_eq!(
                        diff.binary_change,
                        Some(("/stable/donsetch".into(), "/new/donsetch5".into()))
                    );
                    assert!(
                        diff.dropped
                            .iter()
                            .any(|d| d.contains("DONSETCH_CACHE_DIR")),
                        "dropped: {:?}",
                        diff.dropped
                    );
                }
                other => panic!("expected Replace plan, got {other:?}"),
            },
            other => panic!("expected ConfirmConnect modal, got {other:?}"),
        }

        // Confirm replace with `y`: writes new config and creates one backup.
        app.handle_key(KeyEvent::Char('y'));
        let backup1 = app.changes[0]
            .backup_path
            .clone()
            .expect("existing file must be backed up");
        assert_eq!(fs::read_to_string(&backup1).unwrap(), original);

        // Press `x` to remove -> must open ConfirmRemove modal first!
        app.handle_key(KeyEvent::Char('x'));
        assert!(matches!(app.modal, Some(Modal::ConfirmRemove { .. })));
        // Confirm removal -> reuses the SAME session backup (never overwrites original backup).
        app.handle_key(KeyEvent::Char('y'));
        assert_eq!(app.changes[0].action, "removed");
        assert_eq!(app.changes[0].backup_path.as_ref(), Some(&backup1));
        assert_eq!(fs::read_to_string(&backup1).unwrap(), original);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn connect_all_asks_once_for_batch_and_skips_unchanged() {
        let (root, env) = temp_env();
        let claude_path = env.config_path(HarnessId::ClaudeCode, Scope::Global);
        let codex_path = env.config_path(HarnessId::Codex, Scope::Global);
        fs::create_dir_all(codex_path.parent().unwrap()).unwrap();
        fs::write(&claude_path, "{}\n").unwrap();
        fs::write(
            &codex_path,
            "[mcp_servers.donsetch]\ncommand = \"/opt/donsetch\"\nargs = [\"mcp\", \"--supervised\"]\n",
        )
        .unwrap();

        let style = CommandStyle::Custom("/opt/donsetch".into());
        let mut app = SetupApp::new(env.clone(), Scope::Global, style);
        // Only Claude Code needs a change; Codex is already identical.
        app.handle_key(KeyEvent::Char('a'));
        match &app.modal {
            Some(Modal::ConfirmConnectAll {
                plans, unchanged, ..
            }) => {
                assert!(plans.iter().any(|p| p.harness == HarnessId::ClaudeCode));
                assert!(!plans.iter().any(|p| p.harness == HarnessId::Codex));
                assert!(unchanged.iter().any(|u| u.contains("Codex")));
            }
            other => panic!("expected ConfirmConnectAll modal, got {other:?}"),
        }

        // Cancel leaves Claude Code untouched.
        app.handle_key(KeyEvent::Esc);
        assert_eq!(fs::read_to_string(&claude_path).unwrap(), "{}\n");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn hermes_tui_defaults_to_replace_builtin_web_and_toggles_cleanly() {
        let (root, env) = temp_env();
        let cfg_path = env.config_path(HarnessId::Hermes, Scope::Global);
        fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();
        fs::write(&cfg_path, "model: claude-sonnet\n").unwrap();

        let style = CommandStyle::Custom("/opt/donsetch".into());
        let mut app = SetupApp::new(env.clone(), Scope::Global, style);
        select_harness(&mut app, HarnessId::Hermes);

        // Enter opens ConfirmConnect defaulting to replacing Hermes built-in web tools.
        app.handle_key(KeyEvent::Enter);
        match &app.modal {
            Some(Modal::ConfirmConnect { plan, .. }) => {
                assert_eq!(plan.hermes_replace_builtin_web, Some(true));
            }
            other => panic!("expected ConfirmConnect, got {other:?}"),
        }

        // Pressing Tab toggles to keeping built-in web tools.
        app.handle_key(KeyEvent::Tab);
        match &app.modal {
            Some(Modal::ConfirmConnect { plan, .. }) => {
                assert_eq!(plan.hermes_replace_builtin_web, Some(false));
            }
            other => panic!("expected ConfirmConnect, got {other:?}"),
        }

        // Pressing `y` installs the native plugin, respects "keep" choice, and shows animation modal.
        app.handle_key(KeyEvent::Char('y'));
        assert!(matches!(
            app.modal,
            Some(Modal::HermesInstallAnim {
                replace_builtin_web: false,
                ..
            })
        ));
        let cfg = fs::read_to_string(&cfg_path).unwrap();
        assert!(cfg.contains("donsetch"), "{cfg}");
        assert!(!cfg.contains("disabled_toolsets"), "{cfg}");
        assert!(
            env.hermes_home
                .join("plugins/donsetch/plugin.yaml")
                .is_file()
        );
        assert!(env.hermes_home.join("skills/donsetch/SKILL.md").is_file());

        let _ = fs::remove_dir_all(&root);
    }
}
