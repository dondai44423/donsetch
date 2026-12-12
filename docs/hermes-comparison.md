# DonSeTch vs. Hermes Agent Built-in Web Tools

A sequential, head-to-head comparison from 12 December 2026 between Hermes Agent's built-in web tools (`web_search` / `web_extract`) and DonSeTch's native Hermes plugin (`donsetch_search` / `donsetch_fetch`), tested one-by-one across **3 real-world search queries** and **10 real-world fetch targets** (Reddit, StackOverflow, GitHub Discussions, Reuters, FastAPI docs, Python docs, Medium, arXiv PDF, and Wikipedia). [Back to the README](../README.md#2-connect-your-agent).

**Verdict: DonSeTch scored 8.6 / 10 vs. 4.8 / 10 for Hermes Native, winning every category.** Replacing Hermes's default web research tools takes 1–2 minutes with zero API keys and gives materially better search relevance, anti-bot stealth, live freshness, structured forum/Q&A extraction, token efficiency, and agent comfort.

> [!TIP]
> **Switch Hermes in one command:**
> ```bash
> hermes plugins install dondai44423/donsetch/hermes-plugin
> # or via DonSeTch's interactive setup:
> donsetch setup connect hermes
> ```
> By default, the plugin cleanly replaces Hermes's built-in `web` toolset (`agent.disabled_toolsets: [web]`) so your agent sees only DonSeTch's four tools with zero overlap. Revert anytime with `/donsetch builtin-web on` or `donsetch setup remove hermes`.

---

## Scorecard (1–10)

| Category | Hermes Native | DonSeTch | Summary |
|---|---:|---:|---|
| **Stealth** *(anti-bot / Cloudflare / DataDome / Reddit)* | 4 / 10 | **9 / 10** | Native hit a Cloudflare wall on StackOverflow and fell back to a stale cache on Reuters. DonSeTch bypassed Cloudflare and DataDome and returned structured Reddit and GitHub reads cleanly. |
| **Reliability** *(accuracy, freshness, completeness, honest errors)* | 4 / 10 | **8 / 10** | Native served a silent 2-month-old cache on Reuters, returned `error: null` on a bot wall, dropped OP/replies on GitHub and Reddit, garbled code blocks, and surfaced SEO spam. DonSeTch lost 2 points for a FastAPI redirect stub marked `ok: true` and dropped italic math glyphs in PDFs. |
| **Efficiency** *(token economy & signal-to-noise)* | 4 / 10 | **9 / 10** | Native included nav/footer bloat and Wikipedia citation spam, dumping 50–135 KB blobs to disk that force extra `read_file` round-trips. DonSeTch strips links by default and supports `focus` / `toc` / `section` / `must_contain` to pull ~1 KB instead of 135 KB. |
| **Speed** | 7 / 10 | **8 / 10** | Native is fast on cached/static pages, though huge dumps trigger extra tool calls. DonSeTch is fast on HTTP/structured reads; Tier-2 browser escalation on DataDome sites takes a little longer, while warm `focus` / `section` follow-ups are near-instant. |
| **Agent Comfort** *(usability, structured output, workflows)* | 5 / 10 | **9 / 10** | Native has a simple 2-parameter surface, but messy output, broken code blocks, and file-dump follow-ups slow coding and research tasks. DonSeTch provides `[meta]` telemetry, `L`/`S` handles, structured forum trees, targeted views, and intact fenced code blocks. |
| **Overall Average** | **4.8 / 10** | **8.6 / 10** | **DonSeTch wins every category.** |

---

## 1. Search comparison (3 queries)

| Query | Hermes Native (`web_search`) | DonSeTch (`donsetch_search`) |
|---|---|---|
| `FastAPI lifespan events async context manager` | **0 official docs in top 5.** Returned `dev.to`, `blog.csdn.net` (Chinese), `logiclooptech.dev`, `juejin.cn` (Chinese), and `vizlearn.in`. Long snippets, but poor ranking and wrong-language results. | **Top 2 were official `fastapi.tiangolo.com` docs**, #3 GitHub Discussions, #4 Reddit `r/FastAPI`, #5 StackOverflow. Clean, relevant, compact. |
| `Python 3.13 free-threaded GIL benchmarks` | **#2 and #3 were AI-generated SEO spam** (`theeditorial.news`) with factually wrong dates (*"Python 3.13 shipped October 2025"*). | Returned PyCascades, official `docs.python.org/3.13`, Medium, and the official `discuss.python.org` thread with real req/s numbers. |
| `reddit local llama 70b quantization vram` | **0 Reddit links in top 5.** Position #1 was a Spanish blog (`promptquorum.com/es/...`), followed by 4 SEO blogs. | **4 of 5 results were real `r/LocalLLaMA` threads** with dates, upvotes, comment counts, and authors, backed by 3-index consensus (`exa-mcp`, `keenable`, `parallel-mcp`). |

**Search winner: DonSeTch by a landslide.** Hermes's native `web_search` returns longer snippets per result, but its ranking was polluted by SEO/AI-slop blogs and foreign-language pages, and it failed to return a single Reddit thread on an explicit Reddit query.

---

## 2. Fetch comparison (10 real-world URLs)

| # | Target | Hermes Native (`web_extract`) | DonSeTch (`donsetch_fetch`) |
|---:|---|---|---|
| 1 | **Reddit** — `r/LocalLLaMA` *(38-comment thread)* | Flattened all comments into one wall of text; stripped all authors, upvote scores, and reply nesting; silently dropped several nested replies. | Structured forum view with OP metadata, author/points/age per comment, full indentation tree, and an honest partial indicator (**37 of 38** comments served). Captured replies Native missed. |
| 2 | **Reddit** — `r/LocalLLaMA` *(17-comment thread)* | Same flattening with no authors or scores; dropped a key OP reply containing benchmark `t/s` numbers. | All **17 comments**, full nesting, `content_complete: true`. |
| 3 | **StackOverflow** — Question `#79234199` | **Failed.** Hit a Cloudflare *"Just a moment..."* bot wall and returned `error: null` with zero Q&A content. | **Succeeded.** Clean Question, Accepted Answer badge, Answer 2, authors, and intact multi-line Python code blocks. |
| 4 | **Reuters** — `/technology/artificial-intelligence/` *(DataDome-protected)* | Served a **stale 2-month-old cached snapshot** dated October 9, 2026 (tested on December 12, 2026). | Auto-escalated to Tier-2 browser rendering (`transport: browser:lane0`), bypassed DataDome, and returned **live December 11–12, 2026 headlines**. |
| 5 | **GitHub Discussions** — `fastapi/fastapi #9397` | Missed the OP entirely, missed all 5 nested replies, printed 7 *"Uh oh! Please reload"* error banners, and collapsed all Python code blocks into unreadable single-line strings. | Full OP, all 5 top-level comments + all 5 nested replies, clean fenced Python blocks with intact newlines/indentation, zero error banners. |
| 6 | **FastAPI Docs** — `fastapi.tiangolo.com/advanced/events/` | Loaded the page, but mashed MkDocs syntax-highlighted tabs into duplicated single-line gibberish inside code blocks. | **Failed on this URL.** Returned a 2-line `# Redirecting... You're being redirected to a new destination.` stub while falsely reporting `ok: true` and `content_ok: true`. *(Known defect noted below.)* |
| 7 | **Python Official Docs** — `docs.python.org/3.13/howto/free-threading-python.html` | Dropped the two bullet-list tracking URLs completely and mangled relative links. | Clean article, preserved both tracking URLs, included `next_page` pagination metadata, zero nav clutter. |
| 8 | **Medium** — FastAPI GIL vs No-GIL benchmarks | Returned the full article cleanly without nav/footer clutter, though multi-line Python code collapsed onto single lines. | Returned the article with metadata/date and fenced blocks, though Medium's `<pre>` HTML still collapsed code lines onto one line and left minor header/footer text. |
| 9 | **arXiv PDF** — `arxiv.org/pdf/2402.01776` *(26 pages)* | Dumped **52,459 chars** as one unformatted paragraph blob (no headings, no paragraph breaks), head+tail truncated to disk. Retained Unicode math symbols slightly better. | Preserved section headings, paragraph breaks, author/date metadata, and page count, with offset pagination. Dropped some italic math variables inside equations. |
| 10 | **Wikipedia** — *Python (programming language)* *(135 KB)* | Heavy inline citation-link noise, missed the Infobox table, truncated and dumped **135 KB** to disk. | Clean Infobox Markdown table, stripped citation clutter; a follow-up `focus="Typing and static type checking"` returned the exact section in **~1,200 chars** from warm cache. |

---

## Known DonSeTch weaknesses observed in this run

Keeping the warts visible matters as much as the wins:

1. **FastAPI redirect stub false positive (`fastapi.tiangolo.com/advanced/events/`):** DonSeTch returned a 2-line *"Redirecting..."* stub and marked it `ok: true` / `content_ok: true`. That is a real redirect/stub-detection bug.
2. **PDF italic math variables (`arxiv.org/pdf/2402.01776`):** DonSeTch preserved structure (headings, paragraphs, metadata, pagination) far better than Native's unformatted blob, but dropped some italic math variables inside equations where Native retained raw Unicode glyphs slightly better.
3. **Medium `<pre>` line collapse:** Both tools collapsed Medium's `<pre>` code lines onto a single line on the tested article, and DonSeTch left minor header/footer text.

---

## Straight verdict

DonSeTch outperformed Hermes Native (`web_search` / `web_extract`) across every tested dimension: search relevance, anti-bot stealth, live freshness, structured Reddit/GitHub/StackOverflow extraction, token efficiency, and agent ergonomics.

Hermes Native's only advantages in this session were zero-setup availability (two built-in tools already present in top-level context) and slightly better raw Unicode math glyph retention inside the tested PDF. Everywhere else, `web_search` was heavily degraded by SEO/AI-slop blogs and foreign-language mismatches, while `web_extract` silently returned stale caches, failed on Cloudflare with `error: null`, mangled code blocks, and flattened forum structure.

### Scope & conditions

- **Date:** 12 December 2026.
- **Method:** Sequential, one-by-one comparison from the same Hermes Agent session across 3 real-world queries and 10 real-world URLs, inspecting raw tool output directly.
- **Interpretation:** This is a hands-on field comparison rather than a large blinded benchmark; live websites, anti-bot rules, and search-engine rate limits change over time.
