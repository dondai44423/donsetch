//! Cross-platform AI agent harness registry, detection, and safe
//! format-preserving MCP configuration writers.
//!
//! Supports Linux, macOS, and Windows across every major agentic harness:
//! - Hermes Agent (`~/.hermes/config.yaml`)
//! - OpenCode (`~/.config/opencode/opencode.json[c]`, v1 & v2 schemas)
//! - Oh My Pi (`~/.omp/agent/mcp.json`)
//! - Pi (`pi install npm:donsetch` / `~/.pi/agent/settings.json`)
//! - Claude Code CLI (`~/.claude.json` / `.mcp.json`)
//! - Claude Desktop App (macOS, Linux, Windows standard & Microsoft Store MSIX)
//! - Codex CLI & Desktop App (`~/.codex/config.toml` / `.codex/config.toml`)
//! - Cursor (`~/.cursor/mcp.json` / `.cursor/mcp.json`)
//! - Generic Project `.mcp.json` (`./.mcp.json`)

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Every first-class supported agent harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessId {
    Hermes,
    OpenCode,
    OhMyPi,
    Pi,
    ClaudeCode,
    ClaudeDesktop,
    Codex,
    Cursor,
    McpJson,
}

impl HarnessId {
    pub const ALL: [HarnessId; 9] = [
        Self::Hermes,
        Self::OpenCode,
        Self::OhMyPi,
        Self::Pi,
        Self::ClaudeCode,
        Self::ClaudeDesktop,
        Self::Codex,
        Self::Cursor,
        Self::McpJson,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            Self::Hermes => "hermes",
            Self::OpenCode => "opencode",
            Self::OhMyPi => "omp",
            Self::Pi => "pi",
            Self::ClaudeCode => "claude-code",
            Self::ClaudeDesktop => "claude-desktop",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::McpJson => "mcp-json",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Hermes => "Hermes Agent",
            Self::OpenCode => "OpenCode",
            Self::OhMyPi => "Oh My Pi (omp)",
            Self::Pi => "Pi (native extension)",
            Self::ClaudeCode => "Claude Code (CLI)",
            Self::ClaudeDesktop => "Claude Desktop (App)",
            Self::Codex => "Codex (CLI & Desktop)",
            Self::Cursor => "Cursor",
            Self::McpJson => "Project .mcp.json",
        }
    }

    pub fn short_tagline(self) -> &'static str {
        match self {
            Self::Hermes => "Nous Research autonomous agent · ~/.hermes/config.yaml",
            Self::OpenCode => "OpenCode CLI & desktop · opencode.json (auto v1/v2 schema)",
            Self::OhMyPi => "Oh My Pi coding agent · ~/.omp/agent/mcp.json",
            Self::Pi => "Pi coding agent · native tools via npm:donsetch extension",
            Self::ClaudeCode => "Anthropic Claude Code CLI · ~/.claude.json or ./.mcp.json",
            Self::ClaudeDesktop => "Anthropic Claude Desktop app · claude_desktop_config.json",
            Self::Codex => "OpenAI Codex CLI & Desktop app · shared ~/.codex/config.toml",
            Self::Cursor => "Cursor editor · ~/.cursor/mcp.json or ./.cursor/mcp.json",
            Self::McpJson => "Standard ./.mcp.json (VS Code, Windsurf, Claude project, generic)",
        }
    }

    pub fn format_label(self) -> &'static str {
        match self {
            Self::Hermes => "YAML",
            Self::Codex => "TOML",
            Self::Pi => "Pi package",
            _ => "JSON",
        }
    }

    pub fn supports_project_scope(self) -> bool {
        matches!(
            self,
            Self::OpenCode
                | Self::OhMyPi
                | Self::ClaudeCode
                | Self::Codex
                | Self::Cursor
                | Self::McpJson
        )
    }

    pub fn restart_hint(self) -> &'static str {
        match self {
            Self::Hermes => "Run `/reload-mcp` in an active Hermes chat, or restart `hermes`.",
            Self::OpenCode => "Restart `opencode` (or run `opencode reload`) to load DonSeTch.",
            Self::OhMyPi => "Start `omp` (or run `/mcp` inside a session) to verify DonSeTch.",
            Self::Pi => "Start `pi` — DonSeTch tools register natively at session start.",
            Self::ClaudeCode => "Start a new `claude` session (or run `/mcp`) to use DonSeTch.",
            Self::ClaudeDesktop => "Fully quit and reopen the Claude Desktop app to load DonSeTch.",
            Self::Codex => "Restart Codex CLI or Codex Desktop app (run `/mcp` to verify).",
            Self::Cursor => "Reload Cursor (or toggle DonSeTch in Settings → MCP).",
            Self::McpJson => {
                "Reload your editor or MCP host in this workspace to pick up .mcp.json."
            }
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let norm = raw.trim().to_ascii_lowercase().replace('_', "-");
        match norm.as_str() {
            "hermes" | "hermes-agent" | "hermetic" => Some(Self::Hermes),
            "opencode" | "open-code" | "oc" => Some(Self::OpenCode),
            "omp" | "oh-my-pi" | "ohmypi" => Some(Self::OhMyPi),
            "pi" | "pi-agent" | "pi-coding-agent" => Some(Self::Pi),
            "claude-code" | "claudecode" | "claude-cli" | "claude" => Some(Self::ClaudeCode),
            "claude-desktop" | "claudedesktop" | "claude-app" => Some(Self::ClaudeDesktop),
            "codex" | "codex-cli" | "codex-desktop" | "openai-codex" => Some(Self::Codex),
            "cursor" => Some(Self::Cursor),
            "mcp-json" | "mcp.json" | ".mcp.json" | "project" | "generic" => Some(Self::McpJson),
            _ => None,
        }
    }
}

/// Global user-level vs workspace/project-local configuration scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Global,
    Project,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Global => "Global",
            Self::Project => "Project",
        }
    }
}

/// How the MCP server executable is referenced in client configs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandStyle {
    /// Absolute path to the verified native `donsetch` binary (best for GUI apps).
    Absolute,
    /// Bare `donsetch` command resolved via `PATH`.
    Path,
    /// `npx -y donsetch mcp --supervised` (works without a global install).
    Npx,
    /// Explicit caller-supplied executable path.
    Custom(String),
}

impl CommandStyle {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Absolute => "Pinned binary path (recommended)",
            Self::Path => "donsetch (via PATH)",
            Self::Npx => "npx -y donsetch",
            Self::Custom(_) => "Custom command",
        }
    }

    pub fn cycle_next(&self) -> Self {
        match self {
            Self::Absolute => Self::Path,
            Self::Path => Self::Npx,
            Self::Npx | Self::Custom(_) => Self::Absolute,
        }
    }
}

/// Concrete command + argv written into an MCP client config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpCommand {
    pub program: String,
    pub args: Vec<String>,
}

impl McpCommand {
    pub fn full_argv(&self) -> Vec<String> {
        let mut v = Vec::with_capacity(1 + self.args.len());
        v.push(self.program.clone());
        v.extend(self.args.iter().cloned());
        v
    }
}

/// Resolve the MCP command + argv for the chosen [`CommandStyle`].
pub fn resolve_mcp_command(style: &CommandStyle) -> McpCommand {
    match style {
        CommandStyle::Absolute => McpCommand {
            program: preferred_binary_path(),
            args: vec!["mcp".into(), "--supervised".into()],
        },
        CommandStyle::Path => McpCommand {
            program: "donsetch".into(),
            args: vec!["mcp".into(), "--supervised".into()],
        },
        CommandStyle::Npx => McpCommand {
            program: if cfg!(windows) {
                "npx.cmd".into()
            } else {
                "npx".into()
            },
            args: vec![
                "-y".into(),
                "donsetch".into(),
                "mcp".into(),
                "--supervised".into(),
            ],
        },
        CommandStyle::Custom(cmd) => McpCommand {
            program: cmd.clone(),
            args: vec!["mcp".into(), "--supervised".into()],
        },
    }
}

