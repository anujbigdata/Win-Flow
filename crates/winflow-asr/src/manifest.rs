//! Signed OTA manifest types, canonical Ed25519 payload builder, and compatibility planner
//! for selective TinyASR model updates.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::catalog::{
    LEGACY_EN_RU_UK_UNPACKED, ModelArtifact, REQUIRED_ARTIFACTS, constant_time_hex_eq,
    has_legacy_en_only,
};
use crate::catalog_all::{ALL_CATALOG_LANGUAGES, ALL_PACK_ARTIFACTS, pack_by_id};

pub const MODELS_MANIFEST_SCHEMA: u32 = 1;
pub const MODELS_MANIFEST_SIGNING_DOMAIN: &str = "winflow-models-v1";
pub const DEFAULT_MODELS_MANIFEST_URL: &str =
    "https://github.com/anujbigdata/Win-Flow/releases/download/models-latest/models-manifest.json";
pub const MODELS_STATE_FILENAME: &str = ".manifest-state.json";
pub const ALLOWED_HF_MODEL_PREFIX: &str = "https://huggingface.co/TelegramMessenger/TinyASR/";
pub const MAX_MANIFEST_COMPRESSED_BYTES: u64 = 256 * 1024 * 1024;

const LEGACY_EN_RU_UK_GZ_SHA256: &str =
    "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53";
const LEGACY_EN_RU_UK_BYTES: u64 = 33_400_935;

/// Single downloadable model artifact described inside `models-manifest.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestModelEntry {
    pub id: String,
    pub gz_filename: String,
    pub unpacked_filename: String,
    pub compressed_bytes: u64,
    pub gz_sha256: String,
    pub url: String,
    pub min_tinyasr_version: u32,
    #[serde(default)]
    pub langs: Vec<String>,
    #[serde(default)]
    pub notes: String,
}

/// Remote signed index of TinyASR model packs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelsManifest {
    pub schema: u32,
    pub sequence: u64,
    pub generated_at: String,
    pub upstream_commit: String,
    pub models: Vec<ManifestModelEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

/// Locally persisted record tracking the compressed archive SHA-256 that produced an unpacked model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledModelRecord {
    pub id: String,
    pub unpacked_filename: String,
    pub compressed_bytes: u64,
    pub gz_sha256: String,
}

/// Persisted `.manifest-state.json` state inside `%LOCALAPPDATA%\WinFlow\models\`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalModelsState {
    pub schema: u32,
    #[serde(default)]
    pub last_manifest_sequence: u64,
    #[serde(default)]
    pub installed: BTreeMap<String, InstalledModelRecord>,
}

impl Default for LocalModelsState {
    fn default() -> Self {
        Self {
            schema: MODELS_MANIFEST_SCHEMA,
            last_manifest_sequence: 0,
            installed: BTreeMap::new(),
        }
    }
}

