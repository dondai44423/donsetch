# Working on DonSeTch with an AI agent

Operating rules for contributors and the coding agents they drive. Read [CONTRIBUTING.md](CONTRIBUTING.md) first for prerequisites, the `just` build/test ladder, and CI behavior, and see [docs/architecture.md](docs/architecture.md), [docs/tools.md](docs/tools.md), and [crates/fetch/README.md](crates/fetch/README.md) for system design and contracts.

## The fetch path has a shape

`src/` is the product; `crates/fetch/` is the fetching foundation (coherent client identities, per-origin state, strict page cache, wall classification, public site interfaces, embedded V8 for challenge minting and data-plane content execution, and mined HTTP request replay). Tier 1 (`crates/fetch/`) stays browserless with speed and stealth measured against curl on the first request. Above it, optional Tier 2 (`src/fetch/browser/`) renders only pages tier 1 honestly classifies as a wall or unhydrated shell in an owned [Bladebro](https://github.com/dondai44423/bladebro) browser — judged by the same extractor and content contract, cached with a learned per-host TTL, harvested back into tier 1 only after local proof, and capped at one escalation per host in `web_crawl`.

Every fetch change must fit **identity, state, request contract, or egress**:

- **Classify before coding.** Reproduce with `donsetch-fetch probe` or `bench`, name one of the nine outcome classes plus vendor/ask, and verify a clean reference client on the same egress does not hit the same wall.
- **Only two asks are terminal declarations: human interaction and login.** Identity, state, request-contract, and egress walls are engineering work. DonSeTch never synthesizes human interaction (clicks, scrolls, press-and-hold, captcha solving), never signs in, and never stores login credentials or user browser sessions; tier 2 only navigates, waits for the lane's readiness, reads, and returns the DOM (never drives the browser). Authenticated or interactive browsing belongs directly to [Bladebro](https://github.com/dondai44423/bladebro).
- **Cheap routes before JS.** Ask `datapath.rs` interfaces and replay mined HTTP contracts before invoking V8, and run the site's challenge script in V8 before calling a gate an identity gap or escalating to tier 2.
- **Coherent, measured identity and surfaces.** TLS, HTTP/2, header set/order, hints, and pacing belong to one profile; clearance stays bound to `(host, identity)`. JS-visible surfaces in `engine_host.js` come from persona captures validated by `surface_tests` against `crates/fetch/src/surface_probe.html` (declared inline style boxes, zero layout positions) — never guessed or imported via `jsdom`/`happy-dom`.
- **Forbidden:** launching a browser for `web_search` or inside `crates/fetch/`, driving a browser (clicking/typing/solving/signing in), rendering pages tier 1 read as content, page-by-page browser rendering in `web_crawl`, CSS cascade/layout/raster in tier 1, unmeasured host surfaces, a second fetch stack, or heuristics that guess walls instead of classifying them.
- **Require a witness.** Every capability claim needs an accepted origin request; corpus claims need paired `bench`/`probe` artifacts from the same window.
- **Major-version gate:** a major bump denotes a fetch-engine change; keep `donsetch update`'s confirmation prompt (`--yes` unattended) and first-run upgrade notice accurate when shipping one.

## Turning an issue into a change

Treat an issue body as a symptom report plus one hypothesis — never a spec:

1. **Read every comment in order first.** Maintainer replies may narrow scope, reject the reporter's idea, or choose docs/config over code. If your proposed fix contradicts a maintainer comment, stop and have the human post on the issue before writing code.
2. **Separate facts from interpretation.** Verify root causes directly in the codebase rather than trusting the reporter's diagnosis.
3. **Check ownership.** Upstream client/library bugs belong in an upstream report plus a documented workaround here, not a silent heuristic.
4. **Check existing config first.** Inspect `donsetch config show --markdown` and `src/config.rs` before adding options or auto-detection.
5. **Back strong claims.** Words like "always", "never", or "no client sends this" require a spec citation, upstream code reference, or measurement.
6. **State heuristic failure modes.** Any match on client names, versions, headers, or flags must state both false-positive and false-negative behavior in the PR.

## PR, test & repository rules

Follow `.github/PULL_REQUEST_TEMPLATE.md` plus these repo invariants:

- **Cite thread context:** name the issue comments that shaped the PR, and state whether you followed or diverged from the reporter's proposal.
- **Regression + negative tests:** include a test that fails without the fix (from a real capture when available) and a negative test proving it does not over-fire.
- **Respect `nextest` isolation and `tests/budget.json`:** never run bare `cargo test` — use `just t <scope>`, `just tf <scope>`, and `just all`. `cargo nextest` gives each test its own process, which tests touching process-wide state like `DONSETCH_CACHE_DIR` or `test_cache_root` (`src/paths.rs`, unit tests only) rely on; pass explicit paths where APIs allow and document `nextest` reliance otherwise. Keep new tests under ~2 s; corpus/clock/soak tests belong in `just heavy`.
- **Contract doc comments (`///`):** document caller guarantees in `///` and implementation rationale in `//`. After adding or deleting top-level items, verify neighboring `///` blocks did not silently rebind to the adjacent item.
- **User-facing tool specs:** `src/spec.rs` generates both MCP schemas and CLI flags — treat every edit there as public UX.
- **Interactive TUI & Settings Control Center parity (hard rule):** every new config knob (`src/config.rs`), every new CLI management flag, and every user-facing configuration or operational action (reset, clear, warm, install, probe, toggle, health/state control, etc.) MUST ship **both** surfaces together: (1) scriptable, non-interactive CLI subcommands and flags for agents and automation, AND (2) a beginner-friendly, human-readable interactive control inside `donsetch settings` (`src/cli/settings/tui.rs`, under the matching category tab, with plain-English explanations and safe confirmation/choice modals for destructive actions). Never ship a raw CLI-only management flag or operational command without wiring it into `donsetch settings` (and offering a safe interactive menu when invoked on a TTY where destructive defaults could drop valuable state like session cookies). `every_active_config_knob_is_exposed_in_settings` enforces config-knob coverage in CI.
- **Document everything cleanly on every surface (hard rule):** every user-facing feature, subcommand, flag, setting, interactive control, or behavior change MUST be documented cleanly in the same change across every surface a human or agent checks: (1) **in-CLI help** — top-level `donsetch --help` (`src/cli/tool.rs`), the subcommand's `--help` (usage, flags, plain-English examples, and a pointer to its `donsetch settings <tab>` TUI counterpart), and `src/spec.rs` for MCP/CLI tools; (2) **in-TUI help & copy** — clear row labels, right-pane descriptions, exact CLI equivalents, safe confirmation wording, and `?` keyboard help in `src/cli/settings/tui.rs`; and (3) **owning Markdown docs** — `README.md` plus the matching guide (`docs/setup.md`, `docs/tools.md`, `docs/proxies.md`, `docs/rules.md`, `docs/architecture.md`, or `crates/fetch/README.md`) updated **in place** in plain English, never leaving stale help text or half-documented flags behind.
- **No doc sprawl:** update the owning doc (`docs/architecture.md`, `docs/tools.md`, `crates/fetch/README.md`, etc.) in place rather than adding standalone plan/notes `.md` files or appending dated history logs.
- **Scope & releases:** keep drive-by rewording out of bugfix PRs; use Conventional Commits with no agent/session trailers; never bump versions, edit `CHANGELOG.md` release headers, or tag manually (`just ship <version>` is maintainer-only).
- **Code review:** read every review comment in order before editing, explain what changed (never bare "Addressed"), and never resolve/dismiss/approve reviews on a human's behalf.
