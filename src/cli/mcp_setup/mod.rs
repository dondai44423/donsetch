//! `donsetch setup` interactive agent setup wizard, one-command harness
//! auto-connect, manual snippets, and live MCP stdio handshake self-test.
//!
//! `donsetch mcp` is strictly the MCP server daemon (stdio or HTTP) — even when
//! started in a terminal. Setup lives under `donsetch setup` (with deprecated
//! `donsetch mcp connect|remove|status|snippet|test|setup` aliases that print a
//! one-line deprecation notice to stderr).

pub mod harnesses;
pub mod tui;

use std::io::{BufRead, BufReader, IsTerminal, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::DISPLAY_NAME;
use crate::cli;

use harnesses::{
    ActionOutcome, BackupSession, CommandStyle, ConnectPlan, ConnectResult, EnvPaths, HarnessId,
    McpCommand, PlanKind, Scope,
};

const SETUP_SUBCOMMANDS: &[&str] = &[
    "setup",
    "connect",
    "add",
    "remove",
    "disconnect",
    "status",
    "list",
    "ls",
    "snippet",
    "test",
];

/// Decide whether `donsetch mcp ...` was called with an explicit (deprecated)
/// setup subcommand rather than as the MCP server daemon.
///
/// Safety invariant: bare `donsetch mcp` (with or without a terminal) and any
/// server transport flag (`--supervised`, `--stdio`, `--http`, `--host`,
/// `--port`) ALWAYS run the MCP server daemon and NEVER open the config editor.
pub fn is_setup_invocation(args: &[String]) -> bool {
    args.get(2)
        .map(String::as_str)
        .is_some_and(|s| SETUP_SUBCOMMANDS.contains(&s))
}

/// Entry point for `donsetch setup` and deprecated `donsetch mcp <setup-subcmd>` aliases.
pub async fn run_cli(args: &[String]) {
    cli::init();
    let invoked_as_mcp = args.get(1).map(String::as_str) == Some("mcp");
    let invoked_as_setup = !invoked_as_mcp;

    // `--help` / `-h` anywhere under `donsetch setup ...` or deprecated
    // `donsetch mcp <setup-subcmd> --help` prints setup help safely instead of
    // erroring on a missing positional or executing a write.
    if args.iter().skip(2).any(|a| a == "-h" || a == "--help")
        || matches!(args.get(2).map(String::as_str), Some("help"))
    {
        setup_help();
        return;
    }

    let raw_arg2 = args.get(2).map(String::as_str);
    // `donsetch setup --project` / `--npx` / `--use-path` / `--command PATH`
    // passes flags directly to the interactive setup entry point.
    let (sub, rest_start) = match raw_arg2 {
        None => ("setup", 2),
        Some(s) if SETUP_SUBCOMMANDS.contains(&s) => (s, 3),
        Some(s) if invoked_as_setup && s.starts_with('-') => ("setup", 2),
        Some(s) => (s, 2),
    };
    let rest = args.get(rest_start..).unwrap_or(&[]);

    if invoked_as_mcp {
        if sub == "setup" {
            crate::diag!(
                "note: `donsetch mcp setup` is deprecated — use `donsetch setup` instead."
            );
        } else {
            crate::diag!(
                "note: `donsetch mcp {sub}` is deprecated — use `donsetch setup {sub}` instead."
            );
        }
    }

    match sub {
        "setup" => {
            cli::args::Spec::new(
                "setup",
                "donsetch setup [--project | --global] [--use-path | --npx | --command PATH]",
                &["--project", "--global", "--use-path", "--npx"],
            )
            .with_valued(&["--command"])
            .reject(rest);
            let scope = parse_scope(rest);
            let style = parse_style(rest);
            run_interactive_or_summary(scope, style);
        }
        "connect" | "add" => {
            connect_spec().reject(rest);
            cmd_connect(rest);
        }
        "remove" | "disconnect" => {
            cli::args::Spec::new(
                "setup remove",
                "donsetch setup remove <agent> [--project] [--dry-run] [--json]",
                &["--project", "--global", "--dry-run", "--json"],
            )
            .reject(rest);
            cmd_remove(rest);
        }
        "status" | "list" | "ls" => {
            cli::args::Spec::new(
                "setup status",
                "donsetch setup status [--project] [--json]",
                &["--project", "--global", "--json"],
            )
            .reject(rest);
            cmd_status(rest);
        }
        "snippet" => {
            cli::args::Spec::new(
                "setup snippet",
                "donsetch setup snippet [agent] [--project] [--use-path] [--npx] [--command PATH] [--http]",
                &["--project", "--global", "--use-path", "--npx", "--http"],
            )
            .with_valued(&["--command"])
            .reject(rest);
            cmd_snippet(rest);
        }
        "test" => {
            cli::args::Spec::new("setup test", "donsetch setup test [--json]", &["--json"])
                .reject(rest);
            cmd_test(rest);
        }
        other => {
            // Shorthand: `donsetch setup hermes [--replace] [--dry-run] ...`
            if invoked_as_setup && (other == "all" || HarnessId::parse(other).is_some()) {
                connect_spec().reject(&args[2..]);
                cmd_connect(&args[2..]);
                return;
            }
            crate::diag!("donsetch setup: unknown subcommand '{other}'");
            if let Some(tip) = cli::args::suggest(other, SETUP_SUBCOMMANDS) {
                crate::diag!("  tip: a similar subcommand exists: '{tip}'");
            }
            crate::diag!("");
            setup_help();
            std::process::exit(1);
        }
    }
}

fn connect_spec() -> cli::args::Spec<'static> {
    cli::args::Spec::new(
        "setup connect",
        "donsetch setup connect <agent|all> [--project] [--use-path] [--npx] [--command PATH] [--keep-builtin-web] [--replace | --force] [--dry-run] [--json]",
        &[
            "--project",
            "--global",
            "--use-path",
            "--npx",
            "--keep-builtin-web",
            "--replace",
            "--force",
            "--dry-run",
            "--json",
            "--all",
        ],
    )
    .with_valued(&["--command"])
}