/// Resolve the cleanest, most durable absolute path to the running `donsetch` binary.
///
/// - Strips Windows `\\?\` verbatim UNC prefixes (which break Electron/Node/Python `spawn`).
/// - On Homebrew installs (`/Cellar/donsetch/<ver>/bin/donsetch`), prefers the
///   stable Homebrew bin symlink (`/opt/homebrew/bin/donsetch` or `/usr/local/bin/donsetch`)
///   so `brew upgrade` never leaves a stale versioned path in client configs.
pub fn preferred_binary_path() -> String {
    let Ok(exe) = std::env::current_exe() else {
        return "donsetch".to_string();
    };
    let clean = strip_windows_verbatim(&exe);

    #[cfg(unix)]
    {
        let raw = clean.to_string_lossy();
        if raw.contains("/Cellar/donsetch/") {
            for candidate in ["/opt/homebrew/bin/donsetch", "/usr/local/bin/donsetch"] {
                let p = Path::new(candidate);
                if let Ok(target) = fs::canonicalize(p)
                    && let Ok(cur) = fs::canonicalize(&clean)
                    && target == cur
                {
                    return candidate.to_string();
                }
            }
        }
    }

    clean.to_string_lossy().into_owned()
}

/// Remove the Windows `\\?\` verbatim path prefix if present.
pub fn strip_windows_verbatim(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

/// Host environment paths (injectable in unit tests so all OS layouts can be
/// verified deterministically without touching the real home directory).
#[derive(Debug, Clone)]
pub struct EnvPaths {
    pub home: PathBuf,
    pub cwd: PathBuf,
    pub xdg_config: PathBuf,
    pub appdata: PathBuf,
    pub local_appdata: PathBuf,
    pub hermes_home: PathBuf,
    pub codex_home: PathBuf,
    pub claude_config_dir: PathBuf,
    pub omp_agent_dir: PathBuf,
    pub pi_agent_dir: PathBuf,
    pub os: TargetOs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetOs {
    Linux,
    MacOs,
    Windows,
}

impl TargetOs {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

impl EnvPaths {
    pub fn detect() -> Self {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let cwd = std::env::current_dir().unwrap_or_else(|_| home.clone());
        let xdg_config = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        let appdata = std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        let local_appdata = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Local"));
        let hermes_home = std::env::var_os("HERMES_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".hermes"));
        let codex_home = std::env::var_os("CODEX_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".codex"));
        let claude_config_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.clone());
        let omp_agent_dir = std::env::var_os("OMP_AGENT_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".omp").join("agent"));
        let pi_agent_dir = std::env::var_os("PI_CODING_AGENT_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".pi").join("agent"));

        Self {
            home,
            cwd,
            xdg_config,
            appdata,
            local_appdata,
            hermes_home,
            codex_home,
            claude_config_dir,
            omp_agent_dir,
            pi_agent_dir,
            os: TargetOs::current(),
        }
    }

    /// Resolve the authoritative config file path for `(harness, scope)`.
    pub fn config_path(&self, harness: HarnessId, scope: Scope) -> PathBuf {
        let effective_scope = if harness.supports_project_scope() {
            scope
        } else {
            Scope::Global
        };
        match (harness, effective_scope) {
            (HarnessId::Hermes, _) => self.hermes_home.join("config.yaml"),
            (HarnessId::OpenCode, Scope::Project) => {
                let jsonc = self.cwd.join("opencode.jsonc");
                if jsonc.exists() && !self.cwd.join("opencode.json").exists() {
                    jsonc
                } else {
                    self.cwd.join("opencode.json")
                }
            }
            (HarnessId::OpenCode, Scope::Global) => {
                let primary_dir = match self.os {
                    TargetOs::Windows => {
                        let dot_cfg = self.home.join(".config").join("opencode");
                        let roaming = self.appdata.join("opencode");
                        if !dot_cfg.exists() && roaming.exists() {
                            roaming
                        } else {
                            dot_cfg
                        }
                    }
                    TargetOs::Linux | TargetOs::MacOs => self.xdg_config.join("opencode"),
                };
                let json = primary_dir.join("opencode.json");
                let jsonc = primary_dir.join("opencode.jsonc");
                if json.exists() {
                    json
                } else if jsonc.exists() {
                    jsonc
                } else {
                    json
                }
            }
            (HarnessId::OhMyPi, Scope::Project) => self.cwd.join(".omp").join("mcp.json"),
            (HarnessId::OhMyPi, Scope::Global) => self.omp_agent_dir.join("mcp.json"),
            (HarnessId::Pi, _) => self.pi_agent_dir.join("settings.json"),
            (HarnessId::ClaudeCode, Scope::Project) => self.cwd.join(".mcp.json"),
            (HarnessId::ClaudeCode, Scope::Global) => {
                // Standard Claude Code user config is `~/.claude.json`; when
                // `$CLAUDE_CONFIG_DIR` is explicitly redirected, Claude uses
                // `<dir>/.claude.json`.
                self.claude_config_dir.join(".claude.json")
            }
            (HarnessId::ClaudeDesktop, _) => match self.os {
                TargetOs::MacOs => self
                    .home
                    .join("Library")
                    .join("Application Support")
                    .join("Claude")
                    .join("claude_desktop_config.json"),
                TargetOs::Windows => {
                    // Prefer Microsoft Store MSIX sandboxed config if installed there.
                    if let Some(msix) = self.find_windows_claude_msix_config() {
                        msix
                    } else {
                        self.appdata
                            .join("Claude")
                            .join("claude_desktop_config.json")
                    }
                }
                TargetOs::Linux => self
                    .xdg_config
                    .join("Claude")
                    .join("claude_desktop_config.json"),
            },
            (HarnessId::Codex, Scope::Project) => self.cwd.join(".codex").join("config.toml"),
            (HarnessId::Codex, Scope::Global) => self.codex_home.join("config.toml"),
            (HarnessId::Cursor, Scope::Project) => self.cwd.join(".cursor").join("mcp.json"),
            (HarnessId::Cursor, Scope::Global) => self.home.join(".cursor").join("mcp.json"),
            (HarnessId::McpJson, _) => self.cwd.join(".mcp.json"),
        }
    }

    fn find_windows_claude_msix_config(&self) -> Option<PathBuf> {
        let packages = self.local_appdata.join("Packages");
        let entries = fs::read_dir(&packages).ok()?;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("Claude_") {
                let candidate = entry
                    .path()
                    .join("LocalCache")
                    .join("Roaming")
                    .join("Claude")
                    .join("claude_desktop_config.json");
                if candidate.exists() || candidate.parent().is_some_and(Path::exists) {
                    return Some(candidate);
                }
            }
        }
        None
    }
}

/// Live inspection status of one harness on this machine.
#[derive(Debug, Clone, Serialize)]
pub struct HarnessStatus {
    pub id: HarnessId,
    pub slug: &'static str,
    pub name: &'static str,
    pub format: &'static str,
    pub scope: Scope,
    pub config_path: PathBuf,
    pub detected: bool,
    pub detected_via: String,
    pub connected: bool,
    pub configured_command: Option<String>,
    pub warning: Option<String>,
}

/// Outcome of connecting or disconnecting a harness.
#[derive(Debug, Clone, Serialize)]
pub struct ActionOutcome {
    pub harness: HarnessId,
    pub action: &'static str,
    pub config_path: PathBuf,
    pub summary: String,
    pub restart_hint: &'static str,
    pub dry_run: bool,
    pub preview: Option<String>,
}

/// Inspect every supported harness for `(env, scope)`.
pub fn inspect_all(env: &EnvPaths, scope: Scope) -> Vec<HarnessStatus> {
    HarnessId::ALL
        .into_iter()
        .map(|id| inspect_one(env, id, scope))
        .collect()
}

/// Inspect one harness: whether it is installed/present on this machine, and
/// whether DonSeTch is already registered inside its config.
pub fn inspect_one(env: &EnvPaths, id: HarnessId, scope: Scope) -> HarnessStatus {
    let effective_scope = if id.supports_project_scope() {
        scope
    } else {
        Scope::Global
    };
    let config_path = env.config_path(id, effective_scope);
    let (detected, detected_via) = detect_harness_presence(env, id, &config_path);
    let (connected, configured_command, warning) = inspect_registration(id, &config_path);

    HarnessStatus {
        id,
        slug: id.slug(),
        name: id.display_name(),
        format: id.format_label(),
        scope: effective_scope,
        config_path,
        detected,
        detected_via,
        connected,
        configured_command,
        warning,
    }
}

fn detect_harness_presence(env: &EnvPaths, id: HarnessId, config_path: &Path) -> (bool, String) {
    if config_path.exists() {
        return (true, "config file exists".to_string());
    }
    let parent_exists = config_path.parent().is_some_and(|p| {
        p != env.home && p != env.cwd && p != env.xdg_config && p != env.appdata && p.exists()
    });
    match id {
        HarnessId::Hermes => {
            if command_on_path("hermes") {
                return (true, "`hermes` found on PATH".to_string());
            }
            if env.hermes_home.exists() {
                return (true, "~/.hermes directory found".to_string());
            }
        }
        HarnessId::OpenCode => {
            if command_on_path("opencode") {
                return (true, "`opencode` found on PATH".to_string());
            }
            if parent_exists {
                return (true, "OpenCode config directory found".to_string());
            }
        }
        HarnessId::OhMyPi => {
            if command_on_path("omp") {
                return (true, "`omp` found on PATH".to_string());
            }
            if env.omp_agent_dir.exists() || env.home.join(".omp").exists() {
                return (true, "~/.omp directory found".to_string());
            }
        }
        HarnessId::Pi => {
            if command_on_path("pi") {
                return (true, "`pi` found on PATH".to_string());
            }
            if env.pi_agent_dir.exists() || env.home.join(".pi").exists() {
                return (true, "~/.pi directory found".to_string());
            }
        }
        HarnessId::ClaudeCode => {
            if command_on_path("claude") {
                return (true, "`claude` found on PATH".to_string());
            }
            if env.home.join(".claude").exists() {
                return (true, "~/.claude directory found".to_string());
            }
        }
        HarnessId::ClaudeDesktop => {
            if parent_exists {
                return (true, "Claude Desktop app directory found".to_string());
            }
            if env.os == TargetOs::MacOs && Path::new("/Applications/Claude.app").exists() {
                return (true, "/Applications/Claude.app found".to_string());
            }
        }
        HarnessId::Codex => {
            if command_on_path("codex") {
                return (true, "`codex` found on PATH".to_string());
            }
            if env.codex_home.exists() {
                return (true, "~/.codex directory found".to_string());
            }
            if env.os == TargetOs::MacOs && Path::new("/Applications/Codex.app").exists() {
                return (true, "/Applications/Codex.app found".to_string());
            }
        }
        HarnessId::Cursor => {
            if command_on_path("cursor") {
                return (true, "`cursor` found on PATH".to_string());
            }
            if parent_exists {
                return (true, "~/.cursor directory found".to_string());
            }
            if env.os == TargetOs::MacOs && Path::new("/Applications/Cursor.app").exists() {
                return (true, "/Applications/Cursor.app found".to_string());
            }
        }
        HarnessId::McpJson => {
            if config_path.exists() {
                return (true, "workspace .mcp.json found".to_string());
            }
            return (false, "create in current directory".to_string());
        }
    }
    (false, "not detected on this machine".to_string())
}

pub(crate) fn command_on_path(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    let exts: &[&str] = if cfg!(windows) {
        &["", ".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    for dir in std::env::split_paths(&path_var) {
        for ext in exts {
            let candidate = dir.join(format!("{bin}{ext}"));
            if candidate.is_file() {
                return true;
            }
        }
    }
    false
}

fn inspect_registration(id: HarnessId, path: &Path) -> (bool, Option<String>, Option<String>) {
    let Ok(raw) = fs::read_to_string(path) else {
        return (false, None, None);
    };
    let text = strip_bom(&raw);
    if text.trim().is_empty() {
        return (false, None, None);
    }

    match id {
        HarnessId::Hermes => inspect_hermes_yaml(text),
        HarnessId::Codex => inspect_codex_toml(text),
        HarnessId::Pi => inspect_pi_settings(text),
        HarnessId::OpenCode => inspect_opencode_json(text),
        HarnessId::OhMyPi
        | HarnessId::ClaudeCode
        | HarnessId::ClaudeDesktop
        | HarnessId::Cursor
        | HarnessId::McpJson => inspect_mcp_servers_json(text),
    }
}

/// Connect (install or update) DonSeTch in the chosen harness config.
pub fn connect(
    env: &EnvPaths,
    id: HarnessId,
    scope: Scope,
    cmd: &McpCommand,
    dry_run: bool,
) -> Result<ActionOutcome, String> {
    let effective_scope = if id.supports_project_scope() {
        scope
    } else {
        Scope::Global
    };
    let config_path = env.config_path(id, effective_scope);

    if id == HarnessId::Pi {
        return connect_pi(env, &config_path, dry_run);
    }

    let existing = read_existing_or_empty(&config_path)?;
    let updated = match id {
        HarnessId::Hermes => upsert_hermes_yaml(&existing, cmd),
        HarnessId::Codex => upsert_codex_toml(&existing, cmd)?,
        HarnessId::OpenCode => upsert_opencode_json(&existing, cmd, detect_opencode_v2(&existing))?,
        HarnessId::OhMyPi => upsert_omp_json(&existing, cmd)?,
        HarnessId::ClaudeCode => upsert_standard_mcp_json(&existing, cmd, true)?,
        HarnessId::ClaudeDesktop | HarnessId::Cursor | HarnessId::McpJson => {
            upsert_standard_mcp_json(&existing, cmd, false)?
        }
        HarnessId::Pi => unreachable!(),
    };

    if dry_run {
        return Ok(ActionOutcome {
            harness: id,
            action: "preview",
            config_path,
            summary: format!("Dry run — no files written for {}", id.display_name()),
            restart_hint: id.restart_hint(),
            dry_run: true,
            preview: Some(updated),
        });
    }

    let sensitive = matches!(id, HarnessId::ClaudeCode | HarnessId::Codex);
    atomic_write_config(&config_path, &updated, sensitive)?;
    let existed = !existing.trim().is_empty();
    Ok(ActionOutcome {
        harness: id,
        action: if existed { "updated" } else { "connected" },
        config_path: config_path.clone(),
        summary: format!(
            "Configured {} at {}",
            id.display_name(),
            config_path.display()
        ),
        restart_hint: id.restart_hint(),
        dry_run: false,
        preview: None,
    })
}

/// Remove DonSeTch from the chosen harness config without touching anything else.
pub fn disconnect(
    env: &EnvPaths,
    id: HarnessId,
    scope: Scope,
    dry_run: bool,
) -> Result<ActionOutcome, String> {
    let effective_scope = if id.supports_project_scope() {
        scope
    } else {
        Scope::Global
    };
    let config_path = env.config_path(id, effective_scope);

    if id == HarnessId::Pi {
        return disconnect_pi(&config_path, dry_run);
    }

    if !config_path.exists() {
        return Ok(ActionOutcome {
            harness: id,
            action: "unchanged",
            config_path: config_path.clone(),
            summary: format!(
                "{} has no config file at {}",
                id.display_name(),
                config_path.display()
            ),
            restart_hint: id.restart_hint(),
            dry_run,
            preview: None,
        });
    }

    let existing = read_existing_or_empty(&config_path)?;
    let (updated, removed) = match id {
        HarnessId::Hermes => remove_hermes_yaml(&existing),
        HarnessId::Codex => remove_codex_toml(&existing)?,
        HarnessId::OpenCode => remove_opencode_json(&existing)?,
        HarnessId::OhMyPi
        | HarnessId::ClaudeCode
        | HarnessId::ClaudeDesktop
        | HarnessId::Cursor
        | HarnessId::McpJson => remove_standard_mcp_json(&existing)?,
        HarnessId::Pi => unreachable!(),
    };

    if !removed {
        return Ok(ActionOutcome {
            harness: id,
            action: "unchanged",
            config_path,
            summary: format!("DonSeTch was not registered in {}", id.display_name()),
            restart_hint: id.restart_hint(),
            dry_run,
            preview: None,
        });
    }

    if dry_run {
        return Ok(ActionOutcome {
            harness: id,
            action: "preview-remove",
            config_path,
            summary: format!("Dry run — would remove DonSeTch from {}", id.display_name()),
            restart_hint: id.restart_hint(),
            dry_run: true,
            preview: Some(updated),
        });
    }

    let sensitive = matches!(id, HarnessId::ClaudeCode | HarnessId::Codex);
    atomic_write_config(&config_path, &updated, sensitive)?;
    Ok(ActionOutcome {
        harness: id,
        action: "removed",
        config_path: config_path.clone(),
        summary: format!(
            "Removed DonSeTch from {} ({})",
            id.display_name(),
            config_path.display()
        ),
        restart_hint: id.restart_hint(),
        dry_run: false,
        preview: None,
    })
}

/// Generate a clean manual copy-paste snippet for a harness.
pub fn manual_snippet(id: HarnessId, cmd: &McpCommand, existing_hint: Option<&str>) -> String {
    match id {
        HarnessId::Hermes => format!(
            "mcp_servers:\n  donsetch:\n    command: {}\n    args: [{}]",
            yaml_quote(&cmd.program),
            cmd.args
                .iter()
                .map(|a| yaml_quote(a))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        HarnessId::OpenCode => {
            let v2 = existing_hint
                .map(detect_opencode_v2)
                .unwrap_or_else(|| detect_opencode_v2(""));
            let entry = json!({
                "type": "local",
                "command": cmd.full_argv()
            });
            let doc = if v2 {
                json!({ "mcp": { "servers": { "donsetch": entry } } })
            } else {
                json!({ "mcp": { "donsetch": entry } })
            };
            serde_json::to_string_pretty(&doc).unwrap_or_default()
        }
        HarnessId::OhMyPi => {
            let doc = json!({
                "mcpServers": {
                    "donsetch": {
                        "command": cmd.program,
                        "args": cmd.args,
                        "enabled": true,
                        "timeout": 300000
                    }
                }
            });
            serde_json::to_string_pretty(&doc).unwrap_or_default()
        }
        HarnessId::Pi => "pi install npm:donsetch".to_string(),
        HarnessId::Codex => format!(
            "[mcp_servers.donsetch]\ncommand = {}\nargs = [{}]",
            toml_quote(&cmd.program),
            cmd.args
                .iter()
                .map(|a| toml_quote(a))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        HarnessId::ClaudeCode => {
            let doc = json!({
                "mcpServers": {
                    "donsetch": {
                        "type": "stdio",
                        "command": cmd.program,
                        "args": cmd.args
                    }
                }
            });
            serde_json::to_string_pretty(&doc).unwrap_or_default()
        }
        HarnessId::ClaudeDesktop | HarnessId::Cursor | HarnessId::McpJson => {
            let doc = json!({
                "mcpServers": {
                    "donsetch": {
                        "command": cmd.program,
                        "args": cmd.args
                    }
                }
            });
            serde_json::to_string_pretty(&doc).unwrap_or_default()
        }
    }
}

// ── Pi native extension ──────────────────────────────────────────────────────

fn connect_pi(
    env: &EnvPaths,
    settings_path: &Path,
    dry_run: bool,
) -> Result<ActionOutcome, String> {
    if dry_run {
        return Ok(ActionOutcome {
            harness: HarnessId::Pi,
            action: "preview",
            config_path: settings_path.to_path_buf(),
            summary: "Dry run — would install native Pi extension `npm:donsetch`".to_string(),
            restart_hint: HarnessId::Pi.restart_hint(),
            dry_run: true,
            preview: Some("pi install npm:donsetch".to_string()),
        });
    }

    // Only invoke the global `pi` CLI when targeting the user's real home dir
    // (isolated temp EnvPaths in tests edit `settings.json` directly).
    let real_pi_dir = EnvPaths::detect().pi_agent_dir;
    if env.pi_agent_dir == real_pi_dir && command_on_path("pi") {
        let output = Command::new("pi")
            .args(["install", "npm:donsetch"])
            .output();
        if let Ok(out) = output
            && out.status.success()
        {
            return Ok(ActionOutcome {
                harness: HarnessId::Pi,
                action: "connected",
                config_path: settings_path.to_path_buf(),
                summary: "Installed native Pi extension via `pi install npm:donsetch`".to_string(),
                restart_hint: HarnessId::Pi.restart_hint(),
                dry_run: false,
                preview: None,
            });
        }
    }

    // Fallback / offline path: register `npm:donsetch` cleanly in `settings.json`.
    let existing = read_existing_or_empty(settings_path)?;
    let mut root = parse_json_object(&existing, settings_path)?;
    let packages = root
        .entry("packages")
        .or_insert_with(|| Value::Array(Vec::new()));
    let arr = packages.as_array_mut().ok_or_else(|| {
        format!(
            "{}: `packages` must be a JSON array; edit manually or run `pi install npm:donsetch`",
            settings_path.display()
        )
    })?;
    let already = arr.iter().any(is_pi_donsetch_entry);
    if !already {
        arr.push(json!("npm:donsetch"));
    }
    let updated = format!(
        "{}\n",
        serde_json::to_string_pretty(&Value::Object(root)).map_err(|e| e.to_string())?
    );
    atomic_write_config(settings_path, &updated, false)?;
    Ok(ActionOutcome {
        harness: HarnessId::Pi,
        action: if already { "updated" } else { "connected" },
        config_path: settings_path.to_path_buf(),
        summary: format!("Registered `npm:donsetch` in {}", settings_path.display()),
        restart_hint: HarnessId::Pi.restart_hint(),
        dry_run: false,
        preview: None,
    })
}

fn disconnect_pi(settings_path: &Path, dry_run: bool) -> Result<ActionOutcome, String> {
    if dry_run {
        return Ok(ActionOutcome {
            harness: HarnessId::Pi,
            action: "preview-remove",
            config_path: settings_path.to_path_buf(),
            summary: "Dry run — would remove `npm:donsetch` from Pi".to_string(),
            restart_hint: HarnessId::Pi.restart_hint(),
            dry_run: true,
            preview: Some("pi remove npm:donsetch".to_string()),
        });
    }

    let real_pi_dir = EnvPaths::detect().pi_agent_dir;
    if settings_path.parent() == Some(real_pi_dir.as_path()) && command_on_path("pi") {
        let output = Command::new("pi").args(["remove", "npm:donsetch"]).output();
        if let Ok(out) = output
            && out.status.success()
        {
            return Ok(ActionOutcome {
                harness: HarnessId::Pi,
                action: "removed",
                config_path: settings_path.to_path_buf(),
                summary: "Removed native Pi extension via `pi remove npm:donsetch`".to_string(),
                restart_hint: HarnessId::Pi.restart_hint(),
                dry_run: false,
                preview: None,
            });
        }
    }

    if !settings_path.exists() {
        return Ok(ActionOutcome {
            harness: HarnessId::Pi,
            action: "unchanged",
            config_path: settings_path.to_path_buf(),
            summary: "DonSeTch was not registered in Pi".to_string(),
            restart_hint: HarnessId::Pi.restart_hint(),
            dry_run: false,
            preview: None,
        });
    }

    let existing = read_existing_or_empty(settings_path)?;
    let mut root = parse_json_object(&existing, settings_path)?;
    let mut removed = false;
    if let Some(arr) = root.get_mut("packages").and_then(Value::as_array_mut) {
        let before = arr.len();
        arr.retain(|v| !is_pi_donsetch_entry(v));
        removed = arr.len() != before;
    }
    if !removed {
        return Ok(ActionOutcome {
            harness: HarnessId::Pi,
            action: "unchanged",
            config_path: settings_path.to_path_buf(),
            summary: "DonSeTch was not registered in Pi".to_string(),
            restart_hint: HarnessId::Pi.restart_hint(),
            dry_run: false,
            preview: None,
        });
    }
    let updated = format!(
        "{}\n",
        serde_json::to_string_pretty(&Value::Object(root)).map_err(|e| e.to_string())?
    );
    atomic_write_config(settings_path, &updated, false)?;
    Ok(ActionOutcome {
        harness: HarnessId::Pi,
        action: "removed",
        config_path: settings_path.to_path_buf(),
        summary: format!("Removed `npm:donsetch` from {}", settings_path.display()),
        restart_hint: HarnessId::Pi.restart_hint(),
        dry_run: false,
        preview: None,
    })
}

fn is_pi_donsetch_entry(v: &Value) -> bool {
    let s = match v {
        Value::String(s) => s.as_str(),
        Value::Object(o) => o
            .get("source")
            .or_else(|| o.get("package"))
            .and_then(Value::as_str)
            .unwrap_or(""),
        _ => "",
    };
    let low = s.trim().to_ascii_lowercase();
    low == "npm:donsetch" || low.starts_with("npm:donsetch@") || low == "donsetch"
}

fn inspect_pi_settings(text: &str) -> (bool, Option<String>, Option<String>) {
    match parse_jsonc(text) {
        Ok(Value::Object(map)) => {
            let found = map
                .get("packages")
                .and_then(Value::as_array)
                .is_some_and(|arr| arr.iter().any(is_pi_donsetch_entry));
            if found {
                (
                    true,
                    Some("npm:donsetch (native extension)".to_string()),
                    None,
                )
            } else {
                (false, None, None)
            }
        }
        Ok(_) => (
            false,
            None,
            Some("settings.json root is not an object".into()),
        ),
        Err(e) => (false, None, Some(format!("invalid JSON: {e}"))),
    }
}

// ── JSON / JSONC editors (Claude, Cursor, Oh My Pi, OpenCode, .mcp.json) ────

fn inspect_mcp_servers_json(text: &str) -> (bool, Option<String>, Option<String>) {
    match parse_jsonc(text) {
        Ok(Value::Object(map)) => {
            let entry = map
                .get("mcpServers")
                .and_then(Value::as_object)
                .and_then(|s| s.get("donsetch"));
            if let Some(val) = entry {
                let cmd = summarize_json_entry(val);
                let disabled = val.get("enabled").and_then(Value::as_bool) == Some(false)
                    || map
                        .get("disabledServers")
                        .and_then(Value::as_array)
                        .is_some_and(|arr| arr.iter().any(|x| x.as_str() == Some("donsetch")));
                let warn = disabled.then(|| "present but disabled in config".to_string());
                (true, cmd, warn)
            } else {
                (false, None, None)
            }
        }
        Ok(_) => (false, None, Some("config root is not a JSON object".into())),
        Err(e) => (false, None, Some(format!("invalid JSON: {e}"))),
    }
}

fn inspect_opencode_json(text: &str) -> (bool, Option<String>, Option<String>) {
    match parse_jsonc(text) {
        Ok(val) if val.is_object() => {
            let v2_entry = val
                .pointer("/mcp/servers/donsetch")
                .filter(|v| v.is_object());
            let v1_entry = val.pointer("/mcp/donsetch").filter(|v| v.is_object());
            if let Some(entry) = v2_entry.or(v1_entry) {
                let cmd = summarize_json_entry(entry);
                let warn = (entry.get("enabled").and_then(Value::as_bool) == Some(false))
                    .then(|| "present but `enabled: false`".to_string());
                (true, cmd, warn)
            } else {
                (false, None, None)
            }
        }
        Ok(_) => (false, None, Some("config root is not a JSON object".into())),
        Err(e) => (false, None, Some(format!("invalid JSON: {e}"))),
    }
}

fn summarize_json_entry(val: &Value) -> Option<String> {
    if let Some(arr) = val.get("command").and_then(Value::as_array) {
        let parts: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
        if !parts.is_empty() {
            return Some(parts.join(" "));
        }
    }
    if let Some(cmd) = val.get("command").and_then(Value::as_str) {
        let mut out = cmd.to_string();
        if let Some(args) = val.get("args").and_then(Value::as_array) {
            for a in args.iter().filter_map(Value::as_str) {
                out.push(' ');
                out.push_str(a);
            }
        }
        return Some(out);
    }
    val.get("url").and_then(Value::as_str).map(String::from)
}

/// Detect whether OpenCode expects v2 (`mcp.servers.<name>`) or v1 (`mcp.<name>`).
pub(crate) fn detect_opencode_v2(existing: &str) -> bool {
    if !existing.trim().is_empty()
        && let Ok(Value::Object(map)) = parse_jsonc(strip_bom(existing))
        && let Some(mcp) = map.get("mcp").and_then(Value::as_object)
    {
        if mcp.get("servers").is_some_and(Value::is_object) {
            return true;
        }
        // If `mcp` already has direct server entries (objects carrying `type`/`command`/`url`),
        // honor the user's existing v1 layout.
        if mcp.iter().any(|(k, v)| {
            k != "servers"
                && v.as_object().is_some_and(|o| {
                    o.contains_key("command") || o.contains_key("url") || o.contains_key("type")
                })
        }) {
            return false;
        }
    }
    // Check installed `opencode --version`: v1 uses `mcp.<name>`, v2+ uses `mcp.servers.<name>`.
    if let Ok(out) = Command::new("opencode").arg("--version").output()
        && out.status.success()
    {
        let ver = String::from_utf8_lossy(&out.stdout);
        let trimmed = ver.trim().trim_start_matches("opencode").trim();
        let trimmed = trimmed.trim_start_matches('v');
        if trimmed.starts_with("0.") || trimmed.starts_with("1.") {
            return false;
        }
    }
    true
}

pub(crate) fn upsert_opencode_json(
    existing: &str,
    cmd: &McpCommand,
    use_v2: bool,
) -> Result<String, String> {
    let mut root = parse_json_object(existing, Path::new("opencode.json"))?;
    let mcp = root
        .entry("mcp")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| "opencode.json: `mcp` must be a JSON object".to_string())?;
    let entry = json!({
        "type": "local",
        "command": cmd.full_argv()
    });
    if use_v2 {
        let servers = mcp
            .entry("servers")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| "opencode.json: `mcp.servers` must be a JSON object".to_string())?;
        servers.insert("donsetch".to_string(), entry);
    } else {
        mcp.insert("donsetch".to_string(), entry);
    }
    format_pretty_json(Value::Object(root))
}

pub(crate) fn remove_opencode_json(existing: &str) -> Result<(String, bool), String> {
    let mut root = parse_json_object(existing, Path::new("opencode.json"))?;
    let mut removed = false;
    if let Some(mcp) = root.get_mut("mcp").and_then(Value::as_object_mut) {
        if let Some(servers) = mcp.get_mut("servers").and_then(Value::as_object_mut)
            && servers.remove("donsetch").is_some()
        {
            removed = true;
        }
        if mcp.remove("donsetch").is_some() {
            removed = true;
        }
    }
    Ok((format_pretty_json(Value::Object(root))?, removed))
}

pub(crate) fn upsert_omp_json(existing: &str, cmd: &McpCommand) -> Result<String, String> {
    let mut root = parse_json_object(existing, Path::new("mcp.json"))?;
    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| "mcp.json: `mcpServers` must be a JSON object".to_string())?;
    servers.insert(
        "donsetch".to_string(),
        json!({
            "command": cmd.program,
            "args": cmd.args,
            "enabled": true,
            "timeout": 300000
        }),
    );
    if let Some(disabled) = root
        .get_mut("disabledServers")
        .and_then(Value::as_array_mut)
    {
        disabled.retain(|v| v.as_str() != Some("donsetch"));
    }
    format_pretty_json(Value::Object(root))
}

pub(crate) fn upsert_standard_mcp_json(
    existing: &str,
    cmd: &McpCommand,
    include_stdio_type: bool,
) -> Result<String, String> {
    let mut root = parse_json_object(existing, Path::new("mcp config"))?;
    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| "`mcpServers` must be a JSON object".to_string())?;
    let mut entry = Map::new();
    if include_stdio_type {
        entry.insert("type".to_string(), json!("stdio"));
    }
    entry.insert("command".to_string(), json!(cmd.program));
    entry.insert("args".to_string(), json!(cmd.args));
    servers.insert("donsetch".to_string(), Value::Object(entry));
    format_pretty_json(Value::Object(root))
}

pub(crate) fn remove_standard_mcp_json(existing: &str) -> Result<(String, bool), String> {
    let mut root = parse_json_object(existing, Path::new("mcp config"))?;
    let removed = root
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .is_some_and(|s| s.remove("donsetch").is_some());
    Ok((format_pretty_json(Value::Object(root))?, removed))
}

fn parse_json_object(raw: &str, path: &Path) -> Result<Map<String, Value>, String> {
    let trimmed = strip_bom(raw).trim();
    if trimmed.is_empty() {
        return Ok(Map::new());
    }
    match parse_jsonc(trimmed) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(format!(
            "{}: expected a JSON object at top level (left untouched)",
            path.display()
        )),
        Err(e) => Err(format!(
            "{}: existing file is not valid JSON ({e}); fix it first or paste the manual snippet (`donsetch mcp snippet`)",
            path.display()
        )),
    }
}

fn format_pretty_json(val: Value) -> Result<String, String> {
    let mut s = serde_json::to_string_pretty(&val).map_err(|e| e.to_string())?;
    s.push('\n');
    Ok(s)
}

/// Parse standard JSON or JSONC (`//` comments, `/* ... */` comments, trailing commas).
pub(crate) fn parse_jsonc(input: &str) -> Result<Value, String> {
    if let Ok(v) = serde_json::from_str::<Value>(input) {
        return Ok(v);
    }
    let stripped = strip_jsonc_comments_and_trailing_commas(input);
    serde_json::from_str::<Value>(&stripped).map_err(|e| e.to_string())
}

fn strip_jsonc_comments_and_trailing_commas(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut no_comments = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut in_str = false;
    let mut esc = false;

    while i < bytes.len() {
        if in_str {
            let ch = input[i..].chars().next().unwrap();
            no_comments.push(ch);
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
            }
            i += ch.len_utf8();
            continue;
        }
        if bytes[i] == b'"' {
            in_str = true;
            no_comments.push('"');
            i += 1;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    no_comments.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        no_comments.push(ch);
        i += ch.len_utf8();
    }

    // Second pass: drop trailing commas before `}` or `]` outside strings.
    let nb = no_comments.as_bytes();
    let mut out = String::with_capacity(no_comments.len());
    let mut j = 0usize;
    in_str = false;
    esc = false;
    while j < nb.len() {
        let ch = no_comments[j..].chars().next().unwrap();
        if in_str {
            out.push(ch);
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
            }
            j += ch.len_utf8();
            continue;
        }
        if ch == '"' {
            in_str = true;
            out.push(ch);
            j += 1;
            continue;
        }
        if ch == ',' {
            let mut k = j + 1;
            while k < nb.len() && nb[k].is_ascii_whitespace() {
                k += 1;
            }
            if k < nb.len() && (nb[k] == b'}' || nb[k] == b']') {
                j += 1;
                continue;
            }
        }
        out.push(ch);
        j += ch.len_utf8();
    }
    out
}

// ── Hermes Agent YAML editor (comment-preserving, line-oriented) ─────────────

fn yaml_indent(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b' ').count()
}

fn yaml_is_blank_or_comment(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.starts_with('#')
}

fn yaml_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str(r#"\""#),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn yaml_unquote(raw: &str) -> String {
    let t = raw.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        let inner = &t[1..t.len() - 1];
        inner.replace(r#"\""#, "\"").replace(r"\\", "\\")
    } else if t.len() >= 2 && t.starts_with('\'') && t.ends_with('\'') {
        t[1..t.len() - 1].replace("''", "'")
    } else {
        t.to_string()
    }
}

fn find_yaml_block(lines: &[&str], top_key: &str) -> Option<(usize, usize)> {
    let start = lines.iter().position(|line| {
        yaml_indent(line) == 0 && {
            let t = line.trim_start();
            t.starts_with(&format!("{top_key}:"))
                && t[top_key.len() + 1..]
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_ascii_whitespace() || c == '#')
        }
    })?;
    let mut end = start + 1;
    while end < lines.len() {
        let l = lines[end];
        if !yaml_is_blank_or_comment(l) && yaml_indent(l) == 0 {
            break;
        }
        end += 1;
    }
    Some((start, end))
}

