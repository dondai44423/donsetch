//! Query-entity coverage scoring.
//!
//! A final penalty layer applied after RRF + BM25 + consensus +
//! domain priors + cross-encoder rerank, before the sort.
//!
//! The problem it solves: BM25 tokenizes on non-alphanumeric
//! boundaries, which destroys two classes of query entities:
//!
//! - **Compound terms**: "B-tree" becomes `b` + `tree`. A result
//!   about "binary tree" matches `tree` and gets BM25 credit for
//!   a compound it doesn't contain. The cross-encoder might even
//!   agree : they're both tree data structures : but "binary tree"
//!   is not "B-tree".
//!
//! - **Version numbers**: "5.2" becomes `5` + `2`. A result about
//!   "5.5" matches `5` and gets credit. The version distinction
//!   is invisible to every layer below this one.
//!
//! This layer extracts these entities from the query, checks
//! whether each result's title + snippet + URL contains them
//! (in any normalized form), and applies a score multiplier:
//!
//! - **Anchor** (hyphenated compound) missing → 0.3× penalty.
//!   A result that doesn't contain "b-tree" / "b tree" / "btree"
//!   is almost certainly about a different topic.
//!
//! - **Specifier** (version like "5.2" or year like "2026"):
//!   if the query specifies a version and the result mentions a
//!   *different* version with the same major number, that's a
//!   version drift → 0.3× penalty. If no query version appears
//!   at all and a different version is present, same penalty.
//!   If ANY query version appears in the result, no penalty :
//!   handles "python 3.12 vs 3.11" comparison queries.
//!
//! The penalty is a multiplier on the existing score, so it
//! preserves relative ordering among equally-penalized results
//! and only reshuffles when some results match and others don't.

use super::rank::Merged;

/// Penalty for missing an anchor entity (hyphenated compound).
/// 0.3 = 70% score reduction. Strong enough to push truly
/// off-topic results below on-topic ones, but not a hard filter.
const ANCHOR_MISS_PENALTY: f64 = 0.3;

/// Penalty for version/year mismatch (different value, same
/// category). 0.3 = 70% score reduction. A wrong version is
/// a different entity : "GLM 5.5" is not "GLM 5.2", just as
/// "binary tree" is not "B-tree". Same severity as anchor miss.
const SPECIFIER_MISMATCH_PENALTY: f64 = 0.3;

#[derive(Debug, Clone)]
struct Entity {
    /// Lowercased match forms : any of these in the result text
    /// counts as a match.
    variants: Vec<String>,
}

/// Extract anchor and specifier entities from a query.
///
/// **Anchors** are hyphenated compounds containing at least one
/// alphabetic character: "B-tree" → variants ["b-tree", "b tree",
/// "btree"]. Pure numeric patterns like "1-2" are not anchors.
///
/// **Specifiers** are version numbers (\d{1,3}.\d{1,3}) and years
/// (20\d{2}). These are only penalized when a *different* value
/// of the same type appears in the result.
fn extract_entities(query: &str) -> (Vec<Entity>, Vec<Entity>) {
    let mut anchors = Vec::new();
    let mut specifiers = Vec::new();
    // Strip search operators (`site:rust-lang.org`, `filetype:`, `intitle:`) so
    // hyphenated hostnames or operator values never become required anchors.
    let compiled = super::query::compile(query);

    for token in compiled.text.split_whitespace() {
        // Skip negation operators (`-car`, `-"foo bar"`): an excluded word must
        // never be treated as a required hyphenated compound anchor.
        if token.starts_with('-') {
            continue;
        }
        let lower = token.to_lowercase();
        // Strip leading/trailing punctuation (keep internal hyphens and dots
        // for compound/version detection, never leading/trailing hyphens).
        let clean = lower
            .trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '.')
            .trim_matches('-');

        if clean.is_empty() || clean.len() <= 1 {
            continue;
        }

        // Hyphenated compound → anchor (must have an internal hyphen between
        // non-empty parts and >= 1 alpha char to avoid treating "1-2" as one).
        if clean.contains('-')
            && clean.chars().any(|c| c.is_alphabetic())
            && clean
                .split('-')
                .all(|part| part.chars().any(|c| c.is_alphanumeric()))
        {
            let variants = vec![
                clean.to_string(),
                clean.replace('-', " "),
                clean.replace('-', ""),
            ];
            anchors.push(Entity { variants });
            continue;
        }

        // Version number (d{1,3}.d{1,3}) → specifier
        if let Some(v) = parse_version(clean) {
            specifiers.push(Entity { variants: vec![v] });
            continue;
        }

        // Year (20xx, exactly 4 digits) → specifier
        if is_year(clean) {
            specifiers.push(Entity {
                variants: vec![clean.to_string()],
            });
            continue;
        }
    }

    (anchors, specifiers)
}

/// Parse a version number: 1-3 digits, dot, 1-3 digits.
/// Returns the lowercased string if it matches, None otherwise.
fn parse_version(token: &str) -> Option<String> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 2 {
        return None;
    }
    let (major, minor) = (parts[0], parts[1]);
    if major.is_empty() || minor.is_empty() {
        return None;
    }
    if major.len() > 3 || minor.len() > 3 {
        return None;
    }
    if !major.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if !minor.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(token.to_lowercase())
}

/// Check if a token is a year: exactly "20" followed by 2 digits.
fn is_year(token: &str) -> bool {
    token.len() == 4 && token.starts_with("20") && token.chars().all(|c| c.is_ascii_digit())
}