impl LocalModelsState {
    /// Loads `%LOCALAPPDATA%\WinFlow\models\.manifest-state.json` or baselines known files on disk.
    pub fn load_or_seed(models_dir: &Path) -> Self {
        let state_path = models_dir.join(MODELS_STATE_FILENAME);
        let mut state: Self = fs::read_to_string(&state_path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .filter(|s: &Self| s.schema == MODELS_MANIFEST_SCHEMA)
            .unwrap_or_default();

        // Remove stale entries whose unpacked files no longer exist on disk.
        state
            .installed
            .retain(|_, rec| file_non_empty(&models_dir.join(&rec.unpacked_filename)));

        // Seed any compiled-in baseline artifacts present on disk that aren't recorded yet.
        for art in REQUIRED_ARTIFACTS.iter().chain(ALL_PACK_ARTIFACTS.iter()) {
            if state.installed.contains_key(art.id) {
                continue;
            }
            if file_non_empty(&models_dir.join(art.unpacked_filename)) {
                state.installed.insert(
                    art.id.to_owned(),
                    InstalledModelRecord {
                        id: art.id.to_owned(),
                        unpacked_filename: art.unpacked_filename.to_owned(),
                        compressed_bytes: art.compressed_bytes,
                        gz_sha256: art.gz_sha256.to_owned(),
                    },
                );
            } else if art.id == "asr-en" && has_legacy_en_only(models_dir) {
                state.installed.insert(
                    "asr-en".to_owned(),
                    InstalledModelRecord {
                        id: "asr-en".to_owned(),
                        unpacked_filename: LEGACY_EN_RU_UK_UNPACKED.to_owned(),
                        compressed_bytes: LEGACY_EN_RU_UK_BYTES,
                        gz_sha256: LEGACY_EN_RU_UK_GZ_SHA256.to_owned(),
                    },
                );
            }
        }

        state
    }

    pub fn record_installed(
        &mut self,
        id: &str,
        unpacked_filename: &str,
        compressed_bytes: u64,
        gz_sha256: &str,
    ) {
        self.schema = MODELS_MANIFEST_SCHEMA;
        self.installed.insert(
            id.to_owned(),
            InstalledModelRecord {
                id: id.to_owned(),
                unpacked_filename: unpacked_filename.to_owned(),
                compressed_bytes,
                gz_sha256: gz_sha256.to_ascii_lowercase(),
            },
        );
    }

    pub fn save_atomic(&self, models_dir: &Path) -> Result<(), String> {
        fs::create_dir_all(models_dir)
            .map_err(|e| format!("create models dir `{}`: {e}", models_dir.display()))?;
        let dst = models_dir.join(MODELS_STATE_FILENAME);
        let tmp = models_dir.join(format!("{MODELS_STATE_FILENAME}.{}.tmp", std::process::id()));
        let _ = fs::remove_file(&tmp);

        let body = serde_json::to_string_pretty(self)
            .map_err(|e| format!("serialize manifest state: {e}"))?;
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("open temp manifest state: {e}"))?;
        f.write_all(body.as_bytes())
            .and_then(|_| f.sync_all())
            .map_err(|e| {
                let _ = fs::remove_file(&tmp);
                format!("write temp manifest state: {e}")
            })?;
        drop(f);
        fs::rename(&tmp, &dst).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("rename manifest state: {e}")
        })
    }
}

/// Actionable model update candidate validated against compatibility and origin rules.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelUpdateEntry {
    pub entry: ManifestModelEntry,
    pub replaces_legacy_en: bool,
}

/// Result of comparing a verified `ModelsManifest` against the user's installed models & binary ABI.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelUpdatePlan {
    pub manifest_sequence: u64,
    pub upstream_commit: String,
    pub compatible_updates: Vec<ModelUpdateEntry>,
    pub incompatible_app_required: Vec<ManifestModelEntry>,
}

/// Validates a single manifest entry against safe filename, URL origin, size, and SHA-256 rules.
pub fn validate_manifest_entry(entry: &ManifestModelEntry) -> Result<(), String> {
    if entry.id.trim().is_empty() || has_control_chars(&entry.id) {
        return Err("manifest entry has empty or invalid id".to_owned());
    }
    validate_safe_single_filename(&entry.gz_filename, "gz_filename")?;
    validate_safe_single_filename(&entry.unpacked_filename, "unpacked_filename")?;

    if !entry.url.starts_with(ALLOWED_HF_MODEL_PREFIX) || has_control_chars(&entry.url) {
        return Err(format!("refusing untrusted model URL `{}`", entry.url));
    }
    if entry.compressed_bytes == 0 || entry.compressed_bytes > MAX_MANIFEST_COMPRESSED_BYTES {
        return Err(format!(
            "model `{}` compressed_bytes {} out of allowed range",
            entry.id, entry.compressed_bytes
        ));
    }
    if entry.gz_sha256.len() != 64 || !entry.gz_sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("model `{}` has invalid SHA-256 hex digest", entry.id));
    }
    if has_control_chars(&entry.notes) {
        return Err(format!("model `{}` notes contain control characters", entry.id));
    }
    for lang in &entry.langs {
        if has_control_chars(lang) {
            return Err(format!("model `{}` lang contains control characters", entry.id));
        }
    }
    Ok(())
}

