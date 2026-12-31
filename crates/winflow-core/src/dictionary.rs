//! Custom vocabulary replacements, voice snippets, and TinyASR context phrase helpers.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::ids::{DictEntryId, SnippetId};

pub const MAX_DICTIONARY_ENTRIES: usize = 2_000;
pub const MAX_SNIPPETS: usize = 1_000;
pub const MAX_PHRASE_CHARS: usize = 256;
pub const MAX_EXPANSION_CHARS: usize = 8_192;

/// A vocabulary replacement rule (also exported as a TinyASR hotword context phrase).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DictionaryEntry {
    pub id: DictEntryId,
    pub spoken: String,
    pub replacement: String,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// A voice snippet that expands a spoken trigger phrase into a longer template (`Debug` redacts
/// expansion templates so secrets/emails aren't leaked to logs).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnippetEntry {
    pub id: SnippetId,
    pub trigger: String,
    pub expansion: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl fmt::Debug for SnippetEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SnippetEntry")
            .field("id", &self.id)
            .field("trigger", &self.trigger)
            .field("expansion_chars", &self.expansion.chars().count())
            .field("enabled", &self.enabled)
            .finish()
    }
}

fn default_true() -> bool {
    true
}

/// Persistent personal dictionary and snippet collection.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DictionaryStore {
    pub next_id: u64,
    pub entries: Vec<DictionaryEntry>,
    pub snippets: Vec<SnippetEntry>,
}

impl DictionaryStore {
    /// Truncates loaded entries/snippets and strips dangerous control chars safely.
    pub fn sanitize(&mut self) {
        self.entries.truncate(MAX_DICTIONARY_ENTRIES);
        self.snippets.truncate(MAX_SNIPPETS);
        for entry in &mut self.entries {
            entry.spoken = sanitize_user_text(&entry.spoken, MAX_PHRASE_CHARS, false).trim().to_owned();
            entry.replacement =
                sanitize_user_text(&entry.replacement, MAX_PHRASE_CHARS, false).trim().to_owned();
        }
        self.entries
            .retain(|e| !e.spoken.is_empty() && !e.replacement.is_empty());

        for snip in &mut self.snippets {
            snip.trigger = sanitize_user_text(&snip.trigger, MAX_PHRASE_CHARS, false).trim().to_owned();
            snip.expansion = sanitize_user_text(&snip.expansion, MAX_EXPANSION_CHARS, true);
        }
        self.snippets
            .retain(|s| !s.trigger.is_empty() && !s.expansion.is_empty());
    }

    pub fn add_entry(
        &mut self,
        spoken: impl Into<String>,
        replacement: impl Into<String>,
        case_sensitive: bool,
    ) -> DictEntryId {
        if self.entries.len() >= MAX_DICTIONARY_ENTRIES {
            return DictEntryId::ZERO;
        }
        let spoken_clean = sanitize_user_text(&spoken.into(), MAX_PHRASE_CHARS, false)
            .trim()
            .to_owned();
        let repl_clean = sanitize_user_text(&replacement.into(), MAX_PHRASE_CHARS, false)
            .trim()
            .to_owned();
        if spoken_clean.is_empty() || repl_clean.is_empty() {
            return DictEntryId::ZERO;
        }
        let id = DictEntryId::new(self.alloc_raw_id());
        self.entries.push(DictionaryEntry {
            id,
            spoken: spoken_clean,
            replacement: repl_clean,
            case_sensitive,
            enabled: true,
        });
        id
    }

    pub fn add_snippet(
        &mut self,
        trigger: impl Into<String>,
        expansion: impl Into<String>,
    ) -> SnippetId {
        if self.snippets.len() >= MAX_SNIPPETS {
            return SnippetId::ZERO;
        }
        let trigger_clean = sanitize_user_text(&trigger.into(), MAX_PHRASE_CHARS, false)
            .trim()
            .to_owned();
        let exp_clean = sanitize_user_text(&expansion.into(), MAX_EXPANSION_CHARS, true);
        if trigger_clean.is_empty() || exp_clean.is_empty() {
            return SnippetId::ZERO;
        }
        let id = SnippetId::new(self.alloc_raw_id());
        self.snippets.push(SnippetEntry {
            id,
            trigger: trigger_clean,
            expansion: exp_clean,
            enabled: true,
        });
        id
    }

    pub fn remove_entry(&mut self, id: DictEntryId) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    pub fn remove_snippet(&mut self, id: SnippetId) -> bool {
        let before = self.snippets.len();
        self.snippets.retain(|s| s.id != id);
        self.snippets.len() != before
    }

    pub fn toggle_entry(&mut self, id: DictEntryId) -> bool {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) {
            entry.enabled = !entry.enabled;
            return true;
        }
        false
    }

    pub fn toggle_snippet(&mut self, id: SnippetId) -> bool {
        if let Some(snippet) = self.snippets.iter_mut().find(|s| s.id == id) {
            snippet.enabled = !snippet.enabled;
            return true;
        }
        false
    }

    /// Returns unique enabled target phrases for `tinyasr::Session::set_context_phrases`.
    pub fn context_phrases(&self) -> Vec<String> {
        let mut phrases = Vec::new();
        for entry in self.entries.iter().filter(|e| e.enabled) {
            push_unique(&mut phrases, &entry.replacement);
            push_unique(&mut phrases, &entry.spoken);
        }
        for snippet in self.snippets.iter().filter(|s| s.enabled) {
            push_unique(&mut phrases, &snippet.trigger);
        }
        phrases
    }

    /// Applies snippet expansion (whole-utterance match) and word-boundary dictionary rules.
    pub fn apply(&self, raw: &str) -> String {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return String::new();
        }

        let normalized_trigger = strip_trailing_sentence_punct(trimmed);
        for snippet in self.snippets.iter().filter(|s| s.enabled && !s.trigger.is_empty()) {
            if eq_ignore_case_unicode(normalized_trigger, snippet.trigger.trim()) {
                return sanitize_user_text(&snippet.expansion, MAX_EXPANSION_CHARS, true);
            }
        }

        let mut out = trimmed.to_owned();
        for entry in self.entries.iter().filter(|e| e.enabled && !e.spoken.is_empty()) {
            out = replace_whole_phrase(&out, &entry.spoken, &entry.replacement, entry.case_sensitive);
        }
        sanitize_user_text(&out, MAX_EXPANSION_CHARS, true)
    }

    fn alloc_raw_id(&mut self) -> u64 {
        self.next_id = self.next_id.saturating_add(1);
        self.next_id
    }
}

