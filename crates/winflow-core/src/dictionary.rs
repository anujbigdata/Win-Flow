//! Custom vocabulary replacements, voice snippets, and TinyASR context phrase helpers.

use serde::{Deserialize, Serialize};

/// A vocabulary replacement rule (also exported as a TinyASR hotword context phrase).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DictionaryEntry {
    pub id: u64,
    pub spoken: String,
    pub replacement: String,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// A voice snippet that expands a spoken trigger phrase into a longer template.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnippetEntry {
    pub id: u64,
    pub trigger: String,
    pub expansion: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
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
    pub fn add_entry(
        &mut self,
        spoken: impl Into<String>,
        replacement: impl Into<String>,
        case_sensitive: bool,
    ) -> u64 {
        let id = self.alloc_id();
        self.entries.push(DictionaryEntry {
            id,
            spoken: spoken.into().trim().to_owned(),
            replacement: replacement.into().trim().to_owned(),
            case_sensitive,
            enabled: true,
        });
        id
    }

    pub fn add_snippet(
        &mut self,
        trigger: impl Into<String>,
        expansion: impl Into<String>,
    ) -> u64 {
        let id = self.alloc_id();
        self.snippets.push(SnippetEntry {
            id,
            trigger: trigger.into().trim().to_owned(),
            expansion: expansion.into(),
            enabled: true,
        });
        id
    }

    pub fn remove_entry(&mut self, id: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    pub fn remove_snippet(&mut self, id: u64) -> bool {
        let before = self.snippets.len();
        self.snippets.retain(|s| s.id != id);
        self.snippets.len() != before
    }

    pub fn toggle_entry(&mut self, id: u64) -> bool {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) {
            entry.enabled = !entry.enabled;
            return true;
        }
        false
    }

    pub fn toggle_snippet(&mut self, id: u64) -> bool {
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
                return snippet.expansion.clone();
            }
        }

        let mut out = trimmed.to_owned();
        for entry in self.entries.iter().filter(|e| e.enabled && !e.spoken.is_empty()) {
            out = replace_whole_phrase(&out, &entry.spoken, &entry.replacement, entry.case_sensitive);
        }
        out
    }

    fn alloc_id(&mut self) -> u64 {
        self.next_id = self.next_id.saturating_add(1);
        self.next_id
    }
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

/// Replaces `needle` at word boundaries without allocating on non-matching spans or panicking
/// on multi-byte UTF-8 boundaries.
fn replace_whole_phrase(
    haystack: &str,
    needle: &str,
    replacement: &str,
    case_sensitive: bool,
) -> String {
    let needle_chars: Vec<char> = needle.chars().collect();
    if needle_chars.is_empty() {
        return haystack.to_owned();
    }

    let boundaries: Vec<(usize, char)> = haystack.char_indices().collect();
    let mut result = String::with_capacity(haystack.len());
    let mut i = 0;

    while i < boundaries.len() {
        let prev_is_word = i > 0 && is_word_char(boundaries[i - 1].1);
        let can_fit = i + needle_chars.len() <= boundaries.len();

        if !prev_is_word && can_fit {
            let start_byte = boundaries[i].0;
            let end_byte = if i + needle_chars.len() < boundaries.len() {
                boundaries[i + needle_chars.len()].0
            } else {
                haystack.len()
            };
            let next_is_word = i + needle_chars.len() < boundaries.len()
                && is_word_char(boundaries[i + needle_chars.len()].1);

            if !next_is_word {
                let candidate = &haystack[start_byte..end_byte];
                let matched = if case_sensitive {
                    candidate == needle
                } else {
                    eq_ignore_case_unicode(candidate, needle)
                };
                if matched {
                    result.push_str(replacement);
                    i += needle_chars.len();
                    continue;
                }
            }
        }

        result.push(boundaries[i].1);
        i += 1;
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
