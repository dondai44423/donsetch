# Tool guide

Use the same four tools over MCP or the CLI. [Back to the README](../README.md).

Run `donsetch tools` for live MCP JSON schemas or `donsetch <command> --help` for CLI flags; [src/spec.rs](../src/spec.rs) generates both.

## Fetch

Fetch rejects URLs containing credentials before connecting. HTTP Basic Auth is unsupported even with `tier2="force"`. Use a separate authenticated browser such as Bladebro for protected sites. Keep credentials out of prompts, shell history and shared logs.

Fetch rejects the old `tier` argument. Omit it for automatic browser fallback. Only crawl accepts `mode`. For truncated reads, follow `next_action` to resume at `next_offset` or request a smaller view.

```bash
donsetch fetch https://example.com
donsetch fetch https://docs.python.org/3/library/asyncio-task.html --focus "cancel a task"
donsetch fetch https://doc.rust-lang.org/book/ --toc
donsetch fetch https://doc.rust-lang.org/book/ --section s3
donsetch fetch https://example.com/pricing --must-contain "free tier" --must-contain '/\$\d+/'
```

Returns clean Markdown (or a requested slice) across HTML, PDFs, feeds, JSON, plain text, and site adapters (Reddit, GitHub, Stack Exchange, YouTube, Wikipedia, docs, package registries — marked `via=adapter:…`).

`must_contain` and `focus` include visible article notes, warnings, forum posts and thread titles. A cookie panel alone cannot confirm page content, even with `tier2="force"`. Check `content_ok` before interpreting a missing phrase.

| MCP argument | CLI flag | Behavior |
|---|---|---|
| `url` | Positional URL(s) | 1 to 12 URLs; batch calls apply the same view to each URL |
| `must_contain` | `--must-contain` (repeatable) | Up to 8 phrases or `/regex/imsx` patterns; normalizes case, spacing, quotes, emphasis, and numeric amounts (`$1.5bn` matches `US$1,500 million`). Verdicts: `match`, `partial`, `no_match`, `unverified` |
| `focus` | `--focus` | Lexical ranking over paragraphs, lists, table rows (with headers), and code; falls back to outline on miss |
| `toc` | `--toc` | Heading tree with `sN` IDs and section sizes |
| `section` | `--section` | Read one `sN` ID or heading title (including subsections); combinable with `must_contain` or `focus` |
| `max_chars` | `--max-chars` | Output cap: default 16,000 single URL / 48,000 batch total |
| `offset` | `--offset` | Resume from returned `next_offset` (character offset in rendered Markdown; keep the same view) |
| `links` | `--links` / `--links=handles` | `urls` (`true`) keeps full URLs. `handles` returns session-local `L-` handles. `false` (default) keeps anchor text only. MCP also accepts `"true"` and `"false"`. |
| `since_last` | `--since-last` | Compare heading names, levels, order and section text against the last read. Without a full saved baseline, a changed page comes back in place of a diff. |
| `image_text` | `--image-text` | OCR up to 4 content images (`ocr` build required) |
| `transcript` | `--transcript` / `--transcript=<lang>` | YouTube videos: fetch and append timestamped transcript (`true` for default/English, or BCP-47 code like `es`); off by default to save tokens, searchable by `focus`, `must_contain`, and `section` |
| `tier2` | `--tier2` | Per-call browser render control: `auto` (default, escalate only on wall/shell), `force` (render directly in the owned browser), or `off` (stay strictly local HTTP/V8) |
| `replay_contract` | `--replay-contract` | Saved API request that may be replayed instead of loading the page: `auto` (default), or `off` (load the page; use when a result with `transport: "replay"` looks wrong or incomplete). See "Replayed answers" below |
| `lang` | `--lang` | BCP-47 locale (e.g. `en-US`, `de-DE`) for `Accept-Language` and browser emulation. Overrides `[persona] locale` for this call. A change of locale restarts the lane. Rendered snapshots are separate for each locale. |
| `deadline_ms` | `--deadline-ms` | Hard call budget: 500–600,000 ms (per URL in batches) |

- **Robots policy:** `web_fetch` is direct single-URL retrieval and does not fetch or enforce `robots.txt` (unlike `web_crawl`, which enforces `robots.txt` by default via `respect_robots: true`); configure `[rules.url]` for operator-level URL allow/deny policy.