/// Strips ASCII/Unicode C0/C1 control characters and directional spoofing marks while keeping
/// safe newlines/tabs when `allow_multiline` is true.
pub fn sanitize_user_text(raw: &str, max_chars: usize, allow_multiline: bool) -> String {
    raw.chars()
        .filter(|&c| {
            if matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}') {
                return false;
            }
            if c.is_control() {
                allow_multiline && matches!(c, '\n' | '\t')
            } else {
                true
            }
        })
        .take(max_chars)
        .collect()
}

fn push_unique(out: &mut Vec<String>, candidate: &str) {
    let trimmed = candidate.trim();
    if trimmed.is_empty() || out.iter().any(|existing| existing == trimmed) {
        return;
    }
    out.push(trimmed.to_owned());
}

fn strip_trailing_sentence_punct(s: &str) -> &str {
    s.trim_end_matches(['.', '!', '?', '।', ',', ';', ':', ' '])
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric()
        || ('\u{0900}'..='\u{0903}').contains(&c)
        || ('\u{093A}'..='\u{094F}').contains(&c)
        || ('\u{0951}'..='\u{0957}').contains(&c)
        || ('\u{0962}'..='\u{0963}').contains(&c)
}

fn eq_ignore_case_unicode(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

/// Replaces `needle` at word boundaries using checked `.get(...)` slicing without panicking.
fn replace_whole_phrase(
    haystack: &str,
    needle: &str,
    replacement: &str,
    case_sensitive: bool,
) -> String {
    let needle_len = needle.chars().count();
    if needle_len == 0 {
        return haystack.to_owned();
    }

    let boundaries: Vec<(usize, char)> = haystack.char_indices().collect();
    let mut result = String::with_capacity(haystack.len());
    let mut i = 0usize;

    while let Some(&(start_byte, ch)) = boundaries.get(i) {
        let prev_is_word = i
            .checked_sub(1)
            .and_then(|prev| boundaries.get(prev))
            .is_some_and(|&(_, prev_ch)| is_word_char(prev_ch));

        let end_idx = i.checked_add(needle_len);
        if !prev_is_word
            && let Some(end_pos) = end_idx
            && end_pos <= boundaries.len()
        {
            let next_boundary = boundaries.get(end_pos);
            let end_byte = next_boundary.map_or(haystack.len(), |&(b, _)| b);
            let next_is_word = next_boundary.is_some_and(|&(_, next_ch)| is_word_char(next_ch));

            if !next_is_word
                && let Some(candidate) = haystack.get(start_byte..end_byte)
            {
                let matched = if case_sensitive {
                    candidate == needle
                } else {
                    eq_ignore_case_unicode(candidate, needle)
                };
                if matched {
                    result.push_str(replacement);
                    i = end_pos;
                    continue;
                }
            }
        }

        result.push(ch);
        i = i.saturating_add(1);
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictionary_respects_word_boundaries_for_latin_and_devanagari() {
        let mut store = DictionaryStore::default();
        store.add_entry("win flow", "Win-Flow", false);
        store.add_entry("window", "WindowApp", false);
        store.add_entry("हिंदी", "हिन्दी", false);

        assert_eq!(store.apply("Use win flow daily."), "Use Win-Flow daily.");
        assert_eq!(
            store.apply("windows stay open; window closes."),
            "windows stay open; WindowApp closes."
        );
        assert_eq!(store.apply("मेरी हिंदी अच्छी है।"), "मेरी हिन्दी अच्छी है।");
    }

    #[test]
    fn snippet_expands_even_with_asr_trailing_punctuation() {
        let mut store = DictionaryStore::default();
        store.add_snippet("my email", "anuj@example.com");

        assert_eq!(store.apply("My email."), "anuj@example.com");
        assert_eq!(store.apply("Send to my email."), "Send to my email.");
        assert!(!format!("{:?}", store.snippets[0]).contains("anuj@example.com"));
    }

    #[test]
    fn strips_bidi_and_control_injection_from_snippets() {
        let mut store = DictionaryStore::default();
        store.add_snippet("hack", "ok\x00\u{202E}bad\x1b[31m\nnext");
        assert_eq!(store.apply("hack"), "okbad[31m\nnext");
    }

    #[test]
    fn context_phrases_deduplicates_enabled_entries() {
        let mut store = DictionaryStore::default();
        let id = store.add_entry("win flow", "Win-Flow", false);
        store.add_entry("tiny asr", "TinyASR", false);
        store.toggle_entry(id);

        let phrases = store.context_phrases();
        assert_eq!(phrases, vec!["TinyASR".to_owned(), "tiny asr".to_owned()]);
    }
}
