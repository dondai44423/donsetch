# Changelog

## [5.9.3] - 2026-12-31

### Fixed

- Fetch marks unfinished lists as partial and suggests an interactive browser when every item matters. Bladebro can try one taller view without scrolling (#555).
- Fetch waits for loading results and recovers product cards when filters dominate the page. Unreadable results return an error instead of a successful empty list (#556).
- Running MCP servers detect a newly installed Bladebro on the next browser read (#557).
- Redirects preserve secure cookie protections across changes of protocol.

## [5.9.2] - 2026-12-30

### Fixed

- `web_fetch` accepts quoted booleans (`"true"`, `"false"`) for `links` (#549).
- Tracking frames inside `<noscript>` no longer prevent browser fallback on Gemini API docs (#550).
- MCP errors list accepted parameter names or the expected type, choices or size limit (#551).
- `web_fetch` returns posts on LessWrong and Alignment Forum instead of site settings (#552).
- `web_fetch` flags partial reads when embedded data contains substantially more of the same article or product description. Extracted text stays intact and missing phrases remain `unverified` (#553, #554).

Thanks to Marco Giamberduca (@MarcoG57) for all five fixes.

## [5.9.1] - 2026-12-29

### Fixed

- **Fetch synthesis, hydration, replay & wire reliability:**
  - Refused untitled records made mostly of identifiers, boolean config blobs, HTTP 200 GraphQL/REST error payloads, and UUID/ID-only scaffolding arrays when building pages from API replies or inline state, letting pages such as X escalate cleanly to the browser instead of serving raw identifiers (#548, thanks to Marco Giamberduca, @MarcoG57).
  - Hardened transcript fusion and HTML fragment replay: kept the highest-scoring section, refused wall/login/outage fragments and full-page HTML replays, recognized single-quoted `type='password'` login gates, and preserved technical docs parameter tables while still stripping WAF quota dumps.
  - Preserved RFC 6265 cookies across `http` → `https`, apex → `www`, and same-site subdomain redirect hops without leaking host-only or cross-site cookies, rejected `__Secure-`/`__Host-` cookies from plain HTTP hops, guarded negative/extreme `Cache-Control: max-age` and `Age` headers against overflow, replaced remaining raw `eprintln!` calls in `donsetch-fetch` (enforced via `clippy::print_stderr = "deny"`), made `document_text_len` iterative while reusing the parsed DOM, and cancelled in-flight V8 prefetch transfers on early exit without allocating an extra Tokio runtime.
- **Browser tier & bypass cache:**
  - Preserved live post-wait HTTP error statuses (`403`, `404`, `429`, `502`, `503`) from browser snapshots instead of rewriting error pages to `200 ContentOk` and caching them.
  - Separated `see` and `eval` artifact parsing so spilled previews or inline HTML text cannot shadow inline DOM output or delete Chrome profile or lane-management files (`proxy.stamp`, `last-used`, `profile/`).
  - Made persistent `bladebro mcp` lanes cancel-safe so cancelled, timed-out, or desynchronized exchanges cleanly tear down and respawn the worker instead of serving stale replies.
  - Made bypass cache timestamp refreshes and writes atomic so concurrent readers cannot observe truncated JSON files and fire duplicate requests.
- **PDF layout & OCR:**
  - Fixed connected-component extraction in pixel-fused PDF layout (`InkMask::components`) so multi-row visual blocks preserve their full vertical bounds and exact pixel area instead of collapsing to 1-pixel height with double-counted area.
  - Fixed automatic OCR script selection to pick the highest-confidence non-empty recognizer (`en`, `zh`, `deva`) instead of unconditionally locking low-confidence Devanagari output.
- **Extraction & MCP `web_fetch`:**
  - Matched `<number> <magnitude> <currency>` phrases bidirectionally in `must_contain` and `focus` (e.g. `15 million euros`, `500k USD`, `15M€`, `2 billion dollars`) without letting adjacent amounts consume the next currency symbol.
  - Made `tier2="force"` bypass YouTube, search-prewarm, Reddit-expand, and browser render caches, and stopped `since_last` and explicit `lang` fetches from serving stale search-prewarm bodies.
  - Kept change banners and `changed`/`changed_sections` metadata out of `must_contain` probes and resumed (`offset > 0`) pagination chunks.
  - Marked truncated Hacker News threads (>150 comments) and RSS/Atom/JSON feeds (>60 items) as partial so missing `must_contain` phrases stay `unverified` instead of false `no_match`, and stripped `<script>`/`<style>` subtrees inside CDATA feed descriptions.
- **Search, crawl & interactive TUI:**
  - Fixed search ledger token leaks across budget-capped, deferred wave-2, cached, late, and env-proxied lanes, and stopped persisting transient in-flight `reserved` counts to disk.
  - Budgeted all physical requests for cold `parallel-mcp` handshakes (3 requests) and expired-session retries so concurrent search lanes do not fail with unexpected `budget-skipped` errors.
  - Fixed `crawl diff` to verify scope filters, `max_pages` coverage, and sitemap `<lastmod>` trustworthiness before short-circuiting as unchanged.
  - Kept hosts whose crawl seed required Tier-2 browser recovery on single-flight pacing instead of bursting concurrent direct HTTP requests into a bot wall, and decayed persisted crawl governor penalty boxes by file age without resetting untouched host ages on save.
  - Stopped `relative_window` from mapping forward-looking queries (`next 3 days`) to past news windows or overflowing on large numbers; matched search definition/download cues on whole words so `undefined` does not disable dictionary penalties; excluded locally `paced` engines from failing in `search --doctor`; made RSS/news XML entity decoding linear-time and tag/namespace parsing exact (including XML-namespaced sitemaps and 7-hash Markdown lines); and ignored unrecognized ANSI escape sequences in the settings TUI instead of mapping them to `Esc`.

## [5.9.0] - 2026-12-28

### Fixed

- Removed Windows PE heuristics that triggered antivirus Trojan false positives (#547): replaced undocumented `NtResumeProcess` and suspended child spawns with documented Win32 `PROC_THREAD_ATTRIBUTE_JOB_LIST` and `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` startup attributes, switched browser profile seeding from a credential-database denylist to a strict safe-file allowlist, and embedded full `VS_VERSION_INFO`, an `asInvoker` `RT_MANIFEST`, and ASLR/DEP flags directly in `donsetch.exe` (verified by release PE gates). The npm launcher now shows a SHA-256 verification hint when Windows security software blocks `donsetch.exe`.
- Replaced the temporary single-command Windows browser workaround with persistent warm `bladebro mcp` lanes over WebSocket CDP. Windows now has full parity with Linux and macOS for warm browser reuse, passive CDP network sensing, `MinedContract` replay harvesting, CDP cookie extraction, `nav_events` page-ownership checks, tab parking, and warm Pass-2 reloads.
- Improved keyless search accuracy on current-state, exact-error, and specific technical queries: extracted lead dates from snippets, ranked fresher sources higher on current-state queries (`current`, `latest`, `earnings`, `release date`, `best price`, recent years) with a 5-minute cache TTL, enforced quoted error phrases and explicit exit/error codes across both fusion and learned ranking, skipped `site:docs.<tool>` rewrites on diagnostic error queries, and suppressed bare homepages, bilingual dictionary hits, and `/downloads` portals on specific multi-term queries.
- Preserved fenced code blocks, Markdown tables, and blockquotes in documentation sites handled by the docs-outline adapter (MkDocs, Docusaurus, Sphinx, Antora), fixing flattened code examples on sites such as HTTPX and uv. Crawl digests now omit repeated site-outline link sidebars and deduplicate repeated link-only navigation lists so more digest budget goes to actual code and prose.

### Dependencies

- Updated bundled and auto-installed Bladebro from 4.9.1 to 4.11.0 across all five release platforms.

## [5.8.7] - 2026-12-27

### Fixed

- Proxies that require the CONNECT hostname to match the TLS server name can now resolve destinations. Enable `proxy.remote_dns` only when all selected proxies block private DNS answers. Local IP checks remain the default (#546, thanks to @asychev).
- Local proxies named `localhost` can relay public pages with private access disabled. Turning off environment proxies also ignores ambient `NO_PROXY`.
- Browser tunnels and checks for saved cookies and replay requests respect the configured proxy. Switching DNS modes separates cached pages and connections.
- `doctor` and fetch errors distinguish an interrupted tunnel from certificate verification failures. Rejected proxy URLs no longer print credentials.
- `proxy check` verifies HTTPS and a valid exit IP, includes configured pool entries and checks the HTTPS forward proxy when the pool is empty. CONNECT failures report the HTTP status and oversized proxy headers are rejected.

## [5.8.6] - 2026-12-26

### Fixed

- PDF columns with aligned lines now read one column at a time. Phrase checks can find sentences that previously mixed text from both columns (#545, thanks to Marco Giamberduca, @MarcoG57).
- Vertical Japanese text written with upright characters reads down the right column first and keeps sideways numbers.
- PDF tables keep long numeric IDs paired, separate widely spaced cells in scans and use drawn borders to keep wrapped text in its row.
- PDF reads preserve sign-in instructions and tables of field names. Phrase checks ignore the source URL, file metadata and reader notices.
- A PDF page over the character limit now makes the read partial. Later pages remain readable, and a missing phrase stays unverified.

### Performance

- Full reads reuse the document in memory. PDF pages skip unnecessary column detection and searches for split words.

### Releases

- Pull requests no longer wait for a Mac. Linux, Windows, npm and container releases can ship while Mac runners are queued. Late Mac downloads use separately verified checksums tied to the same release commit.
- On macOS, an updater older than 5.8.6 can miss a delayed download. Once the archive is available, upgrade with `npm install -g donsetch@latest` or update the Hermes plugin.

### Dependencies

- Updated httpdate to 1.0.4, tar to 0.4.47, psl to 2.1.282 and deno_core to 0.415.0 (#543, #544).

## [5.8.5] - 2026-12-25

### Fixed

- Restored automatic npm publishing through GitHub Actions using npm trusted publishing. The release guide includes a check for publishing access that runs without uploading a package.

## [5.8.4] - 2026-12-25

### Fixed

- PDF reads can rejoin words split across lines in paragraphs and lists when the document also prints the whole word (#537, thanks @MarcoG57). A competing hyphenated spelling, including one with a nonbreaking hyphen, keeps the reader from joining the parts.
- Search keeps `site:`, `filetype:` and `intitle:` inside quoted phrases and exclusions. A search under `site:example.org/docs` no longer includes `/docs-old`. An explicit `www.` applies before ranking as well as after it.
- Searches with different site filters keep separate cached results even when an engine receives the same keywords. Combining cached sources no longer restarts the freshness window for their snippets.

### Dependencies

- Updated zip to 9.10.0, Tokio to 1.55.0, Brotli to 9.1.6, libc to 0.2.192 and rustls to 0.23.49 (#538–#542).

## [5.8.3] - 2026-12-25

### Fixed

- PDF lists keep their printed numbers and letters, including legal clauses that start midway through a sequence (#536, thanks @MarcoG57). Wrapped items stop at headings. Tables keep word and column boundaries, and forms identify the selected option.
- HTML lists respect starting numbers, reversed order, nested counters and item overrides. Hidden text stays out of code, links and list items.
- Phrase checks distinguish tiny prices from zero. Missing text on an incomplete read stays unverified. Change reports catch renamed, moved and repeated headings and avoid comparing a saved fragment as a whole page.
- Search keeps descriptions with their own results, preserves publisher URLs and distinguishes quoted code symbols and excluded words.
- Crawls retain pages with matching introductions, repeated steps and late page handles. Redirects keep the right page and topic. Resuming a saved job no longer skips requests that were still in flight.

### Performance

- PDF layout reuses word positions and narrows table lookups. Fetch compares sections once and avoids copying the full page for each view. Search clips long snippets without building a character array.

## [5.8.2] - 2026-12-24

### Fixed

- Fetch keeps inline warnings and notes in articles and documentation. Phrase checks find the export instructions on Evoliz and all three callouts in Astro’s environment variables guide (#534).
- Forum reads include posts, replies and short thread titles on pages such as Proxmox. A cookie panel alone no longer counts as a successful read, including in browser mode (#535).
- Short pages keep their own text without pulling in hidden notices, ads or sidebar links. Troubleshooting guides and incident reports can quote errors without being mistaken for an outage.

## [5.8.1] - 2026-12-23

### Fixed

- Browser reads and warmup preserve caller-supplied Chrome startup flags, including the switch required by some macOS Seatbelt launchers (#533). DonSeTch keeps its network and profile settings in control.
- Switching languages in one MCP session starts a browser with the requested locale. Cached renders and freshness checks stay separate by language.
- Browser stop and reset respect active reads. A failed shutdown leaves the profiles intact and reports the error.

### Tests

- macOS and Windows now run the browser lane and snapshot tests. All five nightly fuzz targets use the same HTTP and TLS libraries as the release.

## [5.8.0] - 2026-12-23

### Fixed

- PDF reads work again on macOS. The worker monitors peak resident memory without setting the data limit that stopped it at startup (#532).
- An oversized PDF returns `content.oversize` for that URL. Other files in the batch still return their results. A child process closing its input early no longer kills a Unix tool command.
- Encrypted, corrupt and mislabeled PDFs return `content.extract`. Pages that fail to load and scans left unread by OCR mark the result partial, so missing phrases stay unverified.

### Releases

- Each of the five release binaries must extract a known sentence from a PDF before packaging.
- Updated Rust and Go dependencies. If npm rejects automatic publishing, maintainers can publish the signed package from the same build.

## [5.7.17] - 2026-12-22

### Security

- Screenshots use isolated browser sessions. External browsers must share DonSeTch’s loopback network.
- Browser requests check the destination at connection time. Redirects stop if they would change the configured proxy.
- Page scripts can no longer read HttpOnly cookies. Concurrent downloads share one byte limit.
- Saved cookies and credentials are accessible only to the file owner on Unix.
- PDF extraction runs in separate processes that stop when a request is cancelled.
- MCP limits concurrent work. The HTTP server checks authentication before reading request bodies.
- Releases include signed tags, build attestations and a software inventory. The installer checks downloads and cached files against hashes in the npm package and preserves macOS quarantine flags. [Verify a release](https://github.com/dondai44423/donsetch/blob/master/SECURITY.md#verify-a-release).

### Fixed

- Search plugins that exceed the output limit no longer leave a shell pipeline holding the error stream open.

### Installation

- Release packages include Bladebro 4.9.1. For source builds, run `donsetch browser install` or set `DONSETCH_AUTO_BLADEBRO=1` to install it on first use.
- Update npm installations through the package manager.

## [5.7.16] - 2026-12-19

### Fixed

- Fetch and search explain how to replace misplaced or obsolete options. A cut-off page suggests the exact offset to continue reading or a smaller view. The [setup guide](https://github.com/dondai44423/donsetch/blob/v5.7.16/docs/setup.md#help-your-agent-choose-donsetch) includes instructions for agents that default to built-in tools (#524).
- Fetch explains why it refuses HTTP Basic Auth and leaves credentials out of rejected URL results, batch headings and fetch traces. Use a separate authenticated browser for protected pages (#530).
- The npm installer waits for TLS verification before using an HTTPS proxy tunnel. This avoids an unnecessary retry on the first download.

### Development

- Builds and tests can run on a configured server. Scoped tests compile fewer modules, and CI reuses unchanged native dependencies. Issue forms ask for the running version and redacted examples.
- Updated serde to 1.0.230 (#525), Tokio to 1.54.2 (#526), Brotli to 9.1.5 (#527), psl to 2.1.279 (#528) and rcgen to 0.14.12 (#529).

## [5.7.15] - 2026-12-15

### Added

- **Configurable PDF page limit with truncated-read reporting (`#521` by `@Pikatchupi`):**
  - Added `fetch.pdf_max_pages` (default `500`, valid range `1..=10000`) across `config.toml`, `DONSETCH_FETCH__PDF_MAX_PAGES`, `donsetch settings get/set`, and the Settings TUI Fetch tab (`src/config.rs`, `src/cli/settings/`, `src/pdf/`).
  - When a PDF is capped at `pdf_max_pages`, `web_fetch` now reports `partial: true`, `partial_reason: "PDF page limit"`, `items_found`, and `items_total`, and returns `must_contain: UNVERIFIED` instead of a false `NO MATCH` for terms that may appear on unread pages.

### Fixed

- **Search cache & single-flight isolation (`#522` by `@Pikatchupi`, `src/search/mod.rs`, `src/search/byok/`, `src/mcp/server/search_tool.rs`):**
  - Isolated local search cache and single-flight keys by the effective optional-source mask (`exa_mcp`, `keenable`, `parallel_mcp`, respecting explicit `lang`), preventing stale hits when optional sources change (`#522`).
  - Added secret-free BYOK provider scope fingerprinting (`ByokSearcher::cache_scope(lang)`) to BYOK cache and single-flight keys so switching default providers, enabled providers, SearXNG URL, or plugins never serves stale results from a previous provider configuration.
  - Fixed BYOK single-flight returning a leader-truncated slice to concurrent followers requesting a larger `max`, and released `cache` / `lane_cache` mutexes before JSON serialization and atomic disk writes.
- **Search query parsing, exclusions, redirects, and error classification (`src/search/`):**
  - Fixed non-Latin alphabetic scripts (Cyrillic, Arabic, Devanagari, Greek, etc.) producing zero query terms and mixed CJK+Latin queries (`"Rust入門"`) dropping Latin terms (`src/search/query.rs`).
  - Fixed `-word` exclusions and hyphenated operators (`site:rust-lang.org`) being treated as required coverage anchors, tightened year matching to digit boundaries (`12026999` no longer matches `2026`), and aligned BYOK post-processing with word-boundary/quoted/Unicode exclusions and path-bearing `official_domains` (`src/search/coverage.rs`).
  - Fixed redirect decoding for Yahoo `/RU=` (split before percent-decoding), Bing `/ck/a` (`u=a1...` base64url unwrap), Yahoo tracking stripping (earliest marker offset), and narrowed DuckDuckGo SERP URL matching so non-SERP pages like `duckduckgo.com/about` are not vetoed (`src/search/contract.rs`, `src/search/engines.rs`).
  - Fixed ISO-8601 timestamp parsing in `iso_days_ago`, preserved `#`/`+` in authority tokens (e.g. `c#`, `c++`), lowercased `localStorage` in MDN intent matching, mapped transient 5xx responses from optional sources to retryable `http:<status>` instead of permanent `blocked:<status>`, and fixed RSS/Atom tag attributes and Bing News wrapper/429 handling (`src/search/authority.rs`, `intent.rs`, `exa_mcp.rs`, `keenable.rs`, `parallel_mcp.rs`, `cse.rs`, `news.rs`).
- **PDF engine memory safety, OCR, tables, forms, and pagination (`src/pdf/`, `src/extract/mod.rs`):**
  - Fixed a PDFium form teardown use-after-free where `FPDF_CloseDocument` ran before `FPDFDOC_ExitFormFillEnvironment` (`src/pdf/engine.rs`).
  - Dropped the temp `File` handle before rename/remove in OCR model downloads to prevent Windows `ERROR_SHARING_VIOLATION` (`src/pdf/ocr.rs`), applied Pass-1 page rotations to Pass-2 150 DPI OCR renders (`src/pdf/mod.rs`), fixed borderless table row duplication (`src/pdf/tables.rs`), fixed `FormWidget::display_name()` stripping `[0]` array suffixes (`src/pdf/forms.rs`), and guaranteed forward progress in `paginate()` when `max_chars > 0` is smaller than a multibyte UTF-8 character (`src/extract/mod.rs`).
- **Fetch engine, Tier-2 browser, and site adapters (`crates/fetch/`, `src/fetch/browser/`, `src/adapters/`):**
  - Fixed a UTF-8 char-boundary panic on non-ASCII cookie names in `cookie_prefix_valid_parts` (`crates/fetch/src/state.rs`) and slot-index mismatches in replay contract URL templating when two URL components share a value (`crates/fetch/src/mine.rs`).
  - Fixed `PageCache` double-counting initial `disk_bytes`, restricted eviction/size scans to `.page` files so in-flight `.tmp` writes are never evicted, and refreshed `last_modified`/`vary_cookie` (or evicted on `no-store` / `Vary: *`) on HTTP `304` responses (`crates/fetch/src/cache.rs`, `fetch.rs`).
  - Line-anchored Tier-2 `see (<n> chars)` header parsing so page prose containing `"see ("` cannot zero `read_chars` (`src/fetch/browser/render.rs`), deferred cross-site ownership checks until CDP `nav_events` are collected (`src/fetch/browser/mod.rs`), exited CDP sensor immediately on dropped handles (`src/fetch/browser/cdp.rs`), and wrote private browser state files with `0600` permissions on Unix plus brief Windows rename retries (`src/fetch/browser/store.rs`).
  - Fixed a slice-order panic in Reddit continue-thread parsing (`src/adapters/reddit_thread.rs`) and passed the actual page URL instead of hardcoded `stackoverflow.com` in the Stack Exchange adapter (`src/adapters/stackexchange.rs`).
- **Crawl discovery, diffing, sitemaps, and digest (`src/crawl/`, `src/mcp/server/crawl_tool.rs`):**
  - Fixed RSS 2.0 `<item><link>...</link></item>` URL extraction (previously empty under HTML5 void `<link>` parsing) and checked `locale_like` against real locale prefixes so `/go`, `/ai`, `/js`, `/ui`, and `/ci-cd` are no longer filtered as locales (`src/crawl/model/inventory.rs`).
  - Fixed `locale_canonical` root fallback (`"/"`), sitemap tag boundaries / self-closing `<url/>` / namespaced `<sm:url>` / invalid `Crawl-delay` handling, per-page deduplication in digest boilerplate stripping (preventing self-stripping on 1-page crawls), `Plan::replace_failed` reserve checks, per-URL `lastmod` freshness, `diff` short-circuiting on empty or different-seed caches, `Crawl-delay` registration after seed redirects, `crawl_forget` on `www.` hosts, and `crawl_get` `content_complete` reporting (`src/crawl/`, `src/mcp/server/crawl_tool.rs`).
- **MCP server, CLI, config, Hermes plugin, and npm installer (`src/mcp/`, `src/cli/`, `src/config.rs`, `hermes-plugin/`, `npm/install.js`):**
  - Prevented Tier-2 rescue from returning `auth_gate` login pages as `ok: true` (`src/mcp/server/fetch_tool.rs`), emitted `"errorKind"` on walled/failed `web_screenshot` captures so the CLI exits `EXIT_WALLED` (`src/mcp/server/web_screenshot_tool.rs`), resolved `--port 0` from the bound listener port and echoed request `id` + triggered cancellation on HTTP MCP timeouts (`src/mcp/http.rs`), and shut down stdio MCP daemons cleanly on broken stdout instead of hard-exiting and leaking browsers (`src/mcp/stdio.rs`).
  - Validated `browser.lanes` (`1..=4`) and restricted `mask_url_secret` `@` scanning to URL authority so paths like `https://example.com/@user` stay intact (`src/config.rs`), acquired `update.lock` before cleaning up previous updater files (`src/cli/update.rs`), cleared all persisted host state during full browser reset (`src/cli/browser.rs`, `src/cli/settings/tui.rs`), supported zero-indent PyYAML sequence lists and `Tab`/`W` toggling in `ConfirmConnectAll` (`src/cli/mcp_setup/`), guarded raw terminal restoration before alt-screen writes (`src/cli/settings/term.rs`), prevented symlink loops in `dir_size()` (`src/cli/status.rs`, `doctor.rs`), and set `agent: false` on HTTPS CONNECT proxy requests (`npm/install.js`).
  - Fixed the native Hermes plugin `DonSeTchWebProvider` to parse `[meta] {...}` headers under default `mcp.text_only = true` (surfacing classified failures instead of `success: True` and stripping `[meta]` from returned content), synced `FALLBACK_SCHEMAS` with `src/spec.rs`, sent `notifications/cancelled` on RPC timeout, honored `deadline_ms` across all tools, and enabled multimodal blocks for `web_fetch`/`web_search` (`hermes-plugin/__init__.py`, `client.py`, `tests/hermes_plugin_test.py`).

### Performance

- **PDF, fetch, search, crawl, and Reddit hot paths:**
  - Eliminated per-character font string allocations and repeated `.contains()` scans inside the global PDFium mutex (`src/pdf/engine.rs`).
  - Rewrote `strip_noise` to scan `<` byte boundaries without full-document lowercasing, fused normalization passes in `verify()`, and cached static CSS selectors with `LazyLock` across fetch, search engines, instant answers, resolve, and Stack Exchange (`crates/fetch/src/contract.rs`, `hydrate.rs`, `src/search/`, `src/adapters/stackexchange.rs`).
  - Optimized LTR ranking with zero-allocation host checks and stack-buffered 5-gram cosine scoring (`src/search/ltr.rs`), reduced `FrontierQueue` priority bumps from `O(Q)` heap rebuilds to `O(log Q)` lazy-deletion pushes (`src/crawl/frontier.rs`), and eliminated recursive deep `.cloned()` passes in Reddit JSON thread walking (`src/adapters/reddit_json.rs`).

## [5.7.14] - 2026-12-14

### Added

- **Bounded binary updates for the native Hermes Agent plugin (`#520`, requested by `@itzpingcat`):**
  - The plugin now ties binary updates to Hermes plugin updates by default (`sync_with_plugin: true`, `auto_update: false`), instead of running background daily auto-updates on its own.
  - On first install, the plugin downloads the exact release tag matching `plugin.yaml`'s version (falling back to latest only if that tag is not yet published). When you update the Hermes plugin, it syncs the plugin-managed binary in `~/.hermes/.../bin` up to the plugin's release tag without downgrading newer binaries, touching externally managed (`npm`, Homebrew, `PATH`, `binary_path`, `DONSETCH_BINARY`) binaries, or disrupting a running daemon if a release tag is not yet published (`404`).
  - Added `/donsetch auto-update [bounded|on|off]` and `/donsetch update sync` (`/donsetch sync`) commands, fingerprint-cached steady-state sync checks (zero subprocesses or network calls once aligned), and an offline unit/regression suite (`tests/hermes_plugin_test.py`, `just hermes-test`) wired into CI and `.githooks/pre-push` (now checking version parity across `Cargo.toml`, `npm/package.json`, and `hermes-plugin/plugin.yaml`).

### Changed

- **Embedded JS runtime upgraded to `deno_core` `0.414.0` / `v8` `158.1.0` (`#510`):** updated `RustAllocatorVtable<Meter>` in `crates/fetch/src/envelope.rs` (`max_allocation_size: None` so allocation refusals remain metered) and added Linux and macOS static PDFium symbol isolation (`isolate_linux_pdfium` using `rust-lld -r` + `rust-objcopy` and `isolate_macos_pdfium` using `ld -r -exported_symbols_list` in `build.rs`) so static PDFium and V8 158 never collide on Abseil/ICU global symbols.

### Fixed

- **Windows: `donsetch update` failed with "rename old: Access is denied" while an MCP server from before the previous update was still running (`src/cli/update.rs`, `#519` by `@Mart-Bogdan`).** That server runs from `donsetch.exe.bak`, which Windows refuses to delete or replace. The updater now renames the old backup to `donsetch.exe.old-<pid>-<number>` instead, does the same for the sibling DLLs, and deletes these files in a later update or rollback, once nothing runs from them. A failed swap now also puts the previous backup back, and update and rollback errors name the files involved.
- **Windows: `donsetch rollback` no longer loses the roll-forward copy while a server runs from the backup (`src/cli/rollback.rs`, `#519` by `@Mart-Bogdan`).**
- **Hermes plugin release installer & updater (`hermes-plugin/binary.py`, `client.py`, `__init__.py`):**
  - Switched SHA-256 verification to fetch per-asset `<asset>.sha256` manifests (replacing `SHA256SUMS.txt`, which 404ed on DonSeTch GitHub Releases) and switched latest-release discovery to GitHub's rate-limit-free `releases.atom` feed (skipping prereleases) with API fallback.
  - Added Windows `.old-<pid>-<nanos>` locked-file displacement and cleanup, Bladebro companion anti-downgrade protection, explicit `HTTPError.close()` cleanup, structured error returns on fallback install failures, and deferred daemon stop until right before file swap.
- **Hermes YAML inline-list comment preservation (`src/cli/mcp_setup/harnesses.rs`):** `donsetch setup` now strips and preserves trailing `# comments` on inline YAML lists (`disabled_toolsets: [] # comment`) and `null`/`~` scalars instead of emitting invalid block-list YAML.
- **CLI `--out` upfront validation (`src/cli/tool.rs`):** `donsetch screenshot <url> --out` (missing or flag-like path) now fails immediately before constructing the daemon or launching Chromium, and removed `Box::leak` in flag stripping.

### Performance

- Cached hot-path static CSS selectors with `LazyLock` across wall detection (`src/detect/walls.rs`), pagination discovery (`src/mcp/server/fetch_tool.rs`), Hacker News / fallback / feed extractors (`src/extract/hn.rs`, `fallback.rs`, `feed.rs`), and crawl link/feed discovery (`src/crawl/model/inventory.rs`), and collapsed element text whitespace in a single pass.

## [5.7.13] - 2026-12-12

### Fixed

- **Amazon HTTP 200 shopping-gate interstitial (`crates/fetch/src/contract.rs`, `crates/fetch/src/classify.rs`):** added `"click the button below to continue shopping"` to `GATE_TEXT` (bounded to `<= HUMAN_ASK_TEXT_MAX` chars so long articles are unaffected) and classified matching failed-contract responses as `Class::WallIdentity` (`vendor: "amazon"`), preventing `Class::Content` from silencing `detect::walls` and allowing Tier 2 to automatically clear the gate and harvest cookies.
- **DataDome / WAF HTTP 401 misclassification (`src/detect/walls.rs`):** `detect_with_headers` now checks `classify_wall` on `HTTP 401` before falling back to `Verdict::AuthWall`, and `browser_recovery` no longer unconditionally blocks `401`, so DataDome `401` challenges (such as `reuters.com`) report `DataDome` instead of `"authentication required"` and remain eligible for Tier-2 recovery.

## [5.7.12] - 2026-12-12

### Added

- **Native Hermes Agent plugin (`hermes-plugin/` + `donsetch setup connect hermes`):**
  - Installable directly from Hermes via `hermes plugins install dondai44423/donsetch/hermes-plugin` or from DonSeTch via `donsetch setup` / `donsetch setup connect hermes` with zero Python dependencies and zero API keys.
  - Registers four collision-free native tools (`donsetch_search`, `donsetch_fetch`, `donsetch_crawl`, `donsetch_screenshot`) under the `donsetch` toolset, reading live tool schemas dynamically from the warm persistent `donsetch mcp --supervised` daemon (cached by binary fingerprint so startup is instant and new DonSeTch parameters appear automatically), returning multimodal PNG screenshots directly to vision models, and also registering `donsetch` as a native Hermes `WebSearchProvider`.
  - Auto-downloads the SHA-256 verified official release binary on first tool use when `donsetch` is not installed yet (`auto_install: true`), updates the binary automatically via a daily Hermes idle task (`auto_update: true`), and follows Hermes's native `hermes plugins update` / `auto-update` for plugin updates.
  - Seeds one editable starter skill (`~/.hermes/skills/donsetch/SKILL.md`) once per profile that asks the user whether to set up a personal research workflow skill or remove the skill file permanently (reminding the model that tool definitions already document how to use every tool); once deleted, it stays removed forever unless restored via `/donsetch skill reset`.
  - Exposes `/donsetch [status|test|update|builtin-web|browser|skill]` in-chat slash commands and `hermes donsetch ...` CLI commands.
  - Upgraded `donsetch setup` TUI and CLI (`--keep-builtin-web`) to install the native plugin, migrate legacy `mcp_servers.donsetch` blocks with automatic backups, let the user toggle between replacing (default) or keeping Hermes's built-in `web` tools (`Tab` / `W` in the confirmation modal), and display a 4-step Crimson-Noir animated installation flow.
- **`web_fetch` parameter `replay_contract` (`--replay-contract`, `#517`):** with `auto` (default), an API request saved for the URL (a replay contract) is replayed instead of loading the page, as before; with `off`, the page is loaded, and if it was read as content, the requests saved for the URL are removed. Good requests are removed too, including one shared by several URLs (`/tool/*`); later reads load those pages until a read saves the request again. The reply carries the outcome in `replay_contract`: `saved` (this read saved a request for the URL), `dropped` (the saved request was removed), `kept` (the page was not read, so the saved request stays) or `none`.

### Changed

- **Replies built from a replayed request are marked (`#517`):** they carry `transport: "replay"` and `replay_contract: "used"`, omit `content_complete`, and start with a note that the page was not loaded and that `replay_contract="off"` loads it; the CLI status line contains `fetch: replay`. A `must_contain` term that is not in the replayed data gives the verdict `unverified` instead of `no_match`, and a failure caused by the replayed data carries the same two fields and names `replay_contract="off"` in `next_action`. For a list, the heading is the page's title instead of `replay <host>`, or the host name if the request was saved by an earlier version or is shared by several URLs. The "differs vs donsetch read" line of `web_fetch` compares a replay only with earlier replays, and a loaded page only with earlier loads of that page; a page recorded by `web_crawl` counts as loaded even if the crawl replayed a saved request. `web_crawl` does not mark replayed pages, but their heading changes in the same way.
- **Dependencies & build hygiene:** bumped `sha2` (`0.11.3`, `#508`), `getrandom` (`0.4.4`, `#509`), `psl` (`2.1.274`, `#511`), and `memchr` (`2.8.4`, `#512`); added `hermes-plugin/` to Docker build context (`Dockerfile`, `.dockerignore`) and `Justfile` release version sync; documented failing-test discipline in `AGENTS.md` (`#516`).

### Fixed

- **npm post-install banner hint (`npm/install.js`):** updated the stale `donsetch mcp` next-step line to `donsetch setup`.
- **The fetch crate's test suite passes on Windows (`#513`):** Windows gives a socket accepted from a non-blocking listener the listener's non-blocking mode, so the test server (`crates/fetch/src/testkit.rs`) read before the request arrived, got `WouldBlock`, and dropped the connection unanswered, failing 20–30 tests at random per run; the accepted socket is now made blocking on Windows. Four identity-order tests in `crates/fetch/src/session_tests.rs` expected `chrome-local` as the first contact, which is `chrome-win` on Windows, and now ask `identity::first_contact()` instead; the refused-connection test allows 3 s instead of 2 s, since Windows takes about 2 s to report a refused connection. Linux is unchanged.
- **Web pages that sanitize HTML with DOMPurify read as "page not found" at tier 1 (`#514`):** DOMPurify 3 reads `nodeName` and `nodeType` through getters it looks up on `Node.prototype`, and falls back to a getter that returns `null` when it finds none. The V8 host kept those as own properties of each node, so every node name read as `null` and `sanitize` threw `TypeError: String.prototype.toLowerCase called on null or undefined` while rendering. A React Router app whose error element shows "404" then rendered that, the page was classified `SoftNotFound`, and since that verdict is final, tier 2 never ran. `nodeType` and `nodeName` are now read-only getters on `Node.prototype`, as in Chrome, and `ownerDocument`, `parentNode` and `childNodes` are prototype getters too, so DOMPurify also keeps nodes whose parent it checks (`crates/fetch/src/engine_host.js`). Two content-lane tests reproduce it with DOMPurify's own `lookupGetter` and its sanitize walk (`crates/fetch/src/content_tests.rs`).
- **A navigation menu is no longer saved and replayed as the page (`#515`):** when the request for a page's menu succeeded but the page's content was not rendered (its request failed or its script threw), the menu request could be saved as the page's replay contract. Later reads then returned the menu as the page, or failed with `content.incomplete`, even after the content request succeeded again.
  - A list is now refused on replay when the page being read is one of its entries: the same field links to that page in at least one item and in no more than half of them. A field that links to the page in more than half of the items (their section or publisher) does not count, and a contract with a `{{n}}` placeholder filled from the page's URL is not checked. The contract is dropped and the same call loads the page, so a menu contract saved by an earlier version is dropped on its next replay if the menu links to that page (`crates/fetch/src/mine.rs`, `crates/fetch/src/fetch.rs`).
  - The same check runs before a contract is saved. The rule that a saved list must make up at least a quarter of the page's text now applies to pages of every size, not only those of 400 characters or more, and measures only text outside `nav`, `header`, `footer`, `aside`, `dialog` and the matching ARIA roles.
  - The `replay <host>` heading that donsetch adds above replayed items no longer counts as page content when the reply is classified (`src/detect/substance.rs`).

## [5.7.11] - 2026-12-11

### Security

- **Cross-site cookie isolation across JS-gate reloads, redirects, PSL boundaries, and Tier-2 browser harvests (`GHSA-5v3c-67g8-pmr9`, credited to `@Mart-Bogdan`):**
  - Scoped `response.cookies` and `lane.cookies` in `content_lane` JS-gate reloads to `response.url`'s host before reloading, stored only `reloaded.cookies` under the reload's final host, looked up the post-reload V8 jar from `reloaded.url`, and bound `lane.cookies` / mined replay contracts / `final_url` to the reloaded document's actual host (`crates/fetch/src/fetch.rs`).
  - Fixed all sibling redirect cookie/credential host mismatches in `crates/fetch/src/fetch.rs` (`follow_page_navigation`, `answer_siteground`, `answer_pow`, arrival priming, unfollowed redirects, Akamai handoff, engine mint lookup at `engine_url`, and mint/credential ledger host alignment).
  - Enforced RFC 6265 §5.3 steps 5–6 and RFC 6265bis cookie prefixes in `crates/fetch/src/state.rs` and `http.rs` (`hop_cookie_header`): rejected cross-site/mismatched `Domain` attributes instead of re-binding them as host-only cookies, switched `site_of` and domain checks to the full Public Suffix List (`psl`, isolating `github.io`, `pages.dev`, `vercel.app`, `co.uk`, etc.), and enforced `__Secure-` / `__Host-` prefix invariants.
  - Queried CDP `Network.getCookies` for the canonical landed URL only (`src/fetch/browser/mod.rs`), filtered harvested cookies to `proof_host`, and preserved Chrome CDP host-only semantics (non-dotted domains stay host-only instead of being promoted to subdomain-wide cookies in `src/fetch/browser/harvest.rs`).
- **Tier-2 artifact confinement & SSRF hardening:**
  - Confined `full payload:` artifact reads and deletions in `src/fetch/browser/render.rs` (`read_in_lane`) to non-symlink regular files inside the lane's canonical directory, and anchored `cookie_step_cookies` after the `eval` boundary so untrusted visible page text from `see` can never read/delete local files or spoof cookie steps.
  - Enforced `ensure_url_safe` on Tier-2 landed/navigated main-frame URLs after `verify_render_ownership` (`src/fetch/browser/mod.rs`), validated literal private/loopback IPs and redirect hops in `prove_cookies` / `prove_contract` (`crates/fetch/src/fetch.rs`, `src/fetch/layer.rs`), blocked URL credentials and `localhost` / `*.localhost` in `Guard::check_url` (`crates/fetch/src/envelope.rs`) and trailing-dot `*.localhost.` in `is_ssrf_host` (`src/fetch/guards.rs`).
- **Transport, OCR, updater, and credential hygiene:**
  - Stripped `Authorization`, `Proxy-Authorization`, `Cookie`, `Origin`, `X-Api-Key`, and `Api-Key` headers on cross-origin redirects and `Content-Length` on POST→GET downgrades (`crates/fetch/src/http.rs`), and enforced strict `(scheme, host, port)` same-origin checks for V8 module/prefetch cookies (`crates/fetch/src/engine.rs`).
  - Switched `image_text` OCR image downloads to a cookie-less, 5 MiB wire-capped, SSRF- and rule-guarded one-shot fetch (`src/fetch/layer.rs`, `src/mcp/server/fetch_tool.rs`).
  - Rejected symlink/hardlink/non-regular entries and capped decompressed bytes (512 MiB) in `donsetch update` tarball extraction (`src/cli/update.rs`), tightened `Origin` scheme (`http`/`https`) and multi-header `Origin`/`Host` validation in `src/mcp/http.rs`, and redacted proxy URLs via `reqwest::Error::without_url()` across bypass, YouTube, download, Bladebro install, and OCR download errors.

### Fixed

- **Preserved image-only links and inline images for `image_text` OCR (`#507`, reported by `@Mart-Bogdan`):**
  - Anchors wrapping only `<img>` elements (`<a href="..."><img alt="..."></a>`, including inside `<span>` or block cards) now fall back to the image's `alt` text (or `aria-label`/`title`, or `[image](url)` for alt-less content images when `links` is enabled) instead of being dropped, while skipping tiny `< 40px` decorative icons, spacers, and `#fragment` links (`src/extract/inline.rs`, `src/extract/blocks.rs`).
  - Collected non-icon inline `<img>` elements inside `<ul>`/`<ol>`, `<p>`, `<table>`, `<blockquote>`, and `<dl>` (skipping `data:`/`blob:`/`about:` lazy-load placeholders in favor of `data-src`/`data-lazy-src`/`data-original`) so `ex.images` and `image_text: true` discover content images inside lists and articles (`src/extract/blocks.rs`).
- **Bladebro companion upgraded to `v4.9.1` with anti-downgrade protection (reported by `@Mart-Bogdan`):**
  - Bumped the bundled/pinned native Bladebro companion from `v4.8.4` to `v4.9.1` across CI release tarballs (`.github/workflows/ci.yml`), `Dockerfile`, and `src/fetch/browser/install.rs`.
  - Prevented `donsetch update` (`src/cli/update.rs`) and `npm/install.js` from overwriting a strictly newer user-installed Bladebro binary with an older bundled copy.
- **Synced `npm/README.md`:** updated setup commands (`donsetch setup`) and current sponsorship tiers to match the main `README.md`.

### Performance

- Reused the already-rendered neutral document in `src/extract/mod.rs` on default reads (`focus: None, include_links: false`), eliminating a duplicate `render::render` + `collapse_repeats` pass on every HTML and PDF extraction.
- Added a zero-allocation `Cow::Borrowed` fast path to `escape_md_text` and a `?`-presence short-circuit to `strip_trackers` (`src/extract/inline.rs`), computed `Block::chars()` without heap allocations (`src/extract/blocks.rs`), and consolidated `<meta>` scanning into a single pass with `LazyLock`-cached CSS selectors across `metadata.rs`, `language.rs`, and `score.rs`.

## [5.7.10] - 2026-12-08

### Fixed

- **Docker source builds (`#506`):** kept `bench/live.rs` in `.dockerignore` (`bench/*` + `!bench/live.rs`) and copied it in `Dockerfile`, fixing `docker build` / `docker compose build` failures caused by `src/search/bench.rs`'s `#[path = "../../bench/live.rs"]` module.
- **Eliminated 7 release-abort (`panic = "abort"`) slicing crashes on untrusted input:** aligned UTF-8 char boundaries in Tier-2 challenge/error checks (`src/fetch/browser/render.rs`, `src/fetch/browser/judge.rs`), proxy probe error snippets (`src/cli/proxy.rs`), GDELT `seendate` parsing (`src/search/news.rs`), and `window_from_str` (`src/search/contract.rs`); used checked slicing for malformed Google CSE JSONP (`src/search/cse.rs`); and validated 64-hex SHA-256 manifests upfront in `donsetch update` (`src/cli/update.rs`) before downloading release tarballs.
- **MCP supervisor, stdio cancellation, and Tier-2 browser reliability:**
  - Fixed three MCP supervisor replay/drain races (`src/mcp/supervisor.rs`): feed requests into `ReplayState` before writing child stdin, kill/wait the dead child and drain its stdout forwarder before snapshotting replay on mid-write crash, and await the stdout forwarder on EOF drain before exiting.
  - Pre-registered `tools/call` cancellation handles before `tokio::spawn` in `src/mcp/stdio.rs` so fast `notifications/cancelled` frames are never lost.
  - Enforced the global `browser.tier = off` kill-switch on Tier-2 render cache lookups (`src/mcp/server/fetch_tool.rs`), bounded all DevTools socket/WebSocket/sensor awaits with explicit timeouts (`src/fetch/browser/cdp.rs`), moved Bladebro stdin writes inside `tokio::time::timeout` (`src/fetch/browser/lane.rs`), failed over across configured proxy routes when fetching Bladebro `.sha256` manifests/tags, and made Windows install backup paths PID/sequence-unique (`src/fetch/browser/install.rs`).
- **Crawl correctness, safety, and pacing (`src/crawl/`):**
  - Evaluated `scope_allowed` and `robots.txt` before locale deduplication (`src/crawl/model/inventory.rs`) so out-of-scope translations never shadow allowed twins or bypass `robots.txt` / `exclude_paths`, and routed inventory gzip decoding through `sitemap::maybe_gunzip` (64 MiB cap) instead of unbounded `GzDecoder::read_to_end`.
  - Fixed `Governor::on_success` backoff compression (`src/crawl/governor.rs`) which previously multiplied after `.min(...)` (expanding waits up to 12× on recovery and clobbering `Crawl-delay`).
  - Deduplicated pages before computing boilerplate document frequency in `src/crawl/digest.rs` (preventing duplicate pages from stripping kept originals to `*(headings only)*` and removing duplicate markdown parsing), included `ready_len` in sliding-window `host_budget` checks (`src/crawl/executor.rs`), and used `write_private_atomic` + `spawn_blocking` pruning in `src/crawl/host_pace.rs`.
- **Fetch engine state, cookies, and redirect timeouts (`crates/fetch/`):**
  - Propagated `vendor_priors` decay/removals from `record_wall` through `State::absorb`, evicted domain-scoped parent-bucket clearance cookies in `State::drop_credential`, preserved separate host-only vs. domain-scoped cookies on apex hosts (`crates/fetch/src/state.rs`), and fixed `Session::mutate`'s multi-lock race (`crates/fetch/src/lib.rs`).
  - Preserved JS-gate minted and reload cookies across `content_lane` reloads, replaced raw `std::thread::sleep` pacing with cancellable deadline-bounded `nap`, recorded minted credentials under `page_host` consistently (`crates/fetch/src/fetch.rs`), and computed per-hop redirect timeouts from remaining budget (`crates/fetch/src/http.rs`).
- **Search, BYOK, extraction, and CLI correctness:**
  - Zero-padded single-digit RSS days in `rss_date_to_iso` (`src/search/verticals.rs`), loaded persisted `trust_intent` before fallback seeding (`src/search/persist.rs`), added `rd.search.yahoo.com` to SERP/redirect matching (`src/search/engines.rs`), and respected `state.no_disk_state` + atomic writes in `src/search/news.rs`.
  - Stopped normal HTTP 429 rate limits from permanently disabling Brave Search and SerpApi keys as `CreditDepleted`, scrubbed SerpApi/Bright Data secrets *before* error-body truncation, and percent-decoded Basic Auth credentials in `search.searxng_url` (`src/search/byok/`).
  - Restricted HTML5 charset prescanning to `<meta>` tags (ignoring prose/comments), mapped UTF-16/replacement labels safely to UTF-8 (`src/extract/charset.rs`), preserved percent-encoded query params in `strip_trackers` (`src/extract/inline.rs`), parsed leading-zero 3-decimal numbers like `$0.003` as decimals instead of `3.0` (`src/extract/amount.rs`), preserved nested replies under `[deleted]` Reddit comments (`src/extract/reddit.rs`), searched HN comments beyond #150 when `focus` is set (`src/extract/hn.rs`), and parsed raw JSON before HTML-entity unescaping (`src/extract/jsdata.rs`).
  - Fixed broken `donsetch keys remove <plugin>` off-by-one argv vector (`src/cli/keys.rs`), made `Spec::first_unknown` skip `valued` flag arguments and stop at `--` (`src/cli/args.rs`), unified severity-ranked exit codes for non-JSON bulk `donsetch fetch` (`src/cli/tool.rs`), validated non-empty `--command` values in `donsetch setup` (`src/cli/mcp_setup/mod.rs`), scoped Hermes YAML child matching to direct `mcp_servers:` keys (`src/cli/mcp_setup/harnesses.rs`), and checked `GetExitCodeProcess == STILL_ACTIVE` on Windows (`src/cli/stop.rs`).

### Performance

- Replaced O(N²) linear slice scanning in `dossier::save` with a `HashSet` over the capped inventory (`src/crawl/model/dossier.rs`).
- Reused the already-parsed SERP DOM in `shape_extract_doc` instead of parsing HTML twice (`src/search/engines.rs`), cached per-element CSS selectors with `LazyLock` in `blocks.rs`, `math.rs`, and `reddit.rs`, and eliminated per-DOM-node `Vec<String>` allocations in `src/extract/junk.rs`.

### Dependencies

- Updated `serde_json` to `1.0.157` (resolving `RUSTSEC-2026-0649` and `RUSTSEC-2026-0650`) and `pin-project-lite` to `0.2.19` (replacing yanked `0.2.17`).

## [5.7.9] - 2026-12-06

### Fixed

- **Pass-2 challenge retry on Windows actually runs (#505):** the 5.7.8 retry plan opened with a `goto` step, which Bladebro does not have (v4.9.1 rejects the whole plan with `unknown action: "goto"` before launching Chrome), so pass 2 never ran on Windows; it now uses `navigate`. Under the one-command render every render also counts as cold, since each one starts its own Chrome whatever the lane's recorded warmth, so pass 2 may start when pass 1 took up to 20 s instead of 16 s; and pass 2 gets the whole remaining budget instead of 9 s, since it starts a new Chrome and takes about as long as pass 1. A pass 2 killed at 9 s also counted as a wasted reload, which stopped all later pass-2 retries on that host. Linux and macOS are unchanged.
- **Honest Windows lane warmth & budget reservation (`src/fetch/browser/mod.rs`):** under Windows' one-command render, previously run lanes now report `Idle` (reserving Chrome restart time) instead of `Warm` (`0 ms`), keeping tier-2 deadline reservation in `fetch`/`crawl` and status reporting in `browser status` / `doctor` / `settings` accurate.
- **Windows `clippy --all-targets` dead-code fix (`src/search/byok/mod.rs`):** gated test helper `ByokSearcher::search` with `#[cfg(all(test, unix))]` to match its `#[cfg(unix)]` test callers.
- **Crawl `--mode map --focus` title matching & `llms.txt` link parsing (`src/crawl/model/inventory.rs`):** `ranked()` now scores and matches against stored `llms.txt` / seed-navigation titles instead of ignoring them (`""`), and `llms.txt` parsing now resolves root-relative markdown links (`/docs/...`) and handles preceding `[tag]` brackets on the same line.
- **HTTP/2 cold-start client pool race (`crates/fetch/src/http.rs`):** concurrent cold-start workers calling `SharedPool::wire` now adopt the canonical inserted `wreq::Client` instead of holding an orphan pool.

### Changed

- **Faster crawl inventory discovery (`src/crawl/model/inventory.rs`):** skips speculative `/sitemap.xml` and `/sitemap_index.xml` 404 probes when `robots.txt` declares no sitemaps and `llms.txt` already supplies `>= 15` in-scope URLs (e.g. `react.dev`), and fetches declared / `<sitemapindex>` child sitemaps and focus-ranked hub pages concurrently within the existing request budget.

## [5.7.8] - 2026-12-05

### Added

- **Tier-2 browser lifecycle trace under `debug.ghost` (#504):** with `donsetch settings set debug.ghost true` (or `DONGHOST_DEBUG=1`), every tier-2 render logs to stderr which fetch path asked for it (force, escalation, learned-host browser-first, post-extraction rescue, noscript hop), the lane lease and any lane skipped because another process holds it, the browser start and DevTools attach, pass-1/reload decisions, and every Bladebro process spawned with its arguments, exit status, duration and stderr. Lines carry the process id and a per-call fetch id, so browser launches can be counted per `web_fetch` call across overlapping calls and processes.
- **Session-shared HTTP/2 connection pooling and adaptive sliding-window crawling:**
  - `donsetch_fetch::Session` now shares a bounded `SharedPool` of pooled `wreq::Client` HTTP/2 connections and a 2-thread Tokio I/O runtime across concurrent workers, eliminating per-request OS thread spawns and redundant TLS handshakes across parallel crawls and batch fetches.
  - `web_crawl` now executes proven-healthy hosts with a bounded sliding window (default `concurrency = 8`, ~20 ms jittered dispatch stagger, parallel HTML extraction, deterministic planned-order `pN` commits, and wave-batched durable job saves) while keeping 1-request wall protection on unproven hosts and dropping immediately to single-flight pacing on any `robots.txt` `Crawl-delay`, 429/503, transport error, EWMA latency stress, or classified wall.
  - Reuses the preflighted seed response in both `run`/`full` and `diff` modes at 0 extra network requests when the seed appears in the plan.

### Fixed

- **One browser window per tier-2 render on Windows (#504 + pass-2 retry fix):** Bladebro on Windows does not keep a lane's daemon alive after the command that started it, so every Bladebro command launched its own Chrome, and a render that ran up to three commands (`state tabs`, `run`, `state cookies`) opened up to three browser windows. On Windows a render is now a single `bladebro run` command: no browser-start ping, no DevTools sensor, cookies read by a `cookies` step appended to the render and retry plans, no tab parking against an exited browser, and pass-2 challenge retries navigate directly to the target URL (`goto`) instead of reloading a fresh `about:blank` tab. Mined API-contract harvest is unavailable on Windows until Bladebro keeps its daemon alive; Linux and macOS are unchanged.
- **Crawl speed and reliability fixes:**
  - **Non-HTML / Markdown `.md` extraction quality (`src/extract/mod.rs`):** stopped hardcoding `quality: 0.0` on non-HTML text/markdown/JSON responses (which caused `web_crawl` to skip every `.md` page advertised by `llms.txt`, such as `react.dev/learn`), extracting YAML frontmatter or `# Heading` titles and stable page fingerprints while keeping empty bodies at `0.0`.
  - **Root-seed redirect scope & section-root matching (`src/crawl/frontier.rs`):** preserved whole-site scope when a root `/` seed redirects to a landing page (such as `docs.firecrawl.dev` → `/introduction`), and matched section roots against their own `/*` include globs.
  - **Eliminated double/triple crawl pacing taxes:** lifted the redundant 900 ms `donsetch-fetch` sleep on crawl requests so `Governor` owns crawl pacing, and tagged cross-process `host_pace` files with the writer PID so a process no longer sleeps 250 ms waiting on its own previous request.
  - **Standalone single-page crawl fallback (`src/crawl/model/inventory.rs`):** kept a valid `200 ContentOk` seed page in its own inventory when it has zero same-host outlinks (e.g., `https://example.com`) instead of returning 0 pages.
  - **CLI crawl stderr stats (`src/cli/tool.rs`):** read `read_chars` and `run.elapsed_ms` from v6 crawl responses so `donsetch crawl` reports real character counts and elapsed seconds on stderr instead of `0 chars · 0.0s`.

### Dependencies

- Bumped `psl` to `2.1.268` (#499), `zstd` to `0.14.5` (#500), `windows-sys` to `0.101.0` (#501), `zip` to `9.9.0` (#502), and `clap` to `4.6.10` (#503).

## [5.7.7] - 2026-12-02

### Fixed

- **Prevent background photo galleries and low-coverage widgets from hijacking pages as `# replay <host>` (#498):**
  - **Grounded, coverage-gated contract mining (`crates/fetch/src/mine.rs`):** restricted link matching to actual navigational links (`a[href], area[href]`, ignoring `<img src>` / `<script src>` / `<iframe src>`), skipped script/style and telemetry/analytics transcript entries, required the chosen `title_field` to appear in visible text, enforced minimum visible-text coverage (`>= 25%` of `<main>` or document text and `>= 150` matched chars on pages `>= 400` chars, plus `>= 2` matched items on 4+ item arrays) for `Collection` contracts, and added proportional coverage / multi-field grounding gates for `HtmlFragment` and `EntityJson`.
  - **Reject bare media galleries & auto-heal stale state:** refused linkless, detail-free photo-gallery / sponsored image-strip arrays (such as Unsplash/Getty creative strips or park media carousels) in both `mine.rs` and `synthesize.rs`, and auto-dropped any pre-existing media-gallery contract in `v5/state.json` inside `replay_contract` before making a network call.
  - **Stop circular transcript-fusion self-confirmation (`crates/fetch/src/fetch.rs`):** verified the V8-rendered DOM first so `fuse_dom_and_transcript` no longer injects background widgets into pages that already pass the contract with `>= 600` chars, and mined against the real rendered DOM whenever it has `>= 400` chars of its own substance.
  - **Preserve cookie-unlocked full HTML in Tier-2 browser harvest (`src/fetch/browser/harvest.rs`):** skipped mining a `route = "replay"` contract when harvested cookies alone already unlocked the full HTML document as `Class::Content` + `ContentOk`.
  - **Contract shape & extraction polish:** expanded `parameter_segment` route-prefix exclusions (`articles`, `photos`, `images`, `products`, `categories`, `parks`, `campgrounds`, etc.) across all path depths, guarded empty `item_keys` intersections, fixed a leading-space typo in `synthesize.rs`'s `security_report` skip list, and fixed the `fuzz/fuzz_targets/extract.rs` `Cow<'_, str>` type mismatch that broke the nightly `fuzz (extract)` CI job.

## [5.7.6] - 2026-12-02

### Changed

- **Separated `donsetch mcp` (server only) from `donsetch setup` (#497):**
  - `donsetch mcp` now always starts the MCP server daemon (stdio or Streamable HTTP) — never opening the config editor on a terminal. When started in stdio mode on a terminal, it prints a single stderr hint (`serving MCP on stdio; press Ctrl-C to stop. To connect an AI agent, run \`donsetch setup\`.`) and keeps serving.
  - `donsetch setup` is now the primary command for interactive agent setup and `connect` / `remove` / `status` / `snippet` / `test`, with separate, focused `donsetch mcp --help` and `donsetch setup --help` screens. Existing `donsetch mcp connect|remove|status|snippet|test|setup` commands remain as working aliases with a stderr deprecation notice (keeping `--json` stdout pure).

### Added

- **Safe, confirmed writes, customized-entry diff protection, and automatic backups in `donsetch setup` (#497):**
  - **Every write in the setup TUI confirms first:** `Space` no longer writes on the agent list; `Enter` opens a scrollable confirmation modal naming the config path, whether `donsetch` is being added or replaced, and the exact entry to write (`y` confirms, `n`/`Esc` cancels; `Enter`/`Space` cannot confirm). `a` previews every affected agent and file in one batch confirmation modal, and `x`/`d`/`Delete` confirms before removing.
  - **Customized-entry protection & true no-ops:** identical existing entries are a no-op (no prompt, no backup, no write; empty `"env": {}` objects matching identical command/args are treated as unchanged). When an existing `donsetch` entry differs across any of the 9 harnesses (JSON, OpenCode v1/v2 `environment`, Oh My Pi `disabledServers`, Hermes YAML, Codex TOML `[mcp_servers.donsetch.env]`/subtables, or Pi `settings.json`), the TUI shows the old vs new entry, flags binary changes (`This entry currently runs X; replace it with Y?`), and lists every dropped env var, extra arg, key, or subtable. Non-interactive `donsetch setup connect` leaves differing entries untouched, prints the full diff, and exits non-zero unless `--replace` (or `--force`) is passed.
  - **Automatic per-session backups & symlink preservation:** before the first write to any existing config file in a session, DonSeTch copies it to a sibling `<name>.donsetch-backup-<YYYYMMDD-HHMMSS>` file (preserving `0600` permissions on sensitive configs, keeping dotfiles symlinks intact, flagging JSONC comment reformatting before write, and printing the backup path in CLI output, `--json`, TUI toasts, and post-TUI exit summary).

### Fixed

- **CLI safety & edge-case fixes across management commands:**
  - `--help` / `-h` on any subcommand (`donsetch keys clear --help`, `donsetch proxy clear --help`, `donsetch settings reset --help`, `donsetch setup connect --help`, `donsetch mcp --http --help`) now prints help safely instead of executing destructive actions, starting the server, or failing on missing positionals.
  - `donsetch mcp --stdio` and `--supervised` now override `[transport] kind = "http"` in `donsetch.toml` / `DONSETCH_TRANSPORT__KIND=http` (fixing `donsetch setup test` when HTTP transport is configured), and `donsetch setup test` now surfaces child stderr startup errors when a handshake fails.
  - `donsetch setup --project` / `--npx` / `--use-path` / `--command` now pass flags to interactive setup instead of failing with `unknown subcommand`, `donsetch setup <agent>` shorthand validates flags through `cli::args::Spec`, and `donsetch setup connect all --json` always emits one valid JSON document even on partial conflicts/errors.
  - Fixed Hermes YAML block editing swallowing trailing sibling/footer comments and Codex TOML stripping swallowing trailing `[[array_of_tables]]` sections or missing single-quoted `[mcp_servers.'donsetch'.*]` subtables.

## [5.7.5] - 2026-12-01

### Added

- **Interactive Browser, Search, Fetch, and Proxy controls in `donsetch settings` TUI:**
  - **Browser tab (`donsetch settings browser` / `donsetch browser manage`):** added live **Browser Controls & Lanes** (warm lane, stop lanes, install/update Bladebro, clear all replay contracts, reset all keeping cookies, full reset with safety confirmation modal) and an interactive **Learned Hosts** browser showing live per-host cookies, replay contracts, cached renders, and backoff status with a 3-choice reset modal (`Enter`), quick hotkeys (`c` clear contracts only, `x`/`K` reset host keeping cookies, `d` full reset confirmation, `r` refresh), and live `/` search.
  - **Direct tab jumping:** `donsetch settings <tab>` and `donsetch settings --tab <tab>` jump straight to any tab (`search`, `fetch`, `providers`, `proxies`, `browser`, `server`, `rules`, `presets`, plus aliases like `keys`).
  - **Interactive operational resets across remaining tabs:** added **Reset Search Engine Health & Backoff** on the Search tab, **Clear Fetch Page Cache (Keep Cookies)** on the Fetch tab, and **Reset Burned Proxy & Direct Health** on the Proxies tab, all also discoverable via `/` search.
  - **Beginner-friendly `donsetch browser reset` TTY prompt & flags:** running `donsetch browser reset <host>` in an interactive terminal when `<host>` has harvested cookies now prompts with exact cookie/contract/render counts and a safe default (`[2] Reset host, keep cookies`), plus `[1]` contracts only, `[3]` full reset, `[4]` open Browser Settings TUI, and `[q]` cancel. Added `--interactive`/`-i` and `--yes`/`-y`; non-TTY scripts and explicit flags (`--contracts`, `--keep-cookies`, `--yes`) never prompt.
- **Hard dual-surface TUI & documentation rules in `AGENTS.md`:** codified that every new config knob, CLI management flag, or operational action must ship both scriptable CLI flags and a beginner-friendly interactive control inside `donsetch settings`, and must be cleanly documented across CLI `--help`, in-TUI help, `README.md`, and the owning guides (updated top-level `--help`, `settings --help`, `browser --help`, `proxy`/`keys`/`rules`/`config` help pointers, `docs/setup.md`, and `docs/proxies.md`).

## [5.7.4] - 2026-12-01

### Added

- **Selective `donsetch browser reset` flags (`--keep-cookies`, `--contracts`) (#496):**
  - `donsetch browser reset [host] --keep-cookies` clears learned browser state, backoff, cached renders, and mined replay contracts while preserving harvested/session cookies in `v5/state.json`.
  - `donsetch browser reset [host] --contracts` surgically clears only mined replay contracts (and `"contract"` harvest hints) while keeping cookies, cached renders, browser ledger, and warm lanes intact, and points out `www.`/apex sibling contracts when the passed host has none.
  - All reset modes now report exact counts of removed vs preserved cookies, contracts, and cached renders.

### Fixed

- **Cross-process Tier-2 browser lane isolation and render ownership verification (#493):**
  - Added per-lane cross-process OS advisory file locks (`<cache>/browser/laneN/.donsetch-lane.lock` via `File::try_lock` on Linux, macOS, and Windows) so concurrent DonSeTch processes (e.g. `donsetch mcp` alongside CLI `donsetch fetch`) automatically fan across free lanes or wait cleanly inside the caller's deadline instead of driving the same Bladebro tab simultaneously; `last_url` now reads from disk and `donsetch browser status` reports lanes held by another process.
  - Added defense-in-depth render ownership verification (`verify_render_ownership`) combining main-frame CDP `Network.requestWillBeSent` redirect-chain tracking, Bladebro `navigate` vs post-wait `eval` URL consistency (even with `browser.harvest = off`), and cross-site guards in `browser::store::{put_verified,fresh}` so an unrelated or hijacked page can never be returned as `ContentOk` or written to/served from `browser:cache`.
- **Yahoo Search HTTP/1.1, `/_bv/v.gif` verification beacon flow, and burned-direct proxy failover (#494):**
  - Forced HTTP/1.1 (`http1_only`, HTTP/1.1 ALPN with no HTTP/2 ALPS) on Yahoo Search requests so Yahoo ATS no longer resets HTTP/2 connections with `ERR_HTTP2_PROTOCOL_ERROR` / empty 500s.
  - Completed Yahoo's `/_bv/v.gif` verification beacon flow (`307 -> /_bv/v.gif` returning either a second `307` or a `200`/`204` pixel + `Set-Cookie`), forwarding accumulated hop cookies in a request-local `Cookie` header on the same egress lane and reissuing the search URL over HTTP/1.1.
  - Registered configured `proxy.all` / `proxy.https` routes in `EgressPool`, attributed `env_proxy` requests to their actual proxy id, scoped SERP ledger lanes (`serp` vs `serp-proxy`), and rescued direct-burned engines through any unburned configured proxy (`proxy.pool` or `proxy.all`, including single-proxy sharing) before benching them.
- **Paced search skips are not lane failures (merges PR #495) and search/state reliability polish:**
  - Merged PR #495 adding `"paced"` (plus `"dead-proxy"` and `"invalid-config"`) to `ledger::classify`'s `None` arm so concurrent MCP search bursts never rest healthy engines for minutes; also excluded `"paced"` and `"skipped"` from `asked` request counts and `schedule::failed_initial_count`.
  - Preserved Pass-1 `nav_url` across Tier-2 Pass-2 reloads, replaced panicking `Tier2::warm` lease with a bounded `lease_within` error, and switched concurrent search/crawl state saves (`egress-health.json`, `search-health.json`, `search-outcome.json`, `search-families.json`, `crawl-governor.json`) to unique per-write atomic temp paths (`write_private_atomic`).

## [5.7.3] - 2026-11-30

### Added

- **Per-call Tier-2 retry budget, adaptive wait learning, and step-level escalation telemetry:**
  - `BrowserMemory` now learns `clear_ms_ewma` (EWMA of challenge clear times), `reload_helped` / `reload_wasted` (so hosts where a Pass-2 reload never clears skip Pass 2 automatically on subsequent visits), and `shell_rescued` / `last_shell_rescue` (so SPA shells that required browser hydration go straight to Tier 2 with a 6-hour graduation recheck).
  - Apex ↔ `www.` sibling intelligence sharing in `GhostState`: learned wall streaks, Tier-2 render outcomes, clear-time EWMAs, and reload history transfer automatically between `example.com` and `www.example.com`.
  - Tier-2 escalation traces now report `pass1 <ms> + reload <ms>` when a bounded reload runs, giving callers clear visibility into retry latency.
- **Zstd-compressed Reddit expanded-thread cache:**
  - Bounded in-memory cache (`ExpandedCache`, 12 threads max, 5-minute TTL, 6 MiB compressed budget, keyed by canonical URL + `sort`) checked before Tier 1 so `offset=` pagination and repeat reads of expanded Reddit threads answer in ~190–290 ms instead of re-fetching 40–60 partial requests (bypassed on `since_last`).

### Changed

- **Fast, complete Reddit comment-tree expansion (merges PR #492 + concurrency, dedup, and O(N) HTML parsing):**
  - Merged PR #492 (`fix(reddit): expand threads past the first page`) fixing missing `cursor` POST form payloads, prefix tag matching on `<shreddit-comment-tree-stats>` / `<shreddit-comment-action-row>`, and `login-step` continue-page checks.
  - Added `Accept: text/vnd.reddit.partial+html` on `/svc/shreddit/more-comments/`, concurrent wave expansion (`WAVE_CONCURRENCY = 3` respecting the 10-request rate reserve, with transient stream-reset tolerance), base64 branch-cursor deduplication eliminating redundant no-JS `<a slot="more-comments-permalink">` sibling fetches and phantom `(+N more replies)` badges, SIMD `memchr` tag scanning, and a single-pass O(N) `reddit_html` extractor with `LazyLock<Selector>`.
  - Live `dist-thin` proof: `r/camping/comments/1ble2u3` drops from ~19 s (120/169 comments) to **11.6 s (164/169 comments, 42/42 spliced, 0 unfollowed)** with page 2 (`offset=15000`) in **188 ms**; `r/toddlers/comments/10vbd93` serves **222/223 comments** in **13.9 s**.
- **Major Tier 1 + Tier 2 speedups without weakening stealth (`bladebro audit`: 108/108 pass):**
  - Tier 1 skips pointless `__cf_bm`-only cookie retries when `cf-mitigated: challenge` is returned without `cf_clearance`, cutting failed Tier-1 Cloudflare rounds from 3.44 s to **1.3–1.4 s**.
  - Tier 2 tightens Pass-1 `READY` wait windows (4–7 s for challenges, 3–5 s for SPA shells, or learned `clear_ms_ewma`), exits immediately (`0 ms` wait) on non-auto-solving interactive captchas (DataDome `captcha-delivery`, hCaptcha, reCAPTCHA, `#px-captcha`), removes the fixed 5 s network-idle stall from `reload_plan`, caps Pass-2 reloads to 3–5 s with a per-call retry ceiling (16 s warm / 20 s cold), and skips blind reloads on DataDome/PerimeterX 403 walls and hosts with `reload_wasted > reload_helped`.
  - Live `dist-thin` proof: ZoomInfo drops from **35.3–36 s** to **24.3 s** (cold #1) → **15.2 s** (warm #2, reload skipped) → **1.4 s** (#3 exhausted, 0 ms Tier 2); Yelp DataDome drops from **18.4 s** to **11.4 s**; Capterra **2.8 s**, Etsy **5.8 s**, Reuters `www` sibling **7.4 s**, Lviv Turnstile cache hit **22 ms**.
- **Anti-bad-caching guards and bounded render cache:**
  - `judge.rs` refuses to cache `auth_shell` walls, transient HTTP 200 outage/error/cookie-gate DOMs (< 600 chars), and thin < 120-char shells; `store.rs` bumps cache schema to `2` with an 8 MiB per-entry cap and a 64 MiB LRU disk budget; `note_browser_render_reused` debounces disk flushes in long-lived MCP processes.
- **Smart RAM efficiency across both Rust and warm Chromium lanes (without lazy browser shutdown):**
  - Shared a single `Arc<Fetcher>` across `Daemon::fetcher`, `Daemon::crawler`, and `Daemon::searcher`; capped idle HTTP worker runtimes (`MAX_IDLE_WORKERS = 4`), per-worker client wires (`MAX_WORKER_WIRES = 8`), idle connections per host (`2`, 45 s timeout), and actively evicted expired `PrewarmCache` entries (`donsetch mcp` starts at **19.8 MB RSS** and stays flat across repeated searches).
  - After every Tier-2 render and CDP cookie capture, DonSeTch now clears navigation history (`Page.resetNavigationHistory`), parks the warm tab on `about:blank`, triggers V8 GC (`HeapProfiler.collectGarbage`), purges JS memory (`Memory.forciblyPurgeJavaScriptMemory`), and sends Chromium's native critical memory-pressure signal (`Memory.simulatePressureNotification`), reclaiming **24%–60% of Chrome PSS** (531–1,014 MB unparked → **405 MB parked**) while keeping Chrome 100% warm (0 ms relaunch, cookies/profile/stealth intact).

## [5.7.2] - 2026-11-30

### Added

- **Interactive `donsetch mcp` setup TUI & one-command cross-platform agent auto-setup (`donsetch mcp`, alias `donsetch setup`):**
  - Running `donsetch mcp` in an interactive terminal now launches a Crimson-Noir Agent Setup TUI instead of hanging silently on stdin, while piped MCP hosts (`stdin` not a TTY) and daemon flags (`--supervised`, `--stdio`, `--http`) continue to speak raw JSON-RPC on stdout with zero extra output.
  - First-class automatic setup and clean removal across Linux, macOS, and Windows for **Hermes Agent** (`~/.hermes/config.yaml`, comment-preserving YAML), **OpenCode** (`~/.config/opencode/opencode.json`, auto-detecting both v2 `mcp.servers.<name>` and v1 `mcp.<name>` schemas), **Oh My Pi (`omp`)** (`~/.omp/agent/mcp.json`, clearing `disabledServers` entries), **Pi** (native extension `pi install npm:donsetch` with `~/.pi/agent/settings.json` fallback), **Claude Code (CLI)** (`~/.claude.json`), **Claude Desktop (App)** (including Windows Microsoft Store MSIX package paths), **Codex (CLI & Desktop App)** (`~/.codex/config.toml`, comment-preserving TOML), **Cursor** (`~/.cursor/mcp.json`), and project-local `.mcp.json`.
  - Handles real-world config quirks safely: UTF-8 BOMs, JSONC comments and trailing commas, Windows `\\?\` verbatim paths and backslash quoting, Homebrew Cellar symlink resolution, atomic writes preserving file permissions (`0600` on sensitive files), and `--project`, `--use-path`, `--npx`, `--command <PATH>`, and `--dry-run` options.
  - Scriptable subcommands: `donsetch mcp connect <agent|all>`, `donsetch mcp remove <agent>`, `donsetch mcp status [--json]`, `donsetch mcp snippet [agent] [--http]`, and `donsetch mcp test [--json]` (runs a live JSON-RPC `initialize` + `tools/list` self-test). Also wired directly into `donsetch settings` (Server tab) and `donsetch doctor --mcp`.
  - Upgraded the npm installer completion card (`npm/install.js`), top-level help (`donsetch --help`), and unknown-command error suggestions to guide beginners straight to `donsetch mcp`, `donsetch doctor`, and `donsetch settings`, alongside complete automatic + manual setup documentation in `README.md`, `docs/setup.md`, and `npm/README.md`.
- **Reddit comment-tree continuation in HTML reads (#489):**
  - `web_fetch` / `donsetch fetch` on Reddit comment permalinks now expands `<faceplate-partial method="post" src="/svc/shreddit/more-comments/...">` and `"continue this thread"` / `"more replies"` branches within the caller's deadline using a per-host rate ledger (headerless decrement, 10-request reserve, `429` cooldown without retry, session-cookie guard, login-step refusal, `thingid` deduplication, 1,000-comment render cap, and honest served/stated stop-reason partial notices).

### Changed

- **`web_fetch` change notice names what is compared and this read's route (#491).** The one-line notice prepended to a changed read was `*[changed since last fetch (changed, 1023s ago) : since_last=true returns just the delta]*`, which agents took to mean the site had changed. The check compares the fingerprint of the returned markdown with that of this server's previous read of the URL, whichever route produced either, so a local read after a browser render of a script-filled page was marked changed while the site served the same content. The notice is now `*[differs vs donsetch read 1023s ago; this read: no browser; to get only changed sections: since_last=true]*`, where `this read` is mapped from `structuredContent.transport`: `browser cache`, `browser`, or `no browser` when the field is absent. Structured fields (`changed`, `changed_sections`, `transport`) and the `since_last` output are unchanged.

### Fixed

- **Restored `fetch_url_shape_error` diagnostic for malformed URLs (#488):** `resolve_fetch_url` in `web_fetch` now preserves the exact actionable shape diagnostic for scheme-less URLs, bad schemes, and malformed inputs instead of generic fallback errors.
- **Filtered static Meta ServerJS lookup tables and MIME/accept lists in inline JS extraction (#490):** `jsdata` extraction no longer misreads Facebook/Meta `__bbox.define` module tuple arrays, ISO country/phone-code lookup maps, or comma-separated MIME/extension accept lists as page prose, returning honest `Incomplete` on `--tier2 off` and clean Page profile text on `--tier2 auto`.
- **Removed unused `ed25519-dalek` dependency:** eliminated the unused `curve25519-dalek 4.1.3` transitive crate flagged by `RUSTSEC-2026-0620` in `cargo-deny`.

## [5.7.1] - 2026-11-29

### Added

- **Per-call tier-2 and locale controls on `web_fetch`:**
  - `tier2` (`--tier2 auto|force|off`): choose automatic escalation (default), force a direct owned-browser render (respecting the global `browser.tier = off` kill-switch), or forbid browser escalation for strictly local HTTP/V8 latency-critical calls.
  - `lang` (`--lang <BCP-47>`): explicit per-call `Accept-Language` and Tier-2 browser locale emulation (`BLADE_LOCALE`), plus wiring `[persona] locale` and `[persona] timezone` (`BLADE_TZ`) across Tier 1 and Tier 2 (and stripping ambient `BLADE_PROXY`).
- **Richer structured output for agents:**
  - `ContentKind::Json` and `ContentKind::Text` for non-HTML JSON APIs and plain-text endpoints instead of lumping them under `Page`.
  - `next_page_kind` (`"pagination"` vs `"navigation"`) alongside `next_page` (with `<base href>` support) so agents can distinguish multi-page articles from book/doc chapter navigation.
  - `script` surfaced in `web_fetch` `[meta]` for non-Latin documents, `S`/`L` handle resolution in `web_screenshot`, and explicit `robots.txt` policy documentation for `web_fetch` vs `web_crawl`.

### Fixed

- **Authoritative HTTP status & transport error taxonomy (no more false bot walls on 204/5xx/EOF):**
  - Empty `2xx` responses (`204 No Content`, `205`, 0-byte/whitespace `200`) now classify as `Class::Empty` / `Verdict::Empty` (`code: "content.empty"`, `errorKind: "permanent"`) on attempt 1 with zero identity retries and zero Tier-2/unlocker escalation.
  - Upstream `5xx` errors (`500`, `502`, `504`, and plain origin `503` without vendor/WAF markers) now classify as `Verdict::ServerError` (`code: "server.error"`, `errorKind: "transient"`) instead of `wall.blocked` + `permanent`, never triggering Tier-2/unlocker escalation or crawl wall circuit breakers (while Cloudflare/vendor `503` challenges remain `Challenge`).
  - Wired `classify_handshake_msg` into the v5 fetch layer and made `fetch_error_code` / `fetch_error_kind` exhaustive across `Tls`, `Io`, `Http`, `Timeout`, `TooManyRedirects`, `InvalidUrl`, and `Browser` so transport/EOF failures (e.g. `httpstat.us/500`) report honest `network.*` / `tls.*` transient codes instead of falling through to `content.extract`.
- **Tier-2 Cloudflare stealth auto-clear, challenge reload, and reliability fixes:**
  - Fixed Cloudflare managed JS / Turnstile challenges (verified live on `https://lviv.energy-ua.info/grupa/5-1`) that Bladebro cleared but DonSeTch failed: `READY` now waits on `"Performing security verification"`, `"checking if the site connection is secure"`, and active challenge iframes (up to 10 s when budget allows, still 0 ms on real pages and terminal hard blocks), `render::read` unwraps post-wait `SNAPSHOT_JS` (`location.href`, `navigation.responseStatus`, `outerHTML`) so cleared step-1 `⚠ blocked:`/`403` logs no longer reject solved pages, and Tier 2 performs one bounded `reload` + `wait(condition="network")` pass on transient challenges when budget permits.
  - Fixed the `HarvestSlot` permanent per-host leak (and concurrent release deadlock) in MCP mode so background harvesting runs whenever needed instead of once per daemon lifetime.
  - Moved `FailClass::Block` recording after Tier 2 so normal Tier-1 walls on 4-URL batches no longer arm the 15-minute Tier-2 IP-health lockout; removed the `try_bypass` early-skip so configured unlockers still run when Tier 2 renders and `judge` rejects the page; hardened `judge` to reject all HTTP `>= 400` statuses (never caching 500/502/504 error pages as `200 ContentOk`); fixed post-extraction Tier-2 rescue to recompute `login_redirected`, `auth_gate`, `not_the_page`, and `page_content`; stopped `tier2_first` failures on known-walled hosts from burning 20 s on doomed Tier-1 searches; improved tight-deadline `with_tier2_reserve` sharing and coalesced `rendered_age_ms` reporting; preserved mined `replay` routes across static HTML fetches and apex/`www.` host redirects; fixed `browser.idle_secs = 0` warmth detection, lane lease deadline timeouts, CDP `Sensor` cleanup on read errors, macOS Chrome cookie identity binding, `donsetch browser reset` (stopping lanes even when `tier = off` or `lanes` lowered, and clearing wall streaks/needs_tier2), and `donsetch browser warm` error reporting.
- **Crawl + Tier-2 fixes:** prevented 204/5xx pages from tripping host wall circuit breakers, handled Cloudflare 503 challenges before the throttle loop, stopped `browser:cache` hits from burning host escalation caps or poisoning `"direct"` HTTP lane latency EWMA, reused cached seed renders in `full`/`run` mode instead of aborting with 0 pages, bounded crawl escalations by `deadline_at`, and fixed governor disk TTL expiration.
- **Batching, screenshots, change tracking, and extraction fixes:**
  - Fixed batch `web_fetch` `max_chars` double-charging slice markers, frontmatter/title accounting mismatches, and silent 0-char `ok: true` delivery (returning `code: "input.budget"` with recommended minimum `max_chars` when the budget leaves zero content).
  - `web_screenshot` now classifies the captured page's DOM/title/HTTP status (including Cloudflare `"Sorry, you have been blocked"` and `chrome-error://`) and reports honest `ok: false`, `verdict`, `code`, and `next_action` alongside the PNG capture.
  - `since_last` change reports now emit bounded new content/diffs directly (fixing unactionable `changed: (intro)` on single-block/JSON endpoints like `httpbin.org/uuid`), and `split_sections` ignores `#` inside fenced code blocks.
  - Fixed non-Latin SPA extraction in `jsdata.rs` (`is_alphabetic()`), wired extracted document language into `view` `focus` stemming/stopwords, skipped hidden DOM elements in `fallback.rs`, cross-checked stale `<html lang="en">` against dominant non-Latin scripts and comma-separated `meta content-language`, and fixed split WSJ `"By"` + linked author lines and structured JSON-LD author parsing.
- **Search quality, BYOK honesty, disambiguation, and locale:**
  - Fixed single-provider BYOK searches unconditionally reporting `degraded: true`, `confidence: "medium"`, and `"limited independent evidence; retry for confirmation"` (`assess_byok`), recognized `"degraded"` engine reports properly, skipped caching `Confidence::Low` BYOK junk, and applied `-term` exclusions, coverage penalties, and official-domain lifting to BYOK results.
  - Added lexical homonym sense disambiguation (demoting off-domain gaming/corrosion senses like `sulfur.gg`/Facepunch on programming queries like `"rust 2026 edition changes"` while preventing gaming/everyday queries from hijacking `official_domains`), fixed the dead `ddg_html` official-recall branch, extended `rank::source_type` to official/community/reference subdomains (`*.rust-lang.org`, `docs.rs`, `crates.io`, `rust-lang.github.io`, `*.wikipedia.org`), skipped dead BM25+/RM3 compute when `tie_window == 0.0`, wired Brave `lang`/`country` and `Accept-Language` on explicit `lang`, updated plugin `RESERVED_NAMES`, and eliminated quadratic rank lookup in `byok/parallel.rs`.

## [5.7.0] - 2026-11-29

### Added

- **Tier 2: an owned browser that renders what the local engine cannot read.** When `web_fetch`/`donsetch fetch` gets only a wall or an empty shell, one owned [Bladebro](https://github.com/dondai44423/bladebro) browser renders that page and hands back the live DOM, which the existing extractor, wall detector and content contract judge exactly like a served document — a rendered challenge page, empty read, or blocking HTTP status (`401`/`403`/`429`/`503`) is still reported honestly as a wall, and nothing is trusted on the browser's own `ok`. The result names its transport (`browser:laneN`) and carries the escalation trace (`tier2 render` / `tier2 judge`), and `meta.rendered` tells a caller it is holding a snapshot.
  - **Automatic native Bladebro installation across every install & update path:** every shipped release archive (`linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`, `win32-x64`), the npm installer (`npm/install.js`), and the Docker image now bundle the SHA-256-verified native Bladebro (`v4.8.4`) companion binary right beside `donsetch(.exe)`, kept in sync across `donsetch update` and `donsetch rollback`. Existing users upgrading from `v5.6.x` (whose older updater skipped the new sibling) and source/`cargo install` users automatically download and SHA-256-verify native Bladebro on first tier-2 need (landing beside `donsetch` or in `<cache>/bin/`, outside `<cache>/browser/` so `donsetch browser reset` never deletes it) with zero restart, or on demand via `donsetch browser install [--force]`. `DONSETCH_NO_AUTO_BLADEBRO=1` or `donsetch browser off` opts out cleanly.
  - **Tier 1 stays the default and never pays for it:** the browser starts only where the local engine failed, only inside the caller's remaining deadline (including lane ping/launch overhead), and a page the engine read as content is never escalated. Measured on `dist-thin` (13 defended sites, cold sandbox): **10/13 content on Pass 1** (with `example.com` 0.51 s and `wiki-rust` 0.66 s untouched on `local`), **7/7 rendered hosts served from `browser:cache` in 30–150 ms on Pass 2**, and Chewy (429), Home Depot (Akamai), and Yelp (DataDome) stay honest walls.
  - **Capped tier 2 in `web_crawl`:** a direct crawl may escalate at most **once per host** (capped at 2 escalations per crawl job, persisted across resumes, never escalating auth/paywalls/429s or proxied lanes). One render unlocks the seed/page DOM and harvests state into the shared session so subsequent pages ride tier 1 — if the browser also walls or a later page still walls, the crawl stops immediately with `RunStop::Walled` and an honest `wall` report, surfacing `tier2_renders` in summaries and digests. Measured (`dist-thin`): clean docs spend 0 renders; `etsy.com` and `g2.com/categories/crm` crawl 3/3 pages on 1 render each; `homedepot.com` stops cleanly at `stop=walled` (`challenge(akamai)`) on 1 render.
  - **True Bladebro stealth & fast failure (no nerfed navigation, no 20 s dead-wall stalls):** lanes seed Bladebro's `profile/`, `.warmed`, `.fingerprint.json`, `.template.guard`, and `knowledge/` (never `logins.json`), cutting cold lane start from 12.6 s to **3.4 s** and unlocking DataDome-protected pages like Yelp (15.9k chars). Plans pipe over stdin (`run - --json`) and navigate **natively without blocking images, fonts, or trackers**, prepend `about:blank` only when repeating the lane's exact last URL, cap post-navigate `wait` to 4–7 s, and exit in **0 ms** on terminal hard blocks (`429`/`404`/`5xx`, `Access Denied`, empty script-less pages). Tier 1 also stops rotating identities on empty-body `429` or repeated `429` rate limits, and tier 2 skips login redirects and sign-in pages — cutting Home Depot failure from 25.5 s to **4.5–4.9 s** (699–907 ms browser) and Chewy from 34.1 s to **9.2 s** (2.5 s on retry). Post-extraction unhydrated 200 shells (e.g. Canva/Nordstrom) also escalate once to tier 2 and record the local miss for future `tier2_first` learning. Verified via `bladebro audit`: 103/103 vectors, 4/4 boot checks, and 5/5 cross-restart fingerprint stability.
  - **No "thin shell" in tier 2.** A shell is a tier-1 finding (markup that never ran). A rendered page with little text is either a page that really is short or a check that has not cleared — and the lane's own report (`see (N chars)`, `⚠ blocked: <vendor>`, `⚠ http: <code>`) tells them apart, treating Bladebro's own empty-page sentinel (`"page has no text content"`) as 0 chars, reading the final `eval` artifact when both `see` and `eval` spill to disk while cleaning up every artifact file, and skipping HTML extraction when the lane itself reports failure.
  - **Learned per-host render cache lifetimes & single-flight coalescing:** renders are stored under `<cache>/browser/renders` (bounded cap, fragment-normalized keys, preserving canonical `final_url` and `text_hash`, expired-first LRU eviction, PID+seq atomic writes, direct-only and never serving proxied reads or PDFs) and answer repeat reads in milliseconds (`transport: browser:cache`, `rendered_age_ms`, `render_reused`). Each render file stores its own `(at, text_hash)` so per-host adaptive `render_ttl` (`60 s..render_ttl_secs`) learns accurately across interleaved multi-page browsing — shrinking on churn and expanding on stability. Parallel requests for the same uncached URL coalesce behind a per-URL single-flight lock so Chrome renders once and siblings reuse the cached snapshot in 0 ms. `since_last`, sub-hops, and login redirects never cache or harvest.
  - **Zero-delay MCP harvest, RFC 6265 subdomain cookies & isolated proofs:** while the page's own program runs, a passive DevTools sensor attaches directly to warm lanes in ~3 ms (skipping `bladebro state tabs` `ping`), discovers the port from `<lane_home>/logs/chrome-last-launch.log` across Linux/macOS/Windows, trims Chromium's CDP network buffer (`12 MB / 4 MB` instead of `64 MB / 16 MB`), drops static assets/telemetry hosts and non-JSON entries before queueing, base64-encodes POST/GraphQL request bodies (including `postDataEntries`), captures JSON bodies on `Network.loadingFinished`, reads cookies directly over the same open WebSocket via `Network.getCookies` (~2 ms, dropping already-expired cookies, bounding session cookies to 6 h, and prioritizing WAF clearance/`HttpOnly`/`Secure` tokens before the 96-cookie cap), and exits drain immediately once pending replies arrive. Cookie storage and redirect hops obey RFC 6265 §5.1.3 domain scoping (sharing validated `.site.com` cookies across `apex`/`www`/`api` subdomains while isolating host-only cookies and blocking PSL/cross-site domains). Both cookie and contract proofs run on an **isolated worker clone** (never polluting the live jar or racing concurrent tasks), bind browser cookies to Chrome identities, prove against canonical `final_url` through the full generic content contract (rejecting HTTP 200 SPA shells and login redirects), and stage candidate cookies during contract proof so cookie-gated SPA GraphQL APIs succeed even when HTML is a shell. In persistent MCP servers, per-host deduplicated harvest proofs run asynchronously in the background (**0 ms** added to `web_fetch`), letting subsequent URLs like `reuters.com/world/` load locally in **0.64–0.77 s** with zero browser; one-shot CLI runs tight 2.5 s proofs inline. Shape-aware break tracking (`harvest_broken`) drops dead cookies without falsely breaking unrelated contract routes across both `web_fetch` and `web_crawl`.
  - **Learned escalation, natural graduation, cross-process merge & per-host IP-health guard:** each host records render outcomes (`DomainProfile::browser`) with dirty-key cross-process merging in `ghost-state.json` so concurrent CLI and MCP processes never clobber each other's learned hosts; hosts whose renders never carry content pause escalation for 6 h; browser `429` responses (short-circuiting immediately without hammering tier 1), repeated post-success render failures, or bursts of 4+ local blocks/429s within 10 min arm progressive per-host IP-health backoff (`15 min..6 h`, suppressing both tier-2 escalation and background probes); hosts without active harvested state covering the URL go **browser-first** (`tier2_first`, e.g. DoorDash 16.39 s → 7.14 s, excluding PDFs/JSON/adapters) and automatically re-probe tier 1 after 6 h so sites that drop their wall graduate back to plain HTTP even in CLI-only usage. Background probes also require `Class::Content` before clearing a wall.
  - **Parallel lanes & tri-OS hardening:** lanes live under `<cache>/browser/laneN` (default `lanes = 2`, idle 300 s, seeded once from Bladebro's seasoned profile including `dirs::data_local_dir()/blade`), exercised concurrently under live MCP batches (`browser:lane0` + `browser:lane1` with zero cross-tab contamination). Fixed `payload_path` parsing for paths with spaces, CDP WebSocket EOF spin loops, stale warm-lane detection (verifying live `cli.sock` on Unix), and caller budget accounting across lane ping + render.
  - **Controls, diagnostics & cleanup:** `donsetch browser on|off|install [--force]|status|warm|reset [host]` (full reset stops lanes and clears browser files, `ghost-state.json` browser ledger, and harvested cookies/contracts in `v5/state.json`; passing `<host>` surgically resets only that host while keeping lanes warm) plus `donsetch browser harvest [on|off|status]` (explicitly documenting what turning harvesting off gains vs. loses and what still works; strict flag parsing, `--json`, surfacing `harvest`, `render_ttl`, `render_reused`, harvest counters, and IP backoff), `[browser] tier = "auto" | "off"`, `lanes`, `idle_secs`, `deadline_floor_ms`, `render_ttl_secs`, `harvest`, `seed`, `bladebro_path` in `donsetch settings` (with updated trade-off help); `donsetch doctor` now displays the `"Browser tier (tier 2)"` check; `donsetch stop` shuts lanes down; and dead v4 routing/cookie-vault code (`route_for`, `route_for_class`, `record_warm_*`, `CookieRecord`, `LegacyState`) was removed from `src/state.rs` while keeping backward-compatible deserialization of existing state files.
  - **Changed:** the `tier` parameter's removal note now explains the automatic behaviour, and the walled next-action names the browser that already tried instead of telling the caller to open one.

## [5.6.1] - 2026-11-28

### Added

- **Fast cross-platform YouTube adapter with opt-in transcripts.** `web_fetch` and `donsetch fetch` now acquire YouTube video records directly via parallel `IOS` + `WEB` Innertube player calls (with `ANDROID` and watch-page HTML fallback, zero external `yt-dlp` or Python dependencies) across `/watch`, `youtu.be/`, `/shorts/`, `/live/`, `/embed/`, `youtube-nocookie.com`, `m.youtube.com`, and `music.youtube.com`.
  - **Token-efficient by default:** omits transcripts unless asked, returning a compact video card (title, channel, publish date, duration, views, likes, category, parsed chapters, description), a one-line availability hint, and `meta.transcript_available` (~566 ms cold on a 2-hour video vs >1,030 ms / 1.53 MB watch HTML).
  - **Opt-in `transcript` control (`--transcript` / `--transcript=<lang>`, MCP `transcript: true | "<lang>"`):** fetches a single compact `srv1` XML caption track (with `srv3`/`json3` parsing, rolling-cue dedup, chapter-aligned timestamped paragraphs, language matching, and `&tlang=` auto-translation) and feeds it into the shared `focus`, `must_contain`, `toc`, `section`, and `offset` views (~917 ms cold for a focused 2-hour lecture transcript; 10-minute bounded in-memory video + transcript cache).
  - **Honest unavailability:** deleted, private, and members-only videos return immediate 404/403 structured errors (~457 ms) instead of falling through to a generic watch shell.

### Fixed

- **Eliminated v5.6.0 fetch slowdowns and dead-shell stalls without losing stealth.**
  - Fixed a content-mode performance bug where `navigator.sendBeacon()` called synchronous blocking `netFetch` (freezing V8 for 5–10 s on analytics beacons like `indeed.com`), and added a universal stall/no-progress early exit (`1.5 s` idle / `4.0 s` busy with no text growth or non-telemetry `2xx` data responses) so dead or walled JS shells fail fast instead of burning the 12–20 s wall ceiling.
  - Narrowed `is_telemetry_url` so first-party APIs (`www.tiktok.com`, `hubspot.com`, `licdn.com`) are no longer short-circuited while actual telemetry hosts (`analytics.tiktok.com`, `*.tiktokv.com` monitor/collector endpoints, `snap.licdn.com`, `track.hubspot.com`) are filtered; restricted cookie-handshake retries to actual challenge wall classes (capped to 2 per encounter with turn refund so remembered hosts never starve fallback identities); prevented duplicate `chrome` retries on Linux; capped WAF reload wall clock to 10 s; and skipped V8 completely when HTML contains no `<script>` tag.
  - Pooled content-lane asset prefetch onto a single lightweight HTTP/2 runtime reusing the already-parsed DOM instead of spawning 6 OS threads and 6 cold BoringSSL pools.
- **Fixed v5.6.0 false positives and stealth/synthesis regressions.**
  - Small, complete static pages with real prose and zero app scripts (e.g. `example.com`, `info.cern.ch`, concise docs/status pages) now pass the generic content contract on attempt 1 with zero retries and zero V8; the final framework-shell gate no longer rejects confirmed `page_content`, PDFs, or JSON payloads; and `OUTAGE` detection no longer triggers on bare `"we're sorry"` outside error/outage context.
  - `Identity::script_view()` now passes `self.reference()` for every browser identity (`chrome-win`, `chrome`, `chrome-local`) instead of only `chrome-local`; challenge-host HTML `id` hydration strips comments/scripts/styles and parses attributes properly; `walk_body` restricts `alt`/`aria-label` counting to media/card elements; `url_terms` in dual-plane fusion only reads actual search-query parameter names so tracking/market params (`utm_*`, `intl=nosplash`) no longer break entity synthesis or leak side-panel widgets on search URLs; and `search_route` tightens ambiguous single-letter 404 rewrites to search/shop paths.
- **Dependencies & CI (#479–#487).** Updated `psl` (`2.1.253 → 2.1.262`), `brotli` (`9.1.1 → 9.1.3`), `rustls-pki-types` (`1.15.1 → 1.16.0`), `regex` (`1.13.1 → 1.13.2`), `clap` (`4.6.8 → 4.6.9`), and GitHub Docker publishing actions (`setup-qemu-action@v4`, `setup-buildx-action@v4`, `login-action@v4`, `build-push-action@v7`).

### Performance

- **Universal speedup with equal or better stealth (`dist-thin`, cold):** hard corpus **24/28 standing (86%)** with p50 **1,154 ms** (down from 1,237–1,489 ms) and p95 **2,939 ms** (down from 3,010–3,794 ms); `indeed.com` **1.12 s** content cold / **3.31 s** warm (down from 13.5–14.5 s); `tiktok.com` **2.24 s** cold / **2.87 s** warm honest wall (down from 13.3 s cold / 7.2 s warm empty HTTP 200); `instagram.com/nasa/` **1.13 s** (down from 2.3 s); `nike.com/launch` **1.69 s** (down from 3.6 s); `bestbuy.com` search **12.21 s** (down from 13.5 s).

## [5.6.0] - 2026-11-27

### Added

- **Content-bearing page contract.** The generic contract now requires content, not characters: `min_content_chars` measures body text outside frame chrome (`nav`/`header`/`footer`/`aside`), with `alt`/`aria-label` labels counted, because a navigation frame passes any total-text floor. Instagram's profile, Target's search page and Best Buy's skeleton page all passed the old floor and extracted as nothing; they now fail the document route and take the lane, a public interface, or an honest wall. Outage notices ("this page is currently unavailable") are refused as pages, and image-card `alt` text is emitted as a readable line by the extractor and counted as a content unit by the substance verdict, so a launch calendar or product grid reads instead of scoring as furniture.
- **First contact is the local browser.** An unseen origin is met as the client this machine is — `chrome-local` on Linux, `chrome-win` on Windows, `safari` on macOS — instead of a self-identifying `donsetch/5.0`. The first request is the one a bot wall judges, and every origin used to be introduced to its wall by the client walls block. The transparent client is still offered, second, and returns to the front on any origin that has earned it through a learned score. Measured on forty vendor-heavy sites with a fresh state: content 25/40 → 31/40, p50 1893 → 1871 ms, no site lost.
- **The cookies a response hands back are kept.** DataDome hands `datadome` to the 403 that refuses the page and Cloudflare hands `__cf_bm` to its challenge; the jar stored response cookies only when the session persisted, so the one thing the origin offered was dropped and every request looked like a browser that had never been here. Cookies are now stored whether or not the session writes state to disk, and a wall that changed the cookie header is answered once more by the same identity with what it was given — before any other identity and before any program runs.
- **Akamai Bot Manager behavioral challenges and DataDome interstitials.** Akamai's `sec-if-cpt` page is recognised as a program rather than only a contract wall and its sensor mints the `_abck`/`bm_sz`/`bm_s`/`bm_so` cookie set (measured 1.5 s); DataDome's `var dd=…` interstitial is executed as the class that received it. The challenge host also builds the page's id-named elements, so a vendor program that touches the markup (`document.getElementById('noiframe').parentNode`) runs instead of throwing.
- **Market splashes and stale search routes.** A store that answers with a geolocated chooser (Best Buy's "Select your Country") is asked with the query pair its own splash links carry (`intl=nosplash`) on the first request, and a 404 that carries a search query is retried once at the origin's own search route (`/search?…`), which is how Sephora's retired `/shop?keyword=` URL reads its results.
- **Client-rendered shells, deepened.** Inline state now unwraps one-key rows (`{"node": …}`, `{"attributes": …}`), walks Relay's `require…__bbox.result.data.<entity>.<connection>.edges` depth, reads a caption object as the row's text, and refuses a collection of bare labels as navigation; Instagram's profile reads its posts with no V8 in 1.3 s. A shell served to a plain client is retried as the browser class first (a shell is not the same shell to every client), and the lane's ceiling rises to 12 s only when the caller's deadline allows it.

### Fixed

- **A wall is named only where it is real.** A human widget counts only where it is mounted: Pinterest's 1.2 MB bundle loads `gstatic.com/recaptcha` while showing pins, and a string in a program was deciding the whole encounter. Kasada's `kpsdk` and Cloudflare's passive JS detections load on ordinary pages of the sites that use them, so they are a wall only on a small challenge page or a refusal carrying the vendor's request header.
- **Fusion no longer dresses a side panel as the answer.** A fused payload must carry a sentence, a description or a link, and on a query URL only a collection is eligible, preferring the request whose own URL carries the query — Target's search page was being filled by its satisfaction survey and its store list.
- **Cloudflare mints last again.** Identity first, always: a 10 s mint fired on the second attempt cost Glassdoor 1.2 s → 9.1 s, where Cloudflare lets a plain or app client through.
- **A site that says it has nothing is not asked four more times.** When the lane's own document is refused because it is the site's outage notice or a locale gate, the encounter ends there instead of spending three more identities and the caller's deadline on the same notice.

### Performance

- **No regression at the median.** Forty-site median 1893 → 1871 ms and hard-corpus p50 1479 → 1237 ms at 24/28 standing (23/28 before); warm origins stay on the browser class and stay sub-second (iHerb 0.76 s, Ticketmaster 0.65 s). The lane's 12 s ceiling applies only to a shell on a deadline that allows it; an 8 s ceiling and a 3 s bench are unchanged.

## [5.5.13] - 2026-11-26

### Added

- **Interactive `donsetch settings` Control Center TUI & scriptable CLI (`donsetch settings`, alias `donsetch setting`).** Configure every part of DonSeTch in an animated, cross-platform (Linux, macOS, Windows) Crimson-Noir terminal UI with zero extra runtime dependencies:
  - 8 category tabs (**Search**, **Fetch**, **Providers**, **Proxies**, **Browser**, **Server**, **Rules**, **Presets**) with tactile toggle pills, fine/coarse numeric sliders, enum selectors, masked secret/URL editors, live cross-tab search (`/`), and a live inspector showing origins, TOML previews, env vars, and equivalent CLI commands.
  - Full interactive management of BYOK search & Unlocker keys (add with format validation, remove, reset, switch default provider), custom executable search plugins, SOCKS5/HTTP proxy pool (add, remove, clear, and async live exit-IP/latency probing), per-host `[rules.url]` policies (add, toggle enabled, delete, and live offline URL tester), and one-click curated presets (`slow-network`, `balanced`, `low-memory`, `no-third-party-mcp`).
  - Scriptable subcommands for agents and automation: `donsetch settings list [--section S] [--modified] [--json]`, `get <section.key> [--json]`, `set <section.key> <value>`, `reset <section.key>`, `preset [name] [--json]`, and `path`, all validated against the full config schema before atomic `0600` line-level writes that preserve comments.
- **Sequential search mode and configurable initial wave size for slow links (#478).** Added `[search] sequential` (`DONSETCH_SEARCH__SEQUENTIAL`, default `false`) and `[search] wave_size` (`DONSETCH_SEARCH__WAVE_SIZE`, `1..=8`, default `3`):
  - `sequential = true` runs every planned search lane (general engines, verticals, news, image sources, and `query_variants`) strictly one at a time with no early stop until every engine has had its full per-lane timeout turn (while strictly obeying explicit caller `deadline_ms`), and scales `single_flight_wait` and `docs`/`registry` lookup budgets accordingly.
  - `wave_size` bounds the initial parallel wave strictly (including capping `priority_sources`) and advances cleanly through reserve waves as active lanes finish.
- **Complete search config exposure & `search --explain --lang`.** Added `search.request_budget`, `search.tie_window`, and `search.enrich` to the typed config fieldbook (`donsetch config show` and `DONSETCH_SEARCH__*` env vars), and added `--lang <TAG>` support to `donsetch search --explain`.

### Fixed

- **Search failure receipts now preserve the BYOK census across every mode (#477).** On total search failure, configured BYOK providers skipped due to an explicit `lang` (in both BYOK-first and local-first modes) or attempted and failed in BYOK-first mode now emit the documented `sources` census record (`{"id": "byok", ...}`), name BYOK in `cause` and chronological `escalation` steps, propagate BYOK sources into batch search errors, and stop advising callers to run `donsetch keys add` when a provider is already configured.
- **Prevented proxy HTTP client cache collisions and hardened SearXNG redirects & TOML edits.** Keyed in-memory `reqwest::Client` caches in `keenable`, `exa-mcp`, `parallel-mcp`, `searxng`, `byok`, and `images` by `Proxy::connection_key()` instead of `host:port` so distinct schemes or sticky proxy credentials on shared provider ports cannot collide or bypass SOCKS5 checks; scaled BYOK HTTP client connect/request timeouts with `[search] timeout_ms`; blocked cross-port redirects and preserved password-only Basic Auth in `searxng::same_host_redirect`; and hardened line-level TOML editing for multi-line array values and commented/spaced section headers.

### Docs

- Made Pi, DeepSeek Harness, Hermes, Homebrew, and Docker install/setup instructions directly visible at the top of `README.md` (uncollapsed), highlighted `donsetch settings` across `README.md` and `docs/setup.md`, documented slow-network knobs and BYOK failure receipts in `docs/tools.md`, and codified Settings Control Center parity in `AGENTS.md` and `docs/project.md`.

## [5.5.12] - 2026-11-25

### Added

- **Direct HTTP SearXNG / Degoog search configuration (#476).** Point DonSeTch directly at an existing SearXNG or Degoog container via `[search] searxng_url` (`DONSETCH_SEARCH__SEARXNG_URL`) without installing an interpreter or writing a plugin executable.
  - Normalizes `/search` automatically while preserving base subpaths, HTTP Basic Auth credentials, and operator query params (`engines=`, `safesearch=`, `categories=`), and honors `[tls]` roots, `[proxy]`, `[rules.url]`, and `[search] timeout_ms` with a 2 MiB streaming cap and same-host non-downgrade redirect guard.
  - Passes explicit BCP-47 `lang` (`&language=`), `intent: "news"` (`categories=news`, falling back to default category when empty), and `intent: "image"` (`categories=images` merged into image search); masks URL credentials and secret query tokens across `config show`, `keys list`, `status`, and `doctor` (which probes the endpoint live under `--deep`).
  - Selectable with `donsetch keys default searxng` or as automatic fallback when `default = local`.

### Security

- **Direct one-shot fetch SSRF parity and IPv6 tunnel/fake-IP hardening.** `donsetch-fetch`'s `Worker::once()` now attaches the DNS-pinning `Guard` on direct connections (honoring `[fetch] allow_private_egress`), closing a redirect/DNS-rebinding gap on one-shot requests. `crates/fetch/src/envelope.rs` now matches `src/fetch/guards.rs` by blocking `192.88.99.0/24`, IPv4-compatible `::/96`, 6to4 (`2002::/16`) embedding private IPv4, and discard-only `0100::/64`, while allowing DNS-resolved RFC 2544 `198.18.0.0/15` addresses for Clash/mihomo/Surge fake-IP TUN networks (keeping literal `198.18.x` URLs blocked).
- **Bounded response reads, proxy routing, and credential redaction across outbound HTTP clients.** All BYOK search adapters now stream-cap responses at 4 MiB, redact API keys from HTTP 200 JSON error bodies (SerpApi), and route through cached clients honoring DonSeTch `[proxy]` (failing closed on unsupported SOCKS5) and `[tls]` roots. OCR model downloads, Bright Data Web Unlocker, and image search/thumbnails now follow the same `[proxy]` rules, and URL credentials / query tokens are masked for both `search.searxng_url` and `browser.cdp_url`.

### Fixed

- **External CDP over `https://`/`wss://`, container-IP rewriting, and WebSocket/profile cleanup.** Enabled rustls TLS (`rustls-tls-native-roots`, `rustls-tls-webpki-roots`) on `tokio-tungstenite` so TLS-protected `browser.cdp_url` endpoints connect instead of failing with `TlsFeatureNotEnabled`. `rewrite_remote_ws_url` now rewrites Docker/k8s internal container IPs onto the configured endpoint while preserving credentials, reverse-proxy subpaths, and query tokens. Dropping the last `Cdp` handle aborts the demux reader task to close the WebSocket cleanly, and local throwaway browser profile directories are removed on drop even without an explicit `close()`.
- **Eliminated daemon-aborting panics on untrusted input and closed stderr pipes.** Fixed UTF-8 boundary slicing panics in `webcrypto::hex`, `hydrate::scan_global_json_assignments`, `engine` ES-module specifier logging, and `contract::is_document`; bounded `parse_tree` recursion depth and stopped serialization as soon as `PARSE_TREE_CAP` is reached; replaced raw `eprintln!` calls in `crates/fetch` with fallible `writeln!(stderr)` so a closed MCP stderr pipe cannot abort the daemon; validated `cache::http_date` field ranges against overflow; and ensured `prefetch.close()` runs on script error paths.
- **Restored full 64 MiB body limit on direct document fetches.** `Wire::build` previously applied the 8 MiB engine subresource cap to every DNS-guarded document wire, silently failing 8–64 MiB PDFs and making `web_fetch`'s oversized-image diagnostic unreachable.
- **Search cache isolation, filter ordering, and single-flight fairness.** Scoped `LaneCache` keys by explicit `lang` to prevent cross-language cache poisoning; fixed `persist.rs` and `Searcher::forget` cache-key parsing for 3- and 4-segment keys; moved `site:`/`intitle:`/`filetype:` filtering before `.truncate(max_results)` on both fresh BYOK and cache-hit paths; scaled single-flight waiter timeouts with `[search] timeout_ms`; and migrated `byok_inflight` to per-flight `Notify` handles to remove missed-wakeup races.
- **MCP supervisor, HTTP CORS, CLI exit codes, and Docker healthcheck.** Fixed `ReplayState::take_replay` prepending partial bytes before completed `held` lines (which corrupted replayed JSON-RPC frames); exposed `mcp-session-id` in HTTP transport CORS headers; fixed CLI `tool.rs` casting negative JSON-RPC error codes to `u8` and skipping `daemon.shutdown()` on `--out` errors; fixed `status` provider detection (excluding fetch-only `unlocker`, surfacing plugins/SearXNG/CDP); and made the Docker `HEALTHCHECK` probe the HTTP port when `DONSETCH_TRANSPORT=http`.
- **Crawl delta mode, history feed, and memory leak removal.** `web_crawl` with `since_last: true` now activates delta mode for both `full` and `run` modes; `executor::execute` now invokes `opts.on_page` so `run` crawls populate `PageHistory`; and `PartialContent.reason` switched from `&'static str` to `Cow<'static, str>`, removing `Box::leak` on job reload.
- **Batch fetch, OCR retryability, wall detection, amount matching, and adapters.** `web_fetch` batch mode now extracts text from the first `type == "text"` block (fixing direct raster image items), checks already-fired cancellation tokens before starting, and reports monotonic completion progress. OCR model download failures now use a 30 s retry cooldown instead of permanently poisoning the daemon and write to PID-scoped `.tmp` files. Fixed `walls::visible_text_count` on empty `<style></style>` and `<styled-*>` tags, `auth_shell` `<style>`/`<script>` stripping order, lowercase `_incapsula_resource` interstitial matching, and DataDome-behind-Cloudflare parity across `walls.rs` and `classify.rs`. Fixed `extract::amount` emitting an empty `(?:)` match-all regex for 16+ digit IDs (`>= 1e15`), `wiki_infobox` table separator/cell escaping, `packages::npm_repo` SSH URL host duplication, and `adapters::plugins` post-read byte cap enforcement.

### Performance

- **Lower CPU, memory, and disk overhead on hot paths.** Avoided allocating 2–3× lossy UTF-8 copies for large binary payloads (PDFs/images/archives) in `crates/fetch/src/http.rs`; parsed HTML once per `Mode::Content` run across `extract_base_href`, `assess_html_shell`, and `extract_import_map`; hoisted static CSS selectors to `LazyLock` across `walls.rs`, `contract.rs`, `hydrate.rs`, and `images.rs`; offloaded bounded thumbnail decoding (max 8192×8192 / 32 MiB) and contact-sheet PNG encoding onto `spawn_blocking`; cached `reqwest::Client` instances in `browser`, `images`, `byok`, and `bypass`; switched `bypass::cache_prune` from reading/parsing every cached HTML JSON file to mtime-only metadata checks; rate-limited `crawl::JobStore::sweep` to once per 60 s; and skipped synchronous disk flushes in `search::egress::report_ok` when pair health did not transition.

## [5.5.11] - 2026-11-24

### Security

- **Patched `cookie` fork-nonce advisory (`RUSTSEC-2026-0594`).** Upgraded `cookie` from `0.18.2` to `0.18.3` to unblock `cargo-deny` and obtain private cookie nonces directly from the OS RNG.

### Added

- **Keyless image search, rank-badged contact sheets, and direct raster image fetch (#471).**
  - `web_search` with explicit `intent: "image"` (`--intent image`, never auto-detected) now queries Bing Images, DuckDuckGo Images, and Wikimedia Commons concurrently using DonSeTch's trusted TLS roots, configured proxies/timeouts, and explicit `lang` / `query_variants`, fusing hits with cross-source RRF consensus, canonical URL deduplication, pixel-dimension extraction, resolution/aspect quality scoring, and watermarked stock-preview demotion.
  - Pair with `contact_sheet: true` (`--sheet` / CLI `--out PATH` or `--out=PATH`) to composite up to 9 thumbnails (per-hop SSRF-guarded, streaming-capped at 4 MiB, `CatmullRom` resampling, 360×240 framed cells with `#1`–`#9` badges preserving list rank) into an inline MCP `image/png` block, with MCP `S`-handles bound to the returned image URLs.
  - `web_fetch` now returns direct PNG, JPEG, WebP, and GIF URLs up to 8 MiB (verified strictly by magic bytes so mislabeled HTML errors never slip through) as native MCP `image` content blocks with pixel dimensions (`read_status: "image"`), rejects text-only projections (`focus`/`toc`/`section`/`must_contain`) and oversized images honestly, and supports CLI `--out PATH`.
- **Configurable search fan-out timeout (#470).** Added `[search] timeout_ms` (`DONSETCH_SEARCH__TIMEOUT_MS`, default `4000`, range `1000..=120000`), scaling soft/late fan-out marks, per-lane budgets, and reqwest search connect timeouts coherently for high-RTT or proxied links.
- **Official multi-arch GHCR container publishing (#469).** Added `.github/workflows/docker-publish.yml` (dispatched alongside `npm-publish.yml` on every release) to package the gated, SHA-256-verified `linux-x64` and `linux-arm64` release binaries into multi-arch `ghcr.io/dondai44423/donsetch` images.

### Performance

- **Bounded OCR thread pools and idle ONNX session eviction (#475).** PP-OCRv5 ONNX Runtime sessions now cap intra-op threads to `min(cores, 4)` by default (`[fetch] ocr_threads`), set `inter_threads = 1`, disable parallel execution, memory-pattern retention, and worker spinning, and unload idle engines after `[fetch] ocr_idle_secs` (default `120` s; `0` disables) via a lazily spawned reaper thread that trims glibc arenas on Linux and exits once all slots are empty.

### Fixed

- **Self-hosted proof-of-work bot checks classified as walls (#473).** Recognized go-away (`"Checking you are not a bot"`) and Anubis (`"Making sure you're not a bot!"`, including typographic apostrophes and `anubis_challenge`) in both `donsetch-fetch`'s generic content contract and `src/detect/walls.rs` while keeping substantive articles unaffected.
- **DataDome walls behind Cloudflare CDN classified as DataDome (#474).** Checked explicit `cf-mitigated: challenge` first and `x-datadome` / `x-datadome-cid` (and active `captcha-delivery.com` markers) ahead of generic Cloudflare CDN markers so DataDome 403s behind Cloudflare report `Challenge(DataDome)` instead of `Challenge(Cloudflare)`.
- **Explicit `lang` BYOK bypass disclosure, fallback guard, and provider metadata parity (#472).** A configured BYOK-first provider skipped because of explicit `lang` is now recorded as `{"id": "byok", "status": "skipped: explicit lang", "state": "not asked"}` in `sources` and surfaced in the Markdown census; local-first last-resort BYOK fallback now honors explicit `lang`; CLI `--lang` help documents the bypass; and `_meta["com.donsetch/search-debug"].provider` now emits `"keyless"` to match `structuredContent.provider`.
- **Minor config-show polish.** Corrected `[search] serp_instant`'s `config show` default label from `true` to `false`.

## [5.5.10] - 2026-11-23

### Security

- **Patched `url` stack-overflow advisory (`RUSTSEC-2026-0592`).** Upgraded `url` from `2.5.8` to `2.5.9` (and `form_urlencoded` to `1.2.3`) to prevent stack overflow in `Url::origin()` on deeply nested `blob:` URLs.

### Fixed

- **OS trust store, `SSL_CERT_FILE`/`SSL_CERT_DIR`, and `[tls]` CA roots honored across every outbound client (#467, #468).** Added `egress::trust::with_trusted_roots` (plus a blocking counterpart and divide-and-conquer vetting for malformed OS/bundle certificates) and wired it into `keenable`, `exa-mcp`, `parallel-mcp`, BYOK search and `/goto` resolution, `donsetch update` downloads, Bright Data Web Unlocker, `donsetch doctor` zone probes, OCR model downloads, and HTTPS external `browser.cdp_url` discovery so DonSeTch works end-to-end behind TLS-inspecting corporate proxies.
- **`donsetch doctor` reports `[tls]` and multi-directory `SSL_CERT_DIR` trust roots.** `doctor` now splits multi-path `SSL_CERT_DIR` entries cross-platform, surfaces `[tls] cert_file`/`cert_dir` certificate counts, and warns when a configured CA path yields no parseable certificates; unreadable `[tls] cert_dir` paths also emit diagnostics.
- **Loopback Chromium DevTools discovery bypasses `HTTP_PROXY`.** `browser::page_ws` now sets `.no_proxy()` on `http://127.0.0.1:<port>/json/list` so `web_screenshot` no longer routes local DevTools polling through an ambient HTTP proxy when `NO_PROXY` omits `127.0.0.1`.
- **Self-update range download resilience.** `cli/download.rs` now bounds `request.send()` with timeouts on ranged probes, range segments, and streaming fallbacks, retries transient socket resets and `5xx`/`429` responses within each segment instead of aborting on the first blip, and percent-encodes pool proxy credentials via `wire_url()`.
- **Proactive Keenable low-quota benching and RFC 9110 `Retry-After` parsing.** When Keenable's `X-RateLimit-Remaining` triggers soft cooling, the search planner now benches `keenable` before wave selection so three healthy engines take the initial active slots immediately without stalling until the soft mark. `keenable`, `exa-mcp`, and `parallel-mcp` also share an RFC 9110 `Retry-After` parser supporting both delta-seconds and HTTP-date headers, and `exa-mcp` accepts BOM- and comment-prefixed SSE responses.

## [5.5.9] - 2026-11-21

### Added

- **Keyless Exa MCP search enabled by default (`exa-mcp`).** Searches without an explicit `lang` now include Exa's public Streamable HTTP MCP endpoint (`https://mcp.exa.ai/mcp`) via a single stateless `web_search_exa` POST with zero keys, cookies, or session handshakes, adding an independent neural+web index with `Published` dates and rich highlights alongside `google-cse`, `keenable`, `parallel-mcp`, `bing`, `ddg`, `yahoo`, `brave`, and `yandex`. Disable anytime with `[search] exa_mcp = false` (`DONSETCH_SEARCH__EXA_MCP=false`) or a `[rules.url]` deny rule on `mcp.exa.ai`.
- **Anti-rate-limit Tier-1 rotation and multi-reserve failover.** Healthy Tier-1 keyless engines (`google-cse`, `keenable`, `exa-mcp`, `parallel-mcp`) now rotate their 3-engine active wave across queries inside coarse trust bands (cutting per-engine query load ~25% while degraded engines drop behind automatically). `schedule.rs` upgrades from a single hedge to an ordered multi-reserve failover queue (3 active + up to 2 zero-upfront-cost reserves): reserves spend zero requests when healthy and promote immediately on any active failure, 429, or off-query result. Keenable also tracks `X-RateLimit-Remaining` and cools proactively before hitting hard 429s.

### Fixed

- **20–40× faster `donsetch update` downloads on throttled GitHub Fastly peering.** `cli/download.rs` now uses HTTP/1.1 with `TCP_NODELAY` so all 8 parallel range workers open independent TCP sockets instead of multiplexing onto one HTTP/2 stream window, peeks GitHub's 302 `Location` without touching Fastly first, races a 256 KiB slice against the signed `*.blob.core.windows.net` origin from the redirect JWT (keeping the winning bytes, still full SHA-256 verified), and uses 2–5 MiB work-stealing chunks (~4 MB/s / 9.9 s for a 39.4 MB tarball vs 100–300 KB/s before).
- **Accurate search confidence when 1 of 3–4 lanes is off-query.** Widened `quality::Assessment`'s off-query tolerance from `0.20` to `0.34` so a single discarded off-query engine never falsely marks a 3-engine consensus answer degraded or bypasses the merged cache.
- **Included from `v5.5.8` (master `fea94eb`):** default-on keyless Keenable (`keenable`, #463), Mintlify `<span data-as="p">` ordering (#465), CommonMark setext headings & YAML frontmatter (#464), empty `Content-Type` HTML sniffing (#466), `parallel-mcp`/`keenable` request telemetry accounting, offline search test isolation, cross-platform `scripts/budget.sh`, and `scraper` 0.29 / `getrandom` 0.4 upgrades.

## [5.5.8] - 2026-11-20

### Added

- **Keyless Parallel MCP search enabled by default (`parallel-mcp`, based on #457).** Searches without an explicit `lang` now include Parallel's anonymous Streamable HTTP MCP endpoint (`https://mcp.parallel.ai/mcp`) as a first-class engine alongside `google-cse`, `bing`, `ddg`, `yahoo`, `brave`, and `yandex` with zero API keys or accounts required. Per-route sessions are cached (`search-parallel-mcp.json`, 25 min TTL) so warm searches take a single POST (~1.1–1.4 s), `publish_date` and rich excerpts feed into multi-engine fusion and freshness ranking, HTTP 429s rest cleanly in the ledger while the remaining engines answer, and requests carry DonSeTch's versioned `User-Agent`. Disable anytime with `[search] parallel_mcp = false` (`DONSETCH_SEARCH__PARALLEL_MCP=false`) or a `[rules.url]` deny rule on `mcp.parallel.ai`.
- **External CDP browser endpoint for screenshots (`browser.cdp_url` / `DONSETCH_BROWSER__CDP_URL`).** Hosts that cannot install Chrome locally (such as NAS devices or slim containers) can point `web_screenshot` and `donsetch doctor` at an external Chromium DevTools Protocol endpoint (`http(s)://host:port` or `ws(s)://...`). DonSeTch rewrites container-local `127.0.0.1`/`localhost` debugger URLs onto the configured host, creates an isolated incognito browser context per capture, enforces the full `Fetch.requestPaused` SSRF/URL-rule guard on flattened target sessions, and disposes only its target and context without closing the external browser.

### Fixed

- **Bright Data and BYOK Google `/goto` links resolve to real publisher URLs (#456).** Opaque signed-out `google.*/goto?url=…` links returned by Google SERP providers are resolved concurrently via cookie-less, no-Referer, non-following `GET` 302 probes (bounded concurrency, tight deadline, batch-stop on 403/429/503, honors `[rules.url]`) before deduplication, so models, deny rules, and citations see the real destination host instead of `google.com`. Local redirect wrappers (`/url?q=`, `uddg=`) also unwrap before deduplication, keyless `contract::url_class` classifies Google `/goto` as a redirector, and `donsetch-fetch` suppresses stored Google cookies and cookie/state persistence if a `/goto` URL is ever fetched directly.
- **Fetch wire pooling, cookie scope, and redirect header stealth.** `Worker` shares one public-only SSRF `Guard` wire per `(identity, proxy)` instead of allocating an unbounded Tokio runtime and client per unique host, evicts temporary `allow_private` wires, and clears `guard` on `release()` / `once()`. `State::store_cookies` normalizes pathless (`None`) and `Path=/` cookies into the same slot and orders `Cookie` headers by path length descending (RFC 6265 §5.4). Redirect chains now enforce RFC 6265 path boundaries and `Secure` flags on hop cookies, carry destination-host cookies across `http→https` and `apex→www` hops, monotonically downgrade `Sec-Fetch-Site` and `Referer` (`strict-origin-when-cross-origin`), and strip `Content-Type` when 301/302/303 downgrades `POST` to `GET`.
- **Search latency and recall fixes.** `byok_flight` followers wake as soon as a failing leader exits `byok_inflight` instead of sleeping 12 s; `decode_bing` handles `?u=a1…` as the first query parameter; and `enrich_results` parses HTML once with cached selectors on `spawn_blocking` instead of twice synchronously on async workers.
- **Crawl reliability and budget enforcement.** Zero-status transport errors (`status == 0`) now report to `governor.on_error` and skip the page instead of permanently aborting the crawl as `Walled`; `wait_lane` loops after pacing sleeps so `Crawl-delay` and 429 backoff apply on every page and stop cleanly at the deadline; and `diff_mode` respects `opts.max_pages` instead of promoting every reserve row into `plan.pages`.
- **CDP request guard on flattened sessions.** `Cdp::spawn_request_guard_for_session` forwards `sessionId` on `Fetch.continueRequest`/`Fetch.failRequest` and detaches `guard_queue` on `RequestGuard::drop` so trailing events never kill a reused WebSocket.

## [5.5.7] - 2026-11-18

### Changed

- **The content lane runs a page's own app, not a reduced copy of it.** Worker is real behaviour
  inside the content lane (a signature SDK that builds one from a Blob URL and waits for its answer
  no longer stalls the boot), `performance.getEntriesByType("navigation")` and the legacy
  `performance.timing` carry the Navigation Timing fields apps read (`connectEnd`, `responseStart`),
  `PerformanceObserver.supportedEntryTypes` lists the kinds a page tests before observing, and
  `navigator.connection` exists where the identity has one. Together these let a protected,
  client-rendered app finish its own boot and issue its data requests: TikTok now completes its WAF
  proof, reloads into the served document, boots the React app, calls its item/user APIs, and yields
  the profile's stated figures (469.2M Likes, 97M Followers) in about 11 s cold.
- **A challenge reload carries the whole cookie jar.** The lane re-requests the same URL with the
  document's `Set-Cookie` values, the caller's cookies, and the cookies the page program wrote, as an
  arriving navigation (`Referer`, `Sec-Fetch-*`), instead of only the program's own two cookies.
- **The content lane's wall clock is a ceiling, not a delay.** It may use up to 8 s when the
  encounter has it (a heavy app's last request no longer dies at 5 s); a lane that settles stops at
  once, and the encounter deadline still wins. LinkedIn's `999` is classified as an identity refusal,
  so the encounter rotates identities and retries instead of recording a server error.

### Fixed

- **A gate is never content.** A page whose title or text is a script gate ("enable JavaScript",
  "trouble accessing", "select your country") or a locale/currency picker fails the contract, and a
  short shell, a named gate, a metrics table, or a picker makes the product's read thin/incomplete
  rather than `content_ok`. This removes the false successes that five real sites reproduced:
  Google's JS notice, Instagram's country list, Best Buy's country chooser, and TikTok's WAF quota
  table.
- **Synthesis and inline state only render pages.** A flat metrics/quota object, an array of ids, or
  a vertical table of snake-case counters is no longer fused as the document; a wrapper array earns
  a page through its fields, not its size. A metrics table appended beside real prose is stripped
  from the returned text.
- **The content host completes the standard surfaces a boot path tests.** Unpadded base64 decodes as
  browsers decode it (a WAF payload's JSON no longer gains trailing bytes), the SVG interface names
  exist (`SVGSVGElement` was fatal to TikTok's bundle), and `Location` is constructible.

Recorded 18 November 2026, cold product binary, home IP, two rounds: TikTok content 2/2 (213 chars,
11.1–11.4 s), LinkedIn 3/3 (6,251 chars, 1.4–1.9 s), Google and Best Buy honestly incomplete, the SPA
set 17/17 cold. The five-site witness is in `docs/benchmarks.md`; the private captures are in
`~/Projects/donsetch-evidence/five-2026-11-18/`. The 5.5.6 corpus was recorded before these lane
surfaces and its TikTok/Instagram shells do not describe this build.

## [5.5.6] - 2026-11-18

### Changed

- **Browserless causal hydration, native ES module runtime, and universal blueprint replay.**
  `donsetch-fetch` separates `<main>`/`<article>` content from navigation chrome (`hydrate.rs`) so
  partial-HTML app shells and null-prop SSR wrappers enter hydration with zero false triggers on
  static or server-rendered pages. Before starting V8, a zero-JS inline state materializer renders
  embedded `window.*`, `data-page`/`data-props`, `<script type="application/json">`, and normalized
  Apollo/Relay entity caches in under a millisecond. When JavaScript execution is required, V8 now
  loads ES module graphs, dynamic `import()` route chunks, `import.meta.resolve`, import maps, and
  `<base href>` concurrently over multiplexed HTTP/2 (`WireHandle::call_async`, 256 content ops /
  64 MB ceiling) against expanded data-plane DOM surfaces (`<template>`, comment hydration anchors,
  SVG geometry, `DOMParser`, `NodeIterator`/`TreeWalker`, `customElements`, `CSSStyleSheet`,
  `MessageChannel`, async `XMLHttpRequest`, the `Location` interface object, and CSP-style Worker
  fallback). `synthesize.rs` fuses
  verified `2xx` OpenAPI, npm dependency-graph, GraphQL Relay, Entity JSON, and HTML-fragment wire
  responses when the live DOM is graphical or collapsed, and `mine.rs` extends zero-JS HTTP replay
  from collections to single-entity JSON and HTML documentation fragments with middle-segment and
  filename-affix `{{n}}` URL templating.
- **SPA-aware `crawl` redirect scoping and sitemap-index seed fallback.** `crawl --mode map` and
  inventory collection adopt canonical cross-domain redirect hosts (`material.angular.io` →
  `material.angular.dev`) so hydrated links remain in scope, and execute the promised 1-request
  hydrated seed fallback when a `<sitemapindex>` exhausts its probe budget with zero in-scope URLs.

### Fixed

- **Challenge mint bounded by the encounter deadline.** A Cloudflare or AWS WAF interstitial reached
  on the last allowed attempt ran V8 to the envelope's 10 s ceiling even when the fetch held a 3 s
  budget, so a wall could cost 10.3 s (Product Hunt, Indeed). The mint now receives
  `min(envelope wall, max(remaining encounter time, 5 s measured floor))` and is skipped with a
  declared attempt below 500 ms: the floor covers the measured 1-3 s AWS WAF mint, the envelope
  still caps a hostile program, and a walled fetch no longer spends ten seconds.
- **Bench standing is per target, not per row.** `bench` reports a `standing` block (each target's
  last round) beside the raw row counts, so a first-round discovery miss that later rounds solved is
  no longer read as a permanent wall.
- **Passive Cloudflare beacon script on HTTP 200 app shells.** `classify.rs` no longer misclassifies
  normal `200 OK` application shells carrying Cloudflare's passive `/cdn-cgi/challenge-platform/`
  script as active challenge walls when no interstitial marker or `cf-mitigated` header is present.
- **Origin/Referer domain collisions in mined contracts.** `mine.rs` excludes `origin`, `referer`,
  and fetch-metadata headers from route-parameter wildcarding so handles matching the site hostname
  do not corrupt replay headers.

## [5.5.5] - 2026-11-18

### Changed

- **Crimson-Noir CLI design, live multi-lane telemetry, and navigation.** Management and
  diagnostic commands (`help`, `update`, `rollback`, `status`, `doctor`, `version`, `proxy`,
  `adapters`, `stop`, `config`, `mcp`, `tools`) and first-run `npm` bootstrap share a
  cross-platform visual hierarchy with adaptive 24-bit TrueColor / 256-color / 16-color palettes,
  Windows UTF-8 + Virtual Terminal setup, segmented health meters, and contextual next-command
  hints. Interactive sessions show a live comet scanner during probes/tool runs and an 8-lane
  parallel range conduit bar during `donsetch update`, degrading to zero-escape plain text when
  piped or under `NO_COLOR` / `--json` / `-q` and restoring cursor visibility on `Ctrl+C`.
- **Update and rollback inspection flags.** `donsetch update` adds `--check` (`-c`) to report
  release availability without downloading and `--force` (`-f`) to refresh the current binary and
  sibling runtime libraries in place; `donsetch rollback` adds `--check` (`-c`) to inspect the
  saved backup before swapping.

### Fixed

- **Zero-tool in-process archive extraction and resilient first-run downloads.** `npm/install.js`
  extracts `.tar.gz` archives directly through Node's built-in `zlib` and an in-process ustar /
  PAX / GNU LongLink tar reader (with path-traversal guards), removing external `tar`/`gzip`
  requirements on minimal containers and avoiding Windows GNU-tar drive-letter failures. First-run
  downloads verify the `.sha256` manifest upfront, resume interrupted transfers via HTTP `Range`
  requests, boost throttled multi-MB streams across parallel range connections, fall back to the
  GitHub Releases API mirror, and fail immediately without retry backoff on malformed/non-HTTP
  proxies (#455), HTTP 407 proxy auth errors, or invalid TLS certificates.
- **Race-free runtime staging, Windows locked-binary upgrades, and version-stamp sync.** The npm
  installer stages companion `.so`/`.dylib`/`.dll` libraries before exposing `donsetch(.exe)`,
  replaces pre-existing subdirectories cleanly (#455), moves locked Windows binaries aside when
  upgrading alongside a running MCP server, and closes `/proc/self/exe` reliably (#455).
  `resolve-binary.js` upgrades stale stamped package binaries after `npm update` without
  downgrading newer self-updated installs, while `donsetch update` and `donsetch rollback`
  canonicalize symlinks, keep npm `.version` stamps in sync, and clear macOS quarantine attributes.
- **Parallel range download throughput window and deadline enforcement.** `donsetch update`'s
  8-lane range downloader monitors aggregate window throughput and overall deadlines while
  segments are in flight instead of awaiting all eight tasks first, failing over promptly from
  throttled routes while keeping the contiguous prefix for resume (#454).
- **Mined request contract templating and replay fidelity.** `mine::template` only wildcards URL
  path segments and query values that actually parameterize the mined request, preserves `+` and
  `%26` when decoding paths, escapes filled URL and JSON body slots in `materialize`, and honors
  caller `Contract` predicates, redirect `final_url`, and `capture_body` on replay (#451).
- **Embedded V8 `TextEncoder.encodeInto` UTF-8 boundaries.** Truncated destination buffers stop
  cleanly on codepoint boundaries and report exact consumed UTF-16 code units in `read` (#452).
- **Crawl quality gating, seed host normalization, and multi-line code fences in digests.**
  `crawl` checks `min_quality` before charging `max_total_chars` or recording duplicate signatures
  and parses seed hosts via `url::Url` (#453). Digest card splitting, boilerplate deduplication,
  and truncation keep fenced code blocks containing blank lines or shared imports intact instead
  of splitting fences and flattening code onto one line.
- **Fast offline `status` and complete `doctor` rows.** `donsetch status` bounds release-feed
  checks to 1.8 s and honors `DONSETCH_NO_UPDATE_CHECK` / `CI`, and `donsetch doctor` renders
  the `Search model` and `MCP output` rows in its human report so displayed checks match the
  summary tally.
- **Resilient ONNX Runtime build acquisition.** `build.rs` fetches the pinned Microsoft ONNX
  Runtime shared libraries (`1.24.2` on Linux/Windows, Developer-ID-signed `1.23.2` on macOS) via
  byte-range slices of Microsoft's immutable NuGet packages before falling back to full `.nupkg`
  and GitHub Release archives, verifying the extracted shared library's SHA-256 on every path.

## [5.5.4] - 2026-11-16

### Fixed

- **Pi installs its pinned binary under a compiled host.** The first run ran the installer as
  `process.execPath install.js --bin-dir DIR`; in a Bun-compiled host (Pi-Bolt) that executable
  is the host itself, which rejects the installer's arguments, so the pinned binary was never
  installed and a different `donsetch` on PATH was used silently. The installer is now a library
  that runs in the calling process, whatever started it; a fallback names its version and says
  when it is not the version the package pins (issue #450).
- **A first search answers from the web, not from a registry guess.** A bare proper noun
  ("Calgary") spent three of the six request exchanges on a package-registry lookup before any
  engine was asked, so on a fresh state one engine decided the whole call. The guess claims the
  budget first only for a word written like a package name, and a first-party lookup that finds
  no record no longer turns a fan-out where every engine failed into "no results": the call
  reports the engine statuses instead.
- **A half-started MCP server no longer blocks the next start.** The Pi extension kills a server
  whose initialize never completed, so a later tool call retries the handshake instead of
  failing with "still initializing".

## [5.5.3] - 2026-11-16

### Fixed

- **Windows releases include their Visual C++ runtime.** The required DLLs ship beside
  `donsetch.exe`, so a PC without a machine-wide redistributable can start the CLI, MCP and Pi.
  Packaging checks the runtime dependencies; self-update and rollback carry the same DLLs.
- **Pi uses the same binary resolver as the CLI.** `DONSETCH_BINARY` takes precedence even
  when the package has a local binary, and a lost executable bit is repaired before startup.

### Changed

- **npm installation needs no script approval.** The postinstall hook is removed. The first
  CLI command or Pi session downloads and verifies the matching release binary; npm, pnpm,
  bun and `--ignore-scripts` installs follow the same path. A read-only global package can
  install its binary into the user's versioned cache without sudo. Existing local binaries
  and explicit overrides keep working offline.

## [5.5.2] - 2026-11-16

### Fixed

- **A multi-topic focus plans every named topic.** `web_crawl`'s focus is the caller's words, and
  the planner now answers each term before it spends a page on breadth: `focus "channels select
  shared state"` returns the Tokio tutorial's channels, select and shared-state pages instead of
  collapsing them into one family representative.
- **A family is a set, not a page.** The deepening phase spends the remaining budget on a family's
  inventory members instead of its first three samples, so a ten-page family can fill a ten-page
  budget and a no-focus crawl stops padding.
- **The site's own labels are scored.** Seed navigation, `llms.txt` titles and hub links are matched
  beside the URL path: MDN's Flexbox guides (`/Guides/Flexible_box_layout`) and Python's "Errors
  and Exceptions" (`errors.html`) are found by the name the site uses, not only its slug.
- **Bounded link discovery on a site with no published inventory.** When there is no sitemap, page
  list or feed, the map reads the focus's best-ranked seed link and inventories its links — a
  category page's items become plannable, inside the inventory's request budget.
- **Coverage and stop reasons tell the truth.** The digest reports topics answered (`4/4 topics`),
  pages planned against the in-scope inventory, and names an unanswered term; `covered` is no
  longer claimed while a named page sat unselected. The plan renderer never divides by zero.
- **`resume` is in the crawl result.** The documented continuation token is the job id, now
  returned beside `job`.

### Changed

- **Digest cards follow the page budget:** 500–3,200 characters per card and a 14k–60k character
  envelope, so a 10-page crawl returns ten real cards instead of a fixed 900-character brief.
- **The crawl dossier is v4**, adding the site's own labels for its inventory URLs. An older
  dossier is discarded and rebuilt by the next map.

## [5.5.1] - 2026-11-16

### Fixed

- **Crawl CLI help describes the shipped v6 crawl.** The `crawl --help` long text still named the
  retired sitemap/content frontier path. It now names `full` (plan + execute), `map`, `plan`,
  `run`, `diff`, `get`, `sites`, `forget`, job resume and `pN` handles.

## [5.5.0] - 2026-11-15

### Changed

- **Crawl is rebuilt around a site model, a plan and a digest.** `full` now plans the site and
  spends that plan through the v5 fetch engine, returning page cards with stable `pN` handles
  instead of a page dump. `map`, `plan`, `run`, `diff`, `get`, `sites` and `forget` are the
  crawl contract. Page cards keep headings and focus passages; `crawl get pN` returns the full
  stored page with no network; dataset rows are schema v3.
- **A repeat crawl is cheap and honest.** The dossier records the inventory hash, source,
  lastmod trust, page-list stability and bounded per-URL fingerprint/lastmod memory. `crawl diff`
  fetches only changed/new pages and reports removed URLs; `crawl sites`/`forget` manage the
  bounded host dossiers.

### Removed

- **The old crawl execution path.** The best-first frontier walk, its scheduler and worker pool,
  the 30-minute resume store and the page-dump renderer are gone. `full` no longer walks a
  frontier; one plan, one executor, one digest and one job store remain. The tool name, the
  four-tool cap and the `web_crawl` surface stay.

### Fixed

- **The crawl tool definition matches the shipped contract.** `content` is no longer advertised;
  `full`, `map`, `plan`, `run`, `diff`, `get`, `sites`, `forget`, `refresh`, `job`, `handle` and
  dataset v3 are documented in the generated schema and fixtures.

All notable changes to DonSeTch are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [5.4.1] - 2026-11-15

### Fixed

- **The updater downloads release assets over parallel ranges.** A single stream from the release
  CDN is throttled per connection on some networks — measured 4-28 KB/s while the same 40 MB asset
  came down at 200+ KB/s over several connections — so an upgrade that should take minutes gave up
  after twenty. The downloader now probes with one range request, splits what is missing across
  eight connections, resumes each segment on a stall, and keeps the buffer a resumable prefix for
  the next route; a server that ignores `Range` is streamed exactly as before. An asset below 2 MB
  still takes the streaming path.

## [5.4.0] - 2026-11-15

### Added

- **Fetch: a JavaScript application's own program now runs for content.** A thin shell or a
  JS-required page boots its own scripts in the in-process engine and returns the document it
  assembles, which enters the pipeline exactly where a fetched document does. There is no browser,
  no layout and no raster: the page's program runs against a data-plane DOM, as the identity that
  fetched the document, through the same wire, cookies and pacing, and its own network requests are
  recorded as they leave. A document that already answers never runs anything (10-13 ms, zero
  requests), so ordinary pages cost what they cost today.
- **Fetch: the request the app makes for its content is remembered.** A first run mines that
  request (method, URL template, headers, body) per host, identity and URL shape; the next
  encounter replays it as plain HTTP before any JavaScript, checks the answer's structure, and
  mines a fresh one if it breaks. Measured on the same page: 2.3 s to 3,072 characters on the
  first fetch, then 1.23 s for 30 items with no JS, against curl's 1.53 s on the document alone.
- **Fetch: the JS-visible surface is measured, not guessed.** Window geometry, `screen`, media
  queries (range syntax included) and the observer family answer from the identity's captured
  client, and a test holds every one of them to a real browser's capture of the same probe page.
  An element's box is its declared size; positions are 0, because there is no layout.

### Security

- **The document and engine connections pin their DNS answers.** A public name that
  rebinds to loopback, a LAN address or cloud metadata is refused before the socket,
  redirect hops included. The engine no longer trusts the page's own host at any
  private address; the explicit private-egress opt-out is the only exception.
- **Compromised CA chains are refused.** The eight eMudhra keys are checked against
  the peer chain, so a trust store that still carries the cross-sign cannot deliver
  content through them.
- **The search lane ledger reserves a token before a request.** A concurrent burst
  can no longer spend the same token twice and leave the next search with no engine.

### Fixed

- **The Bright Data unlocker applies the caller's views.** `must_contain`, `focus`,
  `section`, `toc` and `offset` are no longer bypassed on an unlocked page.
- **Auth words in titles are not sign-in gates.** “The Best Password Managers” and
  “Processor register” are articles; only a bare sign-in call to action opens a gate.
- **Sub-cent amounts keep their digits.** `$0.0116` no longer matches `$0.012`.
- **Registry names no longer replace the fan-out.** `node path` still gets the Node
  docs; the npm record is one source, not the whole answer.
- **The Docker image copies the fetch crate and builds `ocr,http`** instead of the
  deleted `rerank` feature.

### Changed

- **Search never infers a language or a market from a query's script.** `lang` is an explicit
  optional tool parameter (BCP-47: `en`, `uk`, `ne`, `pt-BR`); a region is used only when the tag
  carries one. Latin-script queries default to English as a language, not a country; non-Latin
  queries send no language unless `lang` is set. The script-level native/foreign filter, the
  Wikipedia-edition guess and the per-provider `setlang`/`cc`/`kl`/`vl` inference are removed.
- **The repo has no release gates.** The 220×3 cold pool, the 50-query blind review and the peer
  matrix are gone, with the tools that ran them (`bench/release_gate*.py`, `bench/blind_review.py`,
  `bench/headtohead.py`, `bench/rubric.md`). They cost hours of wall clock and hammered the egress
  IP for a number; search is now judged by one cold run over the held rows plus live queries, and
  the rule against time-consuming gates is in `project.md`. `just gates` is gone too: the payload
  checks (`scripts/gates.sh`) run only inside the release pipeline, on every artifact.
- **Fetch: the content lane's budget follows the measurement.** 96 ops and a 5 s ceiling, from
  the heaviest measured shell (455 KB, 70 requests) quiescing at 4.0-4.3 s. Under the previous 64
  ops its own last requests were refused, so the run ended on the wall instead of its own
  quiescence. A budget is measurable without a rebuild: `V5_CONTENT_OPS`.

## [5.3.0] - 2026-11-12

Search as the fetch layer's sibling: a query is classified before anything runs, results are
admitted by veto rather than by a coverage test, and the ranking is fused per index family, with a
learned order for code, how-to and shopping queries. No model, no download and no browser in the
search path.

Measured here against the shipped 5.2.1 build on the same 220-row corpus (109 held rows, runs an
hour apart): **held hit@3 76.15% → 82.6%** on a clean run, 78.0% pooled over two runs (the first had
two sources rested out), p50 1.74 s, first-call zero-rate 0.46%, junk@5 0%. A 20-query live set
answered 20 of 20 (cold p50 1.81 s, warm 0.80 s), and on a head-to-head set the first-party page now
outranks aggregators and vendor blogs for reference queries where 5.2.1 returned them —
`postgres vacuum full vs analyze` gives postgresql.org three times out of three, `anthropic claude api
pricing` gives Anthropic's own pages, `typescript satisfies operator` puts the handbook first.

**Not measured:** the Exa fast and TinyFish comparisons, their blinded fact reviews, and the
SearXNG/4get local comparison. There is no peer key and no local instance on the build machine, so
this release claims no cloud number and no peer table.

### Changed

- **Results are admitted by veto, not by a coverage test.** A hit is refused only when no answer
  can be it — a redirector, a search page, a negated term, a bare front door, an encyclopedia or
  video for a one-identifier query — and everything else enters with a graded score. The old test
  dropped a whole engine when half its top ten scored low: a long query returned nothing while
  two engines had delivered thirty real results. The answer *set* is judged once (answered, thin
  or junk), and junk never benches a source.
- **A learned ranker orders code, how-to and shopping results.** A linear model over 22
  features — the engines' vote, BM25+ per field, whether the site is the thing the query names,
  agreement, rank, result kind, freshness, RM3 feedback, n-grams, coverage and more — trained
  offline on the bench's `gold` rows. It ranks the query shapes where it beat the engines' vote in
  training; on the frozen held-out Phase B run, the right page came first in
  61.8% of final answers against 58.2%, with no shape lower. Every other query keeps the vote.
  The weights are compiled in: no download, no runtime, microseconds per search.
  `search.learned_rank = false` ranks every query by the vote.
- **The top results carry more evidence.** The first three results keep up to 320 characters of
  the sources' own text, the rest 180, sharing a 1,600-byte snippet envelope. Readable Unicode URL paths preserve
  destinations and reserved escapes while reducing encoded URL overhead. Actual token use
  is measured separately. Automatic keyless repair reads top-three stubs and a procedural result or
  description promising instructions, with one independent publisher as a fallback. One procedural
  page read can overlap the remaining index requests; only a retained final URL receives its
  excerpt. All automatic reads use the remaining time inside a 2.2-second native-call
  envelope, the three-page budget and the call’s physical-request allowance.
  Page excerpts retain code line breaks, list actions and table column headers; source dates
  stay attached to the evidence. Selection examines deeper page content before clipping the
  reply, rather than stopping at the first 2,000 extracted bytes. Structured instructions can
  replace keyword-heavy introductions while retaining the relevance floor and all query
  constraints. Overlapping reads keep one source date.
- **Search carries no model.** The `rerank` feature is gone: no cross-encoder, no 23 MB download
  and no ONNX in the search path (`ort` stays for OCR alone). `search.rerank*` config keys are
  accepted as deprecated no-ops for one release, and the envelope's `reranked` is always `false`.
  The legacy `search.quality_prior` switch is also a deprecated no-op: historical host
  quality no longer changes the evidence-ranked order.
- **Operators are read once.** `intitle:`/`filetype:`/`site:` come from the query's operator parse
  and never enter the text as terms — `intitle:"Attention Is All You Need" arxiv` returned nothing
  because no page contains the word "intitle". A quoted span is one phrase, matched as a run of
  words.

### Added

- **Stack Overflow answer text in one request.** A fixed native API filter returns question
  records and nested answers together. Snippets quote an accepted answer when present, otherwise
  a non-negative-scored answer; a question merely marked answered is not called accepted.
  Successful JSON responses can publish backoff or quota exhaustion without losing their
  current records. Code passes through the existing HTML extractor, and answer excerpts keep
  their line breaks through merging. Canary requests honor the same origin waits.
- **Wikipedia evidence from its own pages.** One structured request returns ranked
  records, canonical article URLs and introductory text. API errors remain errors,
  so a broken response is not presented as an empty search.
- **Search confidence and cache age.** Answers carry high/medium/low retrieval confidence
  from independent sources, agreement and query evidence. Merged answers are cached only at
  high confidence; per-source caches retain judged answers with source-specific TTLs.
- **A query that names its answer language is routed to it.** `React 中国語 ドキュメント` asks for
  Chinese documentation even though the sentence is Japanese; a small script-bound language-name
  signal (中国語/中文, 日本語, 한국어, русский, …) sets the locale ahead of the kana/hangul guess.
  A Latin query that mentions a language as a topic keeps the Latin default.
- **Reproducible comparisons and a release gate.** `bench/headtohead.py` compares equal
  top-five evidence from DonSeTch, Exa fast, TinyFish and local JSON endpoints. Failed calls
  stay in the denominator; `bench/release_gate.py` rejects missing or failing evidence. The
  local-only gate enforces every local clause and records the peer clauses as not measured,
  never as passed, when no keys or local peer exist.
- **A name is answered by its documentation.** `itertools::izip`, `#[tokio::main]`,
  `std::mem::take` and `serde_json::Value` ask the module index page of the crate that owns them
  and read the item's own href — `izip` is a macro, `Value` a struct, `take` a function, and a
  guessed URL is a 404 returned as an answer. One request, cached for a week.
- **A package-named code query asks its own registry before the general code verticals.**
  `rust reqwest http client` returns `docs.rs/reqwest` and its `Client` page instead of a
  tutorial, because the registry vertical is scheduled ahead of MDN and GitHub rather than
  behind them. The record carries the project's own documentation, homepage and source.
- **`donsetch search --explain <query>`** prints why each result sits where it does: its score
  and the features that moved it, each weight's share of the score, and whether those scores
  reproduce the order the search returned (`--json` for the whole vector).
- **A search bench that can fail.** `donsetch search-bench` runs a corpus over 14 shapes, half
  held out, cold, against any build (`--bin`); each shape starts in its own process with
  fresh answers and learning, while active source refusals survive (`--one-ledger` for one
  process). `--replay` re-ranks saved
  candidate pools offline and `--features-out` dumps them for `just rank-train`, which retrains
  the ranker and writes the weights only when the held-out gate passes.

### Fixed

- A request for one result no longer reports an underfilled list when one result is returned.
- Cold Google bootstrap and query costs are planned separately. Initial requests are reserved
  per source, so optional retries cannot consume the pending hedge’s slot; unused reservations
  return when a source finishes. Cached engine answers reserve no outgoing requests.
- Rank-training validation learns feature scales from each training fold alone; validation
  queries cannot influence that preprocessing. Repeated runs of one query cannot satisfy
  the minimum training or validation corpus size.
- GitHub routing classifies the original question before URL encoding. An inapplicable
  first-party interface reserves no request slot. Overlapping page reads use only unreserved
  search allowance.
- Search counts and bounds actual HTTP exchanges, including redirects and default snippet
  repair. Per-response totals include explicit evidence reads. Source waits keep
  their full published duration, cover owned APIs, and survive cold benchmark groups.
- Concurrent identical searches share the complete fresh answer, including page reads,
  even when low confidence prevents caching. Cancelled calls release their shared state. Cached namespace results retain their owner and age; no-disk mode keeps search
  learning in memory. Cached or differently scoped lists do not teach source independence.
- Concurrent ledger saves preserve explicit refusal waits against late successes, refill
  pacing balances before merging and discard expired origin records.
- Evidence matching shares the query compiler’s operators and CJK handling; news detection
  recognizes Russian, Japanese and Korean news markers. Chinese and Japanese sentence
  endings split excerpts correctly, and words beyond the displayed cut cannot improve its score.
  Benchmark help prints its usage.
- PDF filters retain dotted numeric identifiers as unknown formats; canonical merging
  preserves a matching format URL actually returned by a source, including extensionless arXiv PDFs.
- URL deduplication preserves path case and non-default ports. Yahoo fallback containers
  no longer duplicate results, and native Google results use the same zero-based ranks.
- The Yahoo search fallback no longer treats the page's own navigation as results. A restyled
  Yahoo page that yields fewer than three parsed records used to hand the generic shape reader
  its menu (`Gift ideas`, `My portfolio`, `College football`); the reader rejects
  `nav`/`footer`/`role=navigation|banner|contentinfo`/hidden/inert/aria-hidden subtrees, and six
  bench rows carry the furniture as `must_not`.
- Thin result lists and unmeasured source names do not cancel the reserved hedge for another
  independent answer. Early agreement uses the same measured independence rule as confidence.
- Preserve pending search requests between wait marks instead of starting duplicates;
  share pacing between scoped queries and sibling endpoints, and honor 403/429 refusals.
- Quoted phrases match whole words across punctuation and URL separators. Phrase exclusions
  include the final word’s simple English plural without arbitrary prefix matches. Title
  constraints use the same phrase boundaries, retaining literal code punctuation.
- Enforce URL/title constraints before consensus, preserve quoted exclusions and word
  boundaries, and keep web operators out of first-party API requests. Page repairs and
  featured answers enforce the query constraints too.
- Preserve code-identifier syntax in cache keys; age persisted egress cooldowns across
  restarts; calculate the calendar year correctly outside January and February.
- **An engine's answer is judged by the lane veto.** The encyclopedia/video and bare-front-door
  vetoes were never called, so a dictionary page could answer `select!`.
- **An operator query merges deeper** (40 candidates, not 12), so a title or type filter has
  something to keep after it runs.

## [5.2.1] - 2026-11-10

Search that answers on the first call, an EC2 instance price list, and a scorecard that
measures the identities that actually ship.

### Added

- **The EC2 on-demand instance list.** `aws.amazon.com/ec2/pricing/on-demand/` fills
  every template it carries, but its instance grid is a separate app in an iframe that
  builds its table at run time; a reader without scripts saw no instance price at all.
  The grid's own price file is read and its rows are placed beside the widget: instance
  name and On-Demand hourly rate for the app's default selection (Linux, US East (Ohio)),
  with the publication date, 1,228 instances. Ask for a larger `max_chars` to read past
  the default projection of a long page.
- **`donsetch-core scorecard`.** Every browser identity's live wire — JA4, peetprint, the
  Akamai HTTP/2 fingerprint and the user agent — is measured against
  `core/scorecard-baseline.json`, so an identity that rots is caught instead of claimed;
  `--record` rewrites the baseline deliberately. The weekly stealth workflow now runs it
  and reads the persona's Chrome version for its drift alarm.
- **Search results say how they stand.** The search envelope carries `filled`,
  `underfilled`, `degraded` and `answered_sources`, with a `next_action` when the list is
  empty, thin, or confirmed by a single source, so a caller does not have to read the
  census to know whether to retry.

### Fixed

- **A search answers on the first call.** A lane whose own pace (a token bucket) is
  waiting is now waited out and asked instead of being skipped as if it were walled, the
  fan-out keeps three lanes even under stress, and a call with nothing yet gives the
  lanes it cut one more ask inside its budget. Back-to-back searches no longer degrade to
  two lanes and an empty answer.
- **A source is judged by what it answered, not by where the caller runs.** Google, DDG
  and Yahoo were asked without a locale when a query named none, so Bing answered this
  egress's own market — a Nepali result page for an English query — and the items were
  scored off-query against the source. The default market is now stated (en-US).
- **Bing's wire answers when its layout page does not.** When the layout page wears a
  challenge, Bing's own RSS interface is asked once before the lane is reported walled.
- **A wall is named.** A 2xx that is not content reports what it is (`blocked:challenge`,
  `blocked:login`, `blocked:paywall`) instead of `blocked:200`, and a source that keeps
  answering with a captcha no longer holds a roster slot (mojeek, HTTP 200 captcha page).
- **A deleted Stack Exchange question is not a wall.** The API's own `not_found` is
  reported as a missing item rather than falling through to the page's Cloudflare wall.
- **A reCAPTCHA is an interaction wall, not a login gate.** A page whose copy says "sign
  in" and which carries a human-verification widget (federalregister.gov) no longer reads
  as an auth gate.
- **An inline script has a parent.** `document.currentScript.parentNode` is the element
  the script tag hangs from, as a browser's is, so an inline integration (GTM) can place
  its own element.

## [5.2.0] - 2026-11-09

Local search that checks every result against the question, answers package names
from the registry that owns them and news from dated sources; AWS instance price
tables in every language aws.amazon.com serves; and a Windows Chrome identity
measured against Chrome on Windows.

### Added

- **Every result must answer the query it came from.** A candidate is judged
  against the query that fetched it: the scope it asked for, its weighted terms
  (with two-character runs for Chinese and Japanese text), the date window, and
  whether the address is a real page. A source is judged by what its own results
  earned. Every returned URL is the publisher's own: tracking parameters and
  fragments are stripped, and a redirect wrapper (Google's `/url?q=`, DDG's
  `uddg=`, Bing's `apiclick`, Yahoo's `/RU=`) is decoded to its target.
- **A package name is answered by the registry that owns it.** A query that
  names its ecosystem (`rust tokio`, `npm react`, `pip scikit-learn`,
  `cargo serde_json`) asks that one registry and nothing else: one to three
  requests, exact records. A bare name asks crates.io, npm and PyPI together and
  is settled only when all three have answered; a rate limit or a timeout counts
  as "unknown", never as "no". A record answers a bare name, or a language word
  plus a name ("rust ownership"), only when the package is widely used (about
  100k crate downloads, or 5k npm downloads a week); otherwise the query goes to
  the ordinary search. The answer carries the project's documentation, homepage
  and repository from the record itself.
- **News is dated and inside the query's window.** A news query, or any query
  with a window ("this week", "today", "since Monday"), reads three news lanes
  beside the general search: Bing News, eleven publisher feeds read with
  conditional requests (a warm cache costs nothing), and GDELT. Every item is
  dated and falls inside the window. The Google News lane is gone: every link it
  returned was a redirect.
- **A query's script picks its market.** Japanese, Korean, Russian and other
  scripts send their locale to every source that accepts one and to Wikipedia's
  own edition, so a Korean query gets Korean results. Han characters alone are
  not guessed into a market.
- **A source that failed once does not fail ten times.** One standing per
  source and lane, in a locked file every process shares: a request budget,
  the source's own `Retry-After`, and a rest after a refusal (a captcha, a 403)
  or after a second transient failure. A search spends at most six requests,
  chosen so the answer is the last thing cut, and every lane it did not ask is
  reported as not asked, never as a failure.
- **Each source reports what happened in two words.** The search meta part's
  `sources[]` gains `state` (answered, empty, off, failed, late, rested, not
  asked) beside `status`, which stays the raw outcome it was in 5.1.2 (`ok`,
  `403`, `captcha`, and now also `late`, `rested`, `not-asked`). The plain
  footer counts resting and unasked sources instead of listing them.
- **AWS instance price tables.** An aws.amazon.com pricing page's instance
  tables (RDS, ElastiCache, DocumentDB, SageMaker, OpenSearch, MemoryDB, Neptune,
  EC2's data transfer) are templates its own script fills with one row per
  instance type. The fetch now fills them the same way: the records of the sets
  the page names, joined on the instance type where the page joins them, sorted
  in the page's order. Measured live: RDS MySQL 726 rows in about 2 s,
  SageMaker 2,646 rows from 22 price files in 6.6 s.
- **AWS pricing pages in every language aws.amazon.com serves.** A page in any
  of its fourteen languages is written as that page writes it: `0,017 USD` on
  the German page, `USD 0.016` on the Japanese one, with its labels translated
  through the page's own dictionaries.

### Changed

- **The Windows Chrome identity is Chrome 156, measured on Windows.**
  `chrome-win` printed Chrome 149. Google Chrome 156 on Windows, captured on its
  first request, has exactly the identity's TLS fingerprint (JA4, peetprint),
  HTTP/2 fingerprint and header order; only the user agent, the client-hint
  brands and the `accept` list were older. `chrome-win` now sends that browser's
  own strings, and measured again, every layer and every header value matches.
  `chrome-android` is unchanged: Chromium 156 and 157 on Android send a TLS
  extension that no available profile sends, so no current Android browser
  matches that identity's wire, and it is not relabelled as one.
- **"Nothing found" is an answer.** A search whose sources all answered with
  nothing returns an empty success with the census, not `ok: false`.
- **Search waits for stragglers 600 ms past the point where sources agree**, not
  to the hard deadline. `--max-results` is held to 1–12. The instant-answer
  block is off by default; when asked for, its link passes the same checks.
- **Measured on all 109 bench rows, live:** hit@1 0.73, hit@3 0.94, hit@5 0.97,
  MRR 0.833, p50 1.05 s, p95 1.91 s; median 3 requests per search (at most 6);
  0 redirect links, 0 undated or out-of-window news items, and no
  foreign-language result in the top three of the Japanese, Korean and Russian
  rows. News is the weakest shape: the right story is in the top three every
  time, first 45% of the time.

### Fixed

- **A pasted URL searches its own site.** A query that is a URL becomes a
  search of that site for its path's words; emoji are dropped when words
  remain; "rust" next to cast iron or "python" next to a snake is not a code
  query.
- **Snippets read as written.** Engines bold the query's words; joining the
  bold runs with spaces printed "select ! macro" and "proxy _ pass".
- **DuckDuckGo's bot check is a wall, not an empty answer.** It answers a
  suspected bot with an HTTP 200 anomaly page, which read as "empty-parse", a
  fault of the parser. It is now `captcha`, and the lane rests instead of being
  asked again.
- **A source's state follows its most informative attempt.** A source asked,
  skipped and asked again could read "not asked" after it had answered.
- **An accordion's sections keep their tables.** A list item holding a heading
  and a table (the AWS pricing pages' sections) was flattened into one line of
  text; it is now read as a section with its table.
- **A wall no vendor names is not called a captcha.** A site that refuses every
  client (Microsoft Teams' "unsupported browser" page) was reported as
  "protected by Generic" with advice about captchas. The message now says the
  site does not serve its content to this client.

## [5.1.2] - 2026-11-09

Local search that ranks by agreement and answers from first-party records, price
tables on AWS pricing pages that are tables again, and a Chrome identity that
prints the version it really is.

### Added

- **Papers and packages are asked at their own front door.** A query that reads as
  a paper ("... paper", "arxiv ...") asks OpenAlex and arXiv, plus Europe PMC when
  it is biomedical; one that reads as a library asks crates.io and npm. Each is
  read through its published interface, so an answer is a record, not a scraped
  page, and a result's title has to cover what was asked before it ranks. A
  source's published rate limit (Stack Exchange's daily quota) rests it for the
  time it states (`rate-limited:3600` in the census); that is not a fault and does
  not change its trust. A bare paper title still goes through the general sources,
  which rank it well.
- **Results carry the sentence that answers.** Each result's snippet is the
  best-covering window across every source's snippet, cut at a sentence and never
  padded; `read: N` (at most 3) replaces it with the best-covering passage of the
  page itself, fetched for the occasion. Lexical, no model. On the recorded gold
  traces a snippet now covers 0.69 of the query's words (0.64 before) and ends at a
  sentence 69% of the time (19% before), in 145 characters instead of 168.
- **Source health you can read.** `donsetch search --sources` shows each source's
  standing (verified, suspect, benched until when), trust, independence family and
  last canary. `donsetch search --doctor` asks eight canary queries whose right
  answer is a first-party record ("attention is all you need", "rust tokio crate",
  and six more) and judges every source against them, so a source that decays is
  benched within three calls and one that recovers returns without anyone
  noticing. A source is convicted only by a live answer: a cached one proves
  nothing and is never read as a failure.
- **AWS pricing pages come out as price tables.** An `aws.amazon.com` pricing page
  holds templates (`{priceOf!lambda/lambda!Lambda!Duration!Tier2}`), not prices;
  its own script fills them from a public price file. The fetch now reads that
  file the way the script does (same token grammar, exact decimal arithmetic, the
  region the page shows by default) and puts the filled tables in the page.
  Witnessed on Lambda, S3, SQS, EKS and DynamoDB: S3 Standard reads $0.023,
  $0.022 and $0.021 per GB, SQS $0.40 per million requests, EKS $0.10 per cluster
  hour, each as AWS publishes it. A row whose price is not published for the
  region is dropped, as the page drops it. Tables of one row per instance type
  (RDS, EC2 instances), other partitions and non-English locales are left as
  served, and so is any table whose price file did not arrive in time.

### Changed

- **Ranking is by measured agreement, not by text match.** Results are fused by
  reciprocal rank per *independent* family of sources (which sources return the
  same pages is measured, not declared), and the merge is deterministic. The text
  match, trust prior and authority multiplier that used to reorder the answer are
  gone. On the 44-row gold set, live and paced: hit@1 0.68, hit@3 0.86,
  hit@5 0.89, p50 0.99 s, p95 2.30 s (5.1.1 scored hit@1 0.25 and hit@3 0.47 on
  the 40 rows the set had then; it grew to 44 while this was built, and it is the
  set the ranking was tuned on). On 50 held-out rows it was not tuned on: hit@1 0.76, hit@3 0.90, hit@5 0.96. The weakest shape is
  general web questions (hit@1 0.33 on six rows).
- **The Linux Chrome identity sends Chrome 156, not 149.** Measured against
  Chromium 156 on the same host, its TLS and HTTP/2 fingerprints, header order and
  every header value except the headless token are identical to the real
  browser's; only the version it printed was old, and it now sends the reference
  browser's own. `chrome-win` and `chrome-android` still print their profile's 149:
  no reference browser of those platforms was available to measure them against,
  so they are not relabelled.

- **Search answers in about a second, not five.** The fan-out runs under one
  budget: a soft mark that ends the wait once independent sources already agree,
  and a hard mark that always ends it. A source still running at the mark is
  reported `late` and cancelled, never waited on. Measured against the previous
  build on the same 40 queries: p50 3.4 s → 1.2 s, p95 9.0 s → 2.7 s, with the
  answer page in the top three unchanged.
- **The unbounded retry wave is gone.** A thin merge (fewer than three sources or
  fifteen items) gets exactly one second ask, through a different lane, inside the
  same budget. Recovery across calls is the learned state's job.
- **Two per-search costs are opt-in.** Result enrichment fetched five pages on
  every search; it is now `search.enrich`, off by default. The cross-encoder moved
  no metric on two paired 40-query runs while costing 7–12 CPU-seconds per search,
  so it is `search.rerank`, off by default.
- **No source can inflate a snippet.** Feed descriptions arrive as whole articles;
  the merge now bounds every snippet, because the cross-encoder's batch is padded
  to its longest pair — one 10 KB description turned a 40 ms re-rank into 40
  CPU-seconds.

- **Search reports what answered, and refuses what did not.** Every source's
  answer is classified before it can influence ranking: `content`, `thin`,
  `off-query` (a 200 carrying a result list that never mentions the query — a
  bot-page wearing a success shape), `empty`, or a request-level failure
  (`403`, `timeout`). Only real answers earn rank mass or health credit.
  Measured on this network: one general source answered 38 of 40 queries with
  ten items, and 24 of those answers engaged no query term at all, which a
  status-code health model read as 95% healthy.
- **The `weak` flag is gone, and so is the `degraded: N/M` line.** One census
  line replaces both: `sources: bing 10 · ddg 10 · brave 19 · mojeek — 403`.
  The result's `[meta]` part carries `sources: [{id, items, status}]`; the `weak` and
  `failed_engines` fields are removed.
- **A source that stops answering stops holding a slot.** A source at the trust
  floor benches for ten minutes, then is probed once; a failure re-benches it
  and a success returns it to the roster. `google` and `mojeek` were failing on
  every search here, spending a third of the fan-out on nothing.
- **Result extraction falls back to the document's shape** when a source's known
  selectors find fewer than three results, so a restyle costs results instead of
  the source. bing's HTML answer also falls back to its RSS interface (the same
  index, 5 KB, no parser) when the page answer does not credit the source.

### Fixed

- **Tabbed pages kept their tables.** A tab's whole content, tables and headings
  included, sits in an `<li role="tabpanel">`; read as a list item it flattened
  into one line of running text. A list of tab panels is now read as the sections
  it is.
- **A figure's labels no longer enter a PDF's outline.** A caption or a row of
  labels set large and bold used to be promoted to a heading. A line now counts as
  a heading only when its typeface or its size also introduces running text at
  least twice in the document; a figure's labels introduce only more labels. The
  price is stated: a real heading set in a face and size used nowhere else, after
  the first page and followed by a table or a list, reads as a paragraph (no text
  is lost). Checked on all eight PDFs of the corpus.

## [5.1.1] - 2026-11-08

A release that takes minutes of waiting instead of hours, and an updater that no
longer crawls.

### Fixed

- **"Unsupported Browser" pages are reported as walls, not content.** A page that
  only tells the client its browser is not served (Microsoft Teams was the witness)
  used to come back as a successful read. It is now classified as an identity wall,
  and a page made only of scripts is classified as an empty shell instead of an
  incomplete document, because script and style text no longer counts as page text.
- **PDF headings.** A row of figure or diagram labels (very short words, or words
  separated by wide gaps) is no longer promoted to a heading.
- **`donsetch update` no longer crawls on a throttled route.** The download watches
  its own speed; a route that stays slow is abandoned and the next route (GitHub
  release URL, GitHub API asset, configured proxies) continues from the bytes
  already received, with SHA-256 verified at the end. A server that ignores resume
  requests restarts cleanly instead of appending.

### Changed

- **One pipeline from push to npm.** A push to `master` whose version has no tag is
  a release: one workflow tests on Linux, macOS and Windows, builds and gates the
  five binaries in parallel, tags the tested commit, publishes the GitHub release
  from those same gated binaries and publishes npm. Nothing is rebuilt between
  "tested" and "shipped". `just ship <version>` is a single command that bumps the
  manifests and pushes.
- **Smaller, faster builds.** Three Cargo profiles remain (`fast` for the edit loop
  and every CI test lane, `dist-thin` for shipped binaries, `release` for local
  use); the `ci` and `dist` profiles are gone. Payload checks live in one script,
  `scripts/gates.sh`, used by CI and `just gates`.
- **A test budget with a ratchet.** The budget guard reports the slowest five tests,
  warns when the ceilings carry unused slack, and `just ratchet` fails when a
  ceiling could be lowered, so the suite cannot quietly grow.

## [5.1.0] - 2026-11-08

The repository is one structure: the product is `src/`, the fetch core is
`core/` (crate `donsetch-core`), and the private design set is `design/`.
v4-era material has left the checkout.

### Changed

- **One structure.** `v5core/` is now `core/` and the crate is `donsetch-core`;
  the product's fetch module is `src/fetch/core.rs`; the private docs are
  `design/brief.md` and `design/mechanism.md`. CI, `Justfile`, `guard.sh` and every
  document follow. Frozen v4 evidence (Persona Engine, doncore, proof, the v4
  design notes) moved out of the repository to `~/Projects/donsetch-evidence/`.
- **A faster development and release loop.** The `fast`/`ci`/`dist` profile split,
  a default suite of ~2,000 tests with a budget guard, and `just ship <version>`
  (CI gate through npm) are the workflow from here on. Contributor detail is in
  `CONTRIBUTING.md`.
- **A major update asks first.** `donsetch update` now prints what a major version
  changes and refuses to install one without confirmation; an unattended run needs
  `--yes`. The text names the v5 fetch-engine change when the jump is 4.x → 5.x.
  A v4 install that already updated in place sees a one-time notice on its first
  interactive run, on stderr only.

### Removed

- **`donsetch login` and the session vault.** The vault was written and never spent:
  v5 keeps its own per-(host, identity) jars, the tier-1 echo that used to bridge
  them had no caller, and `web_screenshot` uses a throwaway profile. A login wall
  stays a declared `wall_state`; authenticated browsing belongs to a browser driver
  (bladebro). Removed with it: `src/auth.rs`, the `--import`/`--logout`/`--status`
  paths, `auth-state.json`, the vault fields in `ghost-state.json`, the `reqwest`
  login probe, and the headful browser path.
- **The `state.cookie_vault` knob and `DONSETCH_NO_COOKIE_VAULT`**, which gated that
  vault and nothing else.

## [5.0.0] - 2026-11-08

The stable release of v5: one fetch path (`v5core`: carried identity and state,
the site's own interfaces, and a V8 engine for challenge programs only, with no
browser in the path). The betas below describe that change; this release adds
the fixes and the hardening found since.

### Changed

- **`links: true` keeps the real link addresses.** `[text](https://...)`, to
  cite a source, check where a link goes or follow it. Short handles are still
  there as `links: "handles"` (`--links=handles`), about half the tokens of the
  address; a handle passed as `url` follows it. Off stays the default: link
  text only. Callers that relied on `true` giving handles should send
  `"handles"`.
- **Content is judged by the document's substance, not its size.** A page is
  content when its main region holds prose, a listing, a table or code; an
  empty app shell, a sign-in gate, a loading screen or a notice is called what
  it is, whatever its length. A thin JavaScript shell is no longer reported as
  content, and a short real page (a card grid, a page-wide header holding the
  article) is no longer called a shell. Text recovered from a page's app state is judged
  the same way.

### Added

- **SiteGround's proof-of-work challenge is answered natively.** The page's
  own work is solved in process and the origin accepts the answer; no browser.
- **NCBI's proof of work is answered natively.** PubMed (and NCBI's other
  hosts) answer a new client with an HTTP 203 page whose program hashes for a
  nonce and posts it to `/_pow/solve`; v5 states the same work in code, posts
  the answer as the page's own request, and reads the article with the
  clearance it earns. PubMed articles were reported as an empty app frame.
- **`focus` and `must_contain` find a figure in the page's spelling.** "15M"
  finds "EUR 15 000 000", "7.5M" finds "EUR 7 500 000", "2B" finds "2 billion"
  and "15k" finds "15,000". A capital magnitude that is never a unit (K, M, B,
  and k) counts without a currency; `15m` (metres), `5b` (bits) and `3T`
  (tesla) are matched as written. Focus ranks the passage that states the
  figure first and names a figure absent only when the page never states it.

- **Every Stack Exchange site reads through the public API.** Questions on
  Super User, Server Fault, Ask Ubuntu, MathOverflow, the `*.stackexchange.com`
  sites, the meta sites and the localized Stack Overflows come back with their
  answers and comments, as Stack Overflow's already did, instead of meeting
  the Cloudflare wall in front of the page.

- **YouTube videos read as their card.** A watch, Shorts, live or `youtu.be`
  URL gives the title, channel, date, length, views, category, chapters and
  the full description, links included, from the data the page carries for
  its own player. It came back as player component names and interface
  strings, with the description dropped for its links.

### Fixed

- **Links.** `--links=handles` on the command line sent `true` and returned
  addresses; it returns handles now. A Wikipedia article carried link markup
  with links off; it is text only now (GitHub, Stack Exchange and reddit
  threads keep their links, where a link is often the content). Card grids
  link their headlines, and an empty anchor renders nothing instead of
  `[](url)`.
- **Sections and tables.** Tables inside tab panels and inside indenting
  blockquotes are kept, cells stay under their headers across `rowspan` and
  `colspan`, and tables, code and quotes wrapped in `<figure>` are kept. The
  outline indents headings by nesting, not by level number, and a linked
  heading is listed by its words.
- **GitHub.** Issue, pull request and release bodies keep their paragraphs,
  lists and code blocks (an issue's reproduction came back as one line), with
  their headings nested under the thread or release; release notes are clipped
  between blocks, never inside a code fence. Pull request pages render as
  threads again, with their state (open, closed, merged), instead of the
  generic page and its UI chrome.
- **Paging.** With no paragraph break near the cut, a page ended mid-row or
  inside a link address; it now ends on a line or a word outside any link, and
  the next page resumes exactly there.
- **Focus.** A query word on the page in another form (an inflection the
  stemmer does not know, `-ies` plurals) is no longer called absent.
- **Reading.** A hover definition or glossary popup is not read into its
  sentence; a badge is not glued to the word after it; bold that leaked into
  text stays bold; bare numeric and letter superscripts are kept; a relative
  `<base href>` is resolved against the page; text and feeds decode by the
  charset they declare.
- **A page refusing the browser is a notice.** Slack's "Please change browsers"
  and Teams' "Your browser version isn't supported" were reported as content
  because the apology and the list of browsers under the headline read as
  prose. A headline that refuses the reader's browser now makes what stands
  under it the notice; a page about supported browsers, or an article with
  sections under such a headline, stays content. An age gate is the same
  notice: a headline that is only the ask ("Please tell us: When were you
  born?", "Are you of legal drinking age?") makes heineken.com a notice
  quoting it, while "Are you over 50? Here's what to know" heads an article.
  A headline that is a bot check or an access refusal ("Verifying your
  browser" on OpenReview, "Request Access" on the Federal Register, "Just a
  moment...") is not content either, and a heading straight under such a
  headline is its subtitle, not a section.
  A page whose only text is a Korean statutory business footer is not content
  either.
- **Missing pages.** A page with no `h1` that leads with a "404" or "Page not
  found" `h2` is reported as not found (Medium's missing post came back as the
  app's membership plans), and the embedded-data rescue skips the app's own
  settings in the page state (`config`, feature flags, experiments,
  environment, analytics, translations) and long identifier names
  (`expandableMetadataRenderer`, `engagement-panel-comments-section`).
- **Page chrome is not read as the page.** When a page's visible text is thin,
  the rescue that reads its embedded app data took any JSON script: a job
  site's homepage came back as its navigation bar's prompt strings. A JSON
  script whose id names chrome (navigation, header, footer, banners, sign-up
  prompts, configuration, flags, analytics, translations, bundler chunks) is
  left out, so the page's own text is read instead.
- **`since_last`** compares pages by their words, so a read with links and one
  without are the same page.
- **Slow transfers.** A body still arriving is bounded by the caller's deadline,
  not the per-request ceiling, and a transfer cut by the deadline says how far
  it got and that a larger `deadline_ms` (up to 600000) lets it finish.
- **A site's interface answers only the page asked for.** A missing or walled
  New York Times or WSJ article, a Stack Exchange question and a 4chan thread
  were answered with the front page's feed or listing; they are now read as
  their own document, and a wall or a 404 there is reported as such. Fronts,
  sections, question listings and board pages still use the feed, and a Stack
  Exchange tag page (`/questions/tagged/c%2B%2B+async`) lists that tag's
  questions instead of the site's newest. A front's feed whose newest story is
  over 30 days old has been abandoned (WSJ's stopped in January 2025) and
  answers nothing, so the front is read as its own document.
- **Walls.** A wall heading no longer overrides a substantive page.
- **Proxy.** v5 reads no proxy environment of its own; a proxy URL the engine
  cannot read fails the request instead of going direct; credentials with
  reserved characters are encoded; a proxied read leaves the target's name to
  the proxy.
- **Search.** Persisted cache entries and quarantines age by wall clock;
  exclusions, phrases, `#` and `OR` stay apart in the cache key; `site:` honours
  a path or scheme.
- **Crawl.** Sitemaps that start with a BOM are read and an empty one is not
  complete; `robots.txt` `*` rules apply in multi-agent groups; a crawl cut by
  `max_depth` stops `DepthLimit`; a `ThrottledOut` stop keeps the URL it popped
  for resume; locale dedup keys on the URL; a crawl that asks for progress is
  answered when it ends, and a cancelled one sends no more progress and stores
  no resume token.
- **PDF.** Pages are rendered for OCR one at a time and only when OCR can run;
  the OCR'd page is found by its index; the outline walk stops at a bookmark
  cycle; furniture removal keeps titles and body lines; notes are kept when an
  untitled document yields no blocks.
- **Screenshot and browser.** `web_screenshot` guards the page's redirects and
  subresources again, and a browser that dies at start is reported at once with
  its stderr.
- **Runtime.** ONNX loads the runtime's libstdc++ and a bad load fails at once
  instead of waiting 15 s; the HTTP MCP server stops with a `GET /mcp` stream
  open; npm downloads ride the `HTTPS_PROXY` tunnel with its credentials;
  `donsetch version` and `status` give the same update verdict `update` acts
  on.

## [5.0.0-beta.3] - 2026-11-07

### Fixed

- **Vendor priors learn again.** A wall that was passed never taught the vendor
  which identity got through: the success was recorded before the wall's vendor
  was known, so the prior stayed empty (seen live on Product Hunt, which okhttp
  passes cold). The passing identity is now credited when a walled origin first
  answers with content, and a wall decays a vendor's prior for the identity it
  stopped instead of leaving it untouched.
- **A new host starts from its site.** A host with no scores of its own orders
  identities from a sibling host on the same site (`www.` and `api.` of one
  domain) before falling back to the global order.
- **The caller's `deadline_ms` bounds the whole encounter.** The budget was
  applied to the document fetch only; challenge rounds and retries could run
  past it. The fetch now gets the caller's remaining time, and every wait in the
  encounter (attempt spacing, a `Retry-After`, Akamai's verify delay) is
  cancel-aware and fits the deadline. A `Retry-After` past one hour is ignored.
  A deadline under about 1.6 s no longer fails before sending anything: the
  first request goes out with whatever time is left (Wikipedia now answers
  inside `deadline_ms: 600`). A slow body no longer runs past its budget: the
  HTTP client started the timeout again when headers arrived, so a page whose
  headers took 0.6 s could take 3.6 s on a 3 s budget; the whole exchange is
  bounded now.
- **Akamai's bm-verify hand-off follows the page as served.** The refresh target
  is read in any quoting and with HTML entities, resolved against the page,
  kept on the same host, and its cookies are kept for the next request.
- **An exhausted fetch reports the last URL it reached**, not the one asked.
- **Learning is cheaper and still merges.** Carried state shares unchanged
  origins and jars between workers instead of copying them, and a save skips
  re-reading the state file when no other process wrote it. At the 4096-origin
  cap, the cost a learning fetch pays fell from about 60 ms to about 24 ms.
- **`must_contain` matches amounts in the page's own notation.** `$1.5bn`
  matches `US$1,500 million` and `1.5 billion dollars`, `£3k` matches `£3,000`,
  `12000` matches `12 000`, and `15%` matches `15 percent`; decimal commas and
  dot thousands are read. A number matches only whole: `15%` does not match
  `115%` or `1.5%`, and `$1.5bn` does not match `$1.6 billion`.
- **Private CAs.** `[tls] cert_file` and `cert_dir` add PEM roots to the fetch
  path's trust store; a bundle that does not parse is reported and left out.

### Removed

- The shadow asset fetch and its counters (`shadowed_assets_total`). v5 makes one
  request per read; `fetch.shadow_fetch`, `shadow_deadline_ms`, `h3` and
  `alt_svc` are still accepted so older configs load, and have no effect.
- Dead code paths in the challenge engine (an unused page hand-back) and the PDF
  reader.

## [5.0.0-beta.2] - 2026-11-07

### Fixed

- **Linux ARM64 starts, and ships again.** The beta.1 product binary died before
  `main` on aarch64. PDFium's and libc++'s objects use CREL (compact
  relocation) sections; GNU ld before 2.44 and any lld before LLVM 20 skip them
  without an error, so their relocations stay unapplied and one constructor
  slot in `.init_array` is null (`SIGSEGV` at address 0 in `call_init`).
  Measured on real arm64 hardware: Ubuntu's lld 18 applied one of six
  `.init_array` relocations and the binary crashed; the Rust toolchain's own
  `rust-lld` (LLVM 22.1.8) started it and passed the suite. `build.rs` now links
  with the toolchain's `rust-lld`, or an `ld.lld` of LLVM 20 or later on `PATH`,
  and warns when neither exists; the system lld is no longer installed or
  needed, and a build must not force an older one through `RUSTFLAGS`. CI builds
  the shipped arm64 shape on an arm64 runner and gates on the binary starting.
  The `donsetch-linux-arm64` asset is core-only (fetch, search, crawl, PDF): the
  aarch64 ONNX Runtime deadlocks in its loader, so OCR and rerank stay off there.
- **Windows reads a browser's version from the file.** `chrome.exe --version`
  never exits (a GUI subsystem binary), so every process spent the whole probe
  timeout asking. The version now comes from the executable's own version
  resource (a pure-Rust PE reader), and a launch remains only as the fallback
  for a file without one. On the Windows runner the seconds that beta.1 listed as
  first-fetch setup are gone: a version-reporting CLI test fell from 12.3 s to
  0.09 s and the crawl governor's lane-health tests from 6-8 s to 0.14 s. What
  is left on that platform is the OS itself: refusing a loopback connection
  takes about 2.2 s there, which is what the two lane tests that dial a closed
  port still pay.
- **A challenge program's timer errors say where they came from.** An exception
  thrown from a timer callback is logged with its stack.
- **`section` and `focus` keep tables.** A small table of figures (a pricing or
  results grid) was dropped as page furniture; it is kept now, and only a tiny
  table of links is still removed. Series sidebars and navboxes on wiki pages no
  longer count as article content. `focus` ranks passages with synonyms, boosts
  passages that carry figures when the question asks for them, completes a table
  it matched into whole rows, and says when only weaker matches exist instead of
  returning a confident-looking excerpt. `section` accepts a `§sN` id as printed
  in `toc`.
- **`offset` past the end says so.** It returns `end_of_document` rather than a
  short body labelled partial, and a continuation chunk no longer repeats the
  title and canonical URL.
- **`links` can return URLs.** `links: "urls"` resolves every link handle to its
  address in the text (`links: true` still gives handles). On the CLI,
  `--links=urls`.
- **`since_last` works on pages read without the block extractor.** A page
  served through the text fallback, a feed or a data rescue had no fingerprint,
  so every `since_last` read answered `no_baseline` at full price (seen on a news
  front page). Those reads are now fingerprinted from their text. An unchanged
  page collapses to a short change report with `read_status: "change_report"`
  and no `next_offset`.

## [5.0.0-beta.1] - 2026-11-07

### Known limitations in this beta

- **No linux-arm64 asset.** The product binary that links the v5 core stops
  before `main` on aarch64: an ELF constructor is called through a null
  `.init_array` entry (`call_init`, address 0). The core's own suite passes there
  (182/182) and CI now captures the fault on real arm64 hardware on every push.
  This beta ships x86_64 Linux, macOS arm64 and x64, and Windows x64; 4.10.5
  remains installable on arm64.
- **Windows pays its setup on the first fetch of a process.** Measured on a CI
  runner: one proxied request took 2.5 s and a crawl's first read 9.0 s, where a
  Linux process pays tens of milliseconds. The lane accounting and wall
  classification this used to leave unverified are covered by the suite on
  Windows now; why that setup costs seconds there is open.

### Changed

- **v5core is the only fetch engine.** Every document and one-shot read goes
  through its session. The doncore crate, the browser fetch lane, the
  cookie-vault replay into fetch and the per-domain route and warm state they
  fed are removed. Bot walls are v5core's call: a page it verified as content
  is never relabelled a challenge by passive vendor markers. A cached read
  inside a declared lifetime is served only after one checked read found the
  page unchanged. Responses that vary on Referer, Sec-Fetch-Site or Origin
  are cached per navigation. A fetch the caller stops waiting for is
  cancelled, and a proxy that refuses credentials reports its 407.
- **Breaking:** `web_fetch` no longer sends sessions stored by
  `donsetch login`. A page behind a login is a declared auth wall; session
  support for fetch is a future feature. The `DONSETCH_V5` switch is gone.
- **Breaking: `web_fetch` options are rebuilt around views of the whole
  page.** Every view works on every source (HTML, PDF, site adapters, feeds,
  text), reads the full document (up to 8 MiB) and returns only the view:
  - `must_contain` takes one term or up to 8. Each term is a phrase
    (case-insensitive, tolerant of markdown markup, quote and dash variants)
    or a `/regex/`. Each term gets a count, the sections (`sN`) it occurs in
    and excerpts; a phrase whose words all occur but not together says
    where. The verdict is match, partial, no_match, or unverified when part
    of the page was not read. With `section`, the probe stays inside it.
  - `focus` returns the passages that answer the query, best first, under
    their section paths, and names query words absent from the page. A miss
    returns the outline, never the full page.
  - `toc` lists sections with `sN` ids and sizes; `section` takes an id or a
    heading. A missing section returns the outline.
  - `max_chars` is the total for a URL array (default 48,000; 16,000 for one
    URL). Results name the next part of a paginated page as `next_page`.
  - Conflicting options (`must_contain` with `focus`, `toc` or `offset`;
    `toc` with `focus`; `since_last` with another view) are refused before
    anything is fetched.

### Removed

- `web_fetch` options, each refused with a note naming the replacement:
  `budget_tokens` (use `max_chars`, the batch total), `mode` (set
  `max_chars`), `stitch` (fetch the URL in `next_page`), `selector` (use
  `section` or `focus`), `media` (use `image_text`).
- The browser fetch tier. `web_fetch` loses `tier`, `actions` and `shot`
  (use `web_screenshot`), each refused with a note; the browser stays only
  for `donsetch login` and `web_screenshot`.
- The browser backends, the browser search lane and rule tier pins. Login
  and screenshots drive the installed Chromium-family browser
  (`browser.chromium_path`, or the one discovery finds); CloakBrowser and its
  download are gone, search no longer falls back to a browser-rendered
  Google page, and a rule no longer pins a fetch tier.
  **Breaking:** a `donsetch.toml` that still sets one of these keys fails to
  load, and every command except `help`, `version` and
  `config show --legacy` exits 1 naming it:
  `[browser]` `backend`, `no_sandbox`, `cloak_auto_download`, `cloak_path`,
  `cloak_version`, `cloak_cache_dir`, `pool_slots` and `xvfb_display`;
  `[search]` `ghost_lane`; `tier` and `tier_enforce` in a
  `[rules.url."<pattern>"]` rule. Delete those lines. The environment
  variables that set them are ignored.

### Fixed

- `state.no_disk_state` (`DONSEEK_NO_DISK_STATE`) now also keeps the fetch
  engine's learned state and page cache in memory.
- **Reddit.** Its JS gate — a form whose one field the page's own inline
  program computes and submits — now runs in the in-process engine and is
  spent as the same client: a thread is content in under a second, and the
  anonymous session the solve opens makes every later read one request. A
  subreddit listing is answered by the endpoint the page's own feed reloads
  with, not by the three posts its document server-renders: 23–24 posts per
  request, each with title, domain, score, author, comment count and a
  followable permalink, and no session or rate limit to negotiate. A human
  check served to the learned client class now sends the encounter to the class
  that is asked for a program instead of ending the fetch. The `old.reddit.com`
  session hop and the `.json` rewrite are gone; both were what put the fetcher
  behind Reddit's interactive humanity check.

### Security

- Lockfile: tokio 1.54.1 and zstd-sys 2.1.2 for RUSTSEC-2026-0386, -0391,
  -0398, -0403 and -0410.
## [4.10.5] - 2026-11-03

### Fixed

- `donsetch stop` keeps live temporary browser profiles whose names include
  a nonce and sequence, as well as the older PID-only names. Cleanup had
  mistaken every current-format profile for a crash leftover (#397).
- PDF word spacing uses glyph bounds including side bearings rather than
  ink gaps, preserving numbers such as `15 %` and exact `must_contain`
  matches. Ink bounds still drive layout and table geometry. Rotated PDF
  text also keeps its reading direction through frame canonicalization (#399).
- Fetch language metadata no longer identifies Latin text as English,
  Cyrillic text as Russian, or Devanagari text as Hindi. `lang` is present
  only for supported HTML declarations, with `lang_source`; observed writing
  scripts use a separate `script` field. PDFs and API cards no longer claim
  an unestablished language. Undeclared text retains script-aware tokenization
  and accent folding without language-specific stemming (#398).
- Google's browser search lane keeps one or two usable results instead of
  discarding them as a captcha. Zero parsed results report `empty-parse`;
  confirmed captcha failures retain `blocked:captcha`. The existing breadcrumb
  URL limitations are documented and retained in v4 (#396).

### Changed

- Additions to the native featured BYOK search-provider list are paused.
  Existing providers remain supported; new integrations can use the existing
  search plugin interface.

## [4.10.4] - 2026-10-31

### Added

- A README section on how MCP clients handle large results: where a client
  stops returning a result inline and how much of it still reaches the model
  after that, how to measure both for your client, a sample rule for the
  agent's rules file, and thresholds measured on Claude Code 2.1.309 and
  OpenCode 1.19.1.
- Inline `style` attributes set bold and italic in fetched HTML:
  `font-weight` of `bold`, `bolder` or 600 and up, and `font-style` of
  `italic` or `oblique`, on inline elements such as `span`. An element's
  own style overrides its tag, so the `<b style="font-weight: normal">`
  wrapper around text pasted from Google Docs no longer makes the whole
  paste bold. Stylesheets, classes and styles on block elements are not
  read; `!important` follows CSS.

### Fixed

- `web_fetch` no longer drops `focus`, `section` or `toc` silently when the
  response has no structure for them to act on: a plain-text, markdown or JSON
  response, a sitemap, or a reddit or package API card. The body now leads
  with a notice naming the skipped filters; for raw text it also gives the
  Content-Type and the body size and points at curl/wget, `must_contain` and
  `max_chars`. The result state carries `filters_skipped`, in batch results
  too. The tool descriptions and README say these filters apply to HTML and
  PDF only.
- Nested bold and italic render as valid markdown: `<em><strong>x</strong></em>`
  is `***x***` again, where a backslash on the bold marker left the text
  italic between literal asterisks. A tag nested in its own kind
  (`<em><em>`, `<strong><b>`) adds no second marker, which had turned
  italic into bold. Adjacent runs of one kind merge, so `<b>foo</b><b>bar</b>`
  is `**foobar**`, not four literal asterisks in a bold run. Whitespace at a
  tag's edge moves outside the markers, so `<strong>Note: </strong>text` is
  `**Note:** text`, not literal asterisks.
- A space between two inline elements is kept: `<strong>foo</strong>
  <em>bar</em>` and two links separated by a space no longer run their
  words together. Whitespace at a link's edge moves outside its brackets
  (`[Title](…) next`, not `[ Title ](…)next`), faithful reads keep the
  space at an inline element's edge, and no stray space is left on either
  side of a `<br>` (`a\nb`, not `a \n b`).
- `web_search`'s Google ghost lane works again on Google's 2026 desktop
  SERP: organic results are now wrapped in opaque `/goto?url=` redirects
  whose payload is not a URL, so every result was dropped and a
  challenge-free page came back as `blocked:captcha` with 0 hits. The lane
  reads the breadcrumb each result displays instead, refuses a breadcrumb
  Google shortened (`…`, `...`), and reports the hits (#393).

## [4.10.3] - 2026-10-30

### Added

- `web_fetch` accepts `faithful: true` (CLI `--faithful`) for reading an HTML
  article without dropping repeated paragraphs or short answers. It preserves
  selected body text in source order, skips adapter rewrites and generated
  summaries, and retains the existing pagination contract. `selector` and
  `section` can narrow the body; reducing projections are rejected (#389).

### Fixed

- Xvfb stderr is drained throughout its lifetime into a bounded diagnostic
  tail, so repeated xkbcomp warnings cannot fill its pipe and wedge the
  browser tier. Startup probes the X11 protocol without needing `xdpyinfo`.
  Stale recovery targets only the exact, same-user Xvfb display, escalates
  from TERM to KILL, and refuses to rebind while either socket is occupied.
  Wrapper scripts and neighboring display numbers are not matched (#391).
- A fetch URL that looks like an array encoded inside one string gets an
  actionable error: pass a real JSON array or one URL/handle. It is not
  silently coerced, including when the string contains valid JSON (#390).

### Changed

- Update boring/boring-sys to 5.3.0, libc to 0.2.191, tokio to 1.53.3, psl
  to 2.1.243 and rustls-native-certs to 0.8.5 (#384–388).
- Upgrade zstd to 0.14.3, zstd-safe to 8.2.0 and zstd-sys to 2.1.2, resolving
  RUSTSEC-2026-0391, RUSTSEC-2026-0398, RUSTSEC-2026-0403 and RUSTSEC-2026-0410.
- V5 remains in private redesign; v4 maintenance continues while it develops.

## [4.10.2] - 2026-10-22

### Added

- `doctor` and human/JSON `status` report the configured MCP response mode
  and its source (default, config file or environment). They explicitly note
  that recognized clients may still require compatibility folding (#375).

- The README's browser-backend section says DonSeTch can install CloakBrowser
  itself: with `browser.backend = "cloak"` and
  `browser.cloak_auto_download = true` it downloads the pinned release the
  first time the backend is needed and reuses it from the cache. It shows the
  two settings as TOML and as `DONSETCH_BROWSER__*` environment variables.

### Fixed

- CLI search prints reusable URLs instead of process-local S-handles that
  expired as soon as the command exited. MCP search keeps its session-local
  references. Fetch also accepts an optional `@` before a valid handle (#374).
- HTTP/3 removes HTTP/1 connection-specific request fields, including fields
  named by `Connection`, and normalizes field names to lowercase. Conforming
  HTTP/3 servers no longer reject requests carrying `connection: keep-alive`.
- The sponsor-output CLI test uses a refused loopback proxy and an explicitly
  missing browser, avoiding real browser launches and network delays that
  timed out the Windows nightly.
- Nightly heavy CI uses the version-insensitive dependency key, a separate
  `heavy` target-cache shape, SHA-pinned Cargo caching, and the bounded sweep
  and partial-save recovery used by ordinary CI (#379).
- Config help reports the actual `mcp.text_only = true` default and no longer
  claims the still-supported legacy environment variables were removed in v4.

- CloakBrowser could never be installed on Windows. The installer saves the
  downloaded release asset to a temporary file with no extension, then chose
  the unpacker from that file's extension, so the `windows-x64` zip always
  went to the tar reader and failed with `read tar entry: invalid gzip
  header` after the download and signature checks had passed. The format now
  comes from the asset name. Linux and macOS ship `.tar.gz` and were not
  affected.

### Security

- `zip` 2.4.2 to 9.0.5, clearing three advisories that are fixed only in 9.x
  (RUSTSEC-2026-0367 through 0369: SUID/SGID bits kept on extraction, and
  symlinks that escape the destination or carry permissions through, all in
  `ZipArchive::extract`). DonSeTch never called `extract`: the CloakBrowser
  installer and `build.rs` read entries themselves. The bump clears the
  `cargo-deny` gate, and the CloakBrowser extractor gains tests for
  traversal and symlink entries. The crate now asks for `deflate-flate2`,
  not `deflate`, so flate2 keeps its miniz_oxide backend build-wide (#373).
- The HTTP tier refuses TLS chains through the eight eMudhra intermediate CA
  keys published as compromised in October 2026
  (<https://emudhra.we-have-a-problem.com/>), whatever the trust store says.
  On Windows, the HTTP tier accepted them until now: Windows still trusts AAA
  Certificate Services, the root above the Sectigo cross-signs, and blocks
  the intermediates through revocation, which DonSeTch does not check. The
  match is on the public key, so both certificates of each key are covered.
  A refusal is reported as `tls.verify` with its own message and next action,
  never the advice to trust another CA bundle.
- `rustls-webpki` 0.103.16, `webpki-roots` and `webpki-root-certs` 1.0.10 for
  the same incident (RUSTSEC-2026-0381 through 0383): the rustls clients
  (login, `doctor`, BYOK search, downloads) reject paths through those keys,
  and the bundled roots drop emSign ECC Root CA - G3.
- The opt-in h3 lane (`[fetch] h3 = true`) verifies the server certificate:
  the same trust store and compromised-CA list as h1/h2, and a host name
  check. Until now a QUIC handshake accepted any certificate, so anyone able
  to intercept the UDP traffic to a host that advertised HTTP/3 could serve
  content in its name (GHSA-h25m-wq9j-hq58). A refused certificate drops the
  h3 route, and the fetch falls back to h1/h2, which verifies on its own.
  The h3 lane checks an IP-literal host as a DNS name, so a certificate that
  names the address only as an IP takes that fallback too. `routes.json`
  moves to version 2, which drops the learned h3 routes once, together with
  their saved sessions: those came from unverified handshakes, and resuming
  one skips verification. The default (`h3 = false`) was never affected.

### Changed

- Update sha2 to 0.11.1, zstd to 0.14.2, winresource to 0.1.34, psl to
  2.1.241 and serde_json to 1.0.154 (#368 through #372).

- The READMEs name the setting that restores the split MCP result for
  integrations reading both surfaces: the npm README now gives
  `[mcp] text_only = false` and `DONSETCH_MCP__TEXT_ONLY=false` instead of only
  pointing at the full README, and the full README no longer lists the legacy
  `DONSETCH_MCP_TEXT_ONLY=1`, which only sets the default and ignores `=0`
  (#375).

## [4.10.1] - 2026-10-14

### Added

- `donsetch status --json`: the same overview as one JSON document on stdout
  (version, update state, search mode, proxy count and skipped lines, cache
  bytes, browser, health, route memory, improve counters). The human view is a
  rendering of those fields, so the two cannot disagree, and unlike
  `doctor --json` (whose document follows the human report) this output is the
  whole of stdout, so `donsetch status --json | jq .version` works.
- `donsetch -V` as the short form of `--version` (lowercase `-v` already
  worked, the conventional uppercase form did not).
- A sponsor line in the human `donsetch proxy` output (the help text and the
  empty-pool state): one labelled, dim line naming Proxy-Seller, its URL and
  promo code, removable with `DONSETCH_NO_SPONSOR=1`. Hard lines: it is never
  a fake pool lane, and it never appears in `--json`, `proxy export`,
  `doctor`, `status`, or any MCP tool result or tool definition.

### Fixed

- The management commands ignored flags they did not recognize, while the
  clap-parsed agent tools refused them. `donsetch doctor --frobnicate` ran the
  whole health check and exited 0, a typo like `--depp` bought a silent shallow
  run, and `status --json`, `proxy list --json`, `keys list --json`,
  `adapters --json` and `version --json` all printed human output. Every
  management command now refuses an unknown flag with the offending argument,
  the nearest known one (`tip: a similar argument exists: '--deep'`), its usage
  line, and exit 1: the answer the tools already gave.
- `donsetch help <command>` printed a stale second copy of the command's help
  (the proxy copy knew nothing of `proxy fetch|crawl on|off`). Both routes now
  print the command's own text, and a test pins them byte-for-byte.
- `donsetch login` without a terminal launched a real browser and only then
  reported the closed stdin. It refuses before spawning anything now, names the
  non-interactive branches (`--list`, `--status`, `--logout`, `--import`), and
  exits 1.
- `donsetch help <unknown>` printed the command index and exited 0, so a typo
  read as success. Unknown commands and unknown subcommands are usage errors
  now (exit 1) and name the nearest match (`tip: a similar command exists:
  'fetch'`).
- `donsetch proxy <unknown>` printed the help and exited 0. It exits 1.
- `donsetch proxy export` on an empty pool printed nothing at all, which is
  indistinguishable from a failure. It explains itself on stderr and keeps
  stdout empty for piping.

### Changed

- The top-level help aligns the `screenshot` row with the other columns (the
  name column was sized for nine characters) and drops the doubled colon in its
  header line.
- The setting behind the sponsor line, `DONSETCH_NO_SPONSOR`, is reserved: it
  is a behaviour switch, not a config knob, so setting it no longer prints
  `ignoring DONSETCH_NO_SPONSOR: expected DONSETCH_<SECTION>__<KEY>`.

### Security

- `rustls` 0.23.45 to 0.23.46, clearing four advisories published against the
  version this crate pinned (RUSTSEC-2026-0346 through 0349: TLS secrets
  reachable through `Debug` impls, buffered application data sent after an ECH
  rejection, brotli certificate decompression allocating up to 1 GiB before
  authentication, and an unauthenticated ServerHello downgrading later
  connections). The advisory database's own fix is the patch bump.

## [4.10.0] - 2026-10-14

### Added

- A proxy guide in the README: one-command setup, every accepted URL form,
  bulk `add` / `import` / `export`, `proxy test` before saving, where the pool
  lives (`proxies.txt`, `[proxy] pool`, `DONSEEK_PROXIES`), a table of which
  tool uses the pool and which does not, and the environment-proxy conventions.

### Fixed

- `donsetch doctor` told every user who configured proxies with `donsetch
  proxy add` that the pool was empty ("pool empty ... direct-only egress"):
  the check counted only `[proxy] pool` / `DONSEEK_PROXIES`, never the
  `proxies.txt` the CLI writes, while `donsetch status` and the live lanes
  disagreed with it. It now counts the merged pool, names where each lane came
  from, warns when a `proxies.txt` line did not parse, and its
  all-lanes-benched warning can fire for a file-configured pool.
- A malformed proxy reference is reported as a proxy configuration error with
  its own next action (`proxy.config`) instead of a generic HTTP error, so
  `donsetch proxy add` prints `Invalid proxy URL: proxy configuration: bad port
  (expected 1-65535)` rather than `Invalid proxy URL: http: proxy: bad port`,
  and an agent branching on the error code gets the config fix it can make.

### Changed

- The README states crawl's real egress rule: each host's first request leaves
  on the direct lane, later requests spread across the pool lanes as their
  pacing allows, and a host that blocks or throttles direct moves off it. The
  previous "crawl rides the lanes by default" overstated it. Crawl's behavior
  is unchanged, and the rule is now pinned by a test beside the code.
- `config show --markdown` documents `[proxy] pool` as a list (`DONSEEK_PROXIES`
  stays comma-separated).

## [4.9.0] - 2026-10-14

### Added

- `web_crawl` / `crawl --map-limit` exposes the inventory output limit
  (default 120, maximum 50,000 URLs). Inventory provenance and incomplete
  discovery are reported explicitly; hitting a cap never claims completeness.
- Crawl page state includes focus omission and block counts. Dataset JSON
  Lines advance to `dataset_version:2` with per-row focus receipts.

### Fixed

- Explicit logins and cookie imports preserve opaque persistent session
  cookies, including Facebook's `c_user` and `xs` (#367), throughout storage,
  reload, browser replay and HTTP replay. Independent cookie paths survive;
  automatic harvest caps and stale daemon saves cannot erase explicit logins.
- Live daemons detect cookie replacements even when file size and timestamps
  match. Warm browsers replant updated logins before navigation; account DOM
  caches and old browser harvests cannot resurrect the previous session.
- IPv6 login targets retain their literal host through cookie replay and probe
  URL construction; unrelated hosts and paths stay isolated.
- Login probes no longer mistake a public home-page HTTP 200 for verified
  authentication. Stored names are shown without values; failed writes,
  unusable imports, capture failures and closed input report their actual
  outcomes. Login profile locking protects long sessions and precedes `--fresh`;
  CDP attaches only after Enter. Browser logs and profile permissions are private.
- Crawl character budgets honor small requested limits and remain enforced
  under concurrent workers. Short deadlines are no longer silently extended
  to five seconds; discovery, rendering and extraction share the same clock.
- Delta crawls retain full-source fingerprints across output pagination without
  storing a truncated passage as complete baseline text. Unchanged pages still
  expose descendants to discovery.
- Map discovery reads past the old 10,000-entry per-sitemap cut, discloses
  discovery guards and distinguishes a published inventory from observed
  seed-page links. Conventional fallback probes stop after finding a sitemap.
- Links survive loose text, headings and table cells when requested. Link/media
  projections share a neutral source fingerprint, preventing false change reports.
- Explicit HTTP-only fetch errors recommend an untried browser tier accurately.
  Known human-only CAPTCHA walls skip an unnecessary browser launch while
  managed challenges remain eligible for browser recovery. Exact-URL human
  refusals are remembered for five minutes, scoped to route and cookie identity;
  explicit tiers can recheck them and login/logout invalidates them.
- Crawl DNS failures retain their cause across the robots boundary; an unresolved
  name is permanent, while a temporary resolver failure remains retryable.
- Probe replies omit unrelated content-kind/language and unsolicited change
  commentary, retaining the match, access and completion signals.

## [4.8.1] - 2026-10-13

### Fixed

- Focus scoring no longer treats inherited heading breadcrumbs as evidence
  in every paragraph. Repeated subject terms yield to more specific query
  terms, and incidental weak matches no longer pull in unrelated sections.
  API identifiers also match prose headings (TaskGroup / task groups).
  Heading context and source order are preserved; repeated heading names
  resolve to their actual ancestors. Genuine misses and broad queries still
  return labeled full content.
- Focus can select individual table rows with their headers and complete
  cells, and unordered list items with their nested conditions. Omitted rows
  and items are counted, and a narrowed result does not claim the whole source
  is complete. Small enumerations stay intact; ordered procedures retain their
  numbering and steps.
- HTML data tables no longer discard everything after row 40 or cut cells at
  120 characters before focus, probes or pagination can read them. Output
  budgets and resumable offsets apply to the complete extracted table. Later
  rows also retain extra cells when earlier rows have fewer columns.
- A short successful focus result no longer labels a complete source page as
  a JavaScript shell or triggers unnecessary browser recovery. Shell detection
  uses the source extraction yield.
- `web_fetch` actions help now leads with the browser routing cost and tells
  agents to omit actions for static reads (#365). The tool description also
  distinguishes JavaScript rendering from page interaction. Actions remain
  optional; their schema bounds and runtime behavior are unchanged.

## [4.8.0] - 2026-10-13

### Added

- Local per-domain rules: a `[rules.url."<pattern>"]` table in
  `donsetch.toml` that can refuse a URL before any request or pin the
  fetch tier for a host. DonSeTch ships no rules. A `deny` rule refuses
  the URL on `web_fetch`, `web_crawl` and `web_screenshot`, redirect hops
  and adapter rewrites included, and serves no cached copy of it; the
  agent gets a structured `ok:false` result with code
  `policy.denied.<reason>` (`policy.denied.unspecified` without a
  `reason`), the rule's key, its `kind` (`walled` or `permanent`) as
  `errorKind`, and the operator's `message` verbatim as `next_action`. A
  crawl skips denied URLs without fetching them and lists them, grouped by
  rule with the rule's message, in a trailing "Excluded by the operator's
  local DonSeTch rules" section; a denied seed fails the crawl, and so does
  a seed that redirects into a denied host, with the refused hop as
  `landing_url`. A
  `tier` rule acts as if the call had passed that tier, and
  `tier_enforce = true` lets it win over an explicit per-call tier;
  `tier = "auto"` with `tier_enforce = true` makes a host ignore the tier
  an agent asks for, and a tier `"1"` pin also keeps `web_search`'s
  background browser solve off that host. Patterns match the host (with
  its subdomains, or exactly with a leading `.`) and optionally the
  scheme; an IPv4 rule also matches the address written as IPv4-mapped
  IPv6. A key with a port, path, query, `*`, a non-normal spelling, a
  `deny` without a message, or any other malformed rule fails the config
  load with a message naming the key and what to write instead. Rules
  never change search ranking: a denied search result is not prefetched
  and keeps its place, and a search engine or vertical a rule refuses is
  not counted as a failing engine. Rules are a guardrail, not a security
  boundary. See [docs/rules.md](docs/rules.md).
- `donsetch rules test <url>` explains, offline, what the rules do with
  one URL: every matching rule in precedence order, the winner, and the
  winner's fields with the config layer each came from. It says first
  when rules are off, and warns when a tier `"2"` rule covers a
  PDF-shaped URL.
- `--ignore-rules` on `donsetch fetch`, `crawl` and `screenshot` runs the
  command as if the rule table were empty. It is CLI only: an
  `ignore_rules` argument over MCP is an unknown-parameter error.
- `donsetch doctor` has a "Local rules" row with the rule count and the
  rules mode with its origin, and warns when the mode is `off` while a
  rule is enabled.
- `[rules]` knobs: `rules.mode` (`enforce` or `off`, env
  `DONSETCH_RULES__MODE`) and `rules.crawl_denied_urls_per_rule` (URLs
  listed per rule in a crawl's denied section, 0 to 200, default 20, env
  `DONSETCH_RULES__CRAWL_DENIED_URLS_PER_RULE`). Rules themselves come from
  the file only; any other `DONSETCH_RULES*` environment name fails the
  load.

### Changed

- A crawl whose seed failed with nothing else to fetch is now a
  structured error instead of a zero-page result. Its code is the one
  `web_fetch` gives the same failure (`content.notfound` with
  `read_status: "notfound"` and a `suggested_query` for a 404 or 410,
  `wall.*` for a wall, a challenge served as a 429 or 5xx included,
  `network.*` for a network failure, `network.ratelimit` for a plain
  429), or else `crawl.robots_disallow`,
  `crawl.robots_unreachable` or `crawl.seed_failed`. The error carries
  the seed's `status`, `verdict`, `error` and robots evidence, and
  `landing_url` when the seed redirected. A seed robots.txt disallows
  gets the `respect_robots=false` bypass hint; an unreachable robots.txt
  gets none, since it is read as disallow-all on purpose. A crawl the
  deadline cut short, and a resumed crawl, keep their zero-page result.
- A `web_fetch` batch where every URL failed now carries the `code` and
  `errorKind` its URLs agree on, instead of a code guessed from the joined
  error texts and a kind of `transient` unless all were `permanent`. For
  example three bot-walled URLs now read `wall.blocked` rather than
  `content.extract`, and `errorKind` `walled`, the kind behind exit code
  3, rather than `transient`, the kind behind exit code 2. Mixed codes
  keep the old derivation, mixed kinds stay `transient`.
- A crawl skip reason for a redirect to a non-http(s) scheme drops a
  doubled prefix: `invalid redirect target: blocked redirect to
  non-http(s) scheme: mailto` instead of `invalid redirect target: http:
  blocked redirect to non-http(s) scheme: mailto`.

### Fixed

- `web_crawl` map mode no longer renders a seed that robots.txt
  disallows. A map whose static inventory was thin made one browser read
  of the seed even when robots were respected and the seed's own
  robots.txt refused it.
- `web_crawl` map mode no longer builds a map from the links of a seed
  page that the browser read as a 404 or a wall. The rendered read of the
  seed now counts only when the browser read it as content (complete or
  still settling) with a 2xx or unknown status, as the static harvest
  already required; a dead seed's site header and footer links used to
  come back as a complete map. Such a seed now gets the failed-seed error.

- A diagnostic whose write fails no longer kills the process. Rust's
  stderr printing macros panic on a failed write and the shipped
  profile is `panic = "abort"`, so an MCP client that closed its
  stderr read end aborted the daemon with SIGABRT mid-session; the
  ghost tier's Xvfb install hint was the line that hit it in the
  field report (issue #364). Every diagnostic in the daemon and the
  CLI now goes through one fallible writer that drops a failed
  write, and a package lint (`clippy::print_stderr`) fails the gate
  on a raw stderr print so the class cannot come back. The text, the
  order and every diagnostic on a healthy stderr are unchanged. A CLI
  command other than `mcp` still restores SIGPIPE's default
  disposition, so a pipeline that closes its pipe still ends the
  process with exit 141 the way `rg` and `curl` do: that is the shell
  convention, not a panic.

## [4.7.4] - 2026-10-10

### Added

- `DONSETCH_BINARY=/path/to/donsetch` overrides binary resolution for
  the npm wrapper and the pi extension on every platform.
- The npm package ships its installer test suite (21 cases: resolution
  order, unwritable targets, atomic landing, wrapper passthrough). CI
  runs it on every push; `just npm-test` runs it locally.

### Fixed

- A system-wide npm install under a root-owned prefix (for example
  `/usr/local/lib/node_modules`) no longer kills the run when its own
  copy of the binary cannot be installed. The wrapper, the pi extension
  and the postinstall now fall back to an existing `donsetch` on
  `PATH`, in `$CARGO_HOME/bin` or in `~/.cargo/bin` instead of dying
  with `EACCES` while a working binary sits on the same machine (issue
  #361). Resolution order: `DONSETCH_BINARY`, the package copy, the
  installer, then an existing binary; a run that lands on the fallback
  says which binary it is using on stderr.
- An unwritable package directory is detected before any download: the
  failure names the directory and every way out (user-writable npm
  prefix, `DONSETCH_BINARY`, building from source) instead of dying
  after pulling the full tarball. A postinstall that cannot install
  acknowledges an existing binary and exits 0, so `npm install -g` no
  longer fails on a machine that already works.
- The installer lands extracted files with atomic renames under
  per-run temp names, so two first runs racing (two MCP clients
  starting together) can only ever expose a complete binary. Installer
  progress and notices now go to stderr, keeping an MCP stdio
  session's stdout clean.
- `donsetch -u` hitting a permission failure inside an npm-managed
  directory now points at npm (`npm install -g donsetch@latest`)
  instead of suggesting `sudo`.

## [4.7.3] - 2026-10-09

### Fixed

- Fetches whose response body cannot finish inside 30 seconds no longer
  fail mid-transfer. The whole exchange used to be bounded by one
  30-second wall clock (headers plus body), so `donsetch -u` died with
  "Download failed: timeout" on any link that could not pull a 7 to 22MB
  release asset that fast; measured on a link serving about 100KB/s, the
  transfer was killed at exactly +30s while bytes were still arriving
  steadily, on the attempt and on its retry. The body is now bounded by
  progress: a read with no bytes for 30 seconds times out, while a
  transfer that keeps moving may take as long as the link needs. Request
  writes and the response header phase keep their 30-second bounds, and
  h2 frame reads stall out on the same 30 seconds, so a dead or silent
  peer still fails fast.

## [4.7.2] - 2026-10-09

### Fixed

- A dead X display can no longer leave the browser tier broken until a
  restart. The pooled display is re-verified before every launch and a
  display that died mid-session gets replaced; a launch that still
  cannot open its window system ("Missing X server or $DISPLAY")
  retries once in headless mode. Tier-2 escalation and screenshots
  survive an Xvfb crash instead of failing every call in under 90 ms.
- Crawl map mode renders a thin static inventory once and merges the
  rendered links through the same scope, robots and dedup filters:
  JS-built navigation (mdBook-style sidebars, SPA menus) no longer
  reads as a five-URL site. Render failure or absence keeps the static
  map. Same-host plain-http entries under an https seed normalize to
  the seed's scheme, and their https twins collapse.
- Fetching with the removed `archive` argument now says so, "archive
  was removed: web_fetch returns live page content only", instead of a
  generic unknown-parameter error.

## [4.7.1] - 2026-10-09

### Changed

- Removed Wayback/archive recovery and the `archive` argument from fetch.
  Dead pages return their live failure without an archive lookup. This was
  dropped because it was slow, degraded fetch speed in practice, and
  generally proved annoying to handle during testing; it was rarely used,
  so there was little value in keeping it. Old calls supplying `archive`
  receive an explicit invalid-argument result.
- Every MCP client now gets source evidence and compact state together in
  `content`, with leading `[meta]` JSON. This covers OpenCode's generic `cli`
  handshake and unknown bridges that previously selected metadata alone.
  Integrations consuming both surfaces can opt into the split shape with
  `mcp.text_only=false`; known client compatibility remains enabled.
- Shortened tool descriptions and measured all four definitions: 2,369
  `o200k_base` tokens in compact `tools/list` JSON, versus 2,657 in 4.7.0.

- Updated config, libc and the public suffix list; includes the reviewed
  Tokio patch for Windows child-process cleanup and runtime fixes.

### Fixed

- Native smoke CI budgets include cold compilation and linking, while
  preserving nextest's per-test timeout. Intel macOS cold builds no longer
  have to fit compilation and test execution into the previous 30-minute cap.
- Malformed CLI `--actions` JSON is rejected during argument parsing before
  any fetch starts, rather than silently running without the requested steps.
- Missing-page search hints use readable path words with a site restriction,
  instead of returning the original URL. Credentials, query parameters,
  fragments and opaque encoded path segments are excluded; hints with no
  useful topic are omitted.
- HTTP 410 is terminal missing content, including when its body resembles
  a challenge page, rather than a wall that invites browser recovery.
- A rejected conditional 304 gets one unconditional GET on the same route.
  Validator checks remain strict; a second unsolicited 304 still fails
  instead of serving an unauthorized cached body.
- Browser startup timeouts and missing DevTools endpoints are classified
  as browser failures with transient retry/diagnostic advice, rather than
  permanent request errors or network failures.
- Search health counts distinct backends instead of repeated top-up
  attempts. A successful or cached attempt keeps that backend available;
  markdown and metadata use the same count, while diagnostics retain the
  full attempt history.
- Shared MCP argument validation rejects wrong types, unknown names and
  oversized capped lists before tool work, instead of silently substituting
  defaults. Schemas explicitly reject unknown properties.

## [4.7.0] - 2026-10-09

### Changed

- Tool failures are returned, never raised: every classified failure is a
  normal result whose envelope carries `ok:false` together with its stable
  `code`, `errorKind` and `next_action`, and the MCP `isError` flag stays
  false, so clients that raise on it no longer turn failures into
  exceptions an agent has to regex. Branch on `ok`/`code`; the envelope
  contract is stated in the session instructions and every tool
  description.

- `web_fetch` `focus` guidance now carries the behavior it always had:
  a response saving less than 20% (or matching nothing) is labeled and
  falls back to the full page, and `toc` + `section` is named as the
  guaranteed reducer. No behavior change.

### Fixed

- A JSON data endpoint is terminal at the HTTP tier: a `.json` URL or a
  JSON response is fetched over plain HTTP at every tier, never routed
  into a browser pass, and a refusal on one no longer marks the whole
  domain walled (which used to poison the route for the human-facing
  pages too). Live reddit `.json` on tier=auto went from 23.9s (20.5s of
  it a browser pass after the session retry had already returned the
  payload) to 4.0s; on tier=2 from a 20.5s deadline error to 3.9s. HTML
  pages and tier-1 JSON fetches measure unchanged.

- The decoy-equivalence (anti-cloak) probe skips JSON endpoints and PDF
  responses: the comparison needs a browser-readable document, and a
  data payload is not one.

- Error codes stay honest when an error message quotes a URL: the text
  classifier no longer reads the URL's own port, path, or query as the
  failure signal (a Cloudflare wall on port 42945 classified as
  `network.ratelimit`), and a bare `429` now needs a standalone number,
  so a port or a duration cannot masquerade as an HTTP status.

- A browser pass that hits its deadline before usable content now says
  exactly that, with deadline/tier advice, instead of telling the agent to
  check the network for a fault that is not there.

- The `shot` skip receipt names its real cause: a learned solve-cooldown
  refusal, a deadline hit, a browser-pass failure, or a capture that was
  never needed, instead of one ambiguous string for all of them.

- A domain cookie (a `Domain=` cookie, such as reddit's `loid`) keeps
  its scope across the tier-1 vault round trip: the snapshot re-exports
  the leading dot, so a replayed jar still sends the session to `www.`
  hosts on its first request. Before this, re-import demoted every
  domain cookie to one exact host, and every warm reddit fetch after a
  state relink re-ran the legacy-host session hop plus a refused first
  attempt. Warm `/r/rust` p50 went from 2822ms to 1192ms (n=10
  interleaved A/B; cold unchanged at ~3.1s, where one hop is the
  session establishment).

- The reddit session hop is skipped when the jar already carries a
  live session: one redundant request is dropped per warm fetch, and a
  refusal still runs the one-shot session recovery, so a stale session
  self-heals on its own.

- Crawl `mode:"map"` no longer reads as an empty site when the origin
  has no sitemap: the seed page, already fetched for identity, now
  supplies the URL inventory, so map and full agree on what a seed
  exposes, at zero added requests and no page fetches. `nodejs.org/api`
  went from `discovered:0` with guidance blaming the seed to a 72-URL
  inventory with stop `InventoryComplete`; sitemap-backed maps (MDN:
  120 URLs) are unchanged.

- Crawl `mode:"map"` inventories are relevance-ranked against the seed
  (or the caller's `focus` when set) with the same scoring the crawl
  frontier uses, IDF over the site's own inventory included, and the
  `map_cap` cut now keeps from the ranked list: a topic seed pulls its
  own neighborhood to the front instead of handing the agent a pure
  recency dump to hand-filter. MDN's WebGPU seed now leads with
  `WebGPU_API` before the generic API pages; a section-root seed
  (`/api/`) ranks flat and keeps the previous order. Ranking reorders
  only, it never filters: the same inventory, capped as before.

- `since_last` change checks work on adapter pages now: Wikipedia
  infobox reads (and every other adapter) used to record no change
  fingerprint, so a re-check silently returned the full page with no
  verdict and no signal. Adapter reads that still carry no fingerprint
  say so in the result now (`changed:"no_baseline"` plus a notice on a
  `since_last` check), and a first-seen URL is labeled "no prior
  snapshot" instead of "new since last fetch (0s ago)". Successful
  fetches carry `structuredContent.changed` on every read.

- URL batches respect their `budget_tokens` share: member headers,
  separators, error text and the per-member "budget-sliced" marker are
  all charged to the budget, and the marker is reserved inside each
  member's own slice, so the composed batch stays within it. A 3-URL
  live batch at 800 tokens measured 111.6% of budget before and 83.4%
  after; the old shape left all of that uncounted (about 9% over on
  real batches).

- A crawl seeded on a topic page now reads that page's own links before
  the sitemap's recency flood: with no `focus` set, links discovered on
  the seed page outrank the sitemap entries in the frontier, and a URL
  the sitemap already queued is raised to that priority instead of
  being deduped away at its old score. MDN's WebGPU seed fetched 1 of
  its first 8 pages on topic before, and 5 after: the fetched set now
  follows the seed page's own references (the rest of it is the
  related-APIs block the page itself carries). Explicit `focus` crawls
  are unchanged.

- A fetch whose `shot` destination is invalid is refused when the call
  is parsed, before any network or browser work: the rejection used to
  arrive only if and when a capture was attempted, after the fetch had
  already spent its work (the audit's case: 42.1s of Cloudflare render
  before the refusal). The refusal names the allowed screenshots root
  and the relative-name rule in `next_action`, and the `shot` help
  carries the same contract.

- `web_screenshot` gains `deadline_ms` (500-600000 ms, default 60000)
  with the same clamp and default as `web_fetch`: the budget used to be
  a fixed 60s the caller could not change, and an ignored `deadline_ms`
  on a never-settling page ran to the internal ~20s cap (measured
  21.1s for a 4s budget). Expiry now lands at the caller's wall as
  `deadline.hit` (measured 4.0s for 4s): the outer wrapper carries a
  dedicated envelope naming the budget (next_action: raise deadline_ms
  or wait_ms, or capture the viewport instead of the full page), and
  the render pass's own remaining-budget cap reports the same code when
  it wins the race. The tool text now states the return shape (inline
  image block plus `structuredContent` path/bytes), the server-local
  screenshots root, and the full-page size (multi-MB).

- Tool-definition honesty sweep: search `intent` now describes the
  keyless fan-out and the single-provider reality under BYOK (no
  phantom extra engines); read-budget presets and `max_chars` state
  their unit (extracted-markdown bytes, about 4 per token;
  `budget_tokens` for tokens); `next_offset` is named as a
  source-document offset to pass back verbatim; `section` accepts the
  `sN` ids a `toc` outline prints (verified live, it always did);
  `thin` is listed as an output field; and the README carries observed
  wall times (HTTP 0.3-2s, browser 17-31s, captcha give-up 41-42s
  worst, dead URLs about 10s), the cache/freshness distinction (fast
  is not fresh), and a worked reading ladder (toc ~170 tokens,
  section ~840, must_contain ~70).

## [4.6.0] - 2026-10-08

### Fixed

- A faulted or unwritable cache directory no longer takes the process
  down while the state write lock is acquired: lock creation is best
  effort like the lock itself, so the save reports its own persist
  error and the process continues.

- The daily unlock-attempt counter no longer fails parallel walled
  fetches on a slow disk: the exclusive lock covers only the counter's
  read-modify-write and is released before the durability flush, and a
  held lock is waited out (platform contention codes included) instead
  of being reported as a broken counter.

- Warm revalidation of sites that ship Last-Modified without an ETag
  (example.com behind Cloudflare) no longer fails: a 304 that supplies
  an ETag the stored response never had updates the stored metadata
  (RFC 9111) instead of erroring, and once stored the ETag drives the
  usual mismatch checks.

- A small scripted page shell keeps its hydration window: the
  browser-settle dead-DOM early exit no longer fires before the same
  floor the settle gate honors, so a shell that hydrates at ~2.5s is no
  longer killed 0.14s before its own script runs and read back as
  incomplete.

- Crawl pages present the same language identity as web_fetch and the
  ghost for the same host: a host with a persona speaks the persona's
  Accept-Language on crawl requests too, instead of falling back to the
  TLD/script heuristic while the fetch tool speaks the persona.

- The daemon's background helpers are owned: the route-memory prober and
  the search pre-solve are cancelled and joined on shutdown (and aborted
  on drop), like the startup proxy probes already were, so a retired
  daemon leaves no task working on its behalf.

- Accepted client hints are honored the way Chrome does: an origin that
  opts in with Accept-CH receives the accepted high-entropy hints on its
  later requests (full-version-list coherent with the same request's
  sec-ch-ua, plus arch, bitness and model), a Critical-CH response
  triggers exactly one replay carrying the hint, and the acceptance is
  session-scoped per origin, never persisted and never sent to an
  insecure or different origin.

- The HTTP/2 client enforces the server preface: the first server frame must
  be SETTINGS, and anything else is refused with GOAWAY(PROTOCOL_ERROR)
  instead of being served as if the protocol had started correctly.

- An HTTP/2 response abandoned at the wait ceiling is cancelled, not
  silently dropped: the client sends RST_STREAM(CANCEL) on the stalled
  stream before discarding the connection, so a stalled peer stops working
  on a response nobody will read.

- The browser runs in the persona's timezone: the zone rides the ghost wire
  (a re-mint with a different zone relaunches the browser), is sanitized
  before it can reach the process environment, and starts Chromium with TZ
  set, so pages report the persona's zone instead of the host machine's.

- Redirect hops keep the browser's Fetch Metadata identity: a link-initiated
  fetch classifies `sec-fetch-site` across the whole chain (worst relationship
  wins, so `same-site` appears where Chrome sends it), sends the redirecting
  URL as referer on later hops (origin-only when the policy trims it), and a
  fetch with no referer still keeps `none` and no referer through redirects.

- An HTTP/2 GOAWAY no longer aborts a response mid-flight: the client reads
  the frame's last-stream-id, lets the in-flight stream at or below it
  finish (the graceful-shutdown handshake real servers send), refuses new
  streams on the draining connection, and keeps it out of the pool.

- Cookies without a Path attribute stay inside the request directory: the jar
  derives the RFC 6265 default-path from the request URI, so a cookie set at
  /app/login no longer rides every path of the domain, and an empty or
  relative Path attribute falls back to that same default instead of
  widening the cookie to the whole domain.

- A browser launched after a logout no longer surfaces the dead session: the
  shared profile's cookies for logged-out domains are expired at launch,
  before the session vault is replanted, so a stale cookie cannot ride into a
  fresh browser. The purge keys on each cookie's own domain, so live sessions
  are untouched.

- The tier-2 browser harvest honors logouts that land mid-call: cookies for a
  domain cleared at or after the browser's launch are filtered before they
  reach the jar, the learned route, or the vault, so a pooled browser that
  predates a logout can no longer re-vault the dead session.

- The startup proxy preflight obeys one global batch budget: a pool of stalled
  lanes no longer costs up to 6s per lane of startup, a budget-cut partial
  batch publishes nothing, and doctor --deep treats an all-failed probe batch
  as inconclusive: failed probes are not benched, and prior dead/auth bans are
  never cleared by a probe.

- A 304 response counts as lane health only after it validates: an unsolicited
  or mismatched 304 no longer marks the lane healthy before its rejection,
  while a validated revalidation still does.

- The crawl adapter attributes transport errors with the same typed classifier
  as fetch, instead of text matching: an unresolvable origin, an origin-side or
  interception certificate failure, a URL-level policy refusal, and an
  unclassified protocol error no longer bench a healthy proxy lane, and
  origin-side signals become pair probation with host rotation. Only genuine
  lane-level failures bench.

- Crawl redirects are decided before the network: each redirect hop of a
  queued page is checked for same-host scope and robots permission before the
  target is dialed, so an excluded or disallowed target is never requested;
  the hop records an honest skip instead, and a refusal is neutral for lane
  health (a policy decision, not a lane fault).

- The cookie vault reconciles writers transactionally: snapshot saves, cookie
  harvests and logouts serialize on one advisory lock with per-process
  temporary files, and cached renders carry capture and logout generations, so
  a render captured after a harvest survives the next save while a logged-out
  domain's cached documents stay deleted even when a live daemon still holds
  them.

- Logout now reaches every store that held the session: vault-backed cookie
  imports register their domains with the browser jar so a jar rebuild really
  clears them, and a browser reaped after a logout no longer re-vaults the
  dead session it still held (cookies for a domain cleared at or after the
  browser's launch are filtered from the reap harvest).

- Successful HTTP responses across the 2xx range update fetch and crawl lane
  health. Crawl content still requires a usable page before clearing penalties;
  a successful status on a login wall does not qualify.

- Startup proxy probes preserve the selected lane while their shared echo is
  unavailable. Failed probes retain existing health bans; verified authentication
  failures still bench their own lane without retrying unchanged credentials.
  Daemon shutdown cancels pending preflight.

- Screenshots report the captured document's final URL and native response receipt.
  Captures reject main-document changes during rendering and retain one selected
  route, persona and original tool deadline through safety checks and browser work.

- Crawl browser recovery retains the actual HTTP route. Search's browser lane
  follows search pool policy independently of fetch's pool opt-in. Browser hooks
  retain the caller deadline and partition render reuse by route and persona wire.
  Missing crawl lanes fail closed; updating a cached render preserves other pages.
  Buffered seed responses retain their governor assignment for health feedback.
  Short crawl budgets can recover browser content within the original deadline.
  Browser redirects retain their own URL/status and pass crawl scope and robots
  checks before extraction, history updates or link discovery.
  Child links use the final document as their parent; visited aliases are removed
  from the frontier so redirects and canonical links do not queue duplicate reads.

- Background pre-solve retains its selected browser route for cookie replay,
  even when a concurrent rate limit rotates the next independent request.
  Replay also uses the selected persona language. Chromium receives its native
  Accept-Language preference and Linux child locale. Persona HTTP preferences
  match the native language expansion and remain stable across destinations.
  Nondefault ports retain host-based wall history and persona lookup; invalid
  URLs are rejected before background pre-solve starts.

- Cookie-vault persistence reports directory, open, write and rename failures
  while retaining in-memory learning. A failed write preserves the prior file.

- Persisted learning counters saturate instead of overflowing. Future-dated
  solve and render records are not fresh; invalid route timestamps allow a
  recheck and do not create permanent cooldowns or recent failure evidence.

- Anti-cloak compares a previously walled site's HTTP content before clearing
  its wall history. Inconclusive comparisons retain that history; successful
  browser recovery avoids a duplicate comparison, and tier 1 stays HTTP-only.

- Fetch selects its route once before adapter and archive recovery. Related
  fallbacks, browser actions and replay retain that route and the original
  deadline; selected pool lanes retain their health feedback without a new pick.

- Fetch browser recovery and HTTP replay retain the selected route. Protocol
  proxy settings and per-target bypasses are captured for the request;
  unauthenticated proxies use Chromium's proxy setting, and failed required
  proxies no longer trigger a direct retry. Shadow assets retain the page route.
  Browser slots distinguish route credentials, and successful relay connections
  clear prior failure strikes while their tunnels remain active.
- Search prewarm handoff preserves its actual document status, URL and route,
  and serves only compatible route contexts. Proxy bypass matching normalizes
  domain case, trailing dots and equivalent IP literals.
- Invalid selected proxy settings return an error instead of silently dialing
  direct. Proxy endpoints reject empty or malformed hosts and zero ports;
  supported proxy schemes are case-insensitive.
- Browser proxy relays bound their owned tunnels, close active connections on
  retirement, and reject invalid SOCKS negotiation and target encodings.
  An authenticated relay bind failure stops launch with an error.
- Persona HTTP fetches use the shared revalidation cache with their actual
  language and request identity. Bodyless HTTP/1 304 and 204 responses finish
  at the headers, and cookie-warm retries reject unsolicited 304 responses.
- Automatic fetch and crawl can observe an unbranded HTML 403 in the browser.
  Explicit HTTP-only fetches, API permission errors, login pages, genuine rate
  limits and ordinary server outages keep their terminal behavior.
- Browser jobs reserve idle slots after FIFO capacity admission, allowing
  waiting jobs to use a released browser rather than queue behind a busy
  same-host session. Fetch diagnostics report queue time and browser reuse.
- Human CAPTCHA widgets late in large challenge documents are detected without
  the former 30 KB limit. Browser results distinguish human-only walls from
  managed challenges, preserving bounded warm recovery for the latter.
- Cancelled browser jobs and dead DevTools connections retire their owned
  browser. Request interception uses bounded queues and validation workers.
- Browser documents carry their own committed URL and HTTP status through
  rendering and actions. Empty unresolved shells report incomplete content.
  Failed HTTP replay cannot replace a valid browser document's status.
- Headless and virtual-display windows stay normal so native mouse events and
  screenshots receive compositor acknowledgements promptly.
- Browser teardown no longer scans and kills processes whose arguments contain
  crashpad. That scan could kill another pool slot’s renderers, GPU and zygotes.
  Native crash handlers follow their own browser connection lifetime.
- Browser launch owns stderr readers and request guards before setup completes,
  drains bounded stderr continuously, and reports DevTools transport and browser
  exit diagnostics. A stale DOM root is reacquired once during a read.
- Linux Chromium uses ANGLE's EGL backend with native GPU support enabled,
  replacing the nonworking legacy SwiftShader flags. WebGL availability still
  depends on the installed browser and driver.
- HTTP/2 validates frame sizes, continuation ordering, padding and response
  lengths, handles informational headers and trailers, and counts padded bytes
  toward flow control. Request compression reuses its dynamic table, honors
  peer table limits, keeps credentials never-indexed and fragments large fields.
- TLS collects post-handshake session tickets for reconnects, bounds their
  retention, checks expiry and consumes tickets before sending. Tickets stay
  scoped to the connector, origin port and proxy identity. Changed proxy
  credentials open a new tunnel; plaintext URLs cannot reuse a TLS H2 socket.

- Read-only browser navigation can replace one dead or timed-out browser under
  its original deadline, retaining viewport, locale and direct-routing settings. Fetch,
  pre-action reads, search, crawl and screenshot share this recovery; actions
  are never replayed. CDP failures report browser transport or timeout codes.
- Human verification help articles with an active CAPTCHA remain terminal walls.
  Browser startup failures retain diagnostic context, and failed or interrupted
  action scripts explicitly warn against replaying possible side effects.
- HTTP revalidation cache entries follow the selected proxy identity and exact request
  headers, including sent cookies and referrer. Login, logout and route changes
  cannot reuse another context's body. Invalid or wildcard Vary fields evict
  the old entry; validation headers do not prevent a new response from warming
  its original request context.
- HTTP 304 responses validate their request's immutable body snapshot and update
  cache metadata without overwriting a concurrent newer response or resurrecting
  deleted content. Cache freshness accounts for Date, Age and response time;
  conflicting directives require validation, and uncacheable policies evict old
  entries. Stored headers are bounded and exclude connection-specific fields.
- Short fetch deadlines retain time for browser work; returning the result
  reserves a bounded share of the remaining budget instead of consuming every
  deadline of two seconds or less before navigation starts.

## [4.5.7] - 2026-10-07

### Fixed

- Reddit tier-one retrieval overlaps JSON and session requests while retaining
  public HTML/session recovery. Reddit recovery retries recheck HTTP when a saved
  wall profile would skip it; other hosts retain browser cooldowns, and explicit
  browser requests keep their route.
  Stack Overflow public question URLs gain an API path for question, answers,
  comments and selected sections, with website
  fallback on unavailable items, service errors or backoff. API replies preserve
  website wall history; successful API reads remain available during cooldown
  without rendering incomparable API JSON. Known cooldowns return wall codes.
  Explicit browser tier and actions retain the caller’s website URL.
- CSS selectors fail closed across HTML, JSON, PDF and adapters. Invalid
  selectors fail before a request. Original URLs are checked before adapter
  rewriting, including credentials and private-network destinations.
- Login, human CAPTCHA and soft-404 pages cannot become content through browser
  timeout or extraction rescue. DOM headings and late SPA login forms are
  inspected; public tutorials with example forms remain readable. Automatic
  challenges retain their recovery paths.
- Figma extraction ignores inactive error templates, asset names and bootstrap
  data. Recovered script prose respects focus, section and probe controls.
  Wikipedia keeps real attribution, infobox spacing and preformatted code.
  Low-savings focus preserves the original lead and order. Pagination advances
  by exact UTF-8 byte offsets without losing text at paragraph boundaries.
- Parallel crawl workers reserve page and aggregate budgets atomically, wait
  for in-flight discovery and requeue withheld pages for resume. Resume tokens
  work without a repeated seed. Map mode returns an explicit URL inventory.
  Source subsets retain reason/count metadata and cannot claim full completion
  or overwrite full-content history.
- Screenshot requests return a receipt on success, skip and failure. Saved PNGs
  use private atomic files and match the inline image. Native mixed URL batches
  retain successful siblings. Boxed MCP dispatch/fetch futures prevent the live
  stack overflow found with large requests.
- Search warns about weak query evidence across live, cached and provider paths
  without discarding results. Results disclose source type, video labels and
  requested/returned counts. Browser recovery overlaps HTTP retries; semantic
  deadlines preserve retrieved lexical evidence.
- HTTP/2 pools expire idle connections without shortening fresh-response
  budgets. Archive indexes run concurrently and accept the first real capture;
  an unreachable index cannot prove no snapshots exist. Archive reads validate
  caller URLs and selectors before lookup, preserve read controls and disclose
  pagination and probe state. OCR image downloads
  overlap, inference stays ordered, bitmap channels and decode limits are
  checked, and elapsed telemetry includes OCR work.
- Warm builds refresh Git provenance across branch commits, detached HEAD,
  packed refs and linked worktrees. Local payload checks isolate cache and
  configuration state instead of modifying the operator's cache.

### Changed

- `web_fetch` rides your own IP by default: pool use is opt-in
  (`proxy.fetch_rotate` defaults false). The README's proxy section has
  always said fetch dials direct by default, but v4.0.0 wired pool
  rotation into the fetch client: with a pool configured, the
  fetch-adjacent paths (the ghost's post-solve retry, link following,
  image and archive lookups, probes) left via shared exit IPs by
  default from then on, while the main navigation was exempt only
  because its persona lane never consulted the pool. Off is the default
  now, and the opt-in covers every fetch path uniformly, the main
  navigation included: `donsetch proxy fetch on` (also
  `proxy.fetch_rotate = true` in donsetch.toml, or
  `DONSETCH_FETCH_ROTATE=1`). The ghost rides the pool only when fetch
  does.
- Crawl keeps the pool by default and gained a one-command opt-out:
  `donsetch proxy crawl off` (`proxy.crawl_rotate = false`,
  `DONSETCH_NO_CRAWL_ROTATE=1`) leaves every crawl request on your IP.
  Search is unchanged: the pool is its rate-limit solver.

### Added

- `donsetch proxy fetch on|off` and `donsetch proxy crawl on|off`: flip
  one pool-use knob; the setting is written to the TOML file layer
  (`~/.config/donsetch/donsetch.toml`, or `DONSETCH_CONFIG` when set),
  leaving every other line and comment in the file untouched.

## [4.5.1] - 2026-10-06

### Fixed

- Two ways the supervisor's replay lost track of a request. A
  response longer than the 1 MiB replay window (a screenshot's
  inline image, a long crawl) never retired the request it answered,
  so every later crash of the daemon ran that request again and the
  client got a second response; the supervisor now keeps the head of
  an oversized response line, where the id is. And a request whose
  replay into a fresh daemon failed because that daemon died before
  reading it was dropped on the next idle poll, leaving the client
  waiting for ever; it is held for the daemon after. (mnaza, #350)
- The crawl frontier had no ceiling, and everything in it was copied
  into every tool response and the resume token: one index page with
  100 000 in-scope links put 100 000 entries in the queue, about 6 MB
  of URLs into each `_meta` block and the same again into the token
  file. The queue keeps its best 10 000 by score and counts the rest
  as filtered out; the response's `queued` is a 100-entry preview
  beside a `queued_total`. (mnaza, #349)
- robots.txt now follows RFC 9309 for both failure cases: a 4xx
  ("unavailable") still allows, while a 5xx or a transport failure
  ("unreachable") is read as complete disallow instead of failing
  open, per origin. The mapping lives in one helper shared by
  discovery, the per-origin cache and the seed preflight.
  `respect_robots=false` remains the explicit bypass. (#351, reported
  by mnaza)

## [4.5.0] - 2026-10-06

### Added

- Fetch output presets: `mode=scan` (800 chars), `read` (4000), and
  `deep` (16000). Explicit `max_chars` wins; the default stays 16000.
- Agent state distinguishes content, partial reads, probes and failures.
  Reddit server-rendered subsets expose partiality and known item counts.
  Search exposes its provider and degraded retrieval instead of allowing
  an empty result set to imply that no sources exist.
- Doctor groups runtime/browser, network/search and configuration/state
  checks, puts problems first, wraps long details and names safe repairs.
  The default check launches and self-tests the actual browser. Multiple
  executable installations are reported; MCP setup uses the running binary's
  absolute path, and startup logs identify its version and path.

### Fixed

- Block/login pages cannot become successful content through probe, outline,
  section, focus, pagination or browser text fallback. Wall headings remain
  detectable inside nested tags even when the document title is generic.
  Short troubleshooting articles quoting wall prompts and captcha-enabled
  contact forms stay readable. Final pagination slices preserve full history.
- Crawl resolves the initial seed before deriving host/path scope, reuses
  its response and reports the requested/resolved seed. Sitemap XML is a
  URL inventory rather than a JavaScript shell. Map results expose URLs as
  model state; empty or failed crawls no longer claim completion or invent
  a seed 404. Discovery, fetching and rendering share the crawl deadline.
  Sitemap cycles are deduplicated, invalid requests preserve resume tokens,
  and seed preflight respects the governor lane.
- Stitched articles obey output budgets and offsets, detect pagination
  cycles, and reject redirected parts on other hosts. Collection is bounded
  to six parts and 1 MiB; continuation distinguishes collected text from an
  unfinished source part. Browser stitching uses its actual rendered DOM.
- Lexical focus avoids cross-encoder work on matching documents. Semantic
  rescue is limited to small documents with an already cached model.
  A low-savings result returns full content with a notice. Outlines obey
  output limits, continuation never skips paragraph tails, and adapter
  token estimates measure the returned slice.
- Filtered or truncated reads cannot replace full page-history snapshots.
  Matching partial reads preserve a valid full snapshot; changed partial
  reads discard the invalid baseline instead of fabricating a rewrite diff.
- Browser retries are isolated between concurrent and cancelled calls.
  Direct retries actually bypass configured/environment proxies and pooled
  proxy browsers; direct clearance is not learned as proxy-bound state.
  Concurrent browser slots own distinct temporary profiles, preventing
  Chromium launch collisions and cleanup of another live slot.
  Precise navigation/network failures avoid blind warm retries and cannot
  poison wall cooldown. Browser pass limits include navigation and CDP work.
  Human captcha walls return promptly; solvable challenge passes remain.
- Deadline errors retain observed escalation steps. Batch results preserve
  partial/probe state and do not advertise continuation offsets that skip
  newly budget-sliced evidence. Retry guidance distinguishes access failures
  from transient errors; browser-cost hints no longer invent a fixed delay.
- Benchmark queries demote survey/review titles unless those are requested.
  Named standing-desk vendors get official-domain boosts only in product
  context, avoiding false matches on ordinary words. Up to two official-site
  queries join a healthy keyless wave; candidates come from actual engine
  hits and obey host scope. Optional search stages leave response time before
  the caller deadline. Repeated transport failures change recovery advice
  without marking the host walled; existing flaky-wall state reaches agents.
- Doctor preserves browser profile locks and existing probe files. Safe
  repairs back up corrupt state, leave unrelated models intact and recompute
  checks, counts and exit status after repair.



## [4.4.5] - 2026-10-06

### Fixed

- Bright Data setup now names the exact dashboard zone and product in
  `keys add`; `doctor --deep` checks token access, zone existence and
  SERP/Unlocker product type through the free account API. Malformed
  keys fail locally; whitespace around token and zone is trimmed.
  A parked unlocker key is reported as unavailable rather than absent.
- Bright Data news results are read from `news`, with rank/global-rank
  handling and valid HTTP links selected before the result limit. Bad
  response shapes and zone/permission errors stay visible; a policy 403
  does not permanently disable an otherwise valid SERP token.
- Unlocker rejects HTTP-200 challenge pages and empty extracted shells;
  rejected shells are evicted from the solve-cache. Rate-limited
  unlocker keys recover after
  the shared 60-second cooldown.
- Unlocker spend limits fail closed on counter lock/read/write errors
  and corrupt counters. Every retry reserves its own daily cap unit.
  The full unlock operation shares one deadline; a timed-out paid POST
  is not blindly replayed. Reflected API tokens are redacted from errors.
- Cancelled browser CDP calls retire their pending slots immediately.
  The call timeout now includes waiting for the writer and sending the
  command, so a stalled writer cannot hold subsequent calls indefinitely.
- npm's platform table now reflects OCR/rerank support on Intel Macs
  and the macOS 13.4 minimum on both Mac architectures.

### Added

- [Bright Data setup guide](docs/brightdata.md): API token, separate
  SERP and Web Unlocker zones, HTML/JSON choice, verification, costs
  and troubleshooting. Linked from both READMEs. (#347)

## [4.4.4] - 2026-10-05

### Fixed

- Robots and sitemap discovery run against the seed's own origin now
  (scheme + host + port): the crawler built `https://<host>/` from the
  bare hostname, so an `http://` seed or one on a private port never
  had its robots.txt read and its sitemap was probed on the wrong
  origin. Root-relative `Sitemap:` directives resolve against the
  origin the file came from too. (#345)
- A crawl that follows links onto other hosts (`--any-host`) reads
  each origin's own robots.txt before its first request there, and
  applies that origin's Disallow rules and Crawl-delay. Every URL on
  every host used to be checked against the seed's single robots file,
  so another host's rules were ignored while the seed's rules leaked
  onto hosts they do not govern. (#344)
- An enum argument outside its listed values was accepted over MCP.
  An unknown `archive`, search `intent` or crawl `mode` silently ran
  as the default. An unknown `tier` (`"3"`, `"two"`) did worse: it
  routed like `auto` but switched off every escalation that checks
  for `auto` (thin page, JS shell, challenge or chrome-only text), so
  a misspelled tier got neither the mode it asked for nor `auto`,
  and nothing said so. The CLI already refused these through clap,
  but MCP clients do not enforce the schema's `enum` (Claude Code
  forwarded `tier: "3"` as is). Every tool call is now checked
  against the spec table before dispatch, and an off-list value is a
  tool error naming the parameter, the accepted values and the value
  received, with code `fetch.invalid`, `search.invalid` or
  `crawl.invalid` (`fetch.invalid` previously meant only an unusable
  URL). An absent or `null` argument still gets the default.
  (Mart-Bogdan, #346)
- `--version` under-reported the build: the features line was assembled
  from a hardcoded pair of checks for `ocr` and `rerank`, so an `http`
  build, the one that carries the MCP HTTP transport, was
  indistinguishable from one without it, and any feature added later
  would have been invisible too. The line is now built from the
  `CARGO_FEATURE_*` variables Cargo exports for the features actually
  enabled, so a new feature needs no code change to be reported.
  (Mart-Bogdan, #343)

## [4.4.3] - 2026-10-03

### Fixed

- A supervised MCP server lost the client's compatibility mode at its
  first restart: the client's `initialize` was answered by the first
  child, so it never replayed, and every replacement started in the
  default split shape; after one crash Claude Code, VS Code, OpenCode
  and pi saw tool metadata without page text for the rest of the
  session. The supervisor now hands the client's name to each
  replacement, which starts in the mode the handshake chose.
  (mnaza, #340)
- Query-shaped robots rules never applied to a crawl: every check
  asked whether the path was allowed, and a path has no `?`, so
  `Disallow: /*?`, `Disallow: /search?` and Wikipedia's
  `Disallow: /w/index.php?` kept nothing out while the parser itself
  matched them. The crawl now asks about the path with its query, at
  the seed, the sitemap, the pop, the redirect target and every
  harvested link. (mnaza, #341)
- Three unlocker edges. A key of the shape `token::` was reported
  with the token itself twice in the error, and that string reaches
  the fetch trace the model sees and the `doctor` line; it names the
  shape now. The daily cap was a read-then-write with no lock, so
  parallel walled fetches at the cap each read the same count and
  each went through and paid; the counter is updated under a file
  lock. The solve cache was keyed by URL alone, so after toggling
  `bypass.render` the other mode's body was served for the TTL; the
  key carries the mode. (mnaza, #342)
- The macOS screenshot fix kept failing most captures: un-minimizing
  the window returns as soon as the state flips, but macOS gives the
  window a presented compositor surface a little later, and with
  `CDPScreenshotNewSurface` active a capture taken in that gap fails
  instantly (`-32000`, "Unable to capture screenshot") instead of
  waiting for the frame. On macOS, a capture now waits for the window
  to report `normal` (bounded, plus a short compositor settle) and
  keeps waiting even when the restore call itself reports an error;
  the single retry on that failure applies on every platform.
  (warc0s, #336)

## [4.4.2] - 2026-10-01

### Fixed

- A browser whose DevTools link had ended kept being served as a
  warm slot: the link's reader task stopped on a closed socket or on
  a reply over the websocket frame limit (16 MiB by default; a large
  page's `outerHTML` reaches it, a page can make it on purpose), and
  nothing recorded that, so every call in flight waited out its own
  timeout and the pool, which only checked that the process was
  alive, handed the same dead browser out again. The link marks
  itself dead when its reader ends, fails the waiting calls at once,
  refuses new ones, and the pool relaunches the slot; the frame
  limit is raised to the 64 MiB message limit. (mnaza, #332)
- The HTTP transport checked neither `Origin` nor `Host`, so with
  auth off (the default) any web page open in a local browser could
  fire tool calls at it blind through a cross-site POST that no CORS
  preflight stops, and a page whose name resolves to 127.0.0.1 (DNS
  rebinding) could read the answers. Every `/mcp` route now refuses
  a browser `Origin` unless the page is on loopback or CORS mode
  (which requires the token) is on, and a server bound to loopback
  refuses a `Host` that is not a loopback name on its own port.
  Native clients send no `Origin` and are unaffected. (mnaza, #333)
- Over the HTTP transport, a tool call that sent more than 256
  progress notifications (a crawl with a progress token running past
  about eight minutes) finished but never answered: its progress
  channel had no reader while the tool ran, the forwarder blocked on
  the 257th line, and the call ended as a request timeout. The
  channel is drained for the life of the call. (mnaza, #334)
- `DONSETCH_NO_CONFIG_FILE` read any value that was not an off-word
  as on, an empty export included (`DONSETCH_NO_CONFIG_FILE= donsetch`,
  a blank value in a `.cargo/config.toml` `[env]` block), so it
  silently dropped `donsetch.toml`, and with `DONSETCH_CONFIG` also
  set it failed the load naming a `=1` the user never wrote. It reads
  the same words as every other boolean now, and a value that is not
  a boolean is reported once and keeps the file. (mnaza, #335)
- `web_screenshot` timed out on macOS while every other ghost call
  answered: the window is deliberately minimized for invisibility,
  a minimized window presents no frames, and Chromium's classic
  capture path waits for a presented frame, so the capture ran out
  the whole CDP timeout. Captures now un-minimize the window for
  their call and re-minimize after, and the browser launches with
  `--enable-features=CDPScreenshotNewSurface` (Chromium's own
  remedy for stalls on frames not being presented, off by default
  and enabled by Playwright) plus
  `--disable-backgrounding-occluded-windows` (an off-screen window
  counts as occluded and would otherwise be backgrounded).
  (warc0s, #331)
- Pi search results could be fetched but not cited: pi hands the
  model `content` only, and the extension was not a detected
  client, so the result URLs stayed in the `structuredContent` the
  model never sees. Pi is detected now and gets the `[meta]` fold:
  the state, result URLs included, leads the text block the model
  reads. The extension also stopped dropping that block when
  parsing its own text and reads the folded state for its TUI
  badges. (codequentoum, #329)
- The update lock degraded silently on a filesystem that cannot
  hold locks (some network mounts): the run proceeded unserialized
  with nothing said. It now prints a loud warning naming the lock
  and the cause before continuing. (Mart-Bogdan, #330)

## [4.4.1] - 2026-09-29

### Fixed

- The self-update lock refused an update nobody was running, and
  did not stop two that started together. `update.lock` was a file
  holding a pid and nothing else: it was never removed, so the next
  `-u` depended on that pid being dead and reported "another
  donsetch update is already running" whenever any other live
  process had since been given it (common after a reboot or a killed
  update), and two runs starting at once both passed the check
  before either wrote the file. It is an OS file lock now, exclusive
  while held and released when the holder exits however it exits;
  the pid in the file only names the holder in the refusal.
  (mnaza, #327)
- A stable install stopped receiving updates while a prerelease was
  the newest published release: `-u` read only the first entry of
  the releases feed, saw the prerelease and stayed put, even with a
  newer stable release right below it. It now takes the newest entry
  that is not a prerelease; a prerelease install still follows the
  newest entry, and a feed holding only prereleases still names the
  one it is not moving to. (mnaza, #326)
- Three update and rollback edges that could pair a binary with the
  wrong runtime library or the wrong label. An update that ships no
  runtime library now drops the library backup an earlier update
  left, which was older than the binary backup and would have been
  swapped in beside the restored binary. A failed backup copy no
  longer leaves `donsetch.bak.ver` naming this version for a backup
  that is an older binary or a partial file; both are removed, and
  rollback reports that there is none. A rollback interrupted between
  restoring a library and keeping its roll-forward copy no longer
  loses that copy: the next rollback finds it in the stash, so
  rolling forward moves the library with the binary. (mnaza, #325)
- The egress health store (`egress-health.json`) names every host
  a fetch was blocked on and the proxy it left through, and was still
  written readable by others; it is sealed like the pace and governor
  stores. `doctor` now also tightens the sealed stores it did not
  list: `crawl-governor.json`, `search-trust.json`,
  `search-quality.json`, `outcome-feedback.json` and the rows under
  `host-pace/`, which otherwise kept their old mode until their next
  save (a pace row for a host not fetched again, until its 7-day
  prune). (mnaza, #324)
- The docs-outline walk test no longer fails on a loaded or slow
  box: it bounded the whole extraction of a deeply nested page at 20
  seconds of wall clock, and most of that time is the HTML parser,
  whose own cost grows with nesting depth. It now bounds the
  extraction at four times the parse of the same page, which holds
  under any load or build profile and still catches the ancestor
  walk it guards (about 14 times the parse). (mnaza, #328)

## [4.4.0] - 2026-09-29

### Fixed

- The ghost still launched Debian's `/usr/bin/chromium` wrapper, so
  the flags that wrapper sources from `/etc/chromium.d/` kept riding
  into its argv (the #321 class): Debian's script never writes the
  browser's path, it builds it from two variables
  (`LIBDIR=/usr/lib/$APPNAME`, `exec $LIBDIR/$APPNAME ...`), and the
  launcher resolution only saw paths written out. A script's own
  plain variable assignments are followed now; a path built from them
  has to pass the same proof as a written one (an executable ELF of
  browser size with a chromium-shaped name), and a value that is
  computed or unknown resolves nothing. (mnaza, #322)
- Screenshots and the `debug.ghost` DOM dump were written with a
  plain write and landed readable by others under the default umask
  (0644, or 0664 where the umask is 002), while the ghost renders
  with the session vault replanted: an image or the markup of a
  logged-in page sat beside stores that are all 0600. Both go through
  `config::write_private` now, and `doctor` tightens what is already
  on disk under `screenshots/` and `ghost-debug/`, subfolders
  included, without following links. The same class as the
  page-history store in 4.3.7. (mnaza, #323)
- Windows rollback restored `pdfium.dll` but not `onnxruntime.dll`,
  so a rolled-back binary kept the newer ONNX runtime beside it
  while `update` stages both DLLs. One `SIBLING_LIBS` list now drives
  update and rollback on every platform (Linux `.so`, macOS `.dylib`,
  Windows `pdfium.dll` + `onnxruntime.dll`), and the sibling-lib
  tests run on the Windows lane too. (self-audit, 2026-09-29)
- Crawl resume tokens, the search cache, the unlocker bypass cache,
  the crawl governor and host-pace stores were written with a plain
  `fs::write` and sat world-readable under a default umask. All of
  them can carry what the user asked for (frontier URLs, queries and
  results, page bodies the unlocker returned): they go through
  `config::write_private` now, and `doctor` tightens
  `crawl-resumes/`, `bypass-cache/` and the new single-file stores
  the same way as the page artifacts. (self-audit, 2026-09-29)
- `donsetch stop` had two live-wipe bugs. The ghost temp-profile
  sweep deleted every `donsetch-ghost-*` directory, including the
  throwaway profile of a concurrent session still running (ripping
  the user-data-dir out from under a live Chrome); it now only
  removes profiles whose owning pid is gone. The `pkill -f` pattern
  interpolated the profile path unescaped, so a `.` or `+` in it
  loosened the match and orphans survived (or over-matched); the
  path is ERE-escaped now. (self-audit, 2026-09-29)
- Windows self-update could silently lose a runtime DLL. The swap
  renamed the live `pdfium.dll`/`onnxruntime.dll` aside and then
  `let _ =` the copy of the new one, so a failed copy (disk full, AV
  lock) left zero DLLs beside a freshly swapped exe while `-u`
  printed "updated in place". Sibling DLLs are staged all-or-nothing
  before anything live is touched now, and landing restores the
  previous file if the install rename fails. A Windows rollback that
  crashed between renaming the exe aside and copying the backup used
  to delete `.donsetch.rollback.tmp` on the next attempt, destroying
  the last copy of the binary; it recovers that temp when the exe is
  gone. (self-audit, 2026-09-29)
- `donsetch -u` would move a stable install onto a prerelease when
  one was the newest published tag (the releases.atom feed lists
  every published release). A stable install now stays put and says
  so; a prerelease install still follows prereleases. (self-audit,
  2026-09-29)
- The npm postinstall left debris and could lie about why it failed.
  A bare `response.pipe(file)` left the write stream open when the
  download errored, so the unlink of a partial tarball failed with
  EBUSY on Windows and the half-download sat in `binaries/`; the
  tarball and checksum were only removed on a SHA mismatch, so any
  other failure kept them forever; and `mkdirSync` ran outside
  `main().catch`, so an unwritable install dir produced a raw Node
  stack instead of the curated message. Downloads go through
  `stream/promises.pipeline` (both ends destroyed on error), the
  artifacts are dropped in a `finally`, and the workspace is created
  inside `main()`. Self-update likewise names the real cause when the
  extract workspace cannot be created instead of failing later with
  "unpack ...: No such file or directory". (self-audit, 2026-09-29)
- Two concurrent `donsetch -u` runs could race the shared extract
  workspace, the staging names and the `.bak` backups (one run's
  cleanup wiped the other's extract mid-flight). An advisory
  `update.lock` under the cache dir, pid-stamped, now serializes
  self-update; a lock whose pid is gone is reclaimed. (self-audit,
  2026-09-29)

## [4.3.7] - 2026-09-28

### Fixed

- The tier-2 ghost no longer launches through a distro's Chromium
  launcher wrapper when one sits at the discovered path (#321,
  reported on 4.3.6): Arch's `/usr/bin/chromium` reads
  `chromium-flags.conf`, Void's script prepends `CHROME_FLAGS`, and
  either way the host's desktop flags rode into the ghost's argv. An
  injected `--ozone-platform=wayland` costs the ghost the headless
  platform Chromium only picks when the switch is unset, and on the
  reporter's build the repeated GPU-process failure ends in
  Chromium's intentional `FATAL:GPU process isn't usable. Goodbye.`
  about eight seconds in, so every tier-2 render died. Discovery now
  resolves a launcher to the real browser binary it references (an
  executable ELF of browser size with a Chromium-shaped name) and
  launches that; an explicit `browser.chromium_path` is still taken
  as given. When the browser dies before DevTools comes up, the
  launch error now carries its last stderr lines instead of a bare
  "devtools ws timeout".
- The page-history store (`~/.cache/donsetch/page-history.json`) is
  owner-only now, like the rest of the session-bearing state: it keeps
  up to 64 KB of page markdown per URL, including pages fetched behind
  a login, but it was written with a plain `std::fs::write` and sat at
  `0644` under a default umask while `ghost-state.json` and
  `routes.json` were `0600`, and `doctor`'s permissions check did not
  look at it. Writes go through the same owner-only path as the handle
  table now, and `doctor` tightens an existing world-readable file on
  sight (self-audit, 2026-09-28).
- The ghost's process handle refuses a child without a pid
  (self-audit, 2026-09-28): freeze, thaw and kill all signal
  `kill(-pid, ...)`, and a zero pid would not fail there, it would
  signal the caller's own process group, stopping or killing donsetch
  itself. The window was theoretical (a just-spawned, unreaped child
  always carries a pid), but the failure mode is the whole process
  group, so the invariant is enforced and covered by tests.

## [4.3.6] - 2026-09-27

### Fixed

- The in-process integration modules no longer read the developer's
  own `donsetch.toml` or cache (#315, the rest of #299 and #312):
  `tests/it` links the lib without `cfg(test)`, so the unit-test
  defaults never reached `crawl_fresh_fetch`, `egress_proxy`,
  `request_class`, `revalidate_redirect`, `secure_cookie_leak`,
  `bypass_live`, `token_invariants`, `soak` (whose page-history load
  counted the developer's real file toward its growth bound) and
  `auth_login` (which isolated its cache but not its config, and left
  one temp directory per test process behind), and a local proxy
  setting or timeout could shape them on one box and not on CI. Every
  test in those modules now calls a shared sandbox first: no config
  file layer, a private cache root under `$TMP/donsetch-test/`, swept
  at exit. (mnaza, #317)
- Screenshots lost their last one or two bytes whenever the PNG's
  length was not a multiple of 3: the hand-rolled decoder for
  Chrome's base64 capture dropped the final group once its `=`
  padding was stripped, which cut into the checksum of the image's
  closing `IEND` chunk. `web_screenshot` and the captcha `shot` file
  now get the whole image, and a capture that is not valid base64
  fails instead of turning unknown symbols into zero bytes. Both
  hand-rolled codecs in the browser module and the Bing redirect
  decoder now use the `base64` crate; Bing's unpadded base64url
  links decode as before (Mart-Bogdan, #318).
- Login cookies outrank the tier-1 jar again (#319, reported on
  4.3.5): the daemon replayed its persisted jar echo after the
  session vault at every boot and vault resync, so a jar entry for
  the same name and domain, typically the anonymous value a
  logged-out render had written over the login cookie, replaced the
  login value and every later fetch went out anonymous until someone
  cleared the jar (Reddit's `token_v2`, `csrf_token`,
  `session_tracker`). Both replay points now build their cookie set
  with the vault winning every key both stores hold; jar-unique
  cookies still replay.
- macOS loads ONNX Runtime dynamically like Linux and Windows, and
  Intel Macs get OCR and rerank back (#316): both macOS targets now
  dlopen Microsoft's shared library from beside the binary instead
  of the static `download-binaries` link, and the darwin-x64 release
  builds the `ocr,rerank,http` feature set for the first time. The
  pinned macOS runtime is 1.23.2, the last release Microsoft shipped
  with a Developer ID signature (1.24.2+ macOS dylibs are ad-hoc
  only and raise the minimum to macOS 14; 1.23.2 asks 13.4), and
  the crate's API floor moves from `api-24` to `api-23` to serve it
  (the `GetApi` table is append-only; measured on Windows against a
  1.23.2 runtime). The binary no longer carries the statically
  linked runtime, the release gates check the dylib beside the
  binary, both macOS CI lanes run the payload probe, and the
  Homebrew formula installs the library beside the binary. The
  remaining step is a manual pass on stock Mac hardware (Gatekeeper
  and signing behaviour), tracked on the issue. (proposed by
  Mart-Bogdan, signature analysis by mnaza)

## [4.3.5] - 2026-09-25

### Fixed

- A unit test no longer reads the developer's own `donsetch.toml`
  (#305, the config side of #299): the file layer under test is empty
  unless `DONSETCH_CONFIG` names a file, so a local `[state]
  no_disk_state = true` can no longer flip the governor's persistence,
  nor can any other key in that file shape a test's behavior from
  outside the test. (mnaza, #312)
- `mcp.text_only`'s description said "strip image blocks from tool
  output"; the fold never touched image blocks, and `web_screenshot`
  returning its PNG with the knob on is correct. The field is
  described as what it does: fold `structuredContent` into a leading
  `[meta]` text block for every client (#306, reported on 4.3.3). The
  README covers the one client that needs the knob today: OpenCode
  2.x reports `clientInfo.name` as `cli` (its
  `process.env.OPENCODE_CLIENT ?? "cli"` default, which `serve` never
  overrides), too generic to match in the text-only list, and its
  Code Mode shows the model `structuredContent` only. Set
  `[mcp] text_only = true` (or `DONSETCH_MCP__TEXT_ONLY=1`) for it
  until OpenCode restores a usable name upstream; a handshake
  fingerprint was considered and rejected, because the
  `elicitation.form.applyDefaults` capability is a TypeScript-SDK
  opt-in, not an OpenCode signature, so matching on it would misfire
  on later SDK-based clients. (mnaza, #311)

## [4.3.4] - 2026-09-25

### Fixed

- `donsetch.exe` crashed at start, with no output, on CPUs without AVX
  (#277: a first-generation Core i7). ONNX Runtime was linked
  statically, and its global constructors run AVX instructions before
  `main`, so the crash hit every command. Windows now loads ONNX
  Runtime the way Linux does: at runtime, from Microsoft's
  `onnxruntime.dll` (CPU-only build, pinned by version and sha256 in
  `build.rs`) shipped beside the exe; the hard `DirectML.dll` import
  (a static-link leftover that stopped the exe from starting on Server
  Core and Windows 10 before 1903) is gone, and the self-updater
  carries `onnxruntime.dll` across updates the same way as
  `pdfium.dll`. (mnaza, #298)
- OCR and rerank were disabled on any x86-64 CPU without AVX (#277: a
  Celeron J1900) by a CPUID gate written for pyke's static ONNX
  archive, whose constructors do need AVX. The runtime the dlopen
  targets ship is Microsoft's own build, which selects its kernels at
  runtime: it loads and OCRs a scanned PDF on an SSE4.2-only CPU
  (verified under QEMU; Windows under Intel SDE). The gate is gone;
  `doctor` names the CPU class and proves the library loads, and the
  release workflow checks the runtime on a non-AVX CPU. (mnaza, #300)
- The test suite no longer reads or writes the user's real cache
  directory: a crawl test's governor loaded
  `~/.cache/donsetch/crawl-governor.json`, saved its mock hosts
  there, and under nextest's process-per-test the governor tests read
  each other's throttle state back, failing on a loaded box depending
  on which process wrote last. A unit test without
  `DONSETCH_CACHE_DIR` gets a temp root of its own
  (`$TMP/donsetch-test/<id>/cache`, swept at exit on every platform),
  and the daemon-boot integration test stops handing its child the
  real cache. (mnaza, #299)
- The BYOK search degraded line names the reason when no key could
  even be tried: with every key invalid, depleted or cooling down (and
  every plugin striking) the status read `(byok: )` with no word in
  it. It reads `no usable key (all invalid or depleted or cooling
  down)` now, and `compact_failure` never returns an empty status.
  (mnaza, #301)
- A fetch no longer falls through to the real address while an
  unburned lane exists. Probation after one block seats its lane again
  (it scored 0, and the seat check `score > best_score` with
  best_score 0 never let it through, so a one-lane pool went direct
  after a single 429); a burned pair rests its cooldown instead of
  being re-seated on every fetch of that host (re-seating voided the
  cooldown and held a rate-limiting lane under constant requests); a
  live lane bound to another host's persona serves before direct
  (exclusivity is preferred, not absolute, and a shared exit is less
  identifying than the real address); and a `direct` answer from the
  pool no longer mutes `HTTPS_PROXY`. (mnaza, #302)
- The docs-outline adapter walks a wrapper div's leaf divs in linear
  time again: asking every candidate's every ancestor whether a block
  lives below it re-scanned the wrapper's subtree once per leaf,
  quadratic in the leaf count (20 000 leaf divs, a 240 KB page, ran
  for minutes). The set of elements with a block descendant is built
  once, in one pass. (mnaza, #303)
- The docs-outline nesting check no longer walks every ancestor of
  every candidate: "nested" is now one pre-order walk's own
  bookkeeping, descending only through wrapper divs and non-candidate
  containers and skipping the subtree of anything it emits. 16 000
  leaf divs under 4 000 wrapper divs went from 24.4 s (over the test
  bound) to 1.1 s on the fast profile (#304).

## [4.3.3] - 2026-09-24

### Changed

- The README sponsors section is two sections now: "Our Sponsors"
  holds the placements, starting with Fluxion AI (Gold, banner
  pinned at the top), and "Sponsor this project" carries the
  tiers and the ask.
- CI keeps the compiled tree warm across dependency bumps: `target/`
  has its own cache keyed on the target, the build kind, the
  compiler and a version-insensitive dependency hash, a restore
  falls back to the previous entry, a red run saves an unswept
  `-partial-` entry the next run resumes from, and a
  fingerprint-based sweep before each save drops only what the run
  did not use. Pull requests and tags restore but never save, so
  release builds stop filling the 10 GB pool with entries they can
  never read (Mart-Bogdan, #297).

### Fixed

- pkg.go.dev URLs that pin a version (`/module@v1.2.3`) map to the
  Go proxy's pinned `.info` endpoint now. The `@` used to ride along
  into the `@latest` rewrite, which the proxy read as part of the
  module name: every pinned page cost a 404, a fallback and a second
  fetch of the page itself (1.9s of detour on a live probe; the
  pinned card answers in one request, 247ms).
- crates.io `/crates/<name>/versions` renders the versions card
  (newest release, dates, yanked flags, total count) instead of
  dumping the endpoint's raw JSON: a live page went from 16 KB of
  JSON to a 500-char card.
- Wikipedia articles whose titles contain a colon (`Star Trek: The
  Original Series`) get the infobox treatment again. The old blanket
  colon check read any colon as a namespace prefix and skipped the
  adapter; namespace pages (File:, Talk:, Special:, ...) still skip.
  Live: the same page lost 4k chars of spilled table markup and
  gained the clean field list.
- Stack Exchange host matching is label-aware now: `meta.*`
  subdomains and `mathoverflow.net` are covered, and look-alikes
  (`notstackoverflow.com`) are not.
- The reddit extractors (JSON adapter and HTML) no longer claim
  look-alike domains: `reddit.com` or `*.reddit.com`, nothing else.
- GitHub releases and commits pages fire the adapter again. The
  commits URL arm takes the ref segment (`/commits/master`, the
  canonical link), the releases selector follows the 2025+
  server-rendered markup, and the commits renderer reads the React
  rows (data-testid hooks, sha from `data-commit-link`, dates from
  the per-group titles, which are the only server-rendered dates).
  Live: a 30-commit page came back as a titled list with authors,
  dates and short shas, a releases page as `## vX.Y.Z : date` plus
  its notes. The legacy markup stays as fallback.
- Adapter JSON endpoints no longer dump raw JSON when focus, toc or
  section is set: the card is served instead. The generic cut
  machinery runs on HTML blocks, a JSON payload has none, and the
  old bail fell through to the raw-JSON passthrough, silently
  dropping the cut (a `crates.io/crates/serde --focus downloads`
  fetch returned 16 KB of JSON). `must_contain` still runs as a
  probe.

- Reddit renders one clean card for every URL shape, on both
  paths. The shreddit SSR adapter is new: threads with the full
  comment tree (scores, ages, nesting, hidden-reply counts), the
  post body, listings with the server-rendered posts and an
  honest feed-cut note, subreddit about pages with rules, wiki
  pages with the whole document and its revision stamp, all
  through the same formatting helpers the `.json` adapter uses.
  Where the `.json` endpoint refuses, the page path now lands in
  the same cards instead of generic chrome: a live thread went
  from 1546 chars of navigation text to a 6437-char card with 25
  of 39 comments.
- Reddit's session init is a first-class step now, not an accident
  of a failed `.json` hop: a reddit page that refuses at tier 1
  (the humanity interstitial, the JS shell) gets one legacy-host
  navigation and one retry, on tier 1 and auto alike. A live wiki
  page (which has no `.json` at all) went from a bot wall to the
  full document on a cold jar.
- Reddit URL coverage: user pages (`/user/<name>` -> profile card,
  `/comments` and `/submitted` -> activity cards), subreddit about
  pages (`/about`, `/about/rules`), and the legacy hosts:
  `old.reddit.com`/`np.reddit.com` content URLs rewrite onto www
  (they serve a login wall to anonymous clients) and fallback
  retries ride the content host. Wiki pages and share links (`/s/`)
  stay pages (no JSON shape); `redd.it` shortlinks resolve through
  the redirect into the thread card.
- A repeated block was replaced by a marker whenever the marker came
  out one character shorter, and the marker named nothing. Sites
  that wrap every LINE in its own element (lyrics, verse,
  subtitles, transcripts) hand the extractor blocks barely longer
  than the marker, so a repeated stanza came back as a run of
  anonymous `*[repeated block omitted]*` lines: on one such page 13
  markers stood in for 12 of the 32 lines. A marker must now be two
  thirds of the block's length or less, so those lines print
  verbatim (32 of 32), and a marker that does stand in names its
  source: `*[repeated block omitted, same as block 16: "..."]*`,
  with the ordinal identifying the copy and the quoted opening what
  a human reads. Blocks big enough for collapsing to pay are
  unaffected (Mart-Bogdan, #294).
- The parent-death signal a browser or Xvfb child arms in
  `pre_exec` covers a parent that dies after the child started; a
  parent that died between the fork and the `prctl` left a child
  that never got it. The child now verifies it is still its
  parent's child after arming and fails the spawn instead of
  leaking an orphan, and the killed-parent path has a test (mnaza,
  #295).
- The egress pool no longer retires a proxy lane for a certificate
  problem at the origin. Any TLS failure read as a dead lane, so
  fetching a self-signed, expired or hostname-mismatched site
  through a pool lane benched that lane globally for 10 minutes:
  two or three such probes degraded the whole pool to direct.
  Certificate-verify failures now leave lane health alone and move
  the HOST off the lane (pair probation + rotation), so a lane that
  intercepts TLS cannot pin a host; egress-flavored TLS failures
  (handshake reset or cut short) still bench.
- A proxy dial can no longer burn over a minute per attempt: the
  per-step 12s timeouts stacked (a SOCKS5 handshake is up to nine
  steps), so a lane that accepted TCP and stalled mid-handshake
  stalled every fetch, and the Chrome relay re-paid it per browser
  request before its strike cache armed. One 30s budget now bounds
  the whole dial+handshake.
- NO_PROXY entries that combine brackets and a port ("[::1]:8443")
  match again: the port strip skipped any host containing ':', so
  the bracketed IPv6 + port form matched nothing at all.
- An empty proxy env var counts as unset: HTTPS_PROXY="" used to
  short-circuit the fallback chain, sending https traffic direct
  and starving the lowercase variant and ALL_PROXY.
- Proxy credentials with an empty user name (":token@host:port")
  are no longer dropped: the CONNECT header, the raw-hop
  Proxy-Authorization and the save round trip carry them, matching
  the ghost tier's user-or-pass definition of an authenticated lane.
  SOCKS5 offers username/password negotiation only when both fields
  are present (RFC 1929 wants ULEN and PLEN in 1..255); otherwise it
  offers no-auth alone.
- IPv6 literal targets ride proxy lanes correctly: a bare literal
  (the shape the Chrome relay forwards from ATYP 0x04) is bracketed
  for the CONNECT line and Host header, and SOCKS5 sends IP
  literals with their native address type instead of as an
  unresolvable domain name.
- Doc fixes: from_env_for's resolution-order comment described an
  order the code never had (config slot, then config all, then the
  env chain: exactly what doctor reports), and the relay's drop
  comment overstated what aborting the accept loop cuts.

## [4.3.2] - 2026-09-23

### Fixed

- Reddit threads returned a 257-char JS shell instead of the post
  once their `.json` endpoint refused: the retry re-fetched the page
  with no reddit session, and reddit answers that with a shell, so
  the fetch looked thin and escalated or failed. A refused `.json`
  hop no longer marks the domain walled, and the fallback makes one
  navigation through the legacy host first, which restores the
  reddit.com session cookies, then retries the caller's URL: the
  real SSR page comes back (1333-1551 chars with the post body on a
  live thread; listings too). When the `.json` endpoint answers,
  the path is unchanged (#291).
- Repeated content no longer disappears silently. The
  exact-duplicate rule ate every repeat after the first (a song's
  refrain, a repeated clause) and a section dropped as
  near-identical left no trace. Both rules now leave a marker in
  place (`*[repeated block omitted]*`, `*[repeated section "X"
  omitted]*`) and `structuredContent.omitted_repeats` counts them.
  A paragraph that opens its own section is never dedupe-eligible,
  section comparison is order-sensitive (token 3-grams), and a
  section whose body carries a table only collapses on an exact
  repeat: there the digits are the content (#292).
- The docs-outline adapter no longer hijacks ordinary pages. It
  detected Docusaurus by a bare `a.menu__link` class, which any BEM
  menu can wear, and its own renderer had no `div` in its whitelist,
  so a page whose content sits in divs came back as nav chrome with
  the content erased, reported as success. Detection is the
  framework's `div#__docusaurus` app root now (present on real
  Docusaurus sites, absent from the false positive), and div-based
  prose survives the adapter's renderer (#293).

## [4.3.1] - 2026-09-23

### Fixed
- A BYOK provider failure fell back to local search with no visible
  signal: the result line read `provider local`, indistinguishable
  from a run with no provider configured, and the only record of
  the failure was behind `DONSEEK_DEBUG`. The failure now rides the
  `degraded:` field the local engine failures already use
  (`degraded: byok brightdata parse error at HTTP 200, ...`), and
  the same entry appears in `_meta.engines` (#285).
- Every HTTP provider client read its response body with
  `unwrap_or_default()`, so a body-read failure arrived as an empty
  string, and its parse error dropped the HTTP status it already
  held: an empty 200, a redirect and a malformed payload all read
  "parse error: EOF while parsing a value". One shared
  `parse_provider_json` now keeps the transport error, names an
  empty body, and reports a parse failure with its status and byte
  count, across all nine clients (#286).
- A refused reddit `.json` rewrite no longer ends the fetch. Every
  `www.reddit.com` thread died on a single 403 with a two-step trail,
  because a challenge on an adapter endpoint matched an arm that does
  nothing, and adapter endpoints never route to the browser. Any
  refusal on an adapter rewrite (a challenge included) now retries
  the page the caller asked for through the generic ladder, and the
  adapter hop's trail is folded in front of the retry's so the
  escalation reads as one ladder (`domain-profile` → `http-fetch`
  403 → `adapter fallback` → `browser-launch` → solve pass →
  `http-retry-with-ghost-cookies`). (#287)
- Extraction no longer ships invisible nodes as content: an inline
  `<style>` inside a price heading, a `<script>` inside a spec-table
  cell and a comment header's `SML.load(...)` call all reached the
  output through the raw text iterator behind headings, table cells,
  list terms and the adapters. Invisible tags (script, style,
  noscript, template, svg, canvas, iframe, object, embed) contribute
  no text anywhere now, ad slots (reddit's `shreddit-ad-post`, the
  common ad-wrapper classes) are skipped before extraction, a
  serialized JSON blob sitting in a text node is dropped instead of
  rendered as a paragraph, and a section that repeats its
  predecessor (same heading, same body modulo numbers, like a
  protection plan repeated per variant) renders once. On the issue's
  own page shape the leaked output drops from 1543 to 715 bytes with
  every real block kept. (#288)
- A re-fetch of a changed page no longer prepends the full section
  delta unless `since_last` asked for it. The unasked note is one
  line now (`*[changed since last fetch (rewritten) :
  since_last=true returns just the delta]*`) and the delta stays in
  `structuredContent.changed_sections`, where it already lived. On a
  product page the old header was 1955 characters, 34% of the
  answer, repeating every extracted fragment. `since_last` behavior
  is unchanged, the collapse-to-delta included. (#289)
- A response carrying an unrecognised `Content-Encoding` token (S3's
  classic `Content-Encoding: UTF-8` on a plain body) is passed
  through as identity instead of failing the fetch permanently, and
  the escalation ladder stays alive behind it. `x-gzip` and
  `x-deflate` decode as their canonical names, a recognised codec
  that genuinely fails to decode still errors loudly, and the size
  cap applies to the pass-through exactly as to identity. The
  284-page guideline PDF from the report now fetches at tier 1.
  (#290)
- The invisible-text rule now covers every remaining DOM collector:
  search result titles and snippets, crawl link labels, feed
  summaries, `jsdata`'s mined strings, the dedicated extractors and
  the adapters all skip script and style subtrees now (the same
  raw-text leak class as #288, found while hardening it).
- `jsdata`'s embedded-HTML stripper never worked: it selected `body`
  on a FRAGMENT tree, and a fragment has none, so every mined string
  carrying markup was silently emptied instead of stripped and the
  item vanished from SPA renders. It walks the fragment root now, so
  `<b>Title</b>` yields `Title` instead of nothing.

## [4.3.0] - 2026-09-22

### Changed
- A tier-2 render no longer waits a fixed four seconds on pages that
  cannot hydrate. The SPA hydration guard floored every DOM under 50 KB
  at four seconds before the content oracle could settle, and a document
  with no `<script` at all cannot grow its DOM after load, so the floor
  there was pure latency. Scriptless small pages settle on the content
  oracle alone now; every page that can hydrate late keeps the guard
  unchanged (a scripted page under `--tier 2` measures the same as
  before). `example.com --tier 2`: 4.77s to 0.95s median in a warm
  daemon, 5.58s to 2.02s through the CLI, where the cold browser launch
  is the rest.
- The browser display starts on first use instead of at pipeline boot.
  Constructing the fetch pipeline started or adopted Xvfb and ran
  `which Xvfb`, `which xdpyinfo` and an `xdpyinfo` connect before the
  first fetch, so a tier-1-only CLI run paid three child processes and
  an X11 connect for a browser it would never launch. The display now
  initializes on the first browser acquire; tier-1-only runs spawn
  nothing.
- A fetch lane for a new host is chosen by measured RTT among clean
  lanes. With a proxy pool configured, every equally-clean lane scored
  the same and the first lane in `proxies.txt` won for every new host,
  so a fast lane could never displace a slow one. The lowest measured
  RTT wins now; file order remains the tie-break while no measurements
  exist.
- The `chromium --version` probe is cached across processes, keyed by
  the binary's identity (path, mtime, size). The probe spawned the
  browser once per process and the CLI is one process per fetch, so
  every CLI fetch paid it. An updated browser re-probes because its
  identity changed. Receipt: two consecutive CLI fetches on one cache
  directory, the second spawns zero browsers.

### Fixed
- A small page with no `<script>` but an inline load-time handler
  (`<body onload="…">`, `<img onerror="…">`) can still build itself
  after load; the scriptless fast path skipped the tier-2 settle
  floor for it. Load-time handlers count as script again; click
  handlers, which need a user, do not.
- The ghost lane's `Xvfb` child was never waited on. An Xvfb that
  died while donsetch lived sat as a `<defunct>` zombie for the rest
  of the process's life, and a hard parent death (SIGKILL from the
  OOM killer, a Ctrl-C'd CLI) left the display detached at PPID 1
  forever; a three-day-old orphan showed on a reporter's box. One
  reaper task owns the child now (it reaps within a tick and is the
  only thing that kills it), `PR_SET_PDEATHSIG` makes the kernel
  kill the display with its parent for any death, and a display
  that never came up is killed on the failure path instead of
  leaked (#280).
- `donsetch mcp --supervised` replayed raw byte history after a
  child died, so the replacement re-ran every request the dead
  child had already answered: a long session replayed ~50 finished
  fetch batches (minutes of CPU, gigabytes of RSS) and the client
  logged one "unknown message ID" per duplicate response. The
  replay window is request-level now: every line the client sends
  with an id is held until its response passes through the stdout
  forwarder (or the client cancels it), and only unanswered
  requests replay (#281).
- "The extraction produced text" was the whole success test, so a
  client-rendered shell's navigation and login chrome (240 chars of
  nav, title, footer and "Continue with Email") and an unsolved
  challenge interstitial (323 chars of vendor prose) shipped as
  `content_ok`. Two positive tests gate the success path now:
  chrome-only extraction (small, prompt-laden, prose-poor) fails as
  `wall.empty_shell`, and an interstitial's own words fail as
  `wall.challenge_unsolved`. Both are `walled`, so the escalation
  ladder (ghost render, a configured unlocker) engages instead of
  the agent trusting boilerplate; the ghost settle oracle also
  refuses to settle on an interstitial any more, so a challenge
  that clears seconds later is waited out rather than shipped
  (#282).
- Both reddit adapters retargeted fetches to `old.reddit.com`,
  which serves a login wall to anonymous clients on HTML and
  `.json` alike: every reddit fetch paid a dead hop (and on a
  walled host already recorded by the detector, the wasted hop
  escalated to a billed unlocker call), while a caller who
  supplied the working `www.reddit.com/....json` URL was detoured
  through the wall first. The `.json` path rewrite stays and keeps
  the caller's host; the old.reddit retarget is gone (#283).
- `donsetch keys add unlocker` put the Web Unlocker in the search
  provider list: every search burned one guaranteed-failing
  dispatch (`unknown provider: unlocker`), the add claimed "BYOK
  search is now active : local search is bypassed" for a key that
  cannot serve a search, and the unlocker held the search-default
  slot. Fetch-side providers are tagged now: the unlocker stays out
  of the search chain, out of default selection and out of the
  search notes, while `keys list` still shows the key with its
  fetch-side role; a store already carrying `default=unlocker`
  heals on the next key add (#284).
- `robots.txt` rules with `*` or a trailing `$` (`Disallow: /*.pdf$`,
  `Disallow: /*?`, `Disallow: /private*/`) were matched as literal
  prefixes, so they matched nothing and a crawl with `respect_robots`
  fetched what the site had disallowed. RFC 9309 §2.2.3 makes both
  required; rules are matched that way now, longest rule still wins
  and `Allow` still wins a tie. The matcher is iterative and
  polynomial on a hostile rule (mnaza, #271).
- A news result whose `pubDate` carried an absurd year (the RSS date
  token is copied as is) overflowed the freshness arithmetic: a panic
  under overflow checks, a wrapped garbage age and a wrong freshness
  multiplier in release. A year outside 1..=9999 is not a date now and
  ranks neutral, the same gate the cookie jar got for `Expires`
  (mnaza, #272).
- A search result's title from a native provider or a SERP page was
  taken at any length; the plugin adapter cut its titles at 512
  characters in 4.2.9 and the other sources did not, so one result
  could carry a multi-MiB title into the tool text and the structured
  content. Every source passes the merge once; titles are cut there
  (mnaza, #272).
- A crawl scope pattern with several `*` (`/*/docs/*/api/*`) matched
  against a link the page chose could hold the crawl worker for hours:
  the glob matcher tried every split at every `*`, exponential on a
  mismatch, and one 8 KiB href with the right shape was enough. The
  matcher is iterative and polynomial now; every pattern that matched
  before still matches, and only that (mnaza, #273).
- The Bright Data unlocker's answer was read with no size cap, where
  every other transport stops at 64 MiB: the target page comes back
  inside a JSON string, then was decoded and base64-encoded for the
  cache, three copies of whatever size the page chose. It is read in
  chunks and refused past the same cap now (mnaza, #274).
- A malformed proxy entry's error echoed the whole entry, password
  included, into a fetch error that can surface in a tool result; the
  Debug form was already redacted. The messages name the expected
  shape (mnaza, #274).
- `web_fetch` of a PDF parsed it on the async runtime's worker thread:
  pdfium rasterizes and lays out every page synchronously, so for the
  whole parse that worker did nothing else, the call's own
  `deadline_ms` could not fire (the future never yielded inside it),
  and other tool calls scheduled there waited. The crawl already ran
  PDFs on the blocking pool under a five-minute budget; both paths now
  share that helper, the ghost retry and the wayback snapshot included
  (mnaza, #275).
- A PDF was read to its last page whatever the count. The size gate
  admits a document of hundreds of thousands of near-empty pages, and
  each page costs a rasterization, so that was hours of work for a
  note saying the pages were blank. The first 500 pages are read; the
  true page count is reported and a note says how many were read
  (mnaza, #275).
- A page nested thousands of elements deep held the extractor for
  minutes, and hours on a larger body: the HTML parser scans its
  stack of open elements on every tag, as the specification writes
  it, so the parse is quadratic in nesting depth (8 000 nested
  `<div>` 0.4 s, 32 000 6.6 s) and nothing capped the depth (browsers
  stop at 512).
  A linear pre-parse scan now refuses a body nested deeper than 4096
  levels as not a document, counting what the parser's stack keeps
  (void, raw-text and sibling-closed elements are left out; the
  self-closing slash is ignored, as the HTML parser ignores it), on
  the HTML path and the feed path (mnaza, #276).
- Tables nested in tables were extracted in time quadratic in the
  nesting, and a nested table's rows were merged into the outer
  table: the row and cell scans were descendant selects. They read
  the table's own rows (directly or through `thead`/`tbody`/`tfoot`)
  and the row's own cells now; 1 000 nested tables take a fraction of
  a second and a nested table stays inside its cell (mnaza, #276).
- A page repeating a known JS-data marker (`window.__NEXT_DATA__ = `)
  with no value behind it rescanned the rest of the document once per
  marker; 512 KiB of them was minutes. The scan has a budget of a few
  document lengths (mnaza, #276).
- The old-reddit renderer recursed without a depth cap and its list
  renderer used descendant selects, so a post body nested a few
  thousand levels deep overflowed the stack (an abort) after a
  quadratic render. Both carry the same caps as the main extractor
  (mnaza, #276).

## [4.2.9] - 2026-09-20

### Fixed
- With `proxy.fetch_rotate` on, a fetch of a host that does not resolve
  benched the proxy lane it was riding for ten minutes, on disk. The
  4.2.5 lane-health sweep read the new `Dns`/`DnsTimeout` variants as
  the lane's own name failing, but those come from the SSRF guard,
  which resolves the origin before any lane dials; a lane whose own
  name fails still arrives as an `Io` from the proxy connect. After as
  many dead hosts as there are lanes (typos, dead domains, or pages
  that redirect to one) every lane was benched, `pick_fetch` fell
  through to `direct`, and the fetch left on the real address with
  rotation configured. The origin's name now leaves lane health alone
  (mnaza, #265).
- A search plugin registered with an empty command (a hand-edited
  `plugins.json`; the CLI refuses one) panicked the daemon on every
  `web_search`. 4.2.5 guarded the doctor against that entry; the search
  path now returns the same registration error instead of indexing an
  empty argv.
- A plugin that wrote past the 8 MiB stdout cap and kept running sat
  until its `timeout_ms` and came back as a timeout. Nobody reads the
  pipe past the cap, so the plugin blocked on it; it is killed as soon
  as the cap is crossed, as the contract said, and the error names the
  cap.
- A plugin result's `title` and `url` were taken verbatim while the
  snippet was capped at 8 KiB. A title is now cut at 512 characters and
  a result with a url over 4 KiB is dropped, counted with the other
  dropped entries (mnaza, #266).
- A URL with an IPv6 literal host (`http://[2606:4700::1111]/`, or
  `http://[::1]:8799/` under the private-egress hatch) failed with a
  DNS error: the host string keeps its brackets and the resolver does
  not know `[::1]`. A literal is now answered without a lookup, the
  same address set a lookup would give, and is judged by the same
  filter.
- The SSRF guard judges the IPv4 address embedded in a NAT64 address
  (`64:ff9b::/96`, `64:ff9b:1::/48`) or a 6to4 address (`2002::/16`),
  as it already did for the `::ffff:` mapped form. On an IPv6-only
  network the translator that turns `64:ff9b::a9fe:a9fe` into a packet
  for 169.254.169.254 sits inside the network, so the v6 form reached
  what the v4 rule refuses; a literal, a resolved AAAA answer and the
  connect-time filter all go through this one predicate (mnaza, #267).
- A sitemap element whose text held many `&` without a `;` behind them
  (a `<loc>` of ampersands; 64 MiB of them fits a small `.xml.gz`)
  held the crawl's worker for hours: the entity decoder searched the
  whole remainder for the `;` on every `&` and only then asked
  whether it was within the ten-character entity window. The search
  is bounded to the window now, and the decoder is linear.
- A `<loc>` or `<lastmod>` of any length was kept as a sitemap entry,
  and a text sitemap line likewise; one 64 MiB entry per file across
  the 32 files a discovery may read was 2 GiB of strings carried by
  the map, the frontier, the focus IDF table and the resume token.
  sitemaps.org caps a `<loc>` at 2048 characters; longer ones are not
  entries, and a `<lastmod>` past 64 characters is dropped from an
  otherwise kept entry (mnaza, #268).
- A crawl ignored a relative `<base href>` (`<base href="/app/">`, the
  common form): the base was parsed as an absolute URL, failed, and
  every link on the page resolved against the page instead, so the
  pages the site actually links to were never fetched. The base now
  resolves against the document URL, as a browser does, and a base
  that is not http(s) is ignored (mnaza, #269).
- The revalidation cache capped each body at 8 MiB and the entry count
  at 512, but not what they add up to: a daemon whose agent fetched a
  few hundred large pages carrying an ETag or a fresh window held up
  to 4 GiB of them in memory for as long as it ran. Resident bodies
  are now budgeted at 64 MiB, evicting the oldest entries first, the
  same order the entry cap uses (mnaza, #270).

## [4.2.8] - 2026-09-20

### Changed
- The macos-x86_64 lane runs the smoke suite instead of nothing, so no lane
  in the matrix is test-free any more. It was the slowest runner and the only
  one running no binaries: its full-suite run died at the step timeout
  mid-compile, and ten separate integration-test links were the cost that
  made it unaffordable. With the integration tests consolidated into one
  binary that link is a tenth of what it was, so the lane runs the same
  smoke set macos-arm64 runs (process spawn and restart policy, paths,
  profile detection, extraction) and macOS-exclusive code gets a second
  architecture's worth of exercise.

### Fixed
- The Turnstile click aims at the widget now, and it survives the widget
  rendering late. Three defects in that path, each one measured on a live
  widget (Turnstile's interactive test sitekey `3x00000000000000000000FF`,
  which renders a real checkbox on a local page):
  - In `solve`, a click that could not be aimed still spent the pass's one
    click. The widget script is async and the first poll has no
    `cf-turnstile-response` input at all, so that click went to a
    hardcoded point and the pass then stopped trying before the thing it
    was aiming at existed. An unaimed click no longer spends an attempt;
    the fixed-point guess is still allowed once, as a last resort.
  - The lookup refused any element with a zero-width box. A real widget
    box does collapse to zero width once Cloudflare has taken the
    container over (measured `x=32 y=372 w=0 h=68`) while the widget
    still renders at that box's left edge, so the refusal sent the click
    to a fixed point on the page. The same width also fed the 22px
    checkbox inset (`min(22, w/2)`), which collapsed to a 0px inset on
    that box, aiming at the widget's border. The lookup now walks the
    real widget structure, requires only a height, and keeps the inset.
  - A headless launch laid the page out at 0x0. The layout viewport was
    pinned only for an unknown platform or a non-default persona
    viewport, so a headless browser on Linux got no metrics override and
    a launch with no window laid the page out at zero size: measured
    `window.innerWidth`/`innerHeight` 0x0 and
    `document.elementFromPoint(x, y)` returning null at EVERY point, with
    nothing able to land on the checkbox. Extraction never showed it (the
    DOM is still there and the wall oracle reads it), which is why only
    clicking was broken. A headless launch pins the layout to the persona
    viewport now; a headful launch is untouched, since its window really
    is that size.
- `deadline_ms` reaches the browser passes. Every pass was fixed at 20s
  (25s on the actions path) and ignored the caller's budget, so a call with
  a short deadline was cut off mid-pass by the clock that wraps the call: it
  answered `deadline.hit` with no wall verdict, even where the pass had
  already seen the wall, and the browser kept working on a pass nobody was
  waiting for. A pass is bounded by what is left of the budget now, floored
  at 3s and capped at the old default, so no pass can get longer than before
  and a caller who sets no deadline still gets the fixed pass. One honest
  limit: a deadline hit still reports no trail, because the escalation
  built so far is discarded with the cancelled pass, and that needs its own
  change.

## [4.2.7] - 2026-09-20

### Changed
- The integration tests build as one binary instead of ten. Every file
  directly under `tests/` was its own crate, so each one linked the whole
  library and dependency tree again and re-generated the library's generic
  code it used; they are now modules of `tests/it/`, sharing one link. At
  the `ci` profile's opt-level 3 the integration tests' combined unit time
  drops from 81.5s to 10.1s on a local build. On a machine with spare cores
  the wall time does not move (those units were never on the critical
  path); the gain is where cores are scarce, about 5% on the linux-x86_64
  lane and about 9% on a warm Windows lane. nextest still runs every test
  in its own process, so the isolation the `DONSETCH_CACHE_DIR` tests rely
  on is unchanged. A new integration test goes in `tests/it/` with a `mod`
  line in `tests/it/main.rs`: a new top-level `tests/*.rs` file would
  quietly become a separate binary again (Mart-Bogdan).

### Fixed
- The `[meta]` block no longer runs into the document's first line. In
  text-only mode the fold prepends `[meta] {...}` as its own content block,
  but a separate block carries no boundary to the model: most harnesses
  concatenate the blocks, and Claude Code joins adjacent text blocks with no
  delimiter at all, so `...example.com/"}# Example Domain` arrived glued and
  the heading stopped being markdown. The meta line ends with a blank line
  now. Two newlines rather than one, because a single `\n` only separates
  content that can interrupt a paragraph in CommonMark (an ATX heading, a
  fence, a thematic break), and a page opening with a plain paragraph or a
  table row would lazily continue the `[meta]` line instead, which is the
  same failure with none of the visibility. Every tool emits exactly one
  text block and the fold is the only place a second one is prepended, so
  one change covers `web_fetch`, `web_search`, `web_crawl` and
  `web_screenshot`. Harmless where a client does keep the blocks apart: a
  trailing blank line is trimmed on render, and OpenCode already joins text
  blocks with `\n\n` of its own, so there it doubles a separator that was
  going to be there anyway and still reads as one paragraph break
  (Mart-Bogdan).
- The MCP server no longer dies on a stack overflow in a debug build. Tokio
  gives runtime worker threads 2 MiB of stack and the MCP server runs every
  tool call on one, while the fetch path needs more than that unoptimized:
  measured on the `fast` profile, 2 MiB and 2.5 MiB both overflowed and
  2.75 MiB was the first size that passed. A stack overflow is an abort with
  no error envelope, so `donsetch mcp` killed the whole session on the first
  fetch while the same fetch through the CLI was fine, because the CLI runs
  on the 8 MiB main thread. Workers now get 8 MiB, the same as the main
  thread. The released binary was never affected (the same path needs under
  256 KiB there), so this is a development-loop fix, and it carries an
  integration test that drives the real binary over stdio and goes red if
  the worker stack is left at the default.
- The handle-shape test no longer reads the process-wide config. It asserted
  `is_handle(...)` unconditionally, and `is_handle` returns false when
  `mcp.url_handles` is off, so on any machine where handles are disabled in
  the real config the test failed for a reason that had nothing to do with
  the code. The shape rules are asserted against `is_valid_handle_id` now,
  and the gate is asserted against the knob's own value, so it holds either
  way (Mart-Bogdan, #263).

## [4.2.6] - 2026-09-19

### Added
- Search plugins can report why they failed. The format-1 error envelope
  takes an optional `error_kind` (`invalid_key`, `credit_depleted`,
  `rate_limited`, `server_error`, `network_error`), classified into the same
  key states a native adapter derives from an HTTP status, so a plugin
  whose API key was revoked is parked instead of being spawned again on
  every search for the rest of the day. `keys list` shows the state,
  `doctor` warns about it, and re-registering the plugin is the recovery.
  An envelope without `error_kind` records no state, so every existing
  plugin keeps its behaviour. The parked cases also keep the plugin's own
  words: `keys add plugin --test` used to print a bare "invalid key" at
  exactly the moment a user is debugging credentials (googio).

### Changed
- The ghost no longer injects a script into the page before its own scripts
  run. It used to define `navigator.languages`, fill in `window.chrome` and
  `window.chrome.runtime`, and replace an empty `navigator.plugins`, on the
  theory that some launches leave those gaps. Measured against real Chrome
  on both backends (headful Xvfb and `--headless=new`), the gaps are not
  there, and every patch that fired moved the page further from a real one:
  real Chrome has no own properties on `navigator` at all, `chrome.runtime`
  is absent rather than present-and-empty, and `plugins` is a real 5-entry
  PluginArray with a working `item`. The README's "no JS injection" line is
  true now rather than aspirational, and it says what the page gets.
- `_meta.engines` carries one lane per provider the search tried, in walk
  order, instead of only the one that answered: each lane has its own wall
  time and a status (`empty`, `rate_limited`, `error`, `ok`). A caller can
  no longer read "Tavily answered" as "Tavily is the default" when Serper
  was asked first and came back empty and a monitor paged a provider change
  that never happened (#253).

### Fixed
- One entry the key-file schema rejects no longer discards the whole store.
  `byok-keys.json` was parsed as a unit and ANY error returned an empty
  config with "corrupt key file (...), ignoring", so a single hand-edited
  `"state": "dead"` cost every provider at once and the keyless answer that
  followed read as "donsetch has no provider fallback". The decode is per
  entry now: a rejected key is dropped and named on stderr, an empty key is
  dropped for the same reason the write path rejects it, and every other
  key keeps working. A file that is not JSON at all still degrades to
  empty, because nothing in it can be trusted.
- The Turnstile click never aimed at the widget: the lookup selector was
  invalid CSS (`iframe[src*=challenges.cloudflare]` carries an unquoted
  dot), and since it is one selector list, that single bad arm made
  `querySelector` throw for all three arms and the `.ok()` chain swallowed
  it, so every click went to a hardcoded point with nothing in the log.
  Verified on a real browser: the unquoted form throws SyntaxError while
  the quoted form matches, and `iframe[src*=turnstile]` alone is valid,
  which is what makes the dot the culprit. The values are quoted, the
  container of the hidden `cf-turnstile-response` input is the fallback
  (Cloudflare keeps the real iframe in a closed shadow root), and a failed
  lookup logs its reason (Mart-Bogdan, #257).
- A walled fetch reported `"verdict": "ContentOk"` beside
  `"code": "wall.captcha"`, because the success path's default reached the
  failure envelope. A failure never claims content now: a verdict the run
  actually earned is kept, and otherwise the failure names itself,
  `Blocked` for a wall and `Unknown` for anything else.
- A failed second solve pass left no trace step, so the escalation listed
  one `ghost-render` while the log showed two attempts. The failing pass
  records `solve-pass2` with "still walled" and its own ms.
- `[ghost] Xvfb started` was printed for a display that was reused rather
  than started.
- `cargo run` printed "ignoring DONSETCH_FEATURES: expected
  DONSETCH_<SECTION>__<KEY>" for each of build.rs' cargo:rustc-env values.
  They are reserved names now, not misnamed settings.
- The BYOK key store's CLI said "dead" for a key state the file does not
  accept. `keys list`'s legend printed one ✗ labelled "dead" for two states,
  its no-usable-key warning said "all keys are dead", `keys --help` said
  `reset` "fixes rate-limited/dead keys", and the store module's own doc
  called the states dead, while the serialized states are exactly `active`,
  `rate_limited`, `credit_depleted` and `invalid`, and anything else makes
  the loader warn "corrupt key file" and run with no keys at all. An
  operator who wrote `"state": "dead"` by hand, because that was the word
  the program taught, silently lost every key and read the keyless answer
  as "no provider fallback". Every human-facing string now names the state
  the file names. Strings only; no behaviour change. Reported by
  daniel-plescia.
- A short page that loads Cloudflare Turnstile's public embed
  (`challenges.cloudflare.com/turnstile/v0/api.js`) without a form was
  read as a challenge interstitial, so a browser fetch that had already
  passed the challenge never settled and ended `walled` after both
  solve passes. scrapingcourse.com's Cloudflare test page, solved in
  about 5 s on Windows, came back walled after 42 s; it returns the page
  in about 10 s now. The embed host alone is no longer an interstitial
  marker: it counts only with a `cf-turnstile` widget on the page, so a
  bare Turnstile shell still reads as a challenge. Two golden fixtures
  pin both sides: the solved page and the live interstitial, its
  per-visit tokens replaced (Mart-Bogdan).

## [4.2.5] - 2026-09-19

### Changed
- The npm package page carries a real README instead of the stub: the fourth
  tool (`web_screenshot`), the feature list, the full platform matrix with
  OCR/rerank availability per platform, the install troubleshooting notes,
  the sponsor tiers, and links to the docs. `package.json` gained a
  `funding` field, so npm shows a sponsor link on the package page, and
  search keywords that describe what the package actually is.
- The repository README was rewritten: 1090 lines to 700, sponsors moved
  from dead last to the fourth section with a nav link from the top, the
  v3 and v4 "what's new" sections folded into the feature sections they
  describe, the WRB results replaced by a pointer to the WRB repo, and the
  comparison table cut from 18 rows to 12 plus a short Firecrawl head to
  head. Two stale numbers fixed: the tests badge said 1270 while the body
  said 727.

### Fixed
- A crawl seeded on a page at the host root (`/p0.html`, `/index.php`)
  returned the seed alone, or nothing, with `complete: true`. The
  auto-scope rule that keeps `/tokio` on docs.rs inside `/tokio/*` was
  applied to the file name too, so the scope became `/p0.html/*` and
  every sibling link was filtered out before it reached the frontier.
  Separately, the quality gate skipped a low-quality page before
  harvesting its outlinks, and a hub page (a link list with almost no
  prose) is the lowest-quality page on a site and the one a crawl is
  seeded from. A root-level file now scopes to the host, and a skipped
  page still feeds the frontier (mnaza, #250, fixes #249).
- A resolver that could not answer (EAI_AGAIN: resolv.conf unreachable,
  SERVFAIL, a VPN flap) was reported as `network.dns` with
  `errorKind: permanent` and a do-not-retry action, the mirror of #248:
  the outage read as a dead name. It is transient now, while a name that
  does not exist stays permanent. Search enrichment no longer demotes a
  live result when the resolver times out during the prefetch, and the
  ghost probe's failure class and the search task status label kept their
  signals (mnaza, #251).
- Egress lane health learned the same variants: a proxy lane whose own
  name stops resolving is marked dead again, and a resolver timeout is
  counted as a timeout (the message reads "dns timeout", which the old
  `contains("timed out")` check never matched).

## [4.2.4] - 2026-09-19

### Added
- An in-process DNS cache. The host resolver is a network round trip on a
  box without a local caching daemon (public resolvers, no nscd or
  systemd-resolved), measured at ~55ms per lookup here, and one fetch
  asked for the same name at least twice: the SSRF guard, then the
  connect, plus once per redirect hop and once per page of a crawl. A
  4-page crawl of one host sent 12 DNS query batches; it sends 1 now.
  Positive answers only, cached for `fetch.dns_cache_ttl_secs` (default
  30, 0 disables). A failure or a timeout is never cached, so a resolver
  blip cannot block a host for the TTL, and the cache holds addresses
  rather than decisions: the guard and the connect still filter every
  address they dial, so a name that starts answering with a private
  address inside the TTL is still refused. The h3 lane now resolves
  through the same cache instead of running its own blocking lookup on a
  worker thread.

### Fixed
- The h3 lane built a fresh `chrome_150` browser profile per request
  instead of using the identity the fetch presents everywhere else, so
  its QUIC and TLS configuration could drift from the caller's profile.
  It now takes the caller's profile.
- A URL whose host does not resolve is a DNS failure, not a policy block
  (Mart-Bogdan, #248). The SSRF guard's DNS messages ended in "fail-closed
  SSRF guard", and the classifier matched that phrase before it matched
  "dns", so a typo, a dead domain or a resolver problem came back as
  `guard.ssrf` with `errorKind: permanent`: an agent branching on the code
  concluded the target was deliberately forbidden. A resolver TIMEOUT got
  the same permanent verdict even though a retry can work. `FetchError`
  now carries `Dns`, `DnsTimeout` and `Ssrf` variants, the tool error
  carries the code its variant declares, and the classifier reads that
  code ahead of the prose, so the mapping cannot drift with wording
  again. A resolver timeout is `transient` now, a private/loopback address
  is still `guard.ssrf`, and the post-action navigation guard reports the
  real failure instead of a hardcoded private/loopback verdict.

## [4.2.3] - 2026-09-19

### Changed
- The development loop and CI were rebuilt around what actually costs
  time. Local recipes now run a `fast` cargo profile (debug codegen for
  this crate, deps at opt-level 1, no debuginfo): an edit rebuilds in
  seconds instead of the 8-12 minutes a release-shaped whole-crate
  recompile cost. `just check` is the seconds-level signal, `just t` is
  the touched scope, `just tci`/`just bin-ci` keep release-profile parity
  on demand, and `just heavy` runs the tests that measure time and memory
  (soak, corpus, landmarks, live probes). `just all` no longer runs the
  suite: CI is the full gate and now runs it in parallel across the
  matrix instead of serially under the push hook.
- CI runs the full suite where a native warm toolchain makes it cheap
  (both Linux arches) and a platform-specific smoke set plus
  `clippy --all-targets` on the platforms whose cost is the link, not the
  test count. The heavy set and all five fuzz targets run nightly; pull
  requests fuzz one target. The pre-push hook checks both feature sets on
  the fast profile, which is the same net for seconds instead of minutes.
- `sccache` is used automatically when installed (`rust-sccache`), for
  rustc and for the C/C++ compilers, so recompiles across profiles,
  feature sets and branches become cache hits.

### Fixed
- The rerank model cache follows `DONSETCH_CACHE_DIR` and `[paths] cache_dir`
  like every other cache (Mart-Bogdan, #243). It read `dirs::cache_dir()`
  directly, so an override moved every cache except the model: a container or
  a side-by-side install read and wrote the real user cache while `doctor`,
  which checks the overridden root, reported the model as missing. The model
  download publishes atomically now: it wrote straight to the final path, so
  a concurrent first-use download could expose a half-written model, the load
  failed, and reranking was silently skipped.
- The page-history fingerprint describes the page, not the request
  (Mart-Bogdan, #246). It was taken over the rendered, focus-filtered slice
  with the request's own notices prepended, so two reads of one unchanged URL
  with different reading parameters looked like a content change: an agent
  alternating a focused and a full read got `changed` on every call, and one
  call's parameters became the baseline for the next.
- The profile label names the Chrome the build actually presents
  (Mart-Bogdan, #247). `--version`, the scorecard label and every recorded
  stealth baseline said `chrome-150` while the wire UA followed the detected
  browser, and the undetected-browser fallback was presented as a fact about
  the host instead of as a fallback.

## [4.2.2] - 2026-09-19

### Fixed
- The tier-1 persona fetch path (MCP `web_fetch`, and the CLI `fetch` that
  shares it) resolves `HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY` instead of
  dialing direct, and re-resolves it at every redirect hop the way the main
  fetch lane already did. Behind an egress that only allows outbound
  traffic through a forward proxy, every tool call failed with "Network is
  unreachable" while `donsetch doctor` reported egress healthy: two call
  chains into the same dialer, and only one of them read the ambient proxy.
  Search engine hops, the search prewarm fetches of result URLs and the
  render prefetch assets follow the same convention now. A direct dial on
  the prewarm lane did not just fail: it scored the result
  `QualityObs::Dead`, so live results were demoted to dead links because
  of the egress rather than the page. Reported by theangrykangaroo.
- The Xvfb readiness probe accepts a display that exists only in the
  abstract socket namespace. Xvfb binds its socket name both as a file
  under `/tmp/.X11-unix` and as a Linux abstract socket, but the probe
  looked only at the file. Under WSL that directory is a read-only mount,
  so the file can never appear: every launch spent the full 10s readiness
  budget waiting on it, then reported a healthy display as dead and fell
  back to the detectable `--headless=new` instead of the headful mode the
  virtual display exists for. The file is still probed first, so a stale
  socket is still read as dead. On WSL, tier-2 captures go from 19.1s to
  7.3s and run headful as intended.
- The mid-write daemon-restart test is causal instead of timed: the client
  waits for the child to close its own stdin before writing, so it no
  longer races `sh` startup on a loaded macOS runner. That race is what
  turned CI red on a documentation-only pull request (#239), as a failed
  spawn assert before and a 30s hang after.
- `donsetch doctor` probes the tool lane too. Its network check rode the
  generic fetch lane only, which is a different call chain into the same
  dialer than the tier-1 persona path that `web_fetch` and the CLI `fetch`
  ride, so a fault in that one chain was reported as healthy egress: the
  report above came in as a suspected deployment problem because of it.
  The check now reports `generic and tool lanes`, and says which lane
  failed when they disagree.
- Build hygiene, both found by review (Mart-Bogdan, #240, #241): the
  `guard` recipe's size test never evaluated (`$$(...)` is Makefile
  escaping, not just, so sh saw `<pid>(du -sm target | cut -f1)` and the
  test was silently false, which is why the bloat prune had never fired;
  it prunes past 25G now), and the `fuzz` recipe kept a hardcoded path to
  the budget wrapper instead of riding the `budget` variable like every
  other recipe.
- The CI test step's 30-minute cap was also the cold-build budget: a PR
  branch starts with an empty dependency cache, and on the macos-x86_64
  Intel runner a cold build plus the suite ran past 30 minutes and was
  killed mid-compile, reddening a lane with no test failure behind it.
  Raised to 60, which is a build-phase backstop only: a hung test is
  still caught by nextest's own per-test timeout.

## [4.2.1] - 2026-09-19

### Fixed
- `web_fetch` with a `selector` that matches nothing now returns the default
  rendering plus a notice instead of a different, worse one presented as
  success. The empty match set went on to the rescue paths, so the caller
  got a navigation-first page (`content_kind: Page`, quality 0.30 on the
  reported sites) with `content_ok: true` and no signal at all that the
  constraint had never been applied. It now behaves like `focus` and
  `section` already did: the constraint is reported as not applied, the
  content is what the same fetch returns without a selector, and the first
  line of it says so. Reported by daniel-plescia (#238).

## [4.2.0] - 2026-09-19

The reliability wave. Nothing new to learn: the same four tools, with the
sharp edges taken off the fetch, search and crawl paths, the clients, and
the build itself.

### Fixed
- Nested `Content-Encoding` headers are capped at 8 layers. A hostile
  server could answer with a deeply nested gzip body plus a matching
  header, and peeling those layers is recursive: the layer count chose
  the client's stack depth and spent up to 64 MiB of decompression per
  layer, bounded only by the response's own header length. Real
  responses carry one layer, rarely two.
- The HTTP/2 header decoder starts its dynamic table at the 65536 bytes
  we advertise in `SETTINGS_HEADER_TABLE_SIZE`, not at 4096. A server
  that keeps the default and never sends a dynamic table size update is
  entitled to index everything it inserted, so entries we had already
  evicted came back as `hpack: bad index N` and failed an otherwise
  valid response.
- `donsetch <command> --help` prints help for every command. The
  management commands used to run instead: `doctor --help` started a
  full health check, `update --help` checked the network, `rollback
  --help` touched the install, `mcp --help` opened a daemon on stdin,
  and `status --help` printed the status. `donsetch help stop` had no
  page at all.
- The ghost relay's upstream strike cache drops expired rows instead of
  holding every host it ever failed to dial for the life of the
  process, and its mutex no longer panics if it was poisoned.
- The crawl pace store gives every writer its own temp file and treats
  only temps older than a minute as abandoned. The store exists because
  separate processes crawl the same host, and a temp named after the
  host alone was shared by all of them: two concurrent stamps could
  interleave in one file and publish a row that no longer parses, and
  either side's prune could delete the other's in-flight temp before it
  was renamed, losing that host's floor.
- The pi extension sizes its client timeout from the call's own budget
  (`deadline_s`, `deadline_ms`) instead of a flat 120s. A crawl at its
  own default 120s deadline was racing the client timeout, and any
  larger legal deadline was unreachable through pi. `web_screenshot`
  also gets its own icon instead of the generic diamond.

- A server-controlled `Set-Cookie: ...; Expires=` header no longer reaches
  unbounded i64 arithmetic in the cookie date parser: the year and clock
  fields are gated per RFC 6265 5.1.1 before any math, so an absurd year
  or time makes the attribute fail to parse and the cookie stays a session
  cookie, instead of a panic under overflow-checks or a silently wrapped
  garbage expiry in release. (mnaza, #230)
- The last-resort raw-text fallback walker caps its recursion depth at
  300, matching the two primary HTML walkers: a deeply nested, text-poor
  page that reaches the fallback could overflow the tokio worker's
  2 MiB stack and abort the process on one request. (mnaza, #231)

### Changed
- MCP tool descriptions: the six parameters that inherited verbose CLI
  wording (`tier`, `section`, `shot`, and `deadline_ms` on both fetch
  and search, `intent`) now carry agent-facing strings. Every documented
  fact is preserved. Measured: `tools/list` goes from 9742 to 9591
  compact bytes (2436 to 2398 estimated tokens). The rest of the surface
  is structural JSON (enums, `anyOf`, `maxItems`, the nested actions
  object), not prose, so there is nothing left to trim without dropping
  a machine-readable constraint.

## [4.1.2] - 2026-09-17

The install-hardening wave: smaller npm installs, recoverable blocked
postinstall scripts, bounded offline behavior, and release plumbing that
keeps every distribution channel on the same binary.

### Fixed
- npm CLI installs no longer pull the Pi coding-agent peer dependency
  tree; the package remains dependency-free while Pi continues to provide
  its host runtime modules.
- The npm shim self-heals after pnpm/bun approval blocks or
  `--ignore-scripts`, with package-manager-neutral recovery guidance.
- The npm installer now supports HTTPS proxies, CONNECT tunneling,
  timeouts, retries, release mirrors, version stamps, and the
  `DONSETCH_INSTALL_TAG` testing seam.
- Musl detection no longer misclassifies glibc hosts with a secondary musl
  loader (#45); true musl systems receive a source-build command.
- Windows ARM64 uses the Windows x64 asset under emulation, and the Rust
  updater selects the same asset.
- Doctor MCP JSON escapes Windows paths and reports the `donsetch` npm shim
  (with `npx donsetch` as an alternative) instead of an internal path.
- `--version` skips update checks in CI or when requested and bounds the
  online check to three seconds.
- The Pi extension uses the active Node executable, allows long installs,
  and gives `donsetch doctor` guidance when initialization times out.
- Release publication now gates npm on all binary and checksum assets and
  copies the repository LICENSE into the package.

### Changed
- Build metadata environment names now consistently use the `DONSETCH_*`
  prefix; legacy user configuration variables retain their historical
  names.
- Homebrew and dsh downstream repositories can auto-track published
  releases through the npm release workflow.

## [4.1.1] - 2026-09-16

The bug-hunt wave: a real regression report turned into a universal
fix, plus two reliability fixes found hunting edge cases around it.

### Fixed
- Bare-`<br>` layouts keep their paragraph breaks on every path.
  `loose_text` is the shared DOM-to-markdown site that tier 1, the
  tier-2 ghost browser, the site adapters, and the focus/section
  excerpt renderers all funnel through, and it used to trim the
  `<br>` line-break sentinel away: a page built as bare text plus
  `<br>` tags (like the live-reported novel chapter with the
  `<br />` + CR + `<br />` + CRLF sequence) collapsed to one
  space-separated blob. The `<br>` now emits its sentinel in place
  and the shared post-processing turns it into real newlines, so a
  br/whitespace/br run yields a blank line between paragraphs,
  matching browser rendering. Covered by fixtures for the exact
  reported byte sequence, the plain `<br>` form, the single-br case,
  and the downstream focus renderer.
- The last-resort fallback extractor now tells a line break from a
  paragraph break the same way: one `<br>` breaks the line inside
  the paragraph, two in a row break the paragraph. It used to flush
  a paragraph at every `<br>`, splitting prose at every line break,
  and added a space after each break.
- The browser relay's per-host strike cache expires after ten
  minutes and clears on a successful connect. Three dial failures
  used to fast-reject a host for the whole process lifetime, even
  after the network healed and even after a successful connection.
- Docker aarch64 builds link again: the image now installs lld so
  the linker-fallback logic that hardens release builds applies
  inside the container too (aarch64 rustc output needs lld).

## [4.1.0] - 2026-09-14

The live-verification wave: every subsystem re-tested against the
real binary on real sites, and the bugs the unit suites could not
see are dead.

### Fixed
- Delta recrawls see the live page. The crawl fetch rode the
  revalidation cache, so a fresh-window entry was served back
  without dialing the origin and every recrawl compared the last
  crawl's own body, reporting zero changes forever. The crawl fetch
  path now bypasses the cache. Covered by an e2e test: the plain
  path serves the stale body with zero dials, the crawl path dials
  and sees the change.
- A SOCKS5 relay that refuses a host remembers the refusal and
  fails fast. Repeat-offender hosts ate a dial timeout per request
  (the tiktok ladder went 40s to 21s).
- Tier 1 follows redirects through the identity wrappers. The
  persona/class/UA lanes had no redirect loop and reported
  "blocked: returned HTTP 301" on sites that simply 301 to their
  real URL. One shared bounded redirect driver now.
- Chrome runs with stdin closed: a suspended SIGTTIN page could
  hang the ghost render.
- Wall detection classifies 200-class walls (the reddit nonce form,
  the amazon gate, "please wait" interstitials, the instagram
  AuthWall). A challenge page that arrives with HTTP 200 is not
  content.
- The last-resort DOM fallback is trusted: header/footer/nav/aside
  blocks are skipped, ghost text is accepted at 40+ chars
  non-login-only, and a final shell gate sits in front of the tool
  result. Facebook now gets the honest "the site renders an app
  shell without real content" instead of a success-looking blob.
- The search enrich pass is bounded. One slow top page could stall
  every cold search (2.0 to 4.4s observed). The enrich batch now
  runs under a 700ms deadline; stragglers drop to the SERP snippet.
  Per-stage timings (enrich/filters/topup) ride the search meta so
  a cold-path regression names its phase. Cold search is steady at
  2.0 to 2.3s.
- The no-rerank build compiles again: the rerank-gated topup_ms
  binding was consumed unconditionally, which killed the fuzz smoke
  and windows jobs with E0425.
- Stealth baseline re-captured for the current chromium 151.0.x:
  the client-hello extension ordering moved; user agent and every
  behavioral layer are unchanged.
- Dataset crawl stderr summaries report real page and char counts
  instead of "0 pages" while rows streamed on stdout.

## [4.0.0] - 2026-09-13

The agent web stack, rebuilt end to end. Same four tools, same
zero-config `donsetch mcp` default. Faster, stealthier, more
reliable, and honest about what it knows.

### Removed
- `web_answer` (the evidence pack) and `web_memory` (the local vector
  store), by my call. A fixed search-then-read pipeline and a
  memory-of-everything store strip the agent's control over the loop
  (which link, which budget) and spend tokens on pages the agent
  would not have picked. The agent owns search + fetch; DonSeTch just
  makes each of those calls god-tier. The search prefetch that the
  pack spawned is kept (web_fetch consumes it: a speed win with zero
  new surface).

### Fixed
- Persona locale is fail-closed sanitized before it can reach Chrome
  `--lang`, CDP `navigator.languages` injection, or an
  Accept-Language header. A corrupt on-disk persona or hostile
  `persona.locale` / LANG value can no longer break out of the JS
  array or inject header bytes; invalid values become `en-US`.
- A warm ghost whose viewport/locale no longer matches the incoming
  persona (quarantine re-mint) now relaunches instead of silently
  claiming the old identity. `web_screenshot` uses the same persona
  wire as tier-1.
- Cross-process host-pace rows are compared by host on read (FNV
  collision no longer shares a floor) and stale `.tmp` files from
  failed atomic writes are pruned.
- PDF glyph walk no longer panics when the first glyph's font has no
  PDFium-reportable name (Type3, missing BaseFont, over-long name).
  The mono-font check now bounds-checks the family index like the
  sibling dingbat flag; a crafted PDF can no longer abort the process
  (release `panic = "abort"`) on fetch. (#221)
- Search syndication dedup keeps punctuation in the title key, so
  `C++ Tutorial` and `C# Tutorial` (and dotted versions like
  `Rust 1.75`) no longer collapse into one result and silently drop
  the other. Only titles that are identical after case/whitespace
  normalization still dedup. (#222)
- `web_screenshot` omitted `full_page` now defaults to viewport on
  both CLI and MCP (MCP used to silently mean full-page).
- Fetch CLI long-help cites `--actions`, not the dead
  `--browser-actions`.

### Changed
- `donsetch config show` redacts bearer tokens and credential-bearing proxy
  values, including proxy pools, while still showing whether each field is
  configured and where its value came from.
- Browser version probes now apply one deadline to process exit and bounded
  stdout capture, terminate inherited-pipe descendants on Unix and Windows,
  and cap captured output at 64 KiB.
- Every runtime env read now flows through the typed config. The old
  env names keep their exact historical trigger semantics and still
  work in 4.0, but they are deprecated; `donsetch doctor` lists the
  ones your shell still sets and maps each to its config key. The
  hard cut lands in a later minor once the migration is done.

### Added
- **Egress fabric (v4 A):** search, crawl, fetch, and ghost share one
  process-wide proxy pool with durable lane health. Burned and dead
  lines survive restarts in `egress-health.json` (kill:
  `DONSETCH_NO_EGRESS_PERSIST`). When a pool is configured, `web_fetch`
  sticks to one exit per host and rotates on 429 / 407 / connect-dead /
  timeout; the lane stays pinned for the whole redirect chain (never
  mid-200-session). Kill: `DONSETCH_NO_FETCH_ROTATE`. Personas get an
  exclusive lane bind: a burned or foreign-persona exit is never
  reused for a new mint, and quarantine frees the lane. Per-lane RTT
  EWMA feeds search pacing and surfaces in `donsetch doctor --deep`
  as one line per lane (ok / slow / burned / dead / auth) with a named
  fix. Daemon preflight still benches dead proxies before the first
  query; crawl skips benched lanes and reports outcomes into the same
  health world.
- **Learning engine v2 (v4 B, local only):** per-(engine, intent)
  search trust EWMAs drive roster order (`search-trust.json` v2; empty
  intent maps seed every intent from engine-global history so a
  restart never re-learns a walled engine from zero). Domain profiles
  stamp which egress class their cookies were learned on; a Warm
  clearance vault is refused when the live lane is the other class
  (home-IP cookies never ride a proxy exit). Crawl host ladders
  (429 storms, robots delays) persist to `crawl-governor.json`
  (cap ~2k hosts, 7d TTL). Enrich/prefetch success density feeds a
  capped domain quality prior (`search-quality.json`, ±0.08 after
  ≥3 samples; kill `DONSETCH_NO_QUALITY_PRIOR`; walls and timeouts
  never count). Agent-outcome feedback (must_contain miss / thin /
  SoftNotFound) soft-demotes `class|host` in `outcome-feedback.json`
  (±0.05 after ≥2 misses; **default off** until the 24h soak proves
  it; enable with `DONSETCH_OUTCOME_FEEDBACK=1`; never extra fetches).
  `donsetch status` has an **improve** line
  (warm-hits, walled, cooldowns, flaky, low-trust/quarantined,
  quality hosts, outcome demotes) and `donsetch doctor --improve`
  explains the loop in ~10 lines with live local receipts and kill
  switches. No MCP tool, no telemetry, no cross-machine sharing.
  A 24h soak battery still gates any public improve claim.
- **Search v3:** adaptive early-return cancels stragglers once ≥3
  independent index families already agree on a top-3 URL (kill
  `DONSETCH_NO_SEARCH_EARLY`). Mojeek `empty-parse` (blocked as HTTP
  200) burns engine trust harder so it leaves the default width
  instead of occupying a slot every query. Compact snippets trim to
  180 chars. Query compiler splits `site:` / `filetype:` / `intitle:`
  out of the free text and only sends each operator to engines that
  honor it (DDG lite strips them so BM25 never ranks the literal
  token); post-merge filters enforce `site:` and `intitle:`, and
  `filetype:` keeps matching URLs plus extensionless download
  handlers (kill `DONSETCH_NO_QUERY_COMPILE`). `site:github.com`,
  `site:stackoverflow.com`, and friends also join the fan-out as
  that site's own API. A byte-derived SERP instant layer lifts
  featured snippets / instant answers / knowledge panels out of the
  organic list into their own slot with the source URL always
  present (never invents text; not cached; kill
  `DONSETCH_NO_SERP_INSTANT`). Code verticals are query-gated and
  stress-aware: StackExchange only on Q&A/error language, MDN only
  on web-platform tokens, HN only on release/announce; under pool
  stress HN drops first.
- **Doctor ultra (v4 D):** broader local coverage, same fast default.
  New checks: config posture (`NO_CONFIG_FILE` + `DONSETCH_CONFIG`
  conflict, missing explicit file, layer report), search health
  (engine trust, quarantine, quality/outcome receipts, BYOK key
  state counts, C kill-switch flags), clearance stores (routes.json
  counts, handles, cookie vault), crawl stores (governor host
  ladders, page-history size warning past 5MB), DNS resolution
  (independent of HTTP, names AAAA presence), and a captive-portal
  probe under `--deep` (`generate_204` must stay 204). State
  permissions now cover every secret-bearing store
  (`ghost-state.json`, `routes.json`, `byok-keys.json`) and
  auto-tighten to 0600. All new checks carry unit tests; live
  `doctor` on a real box is green with honest warnings.
- **ML-DSA ClientHello parity (v4 E1):** Chrome 151 pads
  `signature_algorithms` with ML-DSA 44/65/87 (IANA 0x0904/05/06).
  boring 5.2.0 finally names and verifies those codes, so the
  ChromeTrue wire advertises them (`mldsa44:mldsa65:mldsa87:` at
  the front). InterceptionSafe never sends them (a corporate MITM
  re-terminates without ML-DSA certs). Kill:
  `tls.mldsa_sigalgs=false` / `DONSETCH_NO_MLDSA_SIGALGS`.
- **Persona wire divergence (v4 E2):** per-domain personas now
  actually drive the wire. Tier-1 Accept-Language is persona-locale
  first (TLD/script kept as a lower-q preference so localized
  content still lands, without the classic en-US browser speaking
  perfect ru-RU JA4H tell). The ghost browser launches with the
  persona's viewport and `--lang`, and CDP `navigator.languages`
  matches. Quarantined personas fall back to the default wire.
- **Crawl polish (v4 F):** dataset JSONL rows carry
  `dataset_version: 1` in structuredContent; resume-token TTL is
  `fetch.resume_ttl_secs` (default 7200, clamped 300..86400) instead
  of a hardcoded 2h. Cross-process host politeness: crawls share a
  per-host last-stamp file under `<cache>/host-pace/` so a daemon and
  a CLI crawl of the same host respect one floor gap (kill:
  `DONSETCH_NO_HOST_PACE_FILE`; corrupt file = ignore). Canonical/
  binary skip and transient-vs-permanent retry were already on
  master; reconfirmed with tests.
- `just win-check`: type-checks the crate for `x86_64-pc-windows-gnu`
  from Linux (clippy, no linkage), both `--no-default-features` and
  the full feature set, so `#[cfg(windows)]` breakage from a
  Linux-only change surfaces before the push instead of in Windows
  CI. Needs mingw-w64; see CONTRIBUTING.md.
- One typed runtime config (`src/config.rs`, issue #193): every knob
  lives in a layered struct, defaults < `donsetch.toml`
  (`DONSETCH_CONFIG` or `<config-dir>/donsetch/donsetch.toml`,
  skippable via `DONSETCH_NO_CONFIG_FILE=1`) < `DONSETCH_<SECTION>__<KEY>`
  env names. Values validate loudly at load; unknown TOML keys name
  the offending file. `donsetch config show` prints each knob with
  its value and origin (`--markdown` for the reference table,
  `--legacy` for the old-name map); `donsetch doctor` warns about
  deprecated env names active in the shell.
- Resurrection reaches transport-dead URLs: a TLS handshake against
  a parked domain, a dead DNS name and a refused port now gate
  `archive=auto` resurrection the same way 404/410 do, while
  timeouts, resets and protocol errors stay excluded (a snapshot
  must never launder an unknown, and a reset can be an IP-level
  block that an archived copy would paper over). The gate reads a
  new `structuredContent.fetch_error` transport class recorded on
  every status-0 fetch error.
- Wayback snapshot serving survives wayback's own redirect
  interstitials: a thin capture is re-checked against wayback stub
  markers, and a stub chain-hops through up to 4 `<meta
  http-equiv="refresh">` targets when (and only when) wayback
  rewrote the target (`web.archive.org/web/<14-digit-ts>/...`); a
  live-web refresh target is never followed, because the URL we
  are resurrecting may still be dead, moved, or hostile.
- `web_screenshot` MCP tool: a rendered PNG of a page through the
  existing tier-2 browser (url, full_page, wait_ms). The capture is
  in-process only; the MCP result carries an image content block and
  a text note. Verified live against a real render (PNG header,
  image/png). The CLI ships the same render now that it was wired up:
  `donsetch screenshot URL [--full-page|--wait-ms N]` prints the
  receipt and, with the CLI-only `--out PATH`, writes the PNG with
  honest failure paths (bad path or missing path = stderr + exit 1).
- h3 lane hardening (mnaza, PR #169): every transport now exits
  through one point, so decompression and wall detection also apply
  to HTTP/3 responses (a challenge served over h3 no longer reports
  as clean content); alt-svc routes honor the server's own `ma=`
  lifetime instead of a constant; the HTTP/3 body reader stops at
  the shared 64 MiB cap before allocating; `routes.json` carries
  serialized TLS session material and lands owner-only (0600).
- Experimental HTTP/3 lane (opt-in via `DONSETCH_H3=1`) on a quiche
  0.29.3 fork that shares one BoringSSL build with tier-1. An h3
  route is learned from `alt-svc` response headers (same-origin
  only, proxies exempt) and persisted in the cache dir under
  `routes.json` together with the serialized QUIC TLS session. The
  lane stays off by default: on repeat visits the v1 one-shot
  connection shape measures slower than our reused h2 pool, and
  `DONSETCH_NO_H3` kills the whole path regardless. The h3 Client
  Hello reuses the same Chrome-true TLS builder as h1/h2.
  Transport parity verified live against curl --http3 on a
  1.4 MB page (852 ms vs 825 ms) and 0-RTT resumption arms and
  is accepted on repeat visits; the default stays on our reused
  h2 pool, which still measurably wins the same-or-faster gate.

- Local web memory for agents (`web_memory` tool + `donsetch memory`
  query): a bounded on-device index of pages this machine fetched.
  all-MiniLM-L6-v2 quantized runs locally on the same onnxruntime
  the search reranker uses; the model + tokenizer download once,
  sha256-pinned, into the cache dir and nothing ever leaves the box
  after that. Fetches, crawl pages and search snippets ingest
  automatically; `DONSETCH_NO_WEB_MEMORY` disables ingest and search;
  `DONSETCH_WEB_MEMORY_CAP` bounds the index (default 4000 rows,
  oldest-first eviction). Unavailable on builds without the rerank
  feature: the release builds all carry it.

- Adapter registry v1 (`donsetch adapters`): the named rewrite and
  extract adapters are now a registry, and operators can add more
  fetch-level rewrites as pure-data JSON plugins in
  `cache_dir()/adapters/` (one file per rule: hosts, optional path
  prefix, an https target template with one `{path}` placeholder;
  no executables or scripts, the fetcher's egress guards still
  apply). Bad files are skipped with a receipt and never break
  fetching; `DONSETCH_NO_ADAPTERS=1` stays the master kill switch.


- Native keyless Google search via the legacy mobile endpoint, using
  DonShadow without a browser or paid API. Seven selectable Nokia
  profiles (`DONSETCH_GOOGLE_PROFILE`, default `6230-03.15`), observed
  working in local tests; availability is not guaranteed. An explicit
  CAPTCHA permits one next-profile attempt in the existing thin-merge
  retry wave; successful profiles remain preferred per egress in
  memory, with circular advancement on CAPTCHA and no profile cooldowns.
  Profile selection resets on restart. HTTP 429 and other walls do
  not rotate. Native and
  browser Google share one ranking family but keep separate health.
- Route memory: fetches learn route health per tier (EWMA latency by
  route, failure classes, LRU-bounded store). Tier 1 rides healthy
  routes only; persistent failures quarantine and a background probe
  re-heals them when the block lifts; a replaced route never re-enters
  while still marked failed. Kill switches + `donsetch status` line.
- Persona store: long-lived per-domain identity records (fingerprint
  class, headers, session state) ride inside ghost pages across runs,
  with a coherence checker and a `donsetch status` line.
- Stealth scorecard: `doctor --stealth` grades the tier-1 battery
  (TLS/H2/header classes) with conflict codes; `--parity` diffs the
  live fingerprint against real local Chromium (JA4/JA3/H2/vector
  agreement). Weekly `stealth.yml` CI alarm on profile drift.
- Tier-1 request realism: navigation-class header sets per request
  class (document/rpc/embed), subresource shadow-fetching that
  reproduces real page-load traffic (assets behind the primary fetch),
  and tier-1 cookie persistence replaying returning-device sessions
  across runs. Each subsystem carries a kill switch.
- Prewarm: search hands a warm tier-1 pipe to the first-result fetch
  that follows it (hot-path time drops from roughly 550 ms wire
  build-up to about 25 ms served from RAM). Served/wire split is
  visible in `donsetch status`.
- `web_answer`: evidence-pack answer tool for chat-first MCP clients
  (query + token budget, up to a handful of pages, ranked citation
  graph, one-line answer). Kill switch `DONSETCH_NO_ANSWER_TOOL`.
- Crawl dataset mode: `--json` renders one JSON object per page
  (url/title/kind/markdown/chars/fetched_at/lastmod/parent), sorted by
  URL, deduped; skipped pages carry reasons. Best for machine-ready
  exports; plain text stays the default.
- Crawl delta recrawl: `--since-last` re-fetches pages and compares
  content fingerprints against crawl history; unchanged pages refresh
  history but drop out of results and budgets with skip reason
  "unchanged since last crawl". Replaces the old fixed 24 h window
  that silently missed quiet mutations.
- Crawl-shape: seeded reader-like frontier ordering (head-window
  jitter over the top ranks, topology preserved), so repeated crawls
  of one site stop replaying an identical mechanical order to access
  logs. Kill switch `DONSETCH_NO_CRAWL_SHAPE`.
- Adapters reach the crawl fetch path: the same rewrite pass
  `web_fetch` uses rides inside crawl fetches; the canonical URL stays
  the dedup/history key.
- Ghost browser pool: up to 16 warm browser slots keyed by persona
  identity and host affinity; a repeat hit on the same host lands on
  the browser that already carries that site's session state, and a
  persona switch inside a slot relaunches instead of inheriting
  another identity's fingerprint state. `donsetch status` shows the
  warm-serve receipt; `DONSETCH_GHOST_POOL_SLOTS` sizes the pool
  (default 3), `DONSETCH_NO_GHOST_POOL` reverts to the old
  single-slot path.
- MCP compat folding applies to `web_search` too: structured-content-
  only clients receive raw result URLs through the folded metadata
  block instead of losing them; the model-facing contract text now
  states it. (#165)
- Clarify compact search labels: counts describe search-index families
  that returned a URL, not independent sources corroborating its
  claims. The weak results message now refers to cross-index
  agreement. Ranking is unchanged. (#166)

### Changed

- Crawl pacing cleanup: the vestigial 0-100 ms skim dwell is deleted;
  self-inferred waits cap at 7 s while host-declared waits (Retry-
  After) stay uncapped and honored. All pacing lives in the crawl
  governor, pressure-adaptive.
- Dependencies: tokenizers 0.23.2, encoding_rs 0.8.40, brotli 9.0.0,
  zstd 0.14.0, psl 2.1.231, actions/checkout 4 -> 7.

### Fixed

- Security review batch (#216-#219):
  - `donsetch doctor` Bright Data zone probe hit `/zone/route_ips` twice
    (a doubled path that 404'd every configured zone). The ship path now
    passes the API root and builds the URL through one shared helper.
  - h3/QUIC dial now applies the same connect-time SSRF filter as h1/h2:
    a DNS rebind to a private/loopback address between the request-time
    check and the dial is refused. `DONSETCH_ALLOW_PRIVATE_EGRESS` still
    works as the explicit escape hatch.
  - BYOK provider error bodies are capped at 600 chars before they reach
    the agent, stderr, or the debug log (context DoS). serpapi additionally
    scrubs the URL-borne `api_key` from a reflected error body (key leak).
  - Crawl resume tokens that are not plain ASCII alphanumeric are refused
    before they index the filesystem, closing a path-traversal read-then-
    delete on agent-supplied `resume`.
- Browser backend aliases now share the typed enum as their single registry
  and normalize casing and surrounding whitespace across config sources.
  Unknown effective legacy values fail closed instead of silently becoming
  `auto`; a valid higher-precedence modern setting still overrides them.
- The ONNX reranker now consumes the validated `search.rerank_threads` value
  directly instead of leaking and reparsing a string, and reports configured
  values as coming from the layered config. `0 = auto` behavior is unchanged.
- Master hardening wave (overnight full-tree audit, every finding
  reproduced before fixing):
- h1: a connection that closes before Content-Length is satisfied now
  fails the transport instead of returning the partial body as
  success. The old reader scored truncated pages clean and stored
  them in the revalidation cache as Fresh, so every later fetch of
  that URL served the truncated page forever. The fix caught a lying
  Content-Length in my own egress-proxy test rig live (it claimed 12
  bytes and sent 10).
- h3: a QUIC connection that closes or drains mid-body is an error,
  same truncated-success class. The route drops and h1/h2 answer.
- Cookies: a hostile `Set-Cookie` with a multibyte month token in
  `Expires=` panicked the date parser, and with panic=abort in
  release that is a one-request remote kill of the daemon. Date
  tokens now parse by bytes. Cookie path matching uses the URI path
  only (a path-scoped cookie used to stop attaching on query URLs,
  against RFC 6265 and every browser). The jar enforces the RFC 6265
  section 6.1 bounds (4096-byte cookies, 100 per domain, 3000 total,
  4 KiB / 50-pair Cookie header), so a Set-Cookie flood can neither
  grow the jar for process lifetime nor emit megabyte headers.
- Ghost session vault: a live daemon's state save no longer erases
  fresh harvests or resurrects logged-out sessions. Vault writers
  (the logout clear, the session store, the tier-1 sync) stamp a
  vault epoch, and every save adopts whichever side wrote last.
- Crawl resume-only (empty url + resume token) consumed the token
  twice, always failed with "resume token expired or unknown", and
  destroyed the saved state in the process. One take, and the
  resume-only flow works.
- Search hot paths no longer initialize the reranker: the first
  `rerank::active()` on the search path blocked a tokio worker on
  the whole init chain, up to a 120-second model download. Report
  stamps now read a non-initializing check; ranking still
  initializes inside its own spawn_blocking.
- h2: a bodyless response whose header block arrives fragmented
  (END_STREAM on HEADERS, END_HEADERS on CONTINUATION) no longer
  hangs to the 30s timeout; a missing or unparseable `:status` is a
  transport error instead of a success with status 0; an
  unfragmented header frame honors the same 256 KiB block cap as
  continuations; response header names are lowercased like h1 so a
  nonconforming peer's mixed-case `content-encoding` cannot skip
  decompression and its `alt-svc` cannot skip h3 discovery.
- TLS: brotli certificate decompression is bounded by a take() cap;
  a hostile compress_certificate stream used to decompress to its
  full (potentially gigabyte) end before the declared-length check
  fired.
- Wall detection: bare prose mentions of PerimeterX, Imperva,
  Incapsula, Sucuri and Wordfence on healthy 200 pages no longer
  score Challenge (each false positive burned a warm retry, route
  memory and a paid bypass call). The challenge-specific markers and
  error-status co-signals still fire, pinned by tests.
- Revalidation cache: `Cache-Control: no-cache` is honored (stored,
  never served fresh); entries are keyed by cookie lane, so a
  jar-less search lane can never be served a logged-in fetch's body
  or the reverse; a 304 whose entry was evicted mid-flight fails
  honestly instead of scoring an empty body as Blocked.
- Crawl: a redirect out of the seed's host, scope, or robots rules
  is skipped instead of landing in results, dataset and history
  under its final URL. Frontier normalization re-encodes query
  strings (distinct URLs with encoded `&`/`=` collided in the
  seen-set and one of them silently never fetched). A hostile
  `<priority>NaN</priority>` can no longer poison a resume token.
  Too-deep items are skipped with a reason instead of aborting the
  whole crawl and discarding the frontier. A host's declared
  Crawl-delay is honored in full above the 7s self-inferred cap (a
  host declaring Crawl-delay: 30 actually sees 30s pacing), stored
  per host so concurrent crawls stop cross-polluting each other's
  pacing. The governor prunes idle per-(host, lane) clocks instead
  of growing them forever.
- MCP supervisor: a failed replay write followed by new client data
  no longer drops the held bytes; the held request folds into the
  new replay window.
- MCP tools: the fetch batch honors cancellation (a cancelled
  12-URL batch no longer runs every escalation to completion);
  web_screenshot honors deadline and cancellation with a 60s
  ceiling; an all-failed fetch batch classifies permanent vs
  transient like the search batch instead of always claiming
  "safe to retry"; a hostile multibyte wayback timestamp no longer
  panics a byte slice; oversized stdin request lines are bounded
  and answered with a parse error instead of growing the reader
  without bound.
- Search: SERP bodies cap at 3 MiB before the DOM parse (one broken
  proxy answering 200 with tens of MB stalled the whole fan-out
  past its deadline). BYOK results carry single-flight, so two
  concurrent identical queries bill the metered provider once, and
  the byok cache stores the provider's full top-12 (a first search
  at max=2 no longer serves later max=10 calls a 2-row slice as
  cached). Provider error bodies cap at 600 chars. `+` survives
  cache-key normalization, so "rust vs c++ performance" and "rust
  vs c performance" stop sharing one cache entry. The search cache
  serializes to disk outside its lock. The ddg_html retry lane
  reads its learned trust. Short API keys are never printed whole
  by `keys list`.
- Adapters: the JSON fast path honors focus/toc/must_contain/section
  (must_contain on an adapter-shaped URL used to hand the agent the
  full document against its own contract). PyPI normalization
  follows PEP 503 separator runs. The plugin loader opens the file,
  stats the handle and bounds the read: a swapped FIFO could hang
  the first rewrite and a swapped file bypass the size cap.
- h3 lane: DNS resolution runs off the reactor with the same 10s
  bound as the h1/h2 path; the platform trust store parses once per
  process instead of per request; the profile's accept-encoding
  rides the h3 request (bodies arrive compressed and the wire
  matches Chrome); a server-declared alt-svc ma= is capped at 30
  days; TLS session warm detection uses the same key the session
  store writes, so TFO actually arms on non-default ports and
  proxied lanes.
- Hygiene: handles.json is written owner-only (interned link URLs
  can carry query-string credentials); finished shadow-burst
  handles are reaped in daemons; timed-out CDP calls release their
  pending slot (a wedged tab used to leak one sender per call); a
  Page.navigate failure surfaces its real cause instead of a
  generic 20s timeout; egress dead-proxy and auth-fail reports use
  poison-recovery locks; config file-layer errors stop labeling
  themselves "invalid env value"; a non-UTF-8 modern env value
  warns instead of vanishing; `DONSETCH_CONFIG=""` is treated as
  unset; `donsetch help` no longer routes the removed answer/memory
  commands; the search help lists the real intent verticals.

- HTTP bearer configuration now fails closed: modern TOML/env tokens reject
  whitespace and non-visible bytes without echoing the secret, while legacy
  text tokens retain their exact historical value instead of being trimmed
  into disabled authentication. CORS/auth validation also runs before daemon
  work.
- `donsetch config show --markdown` now emits one complete Markdown table per
  config section, so section labels no longer turn the following knob rows
  into plain paragraphs.
- Modern `DONSETCH_<SECTION>__<KEY>` variables now fail loudly when a
  recognized value is not UTF-8 or when distinct names normalize to the same
  config key. Diagnostics identify the variable names without exposing their
  values, and collision handling no longer depends on environment iteration
  order.
- Typed config validation now rejects an out-of-policy TOML value with
  file attribution even when a valid higher-precedence env value would
  otherwise hide it; legacy out-of-range values remain warning-only.
- Browser path overrides now preserve source presence across the typed config:
  legacy empty values keep their historical override semantics, while modern
  empty values reset to discovery or ambient defaults. Explicit Chromium,
  CloakBrowser and Playwright paths remain literal.

- Legacy route-memory and bypass-cache controls compose in their original
  order under the typed config: the route-memory kill switch beats read-only,
  while a valid legacy bypass TTL applied after `DONSETCH_BYPASS_CACHE=0`
  re-enables the cache (and TTL zero disables it). TOML and modern env
  overrides retain their higher precedence.

- The supervisor's replay now survives a crash loop: the bytes
  replayed into a replacement were cleared from the unacked
  history, so a second silent death dropped them (reported by
  mnaza in #202, discriminating two-death test included). The
  live unacked history is also bounded to the same 1 MiB replay
  window on every append (keep the tail), not only at death time.

- The browser probe timeout now kills the whole process group, not
  just the parent: a wedged browser whose descendant held the stdout
  pipe used to hang `donsetch doctor` forever. The probe now fails
  at the timeout, bounded, on every platform.


- The MCP supervisor no longer loses a request buffered into a
  child that dies before consuming it. The write succeeds while
  the child is alive, so no EPIPE ever fires, and the death only
  surfaces on the next idle poll: the supervisor now replays the
  child's whole unacked history (bounded to 1 MiB, duplicated
  delivery preferred over a lost request). Caught by the macOS CI
  run timing the crash between a successful write and the idle
  poll.
- Crawl resume tokens survive concurrent crawlers. The store was
  one shared JSON map saved with load-modify-save, so two
  processes issuing tokens at the same time (the daemon plus a
  CLI run, parallel test processes) wrote stale copies over each
  other and fresh tokens read back as expired or unknown. Tokens
  are now one immutable file each under the cache dir; the legacy
  single-file store migrates on first touch, retires only after
  every entry lands, and the consume-on-resume semantics are
  unchanged. Caught by the Windows CI run while it beat on the
  shared store in parallel.
- `donsetch doctor --deep` no longer reports a valid Bright Data
  dynamic-IP unlocker (Web Access API zones and friends) as broken:
  the free zone probe costs nothing, and where the zone has no
  static route pool Bright Data answers 403 "Static routes not
  found". That answer no longer reads as a failed check: the
  probe skips with an honest, zero-credit note instead (reported
  by tripflex on #200). A 401 always stays a failure.
- Resurrection no longer claims "never archived" on shaky ground:
  the availability API is lossy and scheme-strict (a capture
  recorded under `http://` is invisible to an `https://` query), so
  an empty answer now falls through to the complete CDX index
  (scheme-canonical, `filter=statuscode:200`, last 5 captures)
  before `archive=only` reports anything, an unreachable archive
  answers `transient` with its own message instead of a false
  `permanent`, and a found-but-unusable snapshot names itself and
  its stage (`structuredContent.archive_stage`) instead of
  collapsing into the live error.
- `site:` queries no longer leak off-domain results through BYOK
  providers (issue #190): both BYOK exits (provider-first and the
  local-first fallback) sweep results through the same post-merge
  domain filter the local engine uses; goto/redirect proxies drop
  (fail closed), and the warm body prewarm runs on the rows that
  survive the filter.
- `donsetch login --logout DOMAIN` now also wipes the rendered-DOM
  cache of the logged-out domain (Mart-Bogdan, PR #188): a page
  fetched behind the session was a fourth persisted copy of the
  session, served back with no network hop for up to five minutes
  after logout. Unrelated domains' renders stay.
- Repeat BYOK searches now ride the same TTL'd disk cache as keyless
  results instead of re-billing the provider (issue #195): same query
  + intent replays from cache under a separate byok namespace, capped
  at 500 entries like the local path (mnaza, #197).
- The web-memory index persist stages to a PID+sequence-unique
  file per write (PR #191): overlapping persists (a crawl fires
  one per 256-row chunk and one on completion) can no longer tear
  `index.json` through a shared tmp inode and parse-fail the next
  recall to an empty index.
- Subresource shadow-fetching no longer aborts the daemon on a page
  containing `İ`, `K` or `Ω`. The scanner searched a `to_lowercase()`
  copy of the document for tag offsets and then sliced the original
  string at them, but `to_lowercase` is not byte-length preserving, so
  one such character shifted every later offset: assets silently
  dropped where the shift landed on ASCII, a mid-codepoint slice panic
  where it did not : and the release profile's `panic = "abort"` turns
  that into a daemon kill. Folding is `to_ascii_lowercase` now, which
  is byte-length and char-boundary preserving, and is also what the
  HTML standard specifies for tag and attribute names. `attr()` had
  the same latent pattern and is fixed with it.
- MCP text-only fold now covers OpenCode v1 (tested on 1.18.3):\
  unlike Claude Code / VS Code, OpenCode renders the `content` array
  and drops `structuredContent` entirely, so agents previously lost
  every compact state field (URL handles, `next_offset`, verdicts,
  error codes). Handshake detection now matches `opencode` and folds
  the state into the leading `[meta]` text block, same as the other
  text-only clients.
- A corrupt local embedding model no longer wedges every subsequent
  fetch. `ensure_file` recursed into itself with identical arguments
  when the file on disk failed its SHA/size pin, never removing it, so
  the same bad bytes were read forever : a stack overflow, or an
  infinite loop if the recursion was optimized into a tail call. The
  bad file is removed and the existing atomic download path takes
  over; a concurrent remover is tolerated with a receipt, any other
  removal failure is honest and immediate.
- Default-feature builds compile again (Mart-Bogdan, PR #174): the
  web-memory status receipt tested the rerank feature with a runtime
  `cfg!` so no-rerank builds failed the compile on three symbols
  behind the feature gate.
- `donsetch login --logout` now wipes the tier-1 echo of the vault
  from ghost-state.json, not only the registries the sessions
  replays through on the next start (issue #173).
- `routes.json` was rewritten on every alt-svc sighting, could grow
  without bound, and had no switch: re-vouches with nothing
  materially new (under a 60 s grace) are skipped before the disk
  write, expired rows never survive a persist, the row count caps at
  512, and `DONSETCH_NO_ALT_SVC` shuts the bookkeeping off (issue
  #175).
- Web memory re-embedded and rewrote its whole index once per row,
  putting up to one 20MB+ write on the answer path per hit: batch
  ingest embeds in one pass and persists once, the crawl path chunks
  at 256 rows, and ingestion runs on the blocking pool so a recall
  never holds a response past its deadline (issue #178).
- CI runs now concurrency-cancel per pull request only, never on
  master (Mart-Bogdan, PR #181).
- The alt-svc kill-switch test no longer excludes Windows
  (Mart-Bogdan, PR #189): the env-var mutations in it are not
  Windows-specific, so the guard was dead weight.

- Xvfb reuse gate now demands a bounded real-protocol answer
  (xdpyinfo within 2s) before handing a display to the pool, so a
  SIGKILLed Xvfb's tombstone socket can no longer wedge every
  tier-2 escalation behind an honest "devtools ws timeout".
- Ghost pool spill fix (mnaza): a same-persona pool previously
  funneled every distinct host into slot 0, since "any warm
  same-persona slot" outranked free slots and the daemon always runs
  one persona. Slot claims (persona key + host) are now stamped and
  visible to concurrent selectors at pick time under the meta lock,
  before the seconds-long browser launch, so a second in-flight host
  claims a free slot and a same-host job joins the in-flight claim
  and warm-serves it. An exhausted pool reuses our coldest own
  browser before evicting a stranger's. Their contribution lives as
  its own rebased commit on master (af13034).
- Search pacing uses cancellation-safe per-engine/egress admission;
  waiting is included in attempt deadlines and cancelled waiters
  leave no future-slot debt. Google HTTP health is isolated from
  legacy browser health; Google follows common failure and quarantine rules.
- Search retries retain completed peers when another retry times out
  and report retry timeouts explicitly, with the attempted Google
  profile when available. At most one retry per engine per search. Ordinary
  retries, including Google, keep a three-second budget including pacing.
- **#164 audit wave (S1-S6 in the search/fetch stack):**
  S1: version matching is boundary-aware; "5.2" no longer matches
  "15.2" or "5.20" but still matches "5.2.1" and "v5.2".
  S2: empty vertical results report no-results instead of success;
  engine OK counts and retry/cache gates were inflated.
  S3: plugin-hit truncation before URL dedup dropped, so oversize
  plugin output can no longer shrink the final unique count.
  S4: cache entries keep engine reports; cache hits return real
  engine evidence (old 4-tuple caches still load).
  S5: single-URL fetch with `budget_tokens` runs under
  `run_with_budget`: `deadline_ms` and MCP cancellation apply, and
  the budget bounds the page like batch mode.
  S6: BYOK plugin error envelopes cap at 600 chars, matching the
  stderr trim.
- Storage guard: bounded target-dir growth and pinned the cargo
  profile on every nextest run.
- Ghost-state counters now merge against the state on disk at every
  save, so a late save with a stale in-memory snapshot can no longer
  rewind lifetime counters (caught live: the pool warm-serve receipt).

## [3.6.7] - 2026-09-07

### Fixed

**Audit wave (2026-09-07): every finding from the post-3.6.6 refactor
audit, verified live before fixing, discriminating tests on the fixes.**

- **S1 (security):** the certificate-decompression callback reserved
  the SERVER-declared uncompressed length upfront; a hostile origin
  could declare 4 GiB and trigger the reservation before any byte
  arrived. Refused above 16 MiB (far past any real chain),
  discriminator-tested with the callback directly.
- **B2:** conditional revalidation headers (If-None-Match/If-Modified-
  Since) minted for the original URL rode every redirect hop; a
  colliding ETag on the target produced a false 304. Fixed + proven
  with an E2E rig: pre-fix the second hop carries the stale validator
  and the caller merges the wrong cached body; post-fix the redirect
  target answers a real 200. Reverting the fix fails the test.
- **B6:** the cookie export (`snapshot_for`) hard-coded `path: "/"`,
  widening path-scoped cookies on the export/import cycle. The real
  path is carried now (regression test).
- **B1:** the search single-flight follower read the cache mutex with
  a poison-panic; one transient panic mid-lock would outage every
  search in the daemon. Poison-safe like every other access.
- **E15 (curl parity):** the env proxy is re-evaluated per redirect
  hop against NO_PROXY; a redirect to a NO_PROXY-covered host dials
  direct instead of riding the proxy for the rest of the chain.
  Discriminator test: post-fix the second hop arrives origin-form at
  the direct server, pre-fix it arrives absolute-form at the proxy.
- **E4 (RFC 9112 6.3):** differing Content-Length values on one
  response are rejected as invalid (request-smuggling class); the
  same value repeated stays tolerated (HTTP/1.0 proxy reality).
- **E14:** the cookie `Expires=` date form is parsed now (IMF-fixdate
  + RFC 850 + asctime, RFC 6265 5.1.1 tolerance); date-expired
  cookies no longer live as session cookies or leak into the vault
  export. Max-Age keeps precedence. Canonical-vector tested.
- **E13:** an unparseable cookie Max-Age is IGNORED (RFC 6265 5.2.2:
  session cookie), not turned into a 1-second cookie.
- **E12:** `Vary: *` responses are never stored in the revalidation
  cache (Chrome parity; a stored variant would serve stale forever).
- **E11:** revalidation-cache eviction is FIFO by insert order, not
  an arbitrary HashMap victim.
- **E10:** layered `Content-Encoding` (`gzip, br`) peels both layers
  instead of a hard fetch error.
- **E1 (curl 7.86 parity):** NO_PROXY understands bracketed IPv6 and
  bare IPv6 literals, CIDR networks (`192.168.0.0/16`) and
  `host:port` entries.
- **E5:** unsupported proxy schemes (`socks4://`, `https://` upstream
  proxies...) are rejected at parse with a clear message instead of
  parsing as HTTP and dying at dial time with a confusing error.
- **E9:** the query-cache recency window for year mentions is
  generated from the clock ([current-2, current+1]); the hardcoded
  2024-2027 list would have made every 2028 query cache as evergreen.
- **E7:** the query-cache key embeds a stable u8 intent code instead
  of the Intent Debug string (renaming a variant used to remap or
  orphan old cache entries).
- **E16:** the BMP magic check now requires the declared file-size
  field to be plausible against the body length; a plain-text
  document starting with "BM" no longer classifies as binary.
- **E19:** the raw-text fallback thresholds are named shared consts.
- **L1:** the SSL_CERT_FILE/SSL_CERT_DIR bundle is cached keyed on
  (path, size, mtime); was re-read and re-parsed on every connector
  build (every fetch) in interception networks.
- **L7:** the async DNS-aware SSRF gate runs exactly once per
  request (inside the request path); the outer gate kept only the
  synchronous literal checks for cache-fresh returns, and the
  redirect hop's duplicate pre-gate is gone. Was 2x resolver RTT
  per fetch and per hop.
- **L2:** h1's naive `windows().position()` scans replaced by
  memmem (sublinear); the old loop was quadratic on slow-drip
  header responses.
- **L4:** the engine-health disk save is debounced by a dirty flag;
  was a clone + serialize + write on every uncached search.
- **L9:** the SPA-shape detector counts `aria-busy` markers with an
  ASCII-case-insensitive scan instead of lowercasing the whole
  document.
- **Q1:** unparseable proxy lines are counted and surfaced in
  `donsetch status` ("N invalid line(s) ignored") instead of being
  dropped silently.
- **Q3/Q4:** the wall-classification verdict is scored inside the
  response-finalizer (one site of truth instead of every caller
  re-detecting), and the egress label chain is a mapping function.

### Added

- **Structured-content compat for Claude Code / VS Code (issue #27,
  thanks Mart-Bogdan + maykura):** those harnesses show the model only
  `structuredContent` and drop the `content` array, so agents saw
  fetch/crawl metadata but never the page markdown. DonSeTch now
  detects them at the MCP handshake (`clientInfo.name`, matched
  case-insensitively against a known list; Claude Code's object-shaped
  `version` is tolerated) and, for those sessions, merges the two
  surfaces: the full structured state folds into a compact leading
  `[meta]` text block, the document stays a clean markdown text block,
  and `structuredContent` is omitted. web_search is exempt (its
  structuredContent is the richer surface). Every other client keeps
  the unchanged token-optimal split. Manual override:
  `DONSETCH_MCP_TEXT_ONLY=1` forces the compat shape for any client,
  which is also the escape hatch for newly discovered broken hosts.
  Compat mode is per-session on the HTTP transport; error results
  carry their stable code + escalation trace through the same
  `[meta]` fold. Verified end to end over both stdio and streamable
  HTTP against the real binary (default shape, compat shape, error
  path, search exemption, per-session isolation, env override).



### Fixed

- **The supervisor crash-recovery outlived the 3.6.6 SIGPIPE
  restoration** (mnaza, #163): pinning SIG_DFL process-wide killed the
  `mcp --supervised` parent exactly when a crashed child's stdin write
  returned EPIPE (the signal it exists to survive), and bypassed the
  stdio transport's graceful broken-pipe shutdown and the BYOK
  plugin's tolerant child-write path. CLI commands keep the quiet
  exit-141 pipe convention; `mcp` and the supervisor pin SIG_IGN for
  themselves. Discriminating test: on 3.6.6 the test process dies by
  signal 13, with the fix it passes.

## [3.6.6] - 2026-09-06

### Fixed

- **Crawl robots.txt `Crawl-delay: inf` aborted the crawl worker:**
  `Duration::from_secs_f64` panics on infinite or overflowing values,
  so a host declaring an absurd delay killed the lane. Delay is now
  clamped (finite + capped 60s) at every setter and re-clamped in the
  pacing math. Credit: mnaza (#155).
- **Sitemap `<loc>` URLs were used with XML entities intact:**
  `&`, numeric/char codes (`&#x27;`, `&#39;`) and CDATA wrappers
  stayed raw in every fetched URL, breaking query-string pages. Own
  minimal entity decoder with bounds; CDATA stripped inside `<loc>`.
  Credit: mnaza (#156).
- **MathML table-of-parts shapes were invisible in extraction:**
  layout tags (mtable/mtd/msup etc.) were absent from the recursion
  guard's tag list. Credit: mnaza (#157).
- **HTTP/1.1 1xx interim responses returned as the final response:**
  100 Continue/103 Early Hints from CDNs got mistaken for the real
  status, handing callers a hint block with an unframed body. Interim
  blocks skipped (a 1xx-class counter caps the stream; unexpected
  101 upgrades refused). Credit: mnaza (#158).
- **RSS/Atom close tags were matched case-sensitively** while the
  open already wasn't: `<LINK>` left a row half-parsed. Close scans
  are case-insensitive ASCII now (the open already were). Credit:
  mnaza (#159).
- **`tls.egress` was dead code:** the TLS classifier's two hints share
  the substring `SSL_CERT_FILE`, and the egress arm ran behind the
  cert-trust arm, so every intercepted-transport error landed on the
  cert guidance. The classifier's own opening sentences now drive the
  split, and the test composes both through the real function so the
  pair can't drift. Credit: mnaza (#160).
- **Plaintext HTTP via an authenticating proxy sent no
  Proxy-Authorization, and SOCKS5 tunnels carried absolute-form
  request lines to the target server** instead of origin-form. Both
  fixed with one shared `proxy_authorization()` builder + correct
  in-tunnel form. Credit: mnaza (#161).
- **One non-UTF-8 line in Chrome's stderr failed the whole ghost
  launch.** stderr is scanned lossy now (byte-level scan for wall
  markers), only the real failure paths depend on exact text.
  Credit: mnaza (#162).
- **`donsetch --help | head` printed a panic backtrace after head
  closed the pipe** (Rust masks SIGPIPE; the write's EPIPE panics).
  The default disposition is restored at start: silent exit 141 like
  rg/curl. The MCP daemon inherits it: a broken transport pipe means
  the client is gone, so an instant exit beats a stack dump.
- **The 3 tool subcommands leaked the agent-facing MCP description
  into `--help`** (LLM-voice paragraphs). Each now carries a short
  human description of its own: same facts, terminal voice.

## [3.6.5] - 2026-09-06

### Added

- **Fetch now survives TLS-intercepting egress networks (issue #154,
  thanks maykura):** cloud sandboxes and corporate networks often
  force all traffic through an HTTP proxy that re-terminates TLS with
  its own CA. Three fixes close the whole class: (1) `SSL_CERT_FILE` /
  `SSL_CERT_DIR` bundles are loaded into the trust store on every
  connector build (PEM bundles, DER files, directory scans), the one
  thing that makes re-signed certificates verifiable; (2) requests
  routed through an HTTP CONNECT proxy switch to an
  interception-safe handshake (no GREASE/permute/ECH/ALPS/cert
  compression/OCSP/SCT), because the middlebox's second TLS stack is
  what resets exotic ClientHellos, and stealth is moot behind a MITM
  anyway (SOCKS5 keeps the Chrome-true profile, TLS rides
  end-to-end); (3) the env-proxy convention is documented with a
  kill switch: HTTPS_PROXY/HTTP_PROXY/ALL_PROXY + NO_PROXY are
  honored, DONSETCH_NO_ENV_PROXY=1 disables them, and plaintext
  http:// through an HTTP proxy now uses raw dial + absolute-form
  request targets (the previous CONNECT-then-relative-form path was
  broken).
- Handshake failures now classify instead of dumping raw
  MidHandshakeSslStream debug fields: egress resets and cert
  verification failures each get a one-line message naming the exact
  fix (export the proxy, export the CA bundle), with matching
  `tls.egress` / `tls.verify` error codes and operator-level
  next_action text.
- `donsetch doctor` adds a "Fetch egress" check: resolved env proxy,
  kill-switch state, system + environment trust-store counts, and
  SSL_CERT_FILE loadability. The network check, when it fails while
  proxy env vars are set, now says the interception fix instead of
  "check your connection".
- E2E MITM test battery (tests/egress_proxy.rs): in-process HTTP
  CONNECT proxy with a re-signing TLS server proves trusted-CA
  success, untrusted-CA honest failure, and absolute-form plaintext,
  on the real Fetcher.

### Fixed

- **Crawl link/feed extraction could panic or drop URLs on pages
  with case-folding characters:** the extractors lowercase the whole
  document to fold tag names, then index the ORIGINAL at offsets
  measured on the copy. Unicode folding is not length-stable ('İ' U+0130
  = 2 bytes but lowercases to "i̇" = 3), so links after the first
  folding char were sliced mid-character (a str-slice panic: daemon
  abort in release) or one byte late (wrong span: RSS/Atom feed URLs
  silently dropped). Canonical/base/feed extraction now scans the
  original bytes with ASCII case-insensitive matching (tag and
  attribute names are ASCII, and ASCII folding is length-stable),
  which also removes the per-page whole-document lowercase
  allocation. Two discriminating tests: pre-fix one panicked and
  one dropped both feed URLs; post-fix both correct.

- **h1 chunked reader no longer allocates unboundedly:** a server
  that never sends the chunk terminator (or keeps the size line
  growing) drove an unbounded buffer in the response path. Chunk
  size lines and trailer sections are now capped. Credit: mnaza
  (#144).
- **MathML serialization could overflow the stack:** deeply nested
  XML structure recursed per node in extraction; a pathological page
  overflowed the stack and aborted the daemon. Iterative fallback
  on deep nesting instead. Credit: mnaza (#145).
- **Markdown links with `)` in the URL were cut off:**
  `[Mercury (planet)](https://en.wikipedia.org/wiki/Mercury_(planet))`
  truncated at the first `)`. A balanced-close scan now finds the
  real end of the destination. Credit: mnaza (#146).
- **Search intent matching fired on substrings:** the word
  "software" matched the `war` news marker (and similar accidents),
  silently downgrading engines and freshness weights. Intent
  markers now match on whole tokens. Credit: mnaza (#147).
- **A single non-UTF-8 byte on the MCP stdin killed the daemon:** the
  line loop exited on the parse error as if the client had closed.
  A malformed line now receives a -32700 parse-error response and
  the session continues. Credit: mnaza (#148).
- **`<pre>` code blocks closed their own fence:** content showing a
  nested ``` block (e.g. a Markdown syntax example) broke the
  outer fence and spilled the rest of the page into the code block.
  Fences now extend to at least the longest run of backticks in the
  content. Credit: mnaza (#149).
- **Docs-infobox adapter duplicated nested list items:** a nested
  `<li>` matched both the outer list's selector and its own,
  appearing twice and restarting ordered-list numbering. Nested
  matches are skipped and lists render through the shared nested
  list helper instead. Credit: mnaza (#150).
- **String JSON-RPC ids could never be cancelled:** cancellation
  keyed on an `i64`, while the JSON-RPC spec allows string ids
  (UUIDs etc.), so requests from such clients ignored `notifications/
  cancelled` forever. Cancellation keys now cover both id shapes,
  with `7` and `"7"` kept distinct. Credit: mnaza (#151).
- **Supervised mode dropped in-flight responses on client EOF:** a
  one-shot client that closed stdin right after the request got
  nothing back, because the supervisor exited on EOF and the exit
  killed the stdout forwarder mid-response (and skipped the
  daemon's own graceful shutdown). EOF now waits for the daemon to
  drain and answer, with a bounded timeout, forwarding all output;
  and the rapid-restart counter forgives old crashes. Credit: mnaza
  (#153).

## [3.6.4] - 2026-09-05

### Fixed

- **News freshness treated future-dated items as stale:** a negative
  days-since count fell through every freshness arm to the stale 0.85
  weight, and the freshness test used hardcoded dates that would rot.
  A future date is a skewed clock and deserves the freshest weight;
  the test now walks the tier boundaries relative to today.
  Credit: mnaza (#143).
- **Char-boundary slice panics (panic=abort means daemon death):** the JSON-LD metadata search, the `\u` escape decoder, PDF date parsing, `doctor`'s key masking, and the Xvfb stderr-diagnostic path all sliced/truncated at raw byte positions, which panics inside a multibyte character on any non-ASCII input. All cuts now pull back onto `floor_char_boundary` or go char-based. Credit: mnaza (#133, #141).
- **BYOK transport errors leaked the request URL, SerpApi keys included:** a failed DNS/refused/TLS call rendered the full `reqwest` error, which for SerpApi embeds the key in the query string, into the model-visible `last_error`, CLI stderr and debug log. All ten providers now go through one `from_transport` mapping that uses `without_url()`, with a test proving the key is gone. Credit: mnaza (#134).
- **`keys export`/`proxy export` wrote credentials world-readable:** files were created at the umask default (0644) and tightened only afterwards, with the chmod failure silently ignored. New `write_private` opens owner-only (0600) from the moment the file exists and re-tightens an existing file. Credit: mnaza (#139).
- **Self-update left a stale `libonnxruntime.so` beside new binaries:** `-u` swapped only the binary, so Linux self-updaters kept the old runtime (e.g. one needing GLIBC_2.38) and OCR/rerank stayed dead while `doctor`'s presence check said fine. The update now stages, backs up and atomically swaps sibling runtime libs, and `--rollback` pairs the previous binary with its previous lib. Credit: mnaza (#136).
- **`--rollback` could destroy the previous version:** the current binary was copied over `.bak` before the final atomic rename, so a rename failure (sticky-bit dir, immutable file) discarded the only copy of the version being rolled back to; the Windows path also returned exit 0 when its copy failed. The swap now stages everything first and keeps `.bak` untouched until the rename has succeeded. Credit: mnaza (#137).
- **`must_contain`/regex probe excerpts missed the match on non-ASCII pages:** the substring path searched a separately lowercased copy (offsets drift when case folding changes byte lengths) and both paths fed byte offsets into a char-indexed window, so on any page with non-ASCII text before the hit the excerpt landed past it. Everything now goes through one case-insensitive regex with a byte-window literal fallback. Credit: mnaza (#140).
- **Data tables lost their row labels:** `<th scope="row">` cells were collected per-row from a `<td>`-only select, so every label vanished and the remaining cells shifted one column left. One select over `th, td` in document order keeps the column alignment. Credit: mnaza (#135).
- **Proxy passwords containing `@` broke parsing:** auth split at the first `@`, so `p@ss` became user `alice`, host `p`. The address cannot contain `@`, so splitting at the last one is the only correct point. Credit: mnaza (#138).
- **Ghost escalation budget could wrap to `usize::MAX` under concurrent workers:** a load-then-decrement race let two workers both pass the budget check, wrapping the counter and deleting the crawl's cost ceiling. `fetch_update` makes the decrement atomic. Credit: mnaza (#142).

## [3.6.3] - 2026-09-05

### Added

- **Windows binaries carry a version resource:** Explorer, Task Manager,
  UAC prompts and `Get-Command` showed no publisher, description or
  version. `build.rs` now stamps `VERSIONINFO` derived entirely from
  `Cargo.toml`: `FileDescription` the display name, `Comments` the
  package description, `LegalCopyright` the license. The numeric
  `FILEVERSION` carries `MAJOR.MINOR.PATCH`, the string field the full
  version, and a version suffix marks the build unofficial (`rc`/`beta`
  set `VS_FF_PRERELEASE`, anything else `VS_FF_PRIVATEBUILD`). Best
  effort: a missing `rc.exe` warns instead of failing the build.
  `CompanyName` is left as a disabled hook : there is no publisher to
  claim.
- **`serverInfo.title` in the MCP handshake:** MCP separates the
  programmatic identifier from the display label (`title`, optional
  since 2025-06-18), so clients that prefer it now show `DonSeTch`
  instead of the `donsetch` package id. Older clients ignore the field.

### Changed

- **One source for the product name:** hardcoded in 16 places across the
  CLI, it now lives in `src/display_name.rs` (`donsetch::DISPLAY_NAME`),
  read by the CLI titles, the MCP title and build.rs alike : the last by
  `include!`, since a build script cannot `use` items from the crate it
  builds.
- **`donsetch help` header now reads `DonSeTch`,** not the lowercase
  `donsetch`: the invocation name is already on the `USAGE:` line below
  it. Every `USAGE:`/`Usage:` line still shows the command exactly as
  typed.

### Fixed

- **False-like private-egress values no longer disable SSRF guards:**
  `DONSETCH_ALLOW_PRIVATE_EGRESS` previously enabled private egress from
  presence alone, so `false`, `0`, an empty string, or an unknown value
  bypassed the URL, DNS, and socket checks. One shared fail-closed parser now
  accepts only `1`, `true`, or `on` (case-insensitive, with surrounding
  whitespace ignored); malformed and non-Unicode values remain disabled.
- **Engine trust EWMA was eroded by infra failures:** the quarantine
  gate excluded `dead-proxy`/`auth-fail`/`no-results` but the trust
  EWMA only excluded `no-results`, so dead egresses and BYOK key
  problems quietly dinged engine trust (the ranking weight) for
  failures the engine had nothing to do with. One shared predicate
  (`is_engine_fault`) now drives both, with a table test. Credit:
  mnaza (#124).
- **Ranking `topup()` could leave the result vector non-sorted past
  its depth-8 prefix**: the score nudge could push `results[7]`
  below `results[8]`'s untouched score (a near-tied pair straddling
  the top-up depth boundary), and callers taking more than
  `depth` results (merge keeps 12; top-up runs at depth 8) got a
  slice whose rank order contradicted its score order at that
  boundary. `topup` now re-sorts the whole vector (a provided
  testable `apply_topup_scores` helper), with a discriminating
  boundary test. Credit: mnaza (#125).
- **Search (S-)handles were the one unbounded in-memory store in a
  daemon meant to run forever:** every tool search call minted up
  to 12 fresh S-handles into the handle table and nothing ever
  evicted them (every sibling structure is bounded: L-handles
  2048 LRU, search cache 500, prewarms 10, HTTP sessions 1024,
  crawl governor 1024). FIFO cap of 2048, oldest-minted evicted
  first, with a discriminating bound test.
- **Search validation failures reported the wrong error kind**:
  `search_error` declared `errorKind: "transient"` (with an engine
  escalation trace) for `validate_query` rejections that never
  contacted an engine, contradicting the function's own caller
  comment and the retry taxonomy, and mislabeling the CLI exit
  code for a non-retryable input error. `SearchFailure` now carries
  the kind (permanent for bad input, transient for exhausted
  engines/providers), the permanent path drops the false escalation
  trace, and the batch path composes kinds (any transient variant =
  retryable batch). Four tests. Credit: mnaza (#126).

## [3.6.2] - 2026-09-05

### Added

- **Ghost SERP cascade lane:** when the plain-HTTP fan-out AND its retry
  wave leave the merge thin (<3 working lanes or <15 hits), one browser
  render through the shared ghost hook fetches Google's 2026 JS-shell
  SERP (plain HTTP gets 0 result anchors; the browser render parses with
  the existing layered parser). Joins the merge as the independent
  `google` index family (5 keyless families instead of 4). Costs zero
  when healthy (never fires), trust/quarantine shared with the `google`
  base, honest `google_ghost` engine reports. Kill switches:
  `DONSEEK_NO_GHOST_LANES`, `DONSEEK_FORCE_GHOST_LANE` (dev bench).
- **Persisted engine health:** trust EWMAs + failure streaks live in
  `search-trust.json`, so a benched engine stays benched across daemon
  crashes instead of re-paying three failure lanes after every restart.
- **Corroboration on the model surface:** compact search lines carry the
  independent-index-family count per result (`· 3 sources`), the same
  math the ranking consensus uses.
- **Ranking top-up on page truth:** after enrichment swaps in real page
  titles/descriptions for the top slice, the cross-encoder gets a
  bounded ±0.1 nudge on close calls (`DONSEEK_NO_TOPUP` = A/B switch).
  Bench A/B: head-10 corpus MRR 0.75 → 0.80 with the top-up.

### Fixed

- **`donsetch login` post-login probe aborted the CLI process:** the
  probe and the CDP endpoint poll built `reqwest::blocking` clients
  inside the tokio runtime context, which is a documented reqwest
  panic (and with `panic = "abort"`, a hard process abort). Reproduced
  on master: `probe_domain` in a tokio test kills the process. Fixed
  by running the probe on a dedicated thread and converting the
  endpoint poll to an async client. Both paths regression-tested
  under the runtime. Credit: mnaza (#122).
- **Linux warm-connect (TFO) path shipped three real bugs in 3.6.x:**
  (1) `sockaddr_of` returned a pointer to a local inside its own match
  arm: dangling-pointer UB, benign only by stack-layout luck (the
  shipped path "worked" by accident of stack reuse);
  (2) `from_ne_bytes(...).to_be()` reversed the IPv4 octets on every
  little-endian target, so warm TFO connects dialed octet-reversed
  addresses (203.0.113.7 → 7.113.0.203), always failed, and silently
  fell back to a plain connect: warm TCP Fast Open never actually
  worked on Linux in 3.6.x, and the fix makes warm connects genuinely
  faster (fewer round trips on repeat-navigation origins);
  (3) the raw `libc::connect` on a TFO-requesting socket is a real
  blocking syscall that ran inline on the executor thread: measured
  against loopback by the author at ~135s vs ~220µs for a plain
  connect, silently defeating the outer connect timeout. Fixed with
  `spawn_blocking` + honest fallback to a plain connect. Structs now
  returned by value, execute-test covers the executor-freedom pattern
  with a stated caveat. Credit: mnaza (#123).
- **search --json lost titles/snippets for machine consumers** (compact
  contracts, v3.6.0): the model surface (structuredContent) stays
  compact, but the client-only `com.donsetch/search-debug` namespace now
  carries the full per-result machine view (title/url/snippet/score/)
  and the CLI `--json` re-materializes it into `meta` for pipelines.
  The in-repo search bench had silently gone 0/30 because of the loss:
  found live, restored, and the bench now measures real recall
  (snippet accuracy 96.7% over the 30-question corpus, MRR 0.80).
- **`consensus` double-counted same-engine ranks** in the JSON meta: a
  Yahoo URL at two ranks read as consensus 2 for one opinion. Now counts
  index families (same math as ranking), matching its own field name.
- **Enrichment demoted slow-alive pages as dead links:** transport
  timeouts no longer halve a result's score; only refused/DNS-dead/
  4xx/5xx answers do (slow ≠ dead).
- **Single-flight stampede:** two identical searches at different
  max_results each paid a full fan-out; the flight now keys on
  query+intent since the leader publishes the full top-12 anyway.
- **Oversized/empty queries** now fail fast with a clean message +
  next_action on BOTH paths (BYOK providers included), instead of
  burning a fan-out: `donsetch search "<862-char query>"` no longer
  reaches exa/engine endpoints.
- **Search-health single write per search:** trust snapshots now save
  once per completed search (not per engine outcome).

### Changed

- **Google News snippets** now carry `Publisher · date` instead of a bare
  RFC-822 date string (a date alone says nothing about the story).
- **search --json engines list** dedups engine names (an engine surfacing
  a URL at two ranks is one opinion, same as the markdown surface).
- **Bench harness:** `bench/search_quality.py` results cache note + the
  search invocation verified against the current CLI arg surface.

## [3.6.1] - 2026-09-05

### Changed

- **Compact MCP contracts:** model-facing tool schemas now keep lifecycle
  guidance on the tool and field-specific rules on each parameter, while
  preserving the full CLI help. Search, fetch, crawl, and batch responses
  render evidence once, retain actionable routing and recovery state, and
  move bounded diagnostics to client-only `_meta`. The three existing tools,
  acquisition, ranking, explicit query grouping, and fallback behavior are
  unchanged. tools/list schema tokens dropped from ~3.5k to ~2.0k (measured).
  Credit: adaaaaaaaaaaaaaaaaaaaaa (#120). CLI stats footer updated in the
  same change set to read moved telemetry from `_meta`.
- **CLI multi-fetch markers:** `donsetch fetch url1 url2 ...` prints an
  explicit `### [n] URL` boundary before each result, matching the MCP
  batch layout; large batches are parseable again.
- **README honesty:** token and envelope claims updated to the compact
  contracts (2.0k tools/list, model-state vs client-telemetry division).

### Fixed

- **`chrome_h2_probe` non-Linux CI:** gate the Linux-only imports,
  ALPN callback, and frame-decoding helpers together with the probe entry
  point, so `cargo clippy --all-targets -- -Dwarnings` does not compile them
  as unused code on Windows or macOS.
  Credit: adaaaaaaaaaaaaaaaaaaaaa (#121).
- **pi extension fetch badge:** the via-cache/via-ghost label reads the
  tier from the compact-contract debug payload, so the badge survives the
  new envelopes (and still falls back to the old surface).

## [3.6.0] - 2026-09-04

### Added

- **Self-improvement engine upgraded: fail-fast wall memory + background
  pre-solve.** The domain profile now remembers when a wall survives REAL
  browser solves (not just tier-1 challenges): two consecutive
  wall-persisted passes put the domain into a solve-cooldown with
  exponential backoff (15 min base, doubling, 2 h cap). Inside the
  cooldown a fetch answers honestly in milliseconds instead of burning
  a 20-40 s browser cycle per attempt. The memory heals itself: a
  successful solve or a tier-1 cold success clears it. Searches now
  opportunistically pre-solve the top result's domain in the
  background while the agent reads results (bounded: one in flight,
  top result only), so the follow-up fetch lands warm. Wall failures
  in the ghost path feed the same memory, and warm routing still
  requires a verified tier-1 replay.

### Added

- **Stealth floor rebuilt (v3.6 line, part 1): wire-truth tier 1,
  capture-driven, no guesses.** A dev rig now captures the REAL
  browser's HTTP/2 byte stream (examples/chrome_h2_probe.rs: real
  Chromium against a raw-boring acceptor) and parity tests are
  generated from those captures, never hand-edited. From the first
  capture batch: request HEADERS now carry Chromium's PRIORITY flag
  + 5-byte priority block (exclusive=1, dep=0, weight=255), the
  `priority: u=0, i` header moved to h2-only exactly where Chrome
  puts it, the cookie header now sits after sec-fetch-dest /
  before accept-encoding, and sec-ch-ua now reflects the ACTUAL
  host browser: greased brand `"Not=A?Brand";v="99"`, Chromium
  first, and the `Google Chrome` brand only when the host binary
  really is branded Chrome (distro Chromium gets the two-brand
  list it actually sends). Warmer connects on Linux now request
  TCP Fast Open (TCP_FASTOPEN_CONNECT) for repeat-navigation
  origins, matching Chrome's behavior, non-fatal everywhere.
- **Wall classification + escalation floor.** Cloudflare's
  explicit `cf-mitigated: challenge` header now classifies a 403
  as a challenge (glassdoor-class pages whose markers sit 100KB+
  deep; error-status bodies get a widened 256KB marker window).
  Ghost solves get a solve-grade second pass (warm re-render
  when the first render settles on an invisible wall), and big
  SPA DOMs no longer settle on 80 visible chars of shell: they
  need 800+ visible chars or a scroll kick, so product-page
  style hydration is waited out instead of snapshot-mid-load.
- **Dev rig: chrome_h2_probe** (examples/, dev-only, never
  ships): byte-exact h2 capture of the installed Chromium,
  incl. HPACK decode via our own decoder.


- **`donsetch login`: authenticated sessions for gated sites.**
  `donsetch login x.com` opens a real browser on your display (a
  dedicated profile, never the automation one): you sign in yourself,
  press Enter, and donsetch harvests the session cookies into the
  existing 0600 vault. Tier-1 fetches and tier-2 renders of that
  domain replay the login automatically, no daemon restart needed,
  and the per-call vault resync makes logouts (and seconds-old
  logins) take effect live. Credentials never enter the process:
  no keystroke capture, no screenshots, no CDP attach before
  Enter, and `auth-state.json` stores masked metadata only (names,
  counts, expiries, probe verdicts, never values). Ships with
  `--list`, `--status`, `--logout`, `--import` (Netscape
  cookies.txt, the server/CI path), multi-site mode (bare `login`),
  a post-login wall probe (redirect-to-/login, 401/403), a doctor
  check, hostile-input hardening (userinfo URL rejection, IDNA,
  loopback ports), and a 12-test integration battery including a
  live local gate-server E2E of login → gated fetch → logout →
  re-gated fetch.

### Fixed

- **`Proxy` and BYOK `KeyEntry` derived a plaintext `Debug`:** neither
  type has a live call site that formats it with `{:?}` today, but
  nothing in the type system stopped one from being added later and
  silently leaking a proxy password or a BYOK API key into a log or
  error message. Both now redact the secret field behind a hand-
  written `Debug` impl; `ProviderConfig`/`ByokConfig`'s derived
  `Debug` picks up the redaction automatically through the nested
  `KeyEntry`.

## [3.5.2] - 2026-09-03

### Added

- **DeepSeek Harness (dsh) native plugin:** first-class dsh support
  in a separate repo, [donsetch-dsh](https://github.com/dondai44423/donsetch-dsh).
  One install line (`dsh plugin --profile web add github:dondai44423/donsetch-dsh`)
  gives every dsh agent the full web suite as native `donsetch_*`
  tools: in-process registration on the harness registry (permissions,
  timeouts and cancellation apply like any native tool), platform
  binary auto-download with SHA256 verification against the release
  sidecar, auto-updates tracking DonSeTch releases, live pickup of
  `donsetch keys add` config changes from the terminal, call/result
  cards in the Web workbench, and a `donsetch_status` self-diagnostic
  tool. Keyless engines work out of the box: no API key required.

### Added

- **BYOK search plugins:** platforms without a native adapter can
  now be hooked through any user-registered executable that
  answers a tiny stdin/stdout JSON contract (format 1:
  `{query, max_results, intent, deadline_ms}` in,
  `{results:[{title,url,snippet?,score?}], degraded?}` out).
  Register with `donsetch keys add plugin <name> --cmd '...'
  [--timeout N] [--test]`; the plugin then joins the same default
  provider / fallback chain as natively supported keys, with
  attribution, dedup, and rerank handoff unchanged. Any language
  works. Reliability is enforced on our side: direct exec (never
  a shell, argv tokenized once at registration), hard per-plugin
  timeout with SIGKILL + kill-on-drop (MCP cancellation can never
  orphan a child), 8 MiB stdout / 64 KiB stderr caps, overflow
  kill, concurrent stderr draining (no pipe deadlocks), one
  attempt per call with honest errors, graceful fallback. Names
  are validated against native providers, keyless engine ids and
  "local". New doctor check reports registration state and warns
  on missing program files; `keys list` renders the plugin
  section; `keys default` accepts plugin names. Native support
  for big/keyed providers keeps coming - plugins are the bridge
  for everything else. (README BYOK plugins section documents the
  contract.)

### Fixed

- **`DONSETCH_HTTP_CORS` without `DONSETCH_HTTP_TOKEN` was a silent
  drive-by footgun:** CORS and bearer auth on the opt-in HTTP MCP
  transport are independently optional env vars, so enabling
  permissive CORS (any origin) without also setting a token left
  the server wide open: any webpage in a local browser could POST
  arbitrary MCP tool calls (fetch/crawl/search, including the
  `actions` browser-automation surface) with no authentication, the
  classic "localhost server + permissive CORS" drive-by pattern.
  The HTTP transport now refuses to start with that combination
  instead of silently accepting it, with an error pointing at
  `DONSETCH_HTTP_TOKEN`.

## [3.5.1] - 2026-09-03

### Added

- **Bright Data connection UX and diagnostics:** `donsetch keys add
  unlocker|brightdata` now validates the key and zone shape at add
  time and prints the active zone; `donsetch doctor --deep` adds a
  FREE live zone probe (the route_ips endpoint validates token +
  zone before the first paid call) and the default doctor shows
  the daily-cap usage, solve-cache state and kill-switch state for
  the solver and the SERP key state.

- **SerpBase as a BYOK search provider (PR #109, gefsikatsinelou):**
  Google SERP via serpbase.dev with the X-API-Key auth their docs
  specify, business-status envelope handling (1001 unauthorized
  marks the key dead so rotation moves on), organic-result mapping
  with position-derived relevance, and the same error
  classification as the other providers. No dependency additions;
  nothing changes when the key is absent. Closes #94.

### Fixed

- **Bright Data solver errors were bare status codes; the jar was
  behind the current API contract:** every failure class the paid
  tier can produce is now typed (api/network/config/solve/internal)
  with a recovery hint attached to the fetch escalation trace.
  `parse_response` reads the CURRENT contract (x-brd-status-code /
  x-brd-error-code / x-brd-error response headers, legacy JSON
  fields still accepted), zone-not-found is classified as a fixable
  config problem instead of a generic API error, 403 policy blocks
  no longer mark a healthy key dead, transient solve classes named
  retry-friendly by the docs get one automatic retry (failures are
  never billed twice), and the solve timeout default now sits
  inside Bright Data's documented 30-150s unlock window. Solve-cache
  v2 stores bodies byte-exact (v1's lossy UTF-8 round trip could
  corrupt binary bodies on a cache hit), the parallel-gate map is
  pruned so a long-lived daemon does not leak one mutex per URL,
  and stale daily counters are cleaned up. BD SERP queries now
  percent-encode UTF-8 correctly (non-ASCII queries were mangled
  before). Proven end to end by a six-test live suite over a fake
  Bright Data API (tests/bypass_live.rs).

- **pi-extension: startup banner corrupted the viewport:** the
  `[donsetch] N tools registered: ...` line printed on every
  `session_start` via a raw `process.stderr.write`, which bypasses
  pi's TUI paint cycle. Under parallel background agents each
  process's banner interleaved with the others on the same screen,
  producing garbled repeated lines above the status bar. Now gated
  behind `DONSETCH_DEBUG`/`DEBUG`, matching the existing gate on the
  daemon's forwarded stderr diagnostics (issue #95) so a normal
  session prints nothing.

- **Secure cookies could replay over plain HTTP (security):** the
  tier-1 jar dropped the `Secure` attribute at both ingresses:
  bare `Secure` tokens from `Set-Cookie` never matched the
  key=value-only attribute parser, and the tier-2 harvest import
  read the real flag from the browser record but discarded it.
  A cookie set `Secure` on an HTTPS visit was replayed on later
  plain-`http://` requests to the same host, exposing the session
  to any passive network observer. Reported privately by mnaza
  via the GitHub security advisory flow (own draft advisory, will
  be published with the patched release). The jar now: stores the
  `Secure`, `HttpOnly` and `SameSite` attributes including bare
  tokens; rejects a Secure cookie arriving over plain HTTP;
  refuses to attach Secure cookies to non-HTTPS requests (both
  the fetch loop and the CDP-harvest import path); enforces the
  `__Secure-`/`__Host-` prefix rules and `SameSite=None requires
  Secure`; and round-trips the real flags through the snapshot
  handoff. Proven by a live socket regression test that fails on
  the old code (a setup server's Secure cookie got replayed in
  cleartext) and passes now, plus unit coverage for every
  ingress and gate.

- **Windows rooted-without-drive archive paths passed the cloak
  extraction guard (PR #98, mnaza):** `safe_member` used
  `is_absolute()`, which Windows defines as root plus drive
  prefix: an archive entry like `/tmp/...` or `\tmp\...` has a
  root but no prefix, reported not-absolute, and could escape the
  extraction root when joined. The guard now uses `has_root()`
  (identical semantics on Unix), with the regression case pinned
  in the traversal test. The screenshot path resolver got the same
  `has_root()` treatment so its first line of defense matches
  reality instead of relying on the canonical-frame check further
  down.
- **PathBuf import now gated by x86_64 flag (PR #104):** this import
  was used only on x86_64 and caused clippy errors on other architectures.
- **Bing result cards could expose attribution links as results (PR #99):**
  grouped selectors followed document order and could choose the breadcrumb
  anchor before the actual heading. Bing parsing now prefers the `h2` result
  link while retaining the existing fallback selectors.
- **Requested table-of-contents output could be replaced by page text
  (PR #101):** content-rescue paths treated a compact outline as a failed
  extraction on long pages. A completed TOC projection now returns directly
  instead of falling through to body-oriented rescue.
- **Short PDFs could be mislabeled as HTML application shells (PR #102):**
  downstream shell heuristics could mark valid, compact PDF output as thin
  and suggest browser rendering. Documents already identified through PDF
  page metadata now bypass HTML-only shell classification.
- **Tracking parameters split identical search results during URL
  deduplication (PR #103):** normalized URL keys retained analytics
  identifiers such as `utm_*`, `gclid`, `fbclid`, and `msclkid`, so the same
  page could appear as distinct candidates. Deduplication now drops a
  conservative set of known tracking keys while preserving meaningful query
  parameters, ordering, and encoding. (changelog: document tracking-parameter deduplication)
- **Yahoo result titles included breadcrumb and URL text (PR #100):**
  result cards can wrap their breadcrumb and heading in one outer link, so
  reading the whole anchor produced noisy titles. Yahoo parsing now extracts
  the dedicated heading first and keeps the outer text as a fallback.
- **PDF bookmark titles carried two trailing NUL characters:**
  `FPDF_GetMetaText`/`FPDFBookmark_GetTitle` report their length in bytes
  (including the UTF-16 NUL terminator), but the decode call was treating
  that count as UTF-16 units, a mismatch that read past the real string
  into the buffer's zero-initialized slack. `get_meta`'s output was
  unaffected (it already strips all `'\0'` chars), but every extracted
  outline/bookmark title picked up two invisible trailing NULs. Both call
  sites now convert bytes to units first, matching the sibling
  `field_string` helper in `forms.rs`, which already did this correctly.
- **A stray HTTP/2 RST_STREAM could abort the wrong request on a
  reused connection:** every other per-stream frame type (HEADERS,
  CONTINUATION, DATA) in the h2 read loop is scoped to the current
  stream id, but RST_STREAM matched any stream id. On a pooled,
  reused connection, a late RST_STREAM for an already-finished prior
  stream would abort a completely unrelated new request in flight.
  Also: the RST_STREAM sent to refuse a PUSH_PROMISE (a spec
  violation, since we advertise `ENABLE_PUSH=0`) carried the wrong
  payload: the current request's own stream id instead of a 4-byte
  HTTP/2 error code (RFC 7540 §6.4); it now sends `REFUSED_STREAM`.


## [3.5.0] - 2026-09-01

### Added

- **Session vault: logins survive daemon restarts, crashes, and a
  `kill -9`.** Every tier-2 run now harvests login/session cookies
  (after actions/solve fetches, and again at reap time) into
  `ghost-state.json`: junk-filtered, deduped, capped, atomic write
  like the rest of the state file. Every browser launch replants
  them before the first navigation, batch CDP call with a
  per-cookie fallback for older builds. A session established today
  is still there next week, even if the daemon died hard in
  between. Live-verified three ways: cookie + Local Storage across
  separate processes; a full freeze -> reap -> relaunch cycle in
  one daemon; and with Chromium's Cookies DB file deleted outright
  while the session still came back from the vault.

### Fixed

- **Xvfb startup race and misleading diagnostics (issue #95):**
  concurrent sessions racing for the shared display could kill each
  other's Xvfb via the stale-cleanup pkill, degrade to headful
  off-screen, and blame the package manager. Startup is now
  serialized through a create_new gate: one coordinator, everyone
  else reuses the winner's display. A present binary that exits
  early surfaces its own last stderr line, never an install hint;
  the reporter's fake-Xvfb repro is a regression test. Stale gates
  self-heal after 30s. `DONSETCH_XVFB_DISPLAY` overrides the display
  number for multi-daemon hosts.
- **Windows profile lock stealable from a live daemon (PR #97,
  mnaza):** the lockfile mtime was set once at creation, so every
  lock older than 10 minutes looked stale and could be deleted out
  from under a still-running daemon: a second process would then
  claim the same profile. The lock now heartbeats every 120s, and
  the stale window has three heartbeats of margin; the heartbeat is
  aborted before removal in Drop.
- **pi extension stderr noise:** raw MCP stderr forwarding put every
  non-fatal daemon warning into pi's TUI as a popup. Only crash or
  fatal lines surface now; `DONSETCH_DEBUG`/`DEBUG` restores full
  forwarding.

### Changed

- **Browser version reporting is the real build:** version probing
  is cached (one spawn per binary per process, was one per ghost
  launch), and the full dotted build now flows through resolution
  into `doctor`, `status`, and backend descriptions instead of a
  padded major.
- **CloakBrowser launches keep the stealth that matters:** the
  extension/plugin and default-app disabling flags are dropped for
  the cloak backend only, so its C++-level plugin enumeration
  patches stay effective; stock Chromium keeps the hardened flags.


- **prebuilts refused to start on Ubuntu 22.04 LTS (issue #93):**
  the release legs built on a glibc 2.39 runner, so both npm and
  GitHub release binaries demanded `GLIBC_2.39` and every 22.04
  host died at first launch. Linux legs now build on
  ubuntu-22.04 (glibc 2.35 baseline), pinned to lld (bfd 2.38
  chokes on rustc 1.98's `.crel` relocations), and a new hard CI
  gate objdumps the built bytes and fails the release if any
  symbol exceeds 2.35: a regressed glibc leak now dies in CI,
  not on a user's VM. README carries the verified build recipe.
- **Session vault discipline:** replay and reap-harvest ride ONLY
  the shared profile, so a temp-profile divergence run can never
  borrow or overwrite the canonical session (a vendor that binds
  sessions to fingerprints would see one login on two profiles);
  tier 1 boots with the vault at daemon start, so a JS-less domain
  gets an authenticated plain-HTTP fetch on the first request
  after a restart; plain renders harvest too, not just solve and
  actions.
- **Cookie harvests could stall a finished fetch:** solve and
  actions harvested with the 20s generic CDP timeout, so a wedged
  browser added a 20s tail to a completed response. All harvest
  sites now carry explicit 3-5s bounds and degrade to no-vault
  instead of stalling.
- **Crawl renders kept their cookies to themselves:** a login set
  during a crawl's JS-render now lands in the session vault and
  the tier-1 jar like every other tier-2 flow.
- **Windows daemon collision on the shared profile:** two
  daemons fought Chromium's singleton and the loser died without a
  DevTools line. A create_new profile lockfile now mirrors the
  unix flock: the loser diverges to a temp profile, and a stale
  lock left by a dead daemon recovers by age (10 min).
- **Windows profile lockfile could be stolen out from under a live
  daemon:** the lockfile's mtime was never refreshed after
  creation. Windows kills the Ghost on every guard drop (unlike
  Linux/Xvfb's warm-freeze path), so the lock is normally held for
  one call's duration : but a single long `actions` script (up to
  16 steps, each wait capped at 60s) can legitimately outlast the
  10-minute staleness window while the Ghost is nowhere near dead.
  A second daemon starting mid-call would see the un-refreshed
  mtime, mistake the still-live holder for abandoned, and steal the
  profile : the exact collision the lock exists to prevent. The
  lockfile's mtime now gets refreshed every 2 minutes for as long
  as a Ghost holds it, opened with FILE_SHARE_DELETE so the
  refresh can never block cleanup on exit.
- **CloakBrowser archive extraction didn't reject rooted paths on
  Windows:** `safe_member()`'s traversal guard used `is_absolute()`,
  which requires a drive prefix on Windows: a path like
  `/tmp/chrome` has a root but no prefix, so `is_absolute()` is
  false there even though joining it onto the extraction dir still
  escapes it (Windows path-join semantics replace everything past
  the prefix for any rooted push). Practical impact is narrow: the
  archive's hash is checked against a manifest that is itself
  Ed25519-signed and verified against a public key pinned in this
  binary, before extraction ever starts: exploiting this needs a
  compromise of that signing key or release process, not just an
  untrusted archive. Switched the
  guard to `has_root()`, which `is_absolute()` is itself defined as
  on Unix (no behavior change there) and is the correct, broader
  check on Windows.
- **Browser fingerprint noise:** the ghost no longer runs Chrome
  default apps or extensions, killing the surprise-component
  detection class (enumerable extensions, default-app traffic)
  without touching the browser surface sites actually check.
- **Ghost reap used to discard the session's newest cookies (and
  could eat a login).** The reap SIGKILLed the process group with
  no shutdown handshake, so the cookie checkpoint Chromium only
  makes on clean exit never hit disk. Reap now thaws, harvests the
  session vault, sends `Browser.close`, waits a bounded 6s for the
  clean exit, and only then falls back to the hard kill. Same CDP
  path on all three platforms. A profile's Cookies DB that had
  sat untouched since 2026-08-30 now checkpoints on every exit.
- **selftest pages littered the persistent browser profile** when
  a daemon died mid-check; they now live in the system temp dir.
- **Seven std mutex lock sites still panicked the daemon if the
  lock was poisoned** (panic = abort build): converted to the same
  poison-safe pattern as the earlier sweep.
- **`focus_match` compound-term check crossed word boundaries:** the
  crawl frontier's hard focus gate matched a compound query term
  (e.g. `auto-complete`) against any URL/anchor text containing it
  as a raw substring, so `auto-completed` (a different word once
  stemming strips `-ed`) falsely counted as a match. The full-form
  check is now a contiguous token-subsequence match instead of a
  string `contains`, closing the same word-boundary gap the
  existing fragment-based check (added in v2.3.1) already guarded
  against.

## [3.4.4] - 2026-08-31

### Added

- **MCP `instructions` at initialize:** the handshake now carries a
  short server blurb (one line per tool, generated from the spec
  table) so deferred-loading MCP clients can tell the agent these
  tools exist before their schemas load. Kept small, gated at 150
  est. tokens by a token invariant, with a golden fixture pinning
  the whole initialize result.
- **SerpApi BYOK provider:** `donsetch keys add serpapi <key>` wires
  up [SerpApi](https://serpapi.com) as a Google-SERP BYOK backend,
  alongside the existing Serper.dev provider. Routes by intent like
  the other providers: `google_scholar` engine for paper queries,
  `tbm=nws` for news.
- **Brave Search API BYOK provider:** `donsetch keys add bravesearch <key>`
  wires up the official, keyed
  [Brave Search API](https://api.search.brave.com) : distinct from
  the existing keyless `brave` SERP scraper. Uses a dedicated news
  endpoint for news-intent queries.
- **Playwright-managed Chromium discovery (issue #84):** the browser
  probe now finds every Playwright layout (chrome-linux64,
  chrome-win64, chrome-mac-arm64 plus the legacy dirs), honors
  `PLAYWRIGHT_BROWSERS_PATH` and `XDG_CACHE_HOME`, and does it via
  one shared helper on all three platforms. The headless-shell
  registry stays excluded on purpose (strictly weaker CDP target).
- **Selectable browser backend:** `DONSETCH_BROWSER_BACKEND` now supports
  `chromium` for the original shipped behavior, `headless` to force the
  original Chromium binary into `--headless=new`, and `cloakbrowser` for the
  CloakBrowser backend. `auto` (the default) keeps the shipped Chromium
  behavior; CloakBrowser runs only after explicit backend selection, and
  downloads stay opt-in via `DONSETCH_CLOAK_AUTO_DOWNLOAD=1`.
- **Explicit CloakBrowser backend:** DonGhost resolves Chromium versus
  CloakBrowser explicitly, accepts `CLOAKBROWSER_BINARY_PATH` without network
  access, and supports opt-in (`DONSETCH_CLOAK_AUTO_DOWNLOAD=1`) public binary
  installation with signed-manifest, version, checksum, and archive-path
  verification. Source/path/version and deep fingerprint status are visible in
  `doctor` and `status`; CloakBrowser payloads remain outside releases and
  Docker images.

### Fixed

- **frontier focus scoring now has real IDF (issue #86):** the
  crawl frontier scored every query-token hit with flat weights,
  so ubiquitous site-furniture tokens (/docs, /api) buried precise
  matches. The map phase now builds an Okapi IDF table from the
  site's own sitemap inventory and the frontier scores with it:
  distinctive tokens multiply their hits, common ones shrink. No
  inventory (BFS mode, resume) keeps the exact pre-IDF flat
  weights as a separate tested path.
- **focus tool descriptions now match the code:** web_fetch focus
  is BM25 keyword matching with the cross-encoder pass only on
  pages of 80 blocks or fewer AND only when the rerank model is
  already cached (never a mid-fetch download); web_crawl focus is
  BM25-lite link-text/URL-path scoring, no semantic matching
  before fetch, hard no-shared-token gate at enqueue.
- **macOS build broken by the Playwright-discovery change above:**
  `known_chrome_paths()` on macOS referenced an undefined `paths`
  variable (`E0425`) : the hardcoded-app-bundle list's `.collect()`
  was never bound to a `let`, so the build failed on every macOS
  target. Also un-broke `playwright_discovers_chrome_linux64_layout`,
  which wasn't OS-gated and failed on Windows/macOS CI runners since
  it asserts against the Linux-only `chrome-linux64` layout.
- **Xvfb install hint printed on macOS/Windows every session
  (issue #81):** the "install xvfb" advice belongs to Linux-family
  systems only; headful off-screen Chrome is the native mode on
  macOS and Windows and the hint was pure noise on every daemon
  start. The hint is a platform-gated pure function now, with a
  regression test that runs on the Windows/macOS CI legs.
- **fake-ip TUNs no longer trip the SSRF guard (issue #83):**
  networks where a DNS rewriter maps every hostname into
  198.18.0.0/15 (mihomo/Clash/Surge) saw every fetch blocked as a
  false positive. The guard is now two-tiered: URL literals stay
  strict, the DNS-resolved tier exempts the IETF-reserved
  benchmarking block only, and every real private range stays
  blocked. `DONSETCH_ALLOW_PRIVATE_EGRESS=1` now works end to end
  (it was dead at the guard layer). Transport pinning agrees with
  the guard so no layer re-blocks what another allowed.

## [3.4.3] - 2026-08-30

### Fixed

- **must_contain probe regressions (issue #80):** regex probes with
  a trailing flag like `/needle/i` were treated as literals and
  returned a false NO MATCH; `must_contain` on non-HTML passthrough
  bodies (text/plain, json, xml) silently returned the full document
  instead of the probe; and `section=` was silently ignored on
  adapter pages (both the extract fixture layer and the fetch-level
  URL rewrite now defer to the generic pipeline when a section is
  requested).
- **Semantic reranking no longer starves async workers (PR #77):**
  with the rerank feature on, concurrent searches ran synchronous
  ONNX inference directly on Tokio workers while other workers
  parked on the shared session mutex, starving timers and I/O.
  Ranking now runs on the blocking pool (rerank builds only; the
  inline path is unchanged otherwise). Measured with 8 concurrent
  jobs on 2 CPUs: mean max executor stall 573.5ms to 3.5ms, no
  latency regression, identical result digests.
- **Same stall fixed on the fetch side:** focus extraction ran the
  cross-encoder inline on the async worker. Scores now flow through
  `block_in_place` on multi-thread runtimes (inline otherwise, since
  `block_in_place` panics on current-thread runtimes), with a
  single-worker timer regression test that fails on the old code.

### Added

- **Parallel query variants for `web_search` (PR #79):** a search
  call can now carry up to two explicit `query_variants` alongside
  the base query. All run concurrently under one shared deadline,
  each keeps DonSeTch's existing ranking and returns as a clearly
  separated result set, one global S-handle table covers every
  result, and partial failures keep the successful searches.
  DonSeTch never invents variants: the calling agent supplies
  alternative formulations, the tool only fan-outs. Single-query
  behavior, envelope, and cache keys are byte-for-byte unchanged.

## [3.4.2] - 2026-08-29

### Fixed

- **Fetch guard starvation (issue #76):** a single broadcast `Lagged`
  during an event burst killed the CDP fetch-guard loop permanently,
  every later `Fetch.requestPaused` went unanswered, and Chrome
  wedged the whole tier-2 session into CDP timeouts. The guard now
  survives `Lagged` (it has already resynced) and exits only on
  `Closed`; a regression test reproduces the exact overflow shape.
- **OCR/rerank dead on Ubuntu 20.04/22.04 and any glibc < 2.38:** the
  shipped `libonnxruntime.so` was relinked from pyke's static archive
  and required GLIBC_2.38 plus six `__isoc23_*` symbols, so it could
  not even load on most long-term-support distros. Linux now ships
  the official Microsoft prebuilt, which requires only GLIBC_2.27
  (Ubuntu 18.04+) and has no isoc23 imports; it is also a third
  smaller (22MB vs 33MB). No LD_PRELOAD shims, nothing for users to do.
- **ONNX loader hangs can no longer hang the server:** ort's init path
  can deadlock inside the dynamic loader instead of returning an
  error (pykeio/ort #579, #560). Init now runs on a dedicated thread
  with a 15s bound; a hang fails fast with a clear message, poisons
  a flag so retries cannot stack leaking threads, and fetch/search/
  crawl/PDF stay fully working.
- **Mutex poisoning no longer kills the daemon:** with
  `panic = "abort"`, any panicking worker thread poisoned a std
  mutex and the next locker aborted the whole process. All std
  mutex/rwlock unwraps now recover from poisoning (116 sites).

### Added

- **PDF on Linux ARM64:** the v3.4.2 native-arm64 CI experiment proved
  the current pdfium-static pin fixed the old
  `FPDF_LoadMemDocument64` hang (the full pdf:: suite passes on
  native aarch64), so the arm64 prebuilt now ships PDF alongside
  fetch/search/crawl.
- **Doctor v2:** `--deep` runs the live browser probe (default fast
  mode skips it); `--json` emits one machine-readable document at
  the tail; `--fix` repairs the mechanical problems (cache dirs,
  stale ghost state, corrupt models); MCP client detection prints
  ready-to-paste registration blocks (Claude Desktop, OpenCode,
  Hermes, .mcp.json).
- **Bounded CI per-test timeouts:** a hung native-code test now fails
  the job in 30s instead of wedging it until the workflow timeout.

### Changed

- README: em-dash-free, corrected platform matrix, doctor docs.
- Issue #76: closed with a precise root-cause writeup.

## [3.4.1] - 2026-08-29

### Fixed

- **First-ever model download aborted the process:** OCR and rerank models download lazily on first use, but the download used `reqwest::blocking` on the calling thread : which on first use is a tokio runtime thread (the async search path for rerank, async fetch paths for OCR). `reqwest::blocking` panics there by design, and release builds carry `panic = "abort"`, so a fresh install's first search or first scanned PDF killed the daemon instead of fetching the model. Invisible on any machine with a warm model cache, which is why it survived. Downloads now run on a dedicated plain thread joined by the caller; timeouts and verification are unchanged. (PR #72, @Mart-Bogdan)

- **OCR and rerank silently dead on Windows and macOS arm64 since 3.3.0:** 3.3.0 intended to confine `ort`'s `load-dynamic` to Linux and keep macOS/Windows on static linking, but declared `ort` in the shared `[dependencies]` table *and* in a `cfg(not(target_os = "linux"))` table. Cargo unions features across every target section whose cfg matches rather than choosing one, so `load-dynamic` reached macOS and Windows too, where it wins over static linking. It also implies `ort-sys/disable-linking`, whose build script returns before downloading anything and before `copy-dylibs` runs : so the binaries shipped with ONNX Runtime neither linked in nor present beside them, and no build-time error. Nothing failed loudly at runtime either: OCR reported scanned pages as `no text layer and OCR did not recover them` instead of reading them, and search dropped to RRF+BM25 after a 30s reranker init timeout, memoized for the process lifetime. Visible in the shipped artifacts : `donsetch-win32-x64`'s binary fell from 35.6MB to 16.3MB and `donsetch-darwin-arm64` from 14.2MB to 8.3MB, the missing ~19MB and ~6MB being the ONNX static archive. Fixed by declaring `ort` only in two mutually exclusive target sections, never in the shared one. Linux keeps `load-dynamic` and its AVX gate unchanged. Verified on Windows 11 and Windows 10 22H2: OCR restored to 98% mean confidence on the issue #26 PDF, reranker initializes, cold-start search back to ~3s. (PR #68, @Mart-Bogdan)

- **Loud failure for `--http` without the feature.** In a binary built without the `http` cargo feature (the linux-arm64 and macOS-x64 prebuilts, and any plain `cargo build`), `donsetch mcp --http` and `DONSETCH_TRANSPORT=http` silently fell through to stdio : a client configured for HTTP would hang waiting on a listener that never came up. Both paths now exit immediately with an error naming the missing cargo feature and how to get a binary that includes it. (PR #71, @imonlinux; issue #67)

- **Docs: HTTP transport interface.** The README documented flags and env vars that do not exist (`--bind`, `--token`, `DONSETCH_HTTP_BIND`, `DONSETCH_HTTP_CORS=*`). Replaced with the real interface (`--host`/`--port`, `DONSETCH_HTTP_HOST`/`_PORT`/`_TOKEN`/`_TIMEOUT_SECS`, `DONSETCH_HTTP_CORS=1`), a build-requirement note (`http` is an optional cargo feature; the linux-arm64/macOS-x64 prebuilts are core-only), corrected feature-flag notes, and a Gotchas row for requesting `--http` when the build lacks the feature. (PR #69, @imonlinux; issue #66)

- **Markdown escaping of literal emphasis characters in extracted text.** A literal `*` at the start of italic text collided with the emphasis markers and corrupted the output structure (issue #74). Text nodes now escape flanking `*`, `_`, and backticks so prose like `* These figures ...` round-trips exactly.

### Changed

- **`src/onnx.rs` module docs rewritten:** a per-target map and the rule that `ort` must stay in per-target tables now lead; below them, reference sections on how ONNX is acquired and linked on each platform, a postmortem of how the 3.3.0 feature leak stayed silent, and why Windows links `DirectML.dll` without ever calling it. (PR #68, @Mart-Bogdan)

- **README gotchas:** documented that Windows needs `DirectML.dll` present at startup (in-box since Windows 10 1903, version irrelevant, `0xC0000135` and no output when missing : and never harvest a copy from another machine's `System32`, which fails just as silently with `0xC0000142`), and that OCR/rerank models are downloaded on first use rather than bundled, with their cache locations and how to pre-seed an offline machine. (PR #68, @Mart-Bogdan)

- **Dev/test loop redesign:** new `ci` cargo profile (release optimizations, no fat LTO, `panic = "abort"` inherited) makes the 111-binary test suite link in seconds instead of minutes; switched to cargo-nextest (parallel, fail-fast locally, full failure set in CI); added `Justfile` recipes (`just check`/`test`/`lint`/`all`/`bin`/`smoke`) that collapse the previous multi-command grind into a ~4-second warm pre-push gate. Warm local iteration after a code edit: ~1m45s full gate, ~57s binary (was 8-15 min). The shipped binary keeps full fat LTO via `--release` at release time.

- **Payload gates that make dead-payload releases structurally impossible (the v3.3.0 leak class):** the `onnx_payload_probe` unit test initializes the ONNX environment and runs inside every features-enabled CI suite (fails if the dynamic load or static link cannot commit; this test is red against v3.3.0/v3.4.0 Windows/macOS binaries); `donsetch doctor`'s ONNX check on static targets is now a real `commit()` probe instead of a cfg constant; `load_and_init` surfaces `commit()` failures on both paths; release builds gate-check per-platform binary size floors (missing static ONNX collapses the binary), require `libonnxruntime.so` beside the Linux binary, and require the doctor probe to report the expected ONNX state before a release draft is created. CI also adds a Windows compile-gate for the release feature set (oc
,rerank,http without the 305MB MSVC link).

### Added

- **HTTP transport in the Docker image.** The image now builds `--features ocr,rerank,http` (matching the linux-x64/macOS-arm64/Windows-x64 release binaries), `EXPOSE`s 8765, and the bundled compose file gains an opt-in `http` profile: `docker compose --profile http up -d donsetch-http` serves MCP at `http://localhost:8765/mcp` with a listener-based healthcheck. The profiled service carries its own `build:` block (it builds the image if it isn't there yet) and `restart: unless-stopped` (Docker-level crash recovery : the HTTP transport has no in-process supervisor). The port is published on `127.0.0.1` by default so an unset `DONSETCH_HTTP_TOKEN` never exposes unauthenticated MCP to the LAN. The stdio service is unchanged. (PR #70, @imonlinux)

- **`--links`/`--media` flags for `dev extract`:** expose `include_links` and `include_media` on the local-file extraction command, matching the `links`/`media` parameters of the `fetch` tool. Both default off (token savers), so link/media rendering issues could not be reproduced offline before. The usage line now also documents the existing `--url` flag. (PR #75, @Mart-Bogdan)

## [3.4.0] - 2026-08-28

### Added

- **Tier 3 bypass fetch (Bright Data Web Unlocker):** when ghost hits a hard wall it cannot solve (interactive captcha, DataDome, Cloudflare challenge), `fetch` hands the URL to Bright Data's Web Unlocker API, which solves the wall server-side and returns rendered HTML into the normal extraction pipeline. Strictly opt-in for advanced users: `donsetch keys add unlocker <key>[::zone]` (alias `wu`). No key = behavior identical to previous releases. Only successful unlocks are billed. Guardrails: daily cap (`DONSETCH_BYPASS_MAX_DAILY`, default 50), hard timeout (`DONSETCH_BYPASS_TIMEOUT_SECS`, default 90), explicit off switch (`DONSETCH_BYPASS=0`), optional JS render (`DONSETCH_BYPASS_RENDER=1`). 12 unit tests.
- **Solve-cache:** every successful unlock is stored locally keyed by URL hash (sliding TTL, default 6h via `DONSETCH_BYPASS_CACHE_TTL_SECS`). Fetching the same page twice inside the TTL costs nothing: the second fetch is served from cache (`tier 3-cached`) and does not consume the daily cap. Hot URLs stay alive, cold ones expire, oldest-entry pruning caps the cache at 200 entries (`DONSETCH_BYPASS_CACHE_MAX_ENTRIES`). Parallel fetches of the same URL coalesce into a single paid call via an in-flight gate. Cache off via `DONSETCH_BYPASS_CACHE=0`.
- **Doctor check #15:** reports whether an unlocker key is configured.

### Fixed

- Bypass HTTP client no longer negotiates gzip/deflate: Bright Data returns JSON-wrapped HTML and reqwest auto-decompression failed on large responses (756KB pages), truncating the body.

## [3.3.0] - 2026-08-28

### Added

- **MCP streamable HTTP transport:** `donsetch mcp --http` starts an HTTP server alongside the default stdio transport. Endpoints: `POST /mcp` (JSON-RPC), `GET /mcp` (SSE stream), `DELETE /mcp` (end session), `GET /health`. Session management with 16-char random IDs, 30min idle GC, 1024 max sessions. Optional bearer auth via `DONSETCH_HTTP_TOKEN` (constant-time comparison). CORS off by default, enable with `DONSETCH_HTTP_CORS`. Per-request timeout via `DONSETCH_HTTP_TIMEOUT_SECS` (default 300). 8 new tests. (PR #58, @imonlinux)
- **Docker image and compose service:** multi-stage build (`rust:slim` builder to `debian:trixie-slim` runtime on the same glibc generation, arch-aware Go install for BoringSSL) with all features enabled, `--locked` to `Cargo.lock`, non-root runtime user, optional `INSTALL_CHROME=true` build arg for tier 2 escalation. `docker-compose.yml` runs stdio out of the box with a persistent cache volume, 2GB memory ceiling, init for zombie reaping, and a 45s stop grace period. (PR #59, @imonlinux)
- **Container-aware reranker threads:** on Linux, the ONNX intra-op thread pool is automatically clamped when cgroup v1/v2 quota or CPU affinity exposes less effective parallelism than the host's physical core count. `DONSEEK_RERANK_THREADS` env var for explicit cross-platform override. Unconstrained hosts preserve ONNX native default. 6 new tests. (PR #60, @Bnbig)

### Fixed

- **`<br>` tags flattened to spaces (issue #61):** `<br>` elements in HTML were converted to spaces instead of line breaks in the markdown output. Fixed using a NUL sentinel that survives the whitespace collapse pass, then replaced with newlines. 3 new tests.
- **AVX dynamic loading simplified to Linux-only:** macOS and Windows now use static linking (`ort download-binaries`) since building shared libraries from the static archive had unsolvable duplicate symbol issues on macOS (ld64 lacks `--allow-multiple-definition`) and Windows (MSVC linker complications). Linux x86_64 continues to use dynamic loading (dlopen after AVX check) to avoid SIGILL on non-AVX CPUs. The `cc` build-dependency was removed.

### Changed

- **lzma-rust2 0.11 to 0.15:** API rename `LZMA2Reader` to `Lzma2Reader`.
- **actions/upload-artifact v4 to v7** in CI workflows.
- **CODEOWNERS:** @Mart-Bogdan expanded to `src/ghost/`, `src/fetch/`, `.github/`.

## [3.2.5] - 2026-08-28

The AVX fix release. ONNX Runtime is now dynamically loaded at runtime instead of statically linked, fixing SIGILL crashes on non-AVX CPUs (pre-2011 Intel, QEMU default, Docker VMs without AVX passthrough).

### Fixed

- **SIGILL on non-AVX CPUs (issue #57):** ONNX Runtime's prebuilt static archive contained unguarded AVX instructions (`vxorps xmm0,xmm0,xmm0`) in C++ global constructors that ran before `main()`. Statically linking it caused SIGILL at process start on any CPU without AVX. Fixed by switching ONNX from static linking (`download-binaries`) to dynamic loading (`load-dynamic`). The base binary is now SSE2-safe (0 ONNX-linked AVX instructions). A shared library (`libonnxruntime.so`/`.dylib`/`.dll`) is built from the prebuilt static archive at compile time and dlopen'd at runtime after an AVX check. Non-AVX CPUs get a working binary (minus OCR/rerank) instead of a crash. Verified on QEMU qemu64 (SSE2-only, no AVX): `--version`, `doctor`, `fetch` all pass. On AVX hosts: OCR and rerank work via dlopen'd ONNX.

### Added

- **AVX detection with disk cache:** `src/cpu.rs` checks AVX support via CPUID with persistent caching. AVX=yes is cached permanently (never re-checked). AVX=no is re-checked each run (in case of CPU upgrade). Cache file: `~/.cache/donsetch/avx.json`.
- **ONNX runtime init:** `src/onnx.rs` manages dlopen loading of the ONNX shared library. `ensure_loaded()` is called before any OCR/rerank operation. On non-AVX CPUs, returns an error and OCR/rerank falls back gracefully (glyph stream for PDFs, RRF+BM25 for search).
- **Doctor ONNX check:** `donsetch doctor` now reports ONNX Runtime status: AVX detected + shared library present, or CPU lacks AVX with a warning.
- **QEMU non-AVX CI verification:** The release workflow now installs QEMU and runs `donsetch --version` under `qemu-x86_64 -cpu qemu64` (SSE2-only) to verify the binary doesn't SIGILL on non-AVX CPUs. This catches regressions where AVX instructions leak into the base binary.
- **ONNX shared library in release tarball:** Release tarballs for linux-x64, darwin-arm64, and win32-x64 now include the ONNX shared library alongside the binary.

### Changed

- **ort crate features:** Changed from `download-binaries` + `copy-dylibs` to `load-dynamic` + `api-24`. ONNX is no longer statically linked. The `ort-sys` build script returns early (`disable-linking`), and donsetch's `build.rs` downloads and builds the shared library instead.
- **build.rs:** Added ONNX tarball download (pyke CDN), SHA256 verification, custom LZMA2 decompression (`lzma-rust2`), tar extraction, and shared library building (`cc -shared -z noexecstack` on Linux, `cc -dynamiclib` on macOS, `link /DLL` on Windows).
- **OCR/rerank gate:** `src/pdf/ocr.rs` and `src/search/rerank.rs` now call `crate::onnx::ensure_loaded()` before initializing ONNX engines. If ONNX is unavailable (no AVX or missing shared lib), OCR falls back to the glyph stream and rerank falls back to RRF+BM25.

## [3.2.4] - 2026-08-26

The security and hardening release: unpredictable handle IDs (GHSA-g279-2v66-j8g2), centralized SSRF guard with DNS resolution, CDP Fetch interception, cookie PSL validation, Chrome sandbox opt-in, screenshot path validation, PDFium fail-closed hashes, QEMU x86-64 SIGILL fix, strict LLM provider schema compatibility, musl detection fix, bounded CDP waits for Debian 12, plus Parallel AI and Bright Data SERP as BYOK providers.

### Added

- **Parallel AI BYOK provider:** POST `https://api.parallel.ai/v1/search` with `mode: "fast"`, `x-api-key` auth, objective + search_queries input, excerpts joined to snippet. Live-tested: 7 results, ~1.1s, all on-topic.
- **Bright Data SERP BYOK provider:** POST `https://api.brightdata.com/request` with Bearer token auth, zone parsing (`key::zone` or default `serp_api1`), `brd_json=1` for parsed Google organic results. 30s timeout to accommodate variable API latency. `bd` alias: `donsetch keys add bd ...` works in all key commands (add, remove, reset, default).
- BYOK provider list updated in CLI help, README, and tool spec: Tavily, Exa, Serper, TinyFish, Parallel AI, Bright Data.

### Security

- **Unpredictable handle IDs (GHSA-g279-2v66-j8g2):** Reference handles (`S{id}`/`L{id}`) were sequential and fully predictable (`S1`-`S12`, `L1`-`L2048`), enabling cross-session information disclosure via indirect prompt injection. A page could instruct an agent to fetch handles it never received, resolving to URLs bound by a different session, project, or MCP client on the same host. Fixed: handle IDs are now random 8-char base62 tokens generated from SHA-256 of (nanosecond timestamp + PID + atomic counter + ASLR stack address). The output space is 62^8 approx 2.18x10^14, making enumeration infeasible. A page that was never given a handle cannot name one. Reported by @Mart-Bogdan.
- **Search handles no longer persisted:** Search handles (`S{id}`) are now in-memory only and never written to `handles.json`. They die with the process. This eliminates cross-session leakage through the on-disk table. L-handles (`L{id}`) remain persisted (useful across restarts) but with unguessable random IDs.
- **Versioned persistence format:** `handles.json` now carries a `version` field (currently 2). Old-format files (no version field) fail to deserialize and are silently discarded. Old-format sequential handles that somehow survive the format change are filtered out during load.
- **`DONSETCH_URL_HANDLES=off` disable switch:** When set, both emission (search results show raw URLs, links keep hrefs) and resolution (`is_handle` returns false, `resolve_fetch_url` refuses handles) are disabled. The on-disk table outlives the switch but cannot be addressed while it is off.
- **Search handle rebind correctness bug fixed:** `set_search_results` no longer overwrites positions 1..n. A new search mints new random handles, so earlier ones keep resolving to what they always meant. No more silent repointing of `S3`.
- **LRU eviction uses monotonic counter:** Eviction ordering now uses a per-entry `seq` field (monotonic counter) instead of wall-clock seconds, which could collide for rapid inserts.
- **Centralized SSRF guard with DNS resolution (#52, @amitamit10):** URL validation is now centralized in `fetch::guards`. `validate_url_basic` (sync) checks scheme, credentials, and literal IP ranges. `ensure_url_safe` (async) adds DNS resolution and rejects hostnames that resolve to private/loopback addresses. Extended `is_private_ip` to cover multicast, documentation, benchmarking, reserved, 6to4 relay, and IPv4-mapped/compatible IPv6. Redirect targets are re-validated per hop. The crawl seed, fetch entry, and browser navigation all pass through this gate.
- **CDP Fetch request interception (#52, @amitamit10):** The ghost browser now intercepts every network request at the CDP `Fetch.requestPaused` layer. Each paused request is validated via `ensure_url_safe` before `Fetch.continueRequest` or `Fetch.failRequest` (`BlockedByClient`). Post-action navigation is re-checked. Defense-in-depth alongside the pre-navigation guard.
- **Cookie domain validation with Public Suffix List (#52, @amitamit10):** Cookie `Domain` attributes are validated against the Public Suffix List (via `psl` crate). Public suffixes (`com`, `co.uk`) are rejected, preventing cookie tossing. Domain and host normalization rejects control characters, empty labels, oversized labels, leading/trailing hyphens, and non-DNS characters. Dot-boundary matching prevents `evil-example.com` from matching `example.com`.
- **Chrome sandbox opt-in (#52, @amitamit10):** `--no-sandbox` and `--disable-setuid-sandbox` are no longer passed by default. The sandbox stays enabled unless `DONGHOST_NO_SANDBOX=1` is explicitly set (with a loud warning). The escape hatch exists for containers without user-namespace support.
- **Screenshot path validation (#52, @amitamit10):** Screenshot output paths are constrained to `cache_dir()/screenshots`. `resolve_screenshot_path` rejects `..` traversal, symlinks escaping the root, absolute paths outside the screenshots dir, and NUL bytes. Ghost debug DOM dumps also go to `cache_dir()/ghost-debug` instead of `temp_dir()`.
- **PDFium fail-closed hash verification (#52, @amitamit10):** `build.rs` now requires a pinned SHA256 for each PDFium platform asset. Missing or mismatched hashes fail the build instead of silently proceeding.

### Fixed

- **SIGILL on QEMU-emulated x86_64 (issue #51):** Prebuilt x86_64 binaries used CPU instructions (AVX2/AVX-512) from the GitHub Actions runner that QEMU/KVM userspace emulation does not support, causing immediate `Illegal instruction` (exit 132) on every command. Fixed: the release workflow now sets `RUSTFLAGS=-C target-cpu=x86-64` for x86_64 targets, compiling for the baseline x86-64 ISA (SSE2 only). Reported by @James-Butler2026.
- **web_fetch schema type array rejected by strict LLM providers (issue #55):** The `url` parameter used `type: ["string", "array"]` which is valid JSON Schema but rejected by OpenAI, GitHub Copilot, Google Gemini, and other providers that enforce strict function-calling validation, causing HTTP 400 `invalid_request_body` on every request. Fixed: the schema now uses `anyOf: [{"type":"string"},{"type":"array","items":{"type":"string"}}]` instead. Reported by @zos474.
- **musl detection false positive on Fedora (issue #53):** The ELF interpreter check in `npm/install.js` had a double-close bug: after finding PT_INTERP and closing the file descriptor, the `if (!isMusl) fs.closeSync(fd)` line tried to close it again, throwing EBADF. The catch block then fell back to the existence check for `/lib/ld-musl-x86_64.so.1`, which is present on Fedora systems that have the `musl` package installed. Fixed: the fd is now closed exactly once, and the fallback to the existence check only runs when the ELF interpreter could not be read at all. Reported by @yagaltd.
- **Bounded session CDP waits for Debian 12 Chromium 151 (PR #54, @Brandon168):** On Debian 12 containers with Chromium 151, session-scoped CDP responses (`Page.navigate`, `DOM.getDocument`, `DOM.getOuterHTML`) stall for ~26s during first-navigation settle, then flush together. The unbounded 20s default timeout turned this into a hard "no content" failure on every tier-2 fetch. Fixed: `Cdp::call_with_timeout` allows per-call timeout bounds. `outer_html` uses 3s/5s bounds per call (a bounded miss costs one poll iteration, not the whole render window). A warmup navigation to `https://example.com/` at launch (capped at 35s, tolerated on failure) absorbs the settle cost once per launch instead of on every fetch. The `Page.navigate` call in `navigate()` is capped at 8s, with the URL poll loop absorbing any residue.

## [3.2.3] - 2026-08-26

### Fixed

- **Links swallowed in nested formatting (issue #49):** `<em>`/`<strong>`/`<a>` inline rendering used `plain()`, which flattened nested children to bare text. `<em>A <strong><a>B</a></strong> C</em>` became `A B C`, dropping the bold and the link. Fixed: `a`, `strong`, and `em` now render children recursively, so nested formatting survives (`*A **[B](url)** C*`). Regression test added with all four issue cases.
- **tier-2 ghost navigation hang on Chrome 151/152 (issue #48):** Chrome for Testing 151/152 (observed on macOS arm64) has a bug where `Page.navigate`'s CDP response never dispatches even though the URL advances and the navigation commits. DonSeTch waited on that response and hit a 20s timeout on every tier-2 fetch. Fixed: navigate now dispatches and polls `current_url()` (browser-level `Target.getTargetInfo`, routed separately and still returns the advancing URL) until the target leaves `about:blank`. Works on both healthy and buggy Chrome.

## [3.2.2] - 2026-08-25

Process-leak hotfix: orphaned Chrome, profile collision, and a
fuzz-found byte-boundary panic in the JSON extractor.

### Fixed

- **Ghost browser leak (issue #43):** Chrome processes survived after the tool call returned on macOS because `Ghost` had no `Drop` impl and tokio's `Child` does not kill on drop. Added `impl Drop for Ghost` that calls `kill_group()` synchronously: the safety net that fires on every code path that drops a Ghost without an explicit `kill().await` (macOS `GhostGuard::Drop`, panic, CLI exit). Also set `kill_on_drop(true)` on the tokio Child as belt-and-suspenders.
- **Profile collision (issue #43):** concurrent donsetch processes launched Chrome against the same fixed `ghost-profile` dir, colliding on `SingletonLock` and surfacing a user-visible error dialog. Added an `flock`-based profile lock: if another process holds the lock, the caller falls back to a throwaway temp profile (no collision, no cookie warmth, the job still runs). The lock lives for the Ghost's lifetime. `SingletonLock` files are now only removed when we hold the lock.
- **`donsetch stop` command:** kills orphaned Chrome instances using the ghost profile and cleans up stale lock files + temp profiles. Use after a crash or when Chrome from a previous session is still resident.
- **Xvfb process leak:** `Xvfb` had no `Drop` impl, so it leaked if the GhostManager was dropped without calling `shutdown()` (panic, crash). Added `impl Drop for Xvfb` that calls `start_kill()` synchronously.
- **Fuzz crash in `find_blobs` (extract):** advancing `from` by the JSON value's string length instead of its end position in the source HTML could land mid-character on invalid UTF-8 (U+FFFD), panicking with "byte index is not a char boundary". Fixed: `extract_js_value` now returns the consumed byte position; `from` advances past the closing bracket (always ASCII, always a char boundary). Regression test added with the exact fuzz input.

## [3.2.1] - 2026-08-23

Hotfix: pi extension crashed with `write EPIPE` on Windows WSL when
the MCP server died mid-request. The extension wrote to the child's
stdin with no `'error'` listener; Node escalated the EPIPE to an
uncaughtException and killed the whole pi process.

### Fixed

- **pi-extension: stream `'error'` handlers on stdin/stdout/stderr**
  reject in-flight requests and drop the dead server instead of
  crashing pi with an uncaughtException. `sendNotification` writes
  are also guarded. Verified: loads the real extension, ran a real
  MCP round-trip, SIGKILLed the server mid-session, and survived the
  kill+rewrite window without crashing.

## [3.2.0] - 2026-08-23

The search-legibility release: signals the merge already computed now reach the text channel, where every client can read them.

### Changed

- **Snippets are 200 chars, cut on a word boundary.** 120 ended mid-word almost every time : `sequence transduc`, `All You Nee`, `the attention ` on a live query. The cost was not lost context but a wasted `web_fetch` to learn what the snippet nearly said. The cut trims back rather than extending, so output stays bounded by the budget; if the character past the window is whitespace the window already ends cleanly and is kept whole; backing off is abandoned when it would cost more than a fifth of the budget, since a long URL or an unbroken CJK run would otherwise strip the snippet to nothing. The ellipsis is appended only when text was actually dropped, so it never promises content that does not exist. Trailing marks that join clauses (`, ; : 、 ， 「 《 【`) are removed before it; sentence terminators (`. ! ? 。！？`, shared codepoints across Chinese and Japanese) stay, because a cut landing after one means the snippet ended on a complete sentence. (#40, @Mart-Bogdan)
- **Each result names the engines behind it**, with its blended score: `engines: bing, ddg · score: 0.83`. Which indexes agreed is what separates two equally plausible results : independent engines converging usually means canonical, a lone vertical hit often means tangential : and it was previously visible only in `structuredContent`. Names rather than a count: `consensus` there is `sources.len()`, which double-counts an engine that returned the URL at two ranks, while ranking counts index families. Deduped names are the honest version, and say *which* source. (#40, @Mart-Bogdan)

### Fixed

- **Whitespace in titles and snippets is collapsed at merge.** HTML-scraped engines normalized already; JSON-sourced hits did not : MDN summaries, BYOK provider snippets (Exa returns raw page text) and GitHub descriptions arrived with embedded newlines, breaking the three-space indent of the markdown list. Normalizing once in `rank::merge`, the single point every source flows through, also fixes the "longest snippet wins" and "shortest clean title wins" comparisons, which previously ranked on whitespace count: a newline-padded short snippet could beat a genuinely longer one. (#40, @Mart-Bogdan)
- **Clippy only ever linted Linux, and only lib and bins.** The ~32 `#[cfg(windows)]` sites : all of `ghost/proc.rs` : were never compiled by the lint pass, and neither were the 50 `#[cfg(test)]` modules or `tests/*.rs`, which the default lib+bins pass skips. Clippy now runs on Windows as well, with `--all-targets`. macOS stays out deliberately: its only exclusive site is one `target_os = "macos"` block, everything else being `unix` (shared with Linux) or `not(linux_like)` (shared with Windows), so Linux+Windows already covers it.
- **`rust-toolchain.toml` pins the local toolchain to 1.98**, matching the CI/release pin. v3.0.0 pinned the CI side to end local-vs-CI clippy drift, but nothing pinned the contributor's side, so a local clippy of a different version reports a different lint set : findings that CI does not have, and misses that it does.

## [3.1.0] - 2026-08-23

The focus release: the `focus` parameter rebuilt from flat BM25 block scoring to hierarchical section-aware scoring. Plus a homebrew tap URL fix.

### Changed

- **Section Gravity focus**: the `focus` parameter was rebuilt. The previous flat BM25 scoring treated every block in isolation: a heading match did not pull in its section, a body match did not pull in its heading, blocks were orphaned. Four mechanisms now replace it:
  - **Section Gravity**: a heading match pulls in its entire section. The heading defines the topic; all content under it is relevant.
  - **Inverse Gravity**: a body match pulls in its section heading. The agent needs the heading for context, never an orphaned block.
  - **Breadcrumb Expansion**: for each kept block, all parent heading blocks from its path are added. Structural context is never lost.
  - **Code Block Fission**: large code blocks (>2000 chars) are split into sub-blocks at logical boundaries (JSON top-level keys, blank-line sections) before scoring. A 38k JSON schema becomes scorable sub-blocks instead of one monolithic document.
  - The body-only match threshold is now `>0` (any keyword appearance) instead of `max*0.15`. Never cut relevant info: noise costs tokens, cut info is unrecoverable.
  - Fixed: focus on small pages no longer gets overridden by the raw-text fallback when the short content is intentional (the agent asked for a filtered slice, not a shell).

### Fixed

- Homebrew tap URLs included the version number in the asset filename (e.g. `donsetch-v3.0.0-darwin-arm64.tar.gz`) but the release workflow names assets without it (`donsetch-darwin-arm64.tar.gz`). This caused a 404 on `brew install donsetch`. (#38)

## [3.0.0] - 2026-08-23

The context-warfare release: six milestones : reference handles, budgets, probe and structure-first reading (M1); deadlines, real cancellation and ms-precision costs (M2); page fingerprints, deltas, Wayback resurrection and anti-cloak (M3); keyless domain adapters for reddit/npm/PyPI/crates/Go/RubyGems/GitHub/StackExchange/Wikipedia/docs frameworks (M4); search→fetch warm handoff, stitching and Chrome-parity TLS (M5); stable error codes, CI token/memory gates, a crash-only supervisor and the pi-agent v3 extension (M6). Plus a community fix for a Windows tier-1 boot hang (#36, @problaems).

The context-warfare milestone (v3 M1): every tool now respects the agent's context window as the scarce resource it is.

### Added

- **Reference handles (`L1`, `S1`)**: fetched-page links render as `[text](L12)` instead of raw URLs, and search results list `S1`-`Sn` instead of 80-token URLs. `fetch` accepts a handle anywhere it accepts a URL (`fetch S3` = result 3 of your last search). Handles are stable per URL (L) or per search position (S), persisted at `~/.cache/donsetch/handles.json` with a 24h TTL and 2048-entry cap. Raw URLs remain in `structuredContent` for citation.
- **Batch fetch with global token budget**: `url` now accepts an array (up to 12) : one parallel call instead of N round-trips. `budget_tokens` shares one output budget across all results, allocated by size (small pages stay whole, big ones slice with a resume note). Composed output carries per-URL status; only all-failed is an error.
- **Probe mode (`must_contain`)**: verification questions ("does the changelog mention CVE-2026-XXXX?") resolve the page fully but collapse the output to MATCH/NO-MATCH plus up to three short context excerpts (~60 tokens instead of 4k). Case-insensitive substring or `/regex/`.
- **TOC section IDs + sizes**: `toc=true` now renders `- [s3] Heading . 1.2k` : a stable per-section ID and content-size label. `section="s3"` targets by ID (heading-name matching still works). Read structure and cost before reading content.
- **Dropped-content manifest**: when `focus` removes blocks, the output gains one accounting line (`dropped by focus: 256 blocks (~12.1k words) : History, Early years, ...`). Omission is audited, never silent.
- **On-demand image OCR (`image_text=true`)**: fetches and OCRs the page's content images (up to 4, 5MB each, SSRF-guarded) and appends an `image text` section : infographics, comics and screenshot-locked pages become readable (the OCR engine ships with `--features ocr` builds; core builds say so honestly).
- Fuzz targets (`fuzz/`): `extract`, `charset`, `paginate`, `sitemap`, `feed` : the five panic-surface parsers, wired as CI smoke jobs with crash-artifact upload. The crate grew a library target (`src/lib.rs`) to support this; the binary is unchanged behavior.
- Supply-chain gate: `deny.toml` + cargo-deny CI job (advisories, licenses, bans, sources).
- `bench/tokens.py`: token-efficiency bench asserting the invariants (focus >=40% savings, probe <=400 chars, no raw-URL leaks past handle rewriting).

### Changed

- **Main-content scoring**: link density now discounts punctuation/paragraph mass too (a sidebar of link lists could outrank the real article on punctuation inside link labels), image `alt` text counts as content text, and structural region IDs (`footer`, `bottom`, `sidebar`, `nav`, ...) are excluded from main-content candidacy at any size. xkcd scoped to its sidebar before this; it now scopes to the comic.
- Media (`<img>`) elements are always segmented (cheap) and dropped at render time unless `media=true` : the image list must exist even when media lines are not rendered, so on-demand OCR works on any page.

### Fixed

- Comic/gallery pages (text-thin, image-rich) lost their content images when extraction fell back to raw text : fallbacks now carry the scoped image list through.
- CI and release workflows pin rustc 1.98 (was floating `stable`), ending local-vs-CI clippy drift.
### Added (M2 : the clock)

- **Deadline contracts (`deadline_ms`)**: fetch (single and batch, per-URL) and search accept a hard time budget (500ms-600s). On expiry: honest `deadline` error with a next_action that names the usual eater (browser escalation) : never a silent hang.
- **Real MCP cancellation**: `notifications/cancelled` now aborts in-flight work. Fetch/search drop via select (all persistent state was already written atomically); the crawl stops its workers gracefully through the existing stop-flag and persists its resume token : partial progress is never lost. Cancelled requests get no response, per spec.
- **Progress notifications**: requests carrying `_meta.progressToken` get `notifications/progress` beats : per-page during crawls ("12 pages, 34 queued", throttled to 2s) and per-URL during batch fetches.
- **Cost footer**: every fetch result's `[meta]` line and structuredContent carries `ms` : the agent sees what latency cost.
- Crawl stop reason `Cancelled` with its own next_action ("resume with the token above").

### Added (M3 : trust & memory)

- **Page fingerprints + change verdicts**: every completed fetch is fingerprinted (sha256 of the normalized full markdown, first 12 hex) and recorded in a persistent page history (`~/.cache/donsetch/page-history.json`, capped: 64KB text per URL, 4MB total, 512 URLs). The next fetch of the same URL stamps its verdict in `[meta]` : `changed (minor|changed|rewritten)` with an ago-seconds label : so a re-read after a hot edit is an informed decision, not a guess.
- **`since_last=true`**: collapses the fetch output to the verdict. Unchanged pages become one line ("unchanged since last fetch (300s ago) : fingerprint …"); changed pages return a section-level delta report (headings added/removed/changed, capped at 8) plus "refetch without since_last for full content". Re-watching a page costs ~30 tokens instead of 4k.
- **Archive resurrection (`archive=auto|only|off`)**: on a dead link (404/410/gone), `auto` transparently checks the Wayback Machine and, if a snapshot exists, returns it stamped `ARCHIVED COPY of <url> : snapshot <date> (<age> old)` with an honest age warning when the snapshot is stale. `only` goes to the archive directly; `off` preserves the raw error. Dead links stop being dead ends.
- **Anti-cloak equivalence check**: on domains known to serve decoy content to plain-HTTP clients (the wall registry), DonShadow's response is cross-checked against a headless render : text-similarity below the threshold appends a `decoy suspected` warning instead of confidently returning cloaked junk.
- **Freshness truth**: `structuredContent.server_modified` surfaces the server's own `Last-Modified` on successful fetches : cache-lie detection for the agent ("the page says 2024, the server says 2019").
- **Loud engine degradation**: search results from degraded engines carry a `*degraded: 3/5 engines ok (duckduckgo: timeout)*` line : silent quality collapse is visible in-band.
- **Delta crawl (`since_last=true`)**: crawl skips pages whose recorded fingerprint is still fresh (24h window), reporting each as `unchanged (since_last)` in the skipped list : re-crawling a site after an edit returns just what moved.

### Added (M4 : domain intelligence)

A keyless adapter registry for the sites agents actually hit. Fetch-level rewrites route page URLs to the site's own public JSON APIs (one plain-HTTP request for structured truth : often skipping the wall entirely); extract-level adapters restructure HTML the generic pipeline mangles. Every result is honestly labeled `via=adapter:…` in `[meta]` and structuredContent; any adapter miss falls back to the generic path, and an adapter failure (rate limit, login wall, non-JSON 200) transparently retries the ORIGINAL url through the full pipeline. Kill switch: `DONSETCH_NO_ADAPTERS=1`.

- **Reddit `.json`**: threads and subreddit listings fetched from the site's keyless JSON endpoints and rendered as comment trees with scores, ages, OP/sticky/NSFW flags and collapsed-reply counts; nested replies indented. Replaces the HTML scrape when available (an IP under Reddit's logged-out limit still gets the old.reddit/generic/ghost cascade).
- **Package registries**: npm, PyPI, crates.io, Go module proxy and RubyGems page URLs (e.g. `npmjs.com/package/react`) resolve to their JSON APIs and render one unified package card : description, current version, publish/update dates, license, repo, download counts, dependencies, deprecation/`DEPRECATED` warnings, yanked markers, and a recent-versions list that prefers stable releases over canaries. Version-specific URLs fetch the version manifest (crates.io version pages carry the dependency tree).
- **GitHub**: issue/PR lists, individual issues/PRs, releases and commits restructured from the server-rendered DOM (both the current React markup via stable `data-testid` hooks and the legacy markup). Issue lists: title, number, open/closed, author, date, labels. Issue threads: state, author, date, full body : plus an honest note that comments stream via JS (re-fetch with `tier=2` to read the discussion). No auth, no API rate jail.
- **Stack Exchange**: question + answers as a QA tree with per-post scores (from `data-score`), accepted-answer ✓ marking, asker/answerer authorship and asked-dates.
- **Wikipedia infoboxes**: the summary table (born/died/founded/license/versions…) becomes a clean `field | value` table at the top of the output, with the full article body (headings, paragraphs, data tables, lists) below : navbox/infobox duplication and citation markers stripped.
- **Docs frameworks**: mkdocs / Docusaurus / Sphinx / Antora sites (detected via generator meta or framework markers) prepend a compact `Site outline` built from the nav : the site map with cheap L-handle links : before the page content. Version-switcher noise filtered.
- `donsetch dev extract --url <url> --input <file>`: run the extraction pipeline on a saved HTML file against a URL (adapter development, fixture capture). `DONSETCH_ADAPTER_DUMP=<dir>` captures every body the adapters inspect.

### Added (M5 : speed & stealth)

- **Search→fetch warm handoff**: search enrichment already fetches the top results : that content is now cached (bounded: 10 bodies, 1.5MB each, 10min TTL) and the subsequent `web_fetch` of a result serves it instantly. `structuredContent.prewarmed_by_search: true`, tier reads `prewarmed` (the search→fetch second hop measured at ~3ms). One-shot: a second fetch goes to the wire for freshness; extraction, thin→ghost escalation and page history run unchanged on the cached body.
- **Route hints on search results**: domains the self-improving store knows need the browser are annotated in the results (`⚠ needs browser (~+6s)`) : the agent can pick a faster source or budget time before spending the fetch.
- **Article stitching (`stitch=true`)**: multi-page articles with rel=next pagination are walked (up to 6 parts, 48k budget, same-host only) and returned as ONE article with `*(part N)*` markers : an 8-part spread costs one call, not eight. `structuredContent.stitched` reports the part count.
- **h2 fingerprint parity gate**: DonShadow's h2 preface (SETTINGS values+order, connection WINDOW_UPDATE, pseudo-header order, no PRIORITY frames) is now asserted byte-identical to the Chromium capture in a CI test : any future divergence is a red build, not a silent detectability regression.
- **Locale-coherent Accept-Language**: the header now follows the target's locale (host TLD map + percent-encoded script in the path) : an en-US header on a .ru page gets the English stub on some sites and is a mild incoherence signal; localized sites now serve their real content. Default remains Chrome's en-US.

### Fixed

- **Daemon-abort panic in jsdata blob discovery (fuzzer find, CI fuzz gate)**: a known-global assignment (`__NUXT__ = `) matching at the very end of a page whose preceding byte was invalid UTF-8 (decoded to a 3-byte replacement char) advanced the scan cursor past the string / mid-character : `html[from..]` panicked. The cursor now floors to the next char boundary, clamped to the string length. Found by the new CI fuzz gate on its first green-config run; regression-tested with the crash input.
- **Windows tier-1 boot hang in the browser version probe (#36, @problaems)**: startup spawned a real browser (`--version --headless=new`) with no timeout to learn its version : on Chrome 129 the spawn hangs (crash-looping GPU/network services) and blocks every command at boot, leaving an orphaned process tree. The probe now reads the version from the browser's own registry key (`HKCU\Software\<Browser>\BLBeacon\version` : zero spawns, honours `DONGHOST_CHROME` families incl. Thorium/Edge) and hard-caps any spawned fallback at 3s with a whole-tree kill. Review follow-ups: non-Windows build stub, child cleanup on an early-out path, unit tests for the version parser.

### Added (M6 : foundation)

- **Stable error codes**: every error on all three tools carries a machine-readable `code` (`guard.ssrf`, `deadline.hit`, `network.dns`, `wall.challenge`, `wall.paywall`, `content.binary`, `crawl.resume`, `archive.stale`, `cloak.suspected`, …) alongside the prose and `next_action` : agents branch on codes, not string matching.
- **Token-efficiency CI gate**: the live claims (focus ≥40% savings, toc ≤5%, probe ≤2% of page, link rendering) are now asserted offline against saved real-page corpora on every build (`tests/token_invariants.rs`).
- **Memory soak gate**: 200 full-pipeline extractions + 10k handle churn + 800 page-history records with RSS growth asserted bounded (`tests/soak.rs`) : a creeping daemon is a build failure, not a surprise.
- **Crash-only supervisor**: `donsetch mcp --supervised` proxies stdio over a supervised child daemon : a panic-abort (or a SIGKILL) restarts the daemon (500ms backoff, 5-crash give-up), held requests are replayed, idle deaths are caught within 500ms, and the MCP session survives. Live-verified: SIGKILL mid-session, all requests answered after restart.
- **Homebrew tap**: `brew tap dondai44423/donsetch && brew install donsetch` (formula staged, published with the release).
- **Release workflow hardening**: release builds are `--locked` (deps can't drift mid-release); every platform binary must *report the tagged version* before packaging : a missed `Cargo.toml` bump fails the release job, not the user's `--version`; GitHub release notes are generated from `CHANGELOG.md` (curated) with commit-log notes appended, not the bare commit log.
- **pi agent extension v3**: tools now run under the crash-only supervisor (`mcp --supervised` : a SIGKILLed daemon no longer kills the pi session); pi's Esc/cancel forwards real MCP cancellation so server-side fetch/crawl work actually stops; tool cards surface v3 stable error codes (`[deadline.hit] …`) and `stitched ×N` pagination. Tool definitions are discovered live from the binary, so `pi update --extensions` picks up all of v3 with no extension-side pinning.

### Decision

- **HTTP/3: not in 3.0.0** (timeboxed spike concluded : see design notes): h3 fingerprinting is not yet a vendor signal, h2 fallback is first-class everywhere, and a second transport stack (quiche + duplicate BoringSSL) pre-3.0 trades proven reliability for an unmeasured signal. The bar to ship post-3.0 is documented.


## [2.5.0] - 2026-08-22

The polish & reliability release: one daemon-crashing charset bug fixed (#35), four panic-abort paths closed, one infinite hang capped, the error contract extended to every tool, and installation/upgrades hardened across platforms.

### Fixed

- **ghost-dom double-decoded browser text as GB18030 mojibake (#35)**: the headless-browser tier reads UTF-8 text from the live DOM via CDP : the browser already decoded the page. But the rendered DOM keeps the page's original `<meta charset=gb18030>` declaration, so the charset sniffer honored it and "decoded" the already-UTF-8 bytes a second time (末日乐园 → 鏈棩涔愐涯 on 69shuba). Browser-provided text is now pinned as UTF-8 (`GHOST_TEXT_CT`) at every extraction site (fetch ghost paths, actions, render cache, crawl ghost escalation). Raw HTTP bytes keep full detection : the v2.3.8 GBK/Big5/Shift-JIS fixes are untouched.

- **Daemon-abort panics (release builds run `panic=abort` : each of these was a one-request kill)**:
  - `js_unescape`: a literal backslash before a multi-byte UTF-8 character (hostile or sloppy page in a Next.js flight frame) advanced the cursor mid-character; the next string slice panicked. Copy the full character instead.
  - Pagination: unclamped `max_chars`/`offset` tool args wrapped `start + max_chars` below `start` (integer overflow) → slice panic. Now saturating arithmetic plus server-side clamps (`max_chars` 200..=1 MiB, `offset` ≤ 1e9).
  - Pagination resume: the 500-byte block-boundary search window could split a multi-byte character on CJK pages → slice panic. Window end is floored to a char boundary.
  - Ghost debug HTML dump could slice a multi-byte character at byte 1200.

- **Infinite hang**: `Cdp::connect` : the only unguarded network primitive in the ghost stack : could hang a tool call forever if the browser accepted TCP but stalled the WebSocket handshake. 10-second cap.

- **Unclamped action waits**: a `wait` step with `ms: 3600000` stalled the tool call for an hour with no cancellation path. Per-step waits cap at 30s, selector/text polls at 60s.

- **Crawl resume via CLI**: `donsetch crawl "" --resume <token>` errored with "url must be http(s)" before reaching the resume loader (the MCP path accepted it, the CLI didn't). Empty-URL resume-only invocation now works.

### Changed

- **Windows browser discovery** now probes Microsoft Edge install directories (often the only CDP-capable browser on a stock Windows box : its directory is never on PATH), per-user Chromium, and the Playwright cache. Ghost escalation, browser actions, and `doctor` work on default Windows installs.

- **macOS Intel (darwin-x64) supported end-to-end**: prebuilt binaries now build in CI (native `macos-15-intel` runner), `npm install` accepts the platform, and self-update maps it correctly. Core build (no OCR/rerank : `ort-sys` ships no prebuilt ONNX Runtime for Intel macOS; same trade-off as Linux ARM64).

- **npm install.js hardened**: musl (Alpine) systems are detected up front with an honest "glibc-linked binary will not run" error instead of a deferred cryptic spawn failure; `tar` presence is checked on Windows before downloading; stale/truncated leftover binaries (< 1 MiB) are re-fetched instead of shadowing a fresh install; extraction is verified before chmod.

- **Error contract extended to every tool**: `web_crawl` and `web_search` failures now return structured errors with escalation trace + `next_action` (crawl failures classified permanent vs transient : bad seed/expired token no longer masquerade as retryable); crawl ghost-escalation failures surface their reason (launch error, captcha, timeouts) in `skipped[]` instead of vanishing; SSRF / binary-content / extraction-failure errors carry `next_action`; zero-result searches suggest the available levers.

- **CLI exit codes honest**: `update`, `doctor`, and `rollback` exit 1 on failure (scripts gate on `$?`); bulk-fetch JSON mode no longer collapses walled/transient failures to the permanent exit code; signal exit code matches the received signal.

- **Search meta reports rerank state**: a silently-degraded cross-encoder (feature off / model failed to load) is now visible in `structuredContent.rerank` instead of stderr-only.

### Security / Reliability

- **Sitemap decompression bomb capped**: gzip sitemaps decompress through the same 64 MiB cap as every other path : a malicious `.xml.gz` could previously OOM the daemon via unbounded allocation.
- **HPACK hostile index 0**: `checked_sub` instead of unsigned wrap (protocol-violation byte from a hostile server).
- **MCP stdout write failures** now log and shut down instead of silently serving into a broken pipe while the client waits forever.
- **Update flow**: backup-copy failure warns before the atomic swap (rollback would otherwise be silently impossible); cookie-vault persist failure logs instead of silently dropping warm clearance state.
- **Key masking** (`donsetch keys list`) is char-boundary-safe for keys containing multi-byte characters.
- `fetch` validates URL parse up front : an unparseable URL can no longer flow through the pipeline with an empty host, poisoning domain profiles.
- `/tmp` literals replaced with `std::env::temp_dir()` (ghost screenshots, search debug dumps) : Windows-safe.
- `doctor`'s browser-timeout remedy is platform-appropriate (no `pkill`/`/tmp` advice on Windows/macOS).

## [2.4.1] - 2026-08-20

### Fixed

- **Cyrillic search results mangled (#28)**: search engine result pages were decoded with `String::from_utf8_lossy`, which produces replacement characters for non-UTF-8 encodings. A page in Windows-1251 (Cyrillic) showed question marks instead of text. Search now uses the full charset detection pipeline (`charset::decode`) that handles Content-Type, BOM, meta charset, and statistical detection.

- **Cached search results ignore max-results (#29)**: `rank::merge` trimmed results to `max_results` before caching. A first search with max=2 cached only 2 results; a later search with max=10 got the stale 2 from cache. Merge now always produces 12 results (the cache ceiling), the response trims to `max_results`, and the cache stores the full 12.

- **pi-extension.ts broke on [meta] block**: the pi extension read `content[0].text` which is now the `[meta]` block, not page content. Fixed to join all content blocks and skip `[meta]`-prefixed ones.

- **Japanese legacy encoding detection (Shift-JIS, EUC-JP)**: same tofu problem as Chinese GBK/Big5. Pages with no charset declaration in Shift-JIS or EUC-JP fell back to UTF-8 lossy, producing replacement characters. Statistical detection now covers Shift-JIS (detected by kana presence in decode) and EUC-JP (detected in the ambiguous 0xA1-0xFE range by kana in EUC-JP decode vs Hangul in EUC-KR decode).

### Changed

- Bump boring 5.1.0 -> 5.2.0, boring-sys 5.1.0 -> 5.2.0, tokio-boring 5.0.0 -> 5.2.0, futures-util 0.3.33 -> 0.3.34, actions/download-artifact v4 -> v8.

## [2.4.0] - 2026-08-20

### Fixed

- **Crawl fails on PDF with 3-second timeout (#26)**: PR #23 added a 3-second `spawn_blocking` timeout for PDF extraction in crawl to isolate ARM64 PDFium hangs. But 3 seconds is far too short for real PDFs: a 28 MB archive.org PDF takes ~70 seconds to process. The timeout is now 300 seconds (5 minutes), covering large PDFs while still preventing infinite hangs. `fetch` was never affected (it has no timeout on PDF extraction).

- **Claude Code and VSCode ignore text content when structuredContent is present (#27)**: some MCP clients (Claude Code, VSCode) show only one form of response, either text content blocks or structuredContent, and structuredContent takes precedence. When both are present, the text content (actual page markdown) is dropped, and the agent sees only metadata. Fix: all MCP responses now prepend a compact `[meta]` JSON text block containing essential fields (url, tier, verdict, content_ok, thin, next_offset, tokens_est, lang, title, pdf_pages) before the content. Clients that only show text now see both metadata and content. Clients that show both see slight redundancy (meta block + structuredContent), which is acceptable. Search results keep structuredContent-only (the user confirmed structured is more useful there). Error responses now include `next_action` in the text content for the same reason.

- **CLI output broken by [meta] block**: the CLI tool only extracted `content[0].text`, which became the `[meta]` block. Fixed to iterate all content blocks and skip `[meta]`-prefixed ones.

## [2.3.9] - 2026-08-20

### Fixed

- **`max_chars` ignored on PDF fetch (#25)**: the markdown output was correctly paginated, but the MCP `structuredContent` included the full `pdf.per_page` array with one entry per page. A 1032-page PDF produced 60K of per-page JSON alone, blowing past the MCP response limit even with `max_chars=400`. The `per_page` array is now capped at 50 entries; a summary (total pages, OCR pages, mean confidence) is always included, and `per_page_capped` signals when the detail was truncated.

## [2.3.8] - 2026-08-20

### Fixed

- **Chinese/CJK text shows tofu boxes and garbled encoding (#24)**: three bugs in charset detection caused Chinese (and Korean) text to decode incorrectly:
  1. **Content-Type charset was case-sensitive**: HTTP headers are case-insensitive, but `charset=` was matched case-sensitively. `Content-Type: text/html; Charset=GBK` fell through to the meta sniff, and if the page had no `<meta charset>`, the fallback was UTF-8 lossy, producing U+FFFD tofu for every CJK byte pair. Now case-insensitive.
  2. **Quoted charset values were dropped**: `charset="utf-8"` (with quotes) produced an empty label because the quote character was used as a split delimiter before the value was extracted. Now handles double and single quotes.
  3. **No statistical fallback for undeclared CJK encodings**: pages with no charset in Content-Type, no BOM, and no `<meta charset>` fell back to `String::from_utf8_lossy`, which turns GBK/Big5/EUC-KR bytes into replacement characters. Added byte-pattern analysis that distinguishes GBK, Big5, and EUC-KR by their lead/trail byte ranges, with a decode-and-compare fallback for ambiguous cases (all bytes in 0xA1-0xFE). The meta charset scan window also grew from 2 KB to 4 KB.

- **CJK Unicode ranges incomplete**: `char_script()` only recognized CJK Unified Ideographs (U+4E00-U+9FFF), Extension A (U+3400-U+4DBF), and Extension B (U+20000-U+2A6DF). Now also covers Extensions C-F, Compatibility Ideographs, Compatibility Supplement, Radicals Supplement, Kangxi Radicals, and CJK Strokes.

## [2.3.7] - 2026-08-19

### Fixed

- **Windows: debug builds die with `STATUS_STACK_OVERFLOW` (#18)**: the main thread's stack comes from the PE header, 1MB by default, against Linux's 8MB. DonSeTch runs its whole future tree there via tokio's `block_on`, and `fetch_tool`'s frame does not fit unoptimized: `cargo build` produced a binary that aborted in `__chkstk` before the function body ran. Release fit only because optimization shrank the frame. `build.rs` now requests 8MB (`/STACK` on MSVC, `-Wl,--stack` on MinGW), so the ceiling no longer depends on the build profile.

- **HTTP 304 (cached re-read) reported as `Blocked` at status 200 (#20)**: re-reading the same URL in one long-lived process (the MCP server) failed with `verdict: Blocked, status: 200`, even though the page was fine and the first read of it succeeded. A re-read asks the server "has this changed?", and an unchanged page answers HTTP 304 Not Modified with an empty body. Wall detection has no rule for 304, so that empty response scored as `Blocked`; the cached body, status and headers were then merged back in over it, but the verdict was left behind. The verdict is now re-scored over the merged body, as the fresh-cache path already did. This hit every read after the first, permanently, for any page served with an ETag but no `Cache-Control` (S3/CloudFront, nginx defaults). The CLI was never affected, since its cache lives and dies with each run.

- **Basic auth and proxy auth headers were corrupted by a base64 bug (#15)**: the encoder placed its `=` padding at the start of the final group instead of the end, so `user:passwd` encoded as `dXNlcjpwYXNz==QA` rather than `dXNlcjpwYXNzd2Q=`. Only credentials whose byte length was an exact multiple of 3 came out valid; everything else was rejected by the server. Covered by RFC 4648 test vectors.

## [2.3.6] - 2026-08-19

### Added

- **HTTP proxy support**: standard `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, and `NO_PROXY` environment variables are now respected by all tier-1 fetches and tier-2 Ghost browser launches. Follows the curl/wget convention: `HTTPS_PROXY` for https URLs, `HTTP_PROXY` for http URLs, `ALL_PROXY` as fallback, `NO_PROXY` for host-based bypass (exact match, suffix match with leading dot, and `*` wildcard). SOCKS5 proxies via `ALL_PROXY=socks5://host:port` are supported. The Ghost browser (Chrome) receives `--proxy-server` so tier-2 traffic also routes through the proxy.

- **Linux ARM64 (aarch64) prebuilt binaries**: GitHub Actions release workflow now builds `donsetch-linux-arm64.tar.gz` on `ubuntu-24.04-arm` (native ARM64), and the npm `install.js` postinstall script recognizes the `linux-arm64` platform (`process.platform=linux` + `process.arch=arm64`). `npm install -g donsetch` now works on aarch64 Linux. CI also runs the full test suite on `ubuntu-24.04-arm`.

### Fixed

- **HTTP basic auth dropped from URL userinfo (#15)**: the HTTP client discarded the `user:pass@` component when normalizing URLs, so every tier-1 request to a basic-auth URL went out unauthenticated. Credentials are now carried as an `Authorization: Basic` header, matching browser behavior. Also fixes the tier-2 regression where the ghost-retry with ghost cookies re-hit the auth wall and discarded already-rendered content.

- **macOS: visible, unresponsive Chrome window after tier-2 fetch (#14)**: on macOS, the Ghost browser was frozen with SIGSTOP after use, leaving a visible, unresponsive Chrome window on the desktop for up to 10 minutes. macOS now kills the browser on `GhostGuard::drop` (same fix as Windows in #11). The version probe (`probe_installed_major` and `check_chrome` in doctor) now passes `--headless=new` + temp `--user-data-dir` on macOS to avoid opening a visible window during version detection.

- **Termux (Android) build fails at 3 points (#16)**: (1) `boring-sys` panics on Android targets without `ANDROID_NDK_HOME`. Documented workaround: `export ANDROID_NDK_HOME=$PREFIX` before building. (2) `build.rs` panicked on `target_os = "android"` with no PDFium source. Android now uses bblanchon's shared library (`libpdfium.so`) instead of kognitos' glibc-targeted static archive (`libpdfium.a`), linked as `dylib=pdfium` with `c++_shared` and `log`. (3) `known_chrome_paths()` was `#[cfg(target_os = "linux")]` only, so Android failed to compile. Introduced `linux_like` cfg flag (emitted by `build.rs` for both `linux` and `android` targets) to share all Linux code paths with Android.

- **Linux headless fallback**: when no Xvfb and no DISPLAY are available on Linux (WSL, headless server, container), Ghost now falls back to `--headless=new` mode instead of silently failing.

## [2.3.5] - 2026-08-19

### Fixed

- **Windows: orphaned Chrome processes after every fetch (#11)**: `AssignProcessToJobObject` requires both `PROCESS_SET_QUOTA` **and** `PROCESS_TERMINATE` on the process handle, but only the former was requested. The call failed with `ERROR_ACCESS_DENIED`, leaving the Job Object empty, so `KILL_ON_JOB_CLOSE` had nothing to kill when the handle dropped, and the whole browser tree outlived donsetch. Because the orphans inherit donsetch's stdout, any pipeline calling donsetch would also block until they were killed by hand, which looked like donsetch itself hanging.

- **Silent Job Object assignment failure**: the failure branch was empty, so this degraded silently. It now warns unconditionally and names the consequence, matching the existing convention for failure-with-fallback messages.

## [2.3.4] - 2026-08-19

### Added

- **Termux (Android) support**: first-class native support for Termux. DonSeTch auto-detects Termux via `$PREFIX` env var, finds Chromium at `$PREFIX/bin/chromium-browser`, skips Xvfb (uses `--headless=new` mode since Android has no X11 by default), and the doctor reports correctly. Build: `pkg install rust clang make pkg-config go lld && cargo build --release`.

### Fixed

- **Linux headless fallback**: when no Xvfb and no DISPLAY are available on Linux (WSS, headless server, container), Ghost now falls back to `--headless=new` mode instead of silently failing. Previously, the browser would try to connect to a non-existent display and crash.

- **build.rs Android target**: LLD auto-detection, PDFium target pair mapping, and target triple now all handle `target_os = "android"` correctly. Android uses the same Linux ELF static archives for PDFium.

## [2.3.3] - 2026-08-19

### Fixed

- **Windows: Chrome window popping up during search/fetch (#10)**: `probe_installed_major()` ran `chrome.exe --version` without `--headless`, which opens a visible GUI window on Windows (and may pop the profile picker since no `--user-data-dir` is passed). The probe now passes `--headless=new` plus a temp `--user-data-dir` on Windows so Chrome prints the version and exits silently. Result is cached in a `OnceLock` so the probe runs at most once per process. Same fix applied to `check_chrome()` in doctor.

- **Windows: Chrome not auto-closed after tier-2 fetch (#11)**: the Ghost browser was frozen (not killed) after use, leaving a visible, unresponsive Chrome window in the taskbar. On Windows, the browser is now killed immediately when the GhostGuard drops. The Proc's Drop closes the Job Object handle, triggering `KILL_ON_JOB_CLOSE` which kills the whole browser tree. The warm-browser optimization is sacrificed on Windows for a clean user experience.

- **WSL: Xvfb fails to start (#12)**: `/tmp/.X11-unix/` directory may not exist under WSL and minimal container setups, preventing Xvfb from creating the X11 socket. The directory is now created with `create_dir_all` before starting Xvfb. Startup timeout increased from 5s to 10s for slower environments. Error messages updated to be distro-agnostic (`apt install xvfb` alongside `pacman`).

## [2.3.2] - 2026-08-18

### Fixed

- **Linux ARM64: default build now works out of the box**: `ocr` and `rerank` are no longer default features. ONNX Runtime's C++ global constructors (protobuf `InitProtobufDefaultsSlow`) deadlock at startup on aarch64 Linux before `main()` is reached, making the full-feature binary hang indefinitely. The default build (fetch, search, crawl, PDF) works standalone. CI and release builds explicitly enable both features with `--features ocr,rerank`.

- **Linux ARM64: LLD auto-detection**: GNU ld on aarch64 rejects LLVM-produced PDFium static archives (reports "architecture: UNKNOWN!"). `build.rs` now auto-detects `ld.lld` and injects `-fuse-ld=lld` when available. No manual `RUSTFLAGS` needed. Warns if LLD is missing on aarch64.

- **Snap Chromium resolution**: `/snap/bin/chromium` is a symlink to `/usr/bin/snap` and doesn't reliably pass CDP flags through Snap confinement. Ghost now resolves Snap wrappers to the real Chromium binary inside the snap mount (`/snap/chromium/current/usr/lib/chromium-browser/chrome`).

- **Doctor: accurate feature reporting**: OCR and rerank checks now report "not compiled" when the binary was built without those features, instead of showing "not cached".

- **OCR/rerank init timeout safety**: ONNX Runtime initialization (both OCR and reranker) now runs in a separate thread with a 30s timeout. If ONNX's C++ constructors deadlock, the tool degrades gracefully instead of hanging forever. Reranking falls back to RRF+BM25; OCR falls back to the glyph stream.

- **Build-time aarch64 + ONNX warning**: when `ocr` or `rerank` features are explicitly enabled on aarch64 Linux, the build script emits a warning about potential startup deadlocks.

## [2.3.1] - 2026-08-17

### Fixed

- **Crawl: auto-scope drift on multi-tenant hosts** : seeding a crawl at `docs.rs/tokio` (single-segment path) returned `None` from `auto_scope`, causing the crawler to explore the entire `docs.rs` sitemap instead of staying within `/tokio/`. Fixed: single-segment paths now scope to `/{segment}/*`. Before: 383 off-topic pages fetched (async-blocking-bridger, asm_block, etc.). After: 5 pages, all within `/tokio/`.

- **Crawl: focus filter false positives from compound terms** : `focus_match` tokenized `spawn_blocking` into `spawn` + `block`, then matched `block` against unrelated paths like `/ant-libp2p-allow-block-list/`. Fixed: compound terms (containing `_` or `-`) are matched as full substrings OR require ALL fragments to match. `spawn_blocking` must appear as `spawn_blocking` in the path, or both `spawn` AND `block` must be present.

- **Fetch: content density threshold too high** : lowered from 50KB to 20KB raw and 5000 to 3000 chars extracted. Sites like artstation (91KB raw, 866 chars, 0.9% density) now correctly escalate to tier 2. Sites like bilibili (24KB raw, 1476 chars, 6% density) are not flagged.

- **Fetch: ghost settle time increased to 4s** : 3s was not enough for some SPAs (crates.io occasionally settled at 8KB before hydration). 4s gives SvelteKit/React enough time to download, parse, and execute JS bundles.

- **Doctor: TLS fingerprint false warning** : `tls.peet.ws` being unreachable showed a warning in `donsetch doctor`. Changed to Pass: the TLS stack is active (used for every fetch); the external fingerprint service being down is not a DonSeTch issue.

- **Tests: crawl_cycles_terminate with root seed** : test was seeded at `/a` which auto-scoped to `/a/*`, preventing the root page from being fetched. Fixed: seed at `/` (root) so auto-scope returns `None` and all paths are in scope.

## [2.3.0] - 2026-08-17

### Fixed

- **False positive ContentOk on SPA shells** : pages that server-render their layout (navigation, sidebar, footer) but client-render the main content produced enough boilerplate text (> 800 chars) to pass the thin check. The tool returned this boilerplate as content without escalating to tier 2. Added content density check: if raw HTML is > 50KB and extracted text is < 5% of raw with < 5000 chars, the page is classified as a JS shell and triggers tier-2 escalation. Measured false positives: artstation (0.9% density), all caught. Real pages: 15-40%+ density, never triggered.

- **Ghost (tier 2) settles too early on SPA shells** : the ghost_fetch content-quality oracle settled after 2 stability polls (~400ms), before SPAs had time to hydrate and render their content. A stable 8KB DOM at 400ms is a SvelteKit/React shell, not a complete page. Added a minimum settle time of 3 seconds for DOMs < 50KB, giving SPAs time to download, parse, and execute their JS bundles. Large DOMs (>= 50KB) settle fast as before. Fixed: crates.io (SvelteKit, was 8KB shell, now 47KB full render), users.rust-lang.org (Discourse, was intermittent 30KB shell, now consistent 397KB full render).

- **Pi extension TUI: truncateToWidth ANSI leak** : pi-tui's `truncateToWidth` function injects `\x1b[0m` RESET codes around the ellipsis even when the input is plain text. These RESET codes broke pi's green/red tool-call overlay mid-line, causing text to fall outside the highlight. Replaced all `truncateToWidth` calls with a local `truncate()` function that adds zero ANSI codes.

## [2.2.4] - 2026-08-17

### Fixed

- **Pi extension TUI: visual glitch fixed** : stripped ALL ANSI color codes from renderCall and renderResult. Plain text only. Pi wraps tool calls in its own green (success) / red (failure) highlight; our ANSI RESET codes were breaking pi's overlay mid-line, causing text to fall outside the highlight and show with the TUI background color.

## [2.2.3] - 2026-08-17

### Fixed

- **Pi extension TUI: removed all green/red ANSI from renderResult** : pi handles success (green) and failure (red) coloring itself. Our own green/red codes bled into pi's highlight causing a visual glitch. renderResult now outputs only amber (tool name) and dim (metadata).

## [2.2.2] - 2026-08-17

### Changed

- **Pi extension TUI: provider + cache display** : search results now show the provider (`via local`, `via exa`, `via tavily`), so the agent and user can see which engine was used. Fetch results show `via cache` when warm cookies were used (not a fresh fetch) and `via ghost` when the browser escalated.
- **Pi extension TUI: success/fail coloring fix** : removed all green and red ANSI codes from renderResult. Pi's TUI already wraps successful tool calls in green and failures in red; our own green/red codes bled into pi's highlight causing a visual glitch. renderResult now outputs only amber (tool name) and dim (metadata) : pi handles the success/fail coloring.

## [2.2.1] - 2026-08-17

### Changed

- **Crawl auto-scope** : when `include_paths` is empty, the crawl now auto-derives a path scope from the seed URL's path. `docs.rs/tokio/latest/tokio/` stays within `/tokio/latest/tokio/*`; `github.com/tokio-rs/tokio/wiki` stays within `/tokio-rs/tokio/*`. Multi-tenant sites (docs.rs, github.com) and multi-section sites (stripe.com, nextjs.org) no longer escape the seed's section. The user no longer needs to manually set `include_paths` for the common case.
- **Focus filtering on all link discovery paths** : when a `focus` query is set, links with zero focus-token matches are now filtered from BFS outlinks, pagination `<link rel="next">`, RSS/Atom feed entries, and sitemap frontier seeding. Previously only the sitemap map display was focus-filtered; all discovered links were enqueued regardless of relevance. The filter uses a smart soft/hard approach: if the current page has any matching links, non-matching links are hard-filtered (only relevant pages crawled). If no links match (e.g., a homepage linking to a tutorial that links to the target content), non-matching links are soft-filtered (enqueued at low priority) to enable multi-hop discovery.
- **Junk path filtering** : common non-content paths (`/login*`, `/signin*`, `/signup*`, `/register*`, `/auth*`, `/oauth*`, `/account*`, `/settings*`, `/cart*`, `/checkout*`, `/favicon*`) are now excluded by default, merged with user-specified `exclude_paths`.
- **Faster crawl pacing** : base inter-request delay reduced from 300ms to 200ms; skim dwell cap reduced from 300ms to 100ms. Roughly 2x faster crawls with zero observed throttling on test sites.

### Fixed

- **Sitemap focus filter bug** : the sitemap filter used `score <= 0.0` which incorrectly filtered deep but relevant pages (depth_prior made the total score negative even with a focus token match). Replaced with `focus_match()` which checks for any token match regardless of depth.
- **Sitemap seeding not focus-filtered** : sitemap entries were seeded into the frontier without focus filtering (only the map display was filtered). Now all sitemap-seeded entries pass the focus gate.

### Added

- **`next_action` in crawl output** : when the crawl returns 0 pages or stops early, the structured output now includes a `next_action` field with actionable guidance: "use mode=content", "try broader include_paths", "the site blocked the crawler", "resume={token} to continue", etc.

## [2.2.0] - 2026-08-17

### Fixed

**Reliability: the self-improving fetch loop actually self-improves now.** Four compounding bugs made ghost-solved domains re-need the ghost forever and occasionally served bot-wall pages as content:

- **Fake solves** : the tier-2 oracle settled on modern Cloudflare interstitials ("Performing security verification", ~344 visible chars of vendor boilerplate) and recorded them as solved, then replay-served the wall page as `ContentOk`. New interstitial detection layer (title/H1 boilerplate + near-empty-DOM-with-challenge-markers shapes) runs before the visible-text override in `detect_dom_smart` and `detect`. The ghost now waits for real clears.
- **Learning was gated off on re-solves** : a `skip-to-solve` re-fetch (cookies past their TTL) never called `record_solved` because `learn` required a fresh tier-1 challenge, so expired domains went ghost-first forever. Learning now fires on every wall-driven escalation. Live-verified: solve once → next fetch rides warm tier 1 in ~0.4s.
- **State poisoning** : ANY non-content verdict (404, 429, paywall, auth wall) marked domains `needs_tier2`, forcing a 20s ghost launch on every later fetch of that domain. Only real `Challenge` verdicts set the flag now; terminal verdicts move counters only. One-time migration un-poisons existing profiles that never recorded a solve (144 → 15 in the dev state file).
- **Warm-stale over-learning** : a single walled warm fetch (often transient challenge rotation) cleared the cookie vault and clamped `observed_lifetime` to as low as 1 second (the live stackoverflow case), killing warm routing permanently. Two consecutive failures are now required, and the learned lifetime is floored at 120s.
- **`replay_ok` gating** : warm routing now requires the post-solve tier-1 retry to have VERIFIED that these cookies actually work on tier 1 (some vendors bind clearance to the browser fingerprint; replay is impossible there). Unverifiable cookies never earn a doomed warm roundtrip again.
- **Ghost 404 laundering** : on skip-to-solve routes the ghost happily rendered 404 pages (browsers do) and the pipeline served them as `ContentOk`. The post-solve tier-1 retry is now the oracle of record for terminal verdicts (404/paywall/auth): dead URLs return honest errors.
- **Version coherence** : tier 1 claimed Chrome 150 headers while the ghost ran the installed Chromium 151 (client hints advertise the real version even under `--user-agent`). The installed browser's major version is now probed at startup and both tiers advertise the same coherent identity : clearance cookies bind to it.

**DonSift content fidelity** (the agent-reported gaps):

- **Math is no longer destroyed.** `<math>` elements are recovered as LaTeX: MediaWiki `alttext` first (with the `{\displaystyle}` wrapper stripped), then `<annotation encoding="application/x-tex">`, then a compact MathML serialization (`W_{Q}^{T}`, `(QK^{T})/(sqrt(d_{k}))`, matrices as `(a, b; c, d)`). Hidden-math exception: `display:none`/`aria-hidden` wrappers around `<math>` (the a11y twin of rendered formula images : MediaWiki, MathJax, KaTeX shape) are extracted instead of skipped. Live-verified on the attention-paper Wikipedia page: every formula and matrix variable renders. `<sup>`/`<sub>` content is preserved as `^{...}`/`_{...}` (only citation markers like `[1]` are dropped).
- **Discussion threads are no longer lossy.** Hacker News gets a dedicated extractor (threads AND the 2026 comment-permalink layout): full comment text (was: table cells truncated at 120 chars / entire subtrees dropped), authors, ages, reply depth via indentation, story header with points. Generic fix for other forums: layout/prose tables (any cell ≥300 chars, single-column tables, `role="presentation"`) are walked as containers instead of rendered as pipe tables; `class="comment"` is no longer treated as boilerplate (it silently removed whole comment sections from scoring).
- **Feeds render as feeds, not raw XML.** RSS 2.0 / Atom / JSON Feed → structured markdown: channel header, items with linked titles, dates, HTML-stripped summaries (was: 25KB CDATA blob). Handles lying Content-Types (`text/xml`, `text/plain`) by payload sniffing, and the HTML-parser traps (`<link>` void-element mangling, CDATA leakage) via preprocessing.
- **Thin-hole closed** : a 27KB page extracting 250 chars over 3+ boilerplate blocks was classified non-thin (how challenge pages leaked through). Any page over 5KB yielding <800 chars is thin now.
- **HTML served as `text/plain`** is parsed as HTML instead of passing through as angle-bracket soup.
- **`tokens_est` is honest** : dedicated extractors reported full-document token counts instead of the returned slice's.

**Fetch and escalation:**

- **`/pdf/` path convention honored everywhere** : `arxiv.org/pdf/1706.03762` previously skipped PDF early-detection (only `.pdf` suffix counted), escalating to a 23s ghost roundtrip; now routed straight to DonSheet (0.7s, tier 1).
- **Walls never enter the revalidation cache** : a challenge interstitial carrying an ETag was re-served fresh as content on later fetches; fresh-cache hits also get honest verdicts now instead of hardcoded `ContentOk`.
- **Warm cookies are no longer killed by extraction gaps** : a warm `ContentOk` that extracts thin is only treated as a shell when the body is big with almost no visible text (real shell evidence); rich-visible-text pages with thin extraction keep their valid cookies.
- **Turnstile clicks retry** : the checkbox iframe renders late and repositions; the old one-shot click usually fired before it attached. Up to 3 attempts, re-finding geometry each time. (Interactive captchas remain an honest dead end by design.)
- **Section slices no longer trigger ghost escalation** : a small `section=` result on a huge page computed as "thin" (shell) and escalated to the browser, which returned the FULL page instead of the requested section. A matched section is intentionally small; shell detection is skipped for it.
- **Math brace fidelity** : the `\displaystyle` wrapper strip removed exactly one closing brace per formula (`W_{Q}` stayed intact; the previous `trim_end_matches` ate inner braces).
- **HN threads honor `focus`** : relevant comments surface on 700-comment threads (with the standard no-match notice); previously the dedicated extractor ignored the query and returned the first N comments.
- **Legacy lifetime de-poisoning** : pre-fix `observed_lifetime` values below the 120s floor are dropped at load AND on each new solve; stackoverflow (clamped to 1s by the old bug) rides warm tier 1 again.

### Added

- **Crawl explains its pace** : when a site's robots.txt declares `Crawl-delay` and it's honored, the crawl output says so (`robots crawl-delay: 30s between requests (site-declared; pass respect_robots=false to override)`) plus `crawl_delay` in structuredContent. A slow crawl is no longer a mystery.
- **Feed extraction surface** : feed URLs return `content_kind: Listing` with item counts in `blocks_total`/`blocks_shown`.

## [2.1.2] - 2026-08-16

### Added

- **Pi agent TUI rendering** : custom `renderCall` and `renderResult` for all 3 tools in the pi extension. Tool calls show a clean amber icon + tool name + key arg (URL or query). Results show a compact status line (✓/✗ glyph, tool name, metadata) plus a one-line preview. No more raw content dumps in the TUI : the LLM still gets full content, the user sees a clean summary card. Amber theme matching DonSeTch's identity (#ffb200).

## [2.1.1] - 2026-08-16

### Added

- **Pi agent support** : `pi install npm:donsetch` now works natively. The npm package ships a pi extension that spawns the donsetch MCP binary at session start, discovers tools dynamically via `tools/list`, and registers them as native pi tools. Zero configuration, zero maintenance : tool definitions are fetched from the binary, so they stay in sync automatically. If the binary is missing (e.g. npm blocked postinstall), the extension auto-downloads it from GitHub Releases.
- **Tool-def token optimization** : cut 203 tokens of duplicated/redundant text from MCP tool descriptions (2,566 → 2,363 tokens, measured with tiktoken/GPT-4o). No quality loss : all behavior guidance preserved.

## [2.1.0] - 2026-08-16

### Added

- **`donsetch status`** : one-glance overview: version + update check, search config (providers, keys, default mode), proxies count, cache size, and health hint. No probes, no browser launch : fast. The "I just installed it, what's the state?" command.
- **`donsetch help <command>`** : route to any command's help: `donsetch help keys`, `donsetch help proxy`, `donsetch help fetch`, etc. Falls back to top-level help for unknown commands.
- **`donsetch keys default local`** : set the local keyless search engine as the default search method, even when BYOK provider keys are configured. When local is the default, the local 5-engine search is tried first and BYOK keys are only used as fallback if local search fails. This lets users test or use the local engine without removing their keys. `donsetch keys default <provider>` switches back to BYOK-first mode.
- **`donsetch keys export [path|-]`** : export all BYOK keys and config to a file (with 0600 permissions) or stdout (with `-`). Useful for backup, transfer between machines, or dotfiles repos.
- **`donsetch keys import <path>`** : import a config from a file previously exported by `keys export`. Replaces the current config entirely. Validates structure (provider names, key states, default) before saving.
- **`donsetch keys clear`** : remove all keys and reset to a clean state. The nuclear option for starting fresh.

### Fixed

- **Proxy missing from top-level help** : `proxy` command was not listed in `donsetch --help`, making it undiscoverable. Now shown in the MANAGEMENT section alongside `keys`, `doctor`, `update`, etc.
- **`proxy remove` now accepts numeric indices** : `proxy list` displays proxies as `1, 2, 3, ...` but `proxy remove` only accepted `host:port` or full URLs. Now `donsetch proxy remove 1` works. Handles multiple indices (`remove 1 3 5`) with correct order-of-operations (collects all first, removes in reverse to avoid index shifting). Backward compatible with `host:port` and full URL arguments.

## [2.0.0] - 2026-08-16

The v2 quality jump : a direct response to the 50-case
DonSeTch-vs-Hound comparison. Search top-1 decisiveness, browser
actions inside fetch, honest telemetry on every result, crawl
elastic pacing, and a browser path that's boring to install.

### Added

- **Browser actions in `web_fetch`** : page control inside fetch: `actions=[{...}]` runs click / type / press / scroll / hover / wait steps in the headless browser BEFORE extraction. Deterministic waits (`wait_selector`, `wait_text`), element addressing by CSS selector or visible text, human-cadence typing (log-normal key gaps, think-pauses), trusted CDP input events with bezier mouse paths. Up to 16 steps, validated before any browser time is spent. After the script, the normal extraction pipeline runs (focus/section/toc apply to the interacted page). Per-step results in `structuredContent.actions`; the first failing step aborts honestly with everything that succeeded. Form submits, search flows, load-more, lazy-load scrolls : one call, no separate browser tool.
- **Authority-aware search ranking** : the decisive top-placement layer. v1 had top-5 recall (23/25) but weak top-1 placement (6/25 vs hound's 13/25); v2 measures **29/30 top-1, 30/30 top-3** on the 30-query regression suite (`bench/regression.py`). Query-aware official-domain registry (~130 tech entries), title entity-term coverage with exact-phrase bonus, docs-seeking amplification, paper-repository authority for research queries, and news freshness ranking (the `published` field was dead data in v1 : it ranks now).
- **Escalation trace** : every fetch result (success AND error) carries `structuredContent.escalation`: the ordered steps actually taken (route decision → HTTP fetch → browser launch → ghost render → cookie retry → fallbacks) with per-step latency. A 3-second fetch is no longer opaque.
- **Structured error contract** : errors now carry `structuredContent {url, status, verdict, next_action, escalation}`. `next_action` is a one-line instruction derived from the failure kind (retry with tier=2, wait 30-60s, needs credentials, use an interactive browser). The CLI JSON envelope surfaces it too.
- **New success fields** : `content_ok` (true content, not a JS shell), `quality` (0-1 content trust, previously computed but never surfaced), `lang`.
- **PDF per-page stats** : `structuredContent.pdf = {pages, per_page: [{page, chars, ocr, confidence}]}`: per-page extraction confidence (glyph trust for text pages, OCR mean confidence for scanned pages), page boundaries preserved where block merging deliberately flows text across pages.
- **Doctor browser proof** : doctor now checks Xvfb (with :99 reuse detection), performs a REAL browser launch through the exact tier-2 code path with the fingerprint selftest (webdriver=false verified, 40s bound), verifies ghost-state.json permissions (auto-tightens to 0600), and reports the rerank model cache. 13 checks total (was 9). All new paths are platform-neutral (macOS/Windows report Xvfb as not-needed and use off-screen headful).
- **Search regression suite** : `bench/regression.py`: 30 queries with canonical domains defined upfront, measuring hit@1/3/5. The report's bar (official/primary in top-3 for ≥80% of tech-doc queries) passes at 100%.

### Fixed

- **arXiv PDF false "blocked"** (from the 50-case report): wall detection marker-scanned PDF bytes as lossy text : a Cloudflare-fronted paper containing "attention required" plus a cf-ray header produced a Blocked verdict at HTTP 200. Binary bodies (PDFs, images, archives) are now exempt from HTML marker scanning on 2xx; bot walls speak HTML. Non-2xx still classifies normally.
- **Cloudflare "Enable JavaScript and cookies to continue" shells** (report: "do not call a response successful when it only contains…") are now Challenge, never success.
- **Crawl latency** (report: 6.29s median vs 0.45s): v1 slept ~2.7s/page (700ms pace + up to 2s anti-metronome dwell) plus serial sitemap probes. v2 elastic pacing: 300ms base pace, skim-model dwell (≤300ms), sitemap candidates probed in one parallel wave on miss, reactive escalation ladder unchanged (throttle/latency signals still back off aggressively). 5-page docs crawl now ~3.5s wall including extraction.
- **Domain-profile poisoning from browser fetches**: cookie write-back in the actions path no longer marks never-walled domains as needs_tier2 (the v1.1 reddit-poisoning bug class, caught in live testing).
- Actions on PDF-shaped URLs (`.pdf` suffix or `/pdf/` path segment) are rejected up front with a clear message instead of burning a browser launch on Chrome's PDF-viewer JS shell.

### Changed

- Search enrichment now prefetches the top 5 results (was 3) : parallel with a 4s cap each, so real page titles/descriptions feed the final ordering at no wall-clock cost.
- Crawl sitemap child-index recursion is wave-parallel (bounds of 8) instead of serial.

## [1.2.0] - 2026-08-16

Security hardening : full audit by GLM 5.3 found 8 live-proven
vulnerabilities. All patched, PoC-verified against the release binary.

### Security

- **SSRF: DNS pinning** : hostnames resolving to private/loopback addresses are now blocked at the transport layer (post-resolution IP check, TOCTOU-safe). Previously only literal IPs were checked, so `127-0-0-1.nip.io` or any rebinding DNS reached loopback and cloud metadata endpoints. Escape hatch: `DONSETCH_ALLOW_PRIVATE_EGRESS=1`.
- **SSRF: redirect re-check** : every redirect hop is now checked with the SSRF guard before following. Previously the guard ran once on the initial URL; a public URL redirecting into a private network bypassed it.
- **SSRF: crawl guard** : `web_crawl` now checks the seed URL with the SSRF guard (same as `web_fetch`). Previously crawl had no guard at all.
- **Decompression bomb** : all decompression codecs (br/gzip/deflate/zstd) and identity bodies are now capped at 64 MiB. A 500 KB gzip body expanding to 512 MB previously caused unbounded memory growth; now returns a clean error.
- **h2 memory DoS** : three amplifiers fixed in the custom HTTP/2 stack: CONTINUATION flood capped at 256 KiB header blocks, frame size cap reduced from 16 MiB to 1 MiB, HPACK dynamic-table size updates rejected above 64 KiB (Chrome's advertised max). Response bodies capped at 64 MiB.
- **Cookie tossing** : `Domain=` attribute now validated per RFC 6265 §5.3.6: accepted only when it equals the request host or is a parent suffix. Previously any origin could pin cookies on any victim domain.
- **Expired cookie replay** : `header_for` and `snapshot_for` now filter expired cookies; `purge_expired()` runs after every store. Previously expired cookies were replayed indefinitely.
- **CRLF request splitting** : h2 header values with CR/LF/NUL are now rejected at decode time (RFC 9113 §8.2.2). The cookie jar rejects control characters at store time. Outgoing headers are validated in both `fetch_once_via` and `h1::get` before any wire write. Previously a crafted h2 `set-cookie` with embedded CRLF could inject arbitrary headers into later h1 requests.

### Fixed

- h1 response bodies now capped (content-length, chunked, read-to-close) : a lying Content-Length or an endless chunked stream previously caused unbounded allocation. Chunk-size arithmetic overflow also capped.
- `ghost-state.json` and BYOK key tmp files now created with 0600 permissions before content is written. Previously the tmp file was 0644 until the atomic rename, leaving harvested cookies and API keys world-readable on crash.
- IPv4-mapped IPv6 addresses (`::ffff:127.0.0.1`) now detected as their v4 self in the SSRF guard. Previously they bypassed all v6 rules.
- IPv6 literals in brackets (`[::1]`) now correctly parsed by the SSRF guard. Previously brackets prevented the IP parser from running.
- Cookie path-match now follows RFC 6265 §5.1.4: a `/foo` cookie no longer matches `/foobar`.

### Changed

- npm installer uses `execFileSync` instead of `execSync` (no shell, no string interpolation), caps redirects at 5 hops, and refuses http:// downgrade redirects.
- 404 tests (was 401).
- Added more bugs to fix later.

## [1.1.1] - 2026-08-15

Hybrid semantic focus filter + tool definition updates.

### Added

- Hybrid BM25 + cross-encoder semantic focus filter for `web_fetch`. The `focus` parameter now uses keyword matching (BM25) as the base, then if the cross-encoder model is already cached (from search reranking), runs a second pass and adds semantically relevant blocks that BM25 missed. Catches blocks where the query uses different vocabulary than the page (e.g. query "how gradients flow through layers" matches "backpropagation" and "chain rule"). No model download is triggered during fetch : only uses the model if already cached.
- `cross_encoder_scores` and `is_model_cached` exposed from the rerank module for reuse by the focus filter.

### Changed

- `focus` parameter description strengthened to drive agent adoption: explains the 50-80% token reduction, hybrid matching, concrete example, and ends with a directive to always set focus when you know what you're looking for.
- `web_fetch` tool description updated with a prominent "Token efficiency : use focus" section.
- `web_crawl` `focus` (topic) param and description updated similarly.
- 401 tests (was 395).

## [1.1.0] - 2026-08-15

Stability, storage, and cross-platform fixes.

### Added

- `donsetch version` update check: fetches releases.atom feed and shows whether up to date.
- `DONSEEK_NO_DISK_STATE` env var: disable disk persistence for self-improving fetch.
- `donsetch doctor` now shows per-component cache breakdown.

### Fixed

- Reddit URLs no longer escalate to ghost browser (old.reddit.com is SSR). Prevents ghost-state poisoning.
- Stale Xvfb socket detection: verifies actual connectivity instead of file existence.
- Windows freeze/thaw now suspends the entire Chrome process tree via Job Object enumeration.
- Atom feed version parsing uses `<id>` tag instead of `<title>` (release titles can contain extra text).
- Disk storage: only clearance cookies persisted (tracking cookies filtered out). Render cache capped at 20 entries / 200KB max. Chrome disk cache disabled. One-time migration on load.

### Changed

- Self-improving fetch marked as experimental in README.
- Dependencies: sha2 0.11, brotli 8, tokio-tungstenite 0.30, GitHub Actions v7.
- 395 tests.

## [1.0.0] - 2026-08-15

First stable release. Feature-complete MCP server + CLI for web fetch, search, and crawl.

### Added

- **CLI**: full command-line interface : `fetch`, `search`, `crawl` with same engine as MCP.
  - `--json` for machine-readable output, `-q` for quiet mode, `--tier` for manual escalation control.
  - `keys` subcommand: manage BYOK search provider keys (`add`, `remove`, `list`, `default`, `reset`).
  - `doctor`: 9-check health diagnostics with auto-fix.
  - `update`: self-update from GitHub Releases (no API rate limits).
  - `rollback`: revert to previous version.
  - `version`: version + build info.
  - `tools`: print tool schemas as JSON (same as MCP `tools/list`).

- **BYOK search providers**: external search providers (TinyFish, Tavily, Serper, Exa) bypass the local engine entirely. Key stacking, rotation, rate-limit cooldown (60s auto-recovery), credit-depletion detection, local fallback. Config: `~/.cache/donsetch/byok-keys.json`.

- **Query-entity coverage penalty**: anchor entities (hyphenated compounds like "B-tree") and specifiers (version numbers, years) checked against results. Wrong entity = 0.3× score penalty. Fixes BM25 splitting "B-tree" → "b" + "tree" where "binary tree" matches. Universal : no-op for queries without entities.

- **Crawl v2**: transient retry (max 2), canonical URL resolution, pagination (`<link rel="next">`), RSS/Atom feed discovery, `<base href>` resolution, binary content-type guard, referer + sec-fetch-site chaining, parent metadata, score-sorted output, sitemap `<priority>` + `<lastmod>`, ghost escalation (capped 3/crawl). Seed URL always in scope.

- **Xvfb socket-file polling**: replaced `xdpyinfo` dependency with `/tmp/.X11-unix/X99` socket polling for Xvfb readiness. Fixes ghost browser launch failure on systems without `xorg-xdpyinfo`.

- **npm package**: `npm install -g donsetch` downloads platform-correct binary from GitHub Releases at install time (SHA256-verified).

- **Release workflow**: tag-triggered, 3-platform build (Linux x86_64, macOS arm64, Windows x86_64), binary verification, packaging (tar.gz + SHA256), GitHub release.

### Changed

- README rewritten for v1.0.0: removed BETA warnings, added two-usage-modes section (MCP + CLI), updated test counts, cleaned stale info.
- Rust edition 2024 (let-chains support).
- Test count: 388 (was 249 at 0.5.0).

### Fixed

- TinyFish BYOK adapter: GET (not POST), root path `/` (not `/search`), query params (not JSON body). Old endpoint returned 404 (Next.js catch-all), misclassified as rate-limited.
- Crawl seed scope: `--include`/`--exclude` apply to discovered links only, not the seed entry point.
- Flaky PDF test under parallel execution: non-PDF body + PDF content-type instead of fake `%PDF-1.4` body (avoids PDFium race).
- Xvfb readiness check: `xdpyinfo` dependency removed, socket-file polling added.

## [0.5.0] - 2026-08-07

Initial public beta. Feature-complete MCP server for web fetch, search, and crawl.

### Added

- **Fetch** (`fetch`): two-tier stealth HTTP fetch with auto-escalation to headless browser.
  - Custom BoringSSL TLS stack (real Chrome ClientHello, `mlkem` post-quantum key exchange).
  - Own HTTP/1.1 + HTTP/2 transport (HPACK, flow control, connection pooling). No `reqwest`, no `hyper`.
  - Self-improving fetch loop: persistent domain intelligence, adaptive cookie lifetimes, warm-start after solve.
  - Bot wall detection: Cloudflare, DataDome, PerimeterX, Akamai, generic interstitials.
  - DonSift extraction engine: block model, BM25 focus, heading breadcrumbs, token-war policies.
  - `toc` / `section` / `focus` / `selector` / `offset` / `links` / `media` params.
  - PDF detection and parsing (PDFium FFI, OCR, tables, forms).
  - Non-HTML passthrough (JSON, XML, text).
  - Content classification: Article / Listing / Forum / Docs / Table / Page.

- **Search** (`search`): keyless multi-engine web search.
  - 10+ backends in parallel: Brave, Bing, DuckDuckGo, Mojeek + keyless verticals (GitHub, Wikipedia, HN, Scholar, arXiv, StackExchange, MDN, Google News).
  - Cross-engine consensus ranking (weighted RRF + BM25 + domain priors + diversity cap).
  - Semantic reranking: local ONNX cross-encoder (`ms-marco-MiniLM-L-6-v2`, 23MB, Apache-2.0). 60/40 blend with RRF+BM25+consensus. Graceful no-op if model unavailable.
  - Intent detection: auto / web / code / paper / news / entity. Routes to appropriate verticals.
  - Adaptive egress governor: fan-out width shrinks under stress, engine trust EWMA, chronic-failure quarantine (3 strikes, 10-min bench), single-flight deduplication.
  - Persistent disk cache with intent + recency-aware TTL.
  - Honest reporting: `weak` flag, per-engine status, never a fake "no results".

- **Crawl** (`crawl`): best-first same-domain crawl.
  - Three modes: `full` (sitemap map + content), `map` (URL inventory only), `content` (BFS from seed).
  - Focus-ranked frontier: BM25 relevance scoring, crawl only matching pages.
  - Adaptive pacing: Governor with per-(host, lane) backoff. Success → steady, 429/503 → exponential, error → cooldown.
  - Resume tokens: continue stopped crawls across calls. Disk-backed, 30-min TTL.
  - Near-dup detection: title + content hash signature.
  - Path scoping: `include_paths` / `exclude_paths`, `same_host`, `respect_robots`.
  - Honest stop reasons: FrontierEmpty, MaxPages, CharBudget, DepthLimit, Deadline, ThrottledOut.

- **PDF engine** (DonSheet): custom PDFium FFI, three-engine fusion.
  - PDFium text extraction + pixel-truth OCR (PP-OCR via ONNX Runtime) + form field extraction.
  - OCR arbitration cascade: English → Chinese → Devanagari.
  - Tables as markdown, multi-column reading order, orientation canonicalization, BiDi text.
  - Forms as data: AcroForm field names + values as structured table.
  - Honest flags: encrypted, scanned, vertical, corrupt.
  - 40-doc battle corpus tested, 120/120 fuzz clean.

- **MCP daemon**: stdio server, JSON-RPC 2.0, MCP protocol 2024-11-05+.
  - 3 tools, ~1.8K tokens at `tools/list`.
  - Dense, LLM-optimized tool definitions with full response format documentation.

- **CI**: 3-platform matrix (Linux, macOS, Windows), clippy (`-Dwarnings`), fmt check.
- **License**: AGPL v3.

### Known limitations

- Interactive captchas (hCaptcha, reCAPTCHA, Turnstile checkbox) are not solved : no solving service by design.
- ML-DSA post-quantum signatures not yet supported (BoringSSL 5.1.0 lacks them).
- `outerWidth/Height` in headless: protocol-level override only.
- Windows/macOS PDF subsystem compiled but CI verification pending.
