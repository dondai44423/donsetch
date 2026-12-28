//! authority.rs: which hosts own the thing a query names, and how fresh a dated
//! item is.
//!
//! The registry answers one question: for a query that names a technology, which
//! official sites would carry its documentation? That is used for *retrieval*:
//! a bounded `site:` recall puts those pages in the candidate pool, where the
//! engines' own ordering then ranks them. It is deliberately not used for
//! *ranking*. This module used to multiply the score of any result on an
//! official host, plus a title-match and a paper-host boost; measured with the
//! sources' own results held fixed, those multipliers took hit@1 on a 40-query
//! gold set from 0.62 (no boost) to 0.42, at every strength from 0.2 up, and
//! never improved it. A host list cannot tell the right page of an official site
//! from the wrong one; the engine that indexed it can.
//!
//! The one ranking signal kept is freshness for dated news items, because a
//! publication date is data the source provided, not a guess about the page.

use super::intent::Intent;
use super::rank::Merged;

/// Query-aware official sources: (query tokens → official
/// domains). ALL tokens in an entry must appear in the query.
/// Single common-English tokens that name a tech only when
/// combined (next + js, spring + boot, go + concurrency) are
/// encoded as multi-token entries so they can't fire alone.
const OFFICIAL: &[(&[&str], &[&str])] = &[
    // Product names require context: "uplift" alone is ordinary prose.
    (&["uplift", "desk"], &["upliftdesk.com"]),
    (&["vari", "desk"], &["vari.com"]),
    // ── Languages & runtimes ──
    (
        &["rust"],
        &["rust-lang.org", "doc.rust-lang.org", "docs.rs", "crates.io"],
    ),
    (&["python"], &["docs.python.org", "pypi.org"]),
    (&["javascript"], &["developer.mozilla.org"]),
    (&["typescript"], &["typescriptlang.org"]),
    (&["nvm"], &["github.com/nvm-sh/nvm"]),
    (&["nodejs"], &["nodejs.org"]),
    (&["node", "js"], &["nodejs.org"]),
    (&["node", "javascript"], &["nodejs.org"]),
    (&["golang"], &["go.dev"]),
    (&["go", "goroutine"], &["go.dev"]),
    (&["go", "concurrency"], &["go.dev"]),
    (&["go", "channel"], &["go.dev"]),
    (&["java"], &["docs.oracle.com", "dev.java"]),
    (&["kotlin"], &["kotlinlang.org"]),
    (&["swift"], &["swift.org", "developer.apple.com"]),
    (&["ruby"], &["ruby-lang.org", "ruby-doc.org"]),
    (&["php"], &["php.net"]),
    (&["cpp"], &["cppreference.com"]),
    (
        &["dotnet"],
        &["learn.microsoft.com", "dotnet.microsoft.com"],
    ),
    (&["csharp"], &["learn.microsoft.com"]),
    (&["dotnet", "c#"], &["learn.microsoft.com"]),
    (&["dart"], &["dart.dev"]),
    (&["zig"], &["ziglang.org"]),
    (&["elixir"], &["elixir-lang.org"]),
    (&["haskell"], &["haskell.org"]),
    (&["scala"], &["scala-lang.org"]),
    (&["julia"], &["docs.julialang.org"]),
    (&["lua"], &["lua.org"]),
    // ── Frameworks & libraries ──
    (&["react"], &["react.dev"]),
    (&["react", "hooks"], &["react.dev"]),
    (&["vue"], &["vuejs.org"]),
    (&["angular"], &["angular.dev"]),
    (&["svelte"], &["svelte.dev"]),
    (&["nextjs"], &["nextjs.org"]),
    (&["next", "js"], &["nextjs.org"]),
    (&["nuxt"], &["nuxt.com"]),
    (&["django"], &["docs.djangoproject.com"]),
    (&["flask"], &["flask.palletsprojects.com"]),
    (&["fastapi"], &["fastapi.tiangolo.com"]),
    (&["rails"], &["guides.rubyonrails.org"]),
    (&["ruby", "on", "rails"], &["guides.rubyonrails.org"]),
    (&["spring", "boot"], &["spring.io"]),
    (&["spring", "framework"], &["spring.io"]),
    (&["spring", "java"], &["spring.io"]),
    (&["laravel"], &["laravel.com"]),
    (&["flutter"], &["flutter.dev", "api.flutter.dev"]),
    (&["react", "native"], &["reactnative.dev"]),
    (&["tailwind"], &["tailwindcss.com"]),
    (&["bootstrap"], &["getbootstrap.com"]),
    (&["vite"], &["vitejs.dev"]),
    (&["webpack"], &["webpack.js.org"]),
    (&["expressjs"], &["expressjs.com"]),
    (&["express", "js"], &["expressjs.com"]),
    (&["express", "node"], &["expressjs.com"]),
    (&["tokio"], &["tokio.rs"]),
    (&["serde"], &["serde.rs"]),
    (&["jquery"], &["jquery.com"]),
    (&["htmx"], &["htmx.org"]),
    // ── Data stores & messaging ──
    (&["postgresql"], &["postgresql.org"]),
    (&["postgres"], &["postgresql.org"]),
    (&["mysql"], &["dev.mysql.com", "mysql.com"]),
    (&["sqlite"], &["sqlite.org"]),
    (&["mongodb"], &["mongodb.com"]),
    (&["redis"], &["redis.io"]),
    (&["kafka"], &["kafka.apache.org"]),
    (&["elasticsearch"], &["elastic.co"]),
    (&["rabbitmq"], &["rabbitmq.com"]),
    (&["clickhouse"], &["clickhouse.com"]),
    // ── Infra & DevOps ──
    (&["docker"], &["docs.docker.com"]),
    (&["kubernetes"], &["kubernetes.io"]),
    (&["k8s"], &["kubernetes.io"]),
    (&["terraform"], &["developer.hashicorp.com", "terraform.io"]),
    (&["ansible"], &["docs.ansible.com"]),
    (&["nginx"], &["nginx.org"]),
    (&["apache"], &["httpd.apache.org"]),
    (&["caddy"], &["caddyserver.com"]),
    (&["traefik"], &["doc.traefik.io"]),
    (&["haproxy"], &["haproxy.org"]),
    (&["prometheus"], &["prometheus.io"]),
    (&["grafana"], &["grafana.com"]),
    (&["jenkins"], &["jenkins.io"]),
    (&["gitlab"], &["docs.gitlab.com"]),
    (
        &["systemd"],
        &["freedesktop.org/software/systemd/man", "systemd.io"],
    ),
    (&["nginx", "ingress"], &["kubernetes.io", "docs.docker.com"]),
    // ── Cloud & platforms ──
    (&["aws"], &["aws.amazon.com", "docs.aws.amazon.com"]),
    (
        &["amazon", "web", "services"],
        &["aws.amazon.com", "docs.aws.amazon.com"],
    ),
    (&["azure"], &["learn.microsoft.com", "azure.microsoft.com"]),
    (&["gcp"], &["cloud.google.com"]),
    (&["google", "cloud"], &["cloud.google.com"]),
    (&["vercel"], &["vercel.com"]),
    (&["netlify"], &["docs.netlify.com"]),
    (
        &["cloudflare"],
        &["developers.cloudflare.com", "cloudflare.com"],
    ),
    (&["fastly"], &["developer.fastly.com"]),
    (&["heroku"], &["devcenter.heroku.com"]),
    (&["digitalocean"], &["docs.digitalocean.com"]),
    (&["supabase"], &["supabase.com"]),
    (&["firebase"], &["firebase.google.com"]),
    (&["stripe"], &["docs.stripe.com", "stripe.com"]),
    (&["twilio"], &["twilio.com"]),
    (&["fly", "io"], &["fly.io"]),
    // ── Dev tools ──
    (&["git"], &["git-scm.com"]),
    (&["github", "actions"], &["docs.github.com"]),
    (&["archlinux"], &["wiki.archlinux.org"]),
    (&["arch", "linux"], &["wiki.archlinux.org"]),
    (
        &["ubuntu"],
        &["help.ubuntu.com", "documentation.ubuntu.com"],
    ),
    (&["debian"], &["debian.org"]),
    (&["fedora"], &["docs.fedoraproject.org"]),
    (&["neovim"], &["neovim.io"]),
    (&["vim"], &["vimhelp.org"]),
    (&["emacs"], &["gnu.org"]),
    (&["bash"], &["gnu.org"]),
    (&["ffmpeg"], &["ffmpeg.org"]),
    (&["curl"], &["curl.se", "everything.curl.dev"]),
    (&["wget"], &["gnu.org"]),
    (&["openssl"], &["openssl.org", "docs.openssl.org"]),
    (&["openssh"], &["man.openbsd.org", "openssh.com"]),
    (&["ssh"], &["man.openbsd.org", "openssh.com"]),
    (&["pip"], &["pip.pypa.io"]),
    (&["npm"], &["docs.npmjs.com"]),
    (&["yarn"], &["yarnpkg.com"]),
    (&["homebrew"], &["docs.brew.sh"]),
    (&["cargo", "rust"], &["doc.rust-lang.org"]),
    // ── AI/ML ──
    (&["pytorch"], &["pytorch.org"]),
    (&["tensorflow"], &["tensorflow.org"]),
    (&["huggingface"], &["huggingface.co"]),
    (&["scikit"], &["scikit-learn.org"]),
    (&["sklearn"], &["scikit-learn.org"]),
    (&["numpy"], &["numpy.org"]),
    (&["pandas"], &["pandas.pydata.org"]),
    (&["opencv"], &["docs.opencv.org"]),
    (&["ollama"], &["ollama.com"]),
    (&["openai"], &["openai.com", "platform.openai.com"]),
    (&["anthropic"], &["anthropic.com", "docs.anthropic.com"]),
    (&["claude"], &["docs.anthropic.com", "anthropic.com"]),
    (&["langchain"], &["python.langchain.com"]),
    (&["mcp"], &["modelcontextprotocol.io"]),
    (
        &["model", "context", "protocol"],
        &["modelcontextprotocol.io"],
    ),
    (&["transformers", "huggingface"], &["huggingface.co"]),
    // ── Protocols & specs ──
    (&["oauth"], &["oauth.net"]),
    (&["jwt"], &["jwt.io"]),
    (&["json", "web", "token"], &["jwt.io"]),
    (&["grpc"], &["grpc.io"]),
    (&["graphql"], &["graphql.org"]),
    (&["websocket"], &["developer.mozilla.org"]),
    (&["websockets"], &["developer.mozilla.org"]),
    (&["jsonrpc"], &["jsonrpc.org"]),
    (&["json", "rpc"], &["jsonrpc.org"]),
    (&["rfc"], &["rfc-editor.org", "datatracker.ietf.org"]),
    (&["ietf"], &["datatracker.ietf.org", "ietf.org"]),
    // ── Research repositories ──
    (&["arxiv"], &["arxiv.org"]),
    (&["semanticscholar"], &["semanticscholar.org"]),
    (&["openreview"], &["openreview.net"]),
];