fn find_yaml_child_block(
    lines: &[&str],
    parent_start: usize,
    parent_end: usize,
    child_key: &str,
) -> Option<(usize, usize, usize)> {
    let mut i = parent_start + 1;
    while i < parent_end {
        let l = lines[i];
        if yaml_is_blank_or_comment(l) {
            i += 1;
            continue;
        }
        let ind = yaml_indent(l);
        let t = l.trim_start();
        let matched = t.starts_with(&format!("{child_key}:"))
            || t.starts_with(&format!("\"{child_key}\":"))
            || t.starts_with(&format!("'{child_key}':"));
        if matched && ind > 0 {
            let mut end = i + 1;
            while end < parent_end {
                let nl = lines[end];
                if !yaml_is_blank_or_comment(nl) && yaml_indent(nl) <= ind {
                    break;
                }
                end += 1;
            }
            return Some((i, end, ind));
        }
        i += 1;
    }
    None
}

fn inspect_hermes_yaml(text: &str) -> (bool, Option<String>, Option<String>) {
    let lines: Vec<&str> = text.lines().collect();
    let Some((ms_start, ms_end)) = find_yaml_block(&lines, "mcp_servers") else {
        return (false, None, None);
    };
    let Some((d_start, d_end, _)) = find_yaml_child_block(&lines, ms_start, ms_end, "donsetch")
    else {
        return (false, None, None);
    };
    let mut command: Option<String> = None;
    let mut disabled = false;
    for l in &lines[d_start + 1..d_end] {
        let t = l.trim();
        if let Some(rest) = t.strip_prefix("command:") {
            command = Some(yaml_unquote(rest));
        } else if let Some(rest) = t.strip_prefix("enabled:")
            && rest.trim().eq_ignore_ascii_case("false")
        {
            disabled = true;
        }
    }
    let warn = disabled.then(|| "present in config.yaml with `enabled: false`".to_string());
    (true, command, warn)
}

