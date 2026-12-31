//! Offline Devanagari -> Romanized Hinglish transliteration & normalization.
//!
//! TinyASR's `hi-mr-ur.tzf` (`"hi"`) natively outputs Devanagari Hindi with inline Latin English
//! words (e.g., `"आज meeting में API deploy करना है."`). When the user selects
//! `HinglishScript::RomanizedLatin`, this module converts Devanagari spans into everyday
//! conversational Roman Hinglish while leaving inline Latin/English tokens and numbers intact.

/// Transliterates Devanagari spans inside mixed text into conversational Romanized Hinglish.
pub fn devanagari_to_roman(input: &str) -> String {
    if !input.chars().any(is_devanagari) {
        return input.to_owned();
    }

    let mut out = String::with_capacity(input.len() + input.len() / 3);
    let mut chars = input.char_indices().peekable();

    while let Some(&(start, ch)) = chars.peek() {
        if is_devanagari_letter_or_mark(ch) {
            let mut end = start + ch.len_utf8();
            chars.next();
            while let Some(&(idx, next_ch)) = chars.peek() {
                if is_devanagari_letter_or_mark(next_ch) {
                    end = idx + next_ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            let word = &input[start..end];
            out.push_str(&transliterate_devanagari_word(word));
        } else if ch == '।' || ch == '॥' {
            chars.next();
            out.push('.');
        } else {
            chars.next();
            out.push(ch);
        }
    }

    capitalize_sentence_starts(&out)
}

fn is_devanagari(c: char) -> bool {
    ('\u{0900}'..='\u{097F}').contains(&c)
}

fn is_devanagari_letter_or_mark(c: char) -> bool {
    is_devanagari(c) && !matches!(c, '।' | '॥' | '\u{0970}')
}

fn transliterate_devanagari_word(word: &str) -> String {
    if let Some(mapped) = lookup_common_hinglish(word) {
        return mapped.to_owned();
    }
    transliterate_phonetic(word)
}

/// Curated everyday Hinglish spelling table where conversational Roman spelling differs from
/// strict phonetic defaults (e.g., `मैं` -> `main`, `हैं` -> `hain`, `नहीं` -> `nahi`).
fn lookup_common_hinglish(word: &str) -> Option<&'static str> {
    Some(match word {
        "मैं" => "main",
        "हम" => "hum",
        "तुम" => "tum",
        "आप" => "aap",
        "तू" => "tu",
        "यह" => "yeh",
        "ये" => "ye",
        "वह" => "woh",
        "वो" => "wo",
        "इस" => "is",
        "उस" => "us",
        "इन" => "in",
        "उन" => "un",
        "हूँ" | "हूं" => "hoon",
        "है" => "hai",
        "हैं" => "hain",
        "हो" => "ho",
        "था" => "tha",
        "थी" => "thi",
        "थे" => "the",
        "थीं" => "thin",
        "नहीं" => "nahi",
        "ना" => "na",
        "मत" => "mat",
        "हाँ" | "हां" => "haan",
        "जी" => "ji",
        "क्या" => "kya",
        "क्यों" => "kyun",
        "क्योंकि" => "kyunki",
        "कैसे" => "kaise",
        "कैसा" => "kaisa",
        "कैसी" => "kaisi",
        "कब" => "kab",
        "कहाँ" | "कहां" => "kahan",
        "यहाँ" | "यहां" => "yahan",
        "वहाँ" | "वहां" => "wahan",
        "जहाँ" | "जहां" => "jahan",
        "कौन" => "kaun",
        "किस" => "kis",
        "किसे" => "kise",
        "किसको" => "kisko",
        "किसका" => "kiska",
        "में" => "mein",
        "से" => "se",
        "को" => "ko",
        "का" => "ka",
        "की" => "ki",
        "के" => "ke",
        "ने" => "ne",
        "पर" => "par",
        "पे" => "pe",
        "तक" => "tak",
        "लिए" | "लिये" => "liye",
        "साथ" => "saath",
        "बाद" => "baad",
        "पहले" => "pehle",
        "और" => "aur",
        "या" => "ya",
        "लेकिन" => "lekin",
        "मगर" => "magar",
        "परंतु" => "parantu",
        "भी" => "bhi",
        "तो" => "toh",
        "ही" => "hi",
        "अगर" => "agar",
        "तोह" => "toh",
        "जब" => "jab",
        "तब" => "tab",
        "अब" => "ab",
        "अभी" => "abhi",
        "आज" => "aaj",
        "कल" => "kal",
        "परसों" => "parson",
        "सुबह" => "subah",
        "शाम" => "shaam",
        "रात" => "raat",
        "दिन" => "din",
        "बजे" => "baje",
        "बहुत" => "bahut",
        "ज़्यादा" | "ज्यादा" => "zyada",
        "कम" => "kam",
        "कुछ" => "kuch",
        "सब" => "sab",
        "सभी" => "sabhi",
        "कोई" => "koi",
        "हर" => "har",
        "एक" => "ek",
        "दो" => "do",
        "तीन" => "teen",
        "चार" => "chaar",
        "पाँच" | "पांच" => "paanch",
        "अच्छा" => "accha",
        "अच्छी" => "acchi",
        "अच्छे" => "acche",
        "ठीक" => "theek",
        "सही" => "sahi",
        "गलत" => "galat",
        "ज़रूर" | "जरूर" => "zaroor",
        "शायद" => "shayad",
        "बिल्कुल" => "bilkul",
        "थोड़ा" => "thoda",
        "थोड़ी" => "thodi",
        "थोड़े" => "thode",
        "मेरा" => "mera",
        "मेरी" => "meri",
        "मेरे" => "mere",
        "तुम्हारा" => "tumhara",
        "तुम्हारी" => "tumhari",
        "तुम्हारे" => "tumhare",
        "आपका" => "aapka",
        "आपकी" => "aapki",
        "आपके" => "aapke",
        "हमारा" => "hamara",
        "हमारी" => "hamari",
        "हमारे" => "hamare",
        "उनका" => "unka",
        "उनकी" => "unki",
        "उनके" => "unke",
        "इसका" => "iska",
        "उसका" => "uska",
        "करना" => "karna",
        "करनी" => "karni",
        "करने" => "karne",
        "करते" => "karte",
        "करता" => "karta",
        "करती" => "karti",
        "करो" => "karo",
        "किया" => "kiya",
        "किए" => "kiye",
        "होना" => "hona",
        "होता" => "hota",
        "होती" => "hoti",
        "होते" => "hote",
        "हुआ" => "hua",
        "हुई" => "hui",
        "हुए" => "hue",
        "होगा" => "hoga",
        "होगी" => "hogi",
        "होंगे" => "honge",
        "जाना" => "jana",
        "जाता" => "jata",
        "जाती" => "jati",
        "जाते" => "jate",
        "गया" => "gaya",
        "गयी" | "गई" => "gayi",
        "गये" | "गए" => "gaye",
        "आना" => "aana",
        "आया" => "aaya",
        "आयी" | "आई" => "aayi",
        "आये" | "आए" => "aaye",
        "देना" => "dena",
        "देते" => "dete",
        "दिया" => "diya",
        "लेना" => "lena",
        "लिया" => "liya",
        "रहा" => "raha",
        "रही" => "rahi",
        "रहे" => "rahe",
        "सकता" => "sakta",
        "सकती" => "sakti",
        "सकते" => "sakte",
        "चाहिए" => "chahiye",
        "बोलना" => "bolna",
        "बोलो" => "bolo",
        "बोला" => "bola",
        "बताओ" => "batao",
        "बताया" => "bataya",
        "समझ" => "samajh",
        "देखो" => "dekho",
        "देखा" => "dekha",
        "सुनो" => "suno",
        "काम" => "kaam",
        "बात" => "baat",
        "लोग" => "log",
        "घर" => "ghar",
        "भाई" => "bhai",
        "दोस्त" => "dost",
        "नाम" => "naam",
        "पता" => "pata",
        "वक्त" | "वक़्त" => "waqt",
        "समय" => "samay",
        "कृपया" => "kripya",
        "धन्यवाद" => "dhanyawad",
        "शुक्रिया" => "shukriya",
        "नमस्ते" => "namaste",
        "ऑफिस" | "ऑफ़िस" => "office",
        "मीटिंग" => "meeting",
        "प्रोजेक्ट" => "project",
        "कंप्यूटर" => "computer",
        "लैपटॉप" => "laptop",
        "फोन" | "फ़ोन" => "phone",
        "मैसेज" => "message",
        "ईमेल" => "email",
        "वीडियो" => "video",
        _ => return None,
    })
}

#[derive(Clone, Copy)]
enum Unit {
    Consonant {
        sound: &'static str,
        has_vowel_or_virama: bool,
    },
    Literal(&'static str),
}

fn transliterate_phonetic(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    let mut units: Vec<Unit> = Vec::with_capacity(chars.len());
    let mut i = 0;

    while let Some(&c) = chars.get(i) {
        if let Some(digit) = devanagari_digit(c) {
            units.push(Unit::Literal(digit));
            i = i.saturating_add(1);
            continue;
        }
        if let Some(vowel) = independent_vowel(c) {
            units.push(Unit::Literal(vowel));
            i = i.saturating_add(1);
            continue;
        }
        if let Some(base) = consonant_sound(c) {
            let mut sound = base;
            let mut idx = i.saturating_add(1);
            if chars.get(idx).copied() == Some('\u{093C}') {
                sound = nukta_variant(c, base);
                idx = idx.saturating_add(1);
            }
            let mut has_vowel_or_virama = false;
            if let Some(&next) = chars.get(idx) {
                if next == '\u{094D}' {
                    has_vowel_or_virama = true;
                    idx = idx.saturating_add(1);
                    units.push(Unit::Consonant {
                        sound,
                        has_vowel_or_virama,
                    });
                    i = idx;
                    continue;
                } else if let Some(matra) = vowel_matra(next) {
                    has_vowel_or_virama = true;
                    idx = idx.saturating_add(1);
                    units.push(Unit::Consonant {
                        sound,
                        has_vowel_or_virama,
                    });
                    units.push(Unit::Literal(matra));
                    i = idx;
                    continue;
                }
            }
            units.push(Unit::Consonant {
                sound,
                has_vowel_or_virama,
            });
            i = idx;
            continue;
        }
        if let Some(mark) = nasal_or_modifier(c) {
            units.push(Unit::Literal(mark));
        }
        i = i.saturating_add(1);
    }

    let mut out = String::with_capacity(word.len().saturating_mul(2));
    for (idx, &unit) in units.iter().enumerate() {
        match unit {
            Unit::Literal(s) => out.push_str(s),
            Unit::Consonant {
                sound,
                has_vowel_or_virama,
            } => {
                out.push_str(sound);
                if !has_vowel_or_virama && should_insert_schwa(&units, idx) {
                    out.push('a');
                }
            }
        }
    }
    out
}

/// Hindi schwa deletion rule:
/// - Drop final bare-consonant schwa (unless single-consonant syllable).
/// - Drop medial bare-consonant schwa when preceded by a vowel-bearing syllable and followed
///   by a consonant that carries an explicit matra (e.g., `लड़का` -> `ladka`, `करते` -> `karte`).
fn should_insert_schwa(units: &[Unit], idx: usize) -> bool {
    let is_last = idx + 1 == units.len();
    if is_last {
        return idx == 0;
    }

    // Before anusvara/visarga nasal mark: keep 'a' (e.g. `बंद` -> `band`, `रंग` -> `rang`).
    if matches!(units.get(idx + 1), Some(Unit::Literal("n" | "h"))) {
        return true;
    }

    // Look ahead: if next unit is a consonant with a matra/virama and we are non-initial, drop schwa.
    let next_is_marked_consonant = matches!(
        units.get(idx + 1),
        Some(Unit::Consonant {
            has_vowel_or_virama: true,
            ..
        })
    );
    let prev_is_marked = idx > 0
        && matches!(
            units.get(idx - 1),
            Some(Unit::Consonant {
                has_vowel_or_virama: true,
                ..
            })
        );
    !(idx > 0 && next_is_marked_consonant && !prev_is_marked)
}

fn devanagari_digit(c: char) -> Option<&'static str> {
    Some(match c {
        '०' => "0",
        '१' => "1",
        '२' => "2",
        '३' => "3",
        '४' => "4",
        '५' => "5",
        '६' => "6",
        '७' => "7",
        '८' => "8",
        '९' => "9",
        _ => return None,
    })
}

fn independent_vowel(c: char) -> Option<&'static str> {
    Some(match c {
        'अ' => "a",
        'आ' => "aa",
        'इ' => "i",
        'ई' => "ee",
        'उ' => "u",
        'ऊ' => "oo",
        'ऋ' => "ri",
        'ए' | 'ऍ' => "e",
        'ऐ' => "ai",
        'ओ' | 'ऑ' => "o",
        'औ' => "au",
        _ => return None,
    })
}