fn query_tokens(query: &str) -> Vec<String> {
    query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '#' && c != '+')
        .filter(|t| t.len() >= 2)
        .map(String::from)
        .collect()
}

/// Official domains for THIS query: registry entries whose token
/// set ⊆ query tokens. Empty when nothing matches : the layer
/// then no-ops (non-tech queries are untouched).
pub fn official_domains(query: &str) -> Vec<&'static str> {
    let toks = query_tokens(query);
    let has = |t: &str| toks.iter().any(|q| q == t);
    let non_tech = super::intent::has_non_tech_context(query);
    let mut out = Vec::new();
    for (entry_tokens, domains) in OFFICIAL {
        if entry_tokens.iter().all(|t| has(t)) {
            // Do not hijack everyday/gaming queries for polysemous single-word
            // homonyms (e.g. "remove rust from cast iron", "rust wipe schedule").
            if non_tech
                && entry_tokens.len() == 1
                && matches!(
                    entry_tokens[0],
                    "rust" | "python" | "java" | "ruby" | "swift" | "go" | "dart" | "crystal"
                )
            {
                continue;
            }
            out.extend_from_slice(domains);
        }
    }
    out
}

/// True when a query is troubleshooting a specific runtime/build/compiler error
/// where open-web Q&A and issue trackers (StackOverflow, forums, GitHub Issues)
/// answer better than scoping a general engine to `site:docs.<tool>`.
pub(crate) fn is_diagnostic_error_query(query: &str) -> bool {
    let lower = query.to_ascii_lowercase();
    let has_quote = query.contains('"');
    let has_error_cue = [
        "exit code",
        "error code",
        "errno",
        "traceback",
        "stack trace",
        "segfault",
        "segmentation fault",
        "econnrefused",
        "eaddrinuse",
        "eacces",
        "enoent",
        "err_",
        "raises exception",
        "failed to solve",
        "did not complete successfully",
        "command not found",
        "permission denied",
        "cannot find module",
        "modulenotfounderror",
    ]
    .iter()
    .any(|cue| lower.contains(cue));
    if has_error_cue {
        return true;
    }
    if has_quote
        && [
            "error",
            "failed",
            "exception",
            "fatal",
            "cannot",
            "unable to",
            "refused",
            "denied",
            "panic",
        ]
        .iter()
        .any(|w| lower.contains(w))
    {
        return true;
    }
    // Compiler/database/OS error codes like E0382, TS2322, ORA-01017, 0x80070005.
    query.split_whitespace().any(is_error_code_token)
}