fn render_hermes_donsetch_lines(child_indent: usize, cmd: &McpCommand) -> Vec<String> {
    let pad = " ".repeat(child_indent);
    let inner = " ".repeat(child_indent + 2);
    let args_inline = cmd
        .args
        .iter()
        .map(|a| yaml_quote(a))
        .collect::<Vec<_>>()
        .join(", ");
    vec![
        format!("{pad}donsetch:"),
        format!("{inner}command: {}", yaml_quote(&cmd.program)),
        format!("{inner}args: [{args_inline}]"),
    ]
}

pub(crate) fn upsert_hermes_yaml(existing: &str, cmd: &McpCommand) -> String {
    let clean = strip_bom(existing);
    if clean.trim().is_empty() {
        let mut out = vec!["mcp_servers:".to_string()];
        out.extend(render_hermes_donsetch_lines(2, cmd));
        return format!("{}\n", out.join("\n"));
    }

    let lines: Vec<&str> = clean.lines().collect();
    if let Some((ms_start, ms_end)) = find_yaml_block(&lines, "mcp_servers") {
        let mut out: Vec<String> = Vec::with_capacity(lines.len() + 6);
        if let Some((d_start, d_end, ind)) =
            find_yaml_child_block(&lines, ms_start, ms_end, "donsetch")
        {
            for l in &lines[..d_start] {
                out.push((*l).to_string());
            }
            out.extend(render_hermes_donsetch_lines(ind, cmd));
            for l in &lines[d_end..] {
                out.push((*l).to_string());
            }
            return format!("{}\n", out.join("\n"));
        }

        // No `donsetch:` child yet — expand `mcp_servers: {}` / `null` if needed.
        for l in &lines[..ms_start] {
            out.push((*l).to_string());
        }
        let header_rest = lines[ms_start]
            .trim_start()
            .strip_prefix("mcp_servers:")
            .unwrap_or("")
            .trim();
        let is_empty_inline = header_rest.is_empty()
            || header_rest == "{}"
            || header_rest == "null"
            || header_rest == "~"
            || header_rest.starts_with('#');
        if is_empty_inline {
            let comment = header_rest
                .find('#')
                .map(|i| format!(" {}", &header_rest[i..]))
                .unwrap_or_default();
            out.push(format!("mcp_servers:{comment}"));
        } else {
            out.push(lines[ms_start].to_string());
        }

        // Detect existing child indentation under `mcp_servers:`.
        let child_indent = lines[ms_start + 1..ms_end]
            .iter()
            .find(|l| !yaml_is_blank_or_comment(l))
            .map(|l| yaml_indent(l).max(2))
            .unwrap_or(2);

        // Preserve existing children, trim trailing blank lines inside block before inserting.
        let mut insert_at = ms_end;
        while insert_at > ms_start + 1 && lines[insert_at - 1].trim().is_empty() {
            insert_at -= 1;
        }
        for l in &lines[ms_start + 1..insert_at] {
            out.push((*l).to_string());
        }
        out.extend(render_hermes_donsetch_lines(child_indent, cmd));
        for l in &lines[insert_at..] {
            out.push((*l).to_string());
        }
        return format!("{}\n", out.join("\n"));
    }

    // No `mcp_servers:` section at all — append cleanly at the bottom.
    let mut res = clean.trim_end().to_string();
    res.push_str("\n\nmcp_servers:\n");
    res.push_str(&render_hermes_donsetch_lines(2, cmd).join("\n"));
    res.push('\n');
    res
}

