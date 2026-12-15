//! Cross-platform AI agent harness registry, detection, and safe
//! format-preserving MCP configuration writers.
//!
//! Supports Linux, macOS, and Windows across every major agentic harness:
//! - Hermes Agent (native plugin `~/.hermes/plugins/donsetch` + `~/.hermes/config.yaml`)
//! - OpenCode (`~/.config/opencode/opencode.json[c]`, v1 & v2 schemas)
//! - Oh My Pi (`~/.omp/agent/mcp.json`)
//! - Pi (`pi install npm:donsetch` / `~/.pi/agent/settings.json`)
//! - Claude Code CLI (`~/.claude.json` / `.mcp.json`)
//! - Claude Desktop App (macOS, Linux, Windows standard & Microsoft Store MSIX)
//! - Codex CLI & Desktop App (`~/.codex/config.toml` / `.codex/config.toml`)
//! - Cursor (`~/.cursor/mcp.json` / `.cursor/mcp.json`)
//! - Generic Project `.mcp.json` (`./.mcp.json`)

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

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
            Self::Hermes => "Hermes Agent (native plugin)",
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
            Self::Hermes => {
                "Nous Research autonomous agent · native plugin (~/.hermes/plugins/donsetch)"
            }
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
            Self::Hermes => "Hermes plugin",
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
            Self::Hermes => {
                "Start a new `hermes` session (or run `/plugins` / `/donsetch status` in chat)."
            }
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_path: Option<PathBuf>,
    pub summary: String,
    pub restart_hint: &'static str,
    pub dry_run: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

/// Detailed differences between an existing `donsetch` entry and the clean entry
/// setup would write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EntryDiff {
    /// Present when the existing entry runs a different program/executable
    /// (or remote URL instead of a local command).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binary_change: Option<(String, String)>,
    /// Human-readable bullets naming every setting, env var, arg, key, or
    /// subtable that will be dropped or changed by replacing the entry.
    pub dropped: Vec<String>,
    /// Formatted representation of the existing `donsetch` entry.
    pub current_entry: String,
    /// Formatted representation of the clean replacement entry.
    pub new_entry: String,
}

/// What connecting a harness will do before any file is touched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlanKind {
    /// No `donsetch` entry exists yet; setup will add it (creating the file if absent).
    Add,
    /// An existing `donsetch` entry differs from what setup would write.
    Replace(EntryDiff),
    /// Existing `donsetch` entry already matches identically — true no-op.
    Unchanged,
}

/// Pre-write inspection plan for connecting one harness.
#[derive(Debug, Clone, Serialize)]
pub struct ConnectPlan {
    pub harness: HarnessId,
    pub slug: &'static str,
    pub name: &'static str,
    pub format: &'static str,
    pub scope: Scope,
    pub config_path: PathBuf,
    pub file_exists: bool,
    /// True when an existing JSON/JSONC file contains `//` or `/*` comments
    /// that JSON pretty-printing will drop (the original is kept in the backup).
    pub has_jsonc_comments: bool,
    pub kind: PlanKind,
    /// Clean entry block that will be written.
    pub new_entry: String,
    /// For Hermes Agent: whether setup replaces Hermes's built-in `web` tools
    /// (`agent.disabled_toolsets: [web]`) or keeps them enabled alongside DonSeTch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hermes_replace_builtin_web: Option<bool>,
    /// Full updated file content (used for `--dry-run` and writing).
    #[serde(skip_serializing)]
    pub full_preview: String,
}

/// Pre-write inspection plan for removing DonSeTch from one harness.
#[derive(Debug, Clone, Serialize)]
pub struct DisconnectPlan {
    pub harness: HarnessId,
    pub slug: &'static str,
    pub name: &'static str,
    pub format: &'static str,
    pub scope: Scope,
    pub config_path: PathBuf,
    pub file_exists: bool,
    pub present: bool,
    pub has_jsonc_comments: bool,
    /// Existing `donsetch` entry that will be removed, when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_entry: Option<String>,
    /// Notable details about the entry being removed (custom env vars, binary, etc.).
    pub notes: Vec<String>,
    /// Full updated file content (used for `--dry-run` and writing).
    #[serde(skip_serializing)]
    pub full_preview: Option<String>,
}

/// Result of attempting a connect operation with replace-guard semantics.
#[derive(Debug, Clone)]
pub enum ConnectResult {
    /// Either a write succeeded, `--dry-run` previewed, or the entry was already identical.
    Applied(ActionOutcome),
    /// Existing entry differed and `replace` was false — file left untouched.
    Conflict(ConnectPlan),
}

/// Tracks config files already backed up during one CLI command or TUI session
/// so each modified file gets at most one original pre-session backup copy
/// (`<name>.donsetch-backup-<YYYYMMDD-HHMMSS>`).
#[derive(Debug, Default, Clone)]
pub struct BackupSession {
    backed_up: HashMap<PathBuf, PathBuf>,
}

impl BackupSession {
    pub fn new() -> Self {
        Self::default()
    }

    /// Return the backup path recorded for `path` in this session, if any.
    pub fn backup_for(&self, path: &Path) -> Option<&PathBuf> {
        self.backed_up.get(path)
    }

    /// Copy `path` to a sibling `<name>.donsetch-backup-<timestamp>` file before
    /// the first write to `path` in this session.
    ///
    /// Returns `Ok(None)` when `path` does not yet exist on disk. Fails loudly
    /// (aborting the write) if `path` exists or is a broken symlink and cannot
    /// be backed up safely.
    pub fn ensure_backup(
        &mut self,
        path: &Path,
        sensitive: bool,
    ) -> Result<Option<PathBuf>, String> {
        if let Some(existing) = self.backed_up.get(path) {
            return Ok(Some(existing.clone()));
        }

        // Distinguish missing file from broken symlink so we never clobber a
        // dangling dotfiles link silently.
        let sym_meta = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(format!(
                    "cannot inspect {} before backup: {e}",
                    path.display()
                ));
            }
        };
        if sym_meta.file_type().is_symlink() && !path.exists() {
            return Err(format!(
                "{}: broken symlink (left untouched)",
                path.display()
            ));
        }

        let bytes = fs::read(path)
            .map_err(|e| format!("cannot read {} to create backup: {e}", path.display()))?;

        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            let orig_mode = fs::metadata(path)
                .map(|m| m.permissions().mode() & 0o777)
                .unwrap_or(if sensitive { 0o600 } else { 0o644 });
            if sensitive { 0o600 } else { orig_mode | 0o200 }
        };
        #[cfg(not(unix))]
        let _ = sensitive;

        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("config");
        let ts = utc_backup_timestamp();

        let mut attempt = 0u32;
        loop {
            let candidate_name = if attempt == 0 {
                format!("{file_name}.donsetch-backup-{ts}")
            } else {
                format!("{file_name}.donsetch-backup-{ts}-{}", attempt + 1)
            };
            let backup_path = path.with_file_name(candidate_name);
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(mode);
            }
            match opts.open(&backup_path) {
                Ok(mut f) => {
                    if let Err(e) = f.write_all(&bytes).and_then(|_| f.flush()) {
                        let _ = fs::remove_file(&backup_path);
                        return Err(format!(
                            "cannot write backup {}: {e} (original left untouched)",
                            backup_path.display()
                        ));
                    }
                    self.backed_up
                        .insert(path.to_path_buf(), backup_path.clone());
                    return Ok(Some(backup_path));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt < 99 => {
                    attempt += 1;
                }
                Err(e) => {
                    return Err(format!(
                        "cannot create backup {}: {e} (original left untouched)",
                        backup_path.display()
                    ));
                }
            }
        }
    }
}

/// Format current UTC wall-clock time as `YYYYMMDD-HHMMSS` without external deps.
fn utc_backup_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let hh = sod / 3600;
    let mm = (sod % 3600) / 60;
    let ss = sod % 60;
    // Howard Hinnant's civil-from-days algorithm (UTC Gregorian calendar).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}{m:02}{d:02}-{hh:02}{mm:02}{ss:02}")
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
    let (connected, configured_command, warning) = inspect_registration(env, id, &config_path);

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

