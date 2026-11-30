//! `donsetch mcp` interactive setup wizard, one-command harness auto-connect,
//! manual snippets, and live MCP stdio handshake self-test.
//!
//! When an MCP client spawns `donsetch mcp` (or `donsetch mcp --supervised`),
//! stdin/stdout are pipes (not a TTY), so `is_setup_invocation` returns `false`
//! and the stdio MCP server starts with zero extra output.
//!
//! When a human runs bare `donsetch mcp` in an interactive terminal (or
//! `donsetch setup` / `donsetch mcp setup|connect|remove|status|snippet|test`),
//! this module takes over and guides them cleanly.

pub mod harnesses;
pub mod tui;

use std::io::{BufRead, BufReader, IsTerminal, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::DISPLAY_NAME;
use crate::cli;

use harnesses::{ActionOutcome, CommandStyle, EnvPaths, HarnessId, McpCommand, Scope};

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

/// Decide whether `donsetch mcp ...` should run the setup/management surface
/// rather than launching the MCP protocol daemon.
///
/// Safety invariant: piped stdio (`!is_tty`), `--supervised`, `--stdio`,
/// `--http`, `--host`, `--port`, or `transport.kind = "http"` ALWAYS launch
/// the server daemon unless an explicit setup subcommand was named.
pub fn is_setup_invocation(args: &[String], is_tty: bool, is_http_config: bool) -> bool {
    let sub = args.get(2).map(String::as_str);
    if let Some(s) = sub
        && SETUP_SUBCOMMANDS.contains(&s)
    {
        return true;
    }
    let has_server_flag = args.iter().skip(2).any(|a| {
        matches!(
            a.as_str(),
            "--http" | "--supervised" | "--stdio" | "--host" | "--port"
        ) || a.starts_with("--host=")
            || a.starts_with("--port=")
    });
    if has_server_flag || is_http_config {
        return false;
    }
    sub.is_none() && is_tty
}

/// Entry point for `donsetch setup` and setup-mode `donsetch mcp ...`.
pub async fn run_cli(args: &[String]) {
    cli::init();
    let invoked_as_setup = args.get(1).map(String::as_str) == Some("setup");
    let sub = args.get(2).map(String::as_str).unwrap_or("setup");
    let rest_start = if args
        .get(2)
        .is_some_and(|s| SETUP_SUBCOMMANDS.contains(&s.as_str()))
    {
        3
    } else {
        2
    };
    let rest = args.get(rest_start..).unwrap_or(&[]);

    match sub {
        "help" | "-h" | "--help" => help(),
        "setup" => {
            cli::args::Spec::new(
                "mcp setup",
                "donsetch mcp [setup] [--project] [--use-path] [--npx] [--command PATH]",
                &["--project", "--global", "--use-path", "--npx"],
            )
            .with_valued(&["--command"])
            .reject(rest);
            let scope = parse_scope(rest);
            let style = parse_style(rest);
            run_interactive_or_summary(scope, style);
        }
        "connect" | "add" => {
            cli::args::Spec::new(
                "mcp connect",
                "donsetch mcp connect <harness|all> [--project] [--use-path] [--npx] [--command PATH] [--dry-run] [--json]",
                &["--project", "--global", "--use-path", "--npx", "--dry-run", "--json", "--all"],
            )
            .with_valued(&["--command"])
            .reject(rest);
            cmd_connect(rest);
        }
        "remove" | "disconnect" => {
            cli::args::Spec::new(
                "mcp remove",
                "donsetch mcp remove <harness> [--project] [--dry-run] [--json]",
                &["--project", "--global", "--dry-run", "--json"],
            )
            .reject(rest);
            cmd_remove(rest);
        }
        "status" | "list" | "ls" => {
            cli::args::Spec::new(
                "mcp status",
                "donsetch mcp status [--project] [--json]",
                &["--project", "--global", "--json"],
            )
            .reject(rest);
            cmd_status(rest);
        }
        "snippet" => {
            cli::args::Spec::new(
                "mcp snippet",
                "donsetch mcp snippet [harness] [--project] [--use-path] [--npx] [--command PATH] [--http]",
                &["--project", "--global", "--use-path", "--npx", "--http"],
            )
            .with_valued(&["--command"])
            .reject(rest);
            cmd_snippet(rest);
        }
        "test" => {
            cli::args::Spec::new("mcp test", "donsetch mcp test [--json]", &["--json"])
                .reject(rest);
            cmd_test(rest);
        }
        other => {
            // If a user ran `donsetch setup hermes` as a shorthand, accept it cleanly!
            if invoked_as_setup && (other == "all" || HarnessId::parse(other).is_some()) {
                cmd_connect(&args[2..]);
                return;
            }
            crate::diag!("donsetch mcp: unknown subcommand '{other}'");
            if let Some(tip) = cli::args::suggest(other, SETUP_SUBCOMMANDS) {
                crate::diag!("  tip: a similar subcommand exists: '{tip}'");
            }
            crate::diag!("");
            help();
            std::process::exit(1);
        }
    }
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
        if a == "--command"
            && let Some(val) = args.get(i + 1)
        {
            return CommandStyle::Custom(val.clone());
        }
        if let Some(val) = a.strip_prefix("--command=") {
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
                crate::diag!("donsetch mcp: interactive UI unavailable ({e}); showing status:");
                cmd_status(&[]);
            }
        }
    } else {
        cmd_status(&[]);
    }
}