/// Check if any variant of an entity appears in the text.
fn entity_covered(entity: &Entity, text_lower: &str) -> bool {
    entity
        .variants
        .iter()
        .any(|v| text_lower.contains(v.as_str()))
}

/// Find all version numbers (d{1,3}.d{1,3}) in text.
/// Used to detect version mismatches.
/// Boundary-aware version match (#164): `5.2` matches `5.2`, `5.2.1`
/// and `v5.2`, but not `15.2` (longer major continuing from the
/// left) or `5.20` (longer minor continuing to the right). A trailing
/// dot starts a patch segment of the same minor line and still counts.
/// Plain substring matching let wrong-version docs skip the
/// specifier-mismatch penalty entirely.
fn version_at_boundary(text: &str, version: &str) -> bool {
    text.match_indices(version).any(|(start, matched)| {
        let left_ok = start == 0
            || text[..start]
                .chars()
                .next_back()
                .is_some_and(|c| !c.is_ascii_digit() && c != '.');
        let end = start + matched.len();
        let right_ok = end >= text.len()
            || text[end..]
                .chars()
                .next()
                .is_some_and(|c| !c.is_ascii_digit());
        left_ok && right_ok
    })
}

fn find_versions(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut versions = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let major_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let major_len = i - major_start;
        if major_len == 0 || major_len > 3 {
            continue;
        }
        if i >= bytes.len() || bytes[i] != b'.' {
            continue;
        }
        i += 1;
        let minor_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let minor_len = i - minor_start;
        if minor_len == 0 || minor_len > 3 {
            continue;
        }
        versions.push(text[major_start..i].to_string());
    }
    versions
}

/// Find all years (20xx, standalone 4-digit) in text.
fn find_years(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut years = Vec::new();
    let mut i = 0;
    while i + 4 <= bytes.len() {
        if bytes[i] == b'2'
            && bytes[i + 1] == b'0'
            && bytes[i + 2].is_ascii_digit()
            && bytes[i + 3].is_ascii_digit()
        {
            // Ensure it's not part of a longer number
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_digit();
            let next_ok = i + 4 >= bytes.len() || !bytes[i + 4].is_ascii_digit();
            if prev_ok && next_ok {
                years.push(text[i..i + 4].to_string());
            }
        }
        i += 1;
    }
    years
}

/// Penalty for missing a user-quoted phrase (`"failed to solve"`).
const QUOTED_PHRASE_MISS_PENALTY: f64 = 0.35;

/// Penalty for missing an explicit diagnostic/exit code (`exit code 100`, `E0382`).
const ERROR_CODE_MISS_PENALTY: f64 = 0.45;

/// Penalty for a candidate that misses every named anchor in the query and
/// matches less than half of the query's content terms (e.g. a dictionary entry
/// matching only a modifier word like "current").
const OFF_TOPIC_ANCHOR_PENALTY: f64 = 0.20;

/// Penalty for a generic `/downloads` landing page on a multi-term query that
/// is not asking to download or install software.
const GENERIC_DOWNLOAD_PENALTY: f64 = 0.30;

/// Penalty for dictionary/translation pages on non-definition multi-term queries.
const DICTIONARY_NOISE_PENALTY: f64 = 0.20;

/// Lower floor on combined coverage multipliers so partial matches still stay
/// ordered above zero-match misses and log-penalties stay bounded.
const MIN_PENALTY_FLOOR: f64 = 0.08;

/// Bilingual and lexical dictionary hosts that frequently pollute localized
/// SERPs when one common modifier word ("current", "release") appears in a query.
const DICTIONARY_HOSTS: &[&str] = &[
    "dict.leo.org",
    "dict.cc",
    "linguee.com",
    "linguee.de",
    "pons.com",
    "wordreference.com",
    "merriam-webster.com",
    "dictionary.com",
    "thesaurus.com",
    "collinsdictionary.com",
    "oxfordlearnersdictionaries.com",
    "dictionary.cambridge.org",
    "vocabulary.com",
    "wiktionary.org",
];

/// Extract positive quoted phrases (`"failed to solve"`) from the query.
/// Negated phrases (`-"foo bar"`) and single short tokens are excluded.
fn extract_quoted_phrases(compiled_text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in super::query::tokens(compiled_text) {
        if token.starts_with('-') {
            continue;
        }
        if let Some(rest) = token.strip_prefix('"') {
            let phrase = rest.strip_suffix('"').unwrap_or(rest).trim().to_lowercase();
            let word_count = phrase.split_whitespace().count();
            if word_count >= 2 || phrase.chars().count() >= 5 {
                out.push(phrase);
            }
        }
    }
    out
}

/// Extract explicit error/exit codes from the query (`exit code 100`, `E0382`,
/// `ORA-01017`, `ERR_CONNECTION_REFUSED`, `0x80070005`).
fn extract_error_codes(compiled_text: &str) -> Vec<Entity> {
    let mut codes = Vec::new();
    let lower = compiled_text.to_ascii_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    for win in words.windows(3) {
        if (win[0] == "exit" && matches!(win[1], "code" | "status"))
            || (win[0] == "return" && win[1] == "code")
            || (win[0] == "error" && win[1] == "code")
        {
            let num = win[2].trim_matches(|c: char| !c.is_ascii_digit());
            if !num.is_empty() && num.len() <= 5 {
                codes.push(Entity {
                    variants: vec![
                        format!("{} {} {}", win[0], win[1], num),
                        format!("{}: {}", win[1], num),
                        format!("{} {}", win[1], num),
                        format!("exited with {num}"),
                    ],
                });
            }
        }
    }
    for raw in compiled_text.split_whitespace() {
        if raw.starts_with('-') {
            continue;
        }
        if super::authority::is_error_code_token(raw) {
            let clean = raw
                .trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
                .to_ascii_lowercase();
            if !codes.iter().any(|e| e.variants.contains(&clean)) {
                codes.push(Entity {
                    variants: vec![clean],
                });
            }
        }
    }
    codes
}