/// Builds the canonical NUL-delimited byte tuple signed/verified via Ed25519.
///
/// The `signature` field itself is excluded, and entries are sorted deterministically by `(id, gz_filename)`.
pub fn manifest_signing_message(manifest: &ModelsManifest) -> Result<Vec<u8>, String> {
    if manifest.schema != MODELS_MANIFEST_SCHEMA {
        return Err(format!("unsupported models manifest schema {}", manifest.schema));
    }
    if has_control_chars(&manifest.generated_at) || has_control_chars(&manifest.upstream_commit) {
        return Err("manifest header contains control characters".to_owned());
    }

    let mut sorted: Vec<&ManifestModelEntry> = manifest.models.iter().collect();
    sorted.sort_by(|a, b| {
        a.id.cmp(&b.id)
            .then_with(|| a.gz_filename.cmp(&b.gz_filename))
    });

    let mut out = Vec::with_capacity(4096);
    push_tuple_field(&mut out, MODELS_MANIFEST_SIGNING_DOMAIN)?;
    push_tuple_field(&mut out, &manifest.schema.to_string())?;
    push_tuple_field(&mut out, &manifest.sequence.to_string())?;
    push_tuple_field(&mut out, &manifest.generated_at)?;
    push_tuple_field(&mut out, &manifest.upstream_commit)?;
    push_tuple_field(&mut out, &sorted.len().to_string())?;

    for entry in sorted {
        validate_manifest_entry(entry)?;
        push_tuple_field(&mut out, &entry.id)?;
        push_tuple_field(&mut out, &entry.gz_filename)?;
        push_tuple_field(&mut out, &entry.unpacked_filename)?;
        push_tuple_field(&mut out, &entry.compressed_bytes.to_string())?;
        push_tuple_field(&mut out, &entry.gz_sha256.to_ascii_lowercase())?;
        push_tuple_field(&mut out, &entry.url)?;
        push_tuple_field(&mut out, &entry.min_tinyasr_version.to_string())?;
        push_tuple_field(&mut out, &entry.langs.join(","))?;
        push_tuple_field(&mut out, &entry.notes)?;
    }

    Ok(out)
}

/// Computes which already-installed local packs have verified newer releases in `manifest`
/// and filters them by `min_tinyasr_version <= engine_version`.
pub fn plan_model_updates(
    manifest: &ModelsManifest,
    models_dir: &Path,
    state: &LocalModelsState,
    engine_version: u32,
) -> Result<ModelUpdatePlan, String> {
    if manifest.schema != MODELS_MANIFEST_SCHEMA {
        return Err(format!("unsupported models manifest schema {}", manifest.schema));
    }
    if manifest.sequence < state.last_manifest_sequence {
        return Err(format!(
            "manifest sequence {} is older than previously applied sequence {}",
            manifest.sequence, state.last_manifest_sequence
        ));
    }

    let legacy_en_present = has_legacy_en_only(models_dir);
    let mut plan = ModelUpdatePlan {
        manifest_sequence: manifest.sequence,
        upstream_commit: manifest.upstream_commit.clone(),
        compatible_updates: Vec::new(),
        incompatible_app_required: Vec::new(),
    };

    for entry in &manifest.models {
        validate_manifest_entry(entry)?;

        let new_file_exists = file_non_empty(&models_dir.join(&entry.unpacked_filename));
        let recorded = state.installed.get(&entry.id);
        let recorded_exists =
            recorded.is_some_and(|r| file_non_empty(&models_dir.join(&r.unpacked_filename)));
        let legacy_en_match = entry.id == "asr-en" && legacy_en_present;

        if !new_file_exists && !recorded_exists && !legacy_en_match {
            continue;
        }

        let current_matches = if legacy_en_match {
            false
        } else if let Some(rec) = recorded {
            rec.unpacked_filename == entry.unpacked_filename
                && constant_time_hex_eq(&rec.gz_sha256, &entry.gz_sha256)
        } else if let Some(base) = baseline_artifact_by_id(&entry.id) {
            base.unpacked_filename == entry.unpacked_filename
                && constant_time_hex_eq(base.gz_sha256, &entry.gz_sha256)
        } else {
            false
        };

        if current_matches {
            continue;
        }

        if entry.min_tinyasr_version > engine_version {
            plan.incompatible_app_required.push(entry.clone());
        } else {
            plan.compatible_updates.push(ModelUpdateEntry {
                entry: entry.clone(),
                replaces_legacy_en: legacy_en_match,
            });
        }
    }

    Ok(plan)
}

