# DonSeTch Installed

Native DonSeTch web tools are ready in Hermes Agent:

- **`donsetch_search`** — keyless multi-source web search
- **`donsetch_fetch`** — browserless Tier-1 + owned Tier-2 page & PDF reader (`focus`, `toc`, `section`, `since_last`)
- **`donsetch_crawl`** — site-model crawler (`map`, `plan`, `full`, `diff`, `get`)
- **`donsetch_screenshot`** — isolated Chromium PNG screenshots returned directly to vision models

### Quick commands
- `/donsetch status` — inspect plugin/binary version, daemon, built-in web mode, update policy, and skill state
- `/donsetch test` — run a live MCP handshake self-test
- `/donsetch auto-update [bounded|on|off]` — control binary updates (default: **bounded** — updates only when you update this Hermes plugin)
- `/donsetch builtin-web on` — re-enable Hermes's built-in `web_search`/`web_extract` alongside DonSeTch (replaced by default)
- `hermes plugins update donsetch` — update both the plugin and its managed `donsetch` binary together

If `donsetch` is not installed yet, the plugin automatically downloads the SHA-256 verified release binary matching this plugin's version on first tool use.
