# Setup

Install DonSeTch, connect an agent, and configure the local process. [Back to the README](../README.md).

## Install a release

```bash
npm install -g donsetch
donsetch setup
```

The npm package has no install lifecycle scripts, so npm, pnpm and bun need no script approval. The first command (`donsetch setup` above) downloads the matching release asset (which bundles `donsetch`, its native [Bladebro](https://github.com/dondai44423/bladebro) tier-2 companion, and platform runtime libraries), [verifies it against the package pin](../SECURITY.md#verify-a-release), and opens the interactive agent setup UI. The tools run in the Rust binary. Pi prepares the same bundle at session start.

The binary normally lives inside the package. If a system-wide package is read-only, it uses a versioned directory under your user cache instead (`donsetch/npm/<version>/<platform>`). `DONSETCH_CACHE_DIR` relocates that cache; `DONSETCH_BINARY` selects an existing executable for both CLI and Pi. No sudo is needed for the first-run download.

Windows release archives include the required Visual C++ runtime DLLs beside `donsetch.exe`; installing a machine-wide redistributable is not required.

| Platform | Asset | OCR / HTTP transport |
|---|---|---|
| Linux x86_64 · glibc ≥ 2.35 | `donsetch-linux-x64.tar.gz` | Both |
| Linux ARM64 · glibc ≥ 2.35 | `donsetch-linux-arm64.tar.gz` | Neither; fetch, search, crawl, PDF, and screenshots remain available |
| macOS Apple Silicon · ≥ 13.4 for OCR | `donsetch-darwin-arm64.tar.gz` | Both |
| macOS Intel · ≥ 13.4 for OCR | `donsetch-darwin-x64.tar.gz` | Both |
| Windows x86_64 | `donsetch-win32-x64.tar.gz` | Both |
| Windows ARM64 | The x64 asset under emulation | Both |

The Linux ARM64 package omits ONNX because its native runtime deadlocks during loading. Search uses no ONNX on any platform. Published Linux assets use glibc; musl/Alpine needs a source build.

### Other installers

```bash
# Homebrew: macOS or Linux.
brew tap dondai44423/donsetch
brew install donsetch

# Hermes Agent: native plugin (auto-installs verified binary if missing).
hermes plugins install dondai44423/donsetch/hermes-plugin

# Pi: native tools, managed with pi update --extensions.
pi install npm:donsetch

# DeepSeek Harness: native donsetch_* tools.
dsh plugin --profile web add github:dondai44423/donsetch-dsh
```

Homebrew and the [dsh plugin](https://github.com/dondai44423/donsetch-dsh) track published releases.

## Connect your agent (MCP over stdio)

### Automatic setup (interactive or one command)

Run `donsetch setup` in a terminal to open the interactive setup UI, or run a single command:

```bash
donsetch setup connect hermes          # Hermes Agent (native plugin; --keep-builtin-web keeps built-in web tools)
donsetch setup connect opencode        # OpenCode (~/.config/opencode/opencode.json[c])
donsetch setup connect omp             # Oh My Pi (~/.omp/agent/mcp.json)
donsetch setup connect pi              # Pi (native extension: pi install npm:donsetch)
donsetch setup connect claude-code     # Claude Code CLI (~/.claude.json)
donsetch setup connect claude-desktop  # Claude Desktop app (macOS, Linux, Windows incl. MSIX)
donsetch setup connect codex           # Codex CLI & Desktop app (~/.codex/config.toml)
donsetch setup connect cursor          # Cursor (~/.cursor/mcp.json)
donsetch setup connect mcp-json        # Workspace ./.mcp.json
donsetch setup connect all             # Every detected agent on this machine
```

Safety guarantees across every harness:

- **Confirm every write in the UI:** `Enter` opens a confirmation modal naming the config path, whether `donsetch` is being added or replaced, and the exact entry to write (`Space` does nothing; `y` confirms, `n`/`Esc` cancels). `a` lists every file in one batch prompt, and `x`/`d`/`Delete` confirms before removing.
- **Protect customized entries:** identical entries are a no-op (no prompt, no write). When an existing `donsetch` entry differs (for example custom `env` like `DONSETCH_CACHE_DIR`, extra `args`, a different binary path, or Codex `[mcp_servers.donsetch.env]`), the UI shows the old/new entries and names everything that would be lost, while non-interactive `donsetch setup connect` leaves the file untouched, prints the diff, and exits non-zero unless `--replace` (or `--force`) is passed.
- **Automatic per-session backups:** before the first write to any existing config file, DonSeTch copies it to `<name>.donsetch-backup-<timestamp>` next to the original (preserving `0600` permissions on sensitive configs and keeping dotfiles symlinks intact) and prints the backup path. YAML (Hermes) and TOML (Codex) preserve comments in place; JSON/JSONC files are re-serialized with pretty-printing and warn when JSONC comments exist (the backup keeps the original file verbatim).
- **Clean separation from `donsetch mcp`:** `donsetch mcp` always starts the MCP server (printing a one-line stderr hint pointing to `donsetch setup` when run in a terminal). Legacy `donsetch mcp connect|remove|status|snippet|test|setup` commands remain as working aliases with a stderr deprecation notice.

| Command | Purpose |
|---|---|
| `donsetch setup [--project]` | Open interactive Crimson-Noir setup TUI (every write confirms first) |
| `donsetch setup connect <agent\|all> [--keep-builtin-web] [--replace] [--project] [--npx] [--dry-run] [--json]` | Configure one harness (or `all` detected); refuses differing entries without `--replace`/`--force` |
| `donsetch setup remove <agent> [--project] [--dry-run] [--json]` | Remove DonSeTch cleanly from that harness (backs up original first) |
| `donsetch setup status [--project] [--json]` | Inspect detected and connected harnesses |
| `donsetch setup snippet [agent] [--http]` | Print manual copy-paste config with your exact binary path |
| `donsetch setup test [--json]` | Run a live JSON-RPC `initialize` + `tools/list` handshake self-test |

The same interactive wizard is also available inside `donsetch settings` → **Server** → **Connect AI Agents** (`donsetch settings server`).

### Help your agent choose DonSeTch

Connecting the server makes the tools available. To give them priority, put this in the instructions your client reads, such as `AGENTS.md`, `CLAUDE.md` or `GEMINI.md`.

> Prefer DonSeTch MCP for public web research. It returns source passages and links I can check.
> - Search with `web_search`. Use `query_variants` for alternatives and `read=1` to include evidence from the first page when snippets are thin.
> - Pass up to 12 URLs or result handles together to `web_fetch`. Use the original Reddit URL for structured threads. For long pages, use `focus`, check a phrase with `must_contain`, or start with `toc` and read a `section`.
> - For one site, use `web_crawl` to map, plan or read multiple pages. Use `web_screenshot` when the layout matters.
> - Keep the first `[meta]` line. Follow `next_action` on failure. Continue a cut-off read with `offset=next_offset` and the same view. Use `deadline_ms` on fetch and search instead of killing the command.

Restart the session after upgrading. Check the version in the MCP initialize response if it differs from `donsetch --version`. Remove old `tier` examples from saved prompts. Fetch uses `tier2="auto"` by default. Only the Hermes plugin manages the client's built-in web tools.

### Manual setup (any MCP client)

Standard MCP JSON (Claude Code, Claude Desktop, Oh My Pi, Cursor, VS Code, Windsurf, `.mcp.json`):

```json
{
  "mcpServers": {
    "donsetch": {
      "command": "donsetch",
      "args": ["mcp", "--supervised"]
    }
  }
}
```

Hermes Agent (recommended native plugin — honors `$HERMES_HOME`):

```bash
hermes plugins install dondai44423/donsetch/hermes-plugin
# or via DonSeTch's interactive setup (press Tab/W to choose replace vs keep built-in web tools):
donsetch setup connect hermes
```

The native Hermes plugin registers `donsetch_search`, `donsetch_fetch`, `donsetch_crawl`, and `donsetch_screenshot` with live schemas read directly from the `donsetch` binary, replaces Hermes's built-in `web` toolset by default (`agent.disabled_toolsets: [web]`, reversible with `/donsetch builtin-web on` or `--keep-builtin-web`), seeds an editable starter skill at `~/.hermes/skills/donsetch/SKILL.md` once (permanently staying removed if deleted), keeps binary updates **bounded to the plugin** by default (`sync_with_plugin: true`, `auto_update: false` — the binary updates when you update the Hermes plugin, never on its own; switch anytime with `/donsetch auto-update [bounded|on|off]`), and exposes `/donsetch [status|test|update|auto-update|builtin-web|browser|skill]` and `hermes donsetch ...`. If you prefer raw MCP over stdio instead of the native plugin, add to `~/.hermes/config.yaml`:

```yaml
mcp_servers:
  donsetch:
    command: "donsetch"
    args: ["mcp", "--supervised"]
```

OpenCode (`~/.config/opencode/opencode.json` — v2 uses `mcp.servers.donsetch`, v1 uses `mcp.donsetch`; `donsetch setup connect opencode` detects the right layout automatically):

```json
{
  "mcp": {
    "servers": {
      "donsetch": {
        "type": "local",
        "command": ["donsetch", "mcp", "--supervised"]
      }
    }
  }
}
```

Codex CLI & Desktop App (`~/.codex/config.toml` — honors `$CODEX_HOME`):

```toml
[mcp_servers.donsetch]
command = "donsetch"
args = ["mcp", "--supervised"]
```

Restart the client after editing its configuration. The supervised daemon (`--supervised`) restarts after a crash. `donsetch mcp` always starts the MCP server directly (use `--stdio` if you want to override `[transport] kind = "http"` in `donsetch.toml`). Without a global install, an npm launcher entry can use `"command": "npx"` and `"args": ["-y", "donsetch", "mcp", "--supervised"]` (or pass `--npx` to `donsetch setup connect`).

## HTTP transport

Requires a build with the `http` feature; see the release matrix above.

```bash
donsetch mcp --http --port 8765
```

| Endpoint | Purpose |
|---|---|
| `http://localhost:8765/mcp` | Streamable HTTP MCP |
| `http://localhost:8765/health` | Health check |

Set `DONSETCH_HTTP_TOKEN` to require bearer authentication. Set `DONSETCH_HTTP_HOST` when choosing a bind address. Keep the default loopback binding unless remote access is deliberate; configure a token before exposing the server to a network.

Browser-origin requests are restricted. `DONSETCH_HTTP_CORS` enables CORS mode and requires a token. A loopback listener also validates the request's `Host`. For session, cancellation, timeout, and transport options, use `donsetch mcp --help`.

## Browser for screenshots

Fetch, search, and crawl work with no browser installed. Screenshots need an installed Chromium-family browser: Chromium, Chrome, or Edge on Windows.

Release archives include native [Bladebro](https://github.com/dondai44423/bladebro). Updates replace the bundled copy. Set `[browser] bladebro_path` to use a separately managed build. If Bladebro is missing, run `donsetch browser install`. A running MCP server checks again on the next browser read. Set `DONSETCH_AUTO_BLADEBRO=1` to allow that download on first use. `DONSETCH_NO_AUTO_BLADEBRO=1` takes precedence. Use `donsetch browser off` to keep all reads in the local engine.

Manage tier-2 lanes, Bladebro updates, and learned per-host state (cookies, replay contracts, cached renders) interactively via **`donsetch browser manage`** (or **`donsetch settings browser`**). From scripts, use `donsetch browser reset [host]` with `--contracts` (clear stale replay contracts only), `--keep-cookies` (reset host renders/contracts while keeping cookies), or `--yes` (full reset without an interactive TTY prompt).

Stop and full reset require idle browser lanes. If a read is active, let it finish and retry. A failed stop leaves profiles in place.

### Chrome startup flags for browser reads

DonSeTch passes `BLADE_CHROME_FLAGS` to Bladebro for browser warmup, fetch and crawl. Set it in the process that starts DonSeTch, then restart MCP. Screenshots use a separate browser.

Use `--flag` or `--flag=value`. Single or double quotes group values with spaces. Backslashes are literal. DonSeTch rejects malformed input, positional arguments and switches that take over its proxy, DNS, profile, debugging or locale settings. Use `--lang` for the page language.

If your launcher already isolates Chrome inside a macOS Seatbelt sandbox and requires `--no-sandbox`, it can pass that switch through this variable. It disables Chrome’s own sandbox. DonSeTch never adds it automatically. Test the launcher with `donsetch browser warm` or **Warm Browser Lane** in `donsetch settings browser`.

### Screenshot browser

DonSeTch checks normal install locations, Playwright browser caches, and `PATH`. It does not download a browser. To choose one:

```toml
[browser]
chromium_path = "/path/to/chrome"
```

The environment equivalent is `DONSETCH_BROWSER__CHROMIUM_PATH`. Legacy `DONGHOST_CHROME` is still supported. A custom Playwright cache can be named with `browser.playwright_path` or `PLAYWRIGHT_BROWSERS_PATH`.

An external Chromium instance can provide screenshots if it shares DonSeTch’s loopback network, supports isolated contexts with per-context proxy settings, and can reach the local proxy. For containers, share the network namespace. Keep DevTools private and launch external Chrome with `--disable-quic --force-webrtc-ip-handling-policy=disable_non_proxied_udp`.

```toml
[browser]
cdp_url = "http://127.0.0.1:9222" # or ws://.../devtools/browser/...
```

The environment equivalent is `DONSETCH_BROWSER__CDP_URL`. Each capture requires a new isolated context. A one-time test confirms the browser uses the local proxy before loading the requested site. Closing the capture disposes its own target and context.

Screenshots use a throwaway profile with no signed-in cookies. `donsetch doctor` includes a browser launch check.

## Configuration

Create `donsetch.toml` under your platform's config directory:

| OS | Default file |
|---|---|
| Linux | `$XDG_CONFIG_HOME/donsetch/donsetch.toml`, or `~/.config/donsetch/donsetch.toml` |
| macOS | `~/Library/Application Support/donsetch/donsetch.toml` |
| Windows | `%APPDATA%\donsetch\donsetch.toml` |

Set `DONSETCH_CONFIG=/absolute/path/donsetch.toml` to use another file. A bare install needs none.

```toml
[fetch]
pdf_max_mb = 100
pdf_max_pages = 500
dns_cache_ttl_secs = 30

[bypass]
max_daily = 20
```

PDF extraction accepts up to `fetch.pdf_max_mb` MiB per file (default 100, range 1–4096). Download limits still apply. Each worker has a five-minute deadline and a 3 GiB memory budget. On macOS the worker checks peak resident memory every 20 ms and after parsing, so brief overshoots are possible.

`fetch.pdf_max_pages` limits pages per document (default 500, range 1–10000). `fetch.ocr_max_pages` separately limits pages sent to OCR (default 25, range 1–500). OCR uses up to four threads by default. Configure `fetch.ocr_threads` and `fetch.ocr_idle_secs` in the Fetch tab. See [PDF results](tools.md#fetch) for partial reads and errors.

Later layers win:

1. Compiled defaults.
2. Supported legacy environment names.
3. The config file.
4. `DONSETCH_<SECTION>__<KEY>` environment names.

For example, `DONSETCH_FETCH__PDF_MAX_MB=25` overrides `fetch.pdf_max_mb`. Unknown file keys and invalid values are errors, with their source named.

| Command | Purpose |
|---|---|
| `donsetch settings [tab]` | Interactive Control Center TUI for every setting plus live operational controls (Browser lanes & learned-host resets, Search health reset, Fetch page-cache clear, Proxy pool & health reset, BYOK keys/plugins, MCP setup, rules, presets); jump straight to a tab with `donsetch settings browser` / `--tab <tab>` |
| `donsetch settings set <section.key> <val>` | Validate and persist one setting to `donsetch.toml` (`get`, `reset`, `list`, `preset`, `path` also supported) |
| `donsetch browser manage` | Jump straight to the interactive Browser tab (warm/stop lanes, install Bladebro, inspect & selectively reset learned hosts) |
| `donsetch config show` | Current values and their origin |
| `donsetch config show --markdown` | Full settings reference |
| `donsetch config show --legacy` | Old environment names and their replacements |
| `donsetch status --json` | Machine-readable version, config, key, proxy, and cache state |

`DONSETCH_NO_CONFIG_FILE=1` skips the file layer; do not combine it with `DONSETCH_CONFIG`. `DONSETCH_CACHE_DIR` relocates the cache. `DONSEEK_NO_DISK_STATE=1` keeps learned state in memory.

For host policies, use [local rules](rules.md). For egress configuration, use the [proxy guide](proxies.md).

## Docker

Prebuilt multi-arch images (`linux/amd64`, `linux/arm64`) are published to GitHub Container Registry on each release:

```bash
# Stdio process for an MCP client.
docker run -i --rm --init ghcr.io/dondai44423/donsetch:latest

# Or start the streamable HTTP service.
docker run -d -p 127.0.0.1:8765:8765 \
  -e DONSETCH_TRANSPORT=http -e DONSETCH_HTTP_HOST=0.0.0.0 \
  ghcr.io/dondai44423/donsetch:latest
```

For a standalone Docker installation on a build machine, use the commands below. For repository work, follow the [development workflow](../CONTRIBUTING.md#development-workflow).

```bash
docker build -t donsetch-mcp .

# Stdio process for an MCP client.
docker run -i --rm donsetch-mcp donsetch mcp --supervised

# Or start the opt-in HTTP service.
docker compose --profile http up -d donsetch-http
```

The [compose file](../docker-compose.yml) binds HTTP to `127.0.0.1:8765`, persists the cache in a volume, and gives in-flight work a 45-second shutdown grace period. The image runs as a non-root user, includes a transport-aware healthcheck (`DONSETCH_TRANSPORT=http` probes the local HTTP port), and accepts `DONSETCH_SEARCH__SEARXNG_URL` (for an existing SearXNG/Degoog container) and `DONSETCH_BROWSER__CDP_URL` (for a Chromium container sharing its network namespace). Set the `INSTALL_CHROME=true` build argument if screenshots need Chrome inside the container.

## Build from source

**Working on the repository?** Start with the [development workflow](../CONTRIBUTING.md#development-workflow). In a server-backed checkout, run `just bin` and `just on target/fast/donsetch --version`. The release commands below are for a standalone installation on a machine that permits local builds.

Use the Rust toolchain in `rust-toolchain.toml`, Go 1.26.12 or newer, NASM, CMake and Clang/libclang. CI and the source Dockerfile pin Go 1.27.5.

| Tool | Debian/Ubuntu | macOS | Windows |
|---|---|---|---|
| Rust | `rustup` | `rustup` | `rustup` |
| Go | `golang-go` | `brew install go` | `winget install GoLang.Go` |
| NASM | `nasm` | `brew install nasm` | `choco install nasm` |
| CMake | `cmake` | `brew install cmake` | `winget install cmake` |
| Clang | `clang libclang-dev` | Xcode command-line tools | `choco install llvm` |

```bash
git clone https://github.com/dondai44423/donsetch.git
cd donsetch
cargo build --release --features ocr,http
```

Default Cargo features are empty: fetch, search, crawl, PDF, and the screenshot command. `ocr` adds ONNX and `http` adds HTTP MCP transport. OCR downloads its model, about 37 MB, on first use. Search downloads nothing.

The first build compiles BoringSSL and downloads a prebuilt V8 archive. `RUSTY_V8_ARCHIVE` can point to a local archive for an offline build. Linux PDFium archives require CREL-capable linking; `build.rs` uses the Rust toolchain's `rust-lld` or a system LLD ≥ 20. Do not force an older linker.

## Troubleshooting

| Symptom | Try |
|---|---|
| First command is downloading | Allow the one-time verified binary download to finish. Later starts use the installed copy. |
| Installed with `--ignore-scripts` or strict script policy | No extra step: run `donsetch doctor` or start Pi. DonSeTch has no install scripts. |
| `npm install -g` fails with `EACCES` | Use `npx -y donsetch doctor`, or create `~/.local/lib` with `mkdir -p ~/.local/lib`, run `npm install -g --prefix "$HOME/.local" donsetch`, then `~/.local/bin/donsetch doctor`. Add `~/.local/bin` to your shell's `PATH` for later use. |
| Package directory is read-only at runtime | The launcher downloads into your user cache automatically. `DONSETCH_BINARY` can select an existing binary; `PATH` and `~/.cargo/bin` are fallback locations. |
| Download needs a proxy | Set `HTTPS_PROXY`, `HTTP_PROXY`, or `ALL_PROXY` to an HTTP CONNECT proxy. |
| GitHub Releases is inaccessible | Set `DONSETCH_RELEASES_BASE` to a mirror with `<tag>/<asset>` paths; default installs also fall back automatically to the GitHub Releases API mirror. |
| Interrupted or throttled first-run download | Re-running resumes automatically via HTTP `Range` requests, boosts throttled multi-MB streams across parallel connections, and extracts in-process without external `tar` or `gzip`. |
| Screenshot cannot launch | Run `doctor`, install Chromium/Chrome/Edge, or set `browser.chromium_path`. |
| Search or egress is degraded | Run `doctor --deep`; inspect source status and [proxy checks](proxies.md#troubleshooting). |
| A client still runs the old binary | Restart its MCP process after updating. |
| `*.old-<pid>-<number>` files beside `donsetch.exe` (Windows) | Older versions that running MCP servers were started from. The next update or rollback after those servers exit deletes them. |

`donsetch doctor --fix` repairs mechanical problems it can identify. `--json` adds machine-readable checks. `donsetch update` (`--check`, `--force`) installs or refreshes a release; `donsetch rollback` (`--check`) restores the previous binary. A major-version update asks for explicit confirmation; `--yes` is the unattended opt-in.
