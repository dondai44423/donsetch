//! Page history (v3): fingerprints and diff for re-fetches.
//!
//! Every successful fetch records a knowledge fingerprint : the
//! sha256 of the full pre-pagination markdown. Re-fetching a URL
//! the agent has seen before answers "did this change?" honestly:
//!
//! - `unchanged` : same fingerprint; with `since_last=true` the
//!   result collapses to a one-line verdict.
//! - `changed`/`rewritten` : section-level delta report (added /
//!   removed / changed sections) alongside (or, with since_last,
//!   instead of) the fresh content.
//!
//! The store keeps bounded previous markdown (up to 64KB per URL,
//! text budget 4MB total) so diffs are real, not just verdicts.
//! File: ~/.cache/donsetch/page-history.json (atomic writes).

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const MAX_URLS: usize = 512;
/// Per-URL stored previous markdown cap.
const PER_TEXT_CAP: usize = 64 * 1024;
/// Total stored text budget across all entries.
const TEXT_BUDGET: usize = 4 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
pub struct PageRecord {
    pub fingerprint: String,
    pub at: u64,
    pub total_chars: usize,
    pub title: Option<String>,
    /// Previous markdown (capped) for real diffs. Entries evicted
    /// from the text budget keep fingerprints only.
    #[serde(default)]
    pub text: Option<String>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn path() -> PathBuf {
    crate::paths::cache_dir().join("page-history.json")
}

/// The page-history store. Loaded once into the Daemon.
#[derive(Default, Serialize, Deserialize)]
pub struct PageHistory {
    entries: HashMap<String, PageRecord>,
}

impl PageHistory {
    pub fn load() -> Self {
        let bytes = match std::fs::read(path()) {
            Ok(b) => b,
            Err(_) => return Self::default(),
        };
        let mut p: Self = serde_json::from_slice(&bytes).unwrap_or_default();
        // Older stores could contain only the beginning of a document.
        for record in p.entries.values_mut() {
            if record
                .text
                .as_ref()
                .is_some_and(|s| s.len() > PER_TEXT_CAP || s.len() < record.total_chars)
            {
                record.text = None;
            }
        }
        p
    }

    /// Fingerprint of normalized full markdown: whitespace-tail
    /// trimmed (renderers differ on trailing newlines), sha256
    /// first 12 hex chars : enough to be collision-honest for
    /// change detection, short enough to show agents.
    pub fn fingerprint(markdown: &str) -> String {
        use sha2::Digest;
        let norm = markdown.trim_end();
        let h = sha2::Sha256::digest(norm.as_bytes());
        h.iter().take(6).map(|b| format!("{b:02x}")).collect()
    }

    /// Record a fetch. Returns the previous record if this URL was
    /// seen before (the caller uses it to compute change status).
    pub fn record(
        &mut self,
        url: &str,
        fingerprint: &str,
        total_chars: usize,
        title: Option<&str>,
        markdown: &str,
    ) -> Option<PageRecord> {
        let prev = self.entries.remove(url);
        // An incomplete read supplies no baseline text. Preserve a complete
        // snapshot only when its neutral page fingerprint still matches.
        let text = if markdown.is_empty() {
            prev.as_ref()
                .filter(|p| p.fingerprint == fingerprint)
                .and_then(|p| p.text.clone())
        } else {
            (markdown.len() <= PER_TEXT_CAP).then(|| markdown.to_owned())
        };
        self.entries.insert(
            url.to_string(),
            PageRecord {
                fingerprint: fingerprint.to_string(),
                at: now(),
                total_chars,
                title: title.map(String::from),
                text,
            },
        );
        self.enforce_budget();
        prev
    }

