//! Background runtime orchestrator bridging Win32 hooks, WASAPI audio capture,
//! TinyASR inference, persistent JSON stores, the Rune dashboard, HUD overlay, and tray.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rune::{AppHandle, Live, LiveText, OverlayHandle, ScreenEdge, Tray};
use serde::{Deserialize, Serialize};
use winflow_asr::catalog::{
    REQUIRED_ARTIFACTS, artifacts_for_languages, core_and_any_pack_present, has_legacy_en_only,
    missing_artifacts,
};
use winflow_asr::catalog_all::{
    ALL_PACK_ARTIFACTS, artifacts_for_language_codes, artifacts_for_pack_ids,
    catalog_language_by_code, pack_by_id,
};
use winflow_asr::manifest::{
    ManifestModelEntry, ModelUpdatePlan, catalog_manifest_entries,
};
use winflow_asr::{AsrCommand, AsrEngine, AsrWorkerEvent, ModelsLoadState};
use winflow_audio::{AudioDeviceInfo, AudioMeter, BAND_COUNT, CaptureSession, list_capture_devices};
use winflow_core::{
    AppPaths, AppSettings, DictEntryId, DictationMachine, DictionaryStore, FocusTarget,
    HistoryStore, HudPosition, HudPresentation, InjectionMethod, LanguageMode, MachineEffect,
    MachineInput, SessionId, SnippetId, ToastKind, TranscriptId, UnixMs, default_enabled_languages,
    load_json_or_default, save_json_pretty,
};

#[cfg(target_os = "windows")]
use winflow_win32::caps_hook::{CapsHook, HookEvent};
#[cfg(target_os = "windows")]
use winflow_win32::focus::TargetWindowToken;
#[cfg(target_os = "windows")]
use winflow_win32::hud_pill::Win32Hud;
#[cfg(target_os = "windows")]
use winflow_win32::inject::DeliveryStatus;

use crate::downloader::{
    ModelDownloadPhase, run_manifest_update_worker, run_selective_download_worker,
};
use crate::gpu::{GpuDeviceSummary, apply_gpu_preference, collect_hardware_gpus};
use crate::model_updater::{
    ModelsUpdatePhase, ModelsUpdateUiState, check_models_manifest_async,
};
use crate::tray::{tray_icon, tray_menu, tray_tooltip};
use crate::ui::dashboard::DashboardState;
use crate::ui::hud::HudState;
use crate::updater::{UpdateUiState, UpdaterHost, open_release_url_in_browser};

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn wait_unpoisoned<'a, T>(cv: &Condvar, guard: MutexGuard<'a, T>) -> MutexGuard<'a, T> {
    cv.wait(guard).unwrap_or_else(|e| e.into_inner())
}

fn wait_timeout_unpoisoned<'a, T>(
    cv: &Condvar,
    guard: MutexGuard<'a, T>,
    dur: Duration,
) -> MutexGuard<'a, T> {
    cv.wait_timeout(guard, dur)
        .unwrap_or_else(|e| e.into_inner())
        .0
}

/// Integrity snapshot for one selective model artifact on disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ModelFileStatus {
    pub id: String,
    pub unpacked_filename: String,
    pub compressed_bytes: u64,
    pub present: bool,
    pub size_bytes: u64,
}

/// Complete read-only state pushed from [`Orchestrator`] to [`DashboardState`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct UiSnapshot {
    pub models_dir: String,
    pub settings: AppSettings,
    #[serde(skip)]
    pub detected_gpus: Vec<GpuDeviceSummary>,
    pub history: HistoryStore,
    pub dictionary: DictionaryStore,
    pub devices: Vec<AudioDeviceInfo>,
    pub models_state: ModelsLoadState,
    pub model_statuses: Vec<ModelFileStatus>,
    #[serde(default)]
    pub legacy_en_migration_available: bool,
    #[serde(default)]
    pub models_update: ModelsUpdateUiState,
    pub downloading_models: bool,
    pub download_status: Option<String>,
    pub download_error: Option<String>,
    pub download_bytes_done: u64,
    pub download_bytes_total: u64,
    pub download_speed_bps: u64,
    pub download_file_phases: Vec<(String, ModelDownloadPhase)>,
    pub mic_test_active: bool,
    pub caps_test_detected: bool,
    pub caps_hook_error: Option<String>,
    pub is_listening: bool,
    pub last_error: Option<String>,
    pub update: UpdateUiState,
}

impl UiSnapshot {
    pub(crate) fn for_headless(settings: AppSettings) -> Self {
        let model_statuses: Vec<ModelFileStatus> = REQUIRED_ARTIFACTS
            .iter()
            .map(|a| ModelFileStatus {
                id: a.id.to_owned(),
                unpacked_filename: a.unpacked_filename.to_owned(),
                compressed_bytes: a.compressed_bytes,
                present: true,
                size_bytes: a.compressed_bytes,
            })
            .collect();
        let file_phases = REQUIRED_ARTIFACTS
            .iter()
            .map(|a| (a.id.to_owned(), ModelDownloadPhase::Installed))
            .collect();
        Self {
            models_dir: AppPaths::resolve_default()
                .models_dir
                .display()
                .to_string(),
            settings,
            detected_gpus: Vec::new(),
            history: HistoryStore::default(),
            dictionary: DictionaryStore::default(),
            devices: Vec::new(),
            models_state: ModelsLoadState::Ready {
                models_dir: AppPaths::resolve_default().models_dir,
            },
            model_statuses,
            legacy_en_migration_available: false,
            models_update: ModelsUpdateUiState::for_headless(),
            downloading_models: false,
            download_status: None,
            download_error: None,
            download_bytes_done: 0,
            download_bytes_total: 0,
            download_speed_bps: 0,
            download_file_phases: file_phases,
            mic_test_active: false,
            caps_test_detected: false,
            caps_hook_error: None,
            is_listening: false,
            last_error: None,
            update: UpdateUiState::for_headless(),
        }
    }
}

/// Commands dispatched asynchronously from Rune UI views or Tray events.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum AppCommand {
    OpenDashboard,
    SetLanguage(LanguageMode),
    CycleLanguage,
    ToggleEnabledLanguage { code: String },
    SetExplicitExtraLanguage(Option<String>),
    DownloadLanguagePack { code: String },
    DownloadLanguageCodes { codes: Vec<String> },
    UninstallPack { pack_id: String },
    ToggleDictationFromUi,
    CancelDictation,
    StopDictation,
    UpdateSettings(AppSettings),
    AddDictionaryEntry { spoken: String, replacement: String },
    ToggleDictionaryEntry(DictEntryId),
    RemoveDictionaryEntry(DictEntryId),
    AddSnippet { trigger: String, expansion: String },
    ToggleSnippet(SnippetId),
    RemoveSnippet(SnippetId),
    DeleteHistoryEntry(TranscriptId),
    ClearHistory,
    ToggleMicTest,
    RefreshDevices,
    DownloadMissingModels,
    DownloadSelectedModels { english: bool, hindi: bool, hinglish: bool },
    UpgradeEnglishModel,
    CheckForModelUpdates,
    ApplyModelUpdates,
    CancelModelDownload,
    CompleteOnboarding { language: LanguageMode },
    SimulateCapsTest,
    CheckForUpdates,
    InstallUpdate,
    OpenReleaseUrl(String),
    Shutdown,
}

/// Lightweight clonable handle allowing UI views and tray callbacks to drive the backend
/// without blocking the Rune event loop.
#[derive(Clone)]
pub(crate) struct AppBridge {
    cmd_tx: Option<Sender<AppCommand>>,
    bars: Arc<[Live<f32>; BAND_COUNT]>,
    mic_test_level: Arc<Live<f32>>,
    hud_caption: Arc<LiveText>,
    update_progress: Arc<Live<f32>>,
    model_dl_progress: Arc<Live<f32>>,
}

impl AppBridge {
    pub(crate) fn new_pair() -> (Self, Receiver<AppCommand>) {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let bridge = Self {
            cmd_tx: Some(cmd_tx),
            bars: Arc::new(std::array::from_fn(|_| Live::new(0.08))),
            mic_test_level: Arc::new(Live::new(0.0)),
            hud_caption: Arc::new(LiveText::new("")),
            update_progress: Arc::new(Live::new(0.0)),
            model_dl_progress: Arc::new(Live::new(0.0)),
        };
        (bridge, cmd_rx)
    }

    pub(crate) fn headless() -> Self {
        Self {
            cmd_tx: None,
            bars: Arc::new(std::array::from_fn(|_| Live::new(0.08))),
            mic_test_level: Arc::new(Live::new(0.0)),
            hud_caption: Arc::new(LiveText::new("")),
            update_progress: Arc::new(Live::new(0.0)),
            model_dl_progress: Arc::new(Live::new(0.0)),
        }
    }

    pub(crate) fn send(&self, cmd: AppCommand) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(cmd);
        }
    }

    pub(crate) fn bars(&self) -> Arc<[Live<f32>; BAND_COUNT]> {
        Arc::clone(&self.bars)
    }

    pub(crate) fn mic_test_level(&self) -> Arc<Live<f32>> {
        Arc::clone(&self.mic_test_level)
    }

    pub(crate) fn hud_caption(&self) -> Arc<LiveText> {
        Arc::clone(&self.hud_caption)
    }

    pub(crate) fn update_progress(&self) -> Arc<Live<f32>> {
        Arc::clone(&self.update_progress)
    }

    pub(crate) fn model_dl_progress(&self) -> Arc<Live<f32>> {
        Arc::clone(&self.model_dl_progress)
    }
}

/// Preloads initial persisted state fast on disk before creating the main app window.
pub(crate) fn load_initial_snapshot() -> UiSnapshot {
    load_initial_snapshot_inner(true)
}