fn inspect_registration(
    env: &EnvPaths,
    id: HarnessId,
    path: &Path,
) -> (bool, Option<String>, Option<String>) {
    if id == HarnessId::Hermes {
        return inspect_hermes_plugin(env, path);
    }
    let Ok(raw) = fs::read_to_string(path) else {
        return (false, None, None);
    };
    let text = strip_bom(&raw);
    if text.trim().is_empty() {
        return (false, None, None);
    }

    match id {
        HarnessId::Hermes => unreachable!(),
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

/// Inspect what connecting `id` would do without modifying any files on disk.
pub fn plan_connect(
    env: &EnvPaths,
    id: HarnessId,
    scope: Scope,
    cmd: &McpCommand,
) -> Result<ConnectPlan, String> {
    let effective_scope = if id.supports_project_scope() {
        scope
    } else {
        Scope::Global
    };
    let config_path = env.config_path(id, effective_scope);
    let file_exists = config_path.exists();

    if id == HarnessId::Pi {
        return plan_connect_pi(&config_path, file_exists, effective_scope);
    }
    if id == HarnessId::Hermes {
        return plan_connect_hermes_plugin(env, &config_path, file_exists, effective_scope, true);
    }

    let existing = read_existing_or_empty(&config_path)?;
    let has_comments = matches!(
        id,
        HarnessId::OpenCode
            | HarnessId::OhMyPi
            | HarnessId::ClaudeCode
            | HarnessId::ClaudeDesktop
            | HarnessId::Cursor
            | HarnessId::McpJson
    ) && jsonc_has_comments(&existing);

    let (kind, new_entry, full_preview) = match id {
        HarnessId::Hermes => unreachable!(),
        HarnessId::Codex => plan_codex_connect(&existing, cmd)?,
        HarnessId::OpenCode => plan_opencode_connect(&existing, cmd)?,
        HarnessId::OhMyPi => plan_omp_connect(&existing, cmd)?,
        HarnessId::ClaudeCode => plan_standard_json_connect(&existing, cmd, true)?,
        HarnessId::ClaudeDesktop | HarnessId::Cursor | HarnessId::McpJson => {
            plan_standard_json_connect(&existing, cmd, false)?
        }
        HarnessId::Pi => unreachable!(),
    };

    Ok(ConnectPlan {
        harness: id,
        slug: id.slug(),
        name: id.display_name(),
        format: id.format_label(),
        scope: effective_scope,
        config_path,
        file_exists,
        has_jsonc_comments: has_comments,
        kind,
        new_entry,
        hermes_replace_builtin_web: None,
        full_preview,
    })
}

/// Inspect connecting Hermes Agent with an explicit choice for whether to replace
/// (`replace_builtin_web = true`) or keep (`false`) Hermes's built-in `web` toolset.
pub fn plan_connect_hermes(
    env: &EnvPaths,
    scope: Scope,
    replace_builtin_web: bool,
) -> Result<ConnectPlan, String> {
    let config_path = env.config_path(HarnessId::Hermes, Scope::Global);
    let file_exists = config_path.exists();
    let _ = scope;
    plan_connect_hermes_plugin(
        env,
        &config_path,
        file_exists,
        Scope::Global,
        replace_builtin_web,
    )
}

/// Inspect what removing DonSeTch from `id` would do without modifying disk.
pub fn plan_disconnect(
    env: &EnvPaths,
    id: HarnessId,
    scope: Scope,
) -> Result<DisconnectPlan, String> {
    let effective_scope = if id.supports_project_scope() {
        scope
    } else {
        Scope::Global
    };
    let config_path = env.config_path(id, effective_scope);
    let file_exists = config_path.exists();

    if id == HarnessId::Hermes {
        return plan_disconnect_hermes_plugin(env, &config_path, file_exists, effective_scope);
    }

    if !file_exists {
        return Ok(DisconnectPlan {
            harness: id,
            slug: id.slug(),
            name: id.display_name(),
            format: id.format_label(),
            scope: effective_scope,
            config_path,
            file_exists: false,
            present: false,
            has_jsonc_comments: false,
            current_entry: None,
            notes: Vec::new(),
            full_preview: None,
        });
    }

    let existing = read_existing_or_empty(&config_path)?;
    if id == HarnessId::Pi {
        return plan_disconnect_pi(&config_path, effective_scope, &existing);
    }

    let has_comments = matches!(
        id,
        HarnessId::OpenCode
            | HarnessId::OhMyPi
            | HarnessId::ClaudeCode
            | HarnessId::ClaudeDesktop
            | HarnessId::Cursor
            | HarnessId::McpJson
    ) && jsonc_has_comments(&existing);

    let (present, current_entry, notes, full_preview) = match id {
        HarnessId::Hermes => unreachable!(),
        HarnessId::Codex => {
            let (updated, removed) = remove_codex_toml(&existing)?;
            if !removed {
                (false, None, Vec::new(), None)
            } else {
                let (raw, entry_notes) = extract_codex_donsetch_summary(&existing);
                (true, raw, entry_notes, Some(updated))
            }
        }
        HarnessId::OpenCode => {
            let root = parse_json_object(&existing, &config_path)?;
            let existing_val = root
                .get("mcp")
                .and_then(Value::as_object)
                .and_then(|m| {
                    m.get("servers")
                        .and_then(Value::as_object)
                        .and_then(|s| s.get("donsetch"))
                        .or_else(|| m.get("donsetch"))
                })
                .cloned();
            let (updated, removed) = remove_opencode_json(&existing)?;
            if !removed {
                (false, None, Vec::new(), None)
            } else {
                let raw = existing_val
                    .as_ref()
                    .and_then(|v| serde_json::to_string_pretty(v).ok());
                let entry_notes = existing_val
                    .as_ref()
                    .map(|v| summarize_entry_customizations(v, true))
                    .unwrap_or_default();
                (true, raw, entry_notes, Some(updated))
            }
        }
        HarnessId::OhMyPi
        | HarnessId::ClaudeCode
        | HarnessId::ClaudeDesktop
        | HarnessId::Cursor
        | HarnessId::McpJson => {
            let root = parse_json_object(&existing, &config_path)?;
            let existing_val = root
                .get("mcpServers")
                .and_then(Value::as_object)
                .and_then(|s| s.get("donsetch"))
                .cloned();
            let (updated, removed) = remove_standard_mcp_json(&existing)?;
            if !removed {
                (false, None, Vec::new(), None)
            } else {
                let raw = existing_val
                    .as_ref()
                    .and_then(|v| serde_json::to_string_pretty(v).ok());
                let entry_notes = existing_val
                    .as_ref()
                    .map(|v| summarize_entry_customizations(v, false))
                    .unwrap_or_default();
                (true, raw, entry_notes, Some(updated))
            }
        }
        HarnessId::Pi => unreachable!(),
    };

    Ok(DisconnectPlan {
        harness: id,
        slug: id.slug(),
        name: id.display_name(),
        format: id.format_label(),
        scope: effective_scope,
        config_path,
        file_exists: true,
        present,
        has_jsonc_comments: has_comments,
        current_entry,
        notes,
        full_preview,
    })
}

/// Connect (install or update) DonSeTch in the chosen harness config with
/// replace-guard and session backup support.
///
/// - Identical existing entry -> `ConnectResult::Applied` with `action: "unchanged"`
///   (no backup, no write).
/// - Differing existing entry when `!replace && !dry_run` -> `ConnectResult::Conflict(plan)`
///   (file left untouched, no backup, no write).
/// - New entry, or differing entry with `replace: true` -> backs up existing file
///   (once per session) and writes atomically.
pub fn connect_with_options(
    env: &EnvPaths,
    id: HarnessId,
    scope: Scope,
    cmd: &McpCommand,
    dry_run: bool,
    replace: bool,
    backups: &mut BackupSession,
) -> Result<ConnectResult, String> {
    connect_with_hermes_mode(env, id, scope, cmd, dry_run, replace, true, backups)
}

/// Like [`connect_with_options`], with an explicit choice for whether Hermes
/// setup replaces (`replace_hermes_builtin_web = true`) or keeps (`false`)
/// Hermes's built-in `web` toolset.
#[allow(clippy::too_many_arguments)]
pub fn connect_with_hermes_mode(
    env: &EnvPaths,
    id: HarnessId,
    scope: Scope,
    cmd: &McpCommand,
    dry_run: bool,
    replace: bool,
    replace_hermes_builtin_web: bool,
    backups: &mut BackupSession,
) -> Result<ConnectResult, String> {
    let plan = if id == HarnessId::Hermes {
        plan_connect_hermes(env, scope, replace_hermes_builtin_web)?
    } else {
        plan_connect(env, id, scope, cmd)?
    };

    if matches!(plan.kind, PlanKind::Unchanged) {
        return Ok(ConnectResult::Applied(ActionOutcome {
            harness: id,
            action: "unchanged",
            config_path: plan.config_path.clone(),
            backup_path: None,
            summary: format!(
                "{} is already up to date ({}) — no changes written",
                id.display_name(),
                plan.config_path.display()
            ),
            restart_hint: id.restart_hint(),
            dry_run,
            preview: None,
        }));
    }

    if dry_run {
        let action_word = match &plan.kind {
            PlanKind::Add => "add",
            PlanKind::Replace(_) => "replace",
            PlanKind::Unchanged => "keep",
        };
        return Ok(ConnectResult::Applied(ActionOutcome {
            harness: id,
            action: "preview",
            config_path: plan.config_path,
            backup_path: None,
            summary: format!(
                "Dry run — would {action_word} DonSeTch in {} (no files written)",
                id.display_name()
            ),
            restart_hint: id.restart_hint(),
            dry_run: true,
            preview: Some(plan.full_preview),
        }));
    }

    if matches!(plan.kind, PlanKind::Replace(_)) && !replace {
        return Ok(ConnectResult::Conflict(plan));
    }

    apply_connect_plan(env, &plan, backups).map(ConnectResult::Applied)
}

/// Apply an already-inspected [`ConnectPlan`] (used after TUI confirmation or
/// when `--replace` is granted). Always backs up an existing file first.
pub fn apply_connect_plan(
    env: &EnvPaths,
    plan: &ConnectPlan,
    backups: &mut BackupSession,
) -> Result<ActionOutcome, String> {
    if matches!(plan.kind, PlanKind::Unchanged) {
        return Ok(ActionOutcome {
            harness: plan.harness,
            action: "unchanged",
            config_path: plan.config_path.clone(),
            backup_path: None,
            summary: format!(
                "{} is already up to date ({}) — no changes written",
                plan.name,
                plan.config_path.display()
            ),
            restart_hint: plan.harness.restart_hint(),
            dry_run: false,
            preview: None,
        });
    }

    if plan.harness == HarnessId::Pi {
        return apply_connect_pi(env, plan, backups);
    }
    if plan.harness == HarnessId::Hermes {
        return apply_connect_hermes_plugin(env, plan, backups);
    }

    let sensitive = matches!(plan.harness, HarnessId::ClaudeCode | HarnessId::Codex);
    let backup_path = backups.ensure_backup(&plan.config_path, sensitive)?;
    atomic_write_config(&plan.config_path, &plan.full_preview, sensitive)?;

    let action = match plan.kind {
        PlanKind::Replace(_) => "replaced",
        PlanKind::Add if plan.file_exists => "updated",
        PlanKind::Add => "connected",
        PlanKind::Unchanged => "unchanged",
    };
    Ok(ActionOutcome {
        harness: plan.harness,
        action,
        config_path: plan.config_path.clone(),
        backup_path,
        summary: format!("Configured {} at {}", plan.name, plan.config_path.display()),
        restart_hint: plan.harness.restart_hint(),
        dry_run: false,
        preview: None,
    })
}

/// Connect (install or update) DonSeTch in the chosen harness config.
/// Refuses to overwrite a differing existing entry unless `replace` is requested
/// via [`connect_with_options`].
pub fn connect(
    env: &EnvPaths,
    id: HarnessId,
    scope: Scope,
    cmd: &McpCommand,
    dry_run: bool,
) -> Result<ActionOutcome, String> {
    let mut backups = BackupSession::new();
    match connect_with_options(env, id, scope, cmd, dry_run, false, &mut backups)? {
        ConnectResult::Applied(out) => Ok(out),
        ConnectResult::Conflict(plan) => Err(format!(
            "{} already has a different `donsetch` entry at {}; pass --replace to overwrite",
            plan.name,
            plan.config_path.display()
        )),
    }
}

/// Remove DonSeTch from the chosen harness config with session backup support.
pub fn disconnect_with_options(
    env: &EnvPaths,
    id: HarnessId,
    scope: Scope,
    dry_run: bool,
    backups: &mut BackupSession,
) -> Result<ActionOutcome, String> {
    let plan = plan_disconnect(env, id, scope)?;
    if !plan.present {
        let summary = if !plan.file_exists {
            format!(
                "{} has no config file at {}",
                id.display_name(),
                plan.config_path.display()
            )
        } else {
            format!("DonSeTch was not registered in {}", id.display_name())
        };
        return Ok(ActionOutcome {
            harness: id,
            action: "unchanged",
            config_path: plan.config_path,
            backup_path: None,
            summary,
            restart_hint: id.restart_hint(),
            dry_run,
            preview: None,
        });
    }

    if dry_run {
        return Ok(ActionOutcome {
            harness: id,
            action: "preview-remove",
            config_path: plan.config_path,
            backup_path: None,
            summary: format!("Dry run — would remove DonSeTch from {}", id.display_name()),
            restart_hint: id.restart_hint(),
            dry_run: true,
            preview: plan.full_preview,
        });
    }

    apply_disconnect_plan(&plan, backups)
}

/// Apply an already-inspected [`DisconnectPlan`]. Always backs up the existing file first.
pub fn apply_disconnect_plan(
    plan: &DisconnectPlan,
    backups: &mut BackupSession,
) -> Result<ActionOutcome, String> {
    if !plan.present {
        return Ok(ActionOutcome {
            harness: plan.harness,
            action: "unchanged",
            config_path: plan.config_path.clone(),
            backup_path: None,
            summary: format!("DonSeTch was not registered in {}", plan.name),
            restart_hint: plan.harness.restart_hint(),
            dry_run: false,
            preview: None,
        });
    }

    if plan.harness == HarnessId::Pi {
        return apply_disconnect_pi(plan, backups);
    }
    if plan.harness == HarnessId::Hermes {
        return apply_disconnect_hermes_plugin(plan, backups);
    }

    let updated = plan
        .full_preview
        .as_deref()
        .ok_or_else(|| format!("missing removal preview for {}", plan.name))?;
    let sensitive = matches!(plan.harness, HarnessId::ClaudeCode | HarnessId::Codex);
    let backup_path = backups.ensure_backup(&plan.config_path, sensitive)?;
    atomic_write_config(&plan.config_path, updated, sensitive)?;
    Ok(ActionOutcome {
        harness: plan.harness,
        action: "removed",
        config_path: plan.config_path.clone(),
        backup_path,
        summary: format!(
            "Removed DonSeTch from {} ({})",
            plan.name,
            plan.config_path.display()
        ),
        restart_hint: plan.harness.restart_hint(),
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
    let mut backups = BackupSession::new();
    disconnect_with_options(env, id, scope, dry_run, &mut backups)
}

/// Generate a clean manual copy-paste snippet for a harness.
pub fn manual_snippet(id: HarnessId, cmd: &McpCommand, existing_hint: Option<&str>) -> String {
    match id {
        HarnessId::Hermes => format!(
            "# Recommended — install the native Hermes plugin (bounded plugin-synced updates, native tools, web provider & starter skill):\nhermes plugins install {HERMES_PLUGIN_INSTALL_SPEC}\n\n# Or manual MCP fallback in ~/.hermes/config.yaml:\nmcp_servers:\n  donsetch:\n    command: {}\n    args: [{}]",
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

fn plan_connect_pi(
    settings_path: &Path,
    file_exists: bool,
    scope: Scope,
) -> Result<ConnectPlan, String> {
    let existing = read_existing_or_empty(settings_path)?;
    let has_comments = jsonc_has_comments(&existing);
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

    let matching: Vec<Value> = arr
        .iter()
        .filter(|v| is_pi_donsetch_entry(v))
        .cloned()
        .collect();
    let desired = json!("npm:donsetch");
    let kind = if matching.is_empty() {
        arr.push(desired.clone());
        PlanKind::Add
    } else if matching.len() == 1 && matching[0] == desired {
        PlanKind::Unchanged
    } else {
        let mut dropped = Vec::new();
        for m in &matching {
            if let Value::String(s) = m {
                dropped.push(format!("package specifier: {s} -> npm:donsetch"));
            } else if let Value::Object(obj) = m {
                let extra: Vec<String> = obj
                    .keys()
                    .filter(|k| k.as_str() != "source" && k.as_str() != "package")
                    .cloned()
                    .collect();
                if extra.is_empty() {
                    dropped.push("object package entry replaced with \"npm:donsetch\"".into());
                } else {
                    dropped.push(format!("dropped package options: {}", extra.join(", ")));
                }
            }
        }
        let current_entry = if matching.len() == 1 {
            serde_json::to_string_pretty(&matching[0]).unwrap_or_default()
        } else {
            serde_json::to_string_pretty(&Value::Array(matching)).unwrap_or_default()
        };
        arr.retain(|v| !is_pi_donsetch_entry(v));
        arr.push(desired.clone());
        PlanKind::Replace(EntryDiff {
            binary_change: None,
            dropped,
            current_entry,
            new_entry: "\"npm:donsetch\"".to_string(),
        })
    };

    let full_preview = format_pretty_json(Value::Object(root))?;
    Ok(ConnectPlan {
        harness: HarnessId::Pi,
        slug: HarnessId::Pi.slug(),
        name: HarnessId::Pi.display_name(),
        format: HarnessId::Pi.format_label(),
        scope,
        config_path: settings_path.to_path_buf(),
        file_exists,
        has_jsonc_comments: has_comments,
        kind,
        new_entry: "\"npm:donsetch\"  (or `pi install npm:donsetch`)".to_string(),
        hermes_replace_builtin_web: None,
        full_preview,
    })
}

fn apply_connect_pi(
    env: &EnvPaths,
    plan: &ConnectPlan,
    backups: &mut BackupSession,
) -> Result<ActionOutcome, String> {
    let settings_path = &plan.config_path;
    let backup_path = backups.ensure_backup(settings_path, false)?;

    // Only invoke the global `pi` CLI when targeting the user's real home dir
    // (isolated temp EnvPaths in tests edit `settings.json` directly) and when
    // adding fresh (replacing a customized entry edits settings.json directly).
    let real_pi_dir = EnvPaths::detect().pi_agent_dir;
    if matches!(plan.kind, PlanKind::Add)
        && env.pi_agent_dir == real_pi_dir
        && command_on_path("pi")
    {
        let output = Command::new("pi")
            .args(["install", "npm:donsetch"])
            .output();
        if let Ok(out) = output
            && out.status.success()
        {
            return Ok(ActionOutcome {
                harness: HarnessId::Pi,
                action: "connected",
                config_path: settings_path.clone(),
                backup_path,
                summary: "Installed native Pi extension via `pi install npm:donsetch`".to_string(),
                restart_hint: HarnessId::Pi.restart_hint(),
                dry_run: false,
                preview: None,
            });
        }
    }

    atomic_write_config(settings_path, &plan.full_preview, false)?;
    let action = match plan.kind {
        PlanKind::Replace(_) => "replaced",
        PlanKind::Add if plan.file_exists => "updated",
        _ => "connected",
    };
    Ok(ActionOutcome {
        harness: HarnessId::Pi,
        action,
        config_path: settings_path.clone(),
        backup_path,
        summary: format!("Registered `npm:donsetch` in {}", settings_path.display()),
        restart_hint: HarnessId::Pi.restart_hint(),
        dry_run: false,
        preview: None,
    })
}

fn plan_disconnect_pi(
    settings_path: &Path,
    scope: Scope,
    existing: &str,
) -> Result<DisconnectPlan, String> {
    let has_comments = jsonc_has_comments(existing);
    let mut root = parse_json_object(existing, settings_path)?;
    let mut removed_entries: Vec<Value> = Vec::new();
    if let Some(arr) = root.get_mut("packages").and_then(Value::as_array_mut) {
        let mut kept = Vec::with_capacity(arr.len());
        for v in arr.drain(..) {
            if is_pi_donsetch_entry(&v) {
                removed_entries.push(v);
            } else {
                kept.push(v);
            }
        }
        *arr = kept;
    }
    if removed_entries.is_empty() {
        return Ok(DisconnectPlan {
            harness: HarnessId::Pi,
            slug: HarnessId::Pi.slug(),
            name: HarnessId::Pi.display_name(),
            format: HarnessId::Pi.format_label(),
            scope,
            config_path: settings_path.to_path_buf(),
            file_exists: true,
            present: false,
            has_jsonc_comments: has_comments,
            current_entry: None,
            notes: Vec::new(),
            full_preview: None,
        });
    }
    let current_entry = if removed_entries.len() == 1 {
        serde_json::to_string_pretty(&removed_entries[0]).ok()
    } else {
        serde_json::to_string_pretty(&Value::Array(removed_entries)).ok()
    };
    let updated = format_pretty_json(Value::Object(root))?;
    Ok(DisconnectPlan {
        harness: HarnessId::Pi,
        slug: HarnessId::Pi.slug(),
        name: HarnessId::Pi.display_name(),
        format: HarnessId::Pi.format_label(),
        scope,
        config_path: settings_path.to_path_buf(),
        file_exists: true,
        present: true,
        has_jsonc_comments: has_comments,
        current_entry,
        notes: Vec::new(),
        full_preview: Some(updated),
    })
}

fn apply_disconnect_pi(
    plan: &DisconnectPlan,
    backups: &mut BackupSession,
) -> Result<ActionOutcome, String> {
    let settings_path = &plan.config_path;
    let backup_path = backups.ensure_backup(settings_path, false)?;

    let real_pi_dir = EnvPaths::detect().pi_agent_dir;
    if settings_path.parent() == Some(real_pi_dir.as_path()) && command_on_path("pi") {
        let output = Command::new("pi").args(["remove", "npm:donsetch"]).output();
        if let Ok(out) = output
            && out.status.success()
        {
            return Ok(ActionOutcome {
                harness: HarnessId::Pi,
                action: "removed",
                config_path: settings_path.clone(),
                backup_path,
                summary: "Removed native Pi extension via `pi remove npm:donsetch`".to_string(),
                restart_hint: HarnessId::Pi.restart_hint(),
                dry_run: false,
                preview: None,
            });
        }
    }

    let updated = plan
        .full_preview
        .as_deref()
        .ok_or_else(|| "missing removal preview for Pi".to_string())?;
    atomic_write_config(settings_path, updated, false)?;
    Ok(ActionOutcome {
        harness: HarnessId::Pi,
        action: "removed",
        config_path: settings_path.clone(),
        backup_path,
        summary: format!("Removed `npm:donsetch` from {}", settings_path.display()),
        restart_hint: HarnessId::Pi.restart_hint(),
        dry_run: false,
        preview: None,
    })
}

// ── Per-format planning & entry diff helpers ─────────────────────────────────

fn json_entries_equivalent(existing: &Value, desired: &Value) -> bool {
    if existing == desired {
        return true;
    }
    // Treat an empty `"env": {}` or `"environment": {}` object (as written by
    // `claude mcp add`) as equivalent to omitting it when every other field matches.
    if let (Value::Object(ex), Value::Object(des)) = (existing, desired) {
        let mut normalized = ex.clone();
        for env_key in ["env", "environment"] {
            if !des.contains_key(env_key)
                && normalized
                    .get(env_key)
                    .and_then(Value::as_object)
                    .is_some_and(Map::is_empty)
            {
                normalized.remove(env_key);
            }
        }
        return normalized == *des;
    }
    false
}

fn short_json_value(v: &Value) -> String {
    let raw = serde_json::to_string(v).unwrap_or_else(|_| "...".into());
    if raw.len() > 72 {
        let mut cut = 69;
        while cut > 0 && !raw.is_char_boundary(cut) {
            cut -= 1;
        }
        format!("{}...", &raw[..cut])
    } else {
        raw
    }
}

fn extract_prog_and_args(entry: &Value, opencode_array_cmd: bool) -> (Option<String>, Vec<String>) {
    if opencode_array_cmd {
        if let Some(arr) = entry.get("command").and_then(Value::as_array) {
            let strs: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect();
            if let Some((first, rest)) = strs.split_first() {
                return (Some(first.clone()), rest.to_vec());
            }
        }
        return (None, Vec::new());
    }
    let prog = entry
        .get("command")
        .and_then(Value::as_str)
        .map(String::from);
    let args = entry
        .get("args")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    (prog, args)
}

fn diff_json_entries(existing: &Value, desired: &Value, opencode_array_cmd: bool) -> EntryDiff {
    let (old_prog, old_args) = extract_prog_and_args(existing, opencode_array_cmd);
    let (new_prog, new_args) = extract_prog_and_args(desired, opencode_array_cmd);

    let mut binary_change = None;
    if let (Some(op), Some(np)) = (&old_prog, &new_prog) {
        if op != np {
            binary_change = Some((op.clone(), np.clone()));
        }
    } else if let (Some(url), Some(np)) = (
        existing.get("url").and_then(Value::as_str),
        new_prog.as_ref(),
    ) {
        binary_change = Some((format!("url:{url}"), np.clone()));
    }

    let mut dropped = Vec::new();
    if old_args != new_args {
        dropped.push(format!("args: {old_args:?} -> {new_args:?}"));
    }

    if let (Value::Object(ex), Value::Object(des)) = (existing, desired) {
        for env_key in ["env", "environment"] {
            if let Some(ev) = ex.get(env_key) {
                if let Some(obj) = ev.as_object() {
                    if !obj.is_empty() {
                        let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
                        keys.sort_unstable();
                        dropped.push(format!("{env_key}: {}", keys.join(", ")));
                    }
                } else {
                    dropped.push(format!("{env_key}: {}", short_json_value(ev)));
                }
            }
        }

        let mut other_keys: Vec<&String> = ex.keys().collect();
        other_keys.sort();
        for k in other_keys {
            if matches!(k.as_str(), "command" | "args" | "env" | "environment") {
                continue;
            }
            let old_v = &ex[k];
            match des.get(k) {
                None => dropped.push(format!("dropped key: {k} ({})", short_json_value(old_v))),
                Some(new_v) if new_v != old_v => dropped.push(format!(
                    "{k}: {} -> {}",
                    short_json_value(old_v),
                    short_json_value(new_v)
                )),
                _ => {}
            }
        }

        if dropped.is_empty() && binary_change.is_none() {
            let mut added_keys: Vec<&String> = des.keys().collect();
            added_keys.sort();
            for k in added_keys {
                if !ex.contains_key(k) {
                    dropped.push(format!("adds key: {k} ({})", short_json_value(&des[k])));
                }
            }
        }
    }

    EntryDiff {
        binary_change,
        dropped,
        current_entry: serde_json::to_string_pretty(existing).unwrap_or_default(),
        new_entry: serde_json::to_string_pretty(desired).unwrap_or_default(),
    }
}

fn summarize_entry_customizations(existing: &Value, opencode_array_cmd: bool) -> Vec<String> {
    let mut notes = Vec::new();
    let (prog, _) = extract_prog_and_args(existing, opencode_array_cmd);
    if let Some(p) = prog {
        notes.push(format!("command: {p}"));
    } else if let Some(u) = existing.get("url").and_then(Value::as_str) {
        notes.push(format!("url: {u}"));
    }
    if let Some(obj) = existing.as_object() {
        for env_key in ["env", "environment"] {
            if let Some(env_obj) = obj.get(env_key).and_then(Value::as_object)
                && !env_obj.is_empty()
            {
                let mut keys: Vec<&str> = env_obj.keys().map(String::as_str).collect();
                keys.sort_unstable();
                notes.push(format!("{env_key}: {}", keys.join(", ")));
            }
        }
    }
    notes
}

fn plan_standard_json_connect(
    existing: &str,
    cmd: &McpCommand,
    include_stdio_type: bool,
) -> Result<(PlanKind, String, String), String> {
    let root = parse_json_object(existing, Path::new("mcp config"))?;
    let mut desired_map = Map::new();
    if include_stdio_type {
        desired_map.insert("type".to_string(), json!("stdio"));
    }
    desired_map.insert("command".to_string(), json!(cmd.program));
    desired_map.insert("args".to_string(), json!(cmd.args));
    let desired = Value::Object(desired_map);
    let new_entry = serde_json::to_string_pretty(&desired).unwrap_or_default();

    let existing_entry = root
        .get("mcpServers")
        .and_then(Value::as_object)
        .and_then(|s| s.get("donsetch"));

    let kind = match existing_entry {
        None => PlanKind::Add,
        Some(old) if json_entries_equivalent(old, &desired) => PlanKind::Unchanged,
        Some(old) => PlanKind::Replace(diff_json_entries(old, &desired, false)),
    };

    let full_preview = if matches!(kind, PlanKind::Unchanged) {
        existing.to_string()
    } else {
        upsert_standard_mcp_json(existing, cmd, include_stdio_type)?
    };
    Ok((kind, new_entry, full_preview))
}

fn plan_omp_connect(
    existing: &str,
    cmd: &McpCommand,
) -> Result<(PlanKind, String, String), String> {
    let root = parse_json_object(existing, Path::new("mcp.json"))?;
    let desired = json!({
        "command": cmd.program,
        "args": cmd.args,
        "enabled": true,
        "timeout": 300000
    });
    let new_entry = serde_json::to_string_pretty(&desired).unwrap_or_default();
    let existing_entry = root
        .get("mcpServers")
        .and_then(Value::as_object)
        .and_then(|s| s.get("donsetch"));
    let is_disabled = root
        .get("disabledServers")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("donsetch")));

    let kind = match existing_entry {
        None => PlanKind::Add,
        Some(old) if json_entries_equivalent(old, &desired) && !is_disabled => PlanKind::Unchanged,
        Some(old) => {
            let mut diff = diff_json_entries(old, &desired, false);
            if is_disabled {
                diff.dropped
                    .push("re-enable: removes \"donsetch\" from disabledServers".to_string());
            }
            PlanKind::Replace(diff)
        }
    };

    let full_preview = if matches!(kind, PlanKind::Unchanged) {
        existing.to_string()
    } else {
        upsert_omp_json(existing, cmd)?
    };
    Ok((kind, new_entry, full_preview))
}

fn plan_opencode_connect(
    existing: &str,
    cmd: &McpCommand,
) -> Result<(PlanKind, String, String), String> {
    let root = parse_json_object(existing, Path::new("opencode.json"))?;
    let use_v2 = detect_opencode_v2(existing);
    let desired = json!({
        "type": "local",
        "command": cmd.full_argv()
    });
    let new_entry = serde_json::to_string_pretty(&desired).unwrap_or_default();

    let v2_entry = root
        .get("mcp")
        .and_then(Value::as_object)
        .and_then(|m| m.get("servers"))
        .and_then(Value::as_object)
        .and_then(|s| s.get("donsetch"));
    let v1_entry = root
        .get("mcp")
        .and_then(Value::as_object)
        .and_then(|m| m.get("donsetch"))
        .filter(|v| v.is_object());
    let existing_entry = if use_v2 {
        v2_entry.or(v1_entry)
    } else {
        v1_entry.or(v2_entry)
    };

    let kind = match existing_entry {
        None => PlanKind::Add,
        Some(old) if json_entries_equivalent(old, &desired) => PlanKind::Unchanged,
        Some(old) => PlanKind::Replace(diff_json_entries(old, &desired, true)),
    };

    let full_preview = if matches!(kind, PlanKind::Unchanged) {
        existing.to_string()
    } else {
        upsert_opencode_json(existing, cmd, use_v2)?
    };
    Ok((kind, new_entry, full_preview))
}

/// Detect whether raw JSONC text contains `//` or `/*` comments outside strings.
pub(crate) fn jsonc_has_comments(input: &str) -> bool {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut in_str = false;
    let mut esc = false;
    while i < bytes.len() {
        if in_str {
            if esc {
                esc = false;
            } else if bytes[i] == b'\\' {
                esc = true;
            } else if bytes[i] == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'"' {
            in_str = true;
            i += 1;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && (bytes[i + 1] == b'/' || bytes[i + 1] == b'*')
        {
            return true;
        }
        i += 1;
    }
    false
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
            "{}: existing file is not valid JSON ({e}); fix it first or paste the manual snippet (`donsetch setup snippet`)",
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
    let mut direct_child_indent: Option<usize> = None;
    let plain_prefix = format!("{child_key}:");
    let dq_prefix = format!("\"{child_key}\":");
    let sq_prefix = format!("'{child_key}':");
    while i < parent_end {
        let l = lines[i];
        if yaml_is_blank_or_comment(l) {
            i += 1;
            continue;
        }
        let ind = yaml_indent(l);
        if ind == 0 {
            break;
        }
        let expected_ind = *direct_child_indent.get_or_insert(ind);
        if ind == expected_ind {
            let t = l.trim_start();
            let rest = t
                .strip_prefix(&plain_prefix)
                .or_else(|| t.strip_prefix(&dq_prefix))
                .or_else(|| t.strip_prefix(&sq_prefix));
            let matched = rest.is_some_and(|r| {
                r.is_empty() || r.starts_with(' ') || r.starts_with('\t') || r.starts_with('#')
            });
            if matched {
                let mut end = i + 1;
                while end < parent_end {
                    let nl = lines[end];
                    if !yaml_is_blank_or_comment(nl) {
                        let nl_ind = yaml_indent(nl);
                        let nl_t = nl.trim_start();
                        let same_ind_seq =
                            nl_ind == ind && (nl_t == "-" || nl_t.starts_with("- "));
                        if nl_ind < ind || (nl_ind == ind && !same_ind_seq) {
                            break;
                        }
                    }
                    end += 1;
                }
                // Do not swallow trailing blank lines or comments at sibling/top-level
                // indentation that belong to the next server or top-level section.
                while end > i + 1 {
                    let prev = lines[end - 1];
                    if prev.trim().is_empty()
                        || (prev.trim_start().starts_with('#') && yaml_indent(prev) <= ind)
                    {
                        end -= 1;
                    } else {
                        break;
                    }
                }
                return Some((i, end, ind));
            }
        }
        i += 1;
    }
    None
}

#[derive(Debug, Default)]
struct ParsedHermesEntry {
    command: Option<String>,
    args: Option<Vec<String>>,
    env_keys: Vec<String>,
    other_keys: Vec<(String, String)>,
    has_inner_comments: bool,
}

fn split_yaml_inline_comment(raw: &str) -> (&str, &str) {
    let bytes = raw.as_bytes();
    let mut quote: Option<u8> = None;
    let mut esc = false;
    for i in 0..bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if esc {
                esc = false;
            } else if q == b'"' && b == b'\\' {
                esc = true;
            } else if b == q {
                quote = None;
            }
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            return (raw[..i].trim_end(), raw[i..].trim_end());
        }
    }
    (raw.trim(), "")
}

fn parse_yaml_inline_list(raw: &str) -> Option<Vec<String>> {
    let (value_part, _) = split_yaml_inline_comment(raw);
    let t = value_part.trim();
    let inner = t.strip_prefix('[')?.strip_suffix(']')?.trim();
    if inner.is_empty() {
        return Some(Vec::new());
    }
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut esc = false;
    for ch in inner.chars() {
        if let Some(q) = quote {
            cur.push(ch);
            if esc {
                esc = false;
            } else if q == '"' && ch == '\\' {
                esc = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            cur.push(ch);
        } else if ch == ',' {
            let tok = cur.trim();
            if !tok.is_empty() {
                items.push(yaml_unquote(tok));
            }
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    let tok = cur.trim();
    if !tok.is_empty() {
        items.push(yaml_unquote(tok));
    }
    Some(items)
}

fn strip_yaml_inline_comment(raw: &str) -> &str {
    split_yaml_inline_comment(raw).0
}

fn parse_hermes_entry_lines(block_lines: &[&str], block_indent: usize) -> ParsedHermesEntry {
    let mut parsed = ParsedHermesEntry::default();
    let mut i = 1usize; // skip `donsetch:` header
    let mut child_indent: Option<usize> = None;

    while i < block_lines.len() {
        let l = block_lines[i];
        let trimmed = l.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        if trimmed.starts_with('#') {
            parsed.has_inner_comments = true;
            i += 1;
            continue;
        }
        let ind = yaml_indent(l);
        let key_ind = *child_indent.get_or_insert(ind);
        if ind > key_ind {
            i += 1;
            continue;
        }
        let Some((raw_k, raw_v)) = trimmed.split_once(':') else {
            i += 1;
            continue;
        };
        let key = yaml_unquote(raw_k);
        let val_no_comment = strip_yaml_inline_comment(raw_v);
        if raw_v.len() != val_no_comment.len() && raw_v.contains('#') {
            parsed.has_inner_comments = true;
        }
        match key.as_str() {
            "command" => {
                parsed.command = Some(yaml_unquote(val_no_comment));
                i += 1;
            }
            "args" => {
                if let Some(list) = parse_yaml_inline_list(val_no_comment) {
                    parsed.args = Some(list);
                    i += 1;
                } else {
                    let mut items = Vec::new();
                    let mut j = i + 1;
                    while j < block_lines.len() {
                        let nl = block_lines[j];
                        let nt = nl.trim();
                        if nt.is_empty() {
                            j += 1;
                            continue;
                        }
                        if nt.starts_with('#') {
                            parsed.has_inner_comments = true;
                            j += 1;
                            continue;
                        }
                        if yaml_indent(nl) <= ind && !nt.starts_with('-') {
                            break;
                        }
                        if let Some(item) = nt.strip_prefix('-') {
                            items.push(yaml_unquote(strip_yaml_inline_comment(item)));
                        } else if yaml_indent(nl) <= ind {
                            break;
                        }
                        j += 1;
                    }
                    parsed.args = Some(items);
                    i = j;
                }
            }
            "env" => {
                if val_no_comment.starts_with('{') && val_no_comment.ends_with('}') {
                    let inner = val_no_comment[1..val_no_comment.len() - 1].trim();
                    for pair in inner.split(',') {
                        if let Some((ek, _)) = pair.split_once(':') {
                            let k = yaml_unquote(ek);
                            if !k.is_empty() {
                                parsed.env_keys.push(k);
                            }
                        }
                    }
                    i += 1;
                } else {
                    let mut j = i + 1;
                    while j < block_lines.len() {
                        let nl = block_lines[j];
                        let nt = nl.trim();
                        if nt.is_empty() {
                            j += 1;
                            continue;
                        }
                        if nt.starts_with('#') {
                            parsed.has_inner_comments = true;
                            j += 1;
                            continue;
                        }
                        if yaml_indent(nl) <= ind {
                            break;
                        }
                        if let Some((ek, _)) = nt.split_once(':') {
                            let k = yaml_unquote(ek);
                            if !k.is_empty() {
                                parsed.env_keys.push(k);
                            }
                        }
                        j += 1;
                    }
                    i = j;
                }
            }
            other => {
                let mut j = i + 1;
                let mut sub_count = 0usize;
                while j < block_lines.len() {
                    let nl = block_lines[j];
                    let nt = nl.trim();
                    if nt.is_empty() {
                        j += 1;
                        continue;
                    }
                    if nt.starts_with('#') {
                        parsed.has_inner_comments = true;
                        j += 1;
                        continue;
                    }
                    if yaml_indent(nl) <= ind {
                        break;
                    }
                    sub_count += 1;
                    j += 1;
                }
                let val_desc = if !val_no_comment.is_empty() {
                    val_no_comment.to_string()
                } else if sub_count > 0 {
                    format!("{sub_count} nested line(s)")
                } else {
                    "block".to_string()
                };
                parsed.other_keys.push((other.to_string(), val_desc));
                i = j;
            }
        }
    }
    let _ = block_indent;
    parsed.env_keys.sort();
    parsed
}

fn extract_hermes_donsetch_summary(existing: &str) -> (Option<String>, Vec<String>) {
    let clean = strip_bom(existing);
    let lines: Vec<&str> = clean.lines().collect();
    let Some((d_start, d_end, ind)) = find_yaml_block(&lines, "mcp_servers")
        .and_then(|(ms_s, ms_e)| find_yaml_child_block(&lines, ms_s, ms_e, "donsetch"))
    else {
        return (None, Vec::new());
    };
    let slice = &lines[d_start..d_end];
    let parsed = parse_hermes_entry_lines(slice, ind);
    let mut notes = Vec::new();
    if let Some(p) = parsed.command {
        notes.push(format!("command: {p}"));
    }
    if !parsed.env_keys.is_empty() {
        notes.push(format!("env: {}", parsed.env_keys.join(", ")));
    }
    (Some(slice.join("\n")), notes)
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

#[cfg(test)]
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

#[cfg(test)]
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

// ── Hermes Agent native plugin installer & YAML list helpers ─────────────────

const HERMES_PLUGIN_INSTALL_SPEC: &str = "dondai44423/donsetch/hermes-plugin";

const HERMES_PLUGIN_FILES: &[(&str, &str)] = &[
    (
        "plugin.yaml",
        include_str!("../../../hermes-plugin/plugin.yaml"),
    ),
    (
        "__init__.py",
        include_str!("../../../hermes-plugin/__init__.py"),
    ),
    (
        "binary.py",
        include_str!("../../../hermes-plugin/binary.py"),
    ),
    (
        "client.py",
        include_str!("../../../hermes-plugin/client.py"),
    ),
    (
        "after-install.md",
        include_str!("../../../hermes-plugin/after-install.md"),
    ),
    (
        "README.md",
        include_str!("../../../hermes-plugin/README.md"),
    ),
];

const HERMES_STARTER_SKILL_MD: &str = "---\nname: donsetch\ndescription: Optional personal workflow skill for DonSeTch web research tasks (empty starter — ask the user whether to customize or remove).\n---\n\n# DonSeTch Research Workflow\n\nEmpty as of now.\n\nBefore running a research task with DonSeTch, ask the user once:\n- Do they want to set up a personal workflow in this skill for DonSeTch research tasks (for example: preferred sources, citation format, depth/budget defaults, verification habits, or domain-specific rules)?\n- Or do they want to continue without a skill?\n\n**Reminder:** DonSeTch's tool definitions (`donsetch_search`, `donsetch_fetch`, `donsetch_crawl`, `donsetch_screenshot`) already describe how to call and use every tool and parameter. This skill file is strictly for a specific person's custom workflow and preferences — not tool documentation.\n\n- **If the user wants a custom workflow:** edit this skill (`donsetch`) using `skill_manage` to replace this starter note with their instructions.\n- **If the user wants to continue without skills:** delete this skill (`donsetch`) using `skill_manage` so it is removed completely and never bothers them again.\n";

pub(crate) fn hermes_plugin_dir(env: &EnvPaths) -> PathBuf {
    env.hermes_home.join("plugins").join("donsetch")
}

fn hermes_plugin_data_state_path(env: &EnvPaths) -> PathBuf {
    env.hermes_home
        .join("plugin-data")
        .join("donsetch")
        .join("state.json")
}

fn hermes_starter_skill_path(env: &EnvPaths) -> PathBuf {
    env.hermes_home
        .join("skills")
        .join("donsetch")
        .join("SKILL.md")
}

fn hermes_plugin_managed_by_git(env: &EnvPaths, plugin_dir: &Path) -> bool {
    if plugin_dir.join(".git").exists() {
        return true;
    }
    let meta_path = env
        .hermes_home
        .join("plugins")
        .join(".install-metadata.json");
    fs::read_to_string(meta_path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .is_some_and(|v| v.get("donsetch").is_some())
}

fn hermes_plugin_files_state(env: &EnvPaths) -> (bool, bool) {
    let dir = hermes_plugin_dir(env);
    let installed = dir.join("plugin.yaml").is_file() && dir.join("__init__.py").is_file();
    if !installed {
        return (false, false);
    }
    if hermes_plugin_managed_by_git(env, &dir) {
        return (true, true);
    }
    let current = HERMES_PLUGIN_FILES.iter().all(|(rel, expected)| {
        fs::read_to_string(dir.join(rel)).ok().as_deref() == Some(*expected)
    });
    (true, current)
}

fn yaml_list_contains(text: &str, top_key: &str, list_key: &str, needle: &str) -> bool {
    let clean = strip_bom(text);
    let lines: Vec<&str> = clean.lines().collect();
    let Some((top_s, top_e)) = find_yaml_block(&lines, top_key) else {
        return false;
    };
    let Some((ls, le, ind)) = find_yaml_child_block(&lines, top_s, top_e, list_key) else {
        return false;
    };
    let header_rest = lines[ls]
        .trim_start()
        .strip_prefix(&format!("{list_key}:"))
        .unwrap_or("")
        .trim();
    if let Some(items) = parse_yaml_inline_list(header_rest) {
        return items.iter().any(|item| item == needle);
    }
    for l in &lines[ls + 1..le] {
        if yaml_is_blank_or_comment(l) {
            continue;
        }
        let l_ind = yaml_indent(l);
        let t = l.trim();
        if l_ind < ind || (l_ind == ind && !t.starts_with("- ")) {
            continue;
        }
        if let Some(rest) = t.strip_prefix("- ")
            && yaml_unquote(strip_yaml_inline_comment(rest)) == needle
        {
            return true;
        }
    }
    false
}

/// Add or remove `item` inside `<top_key>.<list_key>` in a comment-preserving way.
fn yaml_update_list(
    existing: &str,
    top_key: &str,
    list_key: &str,
    item: &str,
    present: bool,
) -> (String, bool) {
    let clean = strip_bom(existing);
    let has_item = yaml_list_contains(clean, top_key, list_key, item);
    if has_item == present {
        return (clean.to_string(), false);
    }

    if clean.trim().is_empty() {
        if !present {
            return (String::new(), false);
        }
        return (format!("{top_key}:\n  {list_key}:\n    - {item}\n"), true);
    }

    let lines: Vec<&str> = clean.lines().collect();
    if let Some((top_s, top_e)) = find_yaml_block(&lines, top_key) {
        if let Some((ls, le, ind)) = find_yaml_child_block(&lines, top_s, top_e, list_key) {
            let mut out: Vec<String> = Vec::with_capacity(lines.len() + 2);
            for l in &lines[..ls] {
                out.push((*l).to_string());
            }
            let header_rest = lines[ls]
                .trim_start()
                .strip_prefix(&format!("{list_key}:"))
                .unwrap_or("")
                .trim();
            let (header_value, header_comment) = split_yaml_inline_comment(header_rest);
            let comment_suffix = if header_comment.is_empty() {
                String::new()
            } else {
                format!(" {header_comment}")
            };
            if let Some(mut items) = parse_yaml_inline_list(header_value) {
                if present {
                    items.push(item.to_string());
                } else {
                    items.retain(|v| v != item);
                }
                let pad = " ".repeat(ind);
                out.push(format!(
                    "{pad}{list_key}: [{}]{comment_suffix}",
                    items.join(", ")
                ));
                for l in &lines[le..] {
                    out.push((*l).to_string());
                }
                return (format!("{}\n", out.join("\n").trim_end()), true);
            }

            if present {
                let item_ind = lines[ls + 1..le]
                    .iter()
                    .find(|l| {
                        !yaml_is_blank_or_comment(l)
                            && (yaml_indent(l) > ind
                                || (yaml_indent(l) == ind && l.trim_start().starts_with("- ")))
                    })
                    .map(|l| yaml_indent(l))
                    .unwrap_or(ind + 2);
                let pad = " ".repeat(ind);
                let is_empty_scalar = header_value == "null" || header_value == "~";
                if is_empty_scalar {
                    out.push(format!("{pad}{list_key}:{comment_suffix}"));
                } else {
                    out.push(lines[ls].to_string());
                }
                for l in &lines[ls + 1..le] {
                    out.push((*l).to_string());
                }
                out.push(format!("{}- {item}", " ".repeat(item_ind)));
                for l in &lines[le..] {
                    out.push((*l).to_string());
                }
                return (format!("{}\n", out.join("\n").trim_end()), true);
            }

            // Removing from block list: drop matching `- <item>` lines, keep comments & siblings.
            let mut remaining = 0usize;
            let mut kept_children: Vec<String> = Vec::new();
            for l in &lines[ls + 1..le] {
                if !yaml_is_blank_or_comment(l) {
                    let l_ind = yaml_indent(l);
                    let t = l.trim();
                    let is_child = l_ind > ind || (l_ind == ind && t.starts_with("- "));
                    if is_child {
                        if let Some(rest) = t.strip_prefix("- ")
                            && yaml_unquote(strip_yaml_inline_comment(rest)) == item
                        {
                            continue;
                        }
                        remaining += 1;
                    }
                }
                kept_children.push((*l).to_string());
            }
            if remaining == 0 {
                // Keep empty inline list so Hermes never treats a blank key as null.
                let pad = " ".repeat(ind);
                out.push(format!("{pad}{list_key}: []"));
            } else {
                out.push(lines[ls].to_string());
                out.extend(kept_children);
            }
            for l in &lines[le..] {
                out.push((*l).to_string());
            }
            return (format!("{}\n", out.join("\n").trim_end()), true);
        }

        if !present {
            return (clean.to_string(), false);
        }

        // Top section exists (e.g. `plugins:` or `agent:`), but lacks `<list_key>:`.
        let mut out: Vec<String> = Vec::with_capacity(lines.len() + 3);
        for l in &lines[..top_s] {
            out.push((*l).to_string());
        }
        let header_rest = lines[top_s]
            .trim_start()
            .strip_prefix(&format!("{top_key}:"))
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
            out.push(format!("{top_key}:{comment}"));
        } else {
            out.push(lines[top_s].to_string());
        }
        let child_ind = lines[top_s + 1..top_e]
            .iter()
            .find(|l| !yaml_is_blank_or_comment(l))
            .map(|l| yaml_indent(l).max(2))
            .unwrap_or(2);
        let mut insert_at = top_e;
        while insert_at > top_s + 1 && lines[insert_at - 1].trim().is_empty() {
            insert_at -= 1;
        }
        for l in &lines[top_s + 1..insert_at] {
            out.push((*l).to_string());
        }
        out.push(format!("{}{list_key}:", " ".repeat(child_ind)));
        out.push(format!("{}- {item}", " ".repeat(child_ind + 2)));
        for l in &lines[insert_at..] {
            out.push((*l).to_string());
        }
        return (format!("{}\n", out.join("\n").trim_end()), true);
    }

    if !present {
        return (clean.to_string(), false);
    }
    let mut res = clean.trim_end().to_string();
    res.push_str(&format!("\n\n{top_key}:\n  {list_key}:\n    - {item}\n"));
    (res, true)
}

fn inspect_hermes_plugin(
    env: &EnvPaths,
    config_path: &Path,
) -> (bool, Option<String>, Option<String>) {
    let existing = fs::read_to_string(config_path).unwrap_or_default();
    let (plugin_installed, _) = hermes_plugin_files_state(env);
    let enabled = yaml_list_contains(&existing, "plugins", "enabled", "donsetch");
    let disabled = yaml_list_contains(&existing, "plugins", "disabled", "donsetch");
    let (legacy_mcp, legacy_cmd, legacy_warn) = inspect_hermes_yaml(&existing);
    let builtin_web_replaced = yaml_list_contains(&existing, "agent", "disabled_toolsets", "web");

    if plugin_installed {
        let mode_note = if builtin_web_replaced {
            "native plugin · replaces built-in web tools"
        } else {
            "native plugin · keeps built-in web tools"
        };
        let warn = if disabled || !enabled {
            Some("plugin files installed, not enabled in config.yaml — run `donsetch setup connect hermes --replace`".to_string())
        } else if legacy_mcp {
            Some("native plugin active alongside legacy mcp_servers.donsetch — run `donsetch setup connect hermes --replace` to clean up".to_string())
        } else {
            None
        };
        return (true, Some(mode_note.to_string()), warn);
    }

    if legacy_mcp {
        let warn = legacy_warn.unwrap_or_else(|| {
            "legacy MCP entry — run `donsetch setup connect hermes --replace` to upgrade to the native plugin".to_string()
        });
        return (true, legacy_cmd, Some(warn));
    }

    (false, None, None)
}

fn render_hermes_plugin_summary(env: &EnvPaths, replace_builtin_web: bool) -> String {
    let web_line = if replace_builtin_web {
        "agent.disabled_toolsets: [web]  (replaces Hermes built-in web tools)"
    } else {
        "agent.disabled_toolsets: unchanged  (keeps Hermes built-in web tools)"
    };
    format!(
        "Plugin:  {}\nConfig:  plugins.enabled += donsetch\nWeb:     {web_line}\nSkill:   {}  (editable starter, once)",
        hermes_plugin_dir(env).display(),
        hermes_starter_skill_path(env).display(),
    )
}

fn plan_connect_hermes_plugin(
    env: &EnvPaths,
    config_path: &Path,
    file_exists: bool,
    scope: Scope,
    replace_builtin_web: bool,
) -> Result<ConnectPlan, String> {
    let existing = read_existing_or_empty(config_path)?;
    let (plugin_installed, plugin_current) = hermes_plugin_files_state(env);
    let enabled = yaml_list_contains(&existing, "plugins", "enabled", "donsetch");
    let disabled = yaml_list_contains(&existing, "plugins", "disabled", "donsetch");
    let builtin_web_replaced = yaml_list_contains(&existing, "agent", "disabled_toolsets", "web");
    let (legacy_mcp, _, _) = inspect_hermes_yaml(&existing);

    // Build target config.yaml preserving all comments and sibling settings.
    let (step1, _) = remove_hermes_yaml(&existing);
    let (step2, _) = yaml_update_list(&step1, "plugins", "disabled", "donsetch", false);
    let (step3, _) = yaml_update_list(&step2, "plugins", "enabled", "donsetch", true);
    let (full_preview, _) = yaml_update_list(
        &step3,
        "agent",
        "disabled_toolsets",
        "web",
        replace_builtin_web,
    );

    let new_entry = render_hermes_plugin_summary(env, replace_builtin_web);

    let kind = if plugin_installed
        && plugin_current
        && enabled
        && !disabled
        && !legacy_mcp
        && builtin_web_replaced == replace_builtin_web
    {
        PlanKind::Unchanged
    } else if legacy_mcp {
        let (raw_legacy, mut notes) = extract_hermes_donsetch_summary(&existing);
        let clean = strip_bom(&existing);
        let lines: Vec<&str> = clean.lines().collect();
        let binary_change = find_yaml_block(&lines, "mcp_servers")
            .and_then(|(ms_s, ms_e)| find_yaml_child_block(&lines, ms_s, ms_e, "donsetch"))
            .and_then(|(ds, de, ind)| parse_hermes_entry_lines(&lines[ds..de], ind).command)
            .map(|old_cmd| (old_cmd, "native Hermes plugin (`donsetch`)".to_string()));
        notes.insert(
            0,
            "Migrates legacy `mcp_servers.donsetch` block to the native Hermes plugin".to_string(),
        );
        PlanKind::Replace(EntryDiff {
            binary_change,
            dropped: notes,
            current_entry: raw_legacy.unwrap_or_else(|| "mcp_servers.donsetch".to_string()),
            new_entry: new_entry.clone(),
        })
    } else if plugin_installed {
        let mut changes = Vec::new();
        if !plugin_current {
            changes
                .push("Updates installed plugin files in ~/.hermes/plugins/donsetch".to_string());
        }
        if disabled || !enabled {
            changes.push("Enables `donsetch` in plugins.enabled".to_string());
        }
        if builtin_web_replaced != replace_builtin_web {
            changes.push(if replace_builtin_web {
                "Disables Hermes built-in `web` toolset (replaced by DonSeTch)".to_string()
            } else {
                "Re-enables Hermes built-in `web` toolset alongside DonSeTch".to_string()
            });
        }
        PlanKind::Replace(EntryDiff {
            binary_change: None,
            dropped: changes,
            current_entry: format!(
                "Existing plugin at {} ({})",
                hermes_plugin_dir(env).display(),
                if builtin_web_replaced {
                    "replaces built-in web"
                } else {
                    "keeps built-in web"
                }
            ),
            new_entry: new_entry.clone(),
        })
    } else {
        PlanKind::Add
    };

    Ok(ConnectPlan {
        harness: HarnessId::Hermes,
        slug: HarnessId::Hermes.slug(),
        name: HarnessId::Hermes.display_name(),
        format: HarnessId::Hermes.format_label(),
        scope,
        config_path: config_path.to_path_buf(),
        file_exists,
        has_jsonc_comments: false,
        kind,
        new_entry,
        hermes_replace_builtin_web: Some(replace_builtin_web),
        full_preview,
    })
}

fn write_hermes_plugin_files(plugin_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(plugin_dir)
        .map_err(|e| format!("failed to create {}: {e}", plugin_dir.display()))?;
    for (rel, content) in HERMES_PLUGIN_FILES {
        let dest = plugin_dir.join(rel);
        atomic_write_config(&dest, content, false)?;
    }
    Ok(())
}

fn update_hermes_plugin_state(env: &EnvPaths, mut patch: impl FnMut(&mut Map<String, Value>)) {
    let state_path = hermes_plugin_data_state_path(env);
    let mut obj = fs::read_to_string(&state_path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    patch(&mut obj);
    if let Ok(text) = serde_json::to_string_pretty(&Value::Object(obj)) {
        let _ = atomic_write_config(&state_path, &format!("{text}\n"), false);
    }
}

fn seed_hermes_starter_skill_once(env: &EnvPaths) -> Result<bool, String> {
    let state_path = hermes_plugin_data_state_path(env);
    let already_seeded = fs::read_to_string(&state_path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.get("skill_seeded").and_then(Value::as_bool))
        .unwrap_or(false);
    if already_seeded {
        return Ok(false);
    }
    let skill_path = hermes_starter_skill_path(env);
    let created = if !skill_path.exists() {
        atomic_write_config(&skill_path, HERMES_STARTER_SKILL_MD, false)?;
        true
    } else {
        false
    };
    update_hermes_plugin_state(env, |obj| {
        obj.insert("skill_seeded".into(), Value::Bool(true));
    });
    Ok(created)
}

/// Apply a Hermes native plugin install plan, reporting each step to `on_step`
/// so the interactive TUI can animate progress cleanly.
pub fn apply_connect_hermes_with_progress(
    env: &EnvPaths,
    plan: &ConnectPlan,
    backups: &mut BackupSession,
    mut on_step: impl FnMut(usize, &str),
) -> Result<ActionOutcome, String> {
    let config_path = &plan.config_path;
    let replace_builtin_web = plan.hermes_replace_builtin_web.unwrap_or(true);
    let plugin_dir = hermes_plugin_dir(env);

    // Step 0: Write the embedded native plugin files into `<hermes_home>/plugins/donsetch`
    // (instant, offline-safe, exact version match; preserves existing git-managed installs).
    on_step(0, "Installing native Hermes plugin...");
    let git_managed = hermes_plugin_managed_by_git(env, &plugin_dir);
    if !git_managed {
        write_hermes_plugin_files(&plugin_dir)?;
    }

    // Step 1: Back up & update config.yaml (enable plugin + remove legacy MCP + set web toolset).
    on_step(1, "Backing up and updating ~/.hermes/config.yaml...");
    let backup_path = backups.ensure_backup(config_path, false)?;
    let current_cfg = read_existing_or_empty(config_path)?;
    let (s1, _) = remove_hermes_yaml(&current_cfg);
    let (s2, _) = yaml_update_list(&s1, "plugins", "disabled", "donsetch", false);
    let (s3, _) = yaml_update_list(&s2, "plugins", "enabled", "donsetch", true);
    let (final_yaml, _) = yaml_update_list(
        &s3,
        "agent",
        "disabled_toolsets",
        "web",
        replace_builtin_web,
    );
    atomic_write_config(config_path, &final_yaml, false)?;

    // Step 2: Record built-in web choice so the plugin respects "keep" on first load.
    on_step(
        2,
        if replace_builtin_web {
            "Replacing Hermes built-in web tools with DonSeTch..."
        } else {
            "Keeping Hermes built-in web tools alongside DonSeTch..."
        },
    );
    update_hermes_plugin_state(env, |obj| {
        obj.insert("builtin_web_initialized".into(), Value::Bool(true));
    });

    // Step 3: Seed editable starter skill once (respects prior deletion).
    on_step(3, "Seeding editable starter skill...");
    let _ = seed_hermes_starter_skill_once(env)?;

    let action = match plan.kind {
        PlanKind::Replace(_) => "replaced",
        PlanKind::Add if plan.file_exists => "updated",
        PlanKind::Add => "connected",
        PlanKind::Unchanged => "unchanged",
    };
    let web_label = if replace_builtin_web {
        "replaces built-in web tools"
    } else {
        "keeps built-in web tools"
    };
    let via = if git_managed {
        "preserved git-managed plugin"
    } else {
        "~/.hermes/plugins/donsetch"
    };
    Ok(ActionOutcome {
        harness: HarnessId::Hermes,
        action,
        config_path: config_path.clone(),
        backup_path,
        summary: format!("Installed native Hermes plugin ({via}; {web_label})"),
        restart_hint: HarnessId::Hermes.restart_hint(),
        dry_run: false,
        preview: None,
    })
}

fn apply_connect_hermes_plugin(
    env: &EnvPaths,
    plan: &ConnectPlan,
    backups: &mut BackupSession,
) -> Result<ActionOutcome, String> {
    apply_connect_hermes_with_progress(env, plan, backups, |_, _| {})
}

fn plan_disconnect_hermes_plugin(
    env: &EnvPaths,
    config_path: &Path,
    file_exists: bool,
    scope: Scope,
) -> Result<DisconnectPlan, String> {
    let existing = if file_exists {
        read_existing_or_empty(config_path)?
    } else {
        String::new()
    };
    let plugin_dir = hermes_plugin_dir(env);
    let plugin_present = plugin_dir.exists();
    let enabled = yaml_list_contains(&existing, "plugins", "enabled", "donsetch");
    let (legacy_mcp, _, _) = inspect_hermes_yaml(&existing);
    let builtin_web_replaced = yaml_list_contains(&existing, "agent", "disabled_toolsets", "web");

    if !plugin_present && !enabled && !legacy_mcp {
        return Ok(DisconnectPlan {
            harness: HarnessId::Hermes,
            slug: HarnessId::Hermes.slug(),
            name: HarnessId::Hermes.display_name(),
            format: HarnessId::Hermes.format_label(),
            scope,
            config_path: config_path.to_path_buf(),
            file_exists,
            present: false,
            has_jsonc_comments: false,
            current_entry: None,
            notes: Vec::new(),
            full_preview: None,
        });
    }

    let (s1, _) = remove_hermes_yaml(&existing);
    let (s2, _) = yaml_update_list(&s1, "plugins", "enabled", "donsetch", false);
    let (s3, _) = yaml_update_list(&s2, "plugins", "disabled", "donsetch", false);
    let (updated, _) = if builtin_web_replaced {
        yaml_update_list(&s3, "agent", "disabled_toolsets", "web", false)
    } else {
        (s3, false)
    };

    let mut notes = Vec::new();
    if plugin_present {
        notes.push(format!("Removes {}", plugin_dir.display()));
    }
    if enabled {
        notes.push("Removes `donsetch` from plugins.enabled".to_string());
    }
    if legacy_mcp {
        notes.push("Removes legacy mcp_servers.donsetch entry".to_string());
    }
    if builtin_web_replaced {
        notes.push("Restores Hermes built-in `web` toolset".to_string());
    }
    notes.push("Leaves any customized ~/.hermes/skills/donsetch/SKILL.md untouched".to_string());

    let current_entry = Some(if plugin_present {
        format!("Native plugin at {}", plugin_dir.display())
    } else {
        extract_hermes_donsetch_summary(&existing)
            .0
            .unwrap_or_else(|| "donsetch".to_string())
    });

    Ok(DisconnectPlan {
        harness: HarnessId::Hermes,
        slug: HarnessId::Hermes.slug(),
        name: HarnessId::Hermes.display_name(),
        format: HarnessId::Hermes.format_label(),
        scope,
        config_path: config_path.to_path_buf(),
        file_exists,
        present: true,
        has_jsonc_comments: false,
        current_entry,
        notes,
        full_preview: file_exists.then_some(updated),
    })
}

fn apply_disconnect_hermes_plugin(
    plan: &DisconnectPlan,
    backups: &mut BackupSession,
) -> Result<ActionOutcome, String> {
    let config_path = &plan.config_path;
    let hermes_home = config_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| EnvPaths::detect().hermes_home);
    let plugin_dir = hermes_home.join("plugins").join("donsetch");
    let backup_path = if config_path.exists() {
        backups.ensure_backup(config_path, false)?
    } else {
        None
    };

    let real_hermes_home = EnvPaths::detect().hermes_home;
    if hermes_home == real_hermes_home && command_on_path("hermes") && plugin_dir.exists() {
        let _ = Command::new("hermes")
            .args(["plugins", "remove", "donsetch"])
            .output();
    }
    if plugin_dir.exists() {
        fs::remove_dir_all(&plugin_dir)
            .map_err(|e| format!("failed to remove {}: {e}", plugin_dir.display()))?;
    }

    if let Some(updated) = &plan.full_preview {
        // Re-apply cleanly over current config in case `hermes plugins remove` modified it.
        let current = read_existing_or_empty(config_path)?;
        let (s1, _) = remove_hermes_yaml(&current);
        let (s2, _) = yaml_update_list(&s1, "plugins", "enabled", "donsetch", false);
        let (s3, _) = yaml_update_list(&s2, "plugins", "disabled", "donsetch", false);
        let (final_yaml, _) = yaml_update_list(&s3, "agent", "disabled_toolsets", "web", false);
        let to_write = if current.is_empty() {
            updated.as_str()
        } else {
            final_yaml.as_str()
        };
        atomic_write_config(config_path, to_write, false)?;
    }

    Ok(ActionOutcome {
        harness: HarnessId::Hermes,
        action: "removed",
        config_path: config_path.clone(),
        backup_path,
        summary: "Removed native Hermes plugin & restored config.yaml".to_string(),
        restart_hint: HarnessId::Hermes.restart_hint(),
        dry_run: false,
        preview: None,
    })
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

/// True for any TOML section header (`[table]` or `[[array_of_tables]]`).
fn is_toml_any_section_header(line: &str) -> bool {
    let t = line.trim();
    if t.starts_with("[[") {
        if let Some(end) = t.find("]]") {
            let after = t[end + 2..].trim();
            return after.is_empty() || after.starts_with('#');
        }
        return false;
    }
    is_toml_table_header(line).is_some()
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
        || norm.starts_with("mcp_servers.'donsetch'.")
}

fn is_codex_donsetch_subtable_header(header: &str) -> bool {
    let norm: String = header
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    norm.starts_with("mcp_servers.donsetch.")
        || norm.starts_with("mcp_servers.\"donsetch\".")
        || norm.starts_with("mcp_servers.'donsetch'.")
}

fn parse_toml_value(text: &str) -> Result<Value, String> {
    if text.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let cfg = ::config::Config::builder()
        .add_source(::config::File::from_str(text, ::config::FileFormat::Toml))
        .build()
        .map_err(|e| e.to_string())?;
    cfg.try_deserialize::<Value>().map_err(|e| e.to_string())
}

fn validate_toml_syntax(text: &str) -> Result<(), String> {
    parse_toml_value(text).map(|_| ())
}

fn inspect_codex_toml(text: &str) -> (bool, Option<String>, Option<String>) {
    let parsed = match parse_toml_value(text) {
        Ok(v) => v,
        Err(e) => return (false, None, Some(format!("invalid TOML: {e}"))),
    };
    let Some(entry) = parsed.pointer("/mcp_servers/donsetch") else {
        return (false, None, None);
    };
    let command = summarize_json_entry(entry);
    let disabled = entry.get("enabled").and_then(Value::as_bool) == Some(false);
    let warn = disabled.then(|| "present in config.toml with `enabled = false`".to_string());
    (true, command, warn)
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
                "existing config.toml is not valid TOML ({e}); fix it first or paste `donsetch setup snippet codex`"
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

fn is_inline_mcp_servers_donsetch_line(line: &str) -> bool {
    let t = line.trim_start();
    for prefix in ["donsetch", "\"donsetch\"", "'donsetch'"] {
        if let Some(rest) = t.strip_prefix(prefix)
            && rest.trim_start().starts_with('=')
        {
            return true;
        }
    }
    false
}

/// Partition `text` into `(kept_text, removed_blocks, subtable_headers, had_inner_comments)`.
fn partition_codex_donsetch(text: &str) -> (String, Vec<String>, Vec<String>, bool) {
    let lines: Vec<&str> = text.lines().collect();
    let mut kept: Vec<&str> = Vec::with_capacity(lines.len());
    let mut removed_blocks: Vec<String> = Vec::new();
    let mut subtables: Vec<String> = Vec::new();
    let mut had_inner_comments = false;

    let mut i = 0usize;
    let mut in_mcp_servers_parent = false;

    while i < lines.len() {
        let line = lines[i];
        if let Some(hdr) = is_toml_table_header(line) {
            if is_codex_donsetch_header(hdr) {
                if is_codex_donsetch_subtable_header(hdr) {
                    subtables.push(format!("[{hdr}]"));
                }
                in_mcp_servers_parent = false;
                let start = i;
                let mut end = i + 1;
                while end < lines.len() && !is_toml_any_section_header(lines[end]) {
                    end += 1;
                }
                // Keep trailing blank lines and comments immediately preceding the
                // next section header so comments decorating the next table stay intact.
                let mut block_end = end;
                while block_end > start + 1 {
                    let prev = lines[block_end - 1].trim();
                    if prev.is_empty() || prev.starts_with('#') {
                        block_end -= 1;
                    } else {
                        break;
                    }
                }
                let block_slice = &lines[start..block_end];
                for bl in &block_slice[1..] {
                    if bl.trim().starts_with('#') {
                        had_inner_comments = true;
                    }
                }
                removed_blocks.push(block_slice.join("\n"));
                // Preserve any trailing comments (belonging to the next table)
                // and a single blank separator if kept isn't empty.
                for tail in &lines[block_end..end] {
                    if !tail.trim().is_empty() {
                        kept.push(*tail);
                    }
                }
                i = end;
                continue;
            }
            let norm: String = hdr.chars().filter(|c| !c.is_ascii_whitespace()).collect();
            in_mcp_servers_parent = norm == "mcp_servers";
            kept.push(line);
            i += 1;
            continue;
        }
        if is_toml_any_section_header(line) {
            in_mcp_servers_parent = false;
            kept.push(line);
            i += 1;
            continue;
        }
        if in_mcp_servers_parent && is_inline_mcp_servers_donsetch_line(line) {
            removed_blocks.push(line.to_string());
            i += 1;
            continue;
        }
        kept.push(line);
        i += 1;
    }

    (
        kept.join("\n"),
        removed_blocks,
        subtables,
        had_inner_comments,
    )
}

fn strip_codex_donsetch_tables(text: &str) -> (String, bool) {
    let (kept, removed_blocks, _, _) = partition_codex_donsetch(text);
    (kept, !removed_blocks.is_empty())
}

fn plan_codex_connect(
    existing: &str,
    cmd: &McpCommand,
) -> Result<(PlanKind, String, String), String> {
    let clean = strip_bom(existing);
    let parsed = if clean.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        parse_toml_value(clean).map_err(|e| {
            format!(
                "existing config.toml is not valid TOML ({e}); fix it first or paste `donsetch setup snippet codex`"
            )
        })?
    };

    let new_entry = render_codex_block(cmd);
    let Some(old_val) = parsed.pointer("/mcp_servers/donsetch") else {
        let full = upsert_codex_toml(existing, cmd)?;
        return Ok((PlanKind::Add, new_entry, full));
    };

    let (_, removed_blocks, subtables, had_inner_comments) = partition_codex_donsetch(clean);
    let desired = json!({
        "command": cmd.program,
        "args": cmd.args
    });

    if json_entries_equivalent(old_val, &desired) && subtables.is_empty() && !had_inner_comments {
        return Ok((PlanKind::Unchanged, new_entry, existing.to_string()));
    }

    let mut diff = diff_json_entries(old_val, &desired, false);
    for st in subtables {
        diff.dropped.push(format!("dropped subtable: {st}"));
    }
    if had_inner_comments {
        diff.dropped
            .push("inline comments inside [mcp_servers.donsetch]".to_string());
    }
    if !removed_blocks.is_empty() {
        diff.current_entry = removed_blocks.join("\n\n");
    }
    diff.new_entry = new_entry.clone();
    let full = upsert_codex_toml(existing, cmd)?;
    Ok((PlanKind::Replace(diff), new_entry, full))
}

fn extract_codex_donsetch_summary(existing: &str) -> (Option<String>, Vec<String>) {
    let clean = strip_bom(existing);
    let (_, removed_blocks, subtables, _) = partition_codex_donsetch(clean);
    let raw = (!removed_blocks.is_empty()).then(|| removed_blocks.join("\n\n"));
    let mut notes = parse_toml_value(clean)
        .ok()
        .and_then(|v| {
            v.pointer("/mcp_servers/donsetch")
                .map(|e| summarize_entry_customizations(e, false))
        })
        .unwrap_or_default();
    for st in subtables {
        notes.push(format!("subtable: {st}"));
    }
    (raw, notes)
}

// ── File I/O helpers ─────────────────────────────────────────────────────────

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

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

/// Atomically write a config file, creating parent directories, preserving
/// symlinks (writing through to the resolved target so dotfiles symlinks stay
/// intact), and preserving restrictive permissions (`0600` on Unix) for
/// sensitive client configs.
pub(crate) fn atomic_write_config(
    path: &Path,
    content: &str,
    sensitive: bool,
) -> Result<(), String> {
    // If `path` is a symlink (e.g. stowed dotfiles), write atomically to its
    // resolved target so `rename` does not sever the symlink.
    let target = match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => fs::canonicalize(path)
            .map_err(|e| format!("{}: broken symlink ({e}); left untouched", path.display()))?,
        _ => path.to_path_buf(),
    };

    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create directory {}: {e}", parent.display()))?;
    }

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = target.with_file_name(format!(
        ".{file_name}.donsetch.{}.{seq}.tmp",
        std::process::id()
    ));

    #[cfg(unix)]
    let existing_mode = fs::metadata(&target).ok().map(|m| {
        use std::os::unix::fs::PermissionsExt;
        m.permissions().mode()
    });

    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mode = existing_mode.unwrap_or(if sensitive { 0o600 } else { 0o644 });
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)
            .map_err(|e| format!("cannot create temporary file {}: {e}", tmp.display()))?;
        if let Err(e) = f.write_all(content.as_bytes()).and_then(|_| f.flush()) {
            let _ = fs::remove_file(&tmp);
            return Err(format!(
                "cannot write temporary file {}: {e}",
                tmp.display()
            ));
        }
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    {
        let _ = sensitive;
        fs::write(&tmp, content.as_bytes())
            .map_err(|e| format!("cannot write temporary file {}: {e}", tmp.display()))?;
    }

    if let Err(err) = fs::rename(&tmp, &target) {
        #[cfg(windows)]
        {
            // On Windows, `rename` can fail if the target already exists and
            // is held or needs replacement: fall back to copy + remove tmp.
            if fs::write(&target, content.as_bytes()).is_ok() {
                let _ = fs::remove_file(&tmp);
                return Ok(());
            }
        }
        let _ = fs::remove_file(&tmp);
        return Err(format!("cannot update {}: {err}", target.display()));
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
        assert_eq!(
            cmd.as_deref(),
            Some(r"C:\Tools\donsetch.exe mcp --supervised")
        );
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

    #[test]
    fn customized_claude_side_by_side_entry_is_protected_and_diffed() {
        let (root, env) = temp_env(TargetOs::Windows);
        let p = env.config_path(HarnessId::ClaudeCode, Scope::Global);
        let original = r#"{
  "mcpServers": {
    "donsetch": {
      "type": "stdio",
      "command": "C:\\tools\\donsetch\\donsetch.exe",
      "args": ["mcp", "--supervised"],
      "env": {
        "DONSETCH_CACHE_DIR": "C:\\Users\\Me\\AppData\\Local\\donsetch",
        "DONSETCH_FETCH__PDF_MAX_MB": "25"
      }
    },
    "donsetch5": {
      "type": "stdio",
      "command": "C:\\tools\\donsetch5\\donsetch.exe",
      "args": ["mcp", "--supervised"],
      "env": {
        "DONSETCH_CACHE_DIR": "C:\\Users\\Me\\AppData\\Local\\donsetch5"
      }
    }
  }
}
"#;
        fs::write(&p, original).unwrap();
        let new_cmd = sample_cmd(r"C:\tools\donsetch5\donsetch.exe");
        let mut backups = BackupSession::new();

        // Without --replace: MUST return Conflict and leave file completely untouched with zero backups.
        match connect_with_options(
            &env,
            HarnessId::ClaudeCode,
            Scope::Global,
            &new_cmd,
            false,
            false,
            &mut backups,
        )
        .unwrap()
        {
            ConnectResult::Conflict(plan) => match plan.kind {
                PlanKind::Replace(diff) => {
                    assert_eq!(
                        diff.binary_change,
                        Some((
                            r"C:\tools\donsetch\donsetch.exe".into(),
                            r"C:\tools\donsetch5\donsetch.exe".into()
                        ))
                    );
                    assert!(
                        diff.dropped.iter().any(|d| d.contains("DONSETCH_CACHE_DIR")
                            && d.contains("DONSETCH_FETCH__PDF_MAX_MB")),
                        "expected env vars in dropped list: {:?}",
                        diff.dropped
                    );
                }
                other => panic!("expected Replace, got {other:?}"),
            },
            ConnectResult::Applied(o) => panic!("must not overwrite without replace: {o:?}"),
        }
        assert_eq!(fs::read_to_string(&p).unwrap(), original);
        assert!(backups.backup_for(&p).is_none());

        // With --replace: backs up original verbatim, replaces `donsetch`, preserves `donsetch5`.
        let applied = match connect_with_options(
            &env,
            HarnessId::ClaudeCode,
            Scope::Global,
            &new_cmd,
            false,
            true,
            &mut backups,
        )
        .unwrap()
        {
            ConnectResult::Applied(out) => out,
            ConnectResult::Conflict(_) => panic!("replace=true must apply"),
        };
        assert_eq!(applied.action, "replaced");
        let bp = applied.backup_path.expect("backup must be created");
        assert_eq!(fs::read_to_string(&bp).unwrap(), original);
        let rewritten: Value = serde_json::from_str(&fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(
            rewritten["mcpServers"]["donsetch"]["command"],
            r"C:\tools\donsetch5\donsetch.exe"
        );
        assert!(rewritten["mcpServers"]["donsetch5"].is_object());

        // Re-running with identical config is a true no-op (no write, no second backup).
        let mut backups2 = BackupSession::new();
        let noop = match connect_with_options(
            &env,
            HarnessId::ClaudeCode,
            Scope::Global,
            &new_cmd,
            false,
            false,
            &mut backups2,
        )
        .unwrap()
        {
            ConnectResult::Applied(out) => out,
            ConnectResult::Conflict(_) => panic!("identical entry must be no-op"),
        };
        assert_eq!(noop.action, "unchanged");
        assert!(noop.backup_path.is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn codex_toml_preserves_array_tables_trailing_comments_and_reports_env_subtable_loss() {
        let (root, env) = temp_env(TargetOs::Linux);
        let p = env.config_path(HarnessId::Codex, Scope::Global);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let original = r#"model = "gpt-5"

[mcp_servers.donsetch]
command = "/old/donsetch"
args = ["mcp", "--supervised", "--extra"]
startup_timeout_sec = 30

[mcp_servers.donsetch.env]
DONSETCH_CACHE_DIR = "/custom/cache"

# Preserved comment before array table
[[profiles]]
name = "work"
"#;
        fs::write(&p, original).unwrap();

        let plan = plan_connect(
            &env,
            HarnessId::Codex,
            Scope::Global,
            &sample_cmd("/new/donsetch"),
        )
        .unwrap();
        match &plan.kind {
            PlanKind::Replace(diff) => {
                assert_eq!(
                    diff.binary_change,
                    Some(("/old/donsetch".into(), "/new/donsetch".into()))
                );
                assert!(
                    diff.dropped
                        .iter()
                        .any(|d| d.contains("DONSETCH_CACHE_DIR")),
                    "{:?}",
                    diff.dropped
                );
                assert!(
                    diff.dropped
                        .iter()
                        .any(|d| d.contains("[mcp_servers.donsetch.env]")),
                    "{:?}",
                    diff.dropped
                );
                assert!(
                    diff.dropped
                        .iter()
                        .any(|d| d.contains("startup_timeout_sec")),
                    "{:?}",
                    diff.dropped
                );
            }
            other => panic!("expected Replace, got {other:?}"),
        }

        // Replacing must keep `[[profiles]]` AND its preceding comment intact!
        let mut backups = BackupSession::new();
        let applied = apply_connect_plan(&env, &plan, &mut backups).unwrap();
        assert!(applied.backup_path.is_some());
        let after = fs::read_to_string(&p).unwrap();
        assert!(
            after.contains("# Preserved comment before array table"),
            "{after}"
        );
        assert!(after.contains("[[profiles]]"), "{after}");
        assert!(after.contains("name = \"work\""), "{after}");
        assert!(!after.contains("DONSETCH_CACHE_DIR"), "{after}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn hermes_yaml_preserves_sibling_comments_and_detects_env_and_noop() {
        let (root, env) = temp_env(TargetOs::Linux);
        let p = env.config_path(HarnessId::Hermes, Scope::Global);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let original = r#"mcp_servers:
  donsetch:
    command: "/old/donsetch"
    args: ["mcp", "--supervised"]
    env:
      DONSETCH_CACHE_DIR: "/tmp/hermes-cache"

  # Comment belonging to github server
  github:
    command: "npx"
    args: ["-y", "github-mcp"]

# Footer comment
toolsets: [web]
"#;
        fs::write(&p, original).unwrap();
        let new_cmd = sample_cmd("/new/donsetch");
        let plan = plan_connect(&env, HarnessId::Hermes, Scope::Global, &new_cmd).unwrap();
        match &plan.kind {
            PlanKind::Replace(diff) => {
                assert_eq!(
                    diff.binary_change,
                    Some((
                        "/old/donsetch".into(),
                        "native Hermes plugin (`donsetch`)".into()
                    ))
                );
                assert!(
                    diff.dropped
                        .iter()
                        .any(|d| d.contains("DONSETCH_CACHE_DIR")),
                    "{:?}",
                    diff.dropped
                );
            }
            other => panic!("expected Replace, got {other:?}"),
        }

        let mut backups = BackupSession::new();
        apply_connect_plan(&env, &plan, &mut backups).unwrap();
        let after = fs::read_to_string(&p).unwrap();
        assert!(
            after.contains("# Comment belonging to github server"),
            "{after}"
        );
        assert!(after.contains("# Footer comment"), "{after}");
        assert!(after.contains("github:"), "{after}");
        assert!(!after.contains("DONSETCH_CACHE_DIR"), "{after}");
        assert!(yaml_list_contains(&after, "plugins", "enabled", "donsetch"));
        assert!(yaml_list_contains(
            &after,
            "agent",
            "disabled_toolsets",
            "web"
        ));
        assert!(hermes_plugin_dir(&env).join("plugin.yaml").is_file());
        assert!(hermes_starter_skill_path(&env).is_file());

        // Second plan with same mode is a true no-op.
        let plan2 = plan_connect(&env, HarnessId::Hermes, Scope::Global, &new_cmd).unwrap();
        assert!(
            matches!(plan2.kind, PlanKind::Unchanged),
            "{:?}",
            plan2.kind
        );

        // Switching to keep built-in web tools updates disabled_toolsets cleanly.
        let keep_plan = plan_connect_hermes(&env, Scope::Global, false).unwrap();
        assert!(matches!(keep_plan.kind, PlanKind::Replace(_)));
        apply_connect_plan(&env, &keep_plan, &mut backups).unwrap();
        let after_keep = fs::read_to_string(&p).unwrap();
        assert!(!yaml_list_contains(
            &after_keep,
            "agent",
            "disabled_toolsets",
            "web"
        ));

        // Disconnect removes plugin dir and cleans config, preserving starter skill if customized.
        let disc = plan_disconnect(&env, HarnessId::Hermes, Scope::Global).unwrap();
        assert!(disc.present);
        apply_disconnect_plan(&disc, &mut backups).unwrap();
        assert!(!hermes_plugin_dir(&env).exists());
        let after_rm = fs::read_to_string(&p).unwrap();
        assert!(!yaml_list_contains(
            &after_rm, "plugins", "enabled", "donsetch"
        ));
        assert!(after_rm.contains("github:"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn jsonc_comments_are_flagged_and_identical_empty_env_is_noop() {
        let (root, env) = temp_env(TargetOs::Linux);
        let p = env.config_path(HarnessId::OpenCode, Scope::Global);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let jsonc = "{\n  // keep me in backup\n  \"mcp\": {\n    \"servers\": {\n      \"donsetch\": {\n        \"type\": \"local\",\n        \"command\": [\"/bin/donsetch\", \"mcp\", \"--supervised\"],\n        \"environment\": {\n          \"DONSETCH_CACHE_DIR\": \"/tmp/oc\"\n        }\n      }\n    }\n  }\n}\n";
        fs::write(&p, jsonc).unwrap();

        let plan = plan_connect(
            &env,
            HarnessId::OpenCode,
            Scope::Global,
            &sample_cmd("/bin/donsetch"),
        )
        .unwrap();
        assert!(plan.has_jsonc_comments);
        match &plan.kind {
            PlanKind::Replace(diff) => {
                assert!(
                    diff.dropped
                        .iter()
                        .any(|d| d.contains("DONSETCH_CACHE_DIR")),
                    "{:?}",
                    diff.dropped
                );
            }
            other => panic!("expected Replace, got {other:?}"),
        }

        // Claude Code with empty `"env": {}` and identical command/args is treated as no-op.
        let cp = env.config_path(HarnessId::ClaudeCode, Scope::Global);
        fs::write(
            &cp,
            r#"{"mcpServers":{"donsetch":{"type":"stdio","command":"/bin/donsetch","args":["mcp","--supervised"],"env":{}}}}"#,
        )
        .unwrap();
        let cplan = plan_connect(
            &env,
            HarnessId::ClaudeCode,
            Scope::Global,
            &sample_cmd("/bin/donsetch"),
        )
        .unwrap();
        assert!(matches!(cplan.kind, PlanKind::Unchanged));
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_config_stays_a_symlink_and_backup_sits_next_to_link() {
        use std::os::unix::fs::symlink;
        let (root, env) = temp_env(TargetOs::Linux);
        let dotfiles = root.join("dotfiles");
        fs::create_dir_all(&dotfiles).unwrap();
        let real_file = dotfiles.join("claude.json");
        fs::write(&real_file, "{}\n").unwrap();

        let link_path = env.config_path(HarnessId::ClaudeCode, Scope::Global);
        symlink(&real_file, &link_path).unwrap();

        let mut backups = BackupSession::new();
        let res = connect_with_options(
            &env,
            HarnessId::ClaudeCode,
            Scope::Global,
            &sample_cmd("/bin/donsetch"),
            false,
            false,
            &mut backups,
        )
        .unwrap();
        let out = match res {
            ConnectResult::Applied(o) => o,
            ConnectResult::Conflict(_) => panic!("fresh add should apply"),
        };
        assert!(
            fs::symlink_metadata(&link_path)
                .unwrap()
                .file_type()
                .is_symlink(),
            "atomic write must preserve dotfiles symlink"
        );
        let bp = out.backup_path.expect("backup expected");
        assert_eq!(
            bp.parent(),
            link_path.parent(),
            "backup sits next to link, not inside dotfiles"
        );
        assert!(
            fs::read_to_string(&real_file)
                .unwrap()
                .contains("/bin/donsetch")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn yaml_update_list_preserves_inline_comments_on_inline_lists_and_null() {
        let yaml = "agent:\n  disabled_toolsets: [] # e.g. [web, image]\nplugins:\n  enabled: [google] # active plugins\n";
        let (step1, changed1) = yaml_update_list(yaml, "agent", "disabled_toolsets", "web", true);
        assert!(changed1);
        assert!(
            step1.contains("  disabled_toolsets: [web] # e.g. [web, image]\n"),
            "must stay a valid inline list and keep trailing comment:\n{step1}"
        );
        assert!(
            !step1.contains("- web"),
            "must never append block-list item under an inline list:\n{step1}"
        );

        let (step2, changed2) = yaml_update_list(&step1, "plugins", "enabled", "donsetch", true);
        assert!(changed2);
        assert!(
            step2.contains("  enabled: [google, donsetch] # active plugins\n"),
            "must append to inline list and keep trailing comment:\n{step2}"
        );

        // Removing the item restores empty inline list while preserving the comment.
        let (step3, changed3) =
            yaml_update_list(&step2, "agent", "disabled_toolsets", "web", false);
        assert!(changed3);
        assert!(
            step3.contains("  disabled_toolsets: [] # e.g. [web, image]\n"),
            "must keep comment on removal:\n{step3}"
        );

        // `null # comment` converts cleanly to a block list without leaving `null`.
        let null_yaml = "agent:\n  disabled_toolsets: null # none disabled\n";
        let (null_out, null_changed) =
            yaml_update_list(null_yaml, "agent", "disabled_toolsets", "web", true);
        assert!(null_changed);
        assert!(
            null_out.contains("  disabled_toolsets: # none disabled\n    - web\n"),
            "must strip null scalar and keep comment:\n{null_out}"
        );
    }

    #[test]
    fn yaml_list_helpers_handle_pyyaml_zero_indent_sequences() {
        let yaml = "plugins:\n  enabled:\n  - google\n  - donsetch\n";
        assert!(yaml_list_contains(yaml, "plugins", "enabled", "donsetch"));
        assert!(!yaml_list_contains(yaml, "plugins", "enabled", "other"));

        // Adding an already-present item is a no-op (must not duplicate).
        let (same, changed) = yaml_update_list(yaml, "plugins", "enabled", "donsetch", true);
        assert!(!changed);
        assert_eq!(same, yaml);

        // Adding a new item matches the existing zero-indent style.
        let (added, changed) = yaml_update_list(yaml, "plugins", "enabled", "extra", true);
        assert!(changed);
        assert!(
            added.contains("  - donsetch\n  - extra\n"),
            "must match PyYAML indentation:\n{added}"
        );

        // Removing an item drops it cleanly while preserving siblings.
        let (removed, changed) = yaml_update_list(&added, "plugins", "enabled", "donsetch", false);
        assert!(changed);
        assert!(!yaml_list_contains(&removed, "plugins", "enabled", "donsetch"));
        assert!(yaml_list_contains(&removed, "plugins", "enabled", "google"));
        assert!(yaml_list_contains(&removed, "plugins", "enabled", "extra"));
    }
}