pub(crate) fn remove_hermes_yaml(existing: &str) -> (String, bool) {
    let clean = strip_bom(existing);
    let lines: Vec<&str> = clean.lines().collect();
    let Some((ms_start, ms_end)) = find_yaml_block(&lines, "mcp_servers") else {
        return (clean.to_string(), false);
    };
    let Some((d_start, d_end, _)) = find_yaml_child_block(&lines, ms_start, ms_end, "donsetch")
    else {
        return (clean.to_string(), false);
    };
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    for l in &lines[..d_start] {
        out.push((*l).to_string());
    }
    for l in &lines[d_end..] {
        out.push((*l).to_string());
    }
    (format!("{}\n", out.join("\n").trim_end()), true)
}

// ── Codex CLI & Desktop TOML editor (comment-preserving, validated) ──────────

fn toml_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str(r#"\""#),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn is_toml_table_header(line: &str) -> Option<&str> {
    let t = line.trim();
    if t.starts_with('[') && !t.starts_with("[[") {
        let end = t.find(']')?;
        let after = t[end + 1..].trim();
        if after.is_empty() || after.starts_with('#') {
            return Some(t[1..end].trim());
        }
    }
    None
}

fn is_codex_donsetch_header(header: &str) -> bool {
    let norm: String = header
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    norm == "mcp_servers.donsetch"
        || norm == "mcp_servers.\"donsetch\""
        || norm == "mcp_servers.'donsetch'"
        || norm.starts_with("mcp_servers.donsetch.")
        || norm.starts_with("mcp_servers.\"donsetch\".")
}

