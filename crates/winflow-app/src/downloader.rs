//! Streaming model pack downloader using `rune-http` + Windows Schannel (`UreqTransport`),
//! with byte-level speed/progress, instant cancellation, SHA-256 verification, and 128 MiB gzip cap.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use rune::Live;
use rune_update::transport::{HttpRequest, Transport, TransportError, UreqTransport};
use serde::{Deserialize, Serialize};
use winflow_asr::catalog::{
    LEGACY_EN_RU_UK_UNPACKED, ModelArtifact, StreamingSha256, constant_time_hex_eq, gunzip_file,
    missing_artifacts_for,
};
use winflow_asr::manifest::{LocalModelsState, ManifestModelEntry, validate_manifest_entry};

use crate::bridge::{ModelFileStatus, OrchestratorEvent, collect_model_statuses};

const DOWNLOAD_CHUNK_BYTES: usize = 32 * 1024;
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(80);
const IDLE_READ_TIMEOUT: Duration = Duration::from_secs(20);
const ALLOWED_MODEL_PREFIX: &str = "https://huggingface.co/TelegramMessenger/TinyASR/";

#[derive(Clone, Debug)]
struct DownloadSpec {
    id: String,
    gz_filename: String,
    unpacked_filename: String,
    compressed_bytes: u64,
    gz_sha256: String,
    url: String,
}

impl From<&ModelArtifact> for DownloadSpec {
    fn from(art: &ModelArtifact) -> Self {
        Self {
            id: art.id.to_owned(),
            gz_filename: art.gz_filename.to_owned(),
            unpacked_filename: art.unpacked_filename.to_owned(),
            compressed_bytes: art.compressed_bytes,
            gz_sha256: art.gz_sha256.to_owned(),
            url: art.url.to_owned(),
        }
    }
}

impl From<ManifestModelEntry> for DownloadSpec {
    fn from(entry: ManifestModelEntry) -> Self {
        Self {
            id: entry.id,
            gz_filename: entry.gz_filename,
            unpacked_filename: entry.unpacked_filename,
            compressed_bytes: entry.compressed_bytes,
            gz_sha256: entry.gz_sha256,
            url: entry.url,
        }
    }
}

/// Per-file lifecycle state rendered in the Onboarding download list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ModelDownloadPhase {
    Pending,
    Downloading { percent: u8 },
    Verifying,
    Installed,
    Failed(String),
}

/// Validates that a model URL stays pinned to our expected HTTPS origin.
pub(crate) fn validate_model_url(url: &str) -> Result<(), String> {
    if url.starts_with(ALLOWED_MODEL_PREFIX) && !url.chars().any(char::is_control) {
        Ok(())
    } else {
        Err("Refusing unexpected model download origin".to_owned())
    }
}

/// Formats bytes/sec throughput cleanly (`"4.6 MB/s"` or `"512 KB/s"`).
pub(crate) fn format_speed(bps: u64) -> String {
    if bps == 0 {
        return "Starting...".to_owned();
    }
    let mib_per_sec = bps as f64 / (1024.0 * 1024.0);
    if mib_per_sec >= 0.1 {
        format!("{mib_per_sec:.1} MB/s")
    } else {
        let kib = bps as f64 / 1024.0;
        format!("{kib:.0} KB/s")
    }
}

/// Translates transport / TLS errors into clear offline recovery guidance.
pub(crate) fn humanize_network_error(err: &TransportError) -> String {
    let raw = err.to_string();
    let lower = raw.to_lowercase();
    if lower.contains("dns")
        || lower.contains("resolve")
        || lower.contains("no such host")
        || lower.contains("unreachable")
        || lower.contains("timed out")
        || lower.contains("connection refused")
        || lower.contains("reset")
    {
        "You appear to be offline or HuggingFace is unreachable right now. Check your internet connection and retry.".to_owned()
    } else if matches!(err, TransportError::Tls(_)) {
        format!("Secure HTTPS/TLS handshake failed ({raw}). Check system clock or proxy settings.")
    } else {
        format!("Download interrupted: {raw}")
    }
}

