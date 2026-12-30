//! Pure domain state machine, settings, history, and custom dictionary for Win-Flow.

#![forbid(unsafe_code)]

pub mod config;
pub mod dictionary;
pub mod history;
pub mod machine;
pub mod storage;

pub use config::{
    AppSettings, CapsLockMode, GpuPreference, HinglishScript, HudPosition, InjectionMethod,
    LanguageMode, ThemePreference,
};
pub use dictionary::{DictionaryEntry, DictionaryStore, SnippetEntry};
pub use history::{
    DeliveryOutcome, HistoryStats, HistoryStore, TranscriptEntry, compute_wpm, count_words,
};
pub use machine::{
    DictationMachine, FocusTarget, HudPresentation, MachineEffect, MachineInput, ToastKind,
};
pub use storage::{AppPaths, load_json_or_default, save_json_pretty, write_atomic};
