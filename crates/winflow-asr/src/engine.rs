//! Dedicated background TinyASR engine with multi-language `Auto` mode (English + Hindi +
//! Hinglish active together), streaming partials, second-pass re-decoding, TinyPar paragraphing,
//! context biasing, and VAD-gated TinyLID routing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tinyasr::{DEFAULT_BEAM, Event, Models, Options, Session, TinyPar, Transcription, Vad, Word, lid};
use winflow_core::{DurationMs, HinglishScript, LanguageMode, SessionId, default_enabled_languages};

use crate::catalog::{
    LEGACY_EN_RU_UK_UNPACKED, ModelPaths, core_and_any_pack_present, has_legacy_en_only,
    missing_artifacts,
};
use crate::catalog_all::{CatalogLanguage, catalog_language_by_code, is_pack_installed, pack_by_id};
use crate::postprocess::{format_transcript, join_words};

const MAX_AUTO_AUDIO_SAMPLES: usize = tinyasr::SAMPLE_RATE as usize * 90;
const EARLY_LID_VOICED_SAMPLES: usize = (tinyasr::SAMPLE_RATE as usize * 64) / 100; // 0.64 s voiced speech
const EARLY_LID_POLL_INTERVAL_SAMPLES: usize = tinyasr::SAMPLE_RATE as usize / 3; // check every ~0.33 s
const AUTO_SWITCH_EN_CONFIDENCE: f32 = 0.78;
const AUTO_FINAL_EN_CONFIDENCE: f32 = 0.74;
const MIN_VOICED_FALLBACK_SAMPLES: usize = tinyasr::SAMPLE_RATE as usize / 4; // 250 ms
const SEGMENT_PAD_SAMPLES: usize = tinyasr::SAMPLE_RATE as usize / 5; // 200 ms
const SEGMENT_MERGE_GAP_SAMPLES: usize = tinyasr::SAMPLE_RATE as usize / 2; // 500 ms
const MIN_SEGMENT_SAMPLES: usize = (tinyasr::SAMPLE_RATE as usize * 15) / 100; // 150 ms

/// Current residency status of the selective offline TinyASR models.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelsLoadState {
    Missing { missing_files: Vec<String> },
    Loading,
    Ready { models_dir: PathBuf },
    Error(String),
}

/// Commands dispatched to the background ASR worker thread.
#[derive(Clone, Debug)]
pub enum AsrCommand {
    /// Registers the models directory cleanly on disk without loading weights until dictation starts.
    PrepareModels {
        models_dir: PathBuf,
        low_ram_mode: bool,
        idle_unload_secs: u64,
    },
    /// Updates runtime RAM/eviction tuning without forcing an immediate load or unload.
    UpdateConfig {
        low_ram_mode: bool,
        idle_unload_secs: u64,
    },
    /// Eagerly loads active models immediately (used by tests and memory benchmarks).
    EnsureModels {
        models_dir: PathBuf,
        low_ram_mode: bool,
    },
    /// Immediately releases loaded weights while preserving lazy readiness for the next session.
    UnloadModels,
    StartSession {
        session_id: SessionId,
        language: LanguageMode,
        hinglish_script: HinglishScript,
        auto_lid: bool,
        context_phrases: Vec<String>,
        enabled_languages: Vec<String>,
        explicit_lang: Option<String>,
    },
    PushAudio {
        session_id: SessionId,
        samples_16k: Vec<f32>,
    },
    FinishSession {
        session_id: SessionId,
    },
    CancelSession {
        session_id: SessionId,
    },
    Shutdown,
}

/// Events emitted from the background ASR worker thread back to the app controller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AsrWorkerEvent {
    ModelsState(ModelsLoadState),
    /// Emitted after idle timeout or explicit unload once all TinyASR weights have been dropped.
    ModelsEvicted,
    Partial {
        session_id: SessionId,
        text: String,
    },
    Finished {
        session_id: SessionId,
        raw_text: String,
        formatted_text: String,
        detected_lang_code: String,
        resolved_language: LanguageMode,
        duration_ms: DurationMs,
    },
    Failed {
        session_id: SessionId,
        message: String,
    },
}

/// Handle owning the background TinyASR worker thread.
pub struct AsrEngine {
    cmd_tx: Sender<AsrCommand>,
    worker: Option<JoinHandle<()>>,
}

impl AsrEngine {
    /// Spawns the TinyASR background thread and forwards events via `event_sink`.
    pub fn spawn(
        event_sink: impl Fn(AsrWorkerEvent) + Send + 'static,
    ) -> std::io::Result<Self> {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("winflow-asr".to_owned())
            .spawn(move || worker_loop(cmd_rx, Box::new(event_sink)))?;
        Ok(Self {
            cmd_tx,
            worker: Some(worker),
        })
    }

