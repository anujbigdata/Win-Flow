//! Semantic zero-cost newtypes preventing accidental swaps between IDs, durations, and timestamps.

use std::fmt;

use serde::{Deserialize, Serialize};

macro_rules! define_u64_id {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(
            Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub u64);

        impl $name {
            pub const ZERO: Self = Self(0);

            pub const fn new(raw: u64) -> Self {
                Self(raw)
            }

            pub const fn get(self) -> u64 {
                self.0
            }

            pub const fn is_zero(self) -> bool {
                self.0 == 0
            }

            pub const fn next(self) -> Self {
                Self(self.0.saturating_add(1))
            }
        }

        impl From<u64> for $name {
            fn from(raw: u64) -> Self {
                Self(raw)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

define_u64_id!(SessionId, "Unique monotonic ASR recognition session identifier.");
define_u64_id!(DictEntryId, "Unique custom dictionary replacement rule ID.");
define_u64_id!(SnippetId, "Unique voice snippet template ID.");
define_u64_id!(TranscriptId, "Unique persisted history transcript ID.");
define_u64_id!(DurationMs, "Elapsed audio or speech duration in milliseconds.");
define_u64_id!(UnixMs, "Unix epoch wall-clock timestamp in milliseconds.");
