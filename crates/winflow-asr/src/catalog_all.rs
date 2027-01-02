//! Full HuggingFace `TelegramMessenger/TinyASR` catalog metadata (38 quantized INT4 packs +
//! 3 core runtime artifacts, covering ~75 languages and script variants).
//!
//! Every compressed size and SHA-256 checksum below was fetched and pinned verbatim from the
//! HuggingFace repository LFS index so selective downloads remain strictly verified.
//! By default, Win-Flow only displays and downloads the 3 flagship languages (`English`, `Hindi`,
//! `Hinglish`); additional languages are downloaded strictly on demand when the user selects them.

use std::collections::HashSet;
use std::path::Path;

use crate::catalog::{ModelArtifact, REQUIRED_ARTIFACTS};

const HF_BASE: &str = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/";

macro_rules! pack {
    ($id:expr, $stem:expr, $bytes:expr, $sha:expr) => {
        ModelArtifact {
            id: $id,
            gz_filename: concat!($stem, ".tzf.gz"),
            unpacked_filename: concat!($stem, ".tzf"),
            url: concat!(
                "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/",
                $stem,
                ".tzf.gz"
            ),
            compressed_bytes: $bytes,
            gz_sha256: $sha,
        }
    };
}

/// Core shared models needed for VAD gating, language identification, and paragraphing.
pub fn core_artifacts() -> Vec<&'static ModelArtifact> {
    REQUIRED_ARTIFACTS
        .iter()
        .filter(|a| matches!(a.id, "vad" | "lid" | "para"))
        .collect()
}