    pub fn send(&self, cmd: AsrCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    /// Clones the asynchronous command channel sender for direct audio-pump streaming.
    pub fn cmd_sender(&self) -> Sender<AsrCommand> {
        self.cmd_tx.clone()
    }

    pub fn shutdown(mut self) {
        let _ = self.cmd_tx.send(AsrCommand::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for AsrEngine {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(AsrCommand::Shutdown);
        if let Some(handle) = self.worker.take()
            && handle.thread().id() != thread::current().id()
        {
            let _ = handle.join();
        }
    }
}

#[derive(Clone, Debug)]
struct PreparedModelsConfig {
    models_dir: PathBuf,
    low_ram_mode: bool,
    idle_unload_secs: u64,
}

struct LoadedModels {
    models_dir: PathBuf,
    low_ram_mode: bool,
    vad: Option<Arc<Vad>>,
    para: Option<Arc<TinyPar>>,
    packs: HashMap<String, Models>,
    lid: Option<lid::Model>,
}

impl LoadedModels {
    fn new_lazy(models_dir: &Path, low_ram_mode: bool) -> Result<Self, String> {
        ensure_core_present(models_dir)?;
        Ok(Self {
            models_dir: models_dir.to_path_buf(),
            low_ram_mode,
            vad: None,
            para: None,
            packs: HashMap::new(),
            lid: None,
        })
    }

    fn load(models_dir: &Path, low_ram_mode: bool) -> Result<Self, String> {
        let mut loaded = Self::new_lazy(models_dir, low_ram_mode)?;
        if low_ram_mode {
            return Ok(loaded);
        }

        let paths = ModelPaths::from_dir(models_dir);
        let threads = inference_threads();
        loaded.ensure_shared_core(&paths)?;

        if paths.en_asr.is_file() {
            loaded.load_pack("asr-en", threads)?;
        }
        if paths.hi_asr.is_file() {
            loaded.load_pack("asr-hi", threads)?;
        }
        if loaded.en().is_some() && loaded.hi().is_some() {
            loaded.ensure_lid(&paths, threads)?;
        }

        Ok(loaded)
    }

    fn en(&self) -> Option<&Models> {
        self.packs.get("asr-en")
    }

    fn hi(&self) -> Option<&Models> {
        self.packs.get("asr-hi")
    }

    fn ensure_shared_core(&mut self, paths: &ModelPaths) -> Result<(), String> {
        if self.vad.is_none() {
            let vad = tinyasr::load_shared_vad(&paths.vad)
                .map_err(|e| format!("VAD load failed: {e}"))?;
            self.vad = Some(vad);
        }
        if self.para.is_none() && paths.para.is_file() {
            let para = tinyasr::load_shared_para(&paths.para)
                .map_err(|e| format!("tinypar load failed: {e}"))?;
            self.para = para;
        }
        Ok(())
    }

    fn load_pack(&mut self, pack_id: &str, threads: usize) -> Result<(), String> {
        if self.packs.contains_key(pack_id) {
            return Ok(());
        }
        let paths = ModelPaths::from_dir(&self.models_dir);
        self.ensure_shared_core(&paths)?;

        let artifact = pack_by_id(pack_id)
            .ok_or_else(|| format!("Unknown speech model pack '{pack_id}'"))?;
        let mut asr_path = self.models_dir.join(artifact.unpacked_filename);
        if !asr_path.is_file() && pack_id == "asr-en" {
            let legacy_en = self.models_dir.join(LEGACY_EN_RU_UK_UNPACKED);
            if legacy_en.is_file() {
                asr_path = legacy_en;
            }
        }
        if !asr_path.is_file() {
            return Err(format!(
                "Language pack ({}) is missing — download it in Languages.",
                artifact.unpacked_filename
            ));
        }

        let vad = self
            .vad
            .as_ref()
            .ok_or_else(|| "VAD not initialized".to_owned())?;
        let mut models = load_asr_pack(&asr_path, vad, self.para.clone(), threads)?;
        if let Some(existing) = self.packs.values().next() {
            models.share_threads_from(existing);
        }
        self.packs.insert(pack_id.to_owned(), models);
        Ok(())
    }

    fn ensure_lid(&mut self, paths: &ModelPaths, threads: usize) -> Result<(), String> {
        if self.lid.is_some() || !paths.lid.is_file() {
            return Ok(());
        }
        let vad = self
            .vad
            .as_ref()
            .ok_or_else(|| "VAD not initialized".to_owned())?;
        let mut lid_model =
            lid::Model::from_file(&paths.lid).map_err(|e| format!("tinylid load failed: {e}"))?;
        lid_model.set_shared_vad(Arc::clone(vad));
        lid_model.set_threads(threads);
        self.lid = Some(lid_model);
        Ok(())
    }

    fn ensure_legacy_pack(&mut self, language: LanguageMode) -> Result<(), String> {
        let paths = ModelPaths::from_dir(&self.models_dir);
        let threads = inference_threads();
        self.ensure_shared_core(&paths)?;

        match language {
            LanguageMode::English => {
                if self.low_ram_mode {
                    self.packs.retain(|k, _| k == "asr-en");
                    self.lid = None;
                }
                self.load_pack("asr-en", threads)?;
            }
            LanguageMode::Hindi | LanguageMode::Hinglish => {
                if self.low_ram_mode {
                    self.packs.retain(|k, _| k == "asr-hi");
                    self.lid = None;
                }
                self.load_pack("asr-hi", threads)?;
            }
            LanguageMode::Auto => {
                if paths.hi_asr.is_file() {
                    self.load_pack("asr-hi", threads)?;
                }
                if paths.en_asr.is_file() {
                    self.load_pack("asr-en", threads)?;
                }
                if self.hi().is_none() && self.en().is_none() {
                    return Err("No downloaded language packs found on disk.".to_owned());
                }
                if self.en().is_some() && self.hi().is_some() {
                    self.ensure_lid(&paths, threads)?;
                }
            }
        }
        Ok(())
    }
}

fn ensure_core_present(models_dir: &Path) -> Result<(), String> {
    if !core_and_any_pack_present(models_dir) {
        let missing = missing_artifacts(models_dir)
            .into_iter()
            .map(|a| a.unpacked_filename)
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!("Missing core speech model files: {missing}"));
    }
    Ok(())
}

fn load_asr_pack(
    asr_path: &Path,
    vad: &Arc<Vad>,
    para: Option<Arc<TinyPar>>,
    threads: usize,
) -> Result<Models, String> {
    let mut models = Models::load_file_shared(asr_path, Arc::clone(vad), para)
        .map_err(|e| format!("ASR load failed: {e}"))?;
    models.set_threads(threads);
    Ok(models)
}

fn inference_threads() -> usize {
    thread::available_parallelism()
        .map(|n| n.get().clamp(2, 4))
        .unwrap_or(2)
}

#[derive(Clone, Debug)]
struct SessionRequest {
    session_id: SessionId,
    language: LanguageMode,
    hinglish_script: HinglishScript,
    auto_lid: bool,
    context_phrases: Vec<String>,
    enabled_languages: Vec<String>,
    explicit_lang: Option<String>,
}

enum SessionLoopExit {
    Idle,
    StartNext(SessionRequest),
    PrepareModels {
        models_dir: PathBuf,
        low_ram_mode: bool,
        idle_unload_secs: u64,
    },
    ReloadModels {
        models_dir: PathBuf,
        low_ram_mode: bool,
    },
    UnloadModels,
    Shutdown,
}

fn worker_loop(cmd_rx: Receiver<AsrCommand>, emit: Box<dyn Fn(AsrWorkerEvent) + Send>) {
    let mut prepared_cfg: Option<PreparedModelsConfig> = None;
    let mut loaded: Option<LoadedModels> = None;
    let mut last_active_at: Option<Instant> = None;
    let mut pending_start: Option<SessionRequest> = None;

    loop {
        let next_cmd = if let Some(req) = pending_start.take() {
            AsrCommand::StartSession {
                session_id: req.session_id,
                language: req.language,
                hinglish_script: req.hinglish_script,
                auto_lid: req.auto_lid,
                context_phrases: req.context_phrases,
                enabled_languages: req.enabled_languages,
                explicit_lang: req.explicit_lang,
            }
        } else if let (Some(_), Some(cfg), Some(active_at)) =
            (loaded.as_ref(), prepared_cfg.as_ref(), last_active_at)
            && cfg.idle_unload_secs > 0
        {
            let ttl = Duration::from_secs(cfg.idle_unload_secs);
            let remaining = ttl.saturating_sub(active_at.elapsed());
            if remaining.is_zero() {
                loaded = None;
                last_active_at = None;
                emit(AsrWorkerEvent::ModelsEvicted);
                continue;
            }
            match cmd_rx.recv_timeout(remaining) {
                Ok(cmd) => cmd,
                Err(RecvTimeoutError::Timeout) => {
                    loaded = None;
                    last_active_at = None;
                    emit(AsrWorkerEvent::ModelsEvicted);
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match cmd_rx.recv() {
                Ok(cmd) => cmd,
                Err(_) => break,
            }
        };

        match next_cmd {
            AsrCommand::Shutdown => break,
            AsrCommand::PrepareModels {
                models_dir,
                low_ram_mode,
                idle_unload_secs,
            } => {
                if apply_prepare_models(
                    &models_dir,
                    low_ram_mode,
                    idle_unload_secs,
                    &mut prepared_cfg,
                    &mut loaded,
                    &*emit,
                ) {
                    last_active_at = loaded.as_ref().map(|_| Instant::now());
                } else {
                    last_active_at = None;
                }
            }
            AsrCommand::UpdateConfig {
                low_ram_mode,
                idle_unload_secs,
            } => {
                if let Some(cfg) = prepared_cfg.as_mut() {
                    cfg.low_ram_mode = low_ram_mode;
                    cfg.idle_unload_secs = idle_unload_secs;
                }
                if let Some(store) = loaded.as_mut() {
                    store.low_ram_mode = low_ram_mode;
                }
            }
            AsrCommand::EnsureModels {
                models_dir,
                low_ram_mode,
            } => {
                loaded = load_models_with_events(&models_dir, low_ram_mode, &*emit);
                last_active_at = loaded.as_ref().map(|_| Instant::now());
            }
            AsrCommand::UnloadModels => {
                if loaded.take().is_some() {
                    last_active_at = None;
                    emit(AsrWorkerEvent::ModelsEvicted);
                }
            }
            AsrCommand::StartSession {
                session_id,
                language,
                hinglish_script,
                auto_lid,
                context_phrases,
                enabled_languages,
                explicit_lang,
            } => {
                let mut req = Some(SessionRequest {
                    session_id,
                    language,
                    hinglish_script,
                    auto_lid,
                    context_phrases,
                    enabled_languages,
                    explicit_lang,
                });
                while let Some(current_req) = req.take() {
                    match run_session_orchestrated(
                        &mut loaded,
                        prepared_cfg.as_ref(),
                        &current_req,
                        &cmd_rx,
                        &*emit,
                    ) {
                        SessionLoopExit::Idle => {
                            last_active_at = loaded.as_ref().map(|_| Instant::now());
                        }
                        SessionLoopExit::StartNext(next_req) => {
                            pending_start = Some(next_req);
                            last_active_at = loaded.as_ref().map(|_| Instant::now());
                        }
                        SessionLoopExit::PrepareModels {
                            models_dir,
                            low_ram_mode,
                            idle_unload_secs,
                        } => {
                            apply_prepare_models(
                                &models_dir,
                                low_ram_mode,
                                idle_unload_secs,
                                &mut prepared_cfg,
                                &mut loaded,
                                &*emit,
                            );
                            last_active_at = loaded.as_ref().map(|_| Instant::now());
                        }
                        SessionLoopExit::ReloadModels {
                            models_dir,
                            low_ram_mode,
                        } => {
                            loaded = load_models_with_events(&models_dir, low_ram_mode, &*emit);
                            last_active_at = loaded.as_ref().map(|_| Instant::now());
                        }
                        SessionLoopExit::UnloadModels => {
                            if loaded.take().is_some() {
                                emit(AsrWorkerEvent::ModelsEvicted);
                            }
                            last_active_at = None;
                        }
                        SessionLoopExit::Shutdown => return,
                    }
                }
            }
            AsrCommand::PushAudio { .. }
            | AsrCommand::FinishSession { .. }
            | AsrCommand::CancelSession { .. } => {}
        }
    }
}

fn apply_prepare_models(
    models_dir: &Path,
    low_ram_mode: bool,
    idle_unload_secs: u64,
    prepared_cfg: &mut Option<PreparedModelsConfig>,
    loaded: &mut Option<LoadedModels>,
    emit: &(dyn Fn(AsrWorkerEvent) + Send),
) -> bool {
    if !core_and_any_pack_present(models_dir) {
        *prepared_cfg = None;
        if loaded.take().is_some() {
            emit(AsrWorkerEvent::ModelsEvicted);
        }
        let missing_files = missing_artifacts(models_dir)
            .into_iter()
            .map(|a| a.unpacked_filename.to_owned())
            .collect();
        emit(AsrWorkerEvent::ModelsState(ModelsLoadState::Missing {
            missing_files,
        }));
        return false;
    }

    if let Some(store) = loaded.as_mut() {
        if store.models_dir != models_dir {
            *loaded = None;
            emit(AsrWorkerEvent::ModelsEvicted);
        } else {
            store.low_ram_mode = low_ram_mode;
        }
    }

    *prepared_cfg = Some(PreparedModelsConfig {
        models_dir: models_dir.to_path_buf(),
        low_ram_mode,
        idle_unload_secs,
    });
    emit(AsrWorkerEvent::ModelsState(ModelsLoadState::Ready {
        models_dir: models_dir.to_path_buf(),
    }));
    true
}

fn load_models_with_events(
    models_dir: &Path,
    low_ram_mode: bool,
    emit: &(dyn Fn(AsrWorkerEvent) + Send),
) -> Option<LoadedModels> {
    if !core_and_any_pack_present(models_dir) {
        let missing_files = missing_artifacts(models_dir)
            .into_iter()
            .map(|a| a.unpacked_filename.to_owned())
            .collect();
        emit(AsrWorkerEvent::ModelsState(ModelsLoadState::Missing {
            missing_files,
        }));
        return None;
    }

    emit(AsrWorkerEvent::ModelsState(ModelsLoadState::Loading));
    match LoadedModels::load(models_dir, low_ram_mode) {
        Ok(models) => {
            emit(AsrWorkerEvent::ModelsState(ModelsLoadState::Ready {
                models_dir: models_dir.to_path_buf(),
            }));
            Some(models)
        }
        Err(err) => {
            emit(AsrWorkerEvent::ModelsState(ModelsLoadState::Error(err)));
            None
        }
    }
}

#[derive(Clone, Debug)]
struct ActiveRoute {
    pack_id: &'static str,
    asr_code: String,
    lid_code: &'static str,
    ui_code: &'static str,
}

fn resolve_model_lang_code(models: &Models, desired: &str) -> String {
    let available = models.langs();
    if let Some(exact) = available.iter().find(|c| c.eq_ignore_ascii_case(desired)) {
        return (*exact).to_owned();
    }
    let desired_base = desired.split(['-', '_']).next().unwrap_or(desired);
    if let Some(base_hit) = available.iter().find(|c| {
        c.split(['-', '_'])
            .next()
            .is_some_and(|b| b.eq_ignore_ascii_case(desired_base))
    }) {
        return (*base_hit).to_owned();
    }
    if desired_base.eq_ignore_ascii_case("no")
        && let Some(nb_hit) = available
            .iter()
            .find(|c| matches!(c.to_ascii_lowercase().as_str(), "nb" | "nn" | "no"))
    {
        return (*nb_hit).to_owned();
    }
    desired.to_owned()
}

fn is_en_lang_code(code: &str) -> bool {
    let lower = code.to_ascii_lowercase();
    lower == "en" || lower.starts_with("en-") || lower.starts_with("en_")
}

fn resolve_en_code(models: &Models) -> String {
    resolve_model_lang_code(models, "en")
}

fn collect_installed_auto_routes(
    models_dir: &Path,
    enabled: &[String],
) -> Vec<&'static CatalogLanguage> {
    let source: Vec<String> = if enabled.is_empty() {
        default_enabled_languages()
    } else {
        enabled.to_vec()
    };
    let pack_ready = |pack_id: &str| {
        is_pack_installed(models_dir, pack_id)
            || (pack_id == "asr-en" && has_legacy_en_only(models_dir))
    };
    let mut out: Vec<&'static CatalogLanguage> = Vec::new();
    for code in &source {
        if let Some(cat) = catalog_language_by_code(code)
            && pack_ready(cat.pack_id)
            && !out.iter().any(|existing| existing.code == cat.code)
        {
            out.push(cat);
        }
    }
    // If none of `enabled` are downloaded yet, still use whatever pack is present on disk.
    if out.is_empty() {
        for cat in crate::catalog_all::ALL_CATALOG_LANGUAGES {
            if pack_ready(cat.pack_id) {
                out.push(cat);
                break;
            }
        }
    }
    out
}

fn is_only_default_three_packs(routes: &[&'static CatalogLanguage]) -> bool {
    !routes.is_empty()
        && routes
            .iter()
            .all(|r| matches!(r.pack_id, "asr-en" | "asr-hi") && matches!(r.code, "en" | "hi-Deva" | "hi"))
}

fn run_session_orchestrated(
    loaded: &mut Option<LoadedModels>,
    prepared_cfg: Option<&PreparedModelsConfig>,
    req: &SessionRequest,
    cmd_rx: &Receiver<AsrCommand>,
    emit: &(dyn Fn(AsrWorkerEvent) + Send),
) -> SessionLoopExit {
    if loaded.is_none()
        && let Some(cfg) = prepared_cfg
    {
        match LoadedModels::new_lazy(&cfg.models_dir, cfg.low_ram_mode) {
            Ok(lazy_store) => *loaded = Some(lazy_store),
            Err(err) => {
                emit(AsrWorkerEvent::Failed {
                    session_id: req.session_id,
                    message: err,
                });
                return SessionLoopExit::Idle;
            }
        }
    }

    let Some(store) = loaded.as_mut() else {
        emit(AsrWorkerEvent::Failed {
            session_id: req.session_id,
            message: "Offline speech models are not loaded yet".to_owned(),
        });
        return SessionLoopExit::Idle;
    };

    // Explicit language override outside/within defaults (zero LID overhead).
    if let Some(code) = req.explicit_lang.as_deref()
        && let Some(cat) = catalog_language_by_code(code)
    {
        if store.low_ram_mode {
            store.packs.retain(|k, _| k == cat.pack_id);
            store.lid = None;
        }
        if let Err(err) = store.load_pack(cat.pack_id, inference_threads()) {
            emit(AsrWorkerEvent::Failed {
                session_id: req.session_id,
                message: err,
            });
            return SessionLoopExit::Idle;
        }
        let Some(models) = store.packs.get(cat.pack_id) else {
            return SessionLoopExit::Idle;
        };
        let asr_code = resolve_model_lang_code(models, cat.asr_code);
        let mut audio_buf: Vec<f32> = Vec::new();
        let started_at = Instant::now();
        return match run_single_model_session(
            store,
            models,
            None,
            &[],
            &asr_code,
            req,
            &mut audio_buf,
            started_at,
            cmd_rx,
            emit,
        ) {
            SingleSessionOutcome::Exit(exit) => exit,
            SingleSessionOutcome::SwitchLiveTo(_) => SessionLoopExit::Idle,
        };
    }

    // Dynamic multi-language Auto routing when additional languages (ta, mr, fr, ru, ...) are enabled.
    if req.language == LanguageMode::Auto {
        let active_cats = collect_installed_auto_routes(&store.models_dir, &req.enabled_languages);
        if !active_cats.is_empty() && !is_only_default_three_packs(&active_cats) {
            return run_multilang_auto_orchestrated(store, &active_cats, req, cmd_rx, emit);
        }
    }

    if let Err(err) = store.ensure_legacy_pack(req.language) {
        emit(AsrWorkerEvent::Failed {
            session_id: req.session_id,
            message: err,
        });
        return SessionLoopExit::Idle;
    }

    let (initial_lang_code, initial_models) = match req.language {
        LanguageMode::English => (
            store
                .en()
                .map(resolve_en_code)
                .unwrap_or_else(|| "en-US".to_owned()),
            store.en(),
        ),
        LanguageMode::Hindi => ("hi-Deva".to_owned(), store.hi()),
        LanguageMode::Hinglish => ("hi".to_owned(), store.hi()),
        // Auto defaults live stream to `hi` when available, else falls back to English-only pack.
        LanguageMode::Auto => match store.hi() {
            Some(hi) => ("hi".to_owned(), Some(hi)),
            None => (
                store
                    .en()
                    .map(resolve_en_code)
                    .unwrap_or_else(|| "en-US".to_owned()),
                store.en(),
            ),
        },
    };
    let Some(initial_models) = initial_models else {
        emit(AsrWorkerEvent::Failed {
            session_id: req.session_id,
            message: "Requested speech model pack is not installed yet".to_owned(),
        });
        return SessionLoopExit::Idle;
    };

    let allow_early_lid = matches!(req.language, LanguageMode::Auto | LanguageMode::Hinglish)
        && req.auto_lid
        && store.en().is_some()
        && store.hi().is_some()
        && store.lid.is_some();

    let mut audio_buf: Vec<f32> = Vec::new();
    let started_at = Instant::now();

    let first_outcome = run_single_model_session(
        store,
        initial_models,
        store.lid.as_ref().filter(|_| allow_early_lid),
        &["en", "hi"],
        &initial_lang_code,
        req,
        &mut audio_buf,
        started_at,
        cmd_rx,
        emit,
    );

    match first_outcome {
        SingleSessionOutcome::Exit(exit) => exit,
        SingleSessionOutcome::SwitchLiveTo(_) => {
            let Some(en_models) = store.en() else {
                return SessionLoopExit::Idle;
            };
            let en_code = resolve_en_code(en_models);
            let second_outcome = run_single_model_session(
                store,
                en_models,
                None,
                &[],
                &en_code,
                req,
                &mut audio_buf,
                started_at,
                cmd_rx,
                emit,
            );
            match second_outcome {
                SingleSessionOutcome::Exit(exit) => exit,
                SingleSessionOutcome::SwitchLiveTo(_) => SessionLoopExit::Idle,
            }
        }
    }
}

fn run_multilang_auto_orchestrated(
    store: &mut LoadedModels,
    active_cats: &[&'static CatalogLanguage],
    req: &SessionRequest,
    cmd_rx: &Receiver<AsrCommand>,
    emit: &(dyn Fn(AsrWorkerEvent) + Send),
) -> SessionLoopExit {
    let threads = inference_threads();
    let paths = ModelPaths::from_dir(&store.models_dir);

    for cat in active_cats {
        if let Err(err) = store.load_pack(cat.pack_id, threads) {
            emit(AsrWorkerEvent::Failed {
                session_id: req.session_id,
                message: err,
            });
            return SessionLoopExit::Idle;
        }
    }

    let mut routes: Vec<ActiveRoute> = Vec::new();
    let mut candidate_lid_codes: Vec<&'static str> = Vec::new();
    for cat in active_cats {
        if let Some(models) = store.packs.get(cat.pack_id) {
            let asr_code = resolve_model_lang_code(models, cat.asr_code);
            if !candidate_lid_codes.contains(&cat.lid_code) {
                candidate_lid_codes.push(cat.lid_code);
            }
            routes.push(ActiveRoute {
                pack_id: cat.pack_id,
                asr_code,
                lid_code: cat.lid_code,
                ui_code: cat.code,
            });
        }
    }
    let Some(first_route) = routes.first().cloned() else {
        return SessionLoopExit::Idle;
    };

    if candidate_lid_codes.len() >= 2
        && let Err(err) = store.ensure_lid(&paths, threads)
    {
        emit(AsrWorkerEvent::Failed {
            session_id: req.session_id,
            message: err,
        });
        return SessionLoopExit::Idle;
    }

    // Prefer Hinglish (`hi`) or English (`en`) as initial live preview when available.
    let initial_idx = routes
        .iter()
        .position(|r| r.ui_code == "hi")
        .or_else(|| routes.iter().position(|r| r.ui_code == "en"))
        .unwrap_or(0);
    let active_route = routes.get(initial_idx).cloned().unwrap_or(first_route);
    let Some(active_models) = store.packs.get(active_route.pack_id) else {
        return SessionLoopExit::Idle;
    };

    let early_lid = store
        .lid
        .as_ref()
        .filter(|_| candidate_lid_codes.len() >= 2 && req.auto_lid);
    let mut audio_buf: Vec<f32> = Vec::new();
    let started_at = Instant::now();

    let first_outcome = run_single_model_session_with_routes(
        store,
        active_models,
        early_lid,
        &candidate_lid_codes,
        &active_route.asr_code,
        req,
        Some(&routes),
        &mut audio_buf,
        started_at,
        cmd_rx,
        emit,
    );

    match first_outcome {
        SingleSessionOutcome::Exit(exit) => exit,
        SingleSessionOutcome::SwitchLiveTo(target_lid) => {
            let switched = routes
                .iter()
                .find(|r| r.lid_code.eq_ignore_ascii_case(&target_lid))
                .cloned();
            let Some(next_route) = switched else {
                return SessionLoopExit::Idle;
            };
            let Some(next_models) = store.packs.get(next_route.pack_id) else {
                return SessionLoopExit::Idle;
            };
            match run_single_model_session_with_routes(
                store,
                next_models,
                None,
                &candidate_lid_codes,
                &next_route.asr_code,
                req,
                Some(&routes),
                &mut audio_buf,
                started_at,
                cmd_rx,
                emit,
            ) {
                SingleSessionOutcome::Exit(exit) => exit,
                SingleSessionOutcome::SwitchLiveTo(_) => SessionLoopExit::Idle,
            }
        }
    }
}

enum SingleSessionOutcome {
    Exit(SessionLoopExit),
    SwitchLiveTo(String),
}

#[allow(clippy::too_many_arguments)]
fn run_single_model_session(
    store: &LoadedModels,
    models: &Models,
    early_lid: Option<&lid::Model>,
    lid_candidates: &[&str],
    lang_code: &str,
    req: &SessionRequest,
    audio_buf: &mut Vec<f32>,
    started_at: Instant,
    cmd_rx: &Receiver<AsrCommand>,
    emit: &(dyn Fn(AsrWorkerEvent) + Send),
) -> SingleSessionOutcome {
    run_single_model_session_with_routes(
        store,
        models,
        early_lid,
        lid_candidates,
        lang_code,
        req,
        None,
        audio_buf,
        started_at,
        cmd_rx,
        emit,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_single_model_session_with_routes(
    store: &LoadedModels,
    models: &Models,
    early_lid: Option<&lid::Model>,
    lid_candidates: &[&str],
    lang_code: &str,
    req: &SessionRequest,
    multilang_routes: Option<&[ActiveRoute]>,
    audio_buf: &mut Vec<f32>,
    started_at: Instant,
    cmd_rx: &Receiver<AsrCommand>,
    emit: &(dyn Fn(AsrWorkerEvent) + Send),
) -> SingleSessionOutcome {
    let clock_start = Instant::now();
    let opts = Options {
        clock: Some(Box::new(move || clock_start.elapsed().as_secs_f64())),
        ..Options::default()
    };
    let mut session = match Session::new(models, lang_code, opts) {
        Ok(s) => s,
        Err(err) => {
            emit(AsrWorkerEvent::Failed {
                session_id: req.session_id,
                message: err,
            });
            return SingleSessionOutcome::Exit(SessionLoopExit::Idle);
        }
    };

    if !req.context_phrases.is_empty() {
        let refs: Vec<&str> = req.context_phrases.iter().map(String::as_str).collect();
        session.set_context_phrases(&refs, tinyasr::DEFAULT_CONTEXT_SCORE);
    }

    let mut committed: Vec<Word> = Vec::new();
    let mut last_partial = String::new();
    let mut lid_decided = early_lid.is_none();
    let mut next_lid_probe_at = EARLY_LID_VOICED_SAMPLES;
    let should_buffer_audio = matches!(req.language, LanguageMode::Auto | LanguageMode::Hinglish);

    // If we just hot-switched live preview from `hi` -> `en`, replay buffered audio first.
    if early_lid.is_none() && !audio_buf.is_empty() {
        let events = session.push(audio_buf);
        apply_session_events(
            &events,
            lang_code,
            req,
            &mut committed,
            &mut last_partial,
            emit,
        );
    }

    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            AsrCommand::Shutdown => {
                return SingleSessionOutcome::Exit(SessionLoopExit::Shutdown);
            }
            AsrCommand::PrepareModels {
                models_dir,
                low_ram_mode,
                idle_unload_secs,
            } => {
                return SingleSessionOutcome::Exit(SessionLoopExit::PrepareModels {
                    models_dir,
                    low_ram_mode,
                    idle_unload_secs,
                });
            }
            AsrCommand::UpdateConfig { .. } => {}
            AsrCommand::UnloadModels => {
                return SingleSessionOutcome::Exit(SessionLoopExit::UnloadModels);
            }
            AsrCommand::EnsureModels {
                models_dir,
                low_ram_mode,
            } => {
                return SingleSessionOutcome::Exit(SessionLoopExit::ReloadModels {
                    models_dir,
                    low_ram_mode,
                });
            }
            AsrCommand::StartSession {
                session_id,
                language,
                hinglish_script,
                auto_lid,
                context_phrases,
                enabled_languages,
                explicit_lang,
            } => {
                return SingleSessionOutcome::Exit(SessionLoopExit::StartNext(SessionRequest {
                    session_id,
                    language,
                    hinglish_script,
                    auto_lid,
                    context_phrases,
                    enabled_languages,
                    explicit_lang,
                }));
            }
            AsrCommand::CancelSession { session_id } if session_id == req.session_id => {
                return SingleSessionOutcome::Exit(SessionLoopExit::Idle);
            }
            AsrCommand::CancelSession { .. } => {}
            AsrCommand::PushAudio {
                session_id,
                samples_16k,
            } if session_id == req.session_id => {
                if should_buffer_audio && audio_buf.len() < MAX_AUTO_AUDIO_SAMPLES {
                    let take = (MAX_AUTO_AUDIO_SAMPLES - audio_buf.len()).min(samples_16k.len());
                    if let Some(head) = samples_16k.get(..take) {
                        audio_buf.extend_from_slice(head);
                    }
                }

                // Wait until Silero VAD detects real speech (never evaluate leading silence).
                if !lid_decided
                    && audio_buf.len() >= next_lid_probe_at
                    && let Some(lid_model) = early_lid
                    && !lid_candidates.is_empty()
                {
                    if let Some(speech) = lid_model.speech(audio_buf)
                        && speech.len() >= EARLY_LID_VOICED_SAMPLES
                    {
                        lid_decided = true;
                        if let Some((detected, prob)) = lid_model.detect(&speech, lid_candidates) {
                            if multilang_routes.is_some() {
                                let base_active =
                                    lang_code.split(['-', '_']).next().unwrap_or(lang_code);
                                if !detected.eq_ignore_ascii_case(base_active) && prob >= 0.72 {
                                    return SingleSessionOutcome::SwitchLiveTo(detected);
                                }
                            } else if detected == "en" && prob >= AUTO_SWITCH_EN_CONFIDENCE {
                                return SingleSessionOutcome::SwitchLiveTo(detected);
                            }
                        }
                    } else {
                        next_lid_probe_at = audio_buf
                            .len()
                            .saturating_add(EARLY_LID_POLL_INTERVAL_SAMPLES);
                    }
                }

                let events = session.push(&samples_16k);
                apply_session_events(
                    &events,
                    lang_code,
                    req,
                    &mut committed,
                    &mut last_partial,
                    emit,
                );
            }
            AsrCommand::PushAudio { .. } => {}
            AsrCommand::FinishSession { session_id } if session_id == req.session_id => {
                let outcome = finalize_utterance(
                    store,
                    session,
                    lang_code,
                    multilang_routes,
                    lid_candidates,
                    req,
                    audio_buf,
                    &mut committed,
                    &mut last_partial,
                    started_at,
                    emit,
                );
                emit(outcome);
                return SingleSessionOutcome::Exit(SessionLoopExit::Idle);
            }
            AsrCommand::FinishSession { .. } => {}
        }
    }

    SingleSessionOutcome::Exit(SessionLoopExit::Shutdown)
}

#[allow(clippy::too_many_arguments)]
fn finalize_utterance(
    store: &LoadedModels,
    mut active_session: Session<'_>,
    active_lang_code: &str,
    multilang_routes: Option<&[ActiveRoute]>,
    lid_candidates: &[&str],
    req: &SessionRequest,
    audio_buf: &[f32],
    committed: &mut Vec<Word>,
    last_partial: &mut String,
    started_at: Instant,
    emit: &(dyn Fn(AsrWorkerEvent) + Send),
) -> AsrWorkerEvent {
    let finish_events = active_session.finish();
    apply_session_events(
        &finish_events,
        active_lang_code,
        req,
        committed,
        last_partial,
        emit,
    );
    let live_raw_text = join_words(committed);

    if let Some(routes) = multilang_routes
        && let Some(lid_model) = store.lid.as_ref()
        && !audio_buf.is_empty()
        && !routes.is_empty()
    {
        return finalize_multilang_auto_utterance(
            store,
            routes,
            lid_candidates,
            lid_model,
            active_lang_code,
            &live_raw_text,
            req,
            audio_buf,
            started_at,
        );
    }

    if req.language == LanguageMode::Auto
        && req.explicit_lang.is_none()
        && let (Some(en_models), Some(hi_models), Some(lid_model)) =
            (store.en(), store.hi(), store.lid.as_ref())
        && !audio_buf.is_empty()
    {
        return finalize_auto_utterance(
            en_models,
            hi_models,
            lid_model,
            active_lang_code,
            &live_raw_text,
            req,
            audio_buf,
            started_at,
        );
    }

    let resolved_language = resolve_output_language(
        req.language,
        active_lang_code,
        &live_raw_text,
        req.hinglish_script,
    );
    let formatted_text = format_transcript(&live_raw_text, resolved_language, req.hinglish_script);

    AsrWorkerEvent::Finished {
        session_id: req.session_id,
        raw_text: live_raw_text,
        formatted_text,
        detected_lang_code: active_lang_code.to_owned(),
        resolved_language,
        duration_ms: elapsed_duration(started_at),
    }
}

#[allow(clippy::too_many_arguments)]
fn finalize_multilang_auto_utterance(
    store: &LoadedModels,
    routes: &[ActiveRoute],
    lid_candidates: &[&str],
    lid_model: &lid::Model,
    active_lang_code: &str,
    live_raw_text: &str,
    req: &SessionRequest,
    audio_buf: &[f32],
    started_at: Instant,
) -> AsrWorkerEvent {
    let pick_route = |pcm: &[f32]| -> Option<&ActiveRoute> {
        let voiced = lid_model.speech(pcm);
        let slice = voiced.as_deref().unwrap_or(pcm);
        if let Some((detected, _)) = lid_model.detect(slice, lid_candidates) {
            if let Some(hit) = routes.iter().find(|r| {
                r.lid_code.eq_ignore_ascii_case(&detected)
                    && !(detected == "hi" && r.ui_code == "hi-Deva"
                        && routes.iter().any(|x| x.ui_code == "hi"))
            }) {
                return Some(hit);
            }
            if let Some(hit) = routes.iter().find(|r| r.lid_code.eq_ignore_ascii_case(&detected)) {
                return Some(hit);
            }
        }
        routes
            .iter()
            .find(|r| r.asr_code == active_lang_code)
            .or_else(|| routes.first())
    };

    let segments = collect_speech_segments(lid_model, audio_buf);
    if segments.len() >= 2 {
        let mut raw_parts = Vec::new();
        let mut formatted_parts = Vec::new();
        let mut last_ui_code = active_lang_code;
        for (s, e) in segments {
            let Some(seg_pcm) = audio_buf.get(s..e) else {
                continue;
            };
            let Some(route) = pick_route(seg_pcm) else {
                continue;
            };
            let Some(models) = store.packs.get(route.pack_id) else {
                continue;
            };
            let raw = transcribe_segment(models, &route.asr_code, seg_pcm, &req.context_phrases);
            if raw.trim().is_empty() {
                continue;
            }
            let fmt = if route.ui_code == "hi" {
                let res = resolve_output_language(
                    LanguageMode::Hinglish,
                    "hi",
                    &raw,
                    req.hinglish_script,
                );
                format_transcript(&raw, res, req.hinglish_script)
            } else {
                format_transcript(&raw, LanguageMode::English, req.hinglish_script)
            };
            raw_parts.push(raw);
            formatted_parts.push(fmt);
            last_ui_code = route.ui_code;
        }
        return AsrWorkerEvent::Finished {
            session_id: req.session_id,
            raw_text: raw_parts.join(" "),
            formatted_text: formatted_parts.join(" "),
            detected_lang_code: last_ui_code.to_owned(),
            resolved_language: LanguageMode::Auto,
            duration_ms: elapsed_duration(started_at),
        };
    }

    let seg_pcm = segments
        .first()
        .and_then(|&(s, e)| audio_buf.get(s..e))
        .unwrap_or(audio_buf);
    let Some(best_route) = pick_route(seg_pcm) else {
        return AsrWorkerEvent::Finished {
            session_id: req.session_id,
            raw_text: live_raw_text.to_owned(),
            formatted_text: live_raw_text.to_owned(),
            detected_lang_code: active_lang_code.to_owned(),
            resolved_language: LanguageMode::Auto,
            duration_ms: elapsed_duration(started_at),
        };
    };

    let raw_text = if best_route.asr_code == active_lang_code && !live_raw_text.trim().is_empty() {
        live_raw_text.to_owned()
    } else if let Some(models) = store.packs.get(best_route.pack_id) {
        let decoded = transcribe_segment(models, &best_route.asr_code, seg_pcm, &req.context_phrases);
        if decoded.trim().is_empty() && !live_raw_text.trim().is_empty() {
            live_raw_text.to_owned()
        } else {
            decoded
        }
    } else {
        live_raw_text.to_owned()
    };

    let resolved_language = if best_route.ui_code == "hi" {
        resolve_output_language(LanguageMode::Auto, "hi", &raw_text, req.hinglish_script)
    } else if best_route.ui_code == "en" {
        LanguageMode::English
    } else if best_route.ui_code == "hi-Deva" {
        LanguageMode::Hindi
    } else {
        LanguageMode::Auto
    };
    let formatted_text = if best_route.ui_code == "hi" {
        format_transcript(&raw_text, resolved_language, req.hinglish_script)
    } else {
        format_transcript(&raw_text, LanguageMode::English, req.hinglish_script)
    };

    AsrWorkerEvent::Finished {
        session_id: req.session_id,
        raw_text,
        formatted_text,
        detected_lang_code: best_route.ui_code.to_owned(),
        resolved_language,
        duration_ms: elapsed_duration(started_at),
    }
}

#[allow(clippy::too_many_arguments)]
fn finalize_auto_utterance(
    en_models: &Models,
    hi_models: &Models,
    lid_model: &lid::Model,
    active_lang_code: &str,
    live_raw_text: &str,
    req: &SessionRequest,
    audio_buf: &[f32],
    started_at: Instant,
) -> AsrWorkerEvent {
    let segments = collect_speech_segments(lid_model, audio_buf);

    // Multi-turn speech (>= 500 ms pauses): decode each segment in its own detected language so a
    // single dictation can mix full English, Hindi, and Hinglish sentences seamlessly.
    if segments.len() >= 2 {
        let mut raw_parts: Vec<String> = Vec::new();
        let mut formatted_parts: Vec<String> = Vec::new();
        let mut seen_en = false;
        let mut seen_hi = false;
        let mut seen_hinglish = false;

        for (start, end) in segments {
            let Some(seg_pcm) = audio_buf.get(start..end) else {
                continue;
            };
            let (raw_seg, formatted_seg, code, seg_mode) = decode_auto_segment(
                en_models,
                hi_models,
                lid_model,
                seg_pcm,
                req,
            );
            if !formatted_seg.trim().is_empty() {
                raw_parts.push(raw_seg);
                formatted_parts.push(formatted_seg);
                match seg_mode {
                    LanguageMode::English => seen_en = true,
                    LanguageMode::Hindi => seen_hi = true,
                    LanguageMode::Hinglish | LanguageMode::Auto => seen_hinglish = true,
                }
                if code == "hi" {
                    seen_hi = true;
                }
            }
        }

        let resolved_language = if seen_hinglish || (seen_en && seen_hi) {
            LanguageMode::Hinglish
        } else if seen_en {
            LanguageMode::English
        } else if seen_hi {
            LanguageMode::Hindi
        } else {
            LanguageMode::Auto
        };
        let detected_lang_code = match resolved_language {
            LanguageMode::English => "en",
            LanguageMode::Hindi | LanguageMode::Hinglish | LanguageMode::Auto => "hi",
        };

        return AsrWorkerEvent::Finished {
            session_id: req.session_id,
            raw_text: raw_parts.join(" "),
            formatted_text: formatted_parts.join(" "),
            detected_lang_code: detected_lang_code.to_owned(),
            resolved_language,
            duration_ms: elapsed_duration(started_at),
        };
    }

    // Single contiguous utterance: verify final full-speech language via TinyLID, reusing the live
    // streaming pass whenever the chosen model already ran (0 ms extra latency).
    let seg_pcm = segments
        .first()
        .and_then(|&(s, e)| audio_buf.get(s..e))
        .unwrap_or(audio_buf);
    let voiced = lid_model.speech(seg_pcm);
    let voiced_slice = voiced.as_deref().unwrap_or(seg_pcm);
    let target_code = pick_auto_segment_lang(lid_model, voiced_slice);
    let active_lid_code = if is_en_lang_code(active_lang_code) {
        "en"
    } else {
        "hi"
    };

    let (raw_text, final_code) = if target_code == active_lid_code {
        if live_raw_text.trim().is_empty() && voiced_slice.len() >= MIN_VOICED_FALLBACK_SAMPLES {
            // Alternate pass safety net if live model missed voiced audio.
            let alt_lid = if active_lid_code == "en" { "hi" } else { "en" };
            let (alt_models, alt_asr_code) = if alt_lid == "en" {
                (en_models, resolve_en_code(en_models))
            } else {
                (hi_models, "hi".to_owned())
            };
            let alt_raw = transcribe_segment(alt_models, &alt_asr_code, seg_pcm, &req.context_phrases);
            if !alt_raw.trim().is_empty() {
                (alt_raw, alt_lid)
            } else {
                (live_raw_text.to_owned(), active_lid_code)
            }
        } else {
            (live_raw_text.to_owned(), active_lid_code)
        }
    } else {
        let (target_models, target_asr_code) = if target_code == "en" {
            (en_models, resolve_en_code(en_models))
        } else {
            (hi_models, "hi".to_owned())
        };
        let decoded = transcribe_segment(target_models, &target_asr_code, seg_pcm, &req.context_phrases);
        if decoded.trim().is_empty() && !live_raw_text.trim().is_empty() {
            (live_raw_text.to_owned(), active_lid_code)
        } else {
            (decoded, target_code)
        }
    };

    let resolved_language =
        resolve_output_language(LanguageMode::Auto, final_code, &raw_text, req.hinglish_script);
    let formatted_text = format_transcript(&raw_text, resolved_language, req.hinglish_script);

    AsrWorkerEvent::Finished {
        session_id: req.session_id,
        raw_text,
        formatted_text,
        detected_lang_code: final_code.to_owned(),
        resolved_language,
        duration_ms: elapsed_duration(started_at),
    }
}

fn elapsed_duration(started_at: Instant) -> DurationMs {
    DurationMs::new(u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX))
}

fn decode_auto_segment<'a>(
    en_models: &'a Models,
    hi_models: &'a Models,
    lid_model: &lid::Model,
    seg_pcm: &[f32],
    req: &SessionRequest,
) -> (String, String, &'static str, LanguageMode) {
    let voiced = lid_model.speech(seg_pcm);
    let voiced_slice = voiced.as_deref().unwrap_or(seg_pcm);
    let primary_code = pick_auto_segment_lang(lid_model, voiced_slice);
    let (primary_models, primary_asr_code) = if primary_code == "en" {
        (en_models, resolve_en_code(en_models))
    } else {
        (hi_models, "hi".to_owned())
    };

    let mut raw = transcribe_segment(primary_models, &primary_asr_code, seg_pcm, &req.context_phrases);
    let mut final_code = primary_code;

    if raw.trim().is_empty() && voiced_slice.len() >= MIN_VOICED_FALLBACK_SAMPLES {
        let alt_code = if primary_code == "en" { "hi" } else { "en" };
        let (alt_models, alt_asr_code) = if alt_code == "en" {
            (en_models, resolve_en_code(en_models))
        } else {
            (hi_models, "hi".to_owned())
        };
        let alt_raw = transcribe_segment(alt_models, &alt_asr_code, seg_pcm, &req.context_phrases);
        if !alt_raw.trim().is_empty() {
            raw = alt_raw;
            final_code = alt_code;
        }
    }

    let resolved =
        resolve_output_language(LanguageMode::Auto, final_code, &raw, req.hinglish_script);
    let formatted = format_transcript(&raw, resolved, req.hinglish_script);
    (raw, formatted, final_code, resolved)
}

fn pick_auto_segment_lang(lid_model: &lid::Model, voiced_pcm: &[f32]) -> &'static str {
    if let Some((lang, prob)) = lid_model.detect(voiced_pcm, &["en", "hi"])
        && lang == "en"
        && prob >= AUTO_FINAL_EN_CONFIDENCE
    {
        return "en";
    }
    "hi"
}

fn transcribe_segment(
    models: &Models,
    lang_code: &str,
    pcm: &[f32],
    context_phrases: &[String],
) -> String {
    let Ok(mut trans) = Transcription::new(models, lang_code, DEFAULT_BEAM) else {
        return String::new();
    };
    if !context_phrases.is_empty() {
        let refs: Vec<&str> = context_phrases.iter().map(String::as_str).collect();
        trans.set_context_phrases(&refs, tinyasr::DEFAULT_CONTEXT_SCORE);
    }
    trans.push(pcm);
    trans.finish();

    let mut words: Vec<Word> = Vec::new();
    for chunk_words in trans {
        words.extend(chunk_words);
    }
    join_words(&words)
}

/// Splits recording into VAD-detected turns separated by pauses >= 500 ms.
fn collect_speech_segments(lid_model: &lid::Model, audio: &[f32]) -> Vec<(usize, usize)> {
    let Some(raw_ranges) = lid_model.speech_ranges(audio) else {
        return Vec::new();
    };
    merge_padded_ranges(&raw_ranges, audio.len())
}

fn merge_padded_ranges(raw_ranges: &[(usize, usize)], total_len: usize) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for &(s, e) in raw_ranges {
        if e.saturating_sub(s) < MIN_SEGMENT_SAMPLES {
            continue;
        }
        let padded_s = s.saturating_sub(SEGMENT_PAD_SAMPLES);
        let padded_e = (e + SEGMENT_PAD_SAMPLES).min(total_len);
        if let Some((_, prev_end)) = out.last_mut()
            && padded_s.saturating_sub(*prev_end) < SEGMENT_MERGE_GAP_SAMPLES
        {
            *prev_end = (*prev_end).max(padded_e);
            continue;
        }
        out.push((padded_s, padded_e));
    }
    out
}

/// Classifies decoded transcript output as `English`, `Hindi`, or `Hinglish`.
pub fn resolve_output_language(
    requested: LanguageMode,
    decoded_lang_code: &str,
    raw_text: &str,
    hinglish_script: HinglishScript,
) -> LanguageMode {
    if is_en_lang_code(decoded_lang_code) {
        return LanguageMode::English;
    }
    if decoded_lang_code == "hi-Deva" || requested == LanguageMode::Hindi {
        return LanguageMode::Hindi;
    }
    if decoded_lang_code != "hi" && !decoded_lang_code.is_empty() {
        return LanguageMode::Auto;
    }

    let mut has_devanagari = false;
    let mut has_latin = false;
    for ch in raw_text.chars() {
        if ('\u{0900}'..='\u{097F}').contains(&ch) {
            has_devanagari = true;
        } else if ch.is_ascii_alphabetic() {
            has_latin = true;
        }
    }

    if (has_devanagari && has_latin)
        || requested == LanguageMode::Hinglish
        || (requested == LanguageMode::Auto && hinglish_script == HinglishScript::RomanizedLatin)
    {
        LanguageMode::Hinglish
    } else if has_latin && !has_devanagari {
        LanguageMode::English
    } else {
        LanguageMode::Hindi
    }
}

fn apply_session_events(
    events: &[Event],
    active_lang_code: &str,
    req: &SessionRequest,
    committed: &mut Vec<Word>,
    last_partial: &mut String,
    emit: &(dyn Fn(AsrWorkerEvent) + Send),
) {
    let mut open_snapshot: Vec<Word> = Vec::new();
    let mut tail_snapshot: Vec<Word> = Vec::new();
    let mut saw_partial = false;

    for ev in events {
        match ev {
            Event::Commit(words) => committed.extend(words.iter().cloned()),
            Event::Replace(words) => *committed = words.clone(),
            Event::Partial { open, tail } => {
                saw_partial = true;
                open_snapshot = open.clone();
                tail_snapshot = tail.clone();
            }
            Event::Eou { .. } => {}
        }
    }

    if saw_partial {
        let mut combined = committed.clone();
        combined.extend(open_snapshot);
        combined.extend(tail_snapshot);
        let raw_partial = join_words(&combined);
        let partial_mode = if is_en_lang_code(active_lang_code) {
            LanguageMode::English
        } else if req.language == LanguageMode::Auto {
            resolve_output_language(
                LanguageMode::Auto,
                active_lang_code,
                &raw_partial,
                req.hinglish_script,
            )
        } else {
            req.language
        };
        let display_partial = format_transcript(&raw_partial, partial_mode, req.hinglish_script);
        if !display_partial.is_empty() && display_partial != *last_partial {
            *last_partial = display_partial.clone();
            emit(AsrWorkerEvent::Partial {
                session_id: req.session_id,
                text: display_partial,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use winflow_core::AppPaths;

    #[test]
    fn merges_short_pauses_and_keeps_long_turn_boundaries() {
        // Two speech bursts separated by 200 ms -> merged into one after padding.
        let close = merge_padded_ranges(&[(4_000, 12_000), (15_200, 24_000)], 30_000);
        assert_eq!(close.len(), 1);

        // Two bursts separated by > 1.2 s -> remain two separate segments for per-turn LID.
        let far = merge_padded_ranges(&[(4_000, 12_000), (36_000, 48_000)], 55_000);
        assert_eq!(far.len(), 2);
    }

    #[test]
    fn resolves_auto_language_tags_across_english_hindi_and_hinglish() {
        assert_eq!(
            resolve_output_language(
                LanguageMode::Auto,
                "en",
                "Hello world",
                HinglishScript::RomanizedLatin
            ),
            LanguageMode::English
        );
        assert_eq!(
            resolve_output_language(
                LanguageMode::Auto,
                "hi",
                "कल meeting 10 बजे है.",
                HinglishScript::MixedDevanagari
            ),
            LanguageMode::Hinglish
        );
        assert_eq!(
            resolve_output_language(
                LanguageMode::Auto,
                "hi",
                "नमस्ते आज मौसम अच्छा है.",
                HinglishScript::MixedDevanagari
            ),
            LanguageMode::Hindi
        );
        assert_eq!(
            resolve_output_language(
                LanguageMode::Auto,
                "hi",
                "नमस्ते आज मौसम अच्छा है.",
                HinglishScript::RomanizedLatin
            ),
            LanguageMode::Hinglish
        );
    }

    #[test]
    fn worker_loads_downloaded_selective_models_and_runs_auto_and_explicit_sessions() {
        use crate::catalog::all_unpacked_present;
        let models_dir = AppPaths::resolve_default().models_dir;
        if !all_unpacked_present(&models_dir) {
            return;
        }

        let (tx, rx) = mpsc::channel();
        let engine = AsrEngine::spawn(move |ev| {
            let _ = tx.send(ev);
        })
        .expect("spawn engine");

        engine.send(AsrCommand::EnsureModels {
            models_dir,
            low_ram_mode: false,
        });

        let mut ready = false;
        while let Ok(ev) = rx.recv_timeout(Duration::from_secs(20)) {
            match ev {
                AsrWorkerEvent::ModelsState(ModelsLoadState::Ready { .. }) => {
                    ready = true;
                    break;
                }
                AsrWorkerEvent::ModelsState(ModelsLoadState::Error(err)) => {
                    panic!("model load failed: {err}");
                }
                _ => {}
            }
        }
        assert!(ready, "expected selective models to reach Ready state");

        // Run a silent 0.6s session across Auto, English, Hindi, and Hinglish.
        for (raw_sid, lang) in [
            (1, LanguageMode::Auto),
            (2, LanguageMode::English),
            (3, LanguageMode::Hindi),
            (4, LanguageMode::Hinglish),
        ] {
            let sid = SessionId::new(raw_sid);
            engine.send(AsrCommand::StartSession {
                session_id: sid,
                language: lang,
                hinglish_script: HinglishScript::RomanizedLatin,
                auto_lid: true,
                context_phrases: vec!["Win-Flow".to_owned()],
                enabled_languages: Vec::new(),
                explicit_lang: None,
            });
            engine.send(AsrCommand::PushAudio {
                session_id: sid,
                samples_16k: vec![0.0; 9_600],
            });
            engine.send(AsrCommand::FinishSession { session_id: sid });

            let finished = loop {
                match rx.recv_timeout(Duration::from_secs(10)) {
                    Ok(AsrWorkerEvent::Finished {
                        session_id,
                        formatted_text,
                        ..
                    }) if session_id == sid => break formatted_text,
                    Ok(AsrWorkerEvent::Failed { message, .. }) => {
                        panic!("session {sid} failed: {message}");
                    }
                    Ok(_) => continue,
                    Err(err) => panic!("timed out waiting for session {sid}: {err}"),
                }
            };
            assert!(finished.is_empty(), "silence should produce empty text");
        }

        engine.shutdown();
    }

    #[test]
    fn lazy_prepare_loads_on_session_and_evicts_after_idle_timeout() {
        use crate::catalog::all_unpacked_present;
        let models_dir = AppPaths::resolve_default().models_dir;
        if !all_unpacked_present(&models_dir) {
            return;
        }

        let (tx, rx) = mpsc::channel();
        let engine = AsrEngine::spawn(move |ev| {
            let _ = tx.send(ev);
        })
        .expect("spawn engine");

        engine.send(AsrCommand::PrepareModels {
            models_dir,
            low_ram_mode: true,
            idle_unload_secs: 1,
        });

        let ready = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("expected immediate Ready from PrepareModels");
        assert!(matches!(
            ready,
            AsrWorkerEvent::ModelsState(ModelsLoadState::Ready { .. })
        ));

        let sid = SessionId::new(77);
        engine.send(AsrCommand::StartSession {
            session_id: sid,
            language: LanguageMode::English,
            hinglish_script: HinglishScript::RomanizedLatin,
            auto_lid: false,
            context_phrases: Vec::new(),
            enabled_languages: Vec::new(),
            explicit_lang: None,
        });
        engine.send(AsrCommand::PushAudio {
            session_id: sid,
            samples_16k: vec![0.0; 6_400],
        });
        engine.send(AsrCommand::FinishSession { session_id: sid });

        let mut saw_finished = false;
        let mut saw_evicted = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while std::time::Instant::now() < deadline && !(saw_finished && saw_evicted) {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(AsrWorkerEvent::Finished { session_id, .. }) if session_id == sid => {
                    saw_finished = true;
                }
                Ok(AsrWorkerEvent::ModelsEvicted) => {
                    saw_evicted = true;
                }
                Ok(AsrWorkerEvent::Failed { message, .. }) => {
                    panic!("lazy session failed: {message}");
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        assert!(saw_finished, "expected lazy StartSession to finish");
        assert!(
            saw_evicted,
            "expected ModelsEvicted after 1 s idle timeout"
        );

        engine.shutdown();
    }

    #[test]
    fn shared_pack_and_multilang_routing_work_without_corrupting_scripts() {
        assert_eq!(
            resolve_output_language(
                LanguageMode::Auto,
                "mr",
                "मी आज मराठीत बोलत आहे.",
                HinglishScript::RomanizedLatin
            ),
            LanguageMode::Auto
        );
        assert_eq!(
            resolve_output_language(
                LanguageMode::Auto,
                "ta",
                "வணக்கம்",
                HinglishScript::RomanizedLatin
            ),
            LanguageMode::Auto
        );

        use crate::catalog::all_unpacked_present;
        let models_dir = AppPaths::resolve_default().models_dir;
        if !all_unpacked_present(&models_dir) {
            return;
        }

        let (tx, rx) = mpsc::channel();
        let engine = AsrEngine::spawn(move |ev| {
            let _ = tx.send(ev);
        })
        .expect("spawn engine");

        engine.send(AsrCommand::PrepareModels {
            models_dir,
            low_ram_mode: false,
            idle_unload_secs: 30,
        });
        let _ = rx.recv_timeout(Duration::from_secs(2));

        // Shared Marathi ("mr" on hi-mr-ur.tzf) + Russian ("ru" on en-ru-uk.tzf) + Auto routing
        for (raw_sid, extra) in [
            (91, Some("mr".to_owned())),
            (92, Some("ru".to_owned())),
            (93, None),
        ] {
            let sid = SessionId::new(raw_sid);
            engine.send(AsrCommand::StartSession {
                session_id: sid,
                language: LanguageMode::Auto,
                hinglish_script: HinglishScript::RomanizedLatin,
                auto_lid: true,
                context_phrases: Vec::new(),
                enabled_languages: vec![
                    "en".to_owned(),
                    "hi-Deva".to_owned(),
                    "hi".to_owned(),
                    "mr".to_owned(),
                    "ru".to_owned(),
                ],
                explicit_lang: extra,
            });
            engine.send(AsrCommand::PushAudio {
                session_id: sid,
                samples_16k: vec![0.0; 6_400],
            });
            engine.send(AsrCommand::FinishSession { session_id: sid });

            let finished = loop {
                match rx.recv_timeout(Duration::from_secs(15)) {
                    Ok(AsrWorkerEvent::Finished {
                        session_id,
                        formatted_text,
                        ..
                    }) if session_id == sid => break formatted_text,
                    Ok(AsrWorkerEvent::Failed { message, .. }) => {
                        panic!("multilang session {sid} failed: {message}");
                    }
                    Ok(_) => continue,
                    Err(err) => panic!("multilang session {sid} timeout: {err}"),
                }
            };
            assert!(finished.is_empty());
        }

        engine.shutdown();
    }
}