fn parse_scope(args: &[String]) -> Scope {
    if args.iter().any(|a| a == "--project") {
        Scope::Project
    } else {
        Scope::Global
    }
}

fn parse_style(args: &[String]) -> CommandStyle {
    for (i, a) in args.iter().enumerate() {
        if a == "--command" {
            match args.get(i + 1) {
                Some(val) if !val.trim().is_empty() && !val.starts_with('-') => {
                    return CommandStyle::Custom(val.clone());
                }
                _ => {
                    crate::diag!("error: '--command' requires a non-empty binary path");
                    std::process::exit(1);
                }
            }
        }
        if let Some(val) = a.strip_prefix("--command=") {
            if val.trim().is_empty() {
                crate::diag!("error: '--command=' requires a non-empty binary path");
                std::process::exit(1);
            }
            return CommandStyle::Custom(val.to_string());
        }
    }
    if args.iter().any(|a| a == "--npx") {
        CommandStyle::Npx
    } else if args.iter().any(|a| a == "--use-path") {
        CommandStyle::Path
    } else {
        CommandStyle::Absolute
    }
}

fn first_positional(args: &[String]) -> Option<&str> {
    let mut skip_next = false;
    for a in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if a == "--command" {
            skip_next = true;
            continue;
        }
        if a.starts_with('-') {
            continue;
        }
        return Some(a.as_str());
    }
    None
}

fn run_interactive_or_summary(scope: Scope, style: CommandStyle) {
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        match tui::run(scope, style) {
            Ok(changes) => print_post_tui_summary(&changes),
            Err(e) => {
                crate::diag!("donsetch setup: interactive UI unavailable ({e}); showing status:");
                cmd_status_with_scope(scope, false);
            }
        }
    } else {
        cmd_status_with_scope(scope, false);
    }
}

fn print_post_tui_summary(changes: &[ActionOutcome]) {
    if changes.is_empty() {
        println!(
            "  {} No MCP configs changed. Run {} anytime to connect an AI agent.",
            cli::dim("\u{25B8}"),
            cli::cyan("donsetch setup")
        );
        return;
    }
    println!();
    cli::print_header(
        &format!("{DISPLAY_NAME} MCP Setup Complete"),
        "your agent configuration is ready",
    );
    println!();
    for ch in changes {
        let icon = if ch.action == "removed" {
            cli::dim("\u{2212}")
        } else {
            cli::icon_pass()
        };
        println!("  {icon}  {}", ch.summary);
        if let Some(backup) = &ch.backup_path {
            println!("     {} {}", cli::dim("Backup:"), backup.display());
        }
        if ch.action != "removed" {
            println!("     {}", cli::dim(ch.restart_hint));
        }
    }
    println!();
    cli::print_nav(&[
        ("donsetch setup test", "verify live MCP handshake"),
        ("donsetch doctor", "check full environment"),
        ("donsetch settings", "tune search, keys & proxies"),
    ]);
}

