//! Background runtime orchestrator bridging Win32 hooks, WASAPI audio capture,
//! TinyASR inference, persistent JSON stores, the Rune dashboard, HUD overlay, and tray.

use std::fs::{self, File};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rune::{AppHandle, Live, LiveText, OverlayHandle, ScreenEdge, Tray};
use winflow_asr::catalog::{
    ModelArtifact, REQUIRED_ARTIFACTS, all_unpacked_present, gunzip_file, missing_artifacts,
    sha256_hex,
};
use winflow_asr::{AsrCommand, AsrEngine, AsrWorkerEvent, ModelsLoadState};
use winflow_audio::{AudioDeviceInfo, AudioMeter, BAND_COUNT, CaptureSession, list_capture_devices};
use winflow_core::{
    AppPaths, AppSettings, DictationMachine, DictionaryStore, FocusTarget, HistoryStore,
    HudPosition, HudPresentation, InjectionMethod, LanguageMode, MachineEffect, MachineInput,
    load_json_or_default, save_json_pretty,
};

#[cfg(target_os = "windows")]
use winflow_win32::caps_hook::{CapsHook, HookEvent};

use crate::gpu::{GpuDeviceSummary, apply_gpu_preference, collect_hardware_gpus};
use crate::tray::{tray_icon, tray_menu, tray_tooltip};
use crate::ui::dashboard::DashboardState;
use crate::ui::hud::HudState;
use crate::updater::{UpdateUiState, UpdaterHost, open_release_url_in_browser};

/// Integrity snapshot for one selective model artifact on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModelFileStatus {
    pub id: &'static str,
    pub unpacked_filename: &'static str,
    pub compressed_bytes: u64,
    pub present: bool,
    pub size_bytes: u64,
}

/// Complete read-only state pushed from [`Orchestrator`] to [`DashboardState`].
#[derive(Clone, Debug)]
pub(crate) struct UiSnapshot {
    pub models_dir: String,
    pub settings: AppSettings,
    pub detected_gpus: Vec<GpuDeviceSummary>,
    pub history: HistoryStore,
    pub dictionary: DictionaryStore,
    pub devices: Vec<AudioDeviceInfo>,
    pub models_state: ModelsLoadState,
    pub model_statuses: Vec<ModelFileStatus>,
    pub downloading_models: bool,
    pub download_status: Option<String>,
    pub mic_test_active: bool,
    pub caps_hook_error: Option<String>,
    pub is_listening: bool,
    pub last_error: Option<String>,
    pub update: UpdateUiState,
}

impl UiSnapshot {
    pub(crate) fn for_headless(settings: AppSettings) -> Self {
        let model_statuses = REQUIRED_ARTIFACTS
            .iter()
            .map(|a| ModelFileStatus {
                id: a.id,
                unpacked_filename: a.unpacked_filename,
                compressed_bytes: a.compressed_bytes,
                present: true,
                size_bytes: a.compressed_bytes,
            })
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
            downloading_models: false,
            download_status: None,
            mic_test_active: false,
            caps_hook_error: None,
            is_listening: false,
            last_error: None,
            update: UpdateUiState::for_headless(),
        }
    }
}

/// Commands dispatched asynchronously from Rune UI views or Tray events.
#[derive(Clone, Debug)]
pub(crate) enum AppCommand {
    OpenDashboard,
    SetLanguage(LanguageMode),
    CycleLanguage,
    ToggleDictationFromUi,
    UpdateSettings(AppSettings),
    AddDictionaryEntry { spoken: String, replacement: String },
    ToggleDictionaryEntry(u64),
    RemoveDictionaryEntry(u64),
    AddSnippet { trigger: String, expansion: String },
    ToggleSnippet(u64),
    RemoveSnippet(u64),
    DeleteHistoryEntry(u64),
    ClearHistory,
    ToggleMicTest,
    RefreshDevices,
    DownloadMissingModels,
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
}

