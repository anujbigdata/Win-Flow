//! Pure domain state machine, settings, history, and custom dictionary for Win-Flow.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

pub mod config;
pub mod dictionary;
pub mod history;
pub mod ids;
pub mod machine;
pub mod storage;

pub use config::{
    AppSettings, CapsLockMode, GpuPreference, HinglishScript, HudPosition, InjectionMethod,
    LanguageMode, ThemePreference, default_enabled_languages,
};
pub use dictionary::{DictionaryEntry, DictionaryStore, SnippetEntry};
pub use history::{
    AppUsageBucket, DayActivityBucket, DeliveryOutcome, HistoryStats, HistoryStore,
    InsightsReport, LanguageUsageBucket, TranscriptEntry, compute_wpm, count_words,
};
pub use ids::{DictEntryId, DurationMs, SessionId, SnippetId, TranscriptId, UnixMs};
pub use machine::{
    DictationMachine, FocusTarget, HudPresentation, MachineEffect, MachineInput, ToastKind,
};
pub use storage::{AppPaths, load_json_or_default, save_json_pretty, write_atomic};