fn print_conflict_diff(plan: &ConnectPlan) {
    crate::diag!(
        "  {} {}: existing `donsetch` entry differs at {} (left untouched)",
        cli::icon_fail(),
        plan.name,
        plan.config_path.display()
    );
    if let PlanKind::Replace(diff) = &plan.kind {
        if let Some((old_bin, new_bin)) = &diff.binary_change {
            crate::diag!(
                "    {} This entry currently runs `{old_bin}`; replace it with `{new_bin}`?",
                cli::yellow("!")
            );
        }
        if !diff.dropped.is_empty() {
            crate::diag!("    {}", cli::yellow("Replacing would lose / change:"));
            for item in &diff.dropped {
                crate::diag!("      \u{2022} {item}");
            }
        }
        if plan.has_jsonc_comments {
            crate::diag!(
                "    {} File contains JSONC comments; writing reformats JSON (original saved in backup).",
                cli::yellow("Note:")
            );
        }
        crate::diag!("    {}", cli::dim("Current entry:"));
        for line in diff.current_entry.lines() {
            crate::diag!("      {line}");
        }
        crate::diag!("    {}", cli::dim("New entry:"));
        for line in diff.new_entry.lines() {
            crate::diag!("      {line}");
        }
    }
    crate::diag!(
        "    {} Re-run with `--replace` (or `--force`) to overwrite, or run `donsetch setup` to review interactively.",
        cli::dim("Next:")
    );
}