/// Preloads initial persisted state fast on disk before creating the main app window.
pub(crate) fn load_initial_snapshot() -> UiSnapshot {
    let paths = AppPaths::resolve_default();
    let _ = paths.ensure_dirs();
    let mut settings: AppSettings = load_json_or_default(&paths.config_file).unwrap_or_default();
    if settings.upgrade_legacy() {
        let _ = save_json_pretty(&paths.config_file, &settings);
    }
    let history: HistoryStore = load_json_or_default(&paths.history_file).unwrap_or_default();
    let dictionary: DictionaryStore =
        load_json_or_default(&paths.dictionary_file).unwrap_or_default();
    let devices = list_capture_devices();
    let detected_gpus = collect_hardware_gpus();
    let model_statuses = collect_model_statuses(&paths.models_dir);
    let missing: Vec<&'static str> = missing_artifacts(&paths.models_dir)
        .into_iter()
        .map(|a| a.unpacked_filename)
        .collect();
    let models_state = if missing.is_empty() {
        ModelsLoadState::Loading
    } else {
        ModelsLoadState::Missing {
            missing_files: missing,
        }
    };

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
        downloading_models: false,
        download_status: None,
        mic_test_active: false,
        caps_hook_error: None,
        is_listening: false,
        last_error: None,
        update,
    }
}

