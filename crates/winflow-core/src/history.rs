//! Dictation transcript log, productivity metrics, and search queries.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::config::LanguageMode;
use crate::ids::{DurationMs, TranscriptId, UnixMs};

const MS_PER_DAY: u64 = 86_400_000;
const HEATMAP_DAYS: u64 = 84;

/// Maximum history entries persisted regardless of caller input.
pub const MAX_HISTORY_ENTRIES: usize = 5000;

/// How a finalized dictation was delivered to the user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeliveryOutcome {
    Pasted { app_name: String },
    CopiedToClipboard { reason: String },
}

/// A single completed dictation record stored in history (`Debug` redacts user text).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptEntry {
    pub id: TranscriptId,
    pub created_at_unix_ms: UnixMs,
    pub language: LanguageMode,
    pub detected_lang_code: String,
    pub text: String,
    pub raw_text: String,
    pub duration_ms: DurationMs,
    pub word_count: usize,
    pub wpm: u32,
    pub delivery: DeliveryOutcome,
}

impl fmt::Debug for TranscriptEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TranscriptEntry")
            .field("id", &self.id)
            .field("created_at_unix_ms", &self.created_at_unix_ms)
            .field("language", &self.language)
            .field("detected_lang_code", &self.detected_lang_code)
            .field("text_chars", &self.text.chars().count())
            .field("raw_text", &"[REDACTED]")
            .field("duration_ms", &self.duration_ms)
            .field("word_count", &self.word_count)
            .field("wpm", &self.wpm)
            .field("delivery", &self.delivery)
            .finish()
    }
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

/// Per-target application breakdown derived locally from recorded delivery outcomes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppUsageBucket {
    pub app_name: String,
    pub sessions: usize,
    pub words: usize,
}

/// Per-language usage breakdown across English, Hindi, Hinglish, and Auto mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LanguageUsageBucket {
    pub language: LanguageMode,
    pub sessions: usize,
    pub words: usize,
}

/// Single UTC calendar day activity cell used in the 12-week Insights heatmap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DayActivityBucket {
    pub day_index_utc: u64,
    pub sessions: usize,
    pub words: usize,
    pub is_today: bool,
}

/// Purely local offline Insights report computed deterministically from [`HistoryStore`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InsightsReport {
    pub stats: HistoryStats,
    pub peak_wpm: u32,
    pub current_streak_days: u32,
    pub longest_streak_days: u32,
    pub pasted_count: usize,
    pub clipboard_fallback_count: usize,
    pub heatmap_days: Vec<DayActivityBucket>,
    pub app_breakdown: Vec<AppUsageBucket>,
    pub language_breakdown: Vec<LanguageUsageBucket>,
}

/// Persistent newest-first store of completed dictations.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryStore {
    pub next_id: TranscriptId,
    pub entries: Vec<TranscriptEntry>,
}

impl HistoryStore {
    /// Allocates the next monotonic entry ID.
    pub fn alloc_id(&mut self) -> TranscriptId {
        self.next_id = self.next_id.next();
        self.next_id
    }

    /// Trims entries loaded from disk to `[1, MAX_HISTORY_ENTRIES]` safely.
    pub fn enforce_cap(&mut self, max_entries: usize) {
        let cap = max_entries.clamp(1, MAX_HISTORY_ENTRIES);
        if self.entries.len() > cap {
            self.entries.truncate(cap);
        }
    }

    /// Inserts a finalized entry at index 0 (newest first) and trims beyond `max_entries`.
    pub fn push(&mut self, mut entry: TranscriptEntry, max_entries: usize) -> TranscriptId {
        if entry.id.is_zero() {
            entry.id = self.alloc_id();
        } else if entry.id > self.next_id {
            self.next_id = entry.id;
        }
        let id = entry.id;
        self.entries.insert(0, entry);
        self.enforce_cap(max_entries);
        id
    }

    /// Removes a single entry by ID.
    pub fn remove(&mut self, id: TranscriptId) -> bool {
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
            total_speaking_ms = total_speaking_ms.saturating_add(entry.duration_ms.get());
        }

        let average_wpm = compute_wpm(total_words, DurationMs::new(total_speaking_ms));
        let typing_secs = (total_words as f64 / BASELINE_TYPING_WPM) * 60.0;
        let speaking_secs = total_speaking_ms as f64 / 1000.0;
        let saved = saturating_f64_to_u64((typing_secs - speaking_secs).max(0.0).round());

