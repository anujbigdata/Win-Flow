//! Dedicated background TinyASR engine with multi-language `Auto` mode (English + Hindi +
//! Hinglish active together), streaming partials, second-pass re-decoding, TinyPar paragraphing,
//! context biasing, and VAD-gated TinyLID routing.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use tinyasr::{DEFAULT_BEAM, Event, Models, Options, Session, Transcription, Word, lid};
use winflow_core::{DurationMs, HinglishScript, LanguageMode, SessionId};

use crate::catalog::{ModelPaths, core_and_any_pack_present, missing_artifacts};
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelsLoadState {
    Missing { missing_files: Vec<&'static str> },
    Loading,
    Ready { models_dir: PathBuf },
    Error(String),
}

/// Commands dispatched to the background ASR worker thread.
#[derive(Clone, Debug)]
pub enum AsrCommand {
    EnsureModels {
        models_dir: PathBuf,
        low_ram_mode: bool,
    },
    StartSession {
        session_id: SessionId,
        language: LanguageMode,
        hinglish_script: HinglishScript,
        auto_lid: bool,
        context_phrases: Vec<String>,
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

struct LoadedModels {
    models_dir: PathBuf,
    low_ram_mode: bool,
    en: Option<Models>,
    hi: Option<Models>,
    lid: Option<lid::Model>,
}

impl LoadedModels {
    fn load(models_dir: &Path, low_ram_mode: bool) -> Result<Self, String> {
        if !core_and_any_pack_present(models_dir) {
            let missing = missing_artifacts(models_dir)
                .into_iter()
                .map(|a| a.unpacked_filename)
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!("Missing core speech model files: {missing}"));
        }

        let paths = ModelPaths::from_dir(models_dir);
        let threads = inference_threads();

        let en = if !low_ram_mode && paths.en_asr.is_file() {
            Some(load_asr_pack(&paths.en_asr, &paths, threads)?)
        } else {
            None
        };
        let hi = if !low_ram_mode && paths.hi_asr.is_file() {
            Some(load_asr_pack(&paths.hi_asr, &paths, threads)?)
        } else {
            None
        };

        let lid = if paths.lid.is_file() {
            let mut lid_model =
                lid::Model::from_file(&paths.lid).map_err(|e| format!("tinylid load failed: {e}"))?;
            let vad_bytes =
                std::fs::read(&paths.vad).map_err(|e| format!("vad read failed: {e}"))?;
            lid_model
                .set_vad(&vad_bytes)
                .map_err(|e| format!("tinylid VAD failed: {e}"))?;
            lid_model.set_threads(threads);
            Some(lid_model)
        } else {
            None
        };

        Ok(Self {
            models_dir: models_dir.to_path_buf(),
            low_ram_mode,
            en,
            hi,
            lid,
        })
    }

    fn ensure_pack(&mut self, language: LanguageMode) -> Result<(), String> {
        let paths = ModelPaths::from_dir(&self.models_dir);
        let threads = inference_threads();
        match language {
            LanguageMode::English => {
                if self.low_ram_mode {
                    self.hi = None;
                }
                if self.en.is_none() {
                    if !paths.en_asr.is_file() {
                        return Err(
                            "English model (en-ru-uk.tzf) is missing — download it in Languages."
                                .to_owned(),
                        );
                    }
                    self.en = Some(load_asr_pack(&paths.en_asr, &paths, threads)?);
                }
            }
            LanguageMode::Hindi | LanguageMode::Hinglish => {
                if self.low_ram_mode {
                    self.en = None;
                }
                if self.hi.is_none() {
                    if !paths.hi_asr.is_file() {
                        return Err(
                            "Hindi/Hinglish model (hi-mr-ur.tzf) is missing — download it in Languages."
                                .to_owned(),
                        );
                    }
                    self.hi = Some(load_asr_pack(&paths.hi_asr, &paths, threads)?);
                }
            }
            LanguageMode::Auto => {
                if self.hi.is_none() && paths.hi_asr.is_file() {
                    self.hi = Some(load_asr_pack(&paths.hi_asr, &paths, threads)?);
                }
                if self.en.is_none() && paths.en_asr.is_file() {
                    self.en = Some(load_asr_pack(&paths.en_asr, &paths, threads)?);
                }
                if self.hi.is_none() && self.en.is_none() {
                    return Err("No downloaded language packs found on disk.".to_owned());
                }
            }
        }
        Ok(())
    }
}

fn load_asr_pack(asr_path: &Path, paths: &ModelPaths, threads: usize) -> Result<Models, String> {
    let mut models =
        Models::load_file(asr_path, &paths.vad).map_err(|e| format!("ASR load failed: {e}"))?;
    models
        .set_para_file(Some(&paths.para))
        .map_err(|e| format!("tinypar load failed: {e}"))?;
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
}

enum SessionLoopExit {
    Idle,
    StartNext(SessionRequest),
    ReloadModels {
        models_dir: PathBuf,
        low_ram_mode: bool,
    },
    Shutdown,
}

fn worker_loop(cmd_rx: Receiver<AsrCommand>, emit: Box<dyn Fn(AsrWorkerEvent) + Send>) {
    let mut loaded: Option<LoadedModels> = None;
    let mut pending_start: Option<SessionRequest> = None;

    loop {
        let next_cmd = if let Some(req) = pending_start.take() {
            AsrCommand::StartSession {
                session_id: req.session_id,
                language: req.language,
                hinglish_script: req.hinglish_script,
                auto_lid: req.auto_lid,
                context_phrases: req.context_phrases,
            }
        } else {
            match cmd_rx.recv() {
                Ok(cmd) => cmd,
                Err(_) => break,
            }
        };

        match next_cmd {
            AsrCommand::Shutdown => break,
            AsrCommand::EnsureModels {
                models_dir,
                low_ram_mode,
            } => {
                loaded = load_models_with_events(&models_dir, low_ram_mode, &*emit);
            }
            AsrCommand::StartSession {
                session_id,
                language,
                hinglish_script,
                auto_lid,
                context_phrases,
            } => {
                let req = SessionRequest {
                    session_id,
                    language,
                    hinglish_script,
                    auto_lid,
                    context_phrases,
                };
                match run_session_orchestrated(&mut loaded, &req, &cmd_rx, &*emit) {
                    SessionLoopExit::Idle => {}
                    SessionLoopExit::StartNext(next_req) => pending_start = Some(next_req),
                    SessionLoopExit::ReloadModels {
                        models_dir,
                        low_ram_mode,
                    } => {
                        loaded = load_models_with_events(&models_dir, low_ram_mode, &*emit);
                    }
                    SessionLoopExit::Shutdown => break,
                }
            }
            AsrCommand::PushAudio { .. }
            | AsrCommand::FinishSession { .. }
            | AsrCommand::CancelSession { .. } => {}
        }
    }
}

fn load_models_with_events(
    models_dir: &Path,
    low_ram_mode: bool,
    emit: &(dyn Fn(AsrWorkerEvent) + Send),
) -> Option<LoadedModels> {
    if !core_and_any_pack_present(models_dir) {
        let missing_files = missing_artifacts(models_dir)
            .into_iter()
            .map(|a| a.unpacked_filename)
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

fn run_session_orchestrated(
    loaded: &mut Option<LoadedModels>,
    req: &SessionRequest,
    cmd_rx: &Receiver<AsrCommand>,
    emit: &(dyn Fn(AsrWorkerEvent) + Send),
) -> SessionLoopExit {
    let Some(store) = loaded.as_mut() else {
        emit(AsrWorkerEvent::Failed {
            session_id: req.session_id,
            message: "Offline speech models are not loaded yet".to_owned(),
        });
        return SessionLoopExit::Idle;
    };

    if let Err(err) = store.ensure_pack(req.language) {
        emit(AsrWorkerEvent::Failed {
            session_id: req.session_id,
            message: err,
        });
        return SessionLoopExit::Idle;
    }

    let (initial_lang_code, initial_models) = match req.language {
        LanguageMode::English => ("en", store.en.as_ref()),
        LanguageMode::Hindi => ("hi-Deva", store.hi.as_ref()),
        LanguageMode::Hinglish => ("hi", store.hi.as_ref()),
        // Auto defaults live stream to `hi` when available, else falls back to English-only pack.
        LanguageMode::Auto => match store.hi.as_ref() {
            Some(hi) => ("hi", Some(hi)),
            None => ("en", store.en.as_ref()),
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
        && store.en.is_some()
        && store.hi.is_some()
        && store.lid.is_some();

    let mut audio_buf: Vec<f32> = Vec::new();
    let started_at = Instant::now();

    let first_outcome = run_single_model_session(
        store,
        initial_models,
        store.lid.as_ref().filter(|_| allow_early_lid),
        initial_lang_code,
        req,
        &mut audio_buf,
        started_at,
        cmd_rx,
        emit,
    );

    match first_outcome {
        SingleSessionOutcome::Exit(exit) => exit,
        SingleSessionOutcome::SwitchLiveToEnglish => {
            let Some(en_models) = store.en.as_ref() else {
                return SessionLoopExit::Idle;
            };
            let second_outcome = run_single_model_session(
                store,
                en_models,
                None,
                "en",
                req,
                &mut audio_buf,
                started_at,
                cmd_rx,
                emit,
            );
            match second_outcome {
                SingleSessionOutcome::Exit(exit) => exit,
                SingleSessionOutcome::SwitchLiveToEnglish => SessionLoopExit::Idle,
            }
        }
    }
}

enum SingleSessionOutcome {
    Exit(SessionLoopExit),
    SwitchLiveToEnglish,
}

#[allow(clippy::too_many_arguments)]
fn run_single_model_session(
    store: &LoadedModels,
    models: &Models,
    early_lid: Option<&lid::Model>,
    lang_code: &str,
    req: &SessionRequest,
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
            } => {
                return SingleSessionOutcome::Exit(SessionLoopExit::StartNext(SessionRequest {
                    session_id,
                    language,
                    hinglish_script,
                    auto_lid,
                    context_phrases,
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
                {
                    if let Some(speech) = lid_model.speech(audio_buf)
                        && speech.len() >= EARLY_LID_VOICED_SAMPLES
                    {
                        lid_decided = true;
                        if let Some((detected, prob)) = lid_model.detect(&speech, &["en", "hi"])
                            && detected == "en"
                            && prob >= AUTO_SWITCH_EN_CONFIDENCE
                        {
                            return SingleSessionOutcome::SwitchLiveToEnglish;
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

    if req.language == LanguageMode::Auto
        && let (Some(en_models), Some(hi_models), Some(lid_model)) =
            (store.en.as_ref(), store.hi.as_ref(), store.lid.as_ref())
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

    let (raw_text, final_code) = if target_code == active_lang_code {
        if live_raw_text.trim().is_empty() && voiced_slice.len() >= MIN_VOICED_FALLBACK_SAMPLES {
            // Alternate pass safety net if live model missed voiced audio.
            let alt_code = if active_lang_code == "en" { "hi" } else { "en" };
            let alt_models = if alt_code == "en" { en_models } else { hi_models };
            let alt_raw = transcribe_segment(alt_models, alt_code, seg_pcm, &req.context_phrases);
            if !alt_raw.trim().is_empty() {
                (alt_raw, alt_code)
            } else {
                (live_raw_text.to_owned(), active_lang_code)
            }
        } else {
            (live_raw_text.to_owned(), active_lang_code)
        }
    } else {
        let target_models = if target_code == "en" { en_models } else { hi_models };
        let decoded = transcribe_segment(target_models, target_code, seg_pcm, &req.context_phrases);
        if decoded.trim().is_empty() && !live_raw_text.trim().is_empty() {
            (live_raw_text.to_owned(), active_lang_code)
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
    let primary_models = if primary_code == "en" { en_models } else { hi_models };

    let mut raw = transcribe_segment(primary_models, primary_code, seg_pcm, &req.context_phrases);
    let mut final_code = primary_code;

    if raw.trim().is_empty() && voiced_slice.len() >= MIN_VOICED_FALLBACK_SAMPLES {
        let alt_code = if primary_code == "en" { "hi" } else { "en" };
        let alt_models = if alt_code == "en" { en_models } else { hi_models };
        let alt_raw = transcribe_segment(alt_models, alt_code, seg_pcm, &req.context_phrases);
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
    if decoded_lang_code == "en" {
        return LanguageMode::English;
    }
    if decoded_lang_code == "hi-Deva" || requested == LanguageMode::Hindi {
        return LanguageMode::Hindi;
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
        let partial_mode = if active_lang_code == "en" {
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
}
