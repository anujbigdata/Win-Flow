//! Cryptographically signed OTA model manifest checker (`models-manifest.json`).
//!
//! Fetches `models-manifest.json`, verifies its Ed25519 signature against Win-Flow's
//! trusted `RELEASE_PUBLIC_KEY` (via `rune_update::trust::verify_signature_strict`), enforces
//! `min_tinyasr_version <= tinyasr_engine_version()`, and plans selective updates only for
//! packs the user already has installed on disk.

#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

use rune_update::transport::{HttpRequest, Transport as _, UreqTransport};
use serde::{Deserialize, Serialize};
use winflow_asr::has_legacy_en_only;
use winflow_asr::manifest::{
    DEFAULT_MODELS_MANIFEST_URL, LocalModelsState, ManifestModelEntry, ModelUpdatePlan,
    ModelsManifest, manifest_signing_message, plan_model_updates,
};
use winflow_asr::tinyasr_engine_version;

use crate::bridge::OrchestratorEvent;
use crate::downloader::humanize_network_error;
use crate::updater::resolve_public_keys;

const MAX_MANIFEST_BYTES: usize = 512 * 1024;
const MANIFEST_FETCH_TIMEOUT: Duration = Duration::from_secs(12);

/// Lifecycle state for OTA TinyASR model pack updates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ModelsUpdatePhase {
    Idle,
    Checking,
    UpToDate,
    Available {
        count: usize,
        total_bytes: u64,
        upstream_commit: String,
        notes: String,
    },
    AppUpgradeRequired {
        incompatible_count: usize,
    },
    Applying,
    Error {
        message: String,
    },
}

/// UI-safe snapshot of OTA model manifest state (`UiSnapshot::models_update`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ModelsUpdateUiState {
    pub phase: ModelsUpdatePhase,
    #[serde(default)]
    pub pending_entries: Vec<ManifestModelEntry>,
    #[serde(default)]
    pub manifest_sequence: u64,
    #[serde(default)]
    pub incompatible_count: usize,
    #[serde(default)]
    pub engine_version: u32,
}

impl Default for ModelsUpdateUiState {
    fn default() -> Self {
        Self::for_headless()
    }
}

impl ModelsUpdateUiState {
    pub(crate) fn for_headless() -> Self {
        Self {
            phase: ModelsUpdatePhase::UpToDate,
            pending_entries: Vec::new(),
            manifest_sequence: 0,
            incompatible_count: 0,
            engine_version: tinyasr_engine_version(),
        }
    }

    pub(crate) fn initial(models_dir: &Path) -> Self {
        let engine_version = tinyasr_engine_version();
        let phase = if has_legacy_en_only(models_dir) {
            ModelsUpdatePhase::Available {
                count: 1,
                total_bytes: 35_370_459,
                upstream_commit: "1aeee83863b9".to_owned(),
                notes: "New English v11 acoustic model (-26% fewer errors).".to_owned(),
            }
        } else {
            ModelsUpdatePhase::Idle
        };
        Self {
            phase,
            pending_entries: Vec::new(),
            manifest_sequence: 0,
            incompatible_count: 0,
            engine_version,
        }
    }
}

/// Strict Ed25519 verification of a parsed `ModelsManifest` against trusted `public_keys`.
pub(crate) fn verify_models_manifest(
    manifest: &ModelsManifest,
    public_keys: &[[u8; 32]],
) -> Result<(), String> {
    let sig = manifest
        .signature
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "models manifest is missing required Ed25519 signature".to_owned())?;
    let payload = manifest_signing_message(manifest)?;
    rune_update::trust::verify_signature_strict(public_keys, &payload, sig)
        .map_err(|e| format!("models manifest signature invalid: {e}"))
}