- **Mutually exclusive views:** `must_contain`, `focus`, `toc`, and `since_last` cannot combine with one another (`section` narrows `must_contain`, `focus`, or full reads; `offset` paginates full/section reads).
- **PDFs** are detected by content type or the `%PDF-` header. PDFium recovers text, tables and forms. Optional OCR reads scans and damaged text layers. Set [size, page and OCR limits](setup.md#configuration) in `donsetch settings fetch`.
- **Words split across PDF lines** can rejoin in paragraphs and wrapped list items. For example, `defer-` followed by `ence` becomes `deference` if the document also prints the whole word and has no competing hyphenated spelling. The reader checks that the pieces are adjacent in the PDF text stream. Ambiguous pairs such as `re-sign` and `resign` can still be misread when only one spelling appears elsewhere.
- **PDF columns** read in the order the file writes them when two columns of prose share at least ten lines and most lines fill their column. Numeric IDs stay paired across rows. In tables with a complete grid, drawn borders can keep several lines of text in one cell.
- **Vertical text** can read top to bottom, right column first, when most of the page uses upright Chinese or Japanese characters stacked in that order. Mixed orientations can still read out of order.
- **PDF phrase checks** search the extracted body. The source URL, document metadata and reader notices cannot supply a match. Full reads still show the notices.
- **PDF lists** keep printed markers such as `2. text` and `- (b) text`. Checkboxes and radio buttons show the option, field name and selection state when available.
- **HTML lists** honor `start`, `reversed`, `type` and item `value`. Nested lists count independently.
- **Phrase checks** keep small rates such as `$0.00000012` distinct from zero. A missing phrase on a partial read remains `unverified`, including through an optional provider.
- **Partial HTML reads** retain the extracted text. Before pagination, a short read missing substantial embedded text from the same article or product gets `content_complete: false` and a `partial_reason`. Retry with `tier2="force"`.
- **Change reports** use complete saved text up to 64 KiB per page. Larger pages keep a fingerprint for detecting unchanged reads.
- **Partial PDFs** report readable pages in `items_found` and the document total in `items_total`. The reader skips pages over 1,048,576 characters and continues with later pages. Skipped pages, the page cap, load failures and scans without recovered text all make a missing phrase `unverified`.
- **Failed PDFs** return `ok: false` for that URL. A file above the size limit returns `content.oversize`. Encrypted, corrupt or mislabeled PDFs return `content.extract`. Check `next_action` before retrying.
- **Direct raster images:** PNG, JPEG, WebP, and GIF URLs up to 8 MiB (verified by magic bytes) return a native MCP `image` content block plus dimensions (`read_status: "image"`); on the CLI, pass `--out photo.png` to write the image bytes directly to disk. Text views (`focus`, `toc`, `section`, `must_contain`) still fail honestly on raw images.
- **Replayed answers:** when the content of an app page is returned by an API request, that request is saved (a *replay contract*), and later reads of the URL replay it without running the page, and usually without requesting its HTML. The reply then has `transport: "replay"` and `replay_contract: "used"`, starts with a note that the page was not loaded (left out when `offset` is above 0), and omits `content_complete`; the CLI status line contains `fetch: replay`.
  - For a list, its heading is the title of the page the request was saved from, or the host name if the request was saved by an earlier version or is shared by several URLs. A single record takes its title from the JSON, an HTML fragment from its own `h1` or `h2`, or else from the host name.
  - A `must_contain` term that is not in the replayed data gives the verdict `unverified`, never `no_match`, because the page was not loaded. `focus` and `must_contain` list missing words as "not in the replayed data".
  - If the replayed data is refused as content, the failure carries the same two fields, and its `next_action` names `replay_contract="off"`. If the read was redirected to a sign-in address, `next_action` is the one for a login wall. If tier 2 then rendered the page and found a wall on it, the failure describes that wall and has neither field.
  - `since_last` and `changed` in `web_fetch` compare a replay only with earlier replays of the URL, and a loaded page only with earlier loads of it. A page recorded by `web_crawl` counts as a loaded page even if the crawl replayed a saved request. `web_crawl` does not mark replayed pages; their heading is the page's title or the host name, as above.
- **`replay_contract: "off"`:** the page is loaded by the local engine or tier 2, or taken from a local cache. If it was read as content, every request saved for the URL (and for the URL it redirected to) is removed, except one saved by this read. Whether a saved request was good is not checked: a good one is removed too, including one shared by several URLs (`/tool/*`), and later reads load those pages until a read saves the request again. `replay_contract` in the reply is the outcome:
  - `saved`: this read saved a request for the URL, also when it is the same one again;
  - `dropped`: the saved request was removed, and this read saved none;
  - `kept`: the page was not read (an error, a wall, an empty shell), so the saved request stays;
  - `none`: no request was saved for the URL before or after.

  A reply to a call that reached `deadline_ms` or was cancelled has no outcome, and nothing is removed.

  **Limits:**
  - While the request for the page's own content still fails, the same read can save the request for a menu again. Repeat `off` when the page shows its content again.
  - If tier 2 renders the page on an MCP server, a request can also be saved after the reply is returned.
  - Saved requests of one host are stored together. Any other read of the host that runs at the same time, in the same batch or not, can restore a request that `off` removed, or remove one that it saved. Send these reads one after another.
  - A running MCP server can write back a request that a separate CLI call removed. Call `web_fetch` with `off` on that server instead.
  - A request that another call or process saves for the URL during the read is reported as `saved` too.

  To clear saved requests without loading a page, use `donsetch browser reset <host> --contracts` or `donsetch settings browser`.
- **Two transports, one contract:** the local engine answers by default. When it can only read a wall or an empty shell, tier 2 renders that one page in an owned Bladebro browser and judges the DOM exactly like a served document — a rendered challenge page is still a wall, and a rendered short page is content. `meta.transport` is how the content was obtained (`local`, `replay` for a saved API request sent without loading the page, `browser:laneN`, `browser:cache`), `meta.rendered`/`meta.rendered_age_ms` mark a rendered snapshot and its age, and `_meta` carries every escalation step (`tier2 skip|first|render|judge|harvest`). What a render proves is kept only where a local read proves it again — the browser's cookie jar (proven by a request that comes back as anything but a challenge) and the page's own request contract (proven by the replay that, on every use, re-checks its shape and that it is not a menu with the page itself among its entries); `donsetch browser status` shows each host's rung and how often it held, and `donsetch browser harvest off` (`[browser] harvest = "off"`) disables that capture for fastest single-page renders at the cost of repeating browser renders on sibling pages. `donsetch browser off` (or `[browser] tier = "off"`) keeps the local engine as the whole system; releases bundle Bladebro. For source installs, see [browser setup](setup.md#browser-for-screenshots).

## Search

Use `site:example.org/docs/` to search the section root and its descendants. It excludes `/docs-old`. A bare domain includes subdomains. An explicit `www.` stays in the host filter. Place operators outside quotes. In `"using site:docs.rs" site:example.org`, only `example.org` restricts the search.

Quoted identifiers retain punctuation, so `"operator<<"` and `"operator>>"` are distinct searches. Exclusions match whole words. Results keep the publisher’s encoded query fields when removing search redirects.

Search accepts neither `tier` nor `tier2`. Send related queries together with `query_variants` and pass the selected search handles to `web_fetch` in the same MCP session. In shell scripts use URLs and `--json` so a line limit such as `head` cannot cut off the result or its metadata.

```bash
donsetch search "rust async cancellation" --intent code --max-results 5
donsetch search "site:postgresql.org vacuum analyze"
donsetch search "attention is all you need" --intent paper --read 1
donsetch search "armored core nine-ball" --intent image --sheet --out refs.png
donsetch search "中華人民共和国 人口" --lang ja
```

| MCP argument | CLI flag | Behavior |
|---|---|---|
| `intent` | `--intent` | `auto` (default), `web`, `code`, `paper`, `news`, `entity`, `image` (explicit-only: Bing Images + DuckDuckGo Images + Wikimedia Commons, fused by cross-source consensus and quality) |
| `contact_sheet` | `--sheet` | With `intent="image"`, fetches top thumbnails (per-hop SSRF-guarded, streaming-capped) and returns an inline rank-badged 3-column contact-sheet PNG (or saves via `--out PATH` on the CLI) |
| `lang` | `--lang` | Explicit BCP-47 tag (`uk`, `ne`, `pt-BR`); only a region subtag sets a country market, and explicit `lang` uses local sources even when a paid provider is default unless SearXNG is configured (recorded as `byok: skipped: explicit lang` in `sources` on both success and failure receipts) |
| `max_results` | `--max-results` | Default 7, max 12 |
| `read` | `--read` | Fetch and extract up to 3 top pages inside the deadline (`page:` snippets) |
| `query_variants` | `--query-variant` | Up to 2 caller-written alternatives, returning a distinct set per variant |
| `deadline_ms` | `--deadline-ms` | Hard budget: 500–600,000 ms (for slow/proxied networks, raise `[search] timeout_ms` / `DONSETCH_SEARCH__TIMEOUT_MS` 1,000–120,000 ms, enable `[search] sequential = true` / `DONSETCH_SEARCH__SEQUENTIAL=true` or lower `[search] wave_size` / `DONSETCH_SEARCH__WAVE_SIZE` 1–8, or run `donsetch settings preset slow-network`) |

Supports `site:`, `filetype:`, `intitle:`, `"…"`, `-term`, exact identifiers, and versions. Script never implies language: without `lang`, Latin queries default to English (`en`, no country) and non-Latin queries send no language/country.

- **Answer metadata:** `confidence` (`high` | `medium` | `low` — retrieval agreement/coverage, not fact verification), `degraded`, `requested_results` / `returned_results` / `underfilled`, `source_type`, and `cache_age_ms` (only `high`-confidence local results are cached as a set). Local search counts the age of reused source results toward the time limit for the combined answer. For news, that limit is two minutes.
- **Diagnostics:** `donsetch search --sources`, `donsetch search doctor`, `donsetch search --explain "query" [--lang TAG]`.
- **Parallel MCP (keyless, enabled by default):** searches without an explicit `lang` include Parallel's anonymous MCP endpoint (`https://mcp.parallel.ai/mcp`) alongside the other keyless search engines using a reusable per-route session, DonSeTch's versioned `User-Agent`, and automatic ledger backoff on rate limits. Set `[search] parallel_mcp = false` (`DONSETCH_SEARCH__PARALLEL_MCP=false`) or deny `mcp.parallel.ai` in `[rules.url]` to disable it.
- **Keenable (keyless, enabled by default):** searches without an explicit `lang` include Keenable's public search endpoint (`https://api.keenable.ai/v1/search/public`) alongside the other keyless search engines with a single stateless POST, no key or cookies, `X-Keenable-Title: DonSeTch`, proactive low-quota cooling, and automatic ledger backoff on rate limits (keyless tier: 1,000 requests/hour per IP). Set `[search] keenable = false` (`DONSETCH_SEARCH__KEENABLE=false`) or deny `api.keenable.ai` in `[rules.url]` to disable it.
- **Exa MCP (keyless, enabled by default):** searches without an explicit `lang` include Exa's public Streamable HTTP MCP endpoint (`https://mcp.exa.ai/mcp`) via a single stateless `web_search_exa` call with no key, cookie, or session handshake, and automatic ledger backoff on rate limits. Set `[search] exa_mcp = false` (`DONSETCH_SEARCH__EXA_MCP=false`) or deny `mcp.exa.ai` in `[rules.url]` to disable it. Healthy Tier-1 engines (`google-cse`, `keenable`, `exa-mcp`, `parallel-mcp`) rotate their 3-engine active wave across queries with automatic reserve failover to cut per-engine rate-limit pressure.

### Optional search providers

| Provider | Key name | Provider | Key name |
|---|---|---|---|
| Tavily | `tavily` | Brave Search API | `bravesearch` |
| Exa | `exa` | TinyFish | `tinyfish` |
| Serper.dev | `serper` | Parallel | `parallel` |
| SerpApi | `serpapi` | Bright Data SERP | `bd` / `brightdata` |
| SerpBase | `serpbase` | | |

Manage keys with `donsetch keys add <provider> <key>` (stackable per provider), `keys default local|<provider>`, `keys list`, `keys reset <provider>`, and `keys export|import`, then restart MCP. Paid providers run their own native filters and fall back down the chain (then local) on errors or exhausted credits; Bright Data's fetch-only `unlocker` zone is configured separately ([brightdata.md](brightdata.md)).

### Self-hosted SearXNG / Degoog

Point DonSeTch directly at an existing SearXNG or Degoog instance over HTTP without writing or spawning a plugin executable:

```toml
[search]
searxng_url = "http://searxng:8080" # or https://search.example.com (also DONSETCH_SEARCH__SEARXNG_URL)
```

- Make sure `json` is enabled under `search.formats` in your SearXNG `settings.yml` (`formats: [html, json]`).
- DonSeTch appends `/search` automatically when omitted, preserves any base subpath, HTTP Basic Auth credentials, and operator query parameters (such as `?engines=google,duckduckgo&safesearch=0`), honors `[tls]` roots, `[proxy]`, `[rules.url]`, and `[search] timeout_ms`, and passes explicit `lang` (`&language=`), `intent: "news"` (`categories=news`, with automatic fallback if empty), and `intent: "image"` (`categories=images`).
- Use `donsetch keys default searxng` to route searches to your instance first (falling back to keyless on errors), or leave `local` as default to use SearXNG as a fallback. `donsetch doctor --deep` probes the endpoint live.

### Search plugins

Register any executable as a search provider (`donsetch keys add plugin searxng --cmd 'python3 /path/adapter.py' --test`). DonSeTch spawns it directly without a shell (default 30 s `--timeout`, 8 MiB stdout cap), pipes one JSON request to `stdin`, and reads one JSON response from `stdout`:

```json
{"format":1,"query":"rust async","max_results":8,"intent":"web","deadline_ms":30000}
{"format":1,"results":[{"title":"Example","url":"https://example.com","snippet":"Source text","score":0.9}]}
{"format":1,"error":"Rate limit reached","retryable":true,"error_kind":"rate_limited"}
```

Optional `error_kind` values: `invalid_key`, `credit_depleted` (parked until re-registered), `rate_limited` (60 s rest), `server_error`, `network_error`.

## Crawl

```bash
donsetch crawl https://docs.python.org/3/ --mode map --topic asyncio
donsetch crawl plan https://docs.python.org/3/ --topic asyncio --max-pages 10
donsetch crawl explain https://docs.python.org/3/ --topic asyncio --max-pages 10
donsetch crawl https://docs.python.org/3/ --topic asyncio --max-pages 10 --deadline 60
donsetch crawl get p1 --job j0123456789abcdef --section s2
donsetch crawl resume j0123456789abcdef
donsetch crawl diff https://docs.python.org/3/ --refresh
donsetch crawl sites
donsetch crawl forget docs.python.org
```

| Mode / CLI verb | Work |
|---|---|
| `full` (default) / `run` | Plan over the site model, start serially and allow bounded parallel reads on healthy hosts without a crawl delay, persist job `<id>`, and return the evidence digest + `pN` handles |
| `map` | Build/read the site model (`llms.txt`, sitemaps, feeds, seed/hub links): site kind, sections, families, URL counts, freshness — zero content-page fetches |
| `plan` / `explain` | Preview planned pages (topics → breadth → family members + reserves) with per-row reasons and cost; `explain` (`explain=true`) adds the scored candidate table |
| `get` | Read stored page `pN` from a job (`--job <id>`, defaults to newest) with zero network I/O; supports `--section` and `--offset` |
| `diff` / `--since-last` | Compare against the host dossier (`--refresh` forces live revalidation), fetch only new/changed pages, and list removed URLs |
| `resume` | Continue unfinished work with `crawl resume <id>` or MCP `mode="run"` and `resume="<id>"`. Completed and walled jobs return saved results without network requests. |
| `sites` / `forget` | List cached host dossiers or delete one host's dossier (`fetch` cache untouched) |

Pages with the same introduction keep distinct `pN` handles when the rest differs. A redirect keeps the original plan’s topic and the final URL. The same handle identifies the saved page and its dataset row.

MCP `focus` (CLI `--topic`) scores URLs and site link/title labels lexically (no embeddings or query rewriting). Every named term in `focus` is planned before breadth; receipts report `n/m topics answered` and name missing terms, falling back to breadth when nothing matches.

| Option | Default / range | Scope |
|---|---|---|
| `max_pages` | 10 / 1–200 | Pages planned (`plan`) and fetched (`full`/`run`) |
| `map_limit` | 120 / 1–50,000 | Flat URL list cap in `map` (model still summarizes full inventory up to 100k URLs / 32 sitemaps) |
| `max_depth` | 2 (`0` = seed only) | Discovery depth |
| `max_total_chars` (`--max-chars`) | 60,000 / 1–500,000 | Total Markdown across saved pages. Increase this limit on resume to read pending URLs. Use fetch to read beyond a page already cut short. |
| `per_page_max` | 8,000 / 1–40,000 | Per-page Markdown cap (`next_offset` marks truncated pages) |
| `deadline_s` (`--deadline`) | 120 / 1–600 s | Wall-clock budget |
| `include_paths` / `exclude_paths` | Auto-scoped to seed section | Path globs (`--include` / `--exclude`) |
| `dataset` (`--dataset`) | `false` | Emit JSONL rows under schema `donsetch.crawl.page` v3 (`handle`, `headings`, `card`, full `markdown`) |

- **Politeness, egress, tier 2 & storage:** honors `robots.txt` by default, shares cross-process host pacing, and starts outside the [proxy pool](proxies.md) before spreading across it. A configured forward proxy still applies. On a direct lane, a classified bot wall (`challenge`/`blocked`, never `auth`/`paywall`) gets at most one capped tier-2 Bladebro escalation per host to render and harvest proven state for tier-1 follow-ups; if the browser also hits a wall or a later page still walls, the host circuit breaker halts immediately (`walled` with class/vendor/status) — never rendering page by page. Cleanup keeps the newest 50 jobs for up to 7 days, independently of the legacy `fetch.resume_ttl_secs` setting. Dossiers keep 256 hosts / 20k inventory URLs / 4,096 LRU page memories.
- **Stop reasons:** `map` finishes with `InventoryComplete`, `InventoryLimit`, `FrontierEmpty`, or `Deadline`; `plan` reports `covered`, `budget` (`MaxPages`), or `empty`; `run`/`full` reports `covered`, `budget`, `empty`, `deadline`, `walled`, `cancelled`, or `throttled`.

## Screenshot

```bash
donsetch screenshot https://example.com --out page.png
donsetch screenshot https://example.com --full-page --wait-ms 1500
```

Launches an [installed Chromium-family browser](setup.md#browser-for-screenshots) with an isolated throwaway profile — or attaches an isolated incognito target on an external CDP browser via `browser.cdp_url` (`DONSETCH_BROWSER__CDP_URL`) sharing DonSeTch’s loopback network (default settle `600 ms`, `wait_ms` up to `5,000 ms`, default deadline `60 s`), checking document requests against SSRF and local rules. MCP returns the inline PNG block plus server-local path.

## Result contract

MCP returns `[meta] {JSON}` then Markdown by default. CLI `--json` prints the full envelope and `-q` silences stderr stats. Classified failures return `ok: false`. Protocol errors remain JSON-RPC errors. Parameter errors list accepted names, choices, types or size limits.

| Field | Meaning |
|---|---|
| `ok`, `content_ok`, `content_complete` | Verify before treating text as complete target content; a successful replay has no `content_complete` |
| `transport`, `replay_contract` | `replay` / `used` when a saved API request was replayed instead of loading the page. After `replay_contract: "off"`, `replay_contract` is `saved`, `dropped`, `kept` or `none`, also on a failed read (there the CLI shows it only with `--json`), but not when the call reached its deadline or was cancelled |
| `read_status` | `content`, `partial`, `probe`, `focus`, `section`, `outline`, `unchanged`, `thin`, or failure status |
| `next_offset`, `next_page`, `job` / `resume` | Continuation handles |
| `code`, `errorKind`, `next_action` | Stable error code (`wall.auth`, `wall.challenge`, `policy.denied.<reason>`, `guard.ssrf`, `deadline.hit`, `network.dns`), retry class (`permanent`, `transient`, `walled`), and recommended next step |

### Client bridge normalization

```js
const text = typeof result === "string"
  ? result
  : result.content.filter(b => b.type === "text").map(b => b.text).join("\n\n");
const nl = text.indexOf("\n");
if (!text.startsWith("[meta] ") || nl < 0) throw new Error("Missing [meta] line");
const state = JSON.parse(text.slice(7, nl));
const markdown = text.slice(nl + 1).trimStart();
```

Set `[mcp] text_only = false` (`DONSETCH_MCP__TEXT_ONLY=false`) to emit split `structuredContent` for clients that read it natively.