        HistoryStats {
            total_dictations,
            total_words,
            total_speaking_ms,
            average_wpm,
            estimated_time_saved_secs: saved,
        }
    }

    /// Computes purely local offline usage analytics, streaks, app breakdown, and an
    /// 84-day (12-week, Sun–Sat aligned) activity heatmap from recorded history entries.
    pub fn insights(&self, now_unix_ms: u64) -> InsightsReport {
        let stats = self.stats();
        let today_day = now_unix_ms / MS_PER_DAY;

        let mut peak_wpm: u32 = 0;
        let mut pasted_count: usize = 0;
        let mut clipboard_fallback_count: usize = 0;

        let mut app_totals: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        let mut lang_totals: [(usize, usize); 4] = [(0, 0); 4];
        let mut day_totals: BTreeMap<u64, (usize, usize)> = BTreeMap::new();
        let mut active_days: BTreeSet<u64> = BTreeSet::new();

        for entry in &self.entries {
            peak_wpm = peak_wpm.max(entry.wpm);

            match &entry.delivery {
                DeliveryOutcome::Pasted { app_name } => {
                    pasted_count = pasted_count.saturating_add(1);
                    let label = if app_name.trim().is_empty() {
                        "Active Editor".to_owned()
                    } else {
                        app_name.clone()
                    };
                    let slot = app_totals.entry(label).or_insert((0, 0));
                    slot.0 = slot.0.saturating_add(1);
                    slot.1 = slot.1.saturating_add(entry.word_count);
                }
                DeliveryOutcome::CopiedToClipboard { .. } => {
                    clipboard_fallback_count = clipboard_fallback_count.saturating_add(1);
                    let slot = app_totals
                        .entry("Clipboard (No Input)".to_owned())
                        .or_insert((0, 0));
                    slot.0 = slot.0.saturating_add(1);
                    slot.1 = slot.1.saturating_add(entry.word_count);
                }
            }

            let lang_slot_idx = match entry.language {
                LanguageMode::Auto => 0,
                LanguageMode::English => 1,
                LanguageMode::Hindi => 2,
                LanguageMode::Hinglish => 3,
            };
            if let Some(slot) = lang_totals.get_mut(lang_slot_idx) {
                slot.0 = slot.0.saturating_add(1);
                slot.1 = slot.1.saturating_add(entry.word_count);
            }

            let ts = entry.created_at_unix_ms.get();
            if ts > 0 {
                let day = ts / MS_PER_DAY;
                active_days.insert(day);
                let slot = day_totals.entry(day).or_insert((0, 0));
                slot.0 = slot.0.saturating_add(1);
                slot.1 = slot.1.saturating_add(entry.word_count);
            }
        }

        let (current_streak_days, longest_streak_days) =
            compute_streaks(&active_days, today_day);

        // Align grid end to Saturday of today's week so rows consistently read Sun..Sat.
        let end_day = if now_unix_ms > 0 {
            let today_dow = (today_day + 4) % 7; // 0 = Sun, 6 = Sat
            today_day.saturating_add(6 - today_dow)
        } else {
            6
        };
        let start_day = end_day.saturating_sub(HEATMAP_DAYS - 1);
        let mut heatmap_days = Vec::with_capacity(usize::try_from(HEATMAP_DAYS).unwrap_or(84));
        for offset in 0..HEATMAP_DAYS {
            let day = start_day.saturating_add(offset);
            let (sessions, words) = day_totals.get(&day).copied().unwrap_or((0, 0));
            heatmap_days.push(DayActivityBucket {
                day_index_utc: day,
                sessions,
                words,
                is_today: now_unix_ms > 0 && day == today_day,
            });
        }

        let mut app_breakdown: Vec<AppUsageBucket> = app_totals
            .into_iter()
            .map(|(app_name, (sessions, words))| AppUsageBucket {
                app_name,
                sessions,
                words,
            })
            .collect();
        app_breakdown.sort_by(|a, b| {
            b.words
                .cmp(&a.words)
                .then_with(|| b.sessions.cmp(&a.sessions))
                .then_with(|| a.app_name.cmp(&b.app_name))
        });

        let modes = [
            LanguageMode::Auto,
            LanguageMode::English,
            LanguageMode::Hindi,
            LanguageMode::Hinglish,
        ];
        let mut language_breakdown = Vec::with_capacity(modes.len());
        for (idx, mode) in modes.into_iter().enumerate() {
            if let Some(&(sessions, words)) = lang_totals.get(idx)
                && sessions > 0
            {
                language_breakdown.push(LanguageUsageBucket {
                    language: mode,
                    sessions,
                    words,
                });
            }
        }

        InsightsReport {
            stats,
            peak_wpm,
            current_streak_days,
            longest_streak_days,
            pasted_count,
            clipboard_fallback_count,
            heatmap_days,
            app_breakdown,
            language_breakdown,
        }
    }
}