/// Preloads daemon startup state without probing GPU adapters (avoiding DX12 UMD init).
#[cfg(target_os = "windows")]
pub(crate) fn load_initial_snapshot_for_daemon() -> UiSnapshot {
    load_initial_snapshot_inner(false)
}

fn load_initial_snapshot_inner(probe_gpus: bool) -> UiSnapshot {
    let paths = AppPaths::resolve_default();
    let _ = paths.ensure_dirs();
    let mut settings: AppSettings = load_json_or_default(&paths.config_file).unwrap_or_default();
    if settings.upgrade_legacy() {
        let _ = save_json_pretty(&paths.config_file, &settings);
    }
    let mut history: HistoryStore = load_json_or_default(&paths.history_file).unwrap_or_default();
    history.enforce_cap(settings.max_history_entries);
    let mut dictionary: DictionaryStore =
        load_json_or_default(&paths.dictionary_file).unwrap_or_default();
    dictionary.sanitize();
    let devices = list_capture_devices();
    let detected_gpus = if probe_gpus {
        collect_hardware_gpus()
    } else {
        Vec::new()
    };
    let model_statuses = collect_model_statuses(&paths.models_dir);
    let missing: Vec<String> = missing_artifacts(&paths.models_dir)
        .into_iter()
        .map(|a| a.unpacked_filename.to_owned())
        .collect();
    let models_state = if core_and_any_pack_present(&paths.models_dir) {
        ModelsLoadState::Loading
    } else {
        ModelsLoadState::Missing {
            missing_files: missing,
        }
    };
    let legacy_en_migration_available = has_legacy_en_only(&paths.models_dir);
    let models_update = ModelsUpdateUiState::initial(&paths.models_dir);
    let file_phases = model_statuses
        .iter()
        .map(|m| {
            (
                m.id.clone(),
                if m.present {
                    ModelDownloadPhase::Installed
                } else {
                    ModelDownloadPhase::Pending
                },
            )
        })
        .collect();

    let update = UpdateUiState::initial(
        settings.auto_check_updates,
        std::env::current_exe().ok().as_deref(),
    );

    UiSnapshot {
        models_dir: paths.models_dir.display().to_string(),
        settings,
        detected_gpus,
        history,
        dictionary,
        devices,
        models_state,
        model_statuses,
        legacy_en_migration_available,
        models_update,
        downloading_models: false,
        download_status: None,
        download_error: None,
        download_bytes_done: 0,
        download_bytes_total: 0,
        download_speed_bps: 0,
        download_file_phases: file_phases,
        mic_test_active: false,
        caps_test_detected: false,
        caps_hook_error: None,
        is_listening: false,
        last_error: None,
        update,
    }
}

pub(crate) enum OrchestratorEvent {
    Command(AppCommand),
    #[cfg(target_os = "windows")]
    Hook(HookEvent),
    #[cfg(target_os = "windows")]
    ChildUiDisconnected,
    AudioCaptureReady {
        gen_id: u64,
        result: Result<(CaptureSession, Receiver<Vec<f32>>), String>,
    },
    Asr(AsrWorkerEvent),
    FocusReady(FocusTarget),
    DeliveryFallback(String),
    DeliveryFailed(String),
    TimerWake,
    UpdaterWake,
    UpdaterProgressTick,
    DownloadProgress {
        status: String,
        bytes_done: u64,
        total_bytes: u64,
        speed_bps: u64,
        model_statuses: Vec<ModelFileStatus>,
        file_phases: Vec<(String, ModelDownloadPhase)>,
    },
    DownloadFinished {
        ok: bool,
        cancelled: bool,
        error: Option<String>,
        message: String,
        model_statuses: Vec<ModelFileStatus>,
        file_phases: Vec<(String, ModelDownloadPhase)>,
    },
    ModelsManifestChecked {
        manual: bool,
        outcome: Result<Option<ModelUpdatePlan>, String>,
    },
}

enum Win32Job {
    ProbeFocus,
    Deliver {
        text: String,
        method: InjectionMethod,
        restore_clipboard: bool,
    },
    CopyClipboard(String),
    SetAutostart(bool),
}

struct TimerSlot {
    deadline_ms: Option<u64>,
    shutdown: bool,
}

struct TimerWakeup {
    state: Arc<(Mutex<TimerSlot>, Condvar)>,
    worker: Option<thread::JoinHandle<()>>,
}

