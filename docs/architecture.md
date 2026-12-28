# Architecture

How DonSeTch's four tools share one local Rust process. [Back to the README](../README.md).

## Workspace & components

The product at the root (`src/`) uses the fetch engine in `crates/fetch/`. A [test-only crate](../crates/units/modules.rs) compiles independent modules for the [edit loop](../CONTRIBUTING.md#development-workflow). CLI commands and MCP tools run the same engine; [src/spec.rs](../src/spec.rs) generates both MCP schemas and CLI flags.

| Component | Owns | Source |
|---|---|---|
| Fetch layer | Coherent client identities, carried state, strict page cache, wall classification, site interfaces, embedded V8, mined HTTP replay | [crates/fetch](../crates/fetch/README.md) |
| DonSift | HTML extraction, typed content blocks, section breadcrumbs, reading views, link handles | [src/extract](../src/extract/) |
| DonSeek | Query compilation, keyless source planning, family RRF, BM25+/RM3/LTR ranking, source ledger | [src/search](../src/search/) |
| DonTread | Site model (`map`), topic-first planner (`plan`), v5 executor & durable jobs (`run`/`resume`), digest & `pN` handles (`get`), dossier delta (`diff`) | [src/crawl](../src/crawl/) |
| DonSheet | PDFium text, paths and pixels, reading order, tables, AcroForms, optional PP-OCR | [src/pdf](../src/pdf/) |
| Browser | Throwaway Chromium screenshots, `doctor --stealth --parity` captures, and the tier-2 render lanes (owned Bladebro browsers) | [src/browser](../src/browser/), [src/fetch/browser](../src/fetch/browser/) |
| MCP | Stdio (with crash supervisor) and Streamable HTTP transports, client compatibility folding | [src/mcp](../src/mcp/) |

## Fetch: carry the client, classify the answer

![Simplified fetch routes and separate screenshot path](../assets/readme/fetch-route.svg)

An encounter checks the page cache, sends one paced request using a coherent identity and its isolated cookie jar, and classifies the response before trusting HTTP 200. When a document is walled or an empty shell, the verdict selects the cheapest honest route: another client profile, a native challenge hand-off, the site's public data interface (only when it answers the requested URL), a replayed HTTP request contract, or embedded V8.

### Eight coherent clients

`plain`, `chrome-local` (captured Chrome 156 / Linux + script-visible surfaces), `chrome` (156 / Linux), `chrome-win` (156 / Windows), `chrome-android` (149 / Android), `firefox` (151), `safari` (26.4 / macOS), and `okhttp` (5 / Android).

Each profile bundles TLS, HTTP/2 settings, header set/order, and client hints. Winners stay sticky per origin until failure; cookies and minted clearances never cross hosts or identities.

### Embedded V8: challenge mint & content lane

| Mode | Job | Output |
|---|---|---|
| Challenge | Runs a challenge page's scripts on the same wire identity | Minted credential or form navigation to spend and re-classify |
| Content | Runs an app shell's scripts against a data-plane DOM (skipped if the HTML already passes) | Assembled HTML verified against the content contract |

No browser process, CSS cascade, layout, or raster runs here. Before booting V8 on an app shell (`hydrate.rs`), Stage 0 extracts inline JSON/attribute/Apollo state directly into semantic HTML without JavaScript. When V8 runs, native ES module loading and multiplexed HTTP/2 subresource calls execute the app's bundle, `synthesize.rs` fuses verified `2xx` wire payloads into graphical or collapsed DOMs, and `mine.rs` learns `Collection`, `EntityJson`, or `HtmlFragment` request blueprints per `(host, identity, URL shape)` so sibling visits replay plain HTTP without touching V8.

Rust enforces the [V8 resource and time limits](../crates/fetch/README.md#7--engine-envelope-envelopers) outside page code. Only one V8 isolate runs per process. Up to eight concurrent transfers share one decoded-byte budget, including module loads and speculative downloads. The native cookie jar applies host, path, Secure and HttpOnly checks before exposing any cookie to scripts.

### Tier 2: one owned browser that renders

When every local route comes back a wall or an empty shell, one owned [Bladebro](../src/fetch/browser/mod.rs) browser renders that page and hands back the live DOM. The render replaces the transport only: [DonSift](../src/extract/) extracts that DOM, the wall detector reads it, and the content contract judges it exactly as it judges a served document, so a rendered challenge page is still a wall. Every answer names its transport (`browser:lane0`, or `browser:cache`) and carries the escalation trace.

- **Lanes.** One lane is one owned Bladebro browser handling one page at a time — on Unix via Bladebro's Unix-socket daemon (`cli.sock`), and on Windows via a persistent `bladebro mcp` stdio worker over WebSocket CDP (Bladebro `v4.11.0+`). Parallel calls lease separate lanes instead of stomping the same tab. A lane's data root is donsetch's own (`<cache>/browser/laneN`), seeded from an allowlist of safe UI/preference files (never importing cookies, login databases, site storage, or extensions), idle-shut after `idle_secs`, and stopped cleanly by `donsetch stop`.
- **One plan, lane-driven.** `navigate` (100% native, never blocking images/fonts/media/trackers so DataDome/Akamai stealth stays intact) → `wait` on Bladebro's own `js` condition until the page stops looking like a bot check → `see content` (the lane's read: N chars, `⚠ blocked: <vendor>`, `⚠ http: <status>`) → `eval` the DOM. Plans run over stdin on Unix (`bladebro run - --json`) and over JSON-RPC stdio on Windows so metacharacters never cross argv and target URLs stay out of process listings. Readiness is the lane's, because a check clears 2–5 s after first paint and because the lane is the thing that keeps getting better at exactly this. The wait is `optional`, so a genuinely short page is read instead of abandoned, while explicit blocking HTTP statuses (`401`/`403`/`429`/`503`) are never accepted as content.
- **No shell rule in tier 2.** A shell is a tier-1 finding — markup whose content never ran. A rendered short page is either a page (DoorDash's hero) or a check that has not cleared, and the lane's own read separates them.
- **The gate is learned, with a per-host IP-health guard.** A host's renders are recorded with what they produced (`src/state.rs`, `DomainProfile::browser`): a host whose renders never carry content stops being escalated for a 6 h cooldown; a host whose WAF tightens mid-session (explicit browser `429`, two consecutive failures after previously working, or a local block/429 burst) enters a progressive per-host IP-health backoff (15 m → 6 h) that pauses both escalations and background probes; a host where local reads keep walling with no proven harvest rung and a render worked goes **browser-first** (when a proven harvest rung exists, tier 1 always spends it first); and the local attempt always reserves the lane's start plus the floor so a slow local wall cannot crowd out the escalation.
- **Render freshness.** Repeat renders of the same URL in the same locale refine the host’s reuse window from observed text changes. Changing or clearing a requested locale restarts the lane and repeats the proxy check before navigation.
- **Harvest: the render's wire, proven before it is trusted.** Across Linux, macOS, and Windows, a passive DevTools sensor on the warm lane (`cdp.rs`; Network domain only — no Runtime, no Debugger, no injected script; discovers the DevTools port from `<lane_home>/logs/chrome-last-launch.log` or the persistent worker's launch log and reads JSON bodies on `Network.loadingFinished`) records the requests and JSON bodies that assembled the page. Two rungs come out of it: the lane's **cookie jar** (read over CDP), imported for the identity the local engine would present next, and a **`MinedContract`** built by the same `mine::mine` the V8 lane uses. Neither is trusted on the browser's word: cookies are kept only if a plain request carrying them comes back as anything but a challenge (otherwise they are forgotten), and a contract is stored for a replay that re-checks its shape on every use, refuses a list that has the page itself among its entries (a navigation menu), and drops the contract on a break. After each render, the lane verifies document ownership (`nav_events`) and parks the tab on `about:blank` while keeping Chrome warm for Pass-2 reloads and subsequent calls.
- **Never driven by donsetch.** donsetch sends the plan and judges what comes back. A check the lane clears by itself is the lane's stealth, inherited rather than implemented here; a page that still shows a wall is reported as one, and `donsetch browser off` removes the tier from the system.

### State & caching

- **Fetch state (`<cache>/donsetch/v5/state.json`):** up to 4,096 LRU origins holding identity scores, vendor priors, sticky routes, pacing timestamps, cookies, credentials, mined contracts, and cache trust, merged under a file lock (`DONSEEK_NO_DISK_STATE=1` keeps state in memory; [setup guide](setup.md#configuration)).
- **Page cache (`pages/`):** verified HTTP 200 responses keyed by identity, egress (including [proxy DNS mode](proxies.md#who-resolves-the-destination)) and URL. Repeat reads revalidate conditionally; unvalidated `max-age` reuse must be earned via unchanged checks, caps at 60 s, and distrusts lying origins for 7 days.
- **Rendered pages** in `<cache>/browser/renders/` are keyed by URL and locale. Up to 256 snapshots share a 64 MiB budget. A cache hit reports `browser:cache` and `rendered_age_ms`. Revalidation and `since_last` request a live read. A full browser reset clears the snapshots after all lanes stop.
- **Product history:** tracks page fingerprints separately for `since_last` diffs. No login credentials or imported browser sessions are ever stored.

## Search: rank verified source answers

1. **Understand:** compile identifiers, query shape, operators, date windows, and explicit BCP-47 `lang`.
2. **Plan:** spend a 6-request budget across package registries, first-party APIs, dated feeds, and general indexes.
3. **Admit:** veto excluded `-term` hits, off-scope URLs, redirect wrappers, SERPs, and near-duplicates.
4. **Merge:** fuse across measured independent index families (`bing`/`ddg`/`yahoo` count as one family).
5. **Rank:** score with field BM25+, anchored RM3 expansion, and an offline-gated 22-feature linear ranker (active on `code`, `howto`, and `shopping`; fusion elsewhere). Search loads no ONNX runtime and downloads no model.
6. **Report:** attach source census, evidence snippets, completeness, and retrieval confidence; cache merged sets only at `high` confidence.

Google's default adapter (`google-cse`) uses the public search-element bootstrap + JSONP contract over native HTTP (1-hour version/OS/route-keyed token cache; 2 requests cold, 1 warm; quota responses rest the lane without rotating identity or egress; `google_wml.rs` stays offline for historical fixtures).

## Crawl: model, plan, execute, digest

1. **Model (`map`):** builds a deterministic site model (`llms.txt` APIs/links → sitemaps → feeds → seed/hub links) with structural templates, hub-depth sections, `(section, template)` families, site-supplied link labels, and a cached host dossier (`<cache>/crawl/dossier/<host>.json`, v4) — without fetching content pages.
2. **Plan (`plan`):** allocates `max_pages` across named `focus` topics first, then section/family breadth, then family members plus reserves, recording each row's reason and token estimate.
3. **Execute (`run` / `full`):** starts with one request per unproven host and allows bounded parallel reads on healthy hosts without a crawl delay through the shared v5 `Fetcher` and `Governor`, persisting every completed page to `<cache>/crawl/jobs/<id>.json` for idempotent `resume`. On a direct lane, a classified bot wall (`challenge` or `blocked`, never `auth`/`paywall`) receives at most one capped tier-2 Bladebro escalation per host (recovering seed links or rendering + harvesting state for tier-1 follow-ups); if the browser also hits a wall or a later page still walls, the host circuit breaker halts immediately instead of rendering page by page.
4. **Digest & delta (`get`, `diff`):** returns a site brief, boilerplate-stripped cards, and `pN` handles expandable offline via `crawl get pN` (or JSONL `donsetch.crawl.page` v3 via `--dataset`). `crawl diff` combines the dossier's `ChangeContract` and per-URL fingerprints to fetch only changed/new pages and report removed URLs.

## Extraction, PDF & screenshots

- **DonSift** converts HTML into typed blocks with section breadcrumbs (preserving fenced code blocks, tables, and blockquotes across both general pages and structured documentation adapters), strips navigation furniture, and projects `must_contain`, `focus`, `toc`, `section`, or `since_last` views.
- **DonSheet** runs fetched PDFs in up to two child processes with input, output, CPU, memory and rendering limits. Timeout or cancellation kills the worker and releases capacity after it exits. The reader aligns PDFium text and drawn borders before classifying tables and paragraphs. It renders pixels on demand for layout and forms, and loads PP-OCR (`ocr` feature) for scans or broken text layers.
- **Screenshots** launch an isolated Chromium browser to return PNGs and never share state with fetch, search, or crawl.

See [tools.md](tools.md) for caller contracts and [crates/fetch/README.md](../crates/fetch/README.md) for fetch internals.