/// Complete verified registry of all 38 quantized INT4 `.tzf` model packs in TinyASR.
pub const ALL_PACK_ARTIFACTS: &[ModelArtifact] = &[
    // Default English & Hindi/Hinglish packs match REQUIRED_ARTIFACTS[0..2].
    pack!(
        "asr-en",
        "en",
        35_370_459,
        "90099a89382206519d84202a902d818cac6779187932e2b1f4571c48ba314574"
    ),
    pack!(
        "pack-en-ru-uk",
        "en-ru-uk",
        33_400_935,
        "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53"
    ),
    pack!(
        "asr-hi",
        "hi-mr-ur",
        31_845_582,
        "e3e961db0dfb0fc7508b70015280a1e7aae97d5a458840ca08b7d475e59a94ed"
    ),
    // Indian regional shared packs
    pack!(
        "pack-ta-te-kn-ml",
        "ta-te-kn-ml",
        38_749_394,
        "650a602c38c3472f0edc7aed79419fa059dc1b8887dc2e49e2333503add04853"
    ),
    pack!(
        "pack-gu-bn-pa-si-or-as",
        "gu-bn-pa-si-or-as",
        38_290_793,
        "5199fb8981ed019731d7baa1b078043607814b9c10ee76f0ef741a4583d9c83d"
    ),
    pack!(
        "pack-bn",
        "bn",
        35_834_382,
        "acf676cdf33b97072f83224a5af7af105f1a4d86d7e448b6a4afc5d387cba791"
    ),
    // Global multilingual packs
    pack!(
        "pack-en-es-it-pt",
        "en-es-it-pt",
        32_201_841,
        "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20"
    ),
    pack!(
        "pack-fr-de",
        "fr-de",
        32_274_593,
        "bad824503ae2250abab9004e36e863746e540209e01200a2294314e185a6b226"
    ),
    pack!(
        "pack-nl-sv-no-da-is-af",
        "nl-sv-no-da-is-af",
        38_278_216,
        "f3953e13b986071c11fc333ae6d9ca973fc0a67e9364fb5203e4ac7082e8d234"
    ),
    pack!(
        "pack-pl-cs-sk",
        "pl-cs-sk",
        31_813_763,
        "66ecf9a7b787e9dc77e8b1eb56357e38f309101ea8c531825b34961f8da891fd"
    ),
    pack!(
        "pack-bg-sr-hr-bs-sl-mk",
        "bg-sr-hr-bs-sl-mk",
        36_792_910,
        "5a0818f88129b4ca15a6e5684901329a056661d9b8b8025d69ac8bb242d9d189"
    ),
    pack!(
        "pack-ro-sq",
        "ro-sq",
        36_809_390,
        "3ded1e7a2330cf38ebabbf1521d90f91ab6f3c32fbf01be009910fc190546d91"
    ),
    pack!(
        "pack-hu-fi-et",
        "hu-fi-et",
        37_774_766,
        "1a9748a89206e1dd0d34111d36e9c26e6ce81118da9258287601adcaaebca353"
    ),
    pack!(
        "pack-lt-lv",
        "lt-lv",
        36_807_639,
        "908d833e27a77289c20ff114b9567e45836d33eb7b79af037df649906b7d6991"
    ),
    pack!(
        "pack-el",
        "el",
        35_845_004,
        "d3f8672c1908d2bcc34c92ee33b32ea89deea0c0e94559b923d5b4a7f3cc2361"
    ),
    pack!(
        "pack-be",
        "be",
        36_771_925,
        "550c75a2e67f7d9a8f9a294a30d174ea3d4e6823035ce7905581f034c406f744"
    ),
    pack!(
        "pack-ar",
        "ar",
        31_288_180,
        "ab77dcb6a17fd2b4b0d0ecf1534f6b1147ab28dbabcd6e5a4c4340bdd5eeb4e3"
    ),
    pack!(
        "pack-he",
        "he",
        37_799_563,
        "dcda824d137c690816796803af6dfccaab82beb3a1d9387e446803b12aa2d365"
    ),
    pack!(
        "pack-fa",
        "fa",
        35_815_690,
        "88dce8f9af55e337f325834222808017fe5764a35e5a8ac52375b4779808e71f"
    ),
    pack!(
        "pack-en-fa",
        "en-fa",
        30_111_631,
        "026ec5da9f9eede7619f2c18e1fe2766a389dd6368f998572d2edc7cb9e36411"
    ),
    pack!(
        "pack-tr-az",
        "tr-az",
        31_313_496,
        "8c24de3262e4615cb0734a32be7ebf9e48eaddf60d9a9bfd4f95d16bb0691a78"
    ),
    pack!(
        "pack-id-ms",
        "id-ms",
        31_307_736,
        "5f4dc3a9a59b4ffbac3dfcef3cbd487c1859cb3967f38c1400e7a85230ae7eac"
    ),
    pack!(
        "pack-ja",
        "ja",
        38_764_152,
        "a45ae9ceefd835f445129186d305162ee40a2c7603b2c8bd762e4a51cbb303d7"
    ),
    pack!(
        "pack-ko",
        "ko",
        37_771_646,
        "90628502ceb88b0d06f7d47a0d01f2a2c5be7ff5df940050c8a58837396a24f0"
    ),
    pack!(
        "pack-zh",
        "zh",
        37_248_428,
        "533cd1ccf30fc6f4e0308dfa81f80f0323bacc51a927c1850a24e7a8e176bb59"
    ),
    pack!(
        "pack-yue",
        "yue",
        39_728_127,
        "8e7cce5aed5c546930259bb7f0eb5073b72194c2a403775b5b30e00c32fec29e"
    ),
    pack!(
        "pack-vi",
        "vi",
        36_794_068,
        "57435cb0ccc03aabd571b15fe550dcb5474f7abc75d4e7f541aaa7d5cf6d25fe"
    ),
    pack!(
        "pack-th-lo",
        "th-lo",
        36_804_870,
        "0293cfe94a3a344c308365e348570427d6436f7bcc737da961d69eedc4c2b7d8"
    ),
    pack!(
        "pack-en-km",
        "en-km",
        30_127_841,
        "3c967ecf85208ef859f8610084df306b844f01a82f072aeda1413f960774d590"
    ),
    pack!(
        "pack-my",
        "my",
        35_838_550,
        "d0deec7b8c745e5f66424c3b98e745d300b0c5f881372a040216dfcbdffda7ce"
    ),
    pack!(
        "pack-am",
        "am",
        36_730_123,
        "51a75b6df8bdc1b1d220015c5a9849499dfe63b8e1c59b7e9d4fa5777f6bb827"
    ),
    pack!(
        "pack-ka-hy",
        "ka-hy",
        36_813_389,
        "28977ea8f4dae34968e1bc8f717dc8c34773fdbad97e5991c4fa369e22e5d73b"
    ),
    pack!(
        "pack-kk-ky",
        "kk-ky",
        37_766_858,
        "9af0bc3bb49824d7c5e02a9f81118b19d5d8984af75479a8ab18e8e0ccc7bd12"
    ),
    pack!(
        "pack-ku",
        "ku",
        36_787_158,
        "142e1985f19571e75761fecd7d40d27d67f6c21090e4245cdebbb28205b08ae8"
    ),
    pack!(
        "pack-mn",
        "mn",
        36_715_471,
        "4ad0c074a4996f2e7de27a96504b5967fb53dc218b1c701c7c7b34d87f50f295"
    ),
    pack!(
        "pack-tg",
        "tg",
        36_742_394,
        "362f72d70df36b7c7dfeb78b440165d2c3035468dcb39eed0997aa371ebe2f69"
    ),
    pack!(
        "pack-tk",
        "tk",
        36_778_359,
        "17c8a03f92f6a80f3d20536fea81b685b8fe801f7b2226c767cf0f27fb27c967"
    ),
    pack!(
        "pack-tt-ba",
        "tt-ba",
        37_754_681,
        "3417ec872ce7cd9fff0935534a01d788d05b66d5c3e1b6c84f2b46d020442052"
    ),
    pack!(
        "pack-uz",
        "uz",
        34_192_838,
        "28593eb4d94907077162a508c3953913e25ee1ae7e1c49888812e86e4a955546"
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LanguageGroup {
    DefaultThree,
    IndianRegional,
    Global,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CatalogLanguage {
    pub code: &'static str,
    pub asr_code: &'static str,
    pub lid_code: &'static str,
    pub title: &'static str,
    pub native: &'static str,
    pub pack_id: &'static str,
    pub group: LanguageGroup,
}

macro_rules! lang {
    ($code:expr, $asr:expr, $lid:expr, $title:expr, $native:expr, $pack:expr, $grp:expr) => {
        CatalogLanguage {
            code: $code,
            asr_code: $asr,
            lid_code: $lid,
            title: $title,
            native: $native,
            pack_id: $pack,
            group: $grp,
        }
    };
}

/// All TinyASR languages organized by Default 3, Indian Regional, and Global catalogs.
pub const ALL_CATALOG_LANGUAGES: &[CatalogLanguage] = &[
    // --- Default 3 ---
    lang!("en", "en", "en", "English", "Global", "asr-en", LanguageGroup::DefaultThree),
    lang!("hi-Deva", "hi-Deva", "hi", "Hindi", "हिन्दी", "asr-hi", LanguageGroup::DefaultThree),
    lang!("hi", "hi", "hi", "Hinglish", "Hindi + English", "asr-hi", LanguageGroup::DefaultThree),
    // --- Indian Regional & South Asian ---
    lang!("mr", "mr", "mr", "Marathi", "मराठी", "asr-hi", LanguageGroup::IndianRegional),
    lang!("ur", "ur", "ur", "Urdu", "اردو", "asr-hi", LanguageGroup::IndianRegional),
    lang!("ta", "ta", "ta", "Tamil", "தமிழ்", "pack-ta-te-kn-ml", LanguageGroup::IndianRegional),
    lang!("te", "te", "te", "Telugu", "తెలుగు", "pack-ta-te-kn-ml", LanguageGroup::IndianRegional),
    lang!("kn", "kn", "kn", "Kannada", "ಕನ್ನಡ", "pack-ta-te-kn-ml", LanguageGroup::IndianRegional),
    lang!("ml", "ml", "ml", "Malayalam", "മലയാളം", "pack-ta-te-kn-ml", LanguageGroup::IndianRegional),
    lang!("gu", "gu", "gu", "Gujarati", "ગુજરાતી", "pack-gu-bn-pa-si-or-as", LanguageGroup::IndianRegional),
    lang!("bn", "bn", "bn", "Bengali", "বাংলা", "pack-gu-bn-pa-si-or-as", LanguageGroup::IndianRegional),
    lang!("pa", "pa", "pa", "Punjabi", "ਪੰਜਾਬੀ", "pack-gu-bn-pa-si-or-as", LanguageGroup::IndianRegional),
    lang!("or", "or", "or", "Odia", "ଓଡ଼ିଆ", "pack-gu-bn-pa-si-or-as", LanguageGroup::IndianRegional),
    lang!("as", "as", "as", "Assamese", "অসমীয়া", "pack-gu-bn-pa-si-or-as", LanguageGroup::IndianRegional),
    lang!("si", "si", "si", "Sinhala", "සිංහල", "pack-gu-bn-pa-si-or-as", LanguageGroup::IndianRegional),
    // --- Global (Europe, Americas, Asia, Middle East) ---
    lang!("ru", "ru", "ru", "Russian", "Русский", "pack-en-ru-uk", LanguageGroup::Global),
    lang!("uk", "uk", "uk", "Ukrainian", "Українська", "pack-en-ru-uk", LanguageGroup::Global),
    lang!("es", "es", "es", "Spanish", "Español", "pack-en-es-it-pt", LanguageGroup::Global),
    lang!("it", "it", "it", "Italian", "Italiano", "pack-en-es-it-pt", LanguageGroup::Global),
    lang!("pt", "pt", "pt", "Portuguese", "Português", "pack-en-es-it-pt", LanguageGroup::Global),
    lang!("fr", "fr", "fr", "French", "Français", "pack-fr-de", LanguageGroup::Global),
    lang!("de", "de", "de", "German", "Deutsch", "pack-fr-de", LanguageGroup::Global),
    lang!("nl", "nl", "nl", "Dutch", "Nederlands", "pack-nl-sv-no-da-is-af", LanguageGroup::Global),
    lang!("sv", "sv", "sv", "Swedish", "Svenska", "pack-nl-sv-no-da-is-af", LanguageGroup::Global),
    lang!("no", "nb", "no", "Norwegian", "Norsk", "pack-nl-sv-no-da-is-af", LanguageGroup::Global),
    lang!("da", "da", "da", "Danish", "Dansk", "pack-nl-sv-no-da-is-af", LanguageGroup::Global),
    lang!("is", "is", "is", "Icelandic", "Íslenska", "pack-nl-sv-no-da-is-af", LanguageGroup::Global),
    lang!("af", "af", "af", "Afrikaans", "Afrikaans", "pack-nl-sv-no-da-is-af", LanguageGroup::Global),
    lang!("pl", "pl", "pl", "Polish", "Polski", "pack-pl-cs-sk", LanguageGroup::Global),
    lang!("cs", "cs", "cs", "Czech", "Čeština", "pack-pl-cs-sk", LanguageGroup::Global),
    lang!("sk", "sk", "sk", "Slovak", "Slovenčina", "pack-pl-cs-sk", LanguageGroup::Global),
    lang!("bg", "bg", "bg", "Bulgarian", "Български", "pack-bg-sr-hr-bs-sl-mk", LanguageGroup::Global),
    lang!("sr", "sr", "sr", "Serbian", "Српски", "pack-bg-sr-hr-bs-sl-mk", LanguageGroup::Global),
    lang!("hr", "hr", "hr", "Croatian", "Hrvatski", "pack-bg-sr-hr-bs-sl-mk", LanguageGroup::Global),
    lang!("bs", "bs", "bs", "Bosnian", "Bosanski", "pack-bg-sr-hr-bs-sl-mk", LanguageGroup::Global),
    lang!("sl", "sl", "sl", "Slovenian", "Slovenščina", "pack-bg-sr-hr-bs-sl-mk", LanguageGroup::Global),
    lang!("mk", "mk", "mk", "Macedonian", "Македонски", "pack-bg-sr-hr-bs-sl-mk", LanguageGroup::Global),
    lang!("ro", "ro", "ro", "Romanian", "Română", "pack-ro-sq", LanguageGroup::Global),
    lang!("sq", "sq", "sq", "Albanian", "Shqip", "pack-ro-sq", LanguageGroup::Global),
    lang!("hu", "hu", "hu", "Hungarian", "Magyar", "pack-hu-fi-et", LanguageGroup::Global),
    lang!("fi", "fi", "fi", "Finnish", "Suomi", "pack-hu-fi-et", LanguageGroup::Global),
    lang!("et", "et", "et", "Estonian", "Eesti", "pack-hu-fi-et", LanguageGroup::Global),
    lang!("lt", "lt", "lt", "Lithuanian", "Lietuvių", "pack-lt-lv", LanguageGroup::Global),
    lang!("lv", "lv", "lv", "Latvian", "Latviešu", "pack-lt-lv", LanguageGroup::Global),
    lang!("el", "el", "el", "Greek", "Ελληνικά", "pack-el", LanguageGroup::Global),
    lang!("be", "be", "be", "Belarusian", "Беларуская", "pack-be", LanguageGroup::Global),
    lang!("ar", "ar", "ar", "Arabic", "العربية", "pack-ar", LanguageGroup::Global),
    lang!("he", "he", "he", "Hebrew", "עברית", "pack-he", LanguageGroup::Global),
    lang!("fa", "fa", "fa", "Persian", "فارسی", "pack-fa", LanguageGroup::Global),
    lang!("tr", "tr", "tr", "Turkish", "Türkçe", "pack-tr-az", LanguageGroup::Global),
    lang!("az", "az", "az", "Azerbaijani", "Azərbaycanca", "pack-tr-az", LanguageGroup::Global),
    lang!("id", "id", "id", "Indonesian", "Bahasa Indonesia", "pack-id-ms", LanguageGroup::Global),
    lang!("ms", "ms", "ms", "Malay", "Bahasa Melayu", "pack-id-ms", LanguageGroup::Global),
    lang!("ja", "ja", "ja", "Japanese", "日本語", "pack-ja", LanguageGroup::Global),
    lang!("ko", "ko", "ko", "Korean", "한국어", "pack-ko", LanguageGroup::Global),
    lang!("zh", "zh", "zh", "Chinese", "中文 (Mandarin)", "pack-zh", LanguageGroup::Global),
    lang!("yue", "yue", "yue", "Cantonese", "粵語", "pack-yue", LanguageGroup::Global),
    lang!("vi", "vi", "vi", "Vietnamese", "Tiếng Việt", "pack-vi", LanguageGroup::Global),
    lang!("th", "th", "th", "Thai", "ไทย", "pack-th-lo", LanguageGroup::Global),
    lang!("lo", "lo", "lo", "Lao", "ລາວ", "pack-th-lo", LanguageGroup::Global),
    lang!("km", "km", "km", "Khmer", "ខ្មែរ", "pack-en-km", LanguageGroup::Global),
    lang!("my", "my", "my", "Burmese", "မြန်မာ", "pack-my", LanguageGroup::Global),
    lang!("am", "am", "am", "Amharic", "አማርኛ", "pack-am", LanguageGroup::Global),
    lang!("ka", "ka", "ka", "Georgian", "ქართული", "pack-ka-hy", LanguageGroup::Global),
    lang!("hy", "hy", "hy", "Armenian", "Հայերեն", "pack-ka-hy", LanguageGroup::Global),
    lang!("kk", "kk", "kk", "Kazakh", "Қазақша", "pack-kk-ky", LanguageGroup::Global),
    lang!("ky", "ky", "ky", "Kyrgyz", "Кыргызча", "pack-kk-ky", LanguageGroup::Global),
    lang!("ku", "ku", "ku", "Kurdish", "Kurdî / کوردی", "pack-ku", LanguageGroup::Global),
    lang!("mn", "mn", "mn", "Mongolian", "Монгол", "pack-mn", LanguageGroup::Global),
    lang!("tg", "tg", "tg", "Tajik", "Тоҷикӣ", "pack-tg", LanguageGroup::Global),
    lang!("tk", "tk", "tk", "Turkmen", "Türkmençe", "pack-tk", LanguageGroup::Global),
    lang!("tt", "tt", "tt", "Tatar", "Татарча", "pack-tt-ba", LanguageGroup::Global),
    lang!("ba", "ba", "ba", "Bashkir", "Башҡортса", "pack-tt-ba", LanguageGroup::Global),
    lang!("uz", "uz", "uz", "Uzbek", "Oʻzbekcha", "pack-uz", LanguageGroup::Global),
];

/// Looks up a pack artifact by its ID (e.g., `"asr-en"`, `"pack-ta-te-kn-ml"`).
pub fn pack_by_id(id: &str) -> Option<&'static ModelArtifact> {
    ALL_PACK_ARTIFACTS.iter().find(|a| a.id == id)
}

/// Looks up a catalog language entry by code (case-insensitive).
pub fn catalog_language_by_code(code: &str) -> Option<&'static CatalogLanguage> {
    ALL_CATALOG_LANGUAGES
        .iter()
        .find(|l| l.code.eq_ignore_ascii_case(code))
}

/// Returns true when the given pack artifact's `.tzf` file exists and is non-empty on disk.
pub fn is_pack_installed(models_dir: &Path, pack_id: &str) -> bool {
    let Some(pack) = pack_by_id(pack_id) else {
        return false;
    };
    models_dir
        .join(pack.unpacked_filename)
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() > 0)
}