/// True for structured diagnostic codes (`E0382`, `TS2322`, `ORA-01017`,
/// `ERR_TLS_CERT`, `0x80070005`).
pub(crate) fn is_error_code_token(raw: &str) -> bool {
    let clean = raw.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_');
    if clean.len() < 4 {
        return false;
    }
    if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        return hex.len() >= 6 && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    if clean.starts_with("ERR_") && clean.len() >= 6 {
        return true;
    }
    if let Some((prefix, digits)) = clean.split_once('-') {
        return prefix.len() >= 2
            && prefix.len() <= 5
            && prefix.bytes().all(|b| b.is_ascii_uppercase())
            && digits.len() >= 4
            && digits.bytes().all(|b| b.is_ascii_digit());
    }
    let alpha_len = clean.bytes().take_while(|b| b.is_ascii_uppercase()).count();
    let rest = &clean[alpha_len..];
    (1..=3).contains(&alpha_len) && rest.len() >= 4 && rest.bytes().all(|b| b.is_ascii_digit())
}

/// Bounded operator-only recall: preserve the caller's words and retrieve
/// actual engine hits from matching primary sources. Explicit site wins.
pub(super) fn official_queries(compiled: &super::query::CompiledQuery) -> Vec<String> {
    if compiled.has_operators() || is_diagnostic_error_query(&compiled.text) {
        return Vec::new();
    }
    let mut domains: Vec<&str> = Vec::new();
    for domain in official_domains(&compiled.text) {
        if domains
            .iter()
            .any(|parent| domain == *parent || domain.ends_with(&format!(".{parent}")))
        {
            continue;
        }
        domains.push(domain);
        if domains.len() == 2 {
            break;
        }
    }
    domains
        .into_iter()
        .map(|domain| format!("{} site:{domain}", compiled.text))
        .collect()
}