fn validate_toml_syntax(text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Ok(());
    }
    ::config::Config::builder()
        .add_source(::config::File::from_str(text, ::config::FileFormat::Toml))
        .build()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn inspect_codex_toml(text: &str) -> (bool, Option<String>, Option<String>) {
    if let Err(e) = validate_toml_syntax(text) {
        return (false, None, Some(format!("invalid TOML: {e}")));
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut in_donsetch = false;
    let mut found = false;
    let mut command: Option<String> = None;
    let mut disabled = false;
    for l in lines {
        if let Some(hdr) = is_toml_table_header(l) {
            in_donsetch = is_codex_donsetch_header(hdr);
            if in_donsetch {
                found = true;
            }
            continue;
        }
        if in_donsetch {
            let t = l.trim();
            if let Some(rest) = t.strip_prefix("command")
                && let Some(val) = rest.trim_start().strip_prefix('=')
            {
                command = Some(yaml_unquote(val.split('#').next().unwrap_or("")));
            } else if let Some(rest) = t.strip_prefix("enabled")
                && let Some(val) = rest.trim_start().strip_prefix('=')
                && val.trim().starts_with("false")
            {
                disabled = true;
            }
        }
    }
    let warn = disabled.then(|| "present in config.toml with `enabled = false`".to_string());
    (found, command, warn)
}

fn render_codex_block(cmd: &McpCommand) -> String {
    let args = cmd
        .args
        .iter()
        .map(|a| toml_quote(a))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "[mcp_servers.donsetch]\ncommand = {}\nargs = [{}]",
        toml_quote(&cmd.program),
        args
    )
}

