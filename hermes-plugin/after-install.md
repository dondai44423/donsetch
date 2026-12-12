# DonSeTch Installed

Native DonSeTch web tools are ready in Hermes Agent:

- **`donsetch_search`** — keyless multi-source web search
- **`donsetch_fetch`** — browserless Tier-1 + owned Tier-2 page & PDF reader (`focus`, `toc`, `section`, `since_last`)
- **`donsetch_crawl`** — site-model crawler (`map`, `plan`, `full`, `diff`, `get`)
- **`donsetch_screenshot`** — isolated Chromium PNG screenshots returned directly to vision models

### Quick commands
- `/donsetch status` — inspect binary, daemon, built-in web mode, and skill state
- `/donsetch test` — run a live MCP handshake self-test
- `/donsetch builtin-web on` — re-enable Hermes's built-in `web_search`/`web_extract` alongside DonSeTch (replaced by default)
- `hermes plugins auto-update on` — keep this plugin auto-updated alongside DonSeTch's daily binary updater

If `donsetch` is not installed yet, the plugin automatically downloads the SHA-256 verified release binary on first tool use.