    /// Cap URL count and total text. Oldest-first eviction.
    fn enforce_budget(&mut self) {
        while self.entries.len() > MAX_URLS {
            if let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, r)| r.at)
                .map(|(k, _)| k.clone())
            {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        let mut total: usize = self
            .entries
            .values()
            .map(|r| r.text.as_ref().map_or(0, |t| t.len()))
            .sum();
        while total > TEXT_BUDGET {
            // Drop text from the oldest entries first.
            let Some(oldest) = self
                .entries
                .iter()
                .filter(|(_, r)| r.text.is_some())
                .min_by_key(|(_, r)| r.at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(r) = self.entries.get_mut(&oldest)
                && let Some(t) = r.text.take()
            {
                total = total.saturating_sub(t.len());
            }
        }
    }

    /// True when the URL is on file with the same content
    /// fingerprint. Powers delta crawl: only pages whose content
    /// changed since the last crawl are returned. No TTL here: an
    /// identical hash means identical content, however old it is.
    pub fn matches_fingerprint(&self, url: &str, fingerprint: &str) -> bool {
        self.entries
            .get(url)
            .is_some_and(|r| r.fingerprint == fingerprint)
    }

    /// Was this URL fetched (and recorded) recently? Powers delta
    /// crawls: `since_last` skips pages whose fingerprint is on
    /// file from the last 24h.
    pub fn has_recent(&self, url: &str) -> bool {
        match self.entries.get(url) {
            Some(r) => now().saturating_sub(r.at) < 24 * 60 * 60,
            None => false,
        }
    }

    pub fn flush(&self) {
        let dir = crate::paths::cache_dir();
        let _ = std::fs::create_dir_all(&dir);
        let tmp = dir.join(".page-history.json.tmp");
        // Owner-only from the first byte, like the handle table: the
        // store keeps page markdown (up to 64 KB per URL), including
        // pages fetched behind a session, so a umask-default 0644
        // staging window is a leak. doctor tightens a legacy file.
        if let Ok(bytes) = serde_json::to_vec(self)
            && crate::config::write_private(&tmp, &bytes).is_ok()
        {
            let _ = std::fs::rename(&tmp, path());
        }
    }
}

// ── Section diff ─────────────────────────────────────────────

#[derive(Debug, PartialEq)]
pub enum ChangeKind {
    Unchanged,
    Minor,
    Changed,
    Rewritten,
}

impl ChangeKind {
    pub fn label(&self) -> &'static str {
        match self {
            ChangeKind::Unchanged => "unchanged",
            ChangeKind::Minor => "minor",
            ChangeKind::Changed => "changed",
            ChangeKind::Rewritten => "rewritten",
        }
    }
}

/// A named section of markdown (split on heading lines).
#[derive(PartialEq, Eq)]
struct Section {
    level: u8,
    title: String,
    body: String,
}

/// Use the same heading and code-fence boundaries as section reads.
fn split_sections(md: &str) -> Vec<Section> {
    crate::extract::view::section_bodies(md)
        .into_iter()
        .map(|(level, title, body)| Section {
            level,
            title,
            body: crate::extract::view::link_text(body)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        })
        .collect()
}

/// Produce a bounded concrete excerpt of what changed between `old` and `new`.
///
/// When the whole page is a single unheaded block (`(intro)`, e.g. JSON or
/// short dynamic endpoints like `httpbin.org/uuid`), returns the bounded new
/// content directly so the agent does not have to waste a second round-trip
/// (which on a dynamic endpoint would return a different value anyway).
/// Returns `(excerpt, truncated)`.
pub fn changed_excerpt(old: &str, new: &str, max_chars: usize) -> Option<(String, bool)> {
    let single = split_sections(old).len() == 1 && split_sections(new).len() == 1;
    excerpt(old, new, max_chars, single)
}

fn excerpt(old: &str, new: &str, max_chars: usize, single: bool) -> Option<(String, bool)> {
    let new_trimmed = new.trim();
    if new_trimmed.is_empty() {
        return None;
    }
    // Single-block document (no markdown headings): emit bounded new content
    // directly instead of an unactionable "changed: (intro)" label.
    if single {
        let mut out = String::new();
        let mut truncated = false;
        for (count, ch) in new_trimmed.chars().enumerate() {
            if count >= max_chars {
                truncated = true;
                break;
            }
            out.push(ch);
        }
        return Some((out, truncated));
    }
    // Multi-section document: include concise bounded line-level additions
    // from changed/added sections so small factual edits are immediately visible.
    let old_lines: std::collections::HashSet<&str> = old
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let mut added = Vec::new();
    let mut chars = 0usize;
    let mut truncated = false;
    for line in new.lines() {
        let t = line.trim();
        if t.is_empty() || old_lines.contains(t) {
            continue;
        }
        let line_chars = t.chars().count();
        if chars + line_chars + 3 > max_chars {
            truncated = true;
            break;
        }
        added.push(format!("+ {t}"));
        chars += line_chars + 3;
    }
    if added.is_empty() {
        return None;
    }
    Some((added.join("\n"), truncated))
}

/// Parse each document once, including for change classification and excerpts.
pub(crate) fn compare(
    old: &str,
    new: &str,
    want_excerpt: bool,
) -> (ChangeKind, Option<String>, Option<(String, bool)>) {
    let a = split_sections(old);
    let b = split_sections(new);
    let kind = classify(&a, &b);
    if kind == ChangeKind::Unchanged {
        return (kind, None, None);
    }
    let sample = if want_excerpt {
        excerpt(old, new, 2000, a.len() == 1 && b.len() == 1)
    } else {
        None
    };
    (kind, Some(delta_report(&a, &b)), sample)
}

/// Classify the overall change between old and new markdown.
pub fn classify_change(old: &str, new: &str) -> ChangeKind {
    classify(&split_sections(old), &split_sections(new))
}

fn classify(old: &[Section], new: &[Section]) -> ChangeKind {
    if old == new {
        return ChangeKind::Unchanged;
    }
    fn words(sections: &[Section]) -> std::collections::HashSet<&str> {
        sections
            .iter()
            .flat_map(|s| s.body.split_whitespace())
            .collect()
    }
    let (a, b) = (words(old), words(new));
    let inter = a.intersection(&b).count();
    let union = a.len() + b.len() - inter;
    let sim = if union == 0 {
        1.0
    } else {
        inter as f64 / union as f64
    };
    if sim > 0.90 {
        ChangeKind::Minor
    } else if sim > 0.55 {
        ChangeKind::Changed
    } else {
        ChangeKind::Rewritten
    }
}

/// A compact summary of the sections affected by a change.
pub fn section_delta_report(old: &str, new: &str) -> String {
    delta_report(&split_sections(old), &split_sections(new))
}

fn delta_report(old: &[Section], new: &[Section]) -> String {
    fn label(title: &str) -> String {
        match title.char_indices().nth(120) {
            Some((at, _)) => format!("{}…", &title[..at]),
            None => title.to_owned(),
        }
    }
    // Pair repeated headings in source order. An identical sentence under
    // a different clause is not evidence that the original clause survived.
    let mut positions = HashMap::<&str, Vec<usize>>::new();
    for (i, s) in new.iter().enumerate().rev() {
        positions.entry(&s.title).or_default().push(i);
    }
    let mut used = vec![false; new.len()];
    let mut report = Vec::new();
    for o in old {
        match positions.get_mut(o.title.as_str()).and_then(Vec::pop) {
            Some(i) => {
                used[i] = true;
                if o != &new[i] {
                    report.push(format!("changed: {}", label(&o.title)));
                }
            }
            None => report.push(format!("removed: {}", label(&o.title))),
        }
        if report.len() == 8 {
            break;
        }
    }
    for (s, _) in new
        .iter()
        .zip(used)
        .filter(|(_, used)| !used)
        .take(8 - report.len())
    {
        report.push(format!("added: {}", label(&s.title)));
    }
    if !report.is_empty() {
        report.join("; ")
    } else if old.iter().zip(new).any(|(a, b)| a.title != b.title) {
        "section order changed".into()
    } else {
        "no section-level changes detected".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_stable_and_sensitive() {
        let a = PageHistory::fingerprint("# Title\n\nBody text here.");
        let b = PageHistory::fingerprint("# Title\n\nBody text here.");
        let c = PageHistory::fingerprint("# Title\n\nBody text CHANGED.");
        let d = PageHistory::fingerprint("# Title\n\nBody text here.\n\n\n");
        assert_eq!(a, b, "same content = same fingerprint");
        assert_ne!(a, c, "different content = different fingerprint");
        assert_eq!(a, d, "trailing whitespace does not matter");
        assert_eq!(a.len(), 12);
    }

    #[test]
    fn classify_levels() {
        let body: Vec<String> = (0..40).map(|i| format!("w{i}")).collect();
        let body: Vec<&str> = body.iter().map(String::as_str).collect();
        let old = format!("# Page\n\n{}", body.join(" "));
        assert_eq!(classify_change(&old, &old), ChangeKind::Unchanged);
        // A cosmetic edit: two words different out of forty.
        let minor = old.replace("w1 ", "w1fixed ");
        assert_eq!(classify_change(&old, &minor), ChangeKind::Minor);
        // A real edit: a third of the body replaced.
        let mut changed_words = body.clone();
        for w in changed_words.iter_mut().take(14) {
            *w = "fresh";
        }
        let changed = format!("# Page\n\n{}", changed_words.join(" "));
        assert_eq!(classify_change(&old, &changed), ChangeKind::Changed);
        // A rewrite: nothing survives.
        let rewritten = format!(
            "# Page\n\n{}",
            (0..40).map(|_| "entirely").collect::<Vec<_>>().join(" ")
        );
        assert_eq!(classify_change(&old, &rewritten), ChangeKind::Rewritten);
    }

    #[test]
    fn section_delta_names_sections() {
        let old = "# Doc\n\nintro\n\n## Install\n\nrun the installer\n\n## Usage\n\ncall the api";
        let new =
            "# Doc\n\nintro\n\n## Install\n\nrun the new installer script\n\n## FAQ\n\nis it free?";
        let report = section_delta_report(old, new);
        assert!(report.contains("changed: Install"), "{report}");
        assert!(report.contains("removed: Usage"), "{report}");
        assert!(report.contains("added: FAQ"), "{report}");
    }

    #[test]
    fn a_read_with_links_and_one_without_are_the_same_page() {
        let linked = "# T\n\n## [Floods close the line](https://e.com/a)\n\nSee [the report](https://e.com/r_(pdf)) today.\n";
        let plain = "# T\n\n## Floods close the line\n\nSee the report today.\n";
        assert!(matches!(
            classify_change(linked, plain),
            ChangeKind::Unchanged
        ));
    }

    #[test]
    fn record_returns_previous_and_evicts() {
        let mut h = PageHistory::default();
        assert!(
            h.record("https://x.example/a", "aaaa", 10, Some("A"), "content a")
                .is_none()
        );
        let prev = h.record("https://x.example/a", "bbbb", 12, Some("A"), "content b");
        assert_eq!(prev.unwrap().fingerprint, "aaaa");
        // Budget eviction: fill past the text budget with fat entries.
        let fat = "x".repeat(64 * 1024);
        for i in 0..80 {
            h.record(
                &format!("https://x.example/{i}"),
                "ffff",
                fat.len(),
                None,
                &fat,
            );
        }
        let total: usize = h
            .entries
            .values()
            .map(|r| r.text.as_ref().map_or(0, |t| t.len()))
            .sum();
        assert!(
            total <= TEXT_BUDGET + PER_TEXT_CAP,
            "text budget blown: {total}"
        );
        assert!(h.entries.len() <= MAX_URLS);
    }

    #[test]
    fn matches_fingerprint_is_exact_per_url() {
        // The delta-crawl contract: a changed page must NOT match its
        // stored fingerprint, an unchanged one must, and an unseen URL
        // must never match anything. This is the RUN2/RUN3 battery
        // law: mutate leg reports the change, repeat leg reports none.
        let mut h = PageHistory::default();
        h.record("http://r/alpha/p1", "8826b1cd1035", 72, Some("p1"), "amber");
        h.record("http://r/alpha/p2", "731605c1f239", 50, Some("p2"), "two");
        assert!(h.matches_fingerprint("http://r/alpha/p1", "8826b1cd1035"));
        assert!(!h.matches_fingerprint("http://r/alpha/p1", "2e73125a552c"));
        assert!(h.matches_fingerprint("http://r/alpha/p2", "731605c1f239"));
        assert!(!h.matches_fingerprint("http://r/alpha/p3", "2e73125a552c"));
        assert!(!h.matches_fingerprint("http://r/alpha/p1", ""));
    }

    #[test]
    fn wave450_partial_reads_preserve_only_matching_full_snapshots() {
        let mut h = PageHistory::default();
        let url = "https://example.com/guide";
        h.record(url, "one", 20, None, "the full first page");
        h.record(url, "one", 4, None, "");
        let prior = h.record(url, "two", 4, None, "").unwrap();
        assert_eq!(prior.text.as_deref(), Some("the full first page"));
        let prior = h
            .record(url, "two", 25, None, "the changed complete page")
            .unwrap();
        assert!(
            prior.text.is_none(),
            "a changed partial read must not retain stale full text"
        );
    }

    #[test]
    fn changed_excerpt_returns_bounded_text_for_single_block_and_ignores_code_fence_hashes() {
        let old = "{\n  \"uuid\": \"11111111-1111-1111-1111-111111111111\"\n}\n";
        let new = "{\n  \"uuid\": \"22222222-2222-2222-2222-222222222222\"\n}\n";
        let (excerpt, truncated) = changed_excerpt(old, new, 500).expect("excerpt present");
        assert!(
            excerpt.contains("22222222"),
            "must include new UUID: {excerpt}"
        );
        assert!(!truncated);

        // Code-fence `# comment` lines must not become bogus section titles.
        let doc = "# Setup\n\n```bash\n#!/bin/bash\n# install deps\necho hi\n```\n";
        let secs = split_sections(doc);
        assert_eq!(
            secs.len(),
            2,
            "only (intro) + Setup, got {:?}",
            secs.iter().map(|s| &s.title).collect::<Vec<_>>()
        );
        assert_eq!(secs[1].title, "Setup");
    }

    #[test]
    fn fidelity_history_keeps_clause_labels_and_bodies_together() {
        let old = "# Clause 1\nAllowed\n# Clause 2\nForbidden";
        let renamed = old.replace("Clause 2", "Clause 7");
        assert_ne!(classify_change(old, &renamed), ChangeKind::Unchanged);
        let report = section_delta_report(old, &renamed);
        assert!(
            report.contains("Clause 2") && report.contains("Clause 7"),
            "{report}"
        );
        let swapped = "# Clause 1\nForbidden\n# Clause 2\nAllowed";
        let report = section_delta_report(old, swapped);
        assert!(
            report.contains("changed: Clause 1") && report.contains("changed: Clause 2"),
            "{report}"
        );
        assert_eq!(
            classify_change(old, &old.replace("Allowed", "  Allowed ")),
            ChangeKind::Unchanged
        );
    }

    #[test]
    fn fidelity_history_does_not_diff_a_prefix_as_a_whole_page() {
        let mut hist = PageHistory::default();
        let long = "λ".repeat(PER_TEXT_CAP + 1);
        hist.record("url", "before", long.len(), None, &long);
        assert!(hist.matches_fingerprint("url", "before"));
        assert!(
            hist.record("url", "after", 1, None, "x")
                .unwrap()
                .text
                .is_none()
        );
    }

    #[test]
    fn fidelity_history_heading_depth_and_bounded_labels() {
        let title = "界".repeat(500);
        let old = format!("# {title}\nOK");
        let new = format!("## {title}\nOK");
        assert_ne!(classify_change(&old, &new), ChangeKind::Unchanged);
        assert_eq!(
            section_delta_report(&old, &new),
            format!("changed: {}…", "界".repeat(120))
        );
    }

    #[test]
    fn fidelity_history_fences_and_duplicate_titles() {
        let doc =
            "# Guide\n````md\n```sh\n# inside code\n```\n````\n## Status\nopen\n## Status\npending";
        assert_eq!(split_sections(doc).len(), 4);
        let report = section_delta_report(doc, &doc.replace("pending", "closed"));
        assert_eq!(report, "changed: Status");
    }
}
