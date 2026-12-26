# DonSeTch for Hermes Agent

Native [Hermes Agent](https://github.com/NousResearch/hermes-agent) plugin for **[DonSeTch](https://github.com/dondai44423/donsetch)** — keyless local web search, browserless + Tier-2 page/PDF fetching, site-model crawling, and screenshots in one local Rust binary.

## Install

```bash
hermes plugins install dondai44423/donsetch/hermes-plugin
```

Or from DonSeTch's interactive setup (lets you choose whether to replace or keep Hermes's built-in web tools):

```bash
donsetch setup
# or one command:
donsetch setup connect hermes
```

Zero Python dependencies and zero API keys. If `donsetch` is not already installed, the plugin downloads the official SHA-256 verified GitHub Release binary on first tool use.

> [!TIP]
> **Why replace Hermes's built-in web tools?** Setup takes 1–2 minutes and scored **8.6 / 10 vs. 4.8 / 10** against Hermes's built-in `web_search` / `web_extract` in a head-to-head test across 3 searches and 10 live targets (winning search ranking, Cloudflare/DataDome stealth, live freshness, structured Reddit/GitHub/StackOverflow output, and token efficiency). **[Read the full head-to-head report →](https://github.com/dondai44423/donsetch/blob/master/docs/hermes-comparison.md)**

## What it provides

- **Four native tools (`toolset: donsetch`):** `donsetch_search`, `donsetch_fetch`, `donsetch_crawl`, `donsetch_screenshot` — schemas are read dynamically from your `donsetch` binary so new parameters appear automatically with zero plugin maintenance.
- **Replaces Hermes's built-in web tools cleanly (reversible):** disables Hermes's built-in `web` toolset (`agent.disabled_toolsets: [web]`) by default so the model sees only DonSeTch's 4 tools with zero overlap. Toggle anytime with `/donsetch builtin-web on` (or `--keep-builtin-web` / interactive toggle in `donsetch setup`).
- **Editable starter skill:** seeds `~/.hermes/skills/donsetch/SKILL.md` once so the agent asks whether you want a personal research workflow skill or want to delete the skill permanently. Deleting it keeps it gone forever.
- **Bounded updates by default:** the binary does **not** auto-update on its own (`auto_update: false`, `sync_with_plugin: true`). Updating the Hermes plugin (`hermes plugins update donsetch` or `hermes plugins auto-update on`) automatically syncs the plugin-managed `donsetch` binary to the matching release. Prefer independent daily background binary updates or manual-only updates? Toggle anytime with `/donsetch auto-update [bounded|on|off]`.
- **Commands:** `/donsetch [status|test|update|auto-update|builtin-web|browser|skill]` and `hermes donsetch ...`.

## Disclosures

- **Binary download (opt-out via `auto_install: false`):** when `donsetch` is missing (or when a plugin update advances the plugin-managed binary under `sync_with_plugin: true`), downloads the GitHub release archive over HTTPS and checks it against the SHA-256 pin in the matching npm registry version before installing in the plugin data directory. For a deferred Mac build, the plugin checks the additional npm checksum against the same version and source commit. Externally installed binaries (`npm`, Homebrew, `binary_path`, `DONSETCH_BINARY`) are never overwritten automatically.
- **Local daemon:** spawns one persistent `donsetch mcp --supervised` process lazily on first tool call and stops it on plugin unload or process exit.
- **Config & starter skill:** on first load, optionally adds `web` to `agent.disabled_toolsets` (`replace_builtin_web`, default `true`) and writes `~/.hermes/skills/donsetch/SKILL.md` (`seed_starter_skill`, default `true`), both tracked once in plugin state so later user edits or deletions are always respected.
- **Network calls:** web operations run directly from the local `donsetch` binary with no telemetry or required accounts.