/// Returns true when ANY valid TinyASR `.tzf` language pack in `ALL_PACK_ARTIFACTS` is present.
pub fn any_pack_installed(models_dir: &Path) -> bool {
    ALL_PACK_ARTIFACTS.iter().any(|p| {
        models_dir
            .join(p.unpacked_filename)
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 0)
    })
}

/// Resolves the ordered, deduplicated list of artifacts (core + packs) needed for `pack_ids`.
pub fn artifacts_for_pack_ids(pack_ids: &[&str], need_lid: bool) -> Vec<&'static ModelArtifact> {
    let mut out: Vec<&'static ModelArtifact> = Vec::new();
    let mut seen: HashSet<&'static str> = HashSet::new();

    for id in pack_ids {
        if let Some(pack) = pack_by_id(id)
            && seen.insert(pack.id)
        {
            out.push(pack);
        }
    }
    if out.is_empty() {
        return out;
    }

    // Include VAD + TinyPar always, plus TinyLID when 2+ languages or Hinglish/multi-pack active.
    if let Some(vad) = REQUIRED_ARTIFACTS.iter().find(|a| a.id == "vad")
        && seen.insert(vad.id)
    {
        out.push(vad);
    }
    if (need_lid || out.len() > 1)
        && let Some(lid) = REQUIRED_ARTIFACTS.iter().find(|a| a.id == "lid")
        && seen.insert(lid.id)
    {
        out.push(lid);
    }
    if let Some(para) = REQUIRED_ARTIFACTS.iter().find(|a| a.id == "para")
        && seen.insert(para.id)
    {
        out.push(para);
    }
    out
}