/// Runs selective streaming download + SHA-256 verification + atomic gunzip for `selected`.
pub(crate) fn run_selective_download_worker(
    models_dir: &Path,
    selected: Vec<&'static ModelArtifact>,
    cancel: Arc<AtomicBool>,
    live_progress: Arc<Live<f32>>,
    orch_tx: Sender<OrchestratorEvent>,
) {
    if let Err(err) = fs::create_dir_all(models_dir) {
        let _ = orch_tx.send(OrchestratorEvent::DownloadFinished {
            ok: false,
            cancelled: false,
            error: Some(format!("Could not create models folder: {err}")),
            message: format!("Could not create models folder: {err}"),
            model_statuses: collect_model_statuses(models_dir),
            file_phases: Vec::new(),
        });
        return;
    }

    let missing = missing_artifacts_for(models_dir, &selected);
    let specs: Vec<DownloadSpec> = missing.into_iter().map(DownloadSpec::from).collect();
    run_specs_download_worker(
        models_dir,
        specs,
        selected.iter().map(|a| a.id.to_owned()).collect(),
        None,
        Vec::new(),
        None,
        cancel,
        live_progress,
        orch_tx,
    );
}

/// Applies verified OTA model updates from a signed `ModelsManifest` (`min_tinyasr_version`
/// already checked by caller), updates `.manifest-state.json`, and cleans up legacy `en-ru-uk.tzf`
/// when `ru`/`uk` are not enabled.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_manifest_update_worker(
    models_dir: &Path,
    updates: Vec<ManifestModelEntry>,
    manifest_sequence: u64,
    enabled_languages: Vec<String>,
    selected_extra: Option<String>,
    cancel: Arc<AtomicBool>,
    live_progress: Arc<Live<f32>>,
    orch_tx: Sender<OrchestratorEvent>,
) {
    for entry in &updates {
        if let Err(err) = validate_manifest_entry(entry) {
            let _ = orch_tx.send(OrchestratorEvent::DownloadFinished {
                ok: false,
                cancelled: false,
                error: Some(err.clone()),
                message: err,
                model_statuses: collect_model_statuses(models_dir),
                file_phases: Vec::new(),
            });
            return;
        }
    }
    let all_ids: Vec<String> = updates.iter().map(|u| u.id.clone()).collect();
    let specs: Vec<DownloadSpec> = updates.into_iter().map(DownloadSpec::from).collect();
    run_specs_download_worker(
        models_dir,
        specs,
        all_ids,
        Some(manifest_sequence),
        enabled_languages,
        selected_extra,
        cancel,
        live_progress,
        orch_tx,
    );
}