fn is_dictionary_host(url: &str) -> bool {
    url::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| h.trim_start_matches("www.").to_ascii_lowercase())
        })
        .is_some_and(|h| {
            DICTIONARY_HOSTS
                .iter()
                .any(|d| h == *d || h.ends_with(&format!(".{d}")))
        })
}

fn contains_word_cue(query_lower: &str, cue: &str) -> bool {
    if cue.contains(' ') {
        return query_lower.contains(cue);
    }
    query_lower
        .split(|c: char| !c.is_alphanumeric())
        .any(|tok| tok == cue)
}

fn asks_for_definition(query_lower: &str) -> bool {
    [
        "define",
        "definition",
        "definitions",
        "meaning",
        "translate",
        "translation",
        "synonym",
        "synonyms",
        "antonym",
        "antonyms",
        "dictionary",
        "übersetzung",
        "bedeutung",
        "etymology",
        "pronunciation",
    ]
    .iter()
    .any(|w| contains_word_cue(query_lower, w))
}

fn asks_for_download(query_lower: &str) -> bool {
    [
        "download",
        "downloads",
        "install",
        "installation",
        "setup",
        "installer",
        "binary",
        "binaries",
        "tarball",
        "release",
        "releases",
        "get started",
    ]
    .iter()
    .any(|w| contains_word_cue(query_lower, w))
}

fn is_generic_download_path(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else {
        return false;
    };
    let path = u.path().trim_matches('/').to_ascii_lowercase();
    matches!(path.as_str(), "download" | "downloads" | "get" | "install")
}

/// Precomputed per-query coverage context so evaluating every candidate in a
/// pool parses the query only once.
pub(crate) struct Context {
    facts: super::query::QueryFacts,
    anchors: Vec<Entity>,
    quoted_phrases: Vec<String>,
    error_codes: Vec<Entity>,
    query_versions: Vec<String>,
    query_years: Vec<String>,
    sense: Option<TechHomonym>,
    term_count: usize,
    has_operators: bool,
    wants_definition: bool,
    wants_download: bool,
}

impl Context {
    pub(crate) fn new(query: &str) -> Self {
        let facts = super::query::QueryFacts::new(query);
        let (anchors, specifiers) = extract_entities(query);
        let sense = detect_tech_homonym_sense(query);
        let compiled = facts.compiled();
        let quoted_phrases = extract_quoted_phrases(&compiled.text);
        let error_codes = extract_error_codes(&compiled.text);
        let query_versions = specifiers
            .iter()
            .filter_map(|e| parse_version(&e.variants[0]))
            .collect();
        let query_years = specifiers
            .iter()
            .filter_map(|e| {
                let v = &e.variants[0];
                if is_year(v) { Some(v.clone()) } else { None }
            })
            .collect();
        let lower = compiled.text.to_lowercase();
        let term_count = facts.terms().count();
        let has_operators = compiled.has_operators();
        Self {
            facts,
            anchors,
            quoted_phrases,
            error_codes,
            query_versions,
            query_years,
            sense,
            term_count,
            has_operators,
            wants_definition: asks_for_definition(&lower),
            wants_download: asks_for_download(&lower),
        }
    }

    /// Combined objective coverage multiplier (`MIN_PENALTY_FLOOR..=1.0`) for
    /// one candidate. `1.0` means no coverage defect was observed.
    pub(crate) fn multiplier(&self, r: &Merged) -> f64 {
        let text = format!("{} {} {}", r.title, r.snippet, r.url);
        let text_lower = text.to_lowercase();
        let mut penalty = 1.0_f64;

        // Hyphenated compound / model-code anchor penalty.
        for anchor in &self.anchors {
            if !entity_covered(anchor, &text_lower) {
                penalty *= ANCHOR_MISS_PENALTY;
            }
        }

        // Quoted phrase penalty: an explicit `"quoted phrase"` missing from
        // title/snippet/URL is a clear relevance miss (especially exact errors).
        for phrase in &self.quoted_phrases {
            if !super::query::matches(phrase, &text) {
                penalty *= QUOTED_PHRASE_MISS_PENALTY;
            }
        }

        // Explicit diagnostic/exit code penalty (`exit code 100`, `E0382`, ...).
        for code in &self.error_codes {
            if !entity_covered(code, &text_lower) {
                penalty *= ERROR_CODE_MISS_PENALTY;
            }
        }

        // Version specifier: only penalize if NO query version appears in the
        // result and a different minor of the same major is present.
        let any_version_matches = self
            .query_versions
            .iter()
            .any(|v| version_at_boundary(&text_lower, v));
        if !any_version_matches {
            for qv in &self.query_versions {
                let query_major = qv.split('.').next().unwrap_or("");
                let found = find_versions(&text);
                let mismatch = found
                    .iter()
                    .any(|fv| fv != qv && fv.split('.').next().unwrap_or("") == query_major);
                if mismatch {
                    penalty *= SPECIFIER_MISMATCH_PENALTY;
                    break;
                }
            }
        }

        // Year specifier: only penalize if NO query year appears and a different
        // year is present.
        if !self.query_years.is_empty() {
            let found = find_years(&text);
            let any_year_matches = found.iter().any(|fy| self.query_years.contains(fy));
            if !any_year_matches && !found.is_empty() {
                penalty *= SPECIFIER_MISMATCH_PENALTY;
            }
        }

        // Candidate-side homonym sense disambiguation.
        if let Some(homonym) = self.sense {
            penalty *= homonym_sense_penalty(homonym, &r.url, &text_lower);
        }

        // Zero-anchor off-topic hit: a candidate matching none of the query's
        // capitalized entities/quotes AND covering less than half its terms
        // (e.g. a dictionary page matching only the modifier "current").
        if !self.facts.anchors().is_empty() {
            let (any_anchor, _) = self.facts.anchor_state(&text);
            if !any_anchor && self.facts.coverage(&text) < 0.5 {
                penalty *= OFF_TOPIC_ANCHOR_PENALTY;
            }
        }

        // Bilingual/word dictionary noise on non-definition multi-term queries.
        if self.term_count >= 2 && !self.wants_definition && is_dictionary_host(&r.url) {
            penalty *= DICTIONARY_NOISE_PENALTY;
        }

        // Generic `/downloads` landing portals on specific multi-word queries
        // that do not ask to download or install software. (Bare domain roots
        // on multi-word queries are vetoed upfront in `contract::veto_lane`.)
        if self.term_count >= 5
            && !self.has_operators
            && !self.wants_download
            && is_generic_download_path(&r.url)
        {
            penalty *= GENERIC_DOWNLOAD_PENALTY;
        }

        if penalty < 1.0 {
            penalty.max(MIN_PENALTY_FLOOR)
        } else {
            1.0
        }
    }
}