fn cmd_connect(args: &[String]) {
    let json_mode = args.iter().any(|a| a == "--json");
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let replace = args.iter().any(|a| a == "--replace" || a == "--force");
    let replace_hermes_builtin_web = !args.iter().any(|a| a == "--keep-builtin-web");
    let scope = parse_scope(args);
    let style = parse_style(args);
    let env = EnvPaths::detect();
    let cmd = harnesses::resolve_mcp_command(&style);

    let target_arg = first_positional(args);
    let connect_all = args.iter().any(|a| a == "--all") || target_arg == Some("all");

    let targets: Vec<HarnessId> = if connect_all {
        let detected: Vec<HarnessId> = harnesses::inspect_all(&env, scope)
            .into_iter()
            .filter(|h| h.detected && h.id != HarnessId::McpJson)
            .map(|h| h.id)
            .collect();
        if detected.is_empty() {
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": false,
                        "error": "no installed agents detected automatically",
                        "supported": HarnessId::ALL.iter().map(|h| h.slug()).collect::<Vec<_>>(),
                    }))
                    .unwrap_or_default()
                );
            } else {
                crate::diag!(
                    "No AI agent harnesses were auto-detected on this machine.\n\
                     Pick one explicitly, for example:\n  \
                       donsetch setup connect hermes\n  \
                       donsetch setup connect opencode\n  \
                       donsetch setup connect omp\n  \
                       donsetch setup connect claude-code\n  \
                       donsetch setup connect claude-desktop\n  \
                       donsetch setup connect codex\n  \
                       donsetch setup connect pi"
                );
            }
            std::process::exit(1);
        }
        detected
    } else {
        let Some(name) = target_arg else {
            crate::diag!("donsetch setup connect: missing agent name.");
            crate::diag!(
                "  Supported agents: {}",
                HarnessId::ALL
                    .iter()
                    .map(|h| h.slug())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            crate::diag!("  Or run `donsetch setup` to choose interactively.");
            std::process::exit(1);
        };
        let Some(id) = HarnessId::parse(name) else {
            let slugs: Vec<&str> = HarnessId::ALL.iter().map(|h| h.slug()).collect();
            crate::diag!("donsetch setup connect: unknown agent '{name}'.");
            if let Some(tip) = cli::args::suggest(name, &slugs) {
                crate::diag!("  tip: did you mean '{tip}'?");
            }
            crate::diag!("  Supported agents: {}", slugs.join(", "));
            crate::diag!("  For any other MCP host, run `donsetch setup snippet`.");
            std::process::exit(1);
        };
        vec![id]
    };

    let mut backups = BackupSession::new();
    let mut outcomes = Vec::new();
    let mut conflicts: Vec<ConnectPlan> = Vec::new();
    let mut errors: Vec<(HarnessId, String)> = Vec::new();
    let mut dry_run_plans: Vec<ConnectPlan> = Vec::new();

    for id in targets {
        if dry_run && !json_mode {
            let plan_res = if id == HarnessId::Hermes {
                harnesses::plan_connect_hermes(&env, scope, replace_hermes_builtin_web)
            } else {
                harnesses::plan_connect(&env, id, scope, &cmd)
            };
            if let Ok(plan) = plan_res {
                dry_run_plans.push(plan);
            }
        }
        match harnesses::connect_with_hermes_mode(
            &env,
            id,
            scope,
            &cmd,
            dry_run,
            replace,
            replace_hermes_builtin_web,
            &mut backups,
        ) {
            Ok(ConnectResult::Applied(outcome)) => outcomes.push(outcome),
            Ok(ConnectResult::Conflict(plan)) => conflicts.push(plan),
            Err(e) => errors.push((id, e)),
        }
    }

    let failed = !conflicts.is_empty() || !errors.is_empty();

    if json_mode {
        let mut payload = serde_json::Map::new();
        payload.insert("ok".into(), json!(!failed));
        payload.insert("results".into(), json!(outcomes));
        if !conflicts.is_empty() {
            let conflict_items: Vec<Value> = conflicts
                .iter()
                .map(|p| {
                    let diff_val = match &p.kind {
                        PlanKind::Replace(d) => json!({
                            "binary_change": d.binary_change,
                            "dropped": d.dropped,
                            "current_entry": d.current_entry,
                            "new_entry": d.new_entry,
                        }),
                        _ => Value::Null,
                    };
                    json!({
                        "harness": p.slug,
                        "name": p.name,
                        "config_path": p.config_path,
                        "has_jsonc_comments": p.has_jsonc_comments,
                        "diff": diff_val,
                        "hint": "pass --replace (or --force) to overwrite the existing entry",
                    })
                })
                .collect();
            payload.insert("conflicts".into(), Value::Array(conflict_items));
        }
        if !errors.is_empty() {
            let err_items: Vec<Value> = errors
                .iter()
                .map(|(id, e)| json!({ "harness": id.slug(), "error": e }))
                .collect();
            payload.insert("errors".into(), Value::Array(err_items));
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&Value::Object(payload)).unwrap_or_default()
        );
    } else {
        for out in &outcomes {
            println!("  {} {}", cli::icon_pass(), out.summary);
            if let Some(backup) = &out.backup_path {
                println!("    {} {}", cli::dim("Backup:"), backup.display());
            }
            if dry_run
                && let Some(plan) = dry_run_plans.iter().find(|p| p.harness == out.harness)
                && let PlanKind::Replace(diff) = &plan.kind
            {
                if let Some((old_bin, new_bin)) = &diff.binary_change {
                    println!(
                        "    {} Currently runs `{old_bin}` -> `{new_bin}`",
                        cli::yellow("!")
                    );
                }
                for item in &diff.dropped {
                    println!("    {} {item}", cli::yellow("\u{2022}"));
                }
            }
            if let Some(preview) = &out.preview {
                println!();
                for line in preview.lines() {
                    println!("    {line}");
                }
                println!();
            } else if out.action != "unchanged" {
                println!("    {} {}", cli::dim("Next:"), out.restart_hint);
            }
        }
        for plan in &conflicts {
            print_conflict_diff(plan);
        }
        for (id, e) in &errors {
            crate::diag!("  {} {}: {e}", cli::icon_fail(), id.display_name());
        }
    }

    if failed {
        std::process::exit(1);
    }
}

fn cmd_remove(args: &[String]) {
    let json_mode = args.iter().any(|a| a == "--json");
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let scope = parse_scope(args);
    let env = EnvPaths::detect();

    let Some(name) = first_positional(args) else {
        crate::diag!("donsetch setup remove: missing agent name.");
        crate::diag!(
            "  Supported agents: {}",
            HarnessId::ALL
                .iter()
                .map(|h| h.slug())
                .collect::<Vec<_>>()
                .join(", ")
        );
        std::process::exit(1);
    };
    let Some(id) = HarnessId::parse(name) else {
        let slugs: Vec<&str> = HarnessId::ALL.iter().map(|h| h.slug()).collect();
        crate::diag!("donsetch setup remove: unknown agent '{name}'.");
        if let Some(tip) = cli::args::suggest(name, &slugs) {
            crate::diag!("  tip: did you mean '{tip}'?");
        }
        crate::diag!("  Supported agents: {}", slugs.join(", "));
        std::process::exit(1);
    };

    let mut backups = BackupSession::new();
    match harnesses::disconnect_with_options(&env, id, scope, dry_run, &mut backups) {
        Ok(outcome) => {
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "ok": true, "result": outcome }))
                        .unwrap_or_default()
                );
            } else {
                println!("  {} {}", cli::icon_pass(), outcome.summary);
                if let Some(backup) = &outcome.backup_path {
                    println!("    {} {}", cli::dim("Backup:"), backup.display());
                }
                if let Some(preview) = &outcome.preview {
                    println!();
                    for line in preview.lines() {
                        println!("    {line}");
                    }
                }
            }
        }
        Err(e) => {
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "ok": false, "error": e }))
                        .unwrap_or_default()
                );
            } else {
                crate::diag!("  {} {e}", cli::icon_fail());
            }
            std::process::exit(1);
        }
    }
}