/// Which freshness curve (if any) applies to a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FreshnessMode {
    /// Timeless or historical query — publication dates stay neutral.
    None,
    /// News intent — steep day-scale decay.
    News,
    /// Current-state, pricing, earnings, release, or recent-year query —
    /// lift recent results and demote multi-year-stale claims while leaving
    /// undated canonical pages neutral.
    CurrentState,
}

/// Decide whether a query expects fresh/current information.
pub(crate) fn freshness_mode(query: &str, intent: Intent) -> FreshnessMode {
    if intent == Intent::News {
        return FreshnessMode::News;
    }
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return FreshnessMode::None;
    }
    let lower = trimmed.to_lowercase();
    let cur_year = current_calendar_year();

    // Explicit historical framing stays timeless (unless a recent year is also named).
    let has_recent_year = ((cur_year - 1)..=(cur_year + 1)).any(|y| {
        let ys = y.to_string();
        has_word_token(&lower, &ys)
    });
    if !has_recent_year
        && (lower.starts_with("who was ")
            || lower.starts_with("what was ")
            || lower.contains("history of ")
            || has_old_year(&lower, cur_year - 2))
    {
        return FreshnessMode::None;
    }

    if has_recent_year {
        return FreshnessMode::CurrentState;
    }

    const CURRENT_PHRASES: &[&str] = &[
        "right now",
        "as of",
        "this year",
        "this month",
        "this week",
        "release date",
        "what is new",
        "what's new",
        "best price",
        "quarterly earnings",
    ];
    if CURRENT_PHRASES.iter().any(|p| lower.contains(p)) {
        return FreshnessMode::CurrentState;
    }

    const CURRENT_WORDS: &[&str] = &[
        "current",
        "currently",
        "incumbent",
        "latest",
        "newest",
        "today",
        "now",
        "earnings",
        "quarterly",
        "price",
        "prices",
        "pricing",
        "deal",
        "deals",
    ];
    if CURRENT_WORDS.iter().any(|w| has_word_token(&lower, w)) {
        return FreshnessMode::CurrentState;
    }

    FreshnessMode::None
}