/// Builds a baseline manifest entry list from Win-Flow's compiled-in selective + full catalog.
pub fn catalog_manifest_entries() -> Vec<ManifestModelEntry> {
    let mut entries: Vec<ManifestModelEntry> = Vec::new();
    let mut seen_ids: Vec<&'static str> = Vec::new();

    for art in REQUIRED_ARTIFACTS.iter().chain(ALL_PACK_ARTIFACTS.iter()) {
        if seen_ids.contains(&art.id) {
            continue;
        }
        seen_ids.push(art.id);

        let langs = match art.id {
            "asr-en" => vec![
                "en-US".to_owned(),
                "en-CA".to_owned(),
                "en-GB".to_owned(),
                "en-AU".to_owned(),
            ],
            "vad" => vec!["silero-vad".to_owned()],
            "lid" => vec!["tinylid".to_owned()],
            "para" => vec!["tinypar".to_owned()],
            other => ALL_CATALOG_LANGUAGES
                .iter()
                .filter(|c| c.pack_id == other)
                .map(|c| c.asr_code.to_owned())
                .collect(),
        };

        let min_ver = if art.id == "asr-en" { 11 } else { 10 };
        let notes = if art.id == "asr-en" {
            "New v11 English acoustic model (-26% fewer errors).".to_owned()
        } else {
            String::new()
        };

        entries.push(ManifestModelEntry {
            id: art.id.to_owned(),
            gz_filename: art.gz_filename.to_owned(),
            unpacked_filename: art.unpacked_filename.to_owned(),
            compressed_bytes: art.compressed_bytes,
            gz_sha256: art.gz_sha256.to_owned(),
            url: art.url.to_owned(),
            min_tinyasr_version: min_ver,
            langs,
            notes,
        });
    }

    entries
}

fn baseline_artifact_by_id(id: &str) -> Option<&'static ModelArtifact> {
    REQUIRED_ARTIFACTS
        .iter()
        .find(|a| a.id == id)
        .or_else(|| pack_by_id(id))
}

fn file_non_empty(path: &Path) -> bool {
    path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
}

fn has_control_chars(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7f)
}

fn validate_safe_single_filename(name: &str, label: &str) -> Result<(), String> {
    if name.trim().is_empty()
        || has_control_chars(name)
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
    {
        return Err(format!("invalid {label} `{name}`"));
    }
    Ok(())
}