fn cmd_status(args: &[String]) {
    let json_mode = args.iter().any(|a| a == "--json");
    let scope = parse_scope(args);
    cmd_status_with_scope(scope, json_mode);
}

fn cmd_status_with_scope(scope: Scope, json_mode: bool) {
    let env = EnvPaths::detect();
    let items = harnesses::inspect_all(&env, scope);
    let binary = harnesses::preferred_binary_path();

    if json_mode {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "binary": binary,
                "scope": scope,
                "harnesses": items,
            }))
            .unwrap_or_default()
        );
        return;
    }

    cli::print_header(
        &format!("{DISPLAY_NAME} MCP Agents"),
        &format!("scope: {} · binary: {binary}", scope.label()),
    );
    println!();
    for item in &items {
        let status_badge = if item.connected {
            if item.warning.is_some() {
                cli::yellow("disabled ")
            } else {
                cli::green("connected")
            }
        } else if item.detected {
            cli::cyan("detected ")
        } else {
            cli::dim("available")
        };
        println!(
            "  {:<15} {:<24} {}  {}",
            cli::cyan(item.slug),
            item.name,
            status_badge,
            cli::dim(&item.config_path.display().to_string())
        );
        if let Some(warn) = &item.warning {
            println!("                  {}", cli::yellow(&format!("⚠ {warn}")));
        }
    }
    println!();
    cli::print_nav(&[
        ("donsetch setup", "interactive setup TUI"),
        ("donsetch setup connect <agent>", "one-command auto-setup"),
        ("donsetch setup snippet [agent]", "manual config snippet"),
        ("donsetch setup test", "verify live MCP handshake"),
    ]);
}

fn cmd_snippet(args: &[String]) {
    let scope = parse_scope(args);
    let style = parse_style(args);
    let http_mode = args.iter().any(|a| a == "--http");
    let env = EnvPaths::detect();
    let cmd = harnesses::resolve_mcp_command(&style);

    if http_mode {
        println!("# Start Streamable HTTP MCP server:");
        println!("donsetch mcp --http --port 8765");
        println!();
        println!("# Connect any HTTP-capable MCP client to:");
        println!("http://127.0.0.1:8765/mcp");
        return;
    }

    if let Some(name) = first_positional(args) {
        let Some(id) = HarnessId::parse(name) else {
            let slugs: Vec<&str> = HarnessId::ALL.iter().map(|h| h.slug()).collect();
            crate::diag!("donsetch setup snippet: unknown agent '{name}'.");
            if let Some(tip) = cli::args::suggest(name, &slugs) {
                crate::diag!("  tip: did you mean '{tip}'?");
            }
            crate::diag!("  Supported agents: {}", slugs.join(", "));
            std::process::exit(1);
        };
        let path = env.config_path(id, scope);
        let existing = std::fs::read_to_string(&path).ok();
        let snippet = harnesses::manual_snippet(id, &cmd, existing.as_deref());
        println!(
            "{}  {}",
            cli::bold(id.display_name()),
            cli::dim(&format!("({})", path.display()))
        );
        println!();
        println!("{snippet}");
        println!();
        println!("{} {}", cli::dim("Next:"), id.restart_hint());
        return;
    }

    // No specific agent named -> print the universal manual guide.
    for line in build_manual_guide_lines(&cmd) {
        println!("{line}");
    }
}