enum OrchestratorEvent {
    Command(AppCommand),
    #[cfg(target_os = "windows")]
    Hook(HookEvent),
    Asr(AsrWorkerEvent),
    FocusReady(FocusTarget),
    DeliveryFailed(String),
    TimerWake,
    UpdaterWake,
    UpdaterProgressTick,
    DownloadProgress {
        status: String,
        model_statuses: Vec<ModelFileStatus>,
    },
    DownloadFinished {
        ok: bool,
        message: String,
        model_statuses: Vec<ModelFileStatus>,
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
                let mut guard = lock.lock().expect("timer mutex");
                while !guard.shutdown {
                    let Some(due_ms) = guard.deadline_ms else {
                        guard = cv.wait(guard).expect("timer wait");
                        continue;
                    };
                    let now_ms = elapsed_ms(epoch);
                    if now_ms >= due_ms {
                        guard.deadline_ms = None;
                        drop(guard);
                        let _ = orch_tx.send(OrchestratorEvent::TimerWake);
                        guard = lock.lock().expect("timer mutex");
                    } else {
                        let wait = Duration::from_millis(due_ms - now_ms);
                        let (next_guard, _) = cv.wait_timeout(guard, wait).expect("timer wait_timeout");
                        guard = next_guard;
                    }
                }
            })
            .ok();
        Self { state, worker }
    }

    fn schedule(&self, due_ms: u64) {
        let (lock, cv) = &*self.state;
        let mut guard = lock.lock().expect("timer mutex");
        guard.deadline_ms = Some(due_ms);
        cv.notify_one();
    }

    fn shutdown(&mut self) {
        let (lock, cv) = &*self.state;
        let mut guard = lock.lock().expect("timer mutex");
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
                let mut guard = lock.lock().expect("meter mutex");
                while !guard.shutdown {
                    if !guard.active_dictation && !guard.active_test {
                        guard = cv.wait(guard).expect("meter wait");
                        continue;
                    }
                    let snap = guard.meter.snapshot();
                    let rms = (guard.meter.rms() * 4.5).clamp(0.0, 1.0);
                    let dict_on = guard.active_dictation;
                    let test_on = guard.active_test;
                    drop(guard);

                    if dict_on {
                        for (live, &val) in bars.iter().zip(snap.iter()) {
                            let height = (0.14 + val * 0.86).clamp(0.12, 1.0);
                            live.set(height);
                        }
                    }
                    if test_on {
                        mic_test_level.set(rms);
                    }

                    thread::sleep(Duration::from_millis(16));
                    guard = lock.lock().expect("meter mutex");
                }
            })
            .ok();
        Self { shared, worker }
    }

    fn set_dictation_active(&self, active: bool) {
        let (lock, cv) = &*self.shared;
        let mut guard = lock.lock().expect("meter mutex");
        guard.active_dictation = active;
        if !active && !guard.active_test {
            guard.meter.reset();
        }
        cv.notify_all();
    }

    fn set_test_active(&self, active: bool) {
        let (lock, cv) = &*self.shared;
        let mut guard = lock.lock().expect("meter mutex");
        guard.active_test = active;
        if !active && !guard.active_dictation {
            guard.meter.reset();
        }
        cv.notify_all();
    }

    fn shutdown(&mut self) {
        let (lock, cv) = &*self.shared;
        let mut guard = lock.lock().expect("meter mutex");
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
                let mut guard = lock.lock().expect("update progress mutex");
                while !guard.shutdown {
                    if !guard.active {
                        guard = cv.wait(guard).expect("update progress wait");
                        continue;
                    }
                    drop(guard);
                    let _ = orch_tx.send(OrchestratorEvent::UpdaterProgressTick);
                    thread::sleep(Duration::from_millis(120));
                    guard = lock.lock().expect("update progress mutex");
                }
            })
            .ok();
        Self { state, worker }
    }

    fn set_active(&self, active: bool) {
        let (lock, cv) = &*self.state;
        let mut guard = lock.lock().expect("update progress mutex");
        if guard.active != active {
            guard.active = active;
            cv.notify_one();
        }
    }

    fn shutdown(&mut self) {
        let (lock, cv) = &*self.state;
        let mut guard = lock.lock().expect("update progress mutex");
        guard.shutdown = true;
        guard.active = false;
        cv.notify_all();
        drop(guard);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

/// Spawns the live Win-Flow orchestrator thread and all supporting worker threads.
pub(crate) fn start_orchestrator(
    bridge: AppBridge,
    cmd_rx: Receiver<AppCommand>,
    initial: UiSnapshot,
    app_handle: AppHandle<DashboardState>,
    hud_handle: OverlayHandle<HudState>,
    tray_slot: Arc<Mutex<Option<Tray>>>,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("winflow-orchestrator".to_owned())
        .spawn(move || {
            run_orchestrator(
                bridge,
                cmd_rx,
                initial,
                app_handle,
                hud_handle,
                tray_slot,
            );
        })
        .expect("spawn winflow orchestrator")
}

fn run_orchestrator(
    bridge: AppBridge,
    cmd_rx: Receiver<AppCommand>,
    mut snap: UiSnapshot,
    app_handle: AppHandle<DashboardState>,
    hud_handle: OverlayHandle<HudState>,
    tray_slot: Arc<Mutex<Option<Tray>>>,
) {
    let epoch = Instant::now();
    let paths = AppPaths::resolve_default();
    let _ = paths.ensure_dirs();

    let (orch_tx, orch_rx) = mpsc::channel::<OrchestratorEvent>();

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
        engine.send(AsrCommand::EnsureModels {
            models_dir: paths.models_dir.clone(),
            low_ram_mode: snap.settings.low_ram_mode,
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
    let mut meter_pump = MeterPump::spawn(Arc::clone(&meter), bridge.bars(), bridge.mic_test_level());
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

    let active_asr_session_id = Arc::new(AtomicU64::new(0));
    let mut next_session_id: u64 = 1;
    let mut audio_capture: Option<CaptureSession> = None;
    let mut mic_test_capture: Option<CaptureSession> = None;
    let mut audio_pump_running = Arc::new(AtomicBool::new(false));
    let _ = &audio_pump_running;

    let mut machine = DictationMachine::new(snap.settings.clone());
    let mut prev_hud_visible = false;

    push_ui_snapshot(&app_handle, &snap);
    apply_hud_edge(&hud_handle, snap.settings.hud_position);
    let show_live = snap.settings.show_live_preview_in_hud;
    hud_handle.update(move |hud, _| hud.show_live_preview = show_live);

    while let Ok(event) = orch_rx.recv() {
        let mut snapshot_dirty = false;
        let mut effects = Vec::new();

        match event {
            OrchestratorEvent::Command(cmd) => match cmd {
                AppCommand::Shutdown => {
                    break;
                }
                AppCommand::OpenDashboard => {
                    app_handle.open();
                    app_handle.focus();
                    updater.set_app_focused(true);
                }
                AppCommand::SetLanguage(lang) => {
                    if snap.settings.language != lang {
                        snap.settings.language = lang;
                        let _ = save_json_pretty(&paths.config_file, &snap.settings);
                        effects.extend(
                            machine.step(MachineInput::UpdateSettings(snap.settings.clone()), &snap.dictionary),
                        );
                        sync_tray(&tray_slot, snap.settings.language, machine.is_listening());
                        snapshot_dirty = true;
                    }
                }
                AppCommand::CycleLanguage => {
                    effects.extend(machine.step(MachineInput::CycleLanguage, &snap.dictionary));
                    snap.settings.language = machine.settings().language;
                    let _ = save_json_pretty(&paths.config_file, &snap.settings);
                    sync_tray(&tray_slot, snap.settings.language, machine.is_listening());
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
                AppCommand::UpdateSettings(mut next) => {
                    let prev_autostart = snap.settings.launch_at_login;
                    let prev_low_ram = snap.settings.low_ram_mode;
                    let prev_hud_pos = snap.settings.hud_position;
                    let prev_gpu_pref = snap.settings.gpu_preference;
                    let prev_auto_check = snap.settings.auto_check_updates;

                    next.hold_threshold_ms = next.hold_threshold_ms.clamp(120, 1200);
                    next.toast_duration_ms = next.toast_duration_ms.clamp(800, 6000);
                    next.max_history_entries = next.max_history_entries.clamp(20, 5000);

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
                        apply_hud_edge(&hud_handle, next.hud_position);
                    }
                    let show_live = next.show_live_preview_in_hud;
                    hud_handle.update(move |hud, _| hud.show_live_preview = show_live);
                    if next.low_ram_mode != prev_low_ram
                        && let Some(engine) = &asr
                    {
                        engine.send(AsrCommand::EnsureModels {
                            models_dir: paths.models_dir.clone(),
                            low_ram_mode: next.low_ram_mode,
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
                        snap.downloading_models = true;
                        snap.download_status = Some("Checking selective TinyASR artifacts...".to_owned());
                        snapshot_dirty = true;
                        let models_dir = paths.models_dir.clone();
                        let tx = orch_tx.clone();
                        let _ = thread::Builder::new()
                            .name("winflow-model-dl".to_owned())
                            .spawn(move || download_missing_models_worker(&models_dir, tx));
                    }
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
                    HookEvent::CapsDown { .. } => {
                        if let Some(cap) = mic_test_capture.take() {
                            cap.stop();
                            meter_pump.set_test_active(false);
                            snap.mic_test_active = false;
                            snapshot_dirty = true;
                        }
                        effects.extend(
                            machine.step(MachineInput::CapsDown { now_ms }, &snap.dictionary),
                        );
                    }
                    HookEvent::CapsUp { .. } => {
                        effects.extend(
                            machine.step(MachineInput::CapsUp { now_ms }, &snap.dictionary),
                        );
                    }
                    HookEvent::CancelEsc { .. } => {
                        effects.extend(
                            machine.step(MachineInput::CancelKey { now_ms }, &snap.dictionary),
                        );
                    }
                }
            }

            OrchestratorEvent::Asr(asr_ev) => match asr_ev {
                AsrWorkerEvent::ModelsState(state) => {
                    snap.models_state = state;
                    snap.model_statuses = collect_model_statuses(&paths.models_dir);
                    snapshot_dirty = true;
                }
                AsrWorkerEvent::Partial { session_id, text } => {
                    if session_id == active_asr_session_id.load(Ordering::Acquire) {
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
                    if session_id == active_asr_session_id.load(Ordering::Acquire) {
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
                                created_at_unix_ms: unix_now_ms(),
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
                    if session_id == 0
                        || session_id == active_asr_session_id.load(Ordering::Acquire)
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
                    bridge.update_progress().set(snap.update.progress_ratio());
                    snapshot_dirty = true;
                }
                update_ticker.set_active(updater.is_downloading());
            }

            OrchestratorEvent::DownloadProgress {
                status,
                model_statuses,
            } => {
                snap.download_status = Some(status);
                snap.model_statuses = model_statuses;
                snapshot_dirty = true;
            }

            OrchestratorEvent::DownloadFinished {
                ok,
                message,
                model_statuses,
            } => {
                snap.downloading_models = false;
                snap.download_status = Some(message);
                snap.model_statuses = model_statuses;
                if ok && let Some(engine) = &asr {
                    engine.send(AsrCommand::EnsureModels {
                        models_dir: paths.models_dir.clone(),
                        low_ram_mode: snap.settings.low_ram_mode,
                    });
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
                        session_id,
                        language: *language,
                        hinglish_script: *hinglish_script,
                        auto_lid: *auto_lid,
                        context_phrases: context_phrases.clone(),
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
                    let (chunk_tx, chunk_rx) = mpsc::channel::<Vec<f32>>();
                    match CaptureSession::start(
                        snap.settings.selected_mic_id.as_deref(),
                        chunk_tx,
                        Arc::clone(&meter),
                    ) {
                        Ok(cap) => {
                            let pump_flag = Arc::new(AtomicBool::new(true));
                            audio_pump_running = Arc::clone(&pump_flag);
                            let sid_ref = Arc::clone(&active_asr_session_id);
                            let asr_clone = asr.as_ref().map(|_| orch_tx.clone());
                            let _ = asr_clone;
                            // Forward chunks while recording directly via channel? Actually spawn pump:
                            // `AsrEngine` isn't Clone, so pass through `asr` via a helper or `Sender<AsrCommand>`.
                            // Wait: instead of cloning AsrEngine, let's route audio through `audio_forward_tx`:
                            spawn_audio_chunk_pump(
                                chunk_rx,
                                pump_flag,
                                sid_ref,
                                asr.as_ref(),
                            );
                            audio_capture = Some(cap);
                            meter_pump.set_dictation_active(true);
                        }
                        Err(err) => {
                            meter_pump.set_dictation_active(false);
                            let msg = err.to_string();
                            snap.last_error = Some(msg.clone());
                            snapshot_dirty = true;
                            let fail_effects = machine.step(
                                MachineInput::AsrFailed {
                                    message: msg,
                                    now_ms: elapsed_ms(epoch),
                                },
                                &snap.dictionary,
                            );
                            for fail_eff in fail_effects {
                                if let MachineEffect::HudChanged(pres) = fail_eff {
                                    prev_hud_visible = update_hud(
                                        &hud_handle,
                                        &bridge,
                                        pres,
                                        prev_hud_visible,
                                    );
                                } else if let MachineEffect::ScheduleWakeAt(due) = fail_eff {
                                    timer.schedule(due);
                                }
                            }
                        }
                    }
                }
                MachineEffect::StopAudioCapture => {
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
                        engine.send(AsrCommand::FinishSession { session_id: sid });
                    }
                }
                MachineEffect::CancelAsrSession => {
                    let sid = active_asr_session_id.swap(0, Ordering::AcqRel);
                    if sid != 0
                        && let Some(engine) = &asr
                    {
                        engine.send(AsrCommand::CancelSession { session_id: sid });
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
                    prev_hud_visible = update_hud(&hud_handle, &bridge, pres, prev_hud_visible);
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
            push_ui_snapshot(&app_handle, &snap);
        }

        if let Some(attempt) = updater.pending_quit_consent() {
            if machine.is_busy() || snap.downloading_models {
                updater.defer_quit(attempt);
                snap.update = updater.state().clone();
                push_ui_snapshot(&app_handle, &snap);
            } else {
                // Flush persistent JSON state and stop active hooks/audio/tray cleanly before
                // handing off to `--apply-update --relaunch`.
                let _ = save_json_pretty(&paths.config_file, &snap.settings);
                let _ = save_json_pretty(&paths.history_file, &snap.history);
                let _ = save_json_pretty(&paths.dictionary_file, &snap.dictionary);
                update_ticker.set_active(false);
                meter_pump.set_dictation_active(false);
                meter_pump.set_test_active(false);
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
                push_ui_snapshot(&app_handle, &snap);
            }
        }

        if updater.take_handoff_quit() {
            drop(tray_slot.lock().expect("tray mutex").take());
            app_handle.quit();
            break;
        }
    }

    // Orderly teardown on quit.
    update_ticker.shutdown();
    updater.shutdown();
    meter_pump.shutdown();
    timer.shutdown();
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
                            session_id: sid,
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
    while let Ok(job) = rx.recv() {
        match job {
            Win32Job::ProbeFocus => {
                #[cfg(target_os = "windows")]
                let target = winflow_win32::focus::probe_foreground_target();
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
                if let Err(err) = winflow_win32::inject::deliver_text(&text, method, restore_clipboard) {
                    let _ = orch_tx.send(OrchestratorEvent::DeliveryFailed(err));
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

fn download_missing_models_worker(models_dir: &Path, orch_tx: Sender<OrchestratorEvent>) {
    if let Err(err) = fs::create_dir_all(models_dir) {
        let _ = orch_tx.send(OrchestratorEvent::DownloadFinished {
            ok: false,
            message: format!("Could not create models folder: {err}"),
            model_statuses: collect_model_statuses(models_dir),
        });
        return;
    }

    let missing = missing_artifacts(models_dir);
    if missing.is_empty() && all_unpacked_present(models_dir) {
        let _ = orch_tx.send(OrchestratorEvent::DownloadFinished {
            ok: true,
            message: "All 5 offline models are already installed and verified.".to_owned(),
            model_statuses: collect_model_statuses(models_dir),
        });
        return;
    }

    let total = missing.len();
    for (idx, artifact) in missing.into_iter().enumerate() {
        let _ = orch_tx.send(OrchestratorEvent::DownloadProgress {
            status: format!("Downloading {} ({}/{})...", artifact.gz_filename, idx + 1, total),
            model_statuses: collect_model_statuses(models_dir),
        });

        if let Err(err) = download_and_unpack_artifact(models_dir, artifact) {
            let _ = orch_tx.send(OrchestratorEvent::DownloadFinished {
                ok: false,
                message: format!("Failed on {}: {err}", artifact.gz_filename),
                model_statuses: collect_model_statuses(models_dir),
            });
            return;
        }
    }

    let _ = orch_tx.send(OrchestratorEvent::DownloadFinished {
        ok: true,
        message: "Downloaded and verified all selective offline models.".to_owned(),
        model_statuses: collect_model_statuses(models_dir),
    });
}

fn download_and_unpack_artifact(
    models_dir: &Path,
    artifact: &ModelArtifact,
) -> Result<(), String> {
    let gz_path = models_dir.join(format!("{}.downloading", artifact.gz_filename));
    let dst_path = models_dir.join(artifact.unpacked_filename);

    let output = Command::new("curl.exe")
        .args([
            "-fSL",
            "--retry",
            "2",
            "--retry-delay",
            "1",
            "-o",
            &gz_path.to_string_lossy(),
            artifact.url,
        ])
        .output()
        .map_err(|e| format!("could not run curl.exe: {e}"))?;

    if !output.status.success() {
        let _ = fs::remove_file(&gz_path);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("HTTP download error: {}", stderr.trim()));
    }

    let actual_size = fs::metadata(&gz_path)
        .map(|m| m.len())
        .map_err(|e| format!("metadata failed: {e}"))?;
    if actual_size != artifact.compressed_bytes {
        let _ = fs::remove_file(&gz_path);
        return Err(format!(
            "size mismatch (expected {}, got {})",
            artifact.compressed_bytes, actual_size
        ));
    }

    let file = File::open(&gz_path).map_err(|e| format!("open failed: {e}"))?;
    let hash = sha256_hex(file).map_err(|e| format!("sha256 failed: {e}"))?;
    if hash != artifact.gz_sha256 {
        let _ = fs::remove_file(&gz_path);
        return Err("SHA-256 verification failed".to_owned());
    }

    gunzip_file(&gz_path, &dst_path).map_err(|e| format!("gunzip failed: {e}"))?;
    let _ = fs::remove_file(&gz_path);
    Ok(())
}

fn collect_model_statuses(models_dir: &Path) -> Vec<ModelFileStatus> {
    REQUIRED_ARTIFACTS
        .iter()
        .map(|item| {
            let size_bytes = models_dir
                .join(item.unpacked_filename)
                .metadata()
                .map(|m| m.len())
                .unwrap_or(0);
            ModelFileStatus {
                id: item.id,
                unpacked_filename: item.unpacked_filename,
                compressed_bytes: item.compressed_bytes,
                present: size_bytes > 0,
                size_bytes,
            }
        })
        .collect()
}

fn update_hud(
    hud_handle: &OverlayHandle<HudState>,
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
    hud_handle.update_urgent(move |hud, _| {
        hud.presentation = pres;
    });

    if should_show && !was_visible {
        hud_handle.show();
    } else if !should_show && was_visible {
        hud_handle.fade_out(Duration::from_millis(160));
    }
    should_show
}

fn apply_hud_edge(hud_handle: &OverlayHandle<HudState>, pos: HudPosition) {
    let edge = match pos {
        HudPosition::BottomCenter => ScreenEdge::Bottom,
        HudPosition::TopCenter => ScreenEdge::Top,
    };
    hud_handle.set_edge(edge);
}

fn sync_tray(tray_slot: &Arc<Mutex<Option<Tray>>>, language: LanguageMode, listening: bool) {
    if let Ok(guard) = tray_slot.lock()
        && let Some(tray) = guard.as_ref()
    {
        let _ = tray.set_icon(tray_icon(listening));
        tray.set_tooltip(tray_tooltip(language, listening));
        tray.set_menu(tray_menu(language, listening));
    }
}

fn push_ui_snapshot(app_handle: &AppHandle<DashboardState>, snap: &UiSnapshot) {
    let next = snap.clone();
    app_handle.update(move |ui, tx| {
        ui.apply_snapshot(next, tx);
    });
}

fn elapsed_ms(epoch: Instant) -> u64 {
    epoch.elapsed().as_millis() as u64
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
