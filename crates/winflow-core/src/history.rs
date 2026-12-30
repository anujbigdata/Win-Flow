//! Dictation transcript log, productivity metrics, and search queries.

use serde::{Deserialize, Serialize};

use crate::config::LanguageMode;

/// How a finalized dictation was delivered to the user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeliveryOutcome {
    Pasted { app_name: String },
    CopiedToClipboard { reason: String },
}

/// A single completed dictation record stored in history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptEntry {
    pub id: u64,
    pub created_at_unix_ms: u64,
    pub language: LanguageMode,
    pub detected_lang_code: String,
    pub text: String,
    pub raw_text: String,
    pub duration_ms: u64,
    pub word_count: usize,
    pub wpm: u32,
    pub delivery: DeliveryOutcome,
}

/// Aggregated lifetime statistics shown in the dashboard header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistoryStats {
    pub total_dictations: usize,
    pub total_words: usize,
    pub total_speaking_ms: u64,
    pub average_wpm: u32,
    pub estimated_time_saved_secs: u64,
}

/// Persistent newest-first store of completed dictations.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryStore {
    pub next_id: u64,
    pub entries: Vec<TranscriptEntry>,
}

impl HistoryStore {
    /// Allocates the next monotonic entry ID.
    pub fn alloc_id(&mut self) -> u64 {
        self.next_id = self.next_id.saturating_add(1);
        self.next_id
    }

    /// Inserts a finalized entry at index 0 (newest first) and trims beyond `max_entries`.
    pub fn push(&mut self, mut entry: TranscriptEntry, max_entries: usize) -> u64 {
        if entry.id == 0 {
            entry.id = self.alloc_id();
        } else {
            self.next_id = self.next_id.max(entry.id);
        }
        let id = entry.id;
        self.entries.insert(0, entry);
        if max_entries > 0 && self.entries.len() > max_entries {
            self.entries.truncate(max_entries);
        }
        id
    }

    /// Removes a single entry by ID.
    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    /// Clears all saved history entries while keeping the ID counter monotonic.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Filters entries case-insensitively across transcript text, target app, and language.
    pub fn search(&self, query: &str) -> Vec<&TranscriptEntry> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return self.entries.iter().collect();
        }
        self.entries
            .iter()
            .filter(|entry| {
                entry.text.to_lowercase().contains(&q)
                    || entry.language.display_name().to_lowercase().contains(&q)
                    || match &entry.delivery {
                        DeliveryOutcome::Pasted { app_name } => {
                            app_name.to_lowercase().contains(&q)
                        }
                        DeliveryOutcome::CopiedToClipboard { reason } => {
                            reason.to_lowercase().contains(&q)
                        }
                    }
            })
            .collect()
    }

    /// Computes total dictations, words, average WPM, and time saved vs 40 WPM typing.
    pub fn stats(&self) -> HistoryStats {
        const BASELINE_TYPING_WPM: f64 = 40.0;

        let total_dictations = self.entries.len();
        let mut total_words: usize = 0;
        let mut total_speaking_ms: u64 = 0;

        for entry in &self.entries {
            total_words = total_words.saturating_add(entry.word_count);
            total_speaking_ms = total_speaking_ms.saturating_add(entry.duration_ms);
        }

        let average_wpm = compute_wpm(total_words, total_speaking_ms);
        let typing_secs = (total_words as f64 / BASELINE_TYPING_WPM) * 60.0;
        let speaking_secs = total_speaking_ms as f64 / 1000.0;
        let saved = (typing_secs - speaking_secs).max(0.0).round() as u64;

        HistoryStats {
            total_dictations,
            total_words,
            total_speaking_ms,
            average_wpm,
            estimated_time_saved_secs: saved,
        }
    }
}

/// Counts whitespace-delimited words in a transcript.
pub fn count_words(text: &str) -> usize {
    text.split_whitespace().count()
}

/// Computes words-per-minute clamped to a realistic UI display range.
pub fn compute_wpm(words: usize, duration_ms: u64) -> u32 {
    if words == 0 || duration_ms == 0 {
        return 0;
    }
    let minutes = (duration_ms as f64 / 60_000.0).max(1.0 / 60.0);
    ((words as f64 / minutes).round() as u32).min(999)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entry(text: &str, duration_ms: u64, app: &str) -> TranscriptEntry {
        let words = count_words(text);
        TranscriptEntry {
            id: 0,
            created_at_unix_ms: 1_700_000_000_000,
            language: LanguageMode::Hinglish,
            detected_lang_code: "hi".to_owned(),
            text: text.to_owned(),
            raw_text: text.to_owned(),
            duration_ms,
            word_count: words,
            wpm: compute_wpm(words, duration_ms),
            delivery: DeliveryOutcome::Pasted {
                app_name: app.to_owned(),
            },
        }
    }

    #[test]
    fn store_orders_newest_first_trims_and_computes_stats() {
        let mut store = HistoryStore::default();
        store.push(sample_entry("hello world", 1_000, "Notepad"), 2);
        store.push(
            sample_entry("aaj meeting 5 baje hai", 2_000, "VS Code"),
            2,
        );
        store.push(sample_entry("deploy build now", 1_500, "Terminal"), 2);

        assert_eq!(store.entries.len(), 2);
        assert_eq!(store.entries[0].text, "deploy build now");
        assert_eq!(store.entries[1].text, "aaj meeting 5 baje hai");

        let hits = store.search("vs code");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].word_count, 5);

        let stats = store.stats();
        assert_eq!(stats.total_dictations, 2);
        assert_eq!(stats.total_words, 8);
        assert!(stats.average_wpm > 0);
    }
}