/// Build the manual configuration guide covering generic JSON, OpenCode,
/// Hermes YAML, Codex TOML, Pi, HTTP, and Docker.
pub fn build_manual_guide_lines(cmd: &McpCommand) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(
        "# 1. Standard MCP JSON (Claude Code, Claude Desktop, Cursor, Oh My Pi, .mcp.json)".into(),
    );
    for l in harnesses::manual_snippet(HarnessId::ClaudeDesktop, cmd, None).lines() {
        lines.push(l.to_string());
    }
    lines.push(String::new());
    lines.push("# 2. Hermes Agent (~/.hermes/config.yaml)".into());
    for l in harnesses::manual_snippet(HarnessId::Hermes, cmd, None).lines() {
        lines.push(l.to_string());
    }
    lines.push(String::new());
    lines.push("# 3. OpenCode (~/.config/opencode/opencode.json)".into());
    for l in harnesses::manual_snippet(HarnessId::OpenCode, cmd, None).lines() {
        lines.push(l.to_string());
    }
    lines.push(String::new());
    lines.push("# 4. Codex CLI & Desktop App (~/.codex/config.toml)".into());
    for l in harnesses::manual_snippet(HarnessId::Codex, cmd, None).lines() {
        lines.push(l.to_string());
    }
    lines.push(String::new());
    lines.push("# 5. Pi (native extension)".into());
    lines.push("pi install npm:donsetch".into());
    lines.push(String::new());
    lines.push("# 6. Streamable HTTP MCP (remote / browser / container clients)".into());
    lines.push("donsetch mcp --http --port 8765   ->   http://127.0.0.1:8765/mcp".into());
    lines
}

/// Result of a live stdio MCP handshake self-test (`donsetch mcp test`).
#[derive(Debug, Clone, Serialize)]
pub struct SelfTestResult {
    pub ok: bool,
    pub binary: String,
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    pub tools: Vec<String>,
    pub elapsed_ms: u64,
    pub error: Option<String>,
}

/// Spawn the current binary in stdio MCP mode (`donsetch mcp --stdio`), run a
/// real JSON-RPC `initialize` + `tools/list` handshake, and verify all 4 tools.
pub fn run_mcp_self_test() -> SelfTestResult {
    let started = Instant::now();
    let binary = harnesses::preferred_binary_path();
    let fail = |msg: String| SelfTestResult {
        ok: false,
        binary: binary.clone(),
        server_name: None,
        server_version: None,
        tools: Vec::new(),
        elapsed_ms: started.elapsed().as_millis() as u64,
        error: Some(msg),
    };

    let Ok(exe) = std::env::current_exe() else {
        return fail("cannot locate current executable".into());
    };
    let mut child = match Command::new(&exe)
        .args(["mcp", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return fail(format!("failed to spawn MCP server: {e}")),
    };

    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill();
        return fail("failed to open stdin pipe".into());
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        return fail("failed to open stdout pipe".into());
    };
    let stderr_rx = child.stderr.take().map(|stderr| {
        let (stx, srx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = String::new();
            let _ = stderr.take(4096).read_to_string(&mut buf);
            let _ = stx.send(buf);
        });
        srx
    });

    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": {"name": "donsetch-self-test", "version": env!("CARGO_PKG_VERSION")}
        }
    });
    let init_note = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    });
    let list_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list",
        "params": {}
    });

    if writeln!(stdin, "{init_req}").is_err()
        || writeln!(stdin, "{init_note}").is_err()
        || writeln!(stdin, "{list_req}").is_err()
        || stdin.flush().is_err()
    {
        let _ = child.kill();
        return fail("failed writing JSON-RPC handshake".into());
    }
    drop(stdin);

    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut replies: Vec<Value> = Vec::new();
        let mut line = String::new();
        while replies.len() < 2 {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let t = line.trim();
                    if t.is_empty() {
                        continue;
                    }
                    if let Ok(v) = serde_json::from_str::<Value>(t) {
                        replies.push(v);
                    }
                }
            }
        }
        let _ = tx.send(replies);
    });

    let replies = match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(r) => r,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return fail("timed out waiting for MCP initialize/tools/list reply".into());
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    let stderr_hint = stderr_rx
        .and_then(|rx| rx.recv_timeout(Duration::from_millis(250)).ok())
        .and_then(|s| {
            s.lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with("[mcp]"))
                .map(String::from)
        });

    let init_resp = replies.iter().find(|v| v.get("id") == Some(&json!(1)));
    let list_resp = replies.iter().find(|v| v.get("id") == Some(&json!(2)));

    let Some(init_v) = init_resp else {
        let msg = match stderr_hint {
            Some(hint) => format!("no initialize response received from MCP server ({hint})"),
            None => "no initialize response received from MCP server".into(),
        };
        return fail(msg);
    };
    let server_name = init_v
        .pointer("/result/serverInfo/name")
        .and_then(Value::as_str)
        .map(String::from);
    let server_version = init_v
        .pointer("/result/serverInfo/version")
        .and_then(Value::as_str)
        .map(String::from);

    let Some(list_v) = list_resp else {
        return fail("no tools/list response received from MCP server".into());
    };
    let tools: Vec<String> = list_v
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.get("name").and_then(Value::as_str).map(String::from))
                .collect()
        })
        .unwrap_or_default();

    if tools.len() < 4 {
        return fail(format!(
            "expected 4 MCP tools, server returned {} ({:?})",
            tools.len(),
            tools
        ));
    }

    SelfTestResult {
        ok: true,
        binary,
        server_name,
        server_version,
        tools,
        elapsed_ms: started.elapsed().as_millis() as u64,
        error: None,
    }
}