impl TimerWakeup {
    fn spawn(orch_tx: Sender<OrchestratorEvent>, epoch: Instant) -> Self {
        let state = Arc::new((
            Mutex::new(TimerSlot {
                deadline_ms: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let shared = Arc::clone(&state);
        let worker = thread::Builder::new()
            .name("winflow-timer".to_owned())
            .spawn(move || {
                let (lock, cv) = &*shared;
                let mut guard = lock_unpoisoned(lock);
                while !guard.shutdown {
                    let Some(due_ms) = guard.deadline_ms else {
                        guard = wait_unpoisoned(cv, guard);
                        continue;
                    };
                    let now_ms = elapsed_ms(epoch);
                    if now_ms >= due_ms {
                        guard.deadline_ms = None;
                        drop(guard);
                        let _ = orch_tx.send(OrchestratorEvent::TimerWake);
                        guard = lock_unpoisoned(lock);
                    } else {
                        let wait = Duration::from_millis(due_ms - now_ms);
                        guard = wait_timeout_unpoisoned(cv, guard, wait);
                    }
                }
            })
            .ok();
        Self { state, worker }
    }

    fn schedule(&self, due_ms: u64) {
        let (lock, cv) = &*self.state;
        let mut guard = lock_unpoisoned(lock);
        guard.deadline_ms = Some(due_ms);
        cv.notify_one();
    }

    fn shutdown(&mut self) {
        let (lock, cv) = &*self.state;
        let mut guard = lock_unpoisoned(lock);
        guard.shutdown = true;
        cv.notify_all();
        drop(guard);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

struct MeterShared {
    active_dictation: bool,
    active_test: bool,
    shutdown: bool,
    meter: Arc<AudioMeter>,
}

struct MeterPump {
    shared: Arc<(Mutex<MeterShared>, Condvar)>,
    worker: Option<thread::JoinHandle<()>>,
}

impl MeterPump {
    fn spawn(
        meter: Arc<AudioMeter>,
        bars: Arc<[Live<f32>; BAND_COUNT]>,
        mic_test_level: Arc<Live<f32>>,
        #[cfg(target_os = "windows")] win32_hud: Option<Arc<Win32Hud>>,
        #[cfg(target_os = "windows")] ipc_host: Option<Arc<crate::ipc::IpcServerHost>>,
    ) -> Self {
        let shared = Arc::new((
            Mutex::new(MeterShared {
                active_dictation: false,
                active_test: false,
                shutdown: false,
                meter,
            }),
            Condvar::new(),
        ));
        let state = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("winflow-meter-pump".to_owned())
            .spawn(move || {
                let (lock, cv) = &*state;
                let mut wave_phase = 0.0_f32;
                let mut guard = lock_unpoisoned(lock);
                while !guard.shutdown {
                    if !guard.active_dictation && !guard.active_test {
                        guard = wait_unpoisoned(cv, guard);
                        continue;
                    }
                    let snap = guard.meter.snapshot();
                    let rms = (guard.meter.rms() * 4.5).clamp(0.0, 1.0);
                    let dict_on = guard.active_dictation;
                    let test_on = guard.active_test;
                    drop(guard);

                    if dict_on {
                        let mut frame_bars = [0.14_f32; BAND_COUNT];
                        for (i, ((live, out), &val)) in
                            bars.iter().zip(frame_bars.iter_mut()).zip(snap.iter()).enumerate()
                        {
                            let breath = 0.14
                                + 0.08 * (0.5 + 0.5 * (wave_phase - (i as f32) * 0.55).sin());
                            let height = (breath + val * 0.86).clamp(0.14, 1.0);
                            *out = height;
                            live.set(height);
                        }
                        #[cfg(target_os = "windows")]
                        if let Some(hud) = &win32_hud {
                            hud.set_bars(&frame_bars);
                        }
                        wave_phase = (wave_phase + 0.16) % std::f32::consts::TAU;
                    }
                    if test_on {
                        mic_test_level.set(rms);
                        #[cfg(target_os = "windows")]
                        if let Some(host) = &ipc_host {
                            host.push_telemetry(Some(rms), None, None);
                        }
                    }

                    thread::sleep(Duration::from_millis(16));
                    guard = lock_unpoisoned(lock);
                }
            })
            .ok();
        Self { shared, worker }
    }

    fn set_dictation_active(&self, active: bool) {
        let (lock, cv) = &*self.shared;
        let mut guard = lock_unpoisoned(lock);
        guard.active_dictation = active;
        if !active && !guard.active_test {
            guard.meter.reset();
        }
        cv.notify_all();
    }

    fn set_test_active(&self, active: bool) {
        let (lock, cv) = &*self.shared;
        let mut guard = lock_unpoisoned(lock);
        guard.active_test = active;
        if !active && !guard.active_dictation {
            guard.meter.reset();
        }
        cv.notify_all();
    }

    fn shutdown(&mut self) {
        let (lock, cv) = &*self.shared;
        let mut guard = lock_unpoisoned(lock);
        guard.shutdown = true;
        cv.notify_all();
        drop(guard);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

struct UpdateProgressState {
    active: bool,
    shutdown: bool,
}

struct UpdateProgressTicker {
    state: Arc<(Mutex<UpdateProgressState>, Condvar)>,
    worker: Option<thread::JoinHandle<()>>,
}

impl UpdateProgressTicker {
    fn spawn(orch_tx: Sender<OrchestratorEvent>) -> Self {
        let state = Arc::new((
            Mutex::new(UpdateProgressState {
                active: false,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let shared = Arc::clone(&state);
        let worker = thread::Builder::new()
            .name("winflow-update-prog".to_owned())
            .spawn(move || {
                let (lock, cv) = &*shared;
                let mut guard = lock_unpoisoned(lock);
                while !guard.shutdown {
                    if !guard.active {
                        guard = wait_unpoisoned(cv, guard);
                        continue;
                    }
                    drop(guard);
                    let _ = orch_tx.send(OrchestratorEvent::UpdaterProgressTick);
                    thread::sleep(Duration::from_millis(120));
                    guard = lock_unpoisoned(lock);
                }
            })
            .ok();
        Self { state, worker }
    }

    fn set_active(&self, active: bool) {
        let (lock, cv) = &*self.state;
        let mut guard = lock_unpoisoned(lock);
        if guard.active != active {
            guard.active = active;
            cv.notify_one();
        }
    }

    fn shutdown(&mut self) {
        let (lock, cv) = &*self.state;
        let mut guard = lock_unpoisoned(lock);
        guard.shutdown = true;
        guard.active = false;
        cv.notify_all();
        drop(guard);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

pub(crate) enum UiSink {
    #[cfg(target_os = "windows")]
    Ipc(Arc<crate::ipc::IpcServerHost>),
    #[allow(dead_code)]
    RuneApp(AppHandle<DashboardState>),
}

pub(crate) enum HudSink {
    #[cfg(target_os = "windows")]
    Win32(Arc<Win32Hud>),
    #[allow(dead_code)]
    RuneOverlay(OverlayHandle<HudState>),
}

/// Runs the split-process Windows daemon orchestrator loop on the calling thread until exit.
#[cfg(target_os = "windows")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_daemon_orchestrator_blocking(
    orch_tx: Sender<OrchestratorEvent>,
    orch_rx: Receiver<OrchestratorEvent>,
    bridge: AppBridge,
    cmd_rx: Receiver<AppCommand>,
    initial: UiSnapshot,
    ipc_host: Arc<crate::ipc::IpcServerHost>,
    win32_hud: Arc<Win32Hud>,
    tray_slot: Arc<Mutex<Option<Tray>>>,
) {
    run_orchestrator_inner(
        orch_tx,
        orch_rx,
        bridge,
        cmd_rx,
        initial,
        UiSink::Ipc(ipc_host),
        HudSink::Win32(win32_hud),
        tray_slot,
    );
}

/// Spawns the live Win-Flow orchestrator thread (in-process Rune fallback on non-Windows targets).
#[allow(dead_code)]
pub(crate) fn start_orchestrator(
    bridge: AppBridge,
    cmd_rx: Receiver<AppCommand>,
    initial: UiSnapshot,
    app_handle: AppHandle<DashboardState>,
    hud_handle: OverlayHandle<HudState>,
    tray_slot: Arc<Mutex<Option<Tray>>>,
) -> Option<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("winflow-orchestrator".to_owned())
        .spawn(move || {
            let (orch_tx, orch_rx) = mpsc::channel();
            run_orchestrator_inner(
                orch_tx,
                orch_rx,
                bridge,
                cmd_rx,
                initial,
                UiSink::RuneApp(app_handle),
                HudSink::RuneOverlay(hud_handle),
                tray_slot,
            );
        })
        .ok()
}

#[allow(clippy::too_many_arguments)]
fn run_orchestrator_inner(
    orch_tx: Sender<OrchestratorEvent>,
    orch_rx: Receiver<OrchestratorEvent>,
    bridge: AppBridge,
    cmd_rx: Receiver<AppCommand>,
    mut snap: UiSnapshot,
    ui_sink: UiSink,
    hud_sink: HudSink,
    tray_slot: Arc<Mutex<Option<Tray>>>,
) {
    let epoch = Instant::now();
    let paths = AppPaths::resolve_default();
    let _ = paths.ensure_dirs();

    // Forward UI/tray commands into the unified orchestrator event loop.
    {
        let tx = orch_tx.clone();
        let _ = thread::Builder::new()
            .name("winflow-cmd-fwd".to_owned())
            .spawn(move || {
                while let Ok(cmd) = cmd_rx.recv() {
                    let is_shutdown = matches!(cmd, AppCommand::Shutdown);
                    let _ = tx.send(OrchestratorEvent::Command(cmd));
                    if is_shutdown {
                        break;
                    }
                }
            });
    }

    // Install Caps Lock global keyboard hook on Windows.
    #[cfg(target_os = "windows")]
    let mut caps_hook: Option<CapsHook> = {
        let (hook_tx, hook_rx) = mpsc::channel();
        match CapsHook::install(hook_tx) {
            Ok(hook) => {
                let tx = orch_tx.clone();
                let _ = thread::Builder::new()
                    .name("winflow-hook-fwd".to_owned())
                    .spawn(move || {
                        while let Ok(ev) = hook_rx.recv() {
                            if tx.send(OrchestratorEvent::Hook(ev)).is_err() {
                                break;
                            }
                        }
                    });
                Some(hook)
            }
            Err(err) => {
                snap.caps_hook_error = Some(err);
                None
            }
        }
    };

    // Spawn TinyASR background worker and trigger initial selective model loading.
    let asr_tx_sink = orch_tx.clone();
    let asr = AsrEngine::spawn(move |ev| {
        let _ = asr_tx_sink.send(OrchestratorEvent::Asr(ev));
    })
    .ok();

    if let Some(engine) = &asr {
        engine.send(AsrCommand::PrepareModels {
            models_dir: paths.models_dir.clone(),
            low_ram_mode: snap.settings.low_ram_mode,
            idle_unload_secs: snap.settings.idle_unload_secs,
        });
    }

    // Dedicated STA/Win32 worker for focus probing, text delivery, clipboard, and autostart.
    let (win32_tx, win32_rx) = mpsc::channel::<Win32Job>();
    let win32_worker = {
        let tx = orch_tx.clone();
        thread::Builder::new()
            .name("winflow-win32-io".to_owned())
            .spawn(move || run_win32_worker(win32_rx, tx))
            .ok()
    };

    // Audio capture meter + PCM forwarding pump (active session ID stays synchronized via Release/Acquire).
    let meter = Arc::new(AudioMeter::new());
    let mut meter_pump = MeterPump::spawn(
        Arc::clone(&meter),
        bridge.bars(),
        bridge.mic_test_level(),
        #[cfg(target_os = "windows")]
        match &hud_sink {
            HudSink::Win32(hud) => Some(Arc::clone(hud)),
            HudSink::RuneOverlay(_) => None,
        },
        #[cfg(target_os = "windows")]
        match &ui_sink {
            UiSink::Ipc(host) => Some(Arc::clone(host)),
            UiSink::RuneApp(_) => None,
        },
    );
    let mut timer = TimerWakeup::spawn(orch_tx.clone(), epoch);
    let mut update_ticker = UpdateProgressTicker::spawn(orch_tx.clone());

    let updater_wake_tx = orch_tx.clone();
    let mut updater = UpdaterHost::start(
        paths.root.join("updates"),
        snap.settings.auto_check_updates,
        Arc::new(move || {
            let _ = updater_wake_tx.send(OrchestratorEvent::UpdaterWake);
        }),
    );
    snap.update = updater.state().clone();
    bridge.update_progress().set(snap.update.progress_ratio());
    update_ticker.set_active(updater.is_downloading());

    if snap.settings.auto_check_updates && core_and_any_pack_present(&paths.models_dir) {
        check_models_manifest_async(paths.models_dir.clone(), false, orch_tx.clone());
    }

    let active_asr_session_id = Arc::new(AtomicU64::new(0));
    let audio_open_gen = Arc::new(AtomicU64::new(0));
    let mut next_session_id: u64 = 1;
    let mut audio_capture: Option<CaptureSession> = None;
    let mut mic_test_capture: Option<CaptureSession> = None;
    let mut audio_pump_running = Arc::new(AtomicBool::new(false));
    let mut caps_down_anchor: Option<(u32, u64)> = None;
    let _ = &audio_pump_running;

    let mut machine = DictationMachine::new(snap.settings.clone());
    let mut prev_hud_visible = false;
    let mut download_cancel: Option<Arc<AtomicBool>> = None;

    push_ui_snapshot(&ui_sink, &snap);
    apply_hud_edge(&hud_sink, snap.settings.hud_position);
    let show_live = snap.settings.show_live_preview_in_hud;
    if let HudSink::RuneOverlay(hud_handle) = &hud_sink {
        hud_handle.update(move |hud, _| hud.show_live_preview = show_live);
    }

    while let Ok(event) = orch_rx.recv() {
        let mut snapshot_dirty = false;
        let mut effects = Vec::new();

        match event {
            OrchestratorEvent::Command(cmd) => match cmd {
                AppCommand::Shutdown => {
                    break;
                }
                AppCommand::OpenDashboard => {
                    match &ui_sink {
                        #[cfg(target_os = "windows")]
                        UiSink::Ipc(host) => host.open_or_focus_ui(),
                        UiSink::RuneApp(app_handle) => {
                            app_handle.open();
                            app_handle.focus();
                        }
                    }
                    updater.set_app_focused(true);
                }
                AppCommand::SetLanguage(lang) => {
                    let changed = snap.settings.language != lang
                        || snap.settings.selected_extra_language.is_some();
                    if changed {
                        snap.settings.language = lang;
                        snap.settings.selected_extra_language = None;
                        let _ = save_json_pretty(&paths.config_file, &snap.settings);
                        effects.extend(
                            machine.step(MachineInput::UpdateSettings(snap.settings.clone()), &snap.dictionary),
                        );
                        sync_tray(&tray_slot, snap.settings.language, machine.is_listening());
                        snapshot_dirty = true;
                    }
                }
                AppCommand::CycleLanguage => {
                    snap.settings.selected_extra_language = None;
                    effects.extend(machine.step(MachineInput::CycleLanguage, &snap.dictionary));
                    snap.settings.language = machine.settings().language;
                    let _ = save_json_pretty(&paths.config_file, &snap.settings);
                    sync_tray(&tray_slot, snap.settings.language, machine.is_listening());
                    snapshot_dirty = true;
                }
                AppCommand::ToggleEnabledLanguage { code } => {
                    if let Some(pos) = snap
                        .settings
                        .enabled_languages
                        .iter()
                        .position(|c| c.eq_ignore_ascii_case(&code))
                    {
                        if snap.settings.enabled_languages.len() > 1 {
                            snap.settings.enabled_languages.remove(pos);
                            if snap
                                .settings
                                .selected_extra_language
                                .as_deref()
                                .is_some_and(|c| c.eq_ignore_ascii_case(&code))
                            {
                                snap.settings.selected_extra_language = None;
                            }
                            let _ = save_json_pretty(&paths.config_file, &snap.settings);
                            snapshot_dirty = true;
                        }
                    } else if let Some(cat) = catalog_language_by_code(&code) {
                        snap.settings.enabled_languages.push(cat.code.to_owned());
                        let _ = save_json_pretty(&paths.config_file, &snap.settings);
                        snapshot_dirty = true;
                    }
                }
                AppCommand::SetExplicitExtraLanguage(code_opt) => {
                    snap.settings.selected_extra_language = code_opt;
                    if snap.settings.selected_extra_language.is_some() {
                        snap.settings.language = LanguageMode::Auto;
                    }
                    let _ = save_json_pretty(&paths.config_file, &snap.settings);
                    effects.extend(
                        machine.step(MachineInput::UpdateSettings(snap.settings.clone()), &snap.dictionary),
                    );
                    snapshot_dirty = true;
                }
                AppCommand::ToggleDictationFromUi => {
                    let now_ms = elapsed_ms(epoch);
                    if machine.is_listening() {
                        effects.extend(
                            machine.step(MachineInput::StopFromUi { now_ms }, &snap.dictionary),
                        );
                    } else {
                        if let Some(cap) = mic_test_capture.take() {
                            cap.stop();
                            meter_pump.set_test_active(false);
                            snap.mic_test_active = false;
                            snapshot_dirty = true;
                        }
                        effects.extend(
                            machine.step(MachineInput::StartFromUi { now_ms }, &snap.dictionary),
                        );
                    }
                }
                AppCommand::CancelDictation => {
                    let now_ms = elapsed_ms(epoch);
                    effects.extend(machine.step(MachineInput::CancelKey { now_ms }, &snap.dictionary));
                }
                AppCommand::StopDictation => {
                    let now_ms = elapsed_ms(epoch);
                    if machine.is_listening() {
                        effects.extend(
                            machine.step(MachineInput::StopFromUi { now_ms }, &snap.dictionary),
                        );
                    }
                }
                AppCommand::UpdateSettings(mut next) => {
                    let prev_autostart = snap.settings.launch_at_login;
                    let prev_low_ram = snap.settings.low_ram_mode;
                    let prev_idle_unload = snap.settings.idle_unload_secs;
                    let prev_hud_pos = snap.settings.hud_position;
                    let prev_gpu_pref = snap.settings.gpu_preference;
                    let prev_auto_check = snap.settings.auto_check_updates;

                    next.sanitize();

                    if next.launch_at_login != prev_autostart {
                        let _ = win32_tx.send(Win32Job::SetAutostart(next.launch_at_login));
                    }
                    if next.auto_check_updates != prev_auto_check {
                        updater.set_auto_check_enabled(next.auto_check_updates);
                        snap.update = updater.state().clone();
                    }
                    if next.gpu_preference != prev_gpu_pref {
                        apply_gpu_preference(next.gpu_preference);
                    }
                    if next.hud_position != prev_hud_pos {
                        apply_hud_edge(&hud_sink, next.hud_position);
                    }
                    let show_live = next.show_live_preview_in_hud;
                    if let HudSink::RuneOverlay(hud_handle) = &hud_sink {
                        hud_handle.update(move |hud, _| hud.show_live_preview = show_live);
                    }
                    if (next.low_ram_mode != prev_low_ram
                        || next.idle_unload_secs != prev_idle_unload)
                        && let Some(engine) = &asr
                    {
                        engine.send(AsrCommand::UpdateConfig {
                            low_ram_mode: next.low_ram_mode,
                            idle_unload_secs: next.idle_unload_secs,
                        });
                    }

                    snap.settings = next.clone();
                    let _ = save_json_pretty(&paths.config_file, &snap.settings);
                    effects.extend(machine.step(MachineInput::UpdateSettings(next), &snap.dictionary));
                    sync_tray(&tray_slot, snap.settings.language, machine.is_listening());
                    snapshot_dirty = true;
                }
                AppCommand::AddDictionaryEntry {
                    spoken,
                    replacement,
                } => {
                    if !spoken.trim().is_empty() && !replacement.trim().is_empty() {
                        snap.dictionary.add_entry(spoken, replacement, false);
                        let _ = save_json_pretty(&paths.dictionary_file, &snap.dictionary);
                        snapshot_dirty = true;
                    }
                }
                AppCommand::ToggleDictionaryEntry(id) => {
                    if snap.dictionary.toggle_entry(id) {
                        let _ = save_json_pretty(&paths.dictionary_file, &snap.dictionary);
                        snapshot_dirty = true;
                    }
                }
                AppCommand::RemoveDictionaryEntry(id) => {
                    if snap.dictionary.remove_entry(id) {
                        let _ = save_json_pretty(&paths.dictionary_file, &snap.dictionary);
                        snapshot_dirty = true;
                    }
                }
                AppCommand::AddSnippet { trigger, expansion } => {
                    if !trigger.trim().is_empty() && !expansion.trim().is_empty() {
                        snap.dictionary.add_snippet(trigger, expansion);
                        let _ = save_json_pretty(&paths.dictionary_file, &snap.dictionary);
                        snapshot_dirty = true;
                    }
                }
                AppCommand::ToggleSnippet(id) => {
                    if snap.dictionary.toggle_snippet(id) {
                        let _ = save_json_pretty(&paths.dictionary_file, &snap.dictionary);
                        snapshot_dirty = true;
                    }
                }
                AppCommand::RemoveSnippet(id) => {
                    if snap.dictionary.remove_snippet(id) {
                        let _ = save_json_pretty(&paths.dictionary_file, &snap.dictionary);
                        snapshot_dirty = true;
                    }
                }
                AppCommand::DeleteHistoryEntry(id) => {
                    if snap.history.remove(id) {
                        let _ = save_json_pretty(&paths.history_file, &snap.history);
                        snapshot_dirty = true;
                    }
                }
                AppCommand::ClearHistory => {
                    snap.history.clear();
                    let _ = save_json_pretty(&paths.history_file, &snap.history);
                    snapshot_dirty = true;
                }
                AppCommand::ToggleMicTest => {
                    if let Some(cap) = mic_test_capture.take() {
                        cap.stop();
                        meter_pump.set_test_active(false);
                        bridge.mic_test_level().set(0.0);
                        snap.mic_test_active = false;
                        snapshot_dirty = true;
                    } else if !machine.is_busy() {
                        let (discard_tx, discard_rx) = mpsc::channel();
                        thread::Builder::new()
                            .name("winflow-mictest-drain".to_owned())
                            .spawn(move || while discard_rx.recv().is_ok() {})
                            .ok();
                        match CaptureSession::start(
                            snap.settings.selected_mic_id.as_deref(),
                            discard_tx,
                            Arc::clone(&meter),
                        ) {
                            Ok(cap) => {
                                mic_test_capture = Some(cap);
                                meter_pump.set_test_active(true);
                                snap.mic_test_active = true;
                                snap.last_error = None;
                            }
                            Err(err) => {
                                snap.last_error = Some(err.to_string());
                            }
                        }
                        snapshot_dirty = true;
                    }
                }
                AppCommand::RefreshDevices => {
                    snap.devices = list_capture_devices();
                    snapshot_dirty = true;
                }
                AppCommand::DownloadMissingModels => {
                    if !snap.downloading_models {
                        let cancel = Arc::new(AtomicBool::new(false));
                        download_cancel = Some(Arc::clone(&cancel));
                        snap.downloading_models = true;
                        snap.download_error = None;
                        snap.download_bytes_done = 0;
                        snap.download_bytes_total = REQUIRED_ARTIFACTS.iter().map(|a| a.compressed_bytes).sum();
                        snap.download_speed_bps = 0;
                        snap.download_status = Some("Checking selective TinyASR artifacts...".to_owned());
                        bridge.model_dl_progress().set(0.0);
                        snapshot_dirty = true;
                        let models_dir = paths.models_dir.clone();
                        let tx = orch_tx.clone();
                        let live_prog = bridge.model_dl_progress();
                        let selected = REQUIRED_ARTIFACTS.iter().collect();
                        let _ = thread::Builder::new()
                            .name("winflow-model-dl".to_owned())
                            .spawn(move || {
                                run_selective_download_worker(
                                    &models_dir,
                                    selected,
                                    cancel,
                                    live_prog,
                                    tx,
                                )
                            });
                    }
                }
                AppCommand::DownloadSelectedModels {
                    english,
                    hindi,
                    hinglish,
                } => {
                    if !snap.downloading_models {
                        let selected = artifacts_for_languages(english, hindi, hinglish);
                        let cancel = Arc::new(AtomicBool::new(false));
                        download_cancel = Some(Arc::clone(&cancel));
                        snap.downloading_models = true;
                        snap.download_error = None;
                        snap.download_bytes_done = 0;
                        snap.download_bytes_total = selected
                            .iter()
                            .filter(|a| {
                                !paths
                                    .models_dir
                                    .join(a.unpacked_filename)
                                    .metadata()
                                    .is_ok_and(|m| m.is_file() && m.len() > 0)
                            })
                            .map(|a| a.compressed_bytes)
                            .sum();
                        snap.download_speed_bps = 0;
                        snap.download_status = Some("Starting streaming download...".to_owned());
                        bridge.model_dl_progress().set(0.0);
                        snapshot_dirty = true;
                        let models_dir = paths.models_dir.clone();
                        let tx = orch_tx.clone();
                        let live_prog = bridge.model_dl_progress();
                        let _ = thread::Builder::new()
                            .name("winflow-model-dl".to_owned())
                            .spawn(move || {
                                run_selective_download_worker(
                                    &models_dir,
                                    selected,
                                    cancel,
                                    live_prog,
                                    tx,
                                )
                            });
                    }
                }
                AppCommand::DownloadLanguagePack { code } => {
                    if !snap.downloading_models
                        && let Some(cat) = catalog_language_by_code(&code)
                    {
                        if !snap
                            .settings
                            .enabled_languages
                            .iter()
                            .any(|c| c.eq_ignore_ascii_case(cat.code))
                        {
                            snap.settings.enabled_languages.push(cat.code.to_owned());
                            let _ = save_json_pretty(&paths.config_file, &snap.settings);
                        }
                        let selected = artifacts_for_pack_ids(&[cat.pack_id], true);
                        let cancel = Arc::new(AtomicBool::new(false));
                        download_cancel = Some(Arc::clone(&cancel));
                        snap.downloading_models = true;
                        snap.download_error = None;
                        snap.download_bytes_done = 0;
                        snap.download_bytes_total = selected
                            .iter()
                            .filter(|a| {
                                !paths
                                    .models_dir
                                    .join(a.unpacked_filename)
                                    .metadata()
                                    .is_ok_and(|m| m.is_file() && m.len() > 0)
                            })
                            .map(|a| a.compressed_bytes)
                            .sum();
                        snap.download_speed_bps = 0;
                        snap.download_status =
                            Some(format!("Downloading {} pack...", cat.title));
                        bridge.model_dl_progress().set(0.0);
                        snapshot_dirty = true;
                        let models_dir = paths.models_dir.clone();
                        let tx = orch_tx.clone();
                        let live_prog = bridge.model_dl_progress();
                        let _ = thread::Builder::new()
                            .name("winflow-model-dl".to_owned())
                            .spawn(move || {
                                run_selective_download_worker(
                                    &models_dir,
                                    selected,
                                    cancel,
                                    live_prog,
                                    tx,
                                )
                            });
                    }
                }
                AppCommand::DownloadLanguageCodes { codes } => {
                    if !snap.downloading_models {
                        for code in &codes {
                            if let Some(cat) = catalog_language_by_code(code)
                                && !snap
                                    .settings
                                    .enabled_languages
                                    .iter()
                                    .any(|c| c.eq_ignore_ascii_case(cat.code))
                            {
                                snap.settings.enabled_languages.push(cat.code.to_owned());
                            }
                        }
                        let _ = save_json_pretty(&paths.config_file, &snap.settings);
                        let selected = artifacts_for_language_codes(&codes);
                        let cancel = Arc::new(AtomicBool::new(false));
                        download_cancel = Some(Arc::clone(&cancel));
                        snap.downloading_models = true;
                        snap.download_error = None;
                        snap.download_bytes_done = 0;
                        snap.download_bytes_total = selected
                            .iter()
                            .filter(|a| {
                                !paths
                                    .models_dir
                                    .join(a.unpacked_filename)
                                    .metadata()
                                    .is_ok_and(|m| m.is_file() && m.len() > 0)
                            })
                            .map(|a| a.compressed_bytes)
                            .sum();
                        snap.download_speed_bps = 0;
                        snap.download_status = Some("Starting language pack download...".to_owned());
                        bridge.model_dl_progress().set(0.0);
                        snapshot_dirty = true;
                        let models_dir = paths.models_dir.clone();
                        let tx = orch_tx.clone();
                        let live_prog = bridge.model_dl_progress();
                        let _ = thread::Builder::new()
                            .name("winflow-model-dl".to_owned())
                            .spawn(move || {
                                run_selective_download_worker(
                                    &models_dir,
                                    selected,
                                    cancel,
                                    live_prog,
                                    tx,
                                )
                            });
                    }
                }
                AppCommand::UninstallPack { pack_id } => {
                    if !machine.is_busy()
                        && !snap.downloading_models
                        && let Some(art) = pack_by_id(&pack_id)
                    {
                        if let Some(engine) = &asr {
                            engine.send(AsrCommand::UnloadModels);
                        }
                        let file_path = paths.models_dir.join(art.unpacked_filename);
                        let _ = std::fs::remove_file(file_path);

                        snap.settings.enabled_languages.retain(|c| {
                            catalog_language_by_code(c).is_some_and(|cat| cat.pack_id != art.id)
                        });
                        if snap.settings.enabled_languages.is_empty() {
                            snap.settings.enabled_languages = default_enabled_languages();
                        }
                        if let Some(extra) = snap.settings.selected_extra_language.as_deref()
                            && catalog_language_by_code(extra).is_some_and(|cat| cat.pack_id == art.id)
                        {
                            snap.settings.selected_extra_language = None;
                        }
                        let _ = save_json_pretty(&paths.config_file, &snap.settings);
                        snap.model_statuses = collect_model_statuses(&paths.models_dir);
                        if let Some(engine) = &asr {
                            engine.send(AsrCommand::PrepareModels {
                                models_dir: paths.models_dir.clone(),
                                low_ram_mode: snap.settings.low_ram_mode,
                                idle_unload_secs: snap.settings.idle_unload_secs,
                            });
                        }
                        snapshot_dirty = true;
                    }
                }
                AppCommand::UpgradeEnglishModel => {
                    if !snap.downloading_models && !machine.is_busy() {
                        let entries: Vec<ManifestModelEntry> = catalog_manifest_entries()
                            .into_iter()
                            .filter(|e| e.id == "asr-en")
                            .collect();
                        if !entries.is_empty() {
                            if let Some(engine) = &asr {
                                engine.send(AsrCommand::UnloadModels);
                            }
                            let cancel = Arc::new(AtomicBool::new(false));
                            download_cancel = Some(Arc::clone(&cancel));
                            snap.downloading_models = true;
                            snap.download_error = None;
                            snap.download_bytes_done = 0;
                            snap.download_bytes_total =
                                entries.iter().map(|e| e.compressed_bytes).sum();
                            snap.download_speed_bps = 0;
                            snap.download_status =
                                Some("Upgrading English acoustic model (en.tzf)...".to_owned());
                            snap.models_update.phase = ModelsUpdatePhase::Applying;
                            bridge.model_dl_progress().set(0.0);
                            snapshot_dirty = true;
                            let models_dir = paths.models_dir.clone();
                            let tx = orch_tx.clone();
                            let live_prog = bridge.model_dl_progress();
                            let seq = snap.models_update.manifest_sequence;
                            let enabled = snap.settings.enabled_languages.clone();
                            let extra = snap.settings.selected_extra_language.clone();
                            let _ = thread::Builder::new()
                                .name("winflow-model-upgrade".to_owned())
                                .spawn(move || {
                                    run_manifest_update_worker(
                                        &models_dir,
                                        entries,
                                        seq,
                                        enabled,
                                        extra,
                                        cancel,
                                        live_prog,
                                        tx,
                                    )
                                });
                        }
                    }
                }
                AppCommand::CheckForModelUpdates => {
                    snap.models_update.phase = ModelsUpdatePhase::Checking;
                    snapshot_dirty = true;
                    check_models_manifest_async(paths.models_dir.clone(), true, orch_tx.clone());
                }
                AppCommand::ApplyModelUpdates => {
                    if !snap.downloading_models && !machine.is_busy() {
                        let entries = if !snap.models_update.pending_entries.is_empty() {
                            snap.models_update.pending_entries.clone()
                        } else if snap.legacy_en_migration_available {
                            catalog_manifest_entries()
                                .into_iter()
                                .filter(|e| e.id == "asr-en")
                                .collect()
                        } else {
                            Vec::new()
                        };
                        if !entries.is_empty() {
                            if let Some(engine) = &asr {
                                engine.send(AsrCommand::UnloadModels);
                            }
                            let cancel = Arc::new(AtomicBool::new(false));
                            download_cancel = Some(Arc::clone(&cancel));
                            snap.downloading_models = true;
                            snap.download_error = None;
                            snap.download_bytes_done = 0;
                            snap.download_bytes_total =
                                entries.iter().map(|e| e.compressed_bytes).sum();
                            snap.download_speed_bps = 0;
                            snap.download_status =
                                Some("Applying signed speech model updates...".to_owned());
                            snap.models_update.phase = ModelsUpdatePhase::Applying;
                            bridge.model_dl_progress().set(0.0);
                            snapshot_dirty = true;
                            let models_dir = paths.models_dir.clone();
                            let tx = orch_tx.clone();
                            let live_prog = bridge.model_dl_progress();
                            let seq = snap.models_update.manifest_sequence;
                            let enabled = snap.settings.enabled_languages.clone();
                            let extra = snap.settings.selected_extra_language.clone();
                            let _ = thread::Builder::new()
                                .name("winflow-model-ota".to_owned())
                                .spawn(move || {
                                    run_manifest_update_worker(
                                        &models_dir,
                                        entries,
                                        seq,
                                        enabled,
                                        extra,
                                        cancel,
                                        live_prog,
                                        tx,
                                    )
                                });
                        }
                    }
                }
                AppCommand::CancelModelDownload => {
                    if let Some(flag) = download_cancel.take() {
                        flag.store(true, Ordering::Release);
                    }
                }
                AppCommand::CompleteOnboarding { language } => {
                    if let Some(cap) = mic_test_capture.take() {
                        cap.stop();
                        meter_pump.set_test_active(false);
                        bridge.mic_test_level().set(0.0);
                        snap.mic_test_active = false;
                    }
                    snap.settings.onboarding_completed = true;
                    snap.settings.language = language;
                    snap.settings.sanitize();
                    let _ = save_json_pretty(&paths.config_file, &snap.settings);
                    effects.extend(
                        machine.step(MachineInput::UpdateSettings(snap.settings.clone()), &snap.dictionary),
                    );
                    sync_tray(&tray_slot, snap.settings.language, machine.is_listening());
                    snapshot_dirty = true;
                }
                AppCommand::SimulateCapsTest => {
                    snap.caps_test_detected = true;
                    snapshot_dirty = true;
                }
                AppCommand::CheckForUpdates => {
                    if updater.check_now() {
                        snap.update = updater.state().clone();
                        bridge.update_progress().set(snap.update.progress_ratio());
                        snapshot_dirty = true;
                    }
                }
                AppCommand::InstallUpdate => {
                    if machine.is_busy() || snap.downloading_models {
                        snap.last_error = Some(
                            "Finish active dictation or model download before restarting to update."
                                .to_owned(),
                        );
                        snapshot_dirty = true;
                    } else if updater.install_now() {
                        snap.update = updater.state().clone();
                        bridge.update_progress().set(snap.update.progress_ratio());
                        snapshot_dirty = true;
                    }
                }
                AppCommand::OpenReleaseUrl(url) => {
                    if let Err(err) = open_release_url_in_browser(&url) {
                        snap.last_error = Some(err);
                        snapshot_dirty = true;
                    }
                }
            },

            #[cfg(target_os = "windows")]
            OrchestratorEvent::Hook(hook_ev) => {
                let now_ms = elapsed_ms(epoch);
                match hook_ev {
                    HookEvent::CapsDown { timestamp_ms } => {
                        if !snap.settings.onboarding_completed {
                            snap.caps_test_detected = true;
                            snapshot_dirty = true;
                            // Wait during onboarding if models are missing so pressing CapsLock tests
                            // the hook cleanly without flashing a dictation error toast.
                            if !core_and_any_pack_present(&paths.models_dir) {
                                push_ui_snapshot(&ui_sink, &snap);
                                continue;
                            }
                        }
                        if let Some(cap) = mic_test_capture.take() {
                            cap.stop();
                            meter_pump.set_test_active(false);
                            snap.mic_test_active = false;
                            snapshot_dirty = true;
                        }
                        if !machine.is_listening() {
                            caps_down_anchor = Some((timestamp_ms as u32, now_ms));
                        }
                        effects.extend(
                            machine.step(MachineInput::CapsDown { now_ms }, &snap.dictionary),
                        );
                    }
                    HookEvent::CapsUp { timestamp_ms } => {
                        let up_now_ms =
                            resolve_caps_up_machine_ms(caps_down_anchor.take(), timestamp_ms, now_ms);
                        effects.extend(
                            machine.step(
                                MachineInput::CapsUp { now_ms: up_now_ms },
                                &snap.dictionary,
                            ),
                        );
                    }
                    HookEvent::CancelEsc { .. } => {
                        caps_down_anchor = None;
                        effects.extend(
                            machine.step(MachineInput::CancelKey { now_ms }, &snap.dictionary),
                        );
                    }
                }
            }

            #[cfg(target_os = "windows")]
            OrchestratorEvent::ChildUiDisconnected => {
                if let Some(cap) = mic_test_capture.take() {
                    cap.stop();
                    meter_pump.set_test_active(false);
                    bridge.mic_test_level().set(0.0);
                    snap.mic_test_active = false;
                    snapshot_dirty = true;
                }
            }

            OrchestratorEvent::AudioCaptureReady { gen_id, result } => {
                if gen_id != audio_open_gen.load(Ordering::Acquire) || !machine.is_listening() {
                    if let Ok((cap, _)) = result {
                        cap.stop();
                    }
                    continue;
                }
                match result {
                    Ok((cap, chunk_rx)) => {
                        let pump_flag = Arc::new(AtomicBool::new(true));
                        audio_pump_running = Arc::clone(&pump_flag);
                        let sid_ref = Arc::clone(&active_asr_session_id);
                        spawn_audio_chunk_pump(chunk_rx, pump_flag, sid_ref, asr.as_ref());
                        audio_capture = Some(cap);
                        meter_pump.set_dictation_active(true);
                    }
                    Err(msg) => {
                        meter_pump.set_dictation_active(false);
                        snap.last_error = Some(msg.clone());
                        snapshot_dirty = true;
                        effects.extend(machine.step(
                            MachineInput::AsrFailed {
                                message: msg,
                                now_ms: elapsed_ms(epoch),
                            },
                            &snap.dictionary,
                        ));
                    }
                }
            }

            OrchestratorEvent::Asr(asr_ev) => match asr_ev {
                AsrWorkerEvent::ModelsState(state) => {
                    snap.models_state = state;
                    snap.model_statuses = collect_model_statuses(&paths.models_dir);
                    snapshot_dirty = true;
                }
                AsrWorkerEvent::ModelsEvicted => {
                    #[cfg(target_os = "windows")]
                    let _ = winflow_win32::memory::trim_working_set();
                }
                AsrWorkerEvent::Partial { session_id, text } => {
                    if session_id.get() == active_asr_session_id.load(Ordering::Acquire) {
                        effects.extend(
                            machine.step(MachineInput::AsrPartial { text }, &snap.dictionary),
                        );
                    }
                }
                AsrWorkerEvent::Finished {
                    session_id,
                    raw_text,
                    formatted_text,
                    detected_lang_code,
                    resolved_language,
                    duration_ms,
                } => {
                    if session_id.get() == active_asr_session_id.load(Ordering::Acquire) {
                        active_asr_session_id.store(0, Ordering::Release);
                        let now_ms = elapsed_ms(epoch);
                        let final_raw = if formatted_text.is_empty() {
                            raw_text
                        } else {
                            formatted_text
                        };
                        effects.extend(machine.step(
                            MachineInput::AsrFinished {
                                raw_text: final_raw,
                                detected_lang_code,
                                resolved_language,
                                duration_ms,
                                created_at_unix_ms: UnixMs::new(unix_now_ms()),
                                now_ms,
                            },
                            &snap.dictionary,
                        ));
                    }
                }
                AsrWorkerEvent::Failed {
                    session_id,
                    message,
                } => {
                    if session_id.is_zero()
                        || session_id.get() == active_asr_session_id.load(Ordering::Acquire)
                    {
                        active_asr_session_id.store(0, Ordering::Release);
                        snap.last_error = Some(message.clone());
                        snapshot_dirty = true;
                        effects.extend(machine.step(
                            MachineInput::AsrFailed {
                                message,
                                now_ms: elapsed_ms(epoch),
                            },
                            &snap.dictionary,
                        ));
                    }
                }
            },

            OrchestratorEvent::FocusReady(target) => {
                effects.extend(machine.step(MachineInput::FocusProbeReady(target), &snap.dictionary));
            }

            OrchestratorEvent::DeliveryFallback(reason) => {
                if !machine.is_busy() {
                    let pres = HudPresentation::Toast {
                        kind: ToastKind::CopiedToClipboard,
                        title: "Copied to clipboard".to_owned(),
                        detail: reason,
                    };
                    prev_hud_visible = update_hud(&hud_sink, &bridge, pres, prev_hud_visible);
                    timer.schedule(elapsed_ms(epoch).saturating_add(snap.settings.toast_duration_ms));
                }
            }

            OrchestratorEvent::DeliveryFailed(err) => {
                snap.last_error = Some(err);
                snapshot_dirty = true;
            }

            OrchestratorEvent::TimerWake => {
                effects.extend(
                    machine.step(
                        MachineInput::Tick {
                            now_ms: elapsed_ms(epoch),
                        },
                        &snap.dictionary,
                    ),
                );
            }

            OrchestratorEvent::UpdaterWake | OrchestratorEvent::UpdaterProgressTick => {
                if updater.poll() {
                    snap.update = updater.state().clone();
                    let frac = snap.update.progress_ratio();
                    bridge.update_progress().set(frac);
                    #[cfg(target_os = "windows")]
                    if let UiSink::Ipc(host) = &ui_sink {
                        host.push_telemetry(None, None, Some(frac));
                    }
                    snapshot_dirty = true;
                }
                update_ticker.set_active(updater.is_downloading());
            }

            OrchestratorEvent::DownloadProgress {
                status,
                bytes_done,
                total_bytes,
                speed_bps,
                model_statuses,
                file_phases,
            } => {
                snap.download_status = Some(status);
                snap.download_bytes_done = bytes_done;
                snap.download_bytes_total = total_bytes;
                snap.download_speed_bps = speed_bps;
                snap.model_statuses = model_statuses;
                snap.download_file_phases = file_phases;
                #[cfg(target_os = "windows")]
                if let UiSink::Ipc(host) = &ui_sink {
                    let dl_frac = if total_bytes == 0 {
                        1.0
                    } else {
                        (bytes_done as f32 / total_bytes as f32).clamp(0.0, 1.0)
                    };
                    host.push_telemetry(None, Some(dl_frac), None);
                }
                snapshot_dirty = true;
            }

            OrchestratorEvent::DownloadFinished {
                ok,
                cancelled,
                error,
                message,
                model_statuses,
                file_phases,
            } => {
                download_cancel = None;
                snap.downloading_models = false;
                snap.download_speed_bps = 0;
                snap.download_error = if cancelled { None } else { error };
                snap.download_status = Some(message);
                snap.model_statuses = model_statuses;
                snap.download_file_phases = file_phases;
                snap.legacy_en_migration_available = has_legacy_en_only(&paths.models_dir);
                if ok {
                    snap.download_bytes_done = snap.download_bytes_total;
                    snap.models_update.pending_entries.clear();
                    snap.models_update.phase = if snap.models_update.incompatible_count > 0 {
                        ModelsUpdatePhase::AppUpgradeRequired {
                            incompatible_count: snap.models_update.incompatible_count,
                        }
                    } else if snap.legacy_en_migration_available {
                        ModelsUpdateUiState::initial(&paths.models_dir).phase
                    } else {
                        ModelsUpdatePhase::UpToDate
                    };
                    if let Some(engine) = &asr {
                        engine.send(AsrCommand::PrepareModels {
                            models_dir: paths.models_dir.clone(),
                            low_ram_mode: snap.settings.low_ram_mode,
                            idle_unload_secs: snap.settings.idle_unload_secs,
                        });
                    }
                } else {
                    snap.models_update.phase = ModelsUpdateUiState::initial(&paths.models_dir).phase;
                }
                snapshot_dirty = true;
            }

            OrchestratorEvent::ModelsManifestChecked { manual, outcome } => {
                snap.legacy_en_migration_available = has_legacy_en_only(&paths.models_dir);
                match outcome {
                    Ok(None) => {
                        snap.models_update = ModelsUpdateUiState::initial(&paths.models_dir);
                        if matches!(snap.models_update.phase, ModelsUpdatePhase::Idle) {
                            snap.models_update.phase = ModelsUpdatePhase::UpToDate;
                        }
                    }
                    Ok(Some(plan)) => {
                        snap.models_update.manifest_sequence = plan.manifest_sequence;
                        snap.models_update.incompatible_count =
                            plan.incompatible_app_required.len();
                        if !plan.compatible_updates.is_empty() {
                            let entries: Vec<ManifestModelEntry> = plan
                                .compatible_updates
                                .into_iter()
                                .map(|u| u.entry)
                                .collect();
                            let count = entries.len();
                            let total_bytes: u64 =
                                entries.iter().map(|e| e.compressed_bytes).sum();
                            let notes = entries
                                .iter()
                                .find(|e| !e.notes.trim().is_empty())
                                .map(|e| e.notes.clone())
                                .unwrap_or_else(|| {
                                    "Updated TinyASR weights ready to install.".to_owned()
                                });
                            snap.models_update.pending_entries = entries;
                            snap.models_update.phase = ModelsUpdatePhase::Available {
                                count,
                                total_bytes,
                                upstream_commit: plan.upstream_commit,
                                notes,
                            };
                        } else if !plan.incompatible_app_required.is_empty() {
                            snap.models_update.pending_entries.clear();
                            snap.models_update.phase = ModelsUpdatePhase::AppUpgradeRequired {
                                incompatible_count: plan.incompatible_app_required.len(),
                            };
                        } else {
                            snap.models_update.pending_entries.clear();
                            snap.models_update.phase = ModelsUpdatePhase::UpToDate;
                        }
                    }
                    Err(err) => {
                        if manual {
                            snap.models_update.phase = ModelsUpdatePhase::Error { message: err };
                        } else {
                            snap.models_update.phase =
                                ModelsUpdateUiState::initial(&paths.models_dir).phase;
                        }
                    }
                }
                snapshot_dirty = true;
            }
        }

        // Execute ordered effects emitted by the state machine.
        // Note: StartAsrSession must precede audio pump publishing chunks to keep FIFO ordering.
        for effect in &effects {
            if let MachineEffect::StartAsrSession {
                language,
                hinglish_script,
                auto_lid,
                context_phrases,
            } = effect
            {
                let session_id = next_session_id;
                next_session_id = next_session_id.saturating_add(1);
                if let Some(engine) = &asr {
                    engine.send(AsrCommand::StartSession {
                        session_id: SessionId::new(session_id),
                        language: *language,
                        hinglish_script: *hinglish_script,
                        auto_lid: *auto_lid,
                        context_phrases: context_phrases.clone(),
                        enabled_languages: snap.settings.enabled_languages.clone(),
                        explicit_lang: snap.settings.selected_extra_language.clone(),
                    });
                }
                active_asr_session_id.store(session_id, Ordering::Release);
            }
        }

        for effect in effects {
            match effect {
                MachineEffect::StartAsrSession { .. } => {}
                MachineEffect::StartAudioCapture => {
                    if let Some(cap) = audio_capture.take() {
                        cap.stop();
                    }
                    audio_pump_running.store(false, Ordering::Release);
                    let my_gen = audio_open_gen.fetch_add(1, Ordering::AcqRel) + 1;
                    let open_gen_ref = Arc::clone(&audio_open_gen);
                    let mic_id = snap.settings.selected_mic_id.clone();
                    let meter_ref = Arc::clone(&meter);
                    let tx = orch_tx.clone();
                    let _ = thread::Builder::new()
                        .name("winflow-audio-open".to_owned())
                        .spawn(move || {
                            let (chunk_tx, chunk_rx) = mpsc::channel::<Vec<f32>>();
                            let res = CaptureSession::start(
                                mic_id.as_deref(),
                                chunk_tx,
                                meter_ref,
                            )
                            .map(|cap| (cap, chunk_rx))
                            .map_err(|e| e.to_string());
                            if open_gen_ref.load(Ordering::Acquire) != my_gen {
                                if let Ok((cap, _)) = res {
                                    cap.stop();
                                }
                                return;
                            }
                            let _ = tx.send(OrchestratorEvent::AudioCaptureReady {
                                gen_id: my_gen,
                                result: res,
                            });
                        });
                }
                MachineEffect::StopAudioCapture => {
                    audio_open_gen.fetch_add(1, Ordering::AcqRel);
                    meter_pump.set_dictation_active(false);
                    audio_pump_running.store(false, Ordering::Release);
                    if let Some(cap) = audio_capture.take() {
                        cap.stop();
                    }
                    for live in bridge.bars().iter() {
                        live.set(0.14);
                    }
                }
                MachineEffect::FinishAsrSession => {
                    let sid = active_asr_session_id.load(Ordering::Acquire);
                    if sid != 0
                        && let Some(engine) = &asr
                    {
                        engine.send(AsrCommand::FinishSession {
                            session_id: SessionId::new(sid),
                        });
                    }
                }
                MachineEffect::CancelAsrSession => {
                    audio_open_gen.fetch_add(1, Ordering::AcqRel);
                    let sid = active_asr_session_id.swap(0, Ordering::AcqRel);
                    if sid != 0
                        && let Some(engine) = &asr
                    {
                        engine.send(AsrCommand::CancelSession {
                            session_id: SessionId::new(sid),
                        });
                    }
                }
                MachineEffect::ProbeFocusTarget => {
                    let _ = win32_tx.send(Win32Job::ProbeFocus);
                }
                MachineEffect::DeliverToTarget {
                    text,
                    method,
                    restore_clipboard,
                    ..
                } => {
                    let _ = win32_tx.send(Win32Job::Deliver {
                        text,
                        method,
                        restore_clipboard,
                    });
                }
                MachineEffect::CopyToClipboard { text } => {
                    let _ = win32_tx.send(Win32Job::CopyClipboard(text));
                }
                MachineEffect::RecordTranscript(entry) => {
                    snap.history.push(entry, snap.settings.max_history_entries);
                    let _ = save_json_pretty(&paths.history_file, &snap.history);
                    snapshot_dirty = true;
                }
                MachineEffect::HudChanged(pres) => {
                    prev_hud_visible = update_hud(&hud_sink, &bridge, pres, prev_hud_visible);
                }
                MachineEffect::ScheduleWakeAt(due_ms) => {
                    timer.schedule(due_ms);
                }
            }
        }

        let listening_now = machine.is_listening();
        if listening_now != snap.is_listening {
            snap.is_listening = listening_now;
            snapshot_dirty = true;
            #[cfg(target_os = "windows")]
            if let Some(hook) = &caps_hook {
                hook.set_cancel_on_esc(machine.is_busy());
            }
            sync_tray(&tray_slot, snap.settings.language, listening_now);
        }

        if snapshot_dirty {
            push_ui_snapshot(&ui_sink, &snap);
        }

        if let Some(attempt) = updater.pending_quit_consent() {
            if machine.is_busy() || snap.downloading_models {
                updater.defer_quit(attempt);
                snap.update = updater.state().clone();
                push_ui_snapshot(&ui_sink, &snap);
            } else {
                // Flush persistent JSON state and stop active hooks/audio/tray cleanly before
                // handing off to `--apply-update --relaunch`.
                let _ = save_json_pretty(&paths.config_file, &snap.settings);
                let _ = save_json_pretty(&paths.history_file, &snap.history);
                let _ = save_json_pretty(&paths.dictionary_file, &snap.dictionary);
                update_ticker.set_active(false);
                meter_pump.set_dictation_active(false);
                meter_pump.set_test_active(false);
                audio_open_gen.fetch_add(1, Ordering::AcqRel);
                audio_pump_running.store(false, Ordering::Release);
                if let Some(cap) = audio_capture.take() {
                    cap.stop();
                }
                if let Some(cap) = mic_test_capture.take() {
                    cap.stop();
                }
                #[cfg(target_os = "windows")]
                if let Some(hook) = caps_hook.take() {
                    hook.stop();
                }
                updater.approve_quit(attempt);
                let _ = updater.poll();
                snap.update = updater.state().clone();
                push_ui_snapshot(&ui_sink, &snap);
            }
        }

        if updater.take_handoff_quit() {
            drop(lock_unpoisoned(&tray_slot).take());
            match &ui_sink {
                #[cfg(target_os = "windows")]
                UiSink::Ipc(host) => host.shutdown(),
                UiSink::RuneApp(app_handle) => app_handle.quit(),
            }
            break;
        }
    }

    // Orderly teardown on quit.
    #[cfg(target_os = "windows")]
    if let UiSink::Ipc(host) = &ui_sink {
        host.shutdown();
    }
    update_ticker.shutdown();
    updater.shutdown();
    meter_pump.shutdown();
    timer.shutdown();
    audio_open_gen.fetch_add(1, Ordering::AcqRel);
    audio_pump_running.store(false, Ordering::Release);
    if let Some(cap) = audio_capture.take() {
        cap.stop();
    }
    if let Some(cap) = mic_test_capture.take() {
        cap.stop();
    }
    #[cfg(target_os = "windows")]
    if let Some(hook) = caps_hook.take() {
        hook.stop();
    }
    drop(win32_tx);
    if let Some(handle) = win32_worker {
        let _ = handle.join();
    }
    if let Some(engine) = asr {
        engine.shutdown();
    }
}

fn spawn_audio_chunk_pump(
    chunk_rx: Receiver<Vec<f32>>,
    running: Arc<AtomicBool>,
    session_id_ref: Arc<AtomicU64>,
    asr: Option<&AsrEngine>,
) {
    let Some(engine) = asr else {
        return;
    };
    let asr_cmd_tx = engine.cmd_sender();
    let _ = thread::Builder::new()
        .name("winflow-audio-pump".to_owned())
        .spawn(move || {
            while running.load(Ordering::Acquire) {
                let Ok(samples_16k) = chunk_rx.recv() else {
                    break;
                };
                if !running.load(Ordering::Acquire) {
                    break;
                }
                let sid = session_id_ref.load(Ordering::Acquire);
                if sid != 0
                    && asr_cmd_tx
                        .send(AsrCommand::PushAudio {
                            session_id: SessionId::new(sid),
                            samples_16k,
                        })
                        .is_err()
                {
                    break;
                }
            }
        });
}

fn run_win32_worker(rx: Receiver<Win32Job>, orch_tx: Sender<OrchestratorEvent>) {
    #[cfg(target_os = "windows")]
    let mut last_probed_window: Option<TargetWindowToken> = None;

    while let Ok(job) = rx.recv() {
        match job {
            Win32Job::ProbeFocus => {
                #[cfg(target_os = "windows")]
                let target = {
                    let probed = winflow_win32::focus::probe_foreground_guarded();
                    last_probed_window = probed.token;
                    probed.target
                };
                #[cfg(not(target_os = "windows"))]
                let target = FocusTarget::NonEditable {
                    reason: "Unsupported OS".to_owned(),
                };
                let _ = orch_tx.send(OrchestratorEvent::FocusReady(target));
            }
            Win32Job::Deliver {
                text,
                method,
                restore_clipboard,
            } => {
                #[cfg(target_os = "windows")]
                match winflow_win32::inject::deliver_text_verified(
                    &text,
                    method,
                    restore_clipboard,
                    last_probed_window.take(),
                ) {
                    Ok(DeliveryStatus::Injected) => {}
                    Ok(DeliveryStatus::CopiedFallback { reason }) => {
                        let _ = orch_tx.send(OrchestratorEvent::DeliveryFallback(reason));
                    }
                    Err(err) => {
                        let _ = orch_tx.send(OrchestratorEvent::DeliveryFailed(err));
                    }
                }
                #[cfg(not(target_os = "windows"))]
                let _ = (text, method, restore_clipboard);
            }
            Win32Job::CopyClipboard(text) => {
                #[cfg(target_os = "windows")]
                if let Err(err) = winflow_win32::inject::write_clipboard_text(&text) {
                    let _ = orch_tx.send(OrchestratorEvent::DeliveryFailed(err));
                }
                #[cfg(not(target_os = "windows"))]
                let _ = text;
            }
            Win32Job::SetAutostart(enabled) => {
                #[cfg(target_os = "windows")]
                if let Err(err) = winflow_win32::autostart::set_launch_at_login(enabled) {
                    let _ = orch_tx.send(OrchestratorEvent::DeliveryFailed(err));
                }
                #[cfg(not(target_os = "windows"))]
                let _ = enabled;
            }
        }
    }
}

pub(crate) fn collect_model_statuses(models_dir: &Path) -> Vec<ModelFileStatus> {
    let mut out: Vec<ModelFileStatus> = REQUIRED_ARTIFACTS
        .iter()
        .map(|item| {
            let size_bytes = models_dir
                .join(item.unpacked_filename)
                .metadata()
                .map(|m| m.len())
                .unwrap_or(0);
            ModelFileStatus {
                id: item.id.to_owned(),
                unpacked_filename: item.unpacked_filename.to_owned(),
                compressed_bytes: item.compressed_bytes,
                present: size_bytes > 0,
                size_bytes,
            }
        })
        .collect();

    for pack in ALL_PACK_ARTIFACTS {
        if out.iter().any(|existing| existing.id == pack.id) {
            continue;
        }
        let size_bytes = models_dir
            .join(pack.unpacked_filename)
            .metadata()
            .map(|m| m.len())
            .unwrap_or(0);
        if size_bytes > 0 {
            out.push(ModelFileStatus {
                id: pack.id.to_owned(),
                unpacked_filename: pack.unpacked_filename.to_owned(),
                compressed_bytes: pack.compressed_bytes,
                present: true,
                size_bytes,
            });
        }
    }
    out
}

fn update_hud(
    hud_sink: &HudSink,
    bridge: &AppBridge,
    pres: HudPresentation,
    was_visible: bool,
) -> bool {
    let caption = match &pres {
        HudPresentation::Listening { partial_text, .. } => partial_text.clone(),
        HudPresentation::Processing { latest_partial, .. } => latest_partial.clone(),
        HudPresentation::Toast { title, .. } => title.clone(),
        HudPresentation::Hidden => String::new(),
    };
    bridge.hud_caption().set(caption);

    let should_show = !matches!(pres, HudPresentation::Hidden);
    match hud_sink {
        #[cfg(target_os = "windows")]
        HudSink::Win32(win32_hud) => {
            win32_hud.set_presentation(pres);
        }
        HudSink::RuneOverlay(hud_handle) => {
            hud_handle.update_urgent(move |hud, _| {
                hud.presentation = pres;
            });

            if should_show && !was_visible {
                hud_handle.show();
            } else if !should_show && was_visible {
                hud_handle.fade_out(Duration::from_millis(160));
            }
        }
    }
    should_show
}

fn apply_hud_edge(hud_sink: &HudSink, pos: HudPosition) {
    match hud_sink {
        #[cfg(target_os = "windows")]
        HudSink::Win32(win32_hud) => {
            win32_hud.set_edge(pos);
        }
        HudSink::RuneOverlay(hud_handle) => {
            let edge = match pos {
                HudPosition::BottomCenter => ScreenEdge::Bottom,
                HudPosition::TopCenter => ScreenEdge::Top,
            };
            hud_handle.set_edge(edge);
        }
    }
}

fn sync_tray(tray_slot: &Arc<Mutex<Option<Tray>>>, language: LanguageMode, listening: bool) {
    let guard = lock_unpoisoned(tray_slot);
    if let Some(tray) = guard.as_ref() {
        let _ = tray.set_icon(tray_icon(listening));
        tray.set_tooltip(tray_tooltip(language, listening));
        tray.set_menu(tray_menu(language, listening));
    }
}

fn push_ui_snapshot(ui_sink: &UiSink, snap: &UiSnapshot) {
    match ui_sink {
        #[cfg(target_os = "windows")]
        UiSink::Ipc(host) => host.push_snapshot(snap),
        UiSink::RuneApp(app_handle) => {
            let next = snap.clone();
            app_handle.update(move |ui, tx| {
                ui.apply_snapshot(next, tx);
            });
        }
    }
}

fn elapsed_ms(epoch: Instant) -> u64 {
    u64::try_from(epoch.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn resolve_caps_up_machine_ms(
    anchor: Option<(u32, u64)>,
    up_kb_ms: u64,
    fallback_now_ms: u64,
) -> u64 {
    match anchor {
        Some((down_kb_ms, down_machine_ms)) => {
            let held_ms = u64::from((up_kb_ms as u32).wrapping_sub(down_kb_ms));
            down_machine_ms.saturating_add(held_ms)
        }
        None => fallback_now_ms,
    }
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_up_uses_hardware_press_delta_even_if_orchestrator_was_delayed() {
        // Key down occurred at machine t=1000 ms (kb.time=50_000), key up occurred 85 ms later
        // (kb.time=50_085), while the orchestrator finished blocking work at t=1450 ms.
        let resolved = resolve_caps_up_machine_ms(Some((50_000, 1_000)), 50_085, 1_450);
        assert_eq!(resolved, 1_085);
    }

    #[test]
    fn caps_up_handles_32bit_tick_wraparound_and_missing_anchor() {
        let wrapped = resolve_caps_up_machine_ms(Some((u32::MAX - 20, 2_000)), 69, 2_900);
        assert_eq!(wrapped, 2_090);
        assert_eq!(resolve_caps_up_machine_ms(None, 123, 5_000), 5_000);
    }
}