#[allow(clippy::too_many_arguments)]
fn run_specs_download_worker(
    models_dir: &Path,
    specs: Vec<DownloadSpec>,
    requested_ids: Vec<String>,
    manifest_sequence: Option<u64>,
    enabled_languages: Vec<String>,
    selected_extra: Option<String>,
    cancel: Arc<AtomicBool>,
    live_progress: Arc<Live<f32>>,
    orch_tx: Sender<OrchestratorEvent>,
) {
    if let Err(err) = fs::create_dir_all(models_dir) {
        let _ = orch_tx.send(OrchestratorEvent::DownloadFinished {
            ok: false,
            cancelled: false,
            error: Some(format!("Could not create models folder: {err}")),
            message: format!("Could not create models folder: {err}"),
            model_statuses: collect_model_statuses(models_dir),
            file_phases: Vec::new(),
        });
        return;
    }

    let mut phases: Vec<(String, ModelDownloadPhase)> = requested_ids
        .iter()
        .map(|id| {
            let st = if specs.iter().any(|s| &s.id == id) {
                ModelDownloadPhase::Pending
            } else {
                ModelDownloadPhase::Installed
            };
            (id.clone(), st)
        })
        .collect();

    if specs.is_empty() {
        live_progress.set(1.0);
        let _ = orch_tx.send(OrchestratorEvent::DownloadFinished {
            ok: true,
            cancelled: false,
            error: None,
            message: "All selected offline language models are installed and verified.".to_owned(),
            model_statuses: collect_model_statuses(models_dir),
            file_phases: phases,
        });
        return;
    }

    let total_bytes: u64 = specs.iter().map(|a| a.compressed_bytes).sum();
    let total_files = specs.len();
    let transport = UreqTransport::new();
    let started_all = Instant::now();
    let mut completed_bytes: u64 = 0;
    let mut local_state = LocalModelsState::load_or_seed(models_dir);

    for (idx, spec) in specs.into_iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            live_progress.set(0.0);
            let _ = orch_tx.send(OrchestratorEvent::DownloadFinished {
                ok: false,
                cancelled: true,
                error: None,
                message: "Download cancelled — partial files were cleaned up.".to_owned(),
                model_statuses: collect_model_statuses(models_dir),
                file_phases: phases,
            });
            return;
        }

        set_file_phase(&mut phases, &spec.id, ModelDownloadPhase::Downloading { percent: 0 });
        let status = format!(
            "Downloading {} ({}/{})...",
            spec.gz_filename,
            idx + 1,
            total_files
        );
        emit_progress(
            &orch_tx,
            &live_progress,
            status.clone(),
            completed_bytes,
            total_bytes,
            0,
            collect_model_statuses(models_dir),
            phases.clone(),
        );

        let step_result = stream_verify_and_unpack(
            models_dir,
            &spec,
            idx,
            total_files,
            completed_bytes,
            total_bytes,
            started_all,
            &transport,
            &cancel,
            &live_progress,
            &mut phases,
            &orch_tx,
        );

        match step_result {
            Ok(()) => {
                completed_bytes = completed_bytes.saturating_add(spec.compressed_bytes);
                local_state.record_installed(
                    &spec.id,
                    &spec.unpacked_filename,
                    spec.compressed_bytes,
                    &spec.gz_sha256,
                );
                if let Some(seq) = manifest_sequence {
                    local_state.last_manifest_sequence = local_state.last_manifest_sequence.max(seq);
                }
                let _ = local_state.save_atomic(models_dir);

                if spec.id == "asr-en" && spec.unpacked_filename == "en.tzf" {
                    let keep_ru_uk = enabled_languages
                        .iter()
                        .any(|c| matches!(c.as_str(), "ru" | "uk"))
                        || matches!(selected_extra.as_deref(), Some("ru" | "uk"));
                    if !keep_ru_uk {
                        let _ = fs::remove_file(models_dir.join(LEGACY_EN_RU_UK_UNPACKED));
                    }
                }

                set_file_phase(&mut phases, &spec.id, ModelDownloadPhase::Installed);
                emit_progress(
                    &orch_tx,
                    &live_progress,
                    format!("Verified {}", spec.unpacked_filename),
                    completed_bytes,
                    total_bytes,
                    0,
                    collect_model_statuses(models_dir),
                    phases.clone(),
                );
            }
            Err(DownloadOutcomeError::Cancelled) => {
                set_file_phase(&mut phases, &spec.id, ModelDownloadPhase::Pending);
                live_progress.set(0.0);
                let _ = orch_tx.send(OrchestratorEvent::DownloadFinished {
                    ok: false,
                    cancelled: true,
                    error: None,
                    message: "Download cancelled — no partial files left on disk.".to_owned(),
                    model_statuses: collect_model_statuses(models_dir),
                    file_phases: phases,
                });
                return;
            }
            Err(DownloadOutcomeError::Failed(reason)) => {
                set_file_phase(&mut phases, &spec.id, ModelDownloadPhase::Failed(reason.clone()));
                live_progress.set(0.0);
                let _ = orch_tx.send(OrchestratorEvent::DownloadFinished {
                    ok: false,
                    cancelled: false,
                    error: Some(reason.clone()),
                    message: format!("{} failed: {reason}", spec.gz_filename),
                    model_statuses: collect_model_statuses(models_dir),
                    file_phases: phases,
                });
                return;
            }
        }
    }

    live_progress.set(1.0);
    let _ = orch_tx.send(OrchestratorEvent::DownloadFinished {
        ok: true,
        cancelled: false,
        error: None,
        message: "Downloaded and verified selected offline language models.".to_owned(),
        model_statuses: collect_model_statuses(models_dir),
        file_phases: phases,
    });
}