fn push_tuple_field(out: &mut Vec<u8>, value: &str) -> Result<(), String> {
    if has_control_chars(value) {
        return Err("signing tuple field contains control character".to_owned());
    }
    out.extend_from_slice(value.as_bytes());
    out.push(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> std::path::PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("winflow_manifest_test_{label}_{stamp}"));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    fn sample_entry(id: &str, unpacked: &str, sha_fill: char, min_ver: u32) -> ManifestModelEntry {
        ManifestModelEntry {
            id: id.to_owned(),
            gz_filename: format!("{unpacked}.gz"),
            unpacked_filename: unpacked.to_owned(),
            compressed_bytes: 12_345_678,
            gz_sha256: std::iter::repeat_n(sha_fill, 64).collect(),
            url: format!("{ALLOWED_HF_MODEL_PREFIX}resolve/main/models/{unpacked}.gz"),
            min_tinyasr_version: min_ver,
            langs: vec!["en-US".to_owned()],
            notes: "test".to_owned(),
        }
    }

    #[test]
    fn manifest_signing_message_is_deterministic_across_entry_order() {
        let e1 = sample_entry("asr-en", "en.tzf", 'a', 11);
        let e2 = sample_entry("vad", "silero_vad.onnx", 'b', 10);

        let m1 = ModelsManifest {
            schema: MODELS_MANIFEST_SCHEMA,
            sequence: 42,
            generated_at: "2027-01-02T00:00:00Z".to_owned(),
            upstream_commit: "1aeee83863b9".to_owned(),
            models: vec![e1.clone(), e2.clone()],
            signature: Some("sig-one".to_owned()),
        };
        let m2 = ModelsManifest {
            schema: MODELS_MANIFEST_SCHEMA,
            sequence: 42,
            generated_at: "2027-01-02T00:00:00Z".to_owned(),
            upstream_commit: "1aeee83863b9".to_owned(),
            models: vec![e2, e1],
            signature: None,
        };

        let msg1 = manifest_signing_message(&m1).expect("msg1");
        let msg2 = manifest_signing_message(&m2).expect("msg2");
        assert_eq!(msg1, msg2);
    }

    #[test]
    fn plan_model_updates_gates_incompatible_versions_and_detects_legacy_en() {
        let dir = unique_temp_dir("compat");
        fs::write(dir.join(LEGACY_EN_RU_UK_UNPACKED), b"legacy").expect("write legacy en");
        fs::write(dir.join("silero_vad.onnx"), b"vad").expect("write vad");
        fs::write(dir.join("hi-mr-ur.tzf"), b"hi").expect("write hi");

        let mut state = LocalModelsState::load_or_seed(&dir);
        state.record_installed(
            "vad",
            "silero_vad.onnx",
            1_936_861,
            "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
        );

        let manifest = ModelsManifest {
            schema: MODELS_MANIFEST_SCHEMA,
            sequence: 5,
            generated_at: "2027-01-02T00:00:00Z".to_owned(),
            upstream_commit: "abc123".to_owned(),
            models: vec![
                // Legacy en-ru-uk present -> en.tzf compatible upgrade
                sample_entry("asr-en", "en.tzf", 'c', 11),
                // Future incompatible VAD requires tinyasr v12
                sample_entry("vad", "silero_vad.onnx", 'd', 12),
                // Uninstalled Tamil pack must NOT be downloaded silently
                sample_entry("pack-ta-te-kn-ml", "ta-te-kn-ml.tzf", 'e', 10),
                // Unchanged Hindi stays skipped
                ManifestModelEntry {
                    id: "asr-hi".to_owned(),
                    gz_filename: "hi-mr-ur.tzf.gz".to_owned(),
                    unpacked_filename: "hi-mr-ur.tzf".to_owned(),
                    compressed_bytes: 31_845_582,
                    gz_sha256: "e3e961db0dfb0fc7508b70015280a1e7aae97d5a458840ca08b7d475e59a94ed"
                        .to_owned(),
                    url: format!("{ALLOWED_HF_MODEL_PREFIX}resolve/main/models/hi-mr-ur.tzf.gz"),
                    min_tinyasr_version: 10,
                    langs: vec!["hi".to_owned()],
                    notes: String::new(),
                },
            ],
            signature: None,
        };

        let plan = plan_model_updates(&manifest, &dir, &state, 11).expect("plan");
        assert_eq!(plan.compatible_updates.len(), 1);
        assert_eq!(plan.compatible_updates[0].entry.id, "asr-en");
        assert!(plan.compatible_updates[0].replaces_legacy_en);

        assert_eq!(plan.incompatible_app_required.len(), 1);
        assert_eq!(plan.incompatible_app_required[0].id, "vad");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_manifest_entry_rejects_traversal_and_foreign_urls() {
        let mut bad_url = sample_entry("asr-en", "en.tzf", 'a', 11);
        bad_url.url = "https://evil.example.com/en.tzf.gz".to_owned();
        assert!(validate_manifest_entry(&bad_url).is_err());

        let mut bad_name = sample_entry("asr-en", "../en.tzf", 'a', 11);
        bad_name.gz_filename = "en.tzf.gz".to_owned();
        assert!(validate_manifest_entry(&bad_name).is_err());
    }
}