fn manifest_url_override() -> Option<String> {
    #[cfg(debug_assertions)]
    {
        std::env::var("WINFLOW_MODELS_MANIFEST_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

enum FetchResult {
    NotFound,
    Plan(ModelUpdatePlan),
}

fn read_manifest_bytes(url: &str) -> Result<Option<Vec<u8>>, String> {
    if cfg!(any(test, debug_assertions)) && url.starts_with("file://") {
        let raw_path = url.trim_start_matches("file://").trim_start_matches('/');
        let path = PathBuf::from(raw_path.replace('/', std::path::MAIN_SEPARATOR_STR));
        let bytes =
            fs::read(&path).map_err(|e| format!("reading local manifest `{}`: {e}", path.display()))?;
        return Ok(Some(bytes));
    }
    if !url.starts_with("https://") {
        return Err("models manifest URL must use HTTPS".to_owned());
    }

    let transport = UreqTransport::new();
    let req = HttpRequest {
        url: url.to_owned(),
        headers: vec![("User-Agent".to_owned(), "Win-Flow-ModelUpdater/0.1".to_owned())],
        timeout: Some(MANIFEST_FETCH_TIMEOUT),
    };
    let mut resp = transport
        .get_with_idle_timeout(&req, Some(MANIFEST_FETCH_TIMEOUT))
        .map_err(|e| humanize_network_error(&e))?;

    if resp.status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&resp.status) {
        return Err(format!("Manifest server returned HTTP {}", resp.status));
    }

    let mut out = Vec::with_capacity(8192);
    let mut buf = [0u8; 8192];
    loop {
        match resp.body.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if out.len().saturating_add(n) > MAX_MANIFEST_BYTES {
                    return Err("models manifest exceeded 512 KiB size limit".to_owned());
                }
                if let Some(slice) = buf.get(..n) {
                    out.extend_from_slice(slice);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("reading models manifest body: {e}")),
        }
    }
    Ok(Some(out))
}

fn fetch_and_plan(models_dir: &Path, url: &str) -> Result<FetchResult, String> {
    let Some(bytes) = read_manifest_bytes(url)? else {
        return Ok(FetchResult::NotFound);
    };
    let manifest: ModelsManifest = serde_json::from_slice(&bytes)
        .map_err(|e| format!("parsing models-manifest.json: {e}"))?;
    let keys = resolve_public_keys();
    verify_models_manifest(&manifest, &keys)?;

    let state = LocalModelsState::load_or_seed(models_dir);
    let plan = plan_model_updates(&manifest, models_dir, &state, tinyasr_engine_version())?;
    Ok(FetchResult::Plan(plan))
}

/// Spawns an off-UI check against `models-manifest.json` and emits
/// [`OrchestratorEvent::ModelsManifestChecked`].
pub(crate) fn check_models_manifest_async(
    models_dir: PathBuf,
    manual: bool,
    orch_tx: Sender<OrchestratorEvent>,
) {
    let url = manifest_url_override().unwrap_or_else(|| DEFAULT_MODELS_MANIFEST_URL.to_owned());
    let _ = thread::Builder::new()
        .name("winflow-model-check".to_owned())
        .spawn(move || {
            let outcome = match fetch_and_plan(&models_dir, &url) {
                Ok(FetchResult::NotFound) => Ok(None),
                Ok(FetchResult::Plan(plan)) => Ok(Some(plan)),
                Err(err) => Err(err),
            };
            let _ = orch_tx.send(OrchestratorEvent::ModelsManifestChecked { manual, outcome });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune_update::packaging::manifest::generate_keypair;
    use rune_update::trust::sign_message;
    use winflow_asr::manifest::MODELS_MANIFEST_SCHEMA;

    fn signed_sample_manifest() -> (ModelsManifest, [u8; 32]) {
        let kp = generate_keypair().expect("keygen");
        let mut manifest = ModelsManifest {
            schema: MODELS_MANIFEST_SCHEMA,
            sequence: 10,
            generated_at: "2027-01-02T00:00:00Z".to_owned(),
            upstream_commit: "1aeee83863b9fd795a8b994965d379735dfdab67".to_owned(),
            models: vec![ManifestModelEntry {
                id: "asr-en".to_owned(),
                gz_filename: "en.tzf.gz".to_owned(),
                unpacked_filename: "en.tzf".to_owned(),
                compressed_bytes: 35_370_459,
                gz_sha256: "90099a89382206519d84202a902d818cac6779187932e2b1f4571c48ba314574"
                    .to_owned(),
                url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/en.tzf.gz"
                    .to_owned(),
                min_tinyasr_version: 11,
                langs: vec!["en-US".to_owned()],
                notes: "New English acoustic model".to_owned(),
            }],
            signature: None,
        };
        let payload = manifest_signing_message(&manifest).expect("payload");
        manifest.signature = Some(sign_message(kp.secret_key(), &payload));
        (manifest, kp.public_key)
    }

    #[test]
    fn signed_models_manifest_verifies_and_rejects_tampering() {
        let (mut manifest, pub_key) = signed_sample_manifest();
        assert!(verify_models_manifest(&manifest, &[pub_key]).is_ok());

        // Unsigned manifest must fail closed.
        let mut unsigned = manifest.clone();
        unsigned.signature = None;
        assert!(verify_models_manifest(&unsigned, &[pub_key]).is_err());

        // Tampered SHA-256 must fail signature check.
        manifest.models[0].gz_sha256 = "f".repeat(64);
        assert!(verify_models_manifest(&manifest, &[pub_key]).is_err());
    }
}