fn cmd_test(args: &[String]) {
    let json_mode = args.iter().any(|a| a == "--json");
    let res = run_mcp_self_test();
    if json_mode {
        println!("{}", serde_json::to_string_pretty(&res).unwrap_or_default());
    } else if res.ok {
        println!(
            "  {} MCP stdio handshake OK ({} ms)",
            cli::icon_pass(),
            res.elapsed_ms
        );
        println!(
            "    {} {} {}",
            cli::dim("Server:"),
            res.server_name.as_deref().unwrap_or("donsetch"),
            res.server_version.as_deref().unwrap_or("")
        );
        println!("    {} {}", cli::dim("Tools: "), res.tools.join(", "));
    } else {
        crate::diag!(
            "  {} MCP self-test failed: {}",
            cli::icon_fail(),
            res.error.as_deref().unwrap_or("unknown error")
        );
    }
    if !res.ok {
        std::process::exit(1);
    }
}

/// Help for `donsetch setup` (interactive agent setup & one-command connect).
pub fn setup_help() {
    cli::print_header(
        &format!("{DISPLAY_NAME} Agent Setup"),
        "connect AI agents safely with preview, replace guard, and automatic backups",
    );
    println!();
    println!(
        "  {} {}",
        cli::dim("Interactive Setup:"),
        cli::bold("donsetch setup [--project] [--use-path | --npx | --command PATH]")
    );
    println!(
        "  {} {}",
        cli::dim("One-Command Auto: "),
        cli::bold("donsetch setup connect <agent|all> [--project] [--replace] [--dry-run]")
    );
    println!(
        "  {} {}",
        cli::dim("Interactive TUI:  "),
        cli::bold("donsetch settings server")
    );
    println!();
    println!("  Commands");
    cli::print_opt(
        "donsetch setup",
        "Open interactive Crimson-Noir agent setup UI (every write confirms first)",
    );
    cli::print_opt(
        "connect <agent|all>",
        "Configure one agent (or all detected): hermes, opencode, omp, pi, claude-code, claude-desktop, codex, cursor, mcp-json",
    );
    cli::print_opt(
        "remove <agent>",
        "Remove DonSeTch cleanly from an agent's config (backs up original first)",
    );
    cli::print_opt(
        "status [--json]",
        "List detected and connected AI agents and their config paths",
    );
    cli::print_opt(
        "snippet [agent]",
        "Print a ready-to-paste manual config block (JSON, YAML, TOML, or --http)",
    );
    cli::print_opt(
        "test [--json]",
        "Verify a live MCP stdio handshake and confirm all 4 tools respond",
    );
    println!();
    println!("  Options");
    cli::print_opt(
        "--keep-builtin-web",
        "Hermes Agent only: keep Hermes's built-in web tools enabled alongside DonSeTch (default replaces them)",
    );
    cli::print_opt(
        "--replace, --force",
        "Overwrite an existing `donsetch` entry that differs (without this, differing entries are left untouched with a diff)",
    );
    cli::print_opt(
        "--project",
        "Write to project-local config instead of global user config",
    );
    cli::print_opt(
        "--use-path",
        "Write `donsetch` instead of the pinned absolute binary path",
    );
    cli::print_opt(
        "--npx",
        "Write `npx -y donsetch` launcher (no global install needed)",
    );
    cli::print_opt(
        "--command PATH",
        "Use a custom executable path in the generated config",
    );
    cli::print_opt(
        "--dry-run",
        "Preview the exact config diff without modifying disk",
    );
    cli::print_opt("--json", "Emit machine-readable JSON output");
    println!();
    println!(
        "  {}",
        cli::dim(
            "Safety: identical entries are a no-op; existing files are copied to <name>.donsetch-backup-<timestamp> before the first write."
        )
    );
    println!();
    cli::print_nav(&[
        ("donsetch setup", "open interactive setup UI"),
        (
            "donsetch setup connect claude-code",
            "auto-connect Claude Code",
        ),
        ("donsetch setup test", "verify live MCP handshake"),
        ("donsetch mcp --help", "MCP server daemon flags"),
    ]);
}