fn has_word_token(lower: &str, needle: &str) -> bool {
    lower
        .split(|c: char| !c.is_alphanumeric())
        .any(|tok| tok == needle)
}

fn has_old_year(lower: &str, cutoff: i64) -> bool {
    lower
        .split(|c: char| !c.is_ascii_digit())
        .filter(|tok| tok.len() == 4)
        .filter_map(|tok| tok.parse::<i64>().ok())
        .any(|y| (1800..=cutoff).contains(&y))
}

fn current_calendar_year() -> i64 {
    let now = epoch_days_now();
    let z = now + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 { y + 1 } else { y }
}

/// Freshness multiplier for News intent from an ISO
/// "YYYY-MM-DD…" published stamp. None/parse-fail = neutral.
fn freshness_mult(published: &Option<String>) -> f64 {
    let Some(p) = published else {
        return 1.0;
    };
    let Some(days_old) = iso_days_ago(p) else {
        return 1.0;
    };
    match days_old {
        // Negative = future-dated (a GMT pubDate ahead of a local
        // clock near midnight): fresh, not stale. The lower-open arm
        // is what makes iso_days_ago's "clamped to fresh" true; a
        // `0..=1` arm sent every negative value to the stale 0.85.
        ..=1 => 1.5,
        2..=3 => 1.3,
        4..=7 => 1.15,
        8..=30 => 1.0,
        _ => 0.85,
    }
}

/// Gentle freshness multiplier for non-News current-state queries ("who is the
/// current CEO of Intel", "Python 3.15 release date", "Sony WH-1000XM6 price").
/// Lifts recent pages and demotes multi-year-stale claims while keeping undated
/// canonical pages (official bios, Wikipedia) strictly neutral (`1.0`).
pub(crate) fn current_state_mult(published: Option<&str>, snippet: &str) -> f64 {
    let Some(iso) = extract_iso_date(published, snippet) else {
        return 1.0;
    };
    let Some(days_old) = iso_days_ago(&iso) else {
        return 1.0;
    };
    match days_old {
        ..=180 => 1.20,
        181..=365 => 1.08,
        366..=730 => 0.90,
        731..=1460 => 0.72,
        _ => 0.55,
    }
}

/// Extract an ISO `YYYY-MM-DD` date from either `published` or a leading SERP
/// date in `snippet` (`2026-11-17 · ...`, `17 Nov 2026 ...`, `Mar 10, 2020 · ...`,
/// `3 days ago — ...`).
pub(crate) fn extract_iso_date(published: Option<&str>, snippet: &str) -> Option<String> {
    if let Some(p) = published
        && iso_days_ago(p).is_some()
    {
        return Some(
            p.trim()
                .split(['T', 't', ' '])
                .next()
                .unwrap_or(p)
                .to_string(),
        );
    }
    super::evidence::lead_date_iso(snippet)
}