enum DownloadOutcomeError {
    Cancelled,
    Failed(String),
}

#[allow(clippy::too_many_arguments)]
fn stream_verify_and_unpack(
    models_dir: &Path,
    artifact: &DownloadSpec,
    file_idx: usize,
    total_files: usize,
    completed_before: u64,
    total_bytes: u64,
    started_all: Instant,
    transport: &UreqTransport,
    cancel: &AtomicBool,
    live_progress: &Arc<Live<f32>>,
    phases: &mut [(String, ModelDownloadPhase)],
    orch_tx: &Sender<OrchestratorEvent>,
) -> Result<(), DownloadOutcomeError> {
    validate_model_url(&artifact.url).map_err(DownloadOutcomeError::Failed)?;

    let req = HttpRequest {
        url: artifact.url.clone(),
        headers: vec![("User-Agent".to_owned(), "Win-Flow/0.1".to_owned())],
        timeout: None,
    };

    let mut resp = transport
        .get_with_idle_timeout(&req, Some(IDLE_READ_TIMEOUT))
        .map_err(|e| DownloadOutcomeError::Failed(humanize_network_error(&e)))?;

    if !(200..300).contains(&resp.status) {
        return Err(DownloadOutcomeError::Failed(format!(
            "HTTP server returned status {}",
            resp.status
        )));
    }

    let gz_tmp = models_dir.join(format!(
        ".{}.{}.downloading",
        artifact.gz_filename,
        std::process::id()
    ));
    let _ = fs::remove_file(&gz_tmp);

    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&gz_tmp)
        .map_err(|e| DownloadOutcomeError::Failed(format!("could not create temp file: {e}")))?;

    let mut hasher = StreamingSha256::new();
    let mut buf = [0u8; DOWNLOAD_CHUNK_BYTES];
    let mut file_bytes: u64 = 0;
    let mut last_emit = Instant::now();

    let stream_res: Result<(), DownloadOutcomeError> = loop {
        if cancel.load(Ordering::Acquire) {
            break Err(DownloadOutcomeError::Cancelled);
        }
        match resp.body.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                let next_total = file_bytes.saturating_add(n as u64);
                if next_total > artifact.compressed_bytes {
                    break Err(DownloadOutcomeError::Failed(format!(
                        "download exceeded expected {} bytes",
                        artifact.compressed_bytes
                    )));
                }
                if let Some(chunk) = buf.get(..n) {
                    if let Err(err) = out.write_all(chunk) {
                        break Err(DownloadOutcomeError::Failed(format!("disk write error: {err}")));
                    }
                    hasher.update(chunk);
                }
                file_bytes = next_total;

                if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL {
                    let overall_done = completed_before.saturating_add(file_bytes);
                    let elapsed = started_all.elapsed().as_secs_f64().max(0.05);
                    #[allow(clippy::cast_possible_truncation)]
                    let speed_bps = ((overall_done as f64) / elapsed).max(0.0) as u64;
                    let pct = percent_u8(file_bytes, artifact.compressed_bytes);
                    set_file_phase(phases, &artifact.id, ModelDownloadPhase::Downloading { percent: pct });
                    emit_progress(
                        orch_tx,
                        live_progress,
                        format!(
                            "Downloading {} ({}/{}) · {pct}%",
                            artifact.gz_filename,
                            file_idx + 1,
                            total_files
                        ),
                        overall_done,
                        total_bytes,
                        speed_bps,
                        collect_model_statuses(models_dir),
                        phases.to_owned(),
                    );
                    last_emit = Instant::now();
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                break Err(DownloadOutcomeError::Failed(format!(
                    "connection dropped mid-download: {e}"
                )));
            }
        }
    };

    if let Err(err) = stream_res {
        drop(out);
        let _ = fs::remove_file(&gz_tmp);
        return Err(err);
    }

    if let Err(err) = out.sync_all() {
        drop(out);
        let _ = fs::remove_file(&gz_tmp);
        return Err(DownloadOutcomeError::Failed(format!("flush error: {err}")));
    }
    drop(out);

    if file_bytes != artifact.compressed_bytes {
        let _ = fs::remove_file(&gz_tmp);
        return Err(DownloadOutcomeError::Failed(format!(
            "incomplete archive (expected {} bytes, got {file_bytes})",
            artifact.compressed_bytes
        )));
    }

    if cancel.load(Ordering::Acquire) {
        let _ = fs::remove_file(&gz_tmp);
        return Err(DownloadOutcomeError::Cancelled);
    }

    set_file_phase(phases, &artifact.id, ModelDownloadPhase::Verifying);
    emit_progress(
        orch_tx,
        live_progress,
        format!("Verifying SHA-256 & extracting {}...", artifact.unpacked_filename),
        completed_before.saturating_add(file_bytes),
        total_bytes,
        0,
        collect_model_statuses(models_dir),
        phases.to_owned(),
    );

    let actual_sha = hasher.finalize_hex();
    if !constant_time_hex_eq(&actual_sha, &artifact.gz_sha256) {
        let _ = fs::remove_file(&gz_tmp);
        return Err(DownloadOutcomeError::Failed(
            "SHA-256 verification failed".to_owned(),
        ));
    }

    let dst_path = models_dir.join(&artifact.unpacked_filename);
    let unpack_res = gunzip_file(&gz_tmp, &dst_path);
    let _ = fs::remove_file(&gz_tmp);
    unpack_res.map_err(|e| DownloadOutcomeError::Failed(format!("unpack error: {e}")))?;
    Ok(())
}