fn vowel_matra(c: char) -> Option<&'static str> {
    Some(match c {
        'ा' => "a",
        'ि' => "i",
        'ी' => "i",
        'ु' => "u",
        'ू' => "oo",
        'ृ' => "ri",
        'े' | 'ॅ' | 'ॆ' => "e",
        'ै' => "ai",
        'ो' | 'ॉ' | 'ॊ' => "o",
        'ौ' => "au",
        _ => return None,
    })
}

fn nasal_or_modifier(c: char) -> Option<&'static str> {
    Some(match c {
        'ं' | 'ँ' => "n",
        'ः' => "h",
        _ => return None,
    })
}

fn consonant_sound(c: char) -> Option<&'static str> {
    Some(match c {
        'क' => "k",
        'ख' => "kh",
        'ग' => "g",
        'घ' => "gh",
        'ङ' => "ng",
        'च' => "ch",
        'छ' => "chh",
        'ज' => "j",
        'झ' => "jh",
        'ञ' => "ny",
        'ट' => "t",
        'ठ' => "th",
        'ड' => "d",
        'ढ' => "dh",
        'ण' => "n",
        'त' => "t",
        'थ' => "th",
        'द' => "d",
        'ध' => "dh",
        'न' => "n",
        'प' => "p",
        'फ' => "ph",
        'ब' => "b",
        'भ' => "bh",
        'म' => "m",
        'य' => "y",
        'र' => "r",
        'ल' | 'ळ' => "l",
        'व' => "v",
        'श' => "sh",
        'ष' => "sh",
        'स' => "s",
        'ह' => "h",
        'क़' => "q",
        'ख़' => "kh",
        'ग़' => "gh",
        'ज़' => "z",
        'ड़' => "d",
        'ढ़' => "dh",
        'फ़' => "f",
        'य़' => "y",
        _ => return None,
    })
}