/// Return the fresher of two optional ISO dates (falling back to whichever parses).
pub(crate) fn fresher_iso(a: Option<&str>, b: Option<&str>) -> Option<String> {
    match (
        a.and_then(|s| iso_days_ago(s).map(|d| (d, s))),
        b.and_then(|s| iso_days_ago(s).map(|d| (d, s))),
    ) {
        (Some((da, sa)), Some((db, sb))) => Some(if db < da { sb } else { sa }.to_string()),
        (Some((_, sa)), None) => Some(sa.to_string()),
        (None, Some((_, sb))) => Some(sb.to_string()),
        (None, None) => a.or(b).map(str::to_string),
    }
}

/// Days between an ISO date prefix and today (negative = future,
/// clamped to fresh).
pub(crate) fn iso_days_ago(iso: &str) -> Option<i64> {
    // Strip any ISO-8601 time/zone suffix (`2026-12-15T14:30:00Z` -> `2026-12-15`).
    let date = iso.trim().split(['T', 't', ' ']).next().unwrap_or(iso);
    let mut it = date.split('-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.parse().ok()?;
    // The year is provider text (an RSS pubDate token, parsed as
    // i64): days_from_civil does era * 146_097 on it, which
    // overflows past ~6e13 and wraps into a garbage age in release.
    // A date outside the Gregorian range is not a date.
    if !(1..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let then = days_from_civil(y, m, d);
    let now = epoch_days_now();
    Some(now - then)
}

/// Howard Hinnant's days_from_civil : proleptic Gregorian.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub(crate) fn epoch_days_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64 / 86_400)
        .unwrap_or(0)
}

/// Inverse of days_from_civil: epoch days → ISO `YYYY-MM-DD`.
pub(crate) fn civil_from_days(z: i64) -> String {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// Lift fresh dated items and sink stale ones, for News intent only. An item with
/// no date, or one that does not parse, is neutral.
#[cfg(test)]
pub fn freshen(intent: Intent, results: &mut [Merged]) {
    freshen_for_query("", intent, results);
}

/// Lift fresh dated items and demote stale ones for News intent AND for
/// current-state/recent-year queries across all intents. Undated items stay
/// neutral (`1.0`).
pub(crate) fn freshen_for_query(query: &str, intent: Intent, results: &mut [Merged]) {
    match freshness_mode(query, intent) {
        FreshnessMode::None => {}
        FreshnessMode::News => {
            for r in results.iter_mut() {
                let iso = extract_iso_date(r.published.as_deref(), &r.snippet);
                r.score *= freshness_mult(&iso);
            }
        }
        FreshnessMode::CurrentState => {
            for r in results.iter_mut() {
                r.score *= current_state_mult(r.published.as_deref(), &r.snippet);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A Google News pubDate is provider text; rss_date_to_iso copies
    // its year token verbatim. i64::MAX as a year overflowed
    // days_from_civil's era * 146_097 (panic under overflow checks,
    // a wrapped garbage age in release).
    #[test]
    fn wave450_official_recall_is_bounded_and_respects_explicit_operators() {
        let queries = official_queries(&super::super::query::compile(
            "best standing desk 2026 Uplift vs Vari",
        ));
        assert_eq!(queries.len(), 2);
        assert!(queries.iter().any(|q| q.ends_with("site:upliftdesk.com")));
        assert!(queries.iter().any(|q| q.ends_with("site:vari.com")));
        assert!(
            queries
                .iter()
                .all(|q| q.starts_with("best standing desk 2026 Uplift vs Vari "))
        );
        assert!(
            official_queries(&super::super::query::compile(
                "uplift in economic productivity"
            ))
            .is_empty()
        );
        assert!(
            official_queries(&super::super::query::compile(
                "rust ownership site:example.com"
            ))
            .is_empty()
        );
        let manual = official_queries(&super::super::query::compile(
            "systemd service restart on failure with backoff",
        ));
        assert!(manual[0].ends_with("site:freedesktop.org/software/systemd/man"));
        assert!(
            official_queries(&super::super::query::compile(
                "service restart site:example.com"
            ))
            .is_empty()
        );
        let queries = official_queries(&super::super::query::compile("rust tokio documentation"));
        assert_eq!(queries.len(), 2);
        assert!(
            !queries.iter().any(|q| q.contains("site:doc.rust-lang.org")),
            "a parent-domain query already covers the subdomain"
        );
    }

    #[test]
    fn an_absurd_year_is_not_a_date_and_does_not_overflow() {
        assert_eq!(iso_days_ago("9223372036854775807-01-01"), None);
        assert_eq!(iso_days_ago("-9223372036854775808-01-01"), None);
        assert_eq!(iso_days_ago("99999999999-06-15"), None);
        assert_eq!(iso_days_ago("0-01-01"), None);
        assert!(iso_days_ago("2026-01-01").is_some());
        assert!(iso_days_ago("9999-12-31").is_some());
        let iso = crate::search::verticals::rss_date_to_iso(
            "Thu, 01 Jan 9223372036854775807 00:00:00 GMT",
        )
        .unwrap();
        assert_eq!(iso_days_ago(&iso), None);
    }

    #[test]
    fn official_domains_simple_token() {
        let d = official_domains("rust ownership explained");
        assert!(d.contains(&"rust-lang.org"), "got {d:?}");
        assert!(d.contains(&"docs.rs"));
    }

    #[test]
    fn official_domains_multi_token_requires_all() {
        assert!(
            official_domains("next generation sequencing").is_empty(),
            "'next' alone must not fire nextjs.org"
        );
        assert!(official_domains("next js app router").contains(&"nextjs.org"));
    }

    #[test]
    fn official_domains_ambiguous_go_never_fires_alone() {
        assert!(
            official_domains("how do i go about testing").is_empty(),
            "plain 'go' must not fire go.dev"
        );
        assert!(official_domains("go concurrency patterns").contains(&"go.dev"));
    }

    #[test]
    fn official_domains_empty_for_non_tech() {
        assert!(official_domains("best budget mechanical keyboard 2026").is_empty());
        assert!(official_domains("nash equilibrium explained").is_empty());
    }

    #[test]
    fn official_domains_cpp_and_rfc() {
        assert!(official_domains("cpp std vector reserve").contains(&"cppreference.com"));
        assert!(official_domains("rfc 8949 cbor").contains(&"rfc-editor.org"));
    }

    fn merged(title: &str, url: &str, score: f64, published: Option<String>) -> Merged {
        Merged {
            title: title.into(),
            url: url.into(),
            snippet: String::new(),
            sources: vec![("bing".into(), 0)],
            score,
            published,
            families: 1,
            from_page: false,
            tier: 0,
        }
    }

    #[test]
    fn wave450_desk_vendor_sources_require_product_context() {
        assert!(official_domains("Uplift vs Vari standing desk").contains(&"upliftdesk.com"));
        assert!(official_domains("Uplift vs Vari standing desk").contains(&"vari.com"));
        assert!(official_domains("uplift in economic productivity").is_empty());
    }

    #[test]
    fn freshness_prefers_recent() {
        // Relative check : no pinned "today".
        let now = epoch_days_now();
        let iso_now = civil_from_days(now);
        let iso_old = civil_from_days(now - 400);
        let recent = freshness_mult(&Some(iso_now));
        let old = freshness_mult(&Some(iso_old));
        let none = freshness_mult(&None);
        assert!(recent > old, "recent ({recent}) must outrank old ({old})");
        assert_eq!(none, 1.0);
    }

    #[test]
    fn freshness_tiers_parse_iso_prefix() {
        // Relative to today: a literal date here silently walks out
        // of the 30-day neutral tier and starts failing the build
        // (the previous "2026-08-16" would have from 2026-09-16).
        let now = epoch_days_now();
        let tiers = [
            (0, 1.5),
            (1, 1.5),
            (2, 1.3),
            (3, 1.3),
            (4, 1.15),
            (7, 1.15),
            (8, 1.0),
            (30, 1.0),
            (31, 0.85),
            (400, 0.85),
        ];
        for (age, want) in tiers {
            let iso = civil_from_days(now - age);
            let got = freshness_mult(&Some(iso.clone()));
            assert_eq!(got, want, "{age} days old ({iso})");
        }
        // Unparseable → neutral.
        assert_eq!(freshness_mult(&Some("garbage".into())), 1.0);
    }

    #[test]
    fn freshness_treats_future_dates_as_fresh() {
        let now = epoch_days_now();
        for ahead in [1, 2, 30] {
            let iso = civil_from_days(now + ahead);
            assert_eq!(freshness_mult(&Some(iso.clone())), 1.5, "{iso}");
        }
    }

    #[test]
    fn freshen_moves_only_dated_news_items() {
        let now = epoch_days_now();
        let mut rs = vec![
            merged(
                "old",
                "https://a.com/old",
                1.0,
                Some(civil_from_days(now - 400)),
            ),
            merged(
                "fresh",
                "https://a.com/new",
                1.0,
                Some(civil_from_days(now)),
            ),
            merged("undated", "https://a.com/none", 1.0, None),
        ];
        freshen(Intent::News, &mut rs);
        assert!(rs[1].score > rs[2].score && rs[2].score > rs[0].score);
        assert_eq!(rs[2].score, 1.0, "no date is neutral");
        // Any other intent is untouched: a date is a news signal, not a quality one.
        let mut web = vec![merged(
            "fresh",
            "https://a.com/new",
            1.0,
            Some(civil_from_days(now)),
        )];
        freshen(Intent::Web, &mut web);
        assert_eq!(web[0].score, 1.0);
    }

    #[test]
    fn iso_days_ago_accepts_full_iso8601_timestamps_and_csharp_official() {
        let now = epoch_days_now();
        let today = civil_from_days(now);
        assert_eq!(iso_days_ago(&format!("{today}T14:30:00.000Z")), Some(0));
        assert_eq!(iso_days_ago(&format!("{today} 08:15:00+02:00")), Some(0));
        assert!(iso_days_ago("not-a-date").is_none());

        let domains = official_domains("dotnet c# async await");
        assert!(
            domains.contains(&"learn.microsoft.com"),
            "expected learn.microsoft.com in {domains:?}"
        );
    }

    #[test]
    fn current_state_freshness_demotes_stale_claims_but_leaves_historical_queries_alone() {
        let now = epoch_days_now();
        let fresh_iso = civil_from_days(now - 30);
        let stale_iso = civil_from_days(now - 1800);

        assert_eq!(
            freshness_mode("who is the current CEO of Intel", Intent::Entity),
            FreshnessMode::CurrentState
        );
        assert_eq!(
            freshness_mode("who was the CEO of Intel in 2015", Intent::Entity),
            FreshnessMode::None
        );
        assert_eq!(
            freshness_mode("rust borrow checker explained", Intent::Code),
            FreshnessMode::None
        );

        let mut rs = vec![
            merged(
                "Pat Gelsinger CEO",
                "https://a.example/old",
                1.0,
                Some(stale_iso),
            ),
            merged(
                "Lip-Bu Tan CEO",
                "https://a.example/new",
                1.0,
                Some(fresh_iso),
            ),
            merged("Intel Biography", "https://intel.com/bio", 1.0, None),
        ];
        freshen_for_query("who is the current CEO of Intel", Intent::Entity, &mut rs);
        assert!(
            rs[1].score > rs[2].score && rs[2].score > rs[0].score,
            "fresh > undated > stale: {:?}",
            rs.iter().map(|r| r.score).collect::<Vec<_>>()
        );
        assert_eq!(rs[2].score, 1.0, "undated official bio stays neutral");
    }

    #[test]
    fn diagnostic_error_queries_skip_official_site_rewrite() {
        let err_q = super::super::query::compile(
            r#"docker build "failed to solve" "did not complete successfully" apt-get install exit code 100"#,
        );
        assert!(is_diagnostic_error_query(&err_q.text));
        assert!(
            official_queries(&err_q).is_empty(),
            "error query must not burn a lane on site:docs.docker.com"
        );
        // Negative control: normal Docker docs/config query keeps official recall.
        let docs_q = super::super::query::compile("docker compose healthcheck interval");
        assert!(!is_diagnostic_error_query(&docs_q.text));
        assert!(!official_queries(&docs_q).is_empty());
    }
}