pub(crate) fn upsert_codex_toml(existing: &str, cmd: &McpCommand) -> Result<String, String> {
    let clean = strip_bom(existing);
    if !clean.trim().is_empty() {
        validate_toml_syntax(clean).map_err(|e| {
            format!(
                "existing config.toml is not valid TOML ({e}); fix it first or paste `donsetch mcp snippet codex`"
            )
        })?;
    }
    let (without_old, _) = strip_codex_donsetch_tables(clean);
    let block = render_codex_block(cmd);
    let updated = if without_old.trim().is_empty() {
        format!("{block}\n")
    } else {
        format!("{}\n\n{block}\n", without_old.trim_end())
    };
    validate_toml_syntax(&updated)
        .map_err(|e| format!("refused to write invalid Codex TOML: {e}"))?;
    Ok(updated)
}

pub(crate) fn remove_codex_toml(existing: &str) -> Result<(String, bool), String> {
    let clean = strip_bom(existing);
    if !clean.trim().is_empty() {
        validate_toml_syntax(clean)
            .map_err(|e| format!("existing config.toml is not valid TOML ({e})"))?;
    }
    let (without_old, removed) = strip_codex_donsetch_tables(clean);
    if !removed {
        return Ok((clean.to_string(), false));
    }
    let updated = if without_old.trim().is_empty() {
        String::new()
    } else {
        format!("{}\n", without_old.trim_end())
    };
    validate_toml_syntax(&updated)
        .map_err(|e| format!("refused to write invalid Codex TOML: {e}"))?;
    Ok((updated, true))
}

fn strip_codex_donsetch_tables(text: &str) -> (String, bool) {
    let mut out: Vec<&str> = Vec::new();
    let mut skipping = false;
    let mut removed = false;
    for line in text.lines() {
        if let Some(hdr) = is_toml_table_header(line) {
            if is_codex_donsetch_header(hdr) {
                skipping = true;
                removed = true;
                continue;
            }
            skipping = false;
        }
        if !skipping {
            out.push(line);
        }
    }
    (out.join("\n"), removed)
}

// ── File I/O helpers ─────────────────────────────────────────────────────────

fn strip_bom(s: &str) -> &str {
    s.strip_prefix('\u{feff}').unwrap_or(s)
}

