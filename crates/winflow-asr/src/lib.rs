//! Selective offline TinyASR model management, streaming engine, and Hinglish post-processing.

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

pub mod catalog;
pub mod catalog_all;
pub mod engine;
pub mod hinglish;
pub mod postprocess;

pub use catalog::{
    MAX_UNCOMPRESSED_MODEL_BYTES, ModelArtifact, ModelPaths, REQUIRED_ARTIFACTS,
    all_unpacked_present, constant_time_hex_eq, gunzip_file, missing_artifacts, sha256_hex,
};
pub use engine::{AsrCommand, AsrEngine, AsrWorkerEvent, ModelsLoadState};
pub use hinglish::devanagari_to_roman;
pub use postprocess::{clean_punctuation_spacing, format_transcript, join_words};

use winflow_core::LanguageMode;

/// Returns the TinyASR engine ABI version linked in this build.
pub fn tinyasr_engine_version() -> u32 {
    tinyasr::version()
}

/// Maps a user-facing language mode to its primary TinyASR model pack & language code.
pub fn primary_model_and_code(mode: LanguageMode) -> (&'static str, &'static str) {
    match mode {
        LanguageMode::Auto => ("en-ru-uk + hi-mr-ur", "auto"),
        LanguageMode::English => ("en-ru-uk.tzf", "en"),
        LanguageMode::Hindi => ("hi-mr-ur.tzf", "hi-Deva"),
        LanguageMode::Hinglish => ("hi-mr-ur.tzf", "hi"),
    }
}
