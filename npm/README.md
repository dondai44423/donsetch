![DonSeTch — The web. On your terms.](https://raw.githubusercontent.com/dondai44423/donsetch/master/assets/readme/masthead.webp)

# DonSeTch

**The web tools your agent needs.** Search, fetch, crawl, and screenshot from one local Rust binary. No required API keys or accounts.

[![Release](https://img.shields.io/github/v/release/dondai44423/donsetch?style=flat-square&labelColor=171719&color=e52b31)](https://github.com/dondai44423/donsetch/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/dondai44423/donsetch/ci.yml?branch=master&style=flat-square&labelColor=171719&color=e52b31&label=build)](https://github.com/dondai44423/donsetch/actions/workflows/ci.yml)
[![Stars](https://img.shields.io/github/stars/dondai44423/donsetch?style=flat-square&labelColor=171719&color=e52b31)](https://github.com/dondai44423/donsetch/stargazers)

[![Sponsor DonSeTch](https://img.shields.io/badge/Sponsor%20DonSeTch-e52b31?style=for-the-badge&logo=githubsponsors&logoColor=white)](#sponsorship)

[Full README](https://github.com/dondai44423/donsetch#readme) · [Setup](https://github.com/dondai44423/donsetch/blob/master/docs/setup.md) · [Tools](https://github.com/dondai44423/donsetch/blob/master/docs/tools.md) · [Proxies](https://github.com/dondai44423/donsetch/blob/master/docs/proxies.md) · **[Sponsor](#sponsorship)**

## Install

```bash
npm install -g donsetch
donsetch setup
```

The first `donsetch` command downloads a release binary [verified against the SHA-256 checksum published on npm](https://github.com/dondai44423/donsetch/blob/master/SECURITY.md#verify-a-release) (including the native Bladebro tier-2 companion) and opens the interactive agent setup UI. There are no install scripts to approve, including with npm, pnpm, or bun. No Rust build tools needed. Linux, macOS, and Windows are supported; [the setup guide](https://github.com/dondai44423/donsetch/blob/master/docs/setup.md) lists platform requirements and OCR availability.

**macOS** builds can arrive after Linux and Windows. If an older updater reports a missing checksum for a delayed Mac download, use `npm install -g donsetch@latest` once the Mac archive appears. The new launcher checks the Mac checksum for that exact release.

| Platform / Agent | Install or connect |
|---|---|
| **Interactive Agent Setup** *(all supported agents)* | `donsetch setup` |
| **Hermes Agent** *(native plugin)* | `hermes plugins install dondai44423/donsetch/hermes-plugin` *(or `donsetch setup connect hermes`)* |
| **OpenCode** *(`~/.config/opencode/opencode.json`)* | `donsetch setup connect opencode` |
| **Oh My Pi (`omp`)** *(`~/.omp/agent/mcp.json`)* | `donsetch setup connect omp` |
| **Pi** *(native extension)* | `pi install npm:donsetch` *(or `donsetch setup connect pi`)* |
| **Claude Code / Desktop** | `donsetch setup connect claude-code` / `claude-desktop` |
| **Codex (CLI & Desktop)** *(`~/.codex/config.toml`)* | `donsetch setup connect codex` |
| **DeepSeek Harness** *(native plugin)* | `dsh plugin --profile web add github:dondai44423/donsetch-dsh` |
| **Homebrew** *(macOS / Linux)* | `brew tap dondai44423/donsetch && brew install donsetch` |
| **Docker** *(GHCR, amd64/arm64)* | `docker run -i --rm --init ghcr.io/dondai44423/donsetch:latest` |

A read-only global package uses your user cache automatically. Windows releases include the Visual C++ runtime beside the binary; no administrator runtime setup is required.

## Connect your agent

Run **`donsetch setup`** in your terminal to pick your AI agent interactively, or run **`donsetch setup connect <agent>`** (`hermes`, `opencode`, `omp`, `pi`, `claude-code`, `claude-desktop`, `codex`, `cursor`, `all`). Run `donsetch setup test` to verify the live MCP handshake.

For manual setup in any MCP client, run `donsetch setup snippet [agent]` or add this to your client's config (Claude Code, Claude Desktop, Oh My Pi, Cursor, `.mcp.json`):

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

For **Hermes Agent** (native plugin via `hermes plugins install dondai44423/donsetch/hermes-plugin` or `donsetch setup connect hermes`), **OpenCode** (`opencode.json`), **Codex** (`~/.codex/config.toml`), or **HTTP transport** (`donsetch mcp --http --port 8765`), run `donsetch setup snippet` or see the [setup guide](https://github.com/dondai44423/donsetch/blob/master/docs/setup.md#connect-your-agent-mcp-over-stdio).

## Four tools

| Tool | What it returns |
|---|---|
| `web_fetch` | Pages, PDFs, and site records as Markdown, or just the passages you need. Batches up to 12 URLs. |
| `web_search` | Keyless ranked sources and evidence snippets; optional paid providers. |
| `web_crawl` | A site model, previewable plan, or bounded crawl with an evidence digest, `pN` handles, and resumable job. |
| `web_screenshot` | An inline PNG through an installed Chromium-family browser. |

**DonSeTch can read pages without a browser.** It uses HTTP and runs JavaScript in embedded V8 when needed. When a site blocks the local reader or returns an empty page shell, DonSeTch can render the page in the bundled Bladebro browser. Run `donsetch browser off` to disable browser fallback. A successful read can reveal a data request that later visits replay over HTTP. Search runs without a browser or model download. Screenshots use a separate browser session.

Choose `must_contain` for phrase checks, `focus` for relevant passages, or `toc` then `section` for one part of a long page. These views work on PDFs too. Login gates, bot walls, and incomplete sources remain explicit outcomes.

> **What to expect from keyless local search:** Public search engines rate-limit aggressively, so individual engines will periodically go into cooldown or fail after use and need time to recover. Don't expect every engine to stay healthy all the time—DonSeTch routes around cooled-down engines and still produces usable results most of the time, enough for nearly all everyday work. Heavy, sustained research sessions can put every local engine into cooldown at once; for that workload, add a [search provider / self-hosted SearXNG](https://github.com/dondai44423/donsetch#optional-keys) or a proxy pool in `donsetch settings`.

**DonSeTch vs. paid Firecrawl Cloud:** in my agent-run field test, DonSeTch came out ahead on fetching and focused crawling—faster reads, better topic selection, and much smaller responses with handles to read more. Firecrawl had better search relevance. I chose cloud after internal self-hosted testing favored DonSeTch; those earlier runs aren't published. [Full results, specific issues, environment and settings](https://github.com/dondai44423/donsetch/blob/master/docs/firecrawl-comparison.md).

## Use the terminal

```bash
donsetch search "rust async cancellation" --intent code
donsetch fetch https://docs.python.org/3/library/asyncio-task.html --focus "cancel a task"
donsetch crawl https://docs.python.org/3/ --mode map --topic asyncio
donsetch screenshot https://example.com --out page.png
donsetch settings                                  # Interactive Control Center TUI (keys, proxies, rules, presets)
donsetch settings preset slow-network              # Sequential search + 15s timeout for slow links
```

CLI and MCP share the same engine. All four tool schemas fit in about 2,000 tokens.

## Optional proxies and keys

```bash
donsetch proxy add 'socks5://user:pass@proxy.example:1080'
donsetch proxy check
donsetch proxy fetch on
```

Restart MCP after changing the pool. Search uses configured pool lanes; crawl starts direct before spreading across lanes; fetch uses the pool only when enabled. Environment proxies are a separate route setting. [Proxy setup and routing details](https://github.com/dondai44423/donsetch/blob/master/docs/proxies.md).

Paid search providers and Bright Data Web Unlocker are optional. [Provider/plugin guide](https://github.com/dondai44423/donsetch/blob/master/docs/tools.md#optional-search-providers) · [Bright Data zones and keys](https://github.com/dondai44423/donsetch/blob/master/docs/brightdata.md).

## Need help?

Run `donsetch doctor --deep` for live network/provider checks and `doctor --fix` for mechanical repairs. If a global npm install fails with `EACCES`, try `npx -y donsetch doctor` or use a user-owned npm prefix. `DONSETCH_BINARY` selects an existing binary for both CLI and Pi; `DONSETCH_RELEASES_BASE` selects a release mirror.

[Install troubleshooting](https://github.com/dondai44423/donsetch/blob/master/docs/setup.md#troubleshooting) · [Issues](https://github.com/dondai44423/donsetch/issues) · [Changelog](https://github.com/dondai44423/donsetch/blob/master/CHANGELOG.md)

## Support the project

Useful in your toolkit? [Star DonSeTch](https://github.com/dondai44423/donsetch). Contributions and reproducible bug reports are welcome.

[![Support on Ko-fi](https://ko-fi.com/img/githubbutton_sm.svg)](https://ko-fi.com/G5Y624N5RE)

### Sponsorship

| Option | Price | What's included |
|---|---:|---|
| **Sponsor** | **$99/month** | Linked banner and short description near the top of the GitHub README (5 active slots max). |
| **Integration Partner** | **$599 upfront**, then **$99/month** *(month 4+)* | Everything in Sponsor for your first 3 months, one scoped native BYOK integration (built, tested, `doctor`-checked, and documented with you), plus 1 optional contextual CLI mention (`DONSETCH_NO_SPONSOR=1` opt-out). |

Email [bhandaribishesh879@gmail.com](mailto:bhandaribishesh879@gmail.com) with your product URL, banner (if you have one), and whether you want a Sponsor slot or an Integration Partner scope check. We'll confirm scope/availability and share PayPal details (GitHub Sponsors payouts are not available in my region yet).

Prepay to lock the current rate against future price rises: **6 months for $495** (1 month free) or **12 months for $990** (2 months free). One-time support is welcome at any amount through Ko-fi above.

[Full sponsorship details](https://github.com/dondai44423/donsetch#sponsorship) · [AGPL-3.0-only](https://github.com/dondai44423/donsetch/blob/master/LICENSE) · Built by Dondai and contributors.