fn set_file_phase(phases: &mut [(String, ModelDownloadPhase)], id: &str, st: ModelDownloadPhase) {
    if let Some((_, slot)) = phases.iter_mut().find(|(pid, _)| pid == id) {
        *slot = st;
    }
}

#[allow(clippy::cast_possible_truncation)]
fn percent_u8(done: u64, total: u64) -> u8 {
    if total == 0 {
        return 100;
    }
    ((done.saturating_mul(100)) / total).min(100) as u8
}

#[allow(clippy::too_many_arguments)]
fn emit_progress(
    orch_tx: &Sender<OrchestratorEvent>,
    live_progress: &Arc<Live<f32>>,
    status: String,
    bytes_done: u64,
    total_bytes: u64,
    speed_bps: u64,
    model_statuses: Vec<ModelFileStatus>,
    file_phases: Vec<(String, ModelDownloadPhase)>,
) {
    let frac = if total_bytes == 0 {
        1.0
    } else {
        (bytes_done as f32 / total_bytes as f32).clamp(0.0, 1.0)
    };
    live_progress.set(frac);
    let _ = orch_tx.send(OrchestratorEvent::DownloadProgress {
        status,
        bytes_done,
        total_bytes,
        speed_bps,
        model_statuses,
        file_phases,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_validation_blocks_untrusted_hosts() {
        assert!(validate_model_url(
            "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/silero_vad.onnx.gz"
        )
        .is_ok());
        assert!(validate_model_url("http://huggingface.co/TelegramMessenger/TinyASR/x").is_err());
        assert!(validate_model_url("https://evil.example.com/model.gz").is_err());
    }

    #[test]
    fn speed_and_network_error_formatting_work() {
        assert_eq!(format_speed(0), "Starting...");
        assert_eq!(format_speed(5 * 1024 * 1024), "5.0 MB/s");
        assert_eq!(format_speed(64 * 1024), "64 KB/s");
        let msg = humanize_network_error(&TransportError::Network(
            "failed to resolve DNS host".to_owned(),
        ));
        assert!(msg.contains("offline") || msg.contains("unreachable"));
    }
}
