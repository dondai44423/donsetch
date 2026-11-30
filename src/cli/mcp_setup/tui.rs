//! Interactive Crimson-Noir MCP Setup & Connect TUI (`donsetch mcp` / `donsetch setup`).
//!
//! Reuses `crate::cli::settings::term` for zero-dependency, flicker-free
//! Linux/macOS/Windows raw-mode rendering with DonSeTch's exact Crimson-Noir theme.

use std::io;
use std::time::{Duration, Instant};

use crate::DISPLAY_NAME;
use crate::cli::settings::term::{self, KeyEvent, TerminalGuard};

use super::SelfTestResult;
use super::harnesses::{
    self, ActionOutcome, CommandStyle, EnvPaths, HarnessId, HarnessStatus, Scope,
};

#[derive(Debug, Clone)]
enum Modal {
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
            expires_at: Instant::now() + Duration::from_secs(if is_error { 7 } else { 4 }),
        });
    }

    fn connect_selected(&mut self) {
        let Some(item) = self.items.get(self.selected) else {
            return;
        };
        let id = item.id;
        let cmd = harnesses::resolve_mcp_command(&self.style);
        match harnesses::connect(&self.env, id, self.scope, &cmd, false) {
            Ok(outcome) => {
                self.flash_row = Some((self.selected, Instant::now() + Duration::from_millis(450)));
                self.set_toast(
                    format!("✓ {} — {}", outcome.summary, outcome.restart_hint),
                    false,
                );
                self.record_change(outcome);
                self.refresh();
            }
            Err(e) => {
                self.set_toast(format!("✗ {e}"), true);
            }
        }
    }

    fn disconnect_selected(&mut self) {
        let Some(item) = self.items.get(self.selected) else {
            return;
        };
        let id = item.id;
        match harnesses::disconnect(&self.env, id, self.scope, false) {
            Ok(outcome) => {
                if outcome.action == "removed" {
                    self.flash_row =
                        Some((self.selected, Instant::now() + Duration::from_millis(450)));
                    self.set_toast(format!("✓ {}", outcome.summary), false);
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

    fn connect_all_detected(&mut self) {
        let targets: Vec<HarnessId> = self
            .items
            .iter()
            .filter(|h| h.detected && h.id != HarnessId::McpJson)
            .map(|h| h.id)
            .collect();
        if targets.is_empty() {
            self.set_toast(
                "No installed agents auto-detected — select any harness and press Enter to create its config",
                false,
            );
            return;
        }
        let cmd = harnesses::resolve_mcp_command(&self.style);
        let mut ok_count = 0usize;
        let mut errs: Vec<String> = Vec::new();
        for id in targets {
            match harnesses::connect(&self.env, id, self.scope, &cmd, false) {
                Ok(outcome) => {
                    ok_count += 1;
                    self.record_change(outcome);
                }
                Err(e) => errs.push(format!("{}: {e}", id.display_name())),
            }
        }
        self.refresh();
        if errs.is_empty() {
            self.set_toast(
                format!(
                    "✓ Connected {ok_count} detected agent{} — restart them to activate DonSeTch",
                    if ok_count == 1 { "" } else { "s" }
                ),
                false,
            );
        } else {
            self.set_toast(
                format!("Connected {ok_count}; error: {}", errs.join("; ")),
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
            term::fg_muted("\u{00B7} MCP Setup & Agent Connect")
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
                    "Select your AI agent below and press Enter to configure DonSeTch automatically."
                )
            ));
        }

        // ── Footer key hints ──
        out.push(format!("  {}", term::fg_muted(&"\u{2500}".repeat(inner))));
        let footer = if self.modal.is_some() {
            format!(
                "  {} scroll  {} close  {} quit",
                term::fg_cyan("[\u{2191}/\u{2193}]"),
                term::fg_cyan("[Esc/Enter]"),
                term::fg_cyan("[q]")
            )
        } else {
            format!(
                "  {} connect  {} remove  {} all detected  {} preview  {} manual  {} self-test  {} help  {} done",
                term::fg_crimson("[Enter]"),
                term::fg_cyan("[x]"),
                term::fg_cyan("[a]"),
                term::fg_cyan("[v]"),
                term::fg_cyan("[m]"),
                term::fg_cyan("[t]"),
                term::fg_cyan("[?]"),
                term::fg_cyan("[q]")
            )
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
            term::fg_crimson("AI Agent Harnesses  (select one and press Enter)")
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
                let action_msg = if item.id == HarnessId::Pi {
                    "Press [Enter] to install the native Pi extension (`pi install npm:donsetch`)."
                } else {
                    "Press [Enter] to register DonSeTch safely (existing settings & comments are preserved)."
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
                    term::fg_crimson("DonSeTch MCP Setup — Quick Guide")
                ));
                out.push(format!("  {}", term::fg_muted(&"\u{2500}".repeat(inner))));
                let help_lines = [
                    "  What this does:",
                    "    Registers DonSeTch as an MCP server inside your AI agent's config file.",
                    "    Your agent will then have 4 tools: web_fetch, web_search, web_crawl, web_screenshot.",
                    "",
                    "  Shortcuts:",
                    "    ↑ / ↓  or  j / k   Move between harnesses",
                    "    Enter  or  Space   Connect or update the selected harness",
                    "    x      or  d       Disconnect (remove DonSeTch) from the selected harness",
                    "    a                  Auto-connect EVERY detected harness on this machine",
                    "    v                  Preview the exact manual config snippet for this harness",
                    "    m                  View manual setup for any MCP client, HTTP mode, or Docker",
                    "    s                  Toggle Global (user-wide) vs Project (current directory) scope",
                    "    c                  Cycle command style (Pinned path / PATH / npx)",
                    "    t                  Run a live MCP handshake self-test right now",
                    "    r                  Re-scan this machine for installed agents",
                    "    q      or  Esc     Exit",
                    "",
                    "  Scriptable CLI equivalents:",
                    "    donsetch mcp connect hermes | opencode | omp | pi | claude-code | claude-desktop | codex",
                    "    donsetch mcp status   ·   donsetch mcp test   ·   donsetch mcp snippet <agent>",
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

        if let Some(key) = term::poll_key(90) {
            if let Some(modal) = &mut app.modal {
                match key {
                    KeyEvent::Esc | KeyEvent::Enter | KeyEvent::Char(' ') => {
                        app.modal = None;
                    }
                    KeyEvent::Char('q') | KeyEvent::Ctrl('c') => {
                        app.modal = None;
                        break;
                    }
                    KeyEvent::Up | KeyEvent::Char('k') => match modal {
                        Modal::Snippet { scroll, .. } | Modal::ManualGuide { scroll } => {
                            *scroll = scroll.saturating_sub(1);
                        }
                        Modal::Help => {}
                    },
                    KeyEvent::Down | KeyEvent::Char('j') => match modal {
                        Modal::Snippet { scroll, .. } | Modal::ManualGuide { scroll } => {
                            *scroll = scroll.saturating_add(1);
                        }
                        Modal::Help => {}
                    },
                    _ => {}
                }
                continue;
            }

            match key {
                KeyEvent::Char('q') | KeyEvent::Esc | KeyEvent::Ctrl('c') => break,
                KeyEvent::Up | KeyEvent::Char('k') => {
                    if app.selected > 0 {
                        app.selected -= 1;
                    } else {
                        app.selected = app.items.len().saturating_sub(1);
                    }
                }
                KeyEvent::Down | KeyEvent::Char('j') => {
                    if !app.items.is_empty() {
                        app.selected = (app.selected + 1) % app.items.len();
                    }
                }
                KeyEvent::Home => app.selected = 0,
                KeyEvent::End => app.selected = app.items.len().saturating_sub(1),
                KeyEvent::Enter | KeyEvent::Char(' ') => app.connect_selected(),
                KeyEvent::Char('x') | KeyEvent::Char('d') | KeyEvent::Delete => {
                    app.disconnect_selected();
                }
                KeyEvent::Char('a') => app.connect_all_detected(),
                KeyEvent::Char('v') => app.open_snippet_modal(),
                KeyEvent::Char('m') => {
                    app.modal = Some(Modal::ManualGuide { scroll: 0 });
                }
                KeyEvent::Char('s') => {
                    app.scope = match app.scope {
                        Scope::Global => Scope::Project,
                        Scope::Project => Scope::Global,
                    };
                    app.refresh();
                    app.set_toast(
                        format!("Switched config scope to {}", app.scope.label()),
                        false,
                    );
                }
                KeyEvent::Char('c') => {
                    app.style = app.style.cycle_next();
                    app.set_toast(format!("Command style: {}", app.style.label()), false);
                }
                KeyEvent::Char('t') => app.run_self_test(),
                KeyEvent::Char('r') => {
                    app.refresh();
                    app.set_toast("Refreshed agent detection", false);
                }
                KeyEvent::Char('?') | KeyEvent::Char('h') => {
                    app.modal = Some(Modal::Help);
                }
                _ => {}
            }
        }

        app.tick = app.tick.wrapping_add(1);
        if app.boot_sweep < 200 {
            app.boot_sweep += 4;
        }
    }

    Ok(app.changes)
}