fn print_post_tui_summary(changes: &[ActionOutcome]) {
    if changes.is_empty() {
        println!(
            "  {} No MCP configs changed. Run {} anytime to connect an AI agent.",
            cli::dim("\u{25B8}"),
            cli::cyan("donsetch mcp")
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
        if ch.action != "removed" {
            println!("     {}", cli::dim(ch.restart_hint));
        }
    }
    println!();
    cli::print_nav(&[
        ("donsetch mcp test", "verify live MCP handshake"),
        ("donsetch doctor", "check full environment"),
        ("donsetch settings", "tune search, keys & proxies"),
    ]);
}

fn cmd_connect(args: &[String]) {
    let json_mode = args.iter().any(|a| a == "--json");
    let dry_run = args.iter().any(|a| a == "--dry-run");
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
                       donsetch mcp connect hermes\n  \
                       donsetch mcp connect opencode\n  \
                       donsetch mcp connect omp\n  \
                       donsetch mcp connect claude-code\n  \
                       donsetch mcp connect claude-desktop\n  \
                       donsetch mcp connect codex\n  \
                       donsetch mcp connect pi"
                );
            }
            std::process::exit(1);
        }
        detected
    } else {
        let Some(name) = target_arg else {
            crate::diag!("donsetch mcp connect: missing agent name.");
            crate::diag!(
                "  Supported agents: {}",
                HarnessId::ALL
                    .iter()
                    .map(|h| h.slug())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            crate::diag!("  Or run `donsetch mcp` to choose interactively.");
            std::process::exit(1);
        };
        let Some(id) = HarnessId::parse(name) else {
            let slugs: Vec<&str> = HarnessId::ALL.iter().map(|h| h.slug()).collect();
            crate::diag!("donsetch mcp connect: unknown agent '{name}'.");
            if let Some(tip) = cli::args::suggest(name, &slugs) {
                crate::diag!("  tip: did you mean '{tip}'?");
            }
            crate::diag!("  Supported agents: {}", slugs.join(", "));
            crate::diag!("  For any other MCP host, run `donsetch mcp snippet`.");
            std::process::exit(1);
        };
        vec![id]
    };

    let mut outcomes = Vec::new();
    let mut failed = false;
    for id in targets {
        match harnesses::connect(&env, id, scope, &cmd, dry_run) {
            Ok(outcome) => outcomes.push(outcome),
            Err(e) => {
                failed = true;
                if !json_mode {
                    crate::diag!("  {} {}: {e}", cli::icon_fail(), id.display_name());
                } else {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "ok": false,
                            "harness": id.slug(),
                            "error": e,
                        }))
                        .unwrap_or_default()
                    );
                }
            }
        }
    }

    if json_mode {
        if !failed {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "results": outcomes,
                }))
                .unwrap_or_default()
            );
        }
    } else {
        for out in &outcomes {
            println!("  {} {}", cli::icon_pass(), out.summary);
            if let Some(preview) = &out.preview {
                println!();
                for line in preview.lines() {
                    println!("    {line}");
                }
                println!();
            } else {
                println!("    {} {}", cli::dim("Next:"), out.restart_hint);
            }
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
        crate::diag!("donsetch mcp remove: missing agent name.");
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
        crate::diag!("donsetch mcp remove: unknown agent '{name}'.");
        if let Some(tip) = cli::args::suggest(name, &slugs) {
            crate::diag!("  tip: did you mean '{tip}'?");
        }
        crate::diag!("  Supported agents: {}", slugs.join(", "));
        std::process::exit(1);
    };

    match harnesses::disconnect(&env, id, scope, dry_run) {
        Ok(outcome) => {
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "ok": true, "result": outcome }))
                        .unwrap_or_default()
                );
            } else {
                println!("  {} {}", cli::icon_pass(), outcome.summary);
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
        ("donsetch mcp", "interactive setup TUI"),
        ("donsetch mcp connect <agent>", "one-command auto-setup"),
        ("donsetch mcp snippet [agent]", "manual config snippet"),
        ("donsetch mcp test", "verify live MCP handshake"),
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
            crate::diag!("donsetch mcp snippet: unknown agent '{name}'.");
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
        .stderr(Stdio::null())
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

    let init_resp = replies.iter().find(|v| v.get("id") == Some(&json!(1)));
    let list_resp = replies.iter().find(|v| v.get("id") == Some(&json!(2)));

    let Some(init_v) = init_resp else {
        return fail("no initialize response received from MCP server".into());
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

/// Unified help for `donsetch mcp` and `donsetch setup`.
pub fn help() {
    cli::print_header(
        &format!("{DISPLAY_NAME} MCP & Agent Setup"),
        "connect AI agents in one command, or run the MCP server",
    );
    println!();
    println!(
        "  {} {}",
        cli::dim("Interactive Setup:"),
        cli::bold("donsetch mcp")
    );
    println!(
        "  {} {}",
        cli::dim("One-Command Auto: "),
        cli::bold("donsetch mcp connect <agent|all> [--project] [--dry-run]")
    );
    println!(
        "  {} {}",
        cli::dim("MCP Daemon Mode:  "),
        cli::bold("donsetch mcp --supervised  |  donsetch mcp --http [--port PORT]")
    );
    println!();
    println!("  Setup Commands");
    cli::print_opt(
        "donsetch mcp",
        "Open interactive Crimson-Noir agent setup UI (when run in a terminal)",
    );
    cli::print_opt(
        "connect <agent|all>",
        "Auto-configure one agent (or all detected): hermes, opencode, omp, pi, claude-code, claude-desktop, codex, cursor, mcp-json",
    );
    cli::print_opt(
        "remove <agent>",
        "Remove DonSeTch cleanly from an agent's config (preserves everything else)",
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
    println!("  Setup Options");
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
    println!();
    println!("  Server Transport Flags (used by MCP hosts)");
    cli::print_opt(
        "--supervised",
        "Run stdio MCP server with crash-recovery supervisor (recommended)",
    );
    cli::print_opt(
        "--stdio",
        "Force raw stdio JSON-RPC server even when attached to a terminal",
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
    cli::print_nav(&[
        ("donsetch mcp connect hermes", "auto-connect Hermes Agent"),
        ("donsetch mcp connect opencode", "auto-connect OpenCode"),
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
    fn bare_mcp_opens_setup_only_in_interactive_tty_without_http_config() {
        let bare = argv(&["donsetch", "mcp"]);
        assert!(is_setup_invocation(&bare, true, false));
        // Piped MCP host spawning `donsetch mcp` MUST stay a stdio MCP daemon.
        assert!(!is_setup_invocation(&bare, false, false));
        // HTTP config overrides interactive setup so `donsetch mcp` starts HTTP server.
        assert!(!is_setup_invocation(&bare, true, true));
    }

    #[test]
    fn transport_flags_always_run_daemon_and_setup_subcommands_always_run_setup() {
        for daemon_cmd in [
            &["donsetch", "mcp", "--supervised"][..],
            &["donsetch", "mcp", "--stdio"][..],
            &["donsetch", "mcp", "--http"][..],
            &["donsetch", "mcp", "--http", "--port", "9000"][..],
        ] {
            assert!(
                !is_setup_invocation(&argv(daemon_cmd), true, false),
                "daemon flag must never trigger setup UI: {daemon_cmd:?}"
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
                is_setup_invocation(&argv(setup_cmd), false, true),
                "explicit setup subcommand must always route to setup: {setup_cmd:?}"
            );
        }
    }
}
