//! Per-source answer cache. Only judged, nonempty answers may be replayed.

use super::{EngineResult, TaskFut, engines::AnswerClass, tasks::LaneAnswer};
use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CAP: usize = 256;
const MAX_FILE: u64 = 4 << 20;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Entry {
    written: u64,
    ttl: u64,
    quality: AnswerClass,
    hits: Vec<super::engines::Hit>,
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct LaneCache {
    entries: HashMap<String, Entry>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn path() -> std::path::PathBuf {
    crate::paths::cache_dir().join("search-lanes.json")
}

impl LaneCache {
    pub fn load() -> Self {
        if crate::config::cfg().state.no_disk_state {
            return Self::default();
        }
        let path = path();
        if !std::fs::metadata(&path).is_ok_and(|m| m.len() <= MAX_FILE) {
            return Self::default();
        }
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Prune expired/excess entries and clone a snapshot for disk persistence
    /// so the caller can release the mutex before JSON serialization & I/O.
    pub fn snapshot_for_save(&mut self) -> Option<Self> {
        let time = now();
        self.entries.retain(|_, e| valid(e, time));
        while self.entries.len() > CAP {
            let Some(key) = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.written)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.entries.remove(&key);
        }
        if crate::config::cfg().state.no_disk_state {
            return None;
        }
        Some(self.clone())
    }

    /// Persist a previously snapshotted cache to disk atomically (no lock held).
    pub fn write_snapshot(&self) {
        if crate::config::cfg().state.no_disk_state {
            return;
        }
        let path = path();
        if let Ok(bytes) = serde_json::to_vec(self)
            && bytes.len() as u64 <= MAX_FILE
        {
            let _ = crate::config::write_private_atomic(&path, &bytes);
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn contains(
        &self,
        source: &str,
        query: &str,
        intent: super::intent::Intent,
        lang: &str,
    ) -> bool {
        self.contains_key(&lane_key(source, intent, lang, query))
    }

    pub(super) fn contains_key(&self, key: &str) -> bool {
        self.entries
            .get(key)
            .is_some_and(|entry| valid(entry, now()))
    }

    pub fn counts(&self) -> (usize, usize) {
        (
            self.entries.len(),
            self.entries.values().filter(|e| valid(e, now())).count(),
        )
    }
}

pub(super) fn lane_key(
    source: &str,
    intent: super::intent::Intent,
    lang: &str,
    query: &str,
) -> String {
    format!("{source}|{}|lang={lang}|{query}", intent.code())
}

/// Some engines receive a stripped or expanded query. Hits have already
/// been judged against the original constraints, so both inputs matter.
/// Length-prefix the original because either string may contain separators.
pub(super) fn engine_key(
    source: &str,
    intent: super::intent::Intent,
    lang: &str,
    original: &str,
    sent: &str,
) -> String {
    format!(
        "engine|{source}|{}|lang={lang}|{}:{original}{sent}",
        intent.code(),
        original.len()
    )
}

pub(super) const NEWS_TTL: Duration = Duration::from_secs(120);

fn valid(entry: &Entry, time: u64) -> bool {
    entry.quality == AnswerClass::Answered
        && !entry.hits.is_empty()
        && time
            .checked_sub(entry.written)
            .is_some_and(|age| age < entry.ttl)
}

/// The exact query and effective language are part of the key: scoped,
/// excluded, quoted, and cross-language queries never borrow another
/// question's answer. TTL follows the source class.
pub(super) async fn run(
    cache: &std::sync::Mutex<LaneCache>,
    key: String,
    source: String,
    query: &str,
    intent: super::intent::Intent,
    future: TaskFut<'_>,
) -> (String, EngineResult) {
    {
        let guard = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = guard.entries.get(&key).filter(|e| valid(e, now())) {
            return (
                source,
                Ok(LaneAnswer {
                    hits: entry.hits.clone(),
                    items: entry.hits.len(),
                    ms: 0,
                    egress: "cache".into(),
                    engine_lane: false,
                    instant: None,
                    class: entry.quality,
                    requests: 0,
                    cache_age: Some(Duration::from_secs(now().saturating_sub(entry.written))),
                }),
            );
        }
    }
    let (label, answer) = future.await;
    if let Ok(answer) = &answer
        && answer.class == AnswerClass::Answered
        && !answer.hits.is_empty()
    {
        let ttl = if super::news::wants_news(query, intent) {
            NEWS_TTL.as_secs()
        } else if matches!(
            source.as_str(),
            "docs" | "registry" | "crates" | "npm" | "pypi"
        ) {
            86_400
        } else {
            super::cache_ttl(intent, query).as_secs()
        };
        cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entries
            .insert(
                key,
                Entry {
                    written: now(),
                    ttl,
                    quality: answer.class,
                    hits: answer.hits.clone(),
                },
            );
    }
    (label, answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stripped_and_expanded_queries_keep_their_original_scope() {
        use super::super::query::{compile, for_engine};
        let key =
            |query, sent| engine_key("ddg", super::super::intent::Intent::Web, "en", query, sent);
        let a = "rust site:docs.rs";
        let b = "rust site:rust-lang.org";
        let sent = for_engine(&compile(a), "ddg");
        assert_eq!(sent, for_engine(&compile(b), "ddg"));
        assert_ne!(key(a, &sent), key(b, &sent));
        assert_ne!(key(a, &sent), key(a, "rust site:docs.rs"));
        assert_ne!(key("a", "bc"), key("ab", "c"));
    }

    #[tokio::test]
    async fn only_answered_entries_inside_their_own_ttl_are_replayable() {
        let mut entry = Entry {
            written: 100,
            ttl: 120,
            quality: AnswerClass::Answered,
            hits: vec![super::super::engines::Hit {
                title: "Example".into(),
                url: "https://example.com/a".into(),
                snippet: "Evidence".into(),
                rank: 1,
                published: None,
            }],
        };
        assert!(valid(&entry, 219));
        assert!(!valid(&entry, 220));
        assert!(!valid(&entry, 99));
        for quality in [AnswerClass::Thin, AnswerClass::Junk, AnswerClass::Empty] {
            entry.quality = quality;
            assert!(!valid(&entry, 101));
        }
        entry.quality = AnswerClass::Answered;
        entry.hits.clear();
        assert!(!valid(&entry, 101));
        entry.written = now();
        entry.hits.push(super::super::engines::Hit {
            title: "English weather".into(),
            url: "https://example.com/a".into(),
            snippet: "English evidence".into(),
            rank: 0,
            published: None,
        });
        let query = "日本語の天気";
        let intent = super::super::intent::Intent::Web;
        let cache = std::sync::Mutex::new(LaneCache::default());
        cache
            .lock()
            .unwrap()
            .entries
            .insert(lane_key("bing", intent, "en", query), entry);
        assert!(
            cache.lock().unwrap().contains("bing", query, intent, "en"),
            "an answered entry is replayable regardless of the script of its hits"
        );
        assert!(
            !cache
                .lock()
                .unwrap()
                .contains("bing", query, intent, "fr-FR"),
            "different languages must never cross-poison lane_cache"
        );
    }
}