/// Resolves all artifacts required to run the given language codes (`"en"`, `"ta"`, `"fr"`, etc.).
pub fn artifacts_for_language_codes(codes: &[String]) -> Vec<&'static ModelArtifact> {
    let mut pack_ids: Vec<&'static str> = Vec::new();
    let mut need_lid = codes.len() > 1;
    for code in codes {
        if code == "hi" {
            need_lid = true;
        }
        if let Some(entry) = catalog_language_by_code(code)
            && !pack_ids.contains(&entry.pack_id)
        {
            pack_ids.push(entry.pack_id);
        }
    }
    if pack_ids.is_empty() {
        pack_ids.push("asr-en");
    }
    artifacts_for_pack_ids(&pack_ids, need_lid)
}

/// Validates that `HF_BASE` stays intact (used cleanly by tests).
pub const TINYASR_HF_BASE: &str = HF_BASE;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_39_packs_have_valid_sha256_and_resolve_every_language() {
        assert_eq!(ALL_PACK_ARTIFACTS.len(), 39);
        for p in ALL_PACK_ARTIFACTS {
            assert_eq!(p.gz_sha256.len(), 64, "bad sha length for {}", p.id);
            assert!(
                p.gz_sha256.chars().all(|c| c.is_ascii_hexdigit()),
                "non-hex sha for {}",
                p.id
            );
            assert!(p.compressed_bytes > 10_000_000, "unexpected small size {}", p.id);
            assert!(p.url.starts_with(TINYASR_HF_BASE));
        }

        // Every CatalogLanguage resolves cleanly to an existing pack artifact.
        for lang in ALL_CATALOG_LANGUAGES {
            assert!(
                pack_by_id(lang.pack_id).is_some(),
                "missing pack {} for {}",
                lang.pack_id,
                lang.code
            );
        }

        // Marathi + Urdu share the Hindi/Hinglish pack.
        assert_eq!(
            catalog_language_by_code("mr").expect("mr").pack_id,
            "asr-hi"
        );
        // Tamil shares the South Indian pack with Telugu, Kannada, Malayalam.
        assert_eq!(
            catalog_language_by_code("ta").expect("ta").pack_id,
            "pack-ta-te-kn-ml"
        );
    }
}