fn nukta_variant(base_char: char, fallback: &'static str) -> &'static str {
    match base_char {
        'क' => "q",
        'ख' => "kh",
        'ग' => "gh",
        'ज' => "z",
        'ड' => "d",
        'ढ' => "dh",
        'फ' => "f",
        'य' => "y",
        _ => fallback,
    }
}

fn capitalize_sentence_starts(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cap_next = true;
    for ch in input.chars() {
        if cap_next && ch.is_alphabetic() {
            for up in ch.to_uppercase() {
                out.push(up);
            }
            cap_next = false;
        } else {
            out.push(ch);
            if matches!(ch, '.' | '!' | '?' | '\n') {
                cap_next = true;
            } else if !ch.is_whitespace() {
                cap_next = false;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn romanizes_mixed_hinglish_preserving_inline_english_and_numbers() {
        let mixed = "आज meeting 5 बजे है.";
        assert_eq!(devanagari_to_roman(mixed), "Aaj meeting 5 baje hai.");
    }

    #[test]
    fn applies_schwa_deletion_and_nukta_rules() {
        assert_eq!(devanagari_to_roman("कमल"), "Kamal");
        assert_eq!(devanagari_to_roman("लड़का"), "Ladka");
        assert_eq!(devanagari_to_roman("ज़रूरी"), "Zaroori");
        assert_eq!(devanagari_to_roman("मैं ऑफिस जा रहा हूँ।"), "Main office ja raha hoon.");
    }

    #[test]
    fn leaves_pure_english_untouched() {
        let text = "Win-Flow runs 100% offline.";
        assert_eq!(devanagari_to_roman(text), text);
    }
}