fn read_existing_or_empty(path: &Path) -> Result<String, String> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// Atomically write a config file, creating parent directories and preserving
/// restrictive permissions (`0600` on Unix) for sensitive client configs.
pub(crate) fn atomic_write_config(
    path: &Path,
    content: &str,
    sensitive: bool,
) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create directory {}: {e}", parent.display()))?;
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let tmp = path.with_file_name(format!(".{file_name}.donsetch.{}.tmp", std::process::id()));

    #[cfg(unix)]
    let existing_mode = fs::metadata(path).ok().map(|m| {
        use std::os::unix::fs::PermissionsExt;
        m.permissions().mode()
    });

    fs::write(&tmp, content.as_bytes())
        .map_err(|e| format!("cannot write temporary file {}: {e}", tmp.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = existing_mode.unwrap_or(if sensitive { 0o600 } else { 0o644 });
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = sensitive;

    if let Err(err) = fs::rename(&tmp, path) {
        #[cfg(windows)]
        {
            // On Windows, `rename` can fail if the target already exists and
            // is held or needs replacement: fall back to copy + remove tmp.
            if fs::write(path, content.as_bytes()).is_ok() {
                let _ = fs::remove_file(&tmp);
                return Ok(());
            }
        }
        let _ = fs::remove_file(&tmp);
        return Err(format!("cannot update {}: {err}", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_env(os: TargetOs) -> (PathBuf, EnvPaths) {
        let unique = format!(
            "donsetch-mcp-setup-{}-{}",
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
            os,
        };
        (root, env)
    }

    fn sample_cmd(prog: &str) -> McpCommand {
        McpCommand {
            program: prog.to_string(),
            args: vec!["mcp".into(), "--supervised".into()],
        }
    }

    #[test]
    fn hermes_yaml_preserves_comments_other_servers_and_windows_paths() {
        let initial = "# Hermes config\nmodel: claude-sonnet\n\nmcp_servers:\n  github:\n    command: npx\n    args: [\"-y\", \"@modelcontextprotocol/server-github\"]\n\n# Footer comment\ntoolsets: [web]\n";
        let win_cmd = sample_cmd(r"C:\Users\Alice\AppData\Local\donsetch\donsetch.exe");
        let updated = upsert_hermes_yaml(initial, &win_cmd);
        assert!(updated.contains("# Hermes config"));
        assert!(updated.contains("# Footer comment"));
        assert!(updated.contains("github:"));
        assert!(updated.contains("toolsets: [web]"));
        assert!(
            updated
                .contains(r#"command: "C:\\Users\\Alice\\AppData\\Local\\donsetch\\donsetch.exe""#)
        );

        // Idempotent update replaces donsetch cleanly without duplicating.
        let updated2 = upsert_hermes_yaml(&updated, &sample_cmd("/usr/local/bin/donsetch"));
        assert_eq!(updated2.matches("donsetch:").count(), 1);
        assert!(updated2.contains("command: \"/usr/local/bin/donsetch\""));

        let (connected, cmd, warn) = inspect_hermes_yaml(&updated2);
        assert!(connected);
        assert_eq!(cmd.as_deref(), Some("/usr/local/bin/donsetch"));
        assert!(warn.is_none());

        // Remove leaves github and comments intact.
        let (removed_text, removed) = remove_hermes_yaml(&updated2);
        assert!(removed);
        assert!(!removed_text.contains("donsetch:"));
        assert!(removed_text.contains("github:"));
        assert!(removed_text.contains("toolsets: [web]"));
    }

    #[test]
    fn hermes_yaml_handles_empty_inline_map() {
        let initial = "model: default\nmcp_servers: {}\n";
        let updated = upsert_hermes_yaml(initial, &sample_cmd("/bin/donsetch"));
        assert!(!updated.contains("mcp_servers: {}"));
        let (connected, cmd, _) = inspect_hermes_yaml(&updated);
        assert!(connected);
        assert_eq!(cmd.as_deref(), Some("/bin/donsetch"));
    }

    #[test]
    fn codex_toml_preserves_comments_plugins_and_validates_syntax() {
        let initial = "# Codex settings\nmodel = \"gpt-5\"\n\n[mcp_servers.node_repl]\ncommand = \"/usr/bin/node_repl\"\nargs = []\n";
        let win_cmd = sample_cmd(r"C:\Tools\donsetch.exe");
        let updated = upsert_codex_toml(initial, &win_cmd).unwrap();
        assert!(updated.contains("# Codex settings"));
        assert!(updated.contains("[mcp_servers.node_repl]"));
        assert!(updated.contains("[mcp_servers.donsetch]"));
        assert!(updated.contains(r#"command = "C:\\Tools\\donsetch.exe""#));

        let (connected, cmd, warn) = inspect_codex_toml(&updated);
        assert!(connected);
        assert_eq!(cmd.as_deref(), Some(r"C:\Tools\donsetch.exe"));
        assert!(warn.is_none());

        // Updating replaces existing block + subtables cleanly.
        let with_env = format!("{updated}\n[mcp_servers.donsetch.env]\nFOO = \"bar\"\n");
        let updated2 = upsert_codex_toml(&with_env, &sample_cmd("/opt/donsetch")).unwrap();
        assert_eq!(updated2.matches("[mcp_servers.donsetch]").count(), 1);
        assert!(!updated2.contains("FOO = \"bar\""));

        let (after_rm, removed) = remove_codex_toml(&updated2).unwrap();
        assert!(removed);
        assert!(!after_rm.contains("donsetch"));
        assert!(after_rm.contains("[mcp_servers.node_repl]"));
    }

    #[test]
    fn opencode_auto_detects_v1_and_v2_and_parses_jsonc_with_bom() {
        let v1_jsonc = "\u{feff}{\n  // user comment\n  \"mcp\": {\n    \"other\": { \"type\": \"local\", \"command\": [\"npx\", \"other\"], },\n  },\n}\n";
        assert!(!detect_opencode_v2(v1_jsonc));
        let out_v1 = upsert_opencode_json(v1_jsonc, &sample_cmd("/bin/donsetch"), false).unwrap();
        let val_v1: Value = serde_json::from_str(&out_v1).unwrap();
        assert_eq!(val_v1["mcp"]["donsetch"]["type"], "local");
        assert_eq!(val_v1["mcp"]["donsetch"]["command"][0], "/bin/donsetch");
        assert!(val_v1["mcp"]["other"].is_object());

        let v2_json = r#"{"mcp":{"servers":{"bladebro":{"type":"local","command":["bladebro"]}}}}"#;
        assert!(detect_opencode_v2(v2_json));
        let out_v2 = upsert_opencode_json(v2_json, &sample_cmd("/bin/donsetch"), true).unwrap();
        let val_v2: Value = serde_json::from_str(&out_v2).unwrap();
        assert_eq!(val_v2["mcp"]["servers"]["donsetch"]["type"], "local");
        assert!(val_v2["mcp"]["servers"]["bladebro"].is_object());

        let (connected, cmd, _) = inspect_opencode_json(&out_v2);
        assert!(connected);
        assert_eq!(cmd.as_deref(), Some("/bin/donsetch mcp --supervised"));

        let (after_rm, removed) = remove_opencode_json(&out_v2).unwrap();
        assert!(removed);
        assert!(!inspect_opencode_json(&after_rm).0);
    }

    #[test]
    fn oh_my_pi_clears_disabled_servers_and_preserves_other_servers() {
        let initial = r#"{"mcpServers":{"fs":{"command":"npx","args":["fs"]}},"disabledServers":["donsetch","other"]}"#;
        let out = upsert_omp_json(initial, &sample_cmd("/bin/donsetch")).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["mcpServers"]["donsetch"]["enabled"], true);
        assert_eq!(v["mcpServers"]["donsetch"]["timeout"], 300000);
        assert_eq!(v["disabledServers"], json!(["other"]));
        assert!(v["mcpServers"]["fs"].is_object());
    }

    #[test]
    fn windows_msix_claude_desktop_and_verbatim_path_handling() {
        assert_eq!(
            strip_windows_verbatim(Path::new(r"\\?\C:\Users\Me\donsetch.exe")),
            PathBuf::from(r"C:\Users\Me\donsetch.exe")
        );
        assert_eq!(
            strip_windows_verbatim(Path::new(r"\\?\UNC\server\share\donsetch.exe")),
            PathBuf::from(r"\\server\share\donsetch.exe")
        );

        let (root, env) = temp_env(TargetOs::Windows);
        let msix_dir = env
            .local_appdata
            .join("Packages")
            .join("Claude_pzs8sxrjxfjjc")
            .join("LocalCache")
            .join("Roaming")
            .join("Claude");
        fs::create_dir_all(&msix_dir).unwrap();
        let resolved = env.config_path(HarnessId::ClaudeDesktop, Scope::Global);
        assert_eq!(resolved, msix_dir.join("claude_desktop_config.json"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn full_roundtrip_across_every_harness_in_isolated_sandbox() {
        let (root, env) = temp_env(TargetOs::Linux);
        let cmd = sample_cmd("/usr/local/bin/donsetch");
        for id in HarnessId::ALL {
            let outcome = connect(&env, id, Scope::Global, &cmd, false)
                .unwrap_or_else(|e| panic!("connect {id:?} failed: {e}"));
            assert!(!outcome.dry_run);
            let st = inspect_one(&env, id, Scope::Global);
            assert!(st.connected, "{id:?} should report connected after connect");

            let rm = disconnect(&env, id, Scope::Global, false)
                .unwrap_or_else(|e| panic!("disconnect {id:?} failed: {e}"));
            assert_eq!(rm.action, "removed", "{id:?} should remove cleanly");
            let st2 = inspect_one(&env, id, Scope::Global);
            assert!(
                !st2.connected,
                "{id:?} should report disconnected after remove"
            );
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn malformed_existing_config_is_never_clobbered() {
        let (root, env) = temp_env(TargetOs::Linux);
        let p = env.config_path(HarnessId::ClaudeCode, Scope::Global);
        fs::write(&p, "{ broken json !!!").unwrap();
        let err = connect(
            &env,
            HarnessId::ClaudeCode,
            Scope::Global,
            &sample_cmd("/bin/donsetch"),
            false,
        )
        .expect_err("malformed JSON must be refused");
        assert!(err.contains("not valid JSON"), "got: {err}");
        assert_eq!(fs::read_to_string(&p).unwrap(), "{ broken json !!!");
        let _ = fs::remove_dir_all(&root);
    }
}
