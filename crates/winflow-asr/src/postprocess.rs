//! Transcript word-joining and final formatting helpers.

use winflow_core::{HinglishScript, LanguageMode};

use crate::hinglish;

/// Joins `tinyasr::Word` tokens into readable text while respecting `Word::join` and
/// `tinypar` newline tokens (`"\n"`, `"\n\n"`).
pub fn join_words(words: &[tinyasr::Word]) -> String {
    let mut out = String::new();
    for word in words {
        if word.text == "\n" || word.text == "\n\n" {
            out.push_str(&word.text);
            continue;
        }
        if !out.is_empty() && !out.ends_with('\n') && !word.join {
            out.push(' ');
        }
        out.push_str(&word.text);
    }
    clean_punctuation_spacing(&out)
}

/// Applies language-specific post-processing (including optional Romanized Hinglish).
pub fn format_transcript(
    raw: &str,
    language: LanguageMode,
    hinglish_script: HinglishScript,
) -> String {
    let cleaned = clean_punctuation_spacing(raw);
    if language == LanguageMode::Hinglish && hinglish_script == HinglishScript::RomanizedLatin {
        return clean_punctuation_spacing(&hinglish::devanagari_to_roman(&cleaned));
    }
    cleaned
}

/// Removes stray spaces inserted before punctuation marks while preserving paragraph newlines.
pub fn clean_punctuation_spacing(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for line in input.split('\n') {
        if !out.is_empty() {
            out.push('\n');
        }
        let mut line_buf = String::with_capacity(line.len());
        for token in line.split_whitespace() {
            let starts_with_closing_punct = token
                .chars()
                .next()
                .is_some_and(|c| matches!(c, ',' | '.' | '!' | '?' | ';' | ':' | '।' | '॥'));
            if !line_buf.is_empty() && !starts_with_closing_punct {
                line_buf.push(' ');
            }
            line_buf.push_str(token);
        }
        out.push_str(&line_buf);
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_words_with_tinypar_newlines_and_no_join_spaces() {
        let words = vec![
            tinyasr::Word { text: "Hello".into(), start: 0.0, end: 0.3, join: false },
            tinyasr::Word { text: "world.".into(), start: 0.3, end: 0.6, join: false },
            tinyasr::Word { text: "\n\n".into(), start: 0.6, end: 0.6, join: false },
            tinyasr::Word { text: "Win".into(), start: 1.0, end: 1.2, join: false },
            tinyasr::Word { text: "Flow".into(), start: 1.2, end: 1.4, join: true },
        ];
        assert_eq!(join_words(&words), "Hello world.\n\nWinFlow");
    }

    #[test]
    fn formats_hinglish_in_both_mixed_and_romanized_modes() {
        let raw = "आज meeting 5 बजे है .";
        assert_eq!(
            format_transcript(raw, LanguageMode::Hinglish, HinglishScript::MixedDevanagari),
            "आज meeting 5 बजे है."
        );
        assert_eq!(
            format_transcript(raw, LanguageMode::Hinglish, HinglishScript::RomanizedLatin),
            "Aaj meeting 5 baje hai."
        );
    }
}