/// Apply coverage penalties and homonym sense disambiguation to results.
/// Modifies `.score` in-place.
pub fn penalize(query: &str, results: &mut [Merged]) {
    let ctx = Context::new(query);
    for r in results.iter_mut() {
        r.score *= ctx.multiplier(r);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TechHomonym {
    Rust,
    Swift,
    Python,
}

const TECH_SENSE_CUES: &[&str] = &[
    "edition",
    "compiler",
    "rustc",
    "cargo",
    "crate",
    "crates",
    "trait",
    "traits",
    "borrow",
    "async",
    "stdlib",
    "rfc",
    "sdk",
    "syntax",
    "runtime",
    "library",
    "package",
    "framework",
    "language",
    "lang",
    "docs",
    "api",
    "changelog",
    "release",
    "changes",
    "tokio",
    "serde",
    "clippy",
    "llvm",
    "macro",
    "macros",
    "generics",
    "lifetime",
    "lifetimes",
    "swiftui",
    "xcode",
    "pip",
    "pypi",
    "venv",
    "pep",
];

fn detect_tech_homonym_sense(query: &str) -> Option<TechHomonym> {
    if super::intent::has_non_tech_context(query) {
        return None;
    }
    let toks: Vec<String> = query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(String::from)
        .collect();
    let has = |w: &str| toks.iter().any(|t| t == w);
    let has_tech_cue = toks.iter().any(|t| TECH_SENSE_CUES.contains(&t.as_str()));
    if !has_tech_cue {
        return None;
    }
    if has("rust") {
        Some(TechHomonym::Rust)
    } else if has("swift") {
        Some(TechHomonym::Swift)
    } else if has("python") {
        Some(TechHomonym::Python)
    } else {
        None
    }
}

fn homonym_sense_penalty(homonym: TechHomonym, url: &str, text_lower: &str) -> f64 {
    let host = url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .unwrap_or_default();
    match homonym {
        TechHomonym::Rust => {
            let has_code_anchor = host.ends_with("rust-lang.org")
                || host.ends_with("docs.rs")
                || host.ends_with("crates.io")
                || text_lower.contains("rustc")
                || text_lower.contains("cargo")
                || text_lower.contains("rust-lang")
                || text_lower.contains("crate");
            if has_code_anchor {
                return 1.0;
            }
            let gaming_host = host.ends_with(".gg")
                || host.contains("facepunch")
                || host.contains("steampowered")
                || host.contains("rustlabs")
                || host.contains("corrosionhour")
                || host.contains("just-wiped")
                || host.contains("rustclash");
            let gaming_text = [
                "facepunch",
                "devblog",
                "monthly update",
                "patch notes",
                "blueprint",
                "workbench",
                "scrap",
                "wipe",
                "raiding",
                "monument",
                "survival game",
                "rust+",
                "steam",
                "sulfur",
                "skins",
            ]
            .iter()
            .any(|m| text_lower.contains(m));
            if gaming_host || gaming_text {
                return 0.10;
            }
            let corrosion_text = ["cast iron", "wd-40", "vinegar", "rust remover", "corrosion"]
                .iter()
                .any(|m| text_lower.contains(m));
            if corrosion_text {
                return 0.15;
            }
            1.0
        }
        TechHomonym::Swift => {
            if text_lower.contains("taylor swift")
                || text_lower.contains("eras tour")
                || text_lower.contains("lyrics")
            {
                0.10
            } else {
                1.0
            }
        }
        TechHomonym::Python => {
            if text_lower.contains("ball python")
                || text_lower.contains("burmese python")
                || text_lower.contains("reptile")
                || text_lower.contains("snake")
            {
                0.10
            } else {
                1.0
            }
        }
    }
}

/// Apply negation/redirector veto, coverage & homonym sense penalties, and
/// gentle official-domain prioritization to BYOK results, then stably re-sort.
pub(crate) fn postprocess_byok(query: &str, results: &mut Vec<Merged>) {
    let facts = super::query::QueryFacts::new(query);
    if !facts.negated().is_empty() {
        results.retain(|r| {
            let hay = format!("{} {} {}", r.title, r.snippet, r.url);
            !facts
                .negated()
                .iter()
                .any(|ex| super::contract::excluded(ex, &hay))
        });
    }
    penalize(query, results);
    let officials = super::authority::official_domains(query);
    if !officials.is_empty() {
        for r in results.iter_mut() {
            if let Ok(u) = url::Url::parse(&r.url)
                && let Some(host) = u.host_str()
            {
                let h = host.to_ascii_lowercase();
                let path = u.path().to_ascii_lowercase();
                let is_official = officials.iter().any(|d| {
                    let (dom, prefix) = super::query::site_scope(d);
                    let host_ok = h == dom || h.ends_with(&format!(".{dom}"));
                    let path_ok = match prefix {
                        Some(pre) => {
                            let pre_l = pre.to_ascii_lowercase();
                            path == pre_l || path.starts_with(&format!("{pre_l}/"))
                        }
                        None => true,
                    };
                    host_ok && path_ok
                });
                if is_official {
                    r.score *= 1.55;
                }
            }
        }
    }
    results.sort_by(|a, b| b.score.total_cmp(&a.score));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merged(title: &str, snippet: &str, url: &str, score: f64) -> Merged {
        Merged {
            title: title.into(),
            url: url.into(),
            snippet: snippet.into(),
            sources: vec![],
            score,
            published: None,
            families: 0,
            from_page: false,
            tier: 0,
        }
    }

    // ── entity extraction ───────────────────────────────

    #[test]
    fn extracts_hyphenated_anchor() {
        let (anchors, _) = extract_entities("B-tree deletion in C");
        assert_eq!(anchors.len(), 1);
        assert_eq!(anchors[0].variants, vec!["b-tree", "b tree", "btree"]);
    }

    #[test]
    fn extracts_version_specifier() {
        let (_, specifiers) = extract_entities("GLM 5.2 model");
        assert!(specifiers.iter().any(|s| s.variants == vec!["5.2"]));
    }

    #[test]
    fn extracts_year_specifier() {
        let (_, specifiers) = extract_entities("best laptop 2026");
        assert!(specifiers.iter().any(|s| s.variants == vec!["2026"]));
    }

    #[test]
    fn no_entities_for_plain_query() {
        let (anchors, specifiers) = extract_entities("rust async programming");
        assert!(anchors.is_empty());
        assert!(specifiers.is_empty());
    }

    #[test]
    fn pure_numeric_hyphen_not_anchor() {
        let (anchors, _) = extract_entities("range 1-10 list");
        assert!(anchors.is_empty(), "1-10 is not a compound term");
    }

    #[test]
    fn multiple_anchors() {
        let (anchors, _) = extract_entities("cross-encoder vs dual-encoder comparison");
        assert_eq!(anchors.len(), 2);
    }

    #[test]
    fn multiple_versions() {
        let (_, specifiers) = extract_entities("python 3.12 vs 3.11 comparison");
        let versions: Vec<String> = specifiers
            .iter()
            .filter_map(|e| parse_version(&e.variants[0]))
            .collect();
        assert_eq!(versions.len(), 2);
        assert!(versions.contains(&"3.12".into()));
        assert!(versions.contains(&"3.11".into()));
    }

    #[test]
    fn version_with_3_digit_major() {
        assert_eq!(parse_version("100.5"), Some("100.5".into()));
        assert_eq!(parse_version("1000.5"), None);
    }

    #[test]
    fn long_decimal_not_version() {
        assert_eq!(parse_version("3.14159"), None, "pi is not a version");
    }

    // ── anchor penalty ─────────────────────────────────

    #[test]
    fn anchor_missing_penalizes() {
        let mut results = vec![
            merged(
                "B-tree deletion tutorial",
                "deleting from a b-tree",
                "https://b.com",
                1.0,
            ),
            merged(
                "Binary tree deletion",
                "delete nodes from binary tree",
                "https://bt.com",
                1.0,
            ),
        ];
        penalize("B-tree deletion in C", &mut results);
        // On-topic: no penalty
        assert!((results[0].score - 1.0).abs() < 1e-9);
        // Off-topic: 0.3x penalty
        assert!((results[1].score - 0.3).abs() < 1e-9);
    }

    #[test]
    fn anchor_variant_match_no_penalty() {
        // "b tree" (space variant) appears in the result
        let mut results = vec![merged(
            "B tree deletion",
            "deleting from a B tree data structure",
            "https://bt.com",
            1.0,
        )];
        penalize("B-tree deletion", &mut results);
        assert!(
            (results[0].score - 1.0).abs() < 1e-9,
            "space variant should match"
        );
    }

    #[test]
    fn anchor_concatenated_match_no_penalty() {
        // "btree" (concatenated variant) appears in the URL
        let mut results = vec![merged(
            "BTree library",
            "a btree implementation in C",
            "https://github.com/libbtree",
            1.0,
        )];
        penalize("B-tree implementation", &mut results);
        assert!(
            (results[0].score - 1.0).abs() < 1e-9,
            "concatenated variant in URL + snippet should match"
        );
    }

    #[test]
    fn anchor_in_url_matches() {
        // "b-tree" appears in the URL path
        let mut results = vec![merged(
            "Deletion tutorial",
            "how to delete keys from a tree structure",
            "https://example.com/b-tree/delete",
            1.0,
        )];
        penalize("B-tree deletion", &mut results);
        assert!(
            (results[0].score - 1.0).abs() < 1e-9,
            "anchor in URL should match"
        );
    }

    // ── version mismatch penalty ────────────────────────

    #[test]
    fn version_mismatch_penalizes() {
        let mut results = vec![
            merged(
                "GLM 5.2 benchmarks",
                "GLM-5.2 released June 2026",
                "https://z.ai",
                1.0,
            ),
            merged(
                "GLM 5.5 release date",
                "GLM 5.5 coming soon",
                "https://e.com",
                1.0,
            ),
        ];
        penalize("GLM 5.2 model", &mut results);
        // Correct version: no penalty
        assert!((results[0].score - 1.0).abs() < 1e-9);
        // Wrong version (5.5 vs 5.2, same major): 0.3x
        assert!((results[1].score - 0.3).abs() < 1e-9);
    }

    #[test]
    fn version_match_in_url_no_penalty() {
        let mut results = vec![merged(
            "Python tutorial",
            "learn python programming",
            "https://docs.python.org/3.12/",
            1.0,
        )];
        penalize("python 3.12 tutorial", &mut results);
        assert!(
            (results[0].score - 1.0).abs() < 1e-9,
            "version in URL should match"
        );
    }

    #[test]
    fn version_not_mentioned_no_penalty() {
        // Result doesn't mention any version → no mismatch
        let mut results = vec![merged(
            "GLM overview",
            "general-purpose language model overview",
            "https://glm.ai",
            1.0,
        )];
        penalize("GLM 5.2 capabilities", &mut results);
        assert!(
            (results[0].score - 1.0).abs() < 1e-9,
            "missing version (no other version present) should not penalize"
        );
    }

    #[test]
    fn version_vs_query_no_penalty_for_either() {
        // "python 3.12 vs 3.11" : result about 3.11 should NOT be
        // penalized because 3.11 is also a query version.
        let mut results = vec![merged(
            "Python 3.11 release",
            "Python 3.11 is the latest",
            "https://python.org",
            1.0,
        )];
        penalize("python 3.12 vs 3.11", &mut results);
        assert!(
            (results[0].score - 1.0).abs() < 1e-9,
            "result matching one of the vs-versions should not be penalized"
        );
    }

    #[test]
    fn version_different_major_no_mismatch() {
        // "5.2" in query, "3.8" in result : different major,
        // "3.8" is probably a statistic, not a version mismatch
        let mut results = vec![merged(
            "GLM model",
            "3.8 percent accuracy improvement",
            "https://glm.ai",
            1.0,
        )];
        penalize("GLM 5.2 accuracy", &mut results);
        assert!(
            (results[0].score - 1.0).abs() < 1e-9,
            "different major version should not trigger mismatch"
        );
    }

    // ── year mismatch penalty ───────────────────────────

    #[test]
    fn year_mismatch_penalizes() {
        let mut results = vec![
            merged(
                "Best laptops 2026",
                "top picks for 2026",
                "https://r.com",
                1.0,
            ),
            merged(
                "Best laptops 2024",
                "our 2024 recommendations",
                "https://old.com",
                1.0,
            ),
        ];
        penalize("best laptop 2026", &mut results);
        assert!((results[0].score - 1.0).abs() < 1e-9);
        assert!((results[1].score - 0.3).abs() < 1e-9);
    }

    #[test]
    fn year_match_no_penalty() {
        let mut results = vec![merged(
            "Window managers 2026",
            "published January 2026",
            "https://f.com",
            1.0,
        )];
        penalize("best linux window manager 2026", &mut results);
        assert!((results[0].score - 1.0).abs() < 1e-9);
    }

    #[test]
    fn year_not_mentioned_no_penalty() {
        let mut results = vec![merged(
            "Window manager guide",
            "comprehensive comparison of managers",
            "https://w.com",
            1.0,
        )];
        penalize("window manager 2026", &mut results);
        assert!(
            (results[0].score - 1.0).abs() < 1e-9,
            "no year in result should not penalize"
        );
    }

    // ── combined + edge cases ──────────────────────────

    #[test]
    fn combined_anchor_and_version() {
        let mut results = vec![
            merged(
                "GLM-5.2 benchmarks",
                "GLM-5.2 performance results",
                "https://z.ai/glm-5.2",
                1.0,
            ),
            merged(
                "GLM 5.5 overview",
                "GLM 5.5 model capabilities",
                "https://x.com",
                1.0,
            ),
        ];
        penalize("GLM-5.2 benchmarks", &mut results);
        // Result 0: has "glm-5.2" (anchor match) → no anchor penalty
        // But wait : "GLM-5.2" is an anchor, and the query is "GLM-5.2 benchmarks"
        // The anchor is "glm-5.2" with variants ["glm-5.2", "glm 5.2", "glm5.2"]
        // Result 0 title has "GLM-5.2" → matches "glm-5.2" → no penalty
        assert!((results[0].score - 1.0).abs() < 1e-9);
        // Result 1: has "glm 5.5" but not "glm-5.2" or "glm 5.2" or "glm5.2"
        // → anchor miss (0.3x). No version specifiers in this query
        // (the hyphenated compound absorbs the version).
        assert!(
            (results[1].score - 0.3).abs() < 1e-9,
            "wrong version in anchor → anchor miss penalty"
        );
    }

    #[test]
    fn empty_query_noop() {
        let mut results = vec![merged("test", "test", "https://t.com", 1.0)];
        penalize("", &mut results);
        assert!((results[0].score - 1.0).abs() < 1e-9);
    }

    #[test]
    fn short_query_noop() {
        let mut results = vec![merged("test", "test", "https://t.com", 1.0)];
        penalize("hi", &mut results);
        assert!((results[0].score - 1.0).abs() < 1e-9);
    }

    #[test]
    fn no_results_noop() {
        let mut results: Vec<Merged> = vec![];
        penalize("B-tree 5.2", &mut results);
        assert!(results.is_empty());
    }

    #[test]
    fn preserves_relative_order_when_all_penalized() {
        // If all results miss the anchor, they all get 0.3x.
        // Relative ordering must be preserved.
        let mut results = vec![
            merged("Binary tree A", "first binary tree", "https://a.com", 0.9),
            merged("Binary tree B", "second binary tree", "https://b.com", 0.5),
        ];
        penalize("B-tree deletion", &mut results);
        assert!(
            results[0].score > results[1].score,
            "relative order preserved: {} > {}",
            results[0].score,
            results[1].score
        );
        assert!((results[0].score - 0.27).abs() < 1e-9);
        assert!((results[1].score - 0.15).abs() < 1e-9);
    }

    #[test]
    fn url_version_match_prevents_mismatch_penalty() {
        // The version is only in the URL, not the title/snippet
        let mut results = vec![merged(
            "Tutorial",
            "learn the basics",
            "https://docs.python.org/3.12/tutorial/",
            1.0,
        )];
        penalize("python 3.12 tutorial", &mut results);
        assert!(
            (results[0].score - 1.0).abs() < 1e-9,
            "version in URL alone should prevent mismatch penalty"
        );
    }

    #[test]
    fn anchor_in_snippet_case_insensitive() {
        let mut results = vec![merged(
            "Deletion",
            "Delete operation in B-TREE data structures",
            "https://d.com",
            1.0,
        )];
        penalize("B-tree deletion", &mut results);
        assert!(
            (results[0].score - 1.0).abs() < 1e-9,
            "case-insensitive match in snippet"
        );
    }

    #[test]
    fn version_match_is_boundary_anchored() {
        // #164: "5.2" inside "5.20" is NOT a version match: a 5.20
        // page must take the same-major mismatch penalty, not a free
        // pass from substring containment.
        let mut results = vec![
            merged(
                "glorax 5.20 release notes",
                "what changed in 5.20",
                "https://ex.com/520",
                1.0,
            ),
            merged(
                "glorax 5.2 release notes",
                "what changed in 5.2",
                "https://ex.com/52",
                1.0,
            ),
        ];
        penalize("glorax 5.2", &mut results);
        assert!(
            results[0].score < results[1].score,
            "5.20 docs must rank below an exact 5.2 match"
        );
        assert!(
            results[0].score < 1.0,
            "5.20 page must take the mismatch penalty"
        );
    }

    #[test]
    fn version_boundary_allows_patch_and_prefix_forms() {
        // "5.2.1" and "v5.2" both satisfy a "5.2" request: no
        // penalty, no mismatch flag.
        let mut results = vec![
            merged(
                "glorax 5.2.1 changelog",
                "patch notes",
                "https://ex.com/a",
                1.0,
            ),
            merged("glorax v5.2 guide", "docs", "https://ex.com/b", 1.0),
        ];
        penalize("glorax 5.2", &mut results);
        assert!((results[0].score - 1.0).abs() < 1e-9, "5.2.1 satisfies 5.2");
        assert!((results[1].score - 1.0).abs() < 1e-9, "v5.2 satisfies 5.2");
    }

    #[test]
    fn version_boundary_longer_major_stays_neutral() {
        // "15.2" against a "5.2" request: no longer a false match,
        // but a different major is not a same-line mismatch either:
        // neutral, per the same-major-only penalty policy.
        let mut results = vec![merged(
            "glorax 15.2 release notes",
            "what changed in 15.2",
            "https://ex.com/152",
            1.0,
        )];
        penalize("glorax 5.2", &mut results);
        assert!(
            (results[0].score - 1.0).abs() < 1e-9,
            "different major: no penalty"
        );
    }

    #[test]
    fn rust_edition_query_demotes_game_guide_and_lifts_official_docs() {
        let mut results = vec![
            merged(
                "Rust 2026 Updates Guide",
                "Every Rust 2026 monthly update and Facepunch devblogs wipe schedule",
                "https://sulfur.gg/guides/rust-2026-updates",
                1.0,
            ),
            merged(
                "Medium Rust Edition Blog",
                "Thoughts on the upcoming Rust edition changes",
                "https://medium.com/@dev/rust-edition-2026",
                0.8,
            ),
            merged(
                "The Rust Edition Guide",
                "Official guide to Rust editions and compiler changes",
                "https://doc.rust-lang.org/edition-guide/",
                0.7,
            ),
        ];
        postprocess_byok("rust 2026 edition changes", &mut results);
        assert_eq!(results[0].url, "https://doc.rust-lang.org/edition-guide/");
        assert_eq!(
            results.last().unwrap().url,
            "https://sulfur.gg/guides/rust-2026-updates",
            "video game guide must be demoted to bottom on language query"
        );
    }

    #[test]
    fn rust_gaming_query_does_not_hijack_official_domains() {
        let domains = crate::search::authority::official_domains("rust wipe schedule facepunch");
        assert!(
            domains.is_empty(),
            "gaming query must not map to rust-lang.org: {domains:?}"
        );
    }

    #[test]
    fn negated_terms_and_site_operators_never_become_required_anchors() {
        let (anchors, _) = extract_entities("jaguar -car site:rust-lang.org");
        assert!(anchors.is_empty(), "got spurious anchors: {anchors:?}");

        // Positive control: genuine hyphenated compounds still become anchors.
        let (anchors, _) = extract_entities("B-tree index");
        assert_eq!(anchors.len(), 1);
        assert!(anchors[0].variants.contains(&"b-tree".to_string()));
    }

    #[test]
    fn postprocess_byok_uses_word_boundary_exclusions_and_digit_bounded_years() {
        let mut results = vec![
            merged(
                "Cargo package manager",
                "Rust cargo build guide",
                "https://doc.rust-lang.org/cargo/",
                1.0,
            ),
            merged(
                "Car review",
                "Best car of the year",
                "https://autos.example/car",
                1.0,
            ),
        ];
        postprocess_byok("rust -car", &mut results);
        assert_eq!(results.len(), 1, "must keep 'cargo' and drop 'car'");
        assert_eq!(results[0].url, "https://doc.rust-lang.org/cargo/");

        // Digit-bounded year: 12026999 must not count as matching 2026 when 2023 is present.
        let mut dated = vec![merged(
            "Issue 12026999 from 2023",
            "Old 2023 notes",
            "https://example.com/12026999",
            1.0,
        )];
        penalize("tokio 2026", &mut dated);
        assert!(
            dated[0].score < 1.0,
            "12026999 must not satisfy year 2026: {}",
            dated[0].score
        );
    }

    #[test]
    fn exact_quoted_errors_and_exit_codes_separate_direct_matches_from_generic_docs() {
        let q = r#"docker build "failed to solve" "did not complete successfully" apt-get install exit code 100"#;
        let mut results = vec![
            merged(
                "Dockerfile reference",
                "Reference guide for building Docker images with apt-get install.",
                "https://docs.docker.com/reference/dockerfile/",
                1.0,
            ),
            merged(
                "Dockerfile cannot run apt-get (exit code: 100)",
                r#"ERROR: failed to solve: process "/bin/sh -c apt-get install" did not complete successfully: exit code: 100"#,
                "https://stackoverflow.com/questions/77970393/dockerfile-cannot-run-apt-get",
                1.0,
            ),
        ];
        penalize(q, &mut results);
        assert_eq!(results[1].score, 1.0, "exact error match stays unpenalized");
        assert!(
            results[0].score < 0.25,
            "generic docs missing quoted errors and exit code must drop sharply: {}",
            results[0].score
        );
    }

    #[test]
    fn downloads_and_dictionaries_are_demoted_on_specific_queries() {
        let q = "python asyncio TaskGroup cancel remaining tasks when one task raises exception";
        // Bare homepage on a long technical query is vetoed by contract::veto_lane.
        let facts = crate::search::query::QueryFacts::new(q);
        let bare = crate::search::engines::Hit {
            title: "Welcome to Python.org".into(),
            url: "https://www.python.org/".into(),
            snippet: "The official home of the Python Programming Language".into(),
            rank: 0,
            published: None,
        };
        assert_eq!(
            crate::search::contract::veto_lane(&facts, &bare),
            Some(crate::search::contract::Veto::Shape)
        );
        // Short navigational query still allows the bare homepage.
        let nav_facts = crate::search::query::QueryFacts::new("python official site");
        assert_eq!(crate::search::contract::veto_lane(&nav_facts, &bare), None);

        let mut results = vec![
            merged(
                "Download Python",
                "Download the latest version of Python",
                "https://www.python.org/downloads/",
                1.0,
            ),
            merged(
                "Coroutines and Tasks — Python 3.15 documentation",
                "asyncio.TaskGroup cancels remaining tasks when a task raises an exception.",
                "https://docs.python.org/3/library/asyncio-task.html",
                1.0,
            ),
        ];
        penalize(q, &mut results);
        assert_eq!(results[1].score, 1.0);
        assert!(
            results[0].score <= 0.35,
            "downloads portal: {}",
            results[0].score
        );

        // Bilingual dictionary noise matching only a modifier word ("Current").
        let mut ceo = vec![
            merged(
                "Current - LEO: Übersetzung im Englisch Deutsch Wörterbuch",
                "Lernen Sie die Übersetzung für Current in LEOs Wörterbuch.",
                "https://dict.leo.org/englisch-deutsch/Current",
                1.0,
            ),
            merged(
                "Lip-Bu Tan",
                "Lip-Bu Tan is chief executive officer of Intel Corporation.",
                "https://intel.com/biography/lip-bu-tan.html",
                1.0,
            ),
        ];
        penalize("who is the current CEO of Intel", &mut ceo);
        assert_eq!(ceo[1].score, 1.0, "Intel CEO bio stays unpenalized");
        assert!(
            ceo[0].score <= 0.15,
            "dictionary noise must drop: {}",
            ceo[0].score
        );

        // Negative control: explicit translation/definition query does NOT penalize dictionary.
        let mut def = vec![merged(
            "Current - LEO",
            "Übersetzung für current",
            "https://dict.leo.org/englisch-deutsch/Current",
            1.0,
        )];
        penalize("translate current to german", &mut def);
        assert_eq!(def[0].score, 1.0);

        // Regression: "undefined" must not trigger "define" and bypass dictionary penalty.
        assert!(!asks_for_definition(
            "javascript typeerror cannot read properties of undefined"
        ));
        assert!(asks_for_definition("define idempotent"));
    }
}