fn compute_streaks(active_days: &BTreeSet<u64>, today_day: u64) -> (u32, u32) {
    if active_days.is_empty() {
        return (0, 0);
    }

    let mut longest: u32 = 0;
    let mut run: u32 = 0;
    let mut prev: Option<u64> = None;

    for &day in active_days {
        if prev.is_some_and(|p| day == p.saturating_add(1)) {
            run = run.saturating_add(1);
        } else {
            run = 1;
        }
        longest = longest.max(run);
        prev = Some(day);
    }

    // Active streak stays alive if the user spoke today or yesterday.
    let anchor = if active_days.contains(&today_day) {
        Some(today_day)
    } else if today_day > 0 && active_days.contains(&(today_day - 1)) {
        Some(today_day - 1)
    } else {
        None
    };

    let mut current: u32 = 0;
    if let Some(mut day) = anchor {
        while active_days.contains(&day) {
            current = current.saturating_add(1);
            if day == 0 {
                break;
            }
            day -= 1;
        }
    }

    (current, longest)
}

#[allow(clippy::cast_possible_truncation)]
fn saturating_f64_to_u64(val: f64) -> u64 {
    if !val.is_finite() || val <= 0.0 {
        0
    } else if val >= u64::MAX as f64 {
        u64::MAX
    } else {
        val as u64
    }
}

#[allow(clippy::cast_possible_truncation)]
fn saturating_f64_to_u32(val: f64) -> u32 {
    if !val.is_finite() || val <= 0.0 {
        0
    } else if val >= u32::MAX as f64 {
        u32::MAX
    } else {
        val as u32
    }
}

/// Counts whitespace-delimited words in a transcript.
pub fn count_words(text: &str) -> usize {
    text.split_whitespace().count()
}

/// Computes words-per-minute clamped to a realistic UI display range.
pub fn compute_wpm(words: usize, duration: DurationMs) -> u32 {
    let ms = duration.get();
    if words == 0 || ms == 0 {
        return 0;
    }
    let minutes = (ms as f64 / 60_000.0).max(1.0 / 60.0);
    saturating_f64_to_u32((words as f64 / minutes).round()).min(999)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entry(text: &str, duration_ms: u64, app: &str) -> TranscriptEntry {
        let words = count_words(text);
        let dur = DurationMs::new(duration_ms);
        TranscriptEntry {
            id: TranscriptId::ZERO,
            created_at_unix_ms: UnixMs::new(1_700_000_000_000),
            language: LanguageMode::Hinglish,
            detected_lang_code: "hi".to_owned(),
            text: text.to_owned(),
            raw_text: text.to_owned(),
            duration_ms: dur,
            word_count: words,
            wpm: compute_wpm(words, dur),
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
        assert!(!format!("{:?}", store.entries[0]).contains("deploy build now"));

        let hits = store.search("vs code");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].word_count, 5);

        let stats = store.stats();
        assert_eq!(stats.total_dictations, 2);
        assert_eq!(stats.total_words, 8);
        assert!(stats.average_wpm > 0);
    }

    #[test]
    fn zero_max_entries_still_bounds_history_size() {
        let mut store = HistoryStore::default();
        store.push(sample_entry("first", 1_000, "Notepad"), 0);
        store.push(sample_entry("second", 1_000, "Notepad"), 0);
        assert_eq!(store.entries.len(), 1);
        assert_eq!(store.entries[0].text, "second");
    }

    #[test]
    fn insights_computes_streaks_heatmap_and_app_breakdown() {
        let mut store = HistoryStore::default();
        let day_100 = 100 * MS_PER_DAY + 3_600_000;
        let day_101 = 101 * MS_PER_DAY + 3_600_000;
        let day_102 = 102 * MS_PER_DAY + 3_600_000;

        let mut e1 = sample_entry("hello vscode", 1_200, "VS Code");
        e1.created_at_unix_ms = UnixMs::new(day_100);
        e1.language = LanguageMode::English;
        store.push(e1, 50);

        let mut e2 = sample_entry("aaj call schedule hai please", 1_500, "Notepad");
        e2.created_at_unix_ms = UnixMs::new(day_101);
        e2.language = LanguageMode::Hinglish;
        store.push(e2, 50);

        let mut e3 = sample_entry("clipboard fallback test words", 1_800, "Desktop");
        e3.created_at_unix_ms = UnixMs::new(day_102);
        e3.delivery = DeliveryOutcome::CopiedToClipboard {
            reason: "Desktop".to_owned(),
        };
        store.push(e3, 50);

        let report = store.insights(day_102);
        assert_eq!(report.current_streak_days, 3);
        assert_eq!(report.longest_streak_days, 3);
        assert_eq!(report.pasted_count, 2);
        assert_eq!(report.clipboard_fallback_count, 1);
        assert_eq!(report.heatmap_days.len(), 84);
        assert!(report.heatmap_days.iter().any(|d| d.is_today && d.words == 4));
        assert_eq!(report.app_breakdown.len(), 3);
        assert_eq!(
            report.app_breakdown.first().map(|a| a.app_name.as_str()),
            Some("Notepad")
        );
    }
}