/// Help for `donsetch mcp` (MCP server daemon — stdio or Streamable HTTP).
pub fn mcp_help() {
    cli::print_header(
        &format!("{DISPLAY_NAME} MCP Server"),
        "start the stdio or Streamable HTTP MCP server",
    );
    println!();
    println!(
        "  {} {}",
        cli::dim("Usage:           "),
        cli::bold("donsetch mcp [--supervised | --stdio | --http] [--host HOST] [--port PORT]")
    );
    println!(
        "  {} {}",
        cli::dim("Connect Agents:  "),
        cli::bold("donsetch setup  (or `donsetch settings server`)")
    );
    println!();
    println!("  Server Transport Flags");
    cli::print_opt(
        "(no flags)",
        "Start the stdio JSON-RPC MCP server (never edits agent config files)",
    );
    cli::print_opt(
        "--supervised",
        "Run stdio MCP server with crash-recovery supervisor (recommended for MCP hosts)",
    );
    cli::print_opt(
        "--stdio",
        "Explicitly select stdio JSON-RPC transport (default when HTTP is not enabled)",
    );
    cli::print_opt("--http", "Serve Streamable HTTP on /mcp instead of stdio");
    cli::print_opt(
        "--host HOST",
        "Bind address for HTTP mode (default: 127.0.0.1)",
    );
    cli::print_opt("--port PORT", "Listen port for HTTP mode (default: 8765)");
    println!();
    println!("  Environment Overrides");
    println!("    DONSETCH_TRANSPORT__KIND=http      Same as --http");
    println!("    DONSETCH_TRANSPORT__HOST=HOST      Same as --host");
    println!("    DONSETCH_TRANSPORT__PORT=PORT      Same as --port");
    println!("    DONSETCH_TRANSPORT__TOKEN=TOKEN    Require Bearer token on /mcp");
    println!("    DONSETCH_TRANSPORT__TIMEOUT_SECS=N Per-request timeout (default 300)");
    println!("    DONSETCH_TRANSPORT__CORS=1         Allow cross-origin requests");
    println!();
    println!(
        "  {}",
        cli::dim(
            "Note: `donsetch mcp` always starts the server. To configure AI agents, use `donsetch setup`."
        )
    );
    println!();
    cli::print_nav(&[
        ("donsetch setup", "connect AI agents interactively"),
        ("donsetch setup test", "verify live MCP handshake"),
        ("donsetch settings server", "configure transport in TUI"),
        ("donsetch doctor --mcp", "full MCP diagnostic"),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn bare_mcp_always_serves_never_opens_setup() {
        let bare = argv(&["donsetch", "mcp"]);
        assert!(
            !is_setup_invocation(&bare),
            "bare `donsetch mcp` must always start the server daemon, never the setup menu"
        );
    }

    #[test]
    fn transport_flags_always_run_daemon_and_deprecated_setup_subcommands_route_to_setup() {
        for daemon_cmd in [
            &["donsetch", "mcp"][..],
            &["donsetch", "mcp", "--supervised"][..],
            &["donsetch", "mcp", "--stdio"][..],
            &["donsetch", "mcp", "--http"][..],
            &["donsetch", "mcp", "--http", "--port", "9000"][..],
        ] {
            assert!(
                !is_setup_invocation(&argv(daemon_cmd)),
                "daemon invocation must never trigger setup UI: {daemon_cmd:?}"
            );
        }
        for setup_cmd in [
            &["donsetch", "mcp", "setup"][..],
            &["donsetch", "mcp", "connect", "hermes"][..],
            &["donsetch", "mcp", "remove", "opencode"][..],
            &["donsetch", "mcp", "status"][..],
            &["donsetch", "mcp", "snippet", "codex"][..],
            &["donsetch", "mcp", "test"][..],
        ] {
            assert!(
                is_setup_invocation(&argv(setup_cmd)),
                "explicit deprecated setup subcommand must still route to setup: {setup_cmd:?}"
            );
        }
    }
}
