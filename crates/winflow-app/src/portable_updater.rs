//! In-app background auto-updater and atomic in-place updater for portable (and
//! protected-parent) Win-Flow builds.
//!
//! Runs without browser redirects: checks `latest.json` with Ed25519 + monotonic-sequence
//! verification, automatically downloads & verifies updates in the background, surfaces real-time
//! download progress, and replaces the running executable via an out-of-process helper running
//! from `%LOCALAPPDATA%\WinFlow\updates\` before automatically relaunching on the new version.

#![forbid(unsafe_code)]

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rune_update::config::UpdaterConfig;
use rune_update::engine::UpdateEngine;
use rune_update::feed::{Feed, FeedOutcome, compare_semver};
use rune_update::model::{
    InstallKind, PayloadFormat, StagePhase, TargetArch, TargetOs, TargetPlatform,
};
use rune_update::store::FileUpdateStore;
use rune_update::transport::UreqTransport;
use rune_update::win_install::overlay::extract_archive;
use rune_update::win_install::process::close_for_install;
use rune_update::windows::bundle::{process_gone, verify_version_banner_with_options};
use serde::{Deserialize, Serialize};

use crate::updater::{CapturedReleaseMeta, UpdatePhase};

const PORTABLE_READY_FILE: &str = "portable-ready.json";
const APPLY_PORTABLE_FLAG: &str = "--apply-portable-update";
#[cfg(target_os = "windows")]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
#[cfg(target_os = "windows")]
const DETACHED_PROCESS: u32 = 0x0000_0008;
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum StagedKind {
    PortableBundle,
    SetupInstaller,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct StagedReadyReceipt {
    version: String,
    sha256: String,
    staged_path: PathBuf,
    kind: StagedKind,
    notes: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct PortableStateSnapshot {
    pub phase: UpdatePhase,
    pub notes: Option<String>,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub progress_frac: u16,
    pub pending_quit: bool,
    pub handoff_quit: bool,
}

impl Default for PortableStateSnapshot {
    fn default() -> Self {
        Self {
            phase: UpdatePhase::Idle,
            notes: None,
            downloaded_bytes: 0,
            total_bytes: 0,
            progress_frac: 0,
            pending_quit: false,
            handoff_quit: false,
        }
    }
}

enum WorkerCmd {
    CheckNow,
    SetAutoCheck(bool),
    ApproveQuit,
    Shutdown,
}

pub(crate) struct PortableUpdater {
    cmd_tx: Sender<WorkerCmd>,
    state: Arc<Mutex<PortableStateSnapshot>>,
    last_observed_phase: UpdatePhase,
    last_observed_downloaded: u64,
    dir_writable: bool,
    worker: Option<JoinHandle<()>>,
}

impl PortableUpdater {
    pub(crate) fn start(
        exe: PathBuf,
        updates_dir: PathBuf,
        cfg: UpdaterConfig,
        feed: Arc<dyn Feed>,
        captured: Arc<Mutex<Option<CapturedReleaseMeta>>>,
        waker: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let exe_dir = exe
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| updates_dir.clone());
        let exe_name = exe
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("winflow-app.exe")
            .to_owned();
        let dir_writable = is_dir_writable(&exe_dir);

        cleanup_stale_apply_helpers(&updates_dir);

        let mut initial = PortableStateSnapshot::default();
        let cached_receipt = load_valid_ready_receipt(&updates_dir, &cfg.current_version, &exe_name);
        if let Some(ref rec) = cached_receipt {
            initial.phase = UpdatePhase::Ready {
                version: rec.version.clone(),
            };
            initial.notes = rec.notes.clone();
            initial.progress_frac = 1000;
        }

        let state = Arc::new(Mutex::new(initial.clone()));
        let (cmd_tx, cmd_rx) = mpsc::channel();

        let state_bg = Arc::clone(&state);
        let worker = thread::Builder::new()
            .name("winflow-portable-upd".to_owned())
            .spawn(move || {
                worker_loop(
                    exe_dir,
                    exe_name,
                    dir_writable,
                    updates_dir,
                    cfg,
                    feed,
                    captured,
                    cached_receipt,
                    state_bg,
                    cmd_rx,
                    waker,
                );
            })
            .ok();

        Self {
            cmd_tx,
            state,
            last_observed_phase: initial.phase,
            last_observed_downloaded: 0,
            dir_writable,
            worker,
        }
    }

    pub(crate) fn snapshot(&self) -> PortableStateSnapshot {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn poll(&mut self) -> bool {
        let cur = self.snapshot();
        let changed = cur.phase != self.last_observed_phase
            || cur.downloaded_bytes != self.last_observed_downloaded;
        self.last_observed_phase = cur.phase;
        self.last_observed_downloaded = cur.downloaded_bytes;
        changed
    }

    pub(crate) fn check(&self) {
        let _ = self.cmd_tx.send(WorkerCmd::CheckNow);
    }

    pub(crate) fn set_auto_check_enabled(&self, enabled: bool) {
        let _ = self.cmd_tx.send(WorkerCmd::SetAutoCheck(enabled));
    }

    pub(crate) fn install(&self) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let UpdatePhase::Ready { version } | UpdatePhase::Installed { version } = &guard.phase {
            guard.phase = UpdatePhase::Restarting {
                version: version.clone(),
            };
            guard.pending_quit = true;
            return true;
        }
        false
    }

    pub(crate) fn pending_quit_consent(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_quit
    }

    pub(crate) fn approve_quit(&self) {
        {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.pending_quit = false;
        }
        let _ = self.cmd_tx.send(WorkerCmd::ApproveQuit);
    }

    pub(crate) fn defer_quit(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending_quit = false;
        if let UpdatePhase::Restarting { version } = &guard.phase {
            guard.phase = UpdatePhase::Ready {
                version: version.clone(),
            };
        }
    }

    pub(crate) fn take_handoff_quit(&self) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.handoff_quit {
            guard.handoff_quit = false;
            true
        } else {
            false
        }
    }

    #[allow(dead_code)]
    pub(crate) fn is_dir_writable(&self) -> bool {
        self.dir_writable
    }

    pub(crate) fn shutdown(&mut self) {
        let _ = self.cmd_tx.send(WorkerCmd::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

pub(crate) fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".winflow-write-probe-{}", std::process::id()));
    let Ok(f) = OpenOptions::new().write(true).create_new(true).open(&probe) else {
        return false;
    };
    drop(f);
    let _ = fs::remove_file(&probe);
    true
}

fn is_reparse_or_symlink(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt as _;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

fn load_valid_ready_receipt(
    updates_dir: &Path,
    current_version: &str,
    exe_name: &str,
) -> Option<StagedReadyReceipt> {
    let path = updates_dir.join(PORTABLE_READY_FILE);
    let raw = fs::read_to_string(&path).ok()?;
    let rec: StagedReadyReceipt = serde_json::from_str(&raw).ok()?;
    let is_newer = compare_semver(&rec.version, current_version)
        == Some(std::cmp::Ordering::Greater);
    if !is_newer {
        cleanup_ready_receipt(updates_dir, Some(&rec));
        return None;
    }
    let valid_payload = match rec.kind {
        StagedKind::PortableBundle => {
            rec.staged_path.is_dir()
                && !is_reparse_or_symlink(&rec.staged_path)
                && rec.staged_path.join(exe_name).is_file()
        }
        StagedKind::SetupInstaller => {
            rec.staged_path.is_file() && !is_reparse_or_symlink(&rec.staged_path)
        }
    };
    if valid_payload {
        Some(rec)
    } else {
        cleanup_ready_receipt(updates_dir, Some(&rec));
        None
    }
}

fn save_ready_receipt(updates_dir: &Path, rec: &StagedReadyReceipt) -> Result<(), String> {
    fs::create_dir_all(updates_dir)
        .map_err(|e| format!("creating updates dir `{}`: {e}", updates_dir.display()))?;
    let json = serde_json::to_string_pretty(rec)
        .map_err(|e| format!("serializing ready receipt: {e}"))?;
    let dest = updates_dir.join(PORTABLE_READY_FILE);
    let tmp = updates_dir.join(format!("{PORTABLE_READY_FILE}.{}.tmp", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| format!("writing ready receipt temp file: {e}"))?;
    f.write_all(json.as_bytes())
        .and_then(|_| f.sync_all())
        .map_err(|e| format!("flushing ready receipt: {e}"))?;
    drop(f);
    fs::rename(&tmp, &dest).map_err(|e| format!("committing ready receipt: {e}"))
}

fn cleanup_ready_receipt(updates_dir: &Path, rec: Option<&StagedReadyReceipt>) {
    let _ = fs::remove_file(updates_dir.join(PORTABLE_READY_FILE));
    if let Some(r) = rec {
        match r.kind {
            StagedKind::PortableBundle => {
                let _ = fs::remove_dir_all(&r.staged_path);
            }
            StagedKind::SetupInstaller => {
                if let Some(parent) = r.staged_path.parent() {
                    let _ = fs::remove_dir_all(parent);
                }
            }
        }
    }
}

fn cleanup_stale_apply_helpers(updates_dir: &Path) {
    let Ok(entries) = fs::read_dir(updates_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if (name.starts_with("winflow-apply-") && name.ends_with(".exe"))
            || name.starts_with("portable-dl-")
            || name.starts_with("portable-stage-")
        {
            let p = entry.path();
            if p.is_dir() {
                let _ = fs::remove_dir_all(p);
            } else {
                let _ = fs::remove_file(p);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn worker_loop(
    exe_dir: PathBuf,
    exe_name: String,
    dir_writable: bool,
    updates_dir: PathBuf,
    cfg: UpdaterConfig,
    feed: Arc<dyn Feed>,
    captured: Arc<Mutex<Option<CapturedReleaseMeta>>>,
    mut ready_receipt: Option<StagedReadyReceipt>,
    state: Arc<Mutex<PortableStateSnapshot>>,
    cmd_rx: Receiver<WorkerCmd>,
    waker: Arc<dyn Fn() + Send + Sync>,
) {
    let store = Arc::new(FileUpdateStore::new(updates_dir.join("updater-store.json")));
    let engine = UpdateEngine::new(
        cfg.clone(),
        feed,
        Arc::new(UreqTransport::new()),
        store,
    );

    let mut auto_check = cfg.auto_check;
    let initial_delay = cfg.initial_delay;
    let check_interval = cfg.check_interval.max(Duration::from_secs(60));
    let mut initial_pending = auto_check;

    loop {
        let wait_dur = if initial_pending {
            initial_delay
        } else if auto_check {
            check_interval
        } else {
            Duration::from_secs(3600)
        };

        let trigger_check = match cmd_rx.recv_timeout(wait_dur) {
            Ok(WorkerCmd::CheckNow) => true,
            Ok(WorkerCmd::SetAutoCheck(enabled)) => {
                auto_check = enabled;
                if !enabled {
                    initial_pending = false;
                }
                false
            }
            Ok(WorkerCmd::ApproveQuit) => {
                if let Some(ref rec) = ready_receipt {
                    match spawn_apply_handoff(rec, &exe_dir, &exe_name, &updates_dir, dir_writable)
                    {
                        Ok(()) => {
                            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                            guard.handoff_quit = true;
                            drop(guard);
                            waker();
                            return;
                        }
                        Err(err) => {
                            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                            guard.phase = UpdatePhase::Error { message: err };
                            guard.pending_quit = false;
                            drop(guard);
                            waker();
                        }
                    }
                } else {
                    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    guard.phase = UpdatePhase::Error {
                        message: "Staged update is missing on disk. Click Retry to download again."
                            .to_owned(),
                    };
                    guard.pending_quit = false;
                    drop(guard);
                    waker();
                }
                false
            }
            Ok(WorkerCmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                if initial_pending {
                    initial_pending = false;
                    auto_check
                } else {
                    auto_check
                }
            }
        };

        if trigger_check {
            initial_pending = false;
            run_check_and_stage(
                &engine,
                &cfg,
                &exe_name,
                dir_writable,
                &updates_dir,
                &captured,
                &mut ready_receipt,
                &state,
                &waker,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_check_and_stage(
    engine: &UpdateEngine,
    cfg: &UpdaterConfig,
    exe_name: &str,
    dir_writable: bool,
    updates_dir: &Path,
    captured: &Mutex<Option<CapturedReleaseMeta>>,
    ready_receipt: &mut Option<StagedReadyReceipt>,
    state: &Mutex<PortableStateSnapshot>,
    waker: &Arc<dyn Fn() + Send + Sync>,
) {
    let busy_restarting = {
        let g = state.lock().unwrap_or_else(|e| e.into_inner());
        matches!(g.phase, UpdatePhase::Restarting { .. })
    };
    if busy_restarting {
        return;
    }

    let previous_ready = ready_receipt.clone();
    {
        let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
        g.phase = UpdatePhase::Checking;
        g.downloaded_bytes = 0;
        g.total_bytes = 0;
        g.progress_frac = 0;
    }
    waker();

    let platform = TargetPlatform {
        os: TargetOs::Windows,
        arch: TargetArch::current().unwrap_or(TargetArch::X86_64),
        install: InstallKind::WindowsBundle,
    };
    let targets: &[&str] = if dir_writable {
        &["windows-x64-zst", "windows-x86_64", "windows-x64"]
    } else {
        &["windows-x64-setup"]
    };

    let outcome = match engine.check_feed_required(platform, targets) {
        Ok(o) => o,
        Err(err) => {
            let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref prev) = previous_ready {
                g.phase = UpdatePhase::Ready {
                    version: prev.version.clone(),
                };
                g.progress_frac = 1000;
            } else {
                g.phase = UpdatePhase::Error {
                    message: err.to_string(),
                };
            }
            drop(g);
            waker();
            return;
        }
    };

    let cand = match outcome {
        FeedOutcome::UpToDate | FeedOutcome::NotModified | FeedOutcome::NoTarget => {
            cleanup_ready_receipt(updates_dir, ready_receipt.take().as_ref());
            let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
            g.phase = UpdatePhase::UpToDate;
            g.notes = None;
            g.downloaded_bytes = 0;
            g.total_bytes = 0;
            g.progress_frac = 0;
            drop(g);
            waker();
            return;
        }
        FeedOutcome::RolloutDeferred { .. } => {
            let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
            g.phase = UpdatePhase::UpToDate;
            drop(g);
            waker();
            return;
        }
        FeedOutcome::Available(cand) => *cand,
    };

    let version = cand.offer.version.clone();
    let Some(payload) = cand.offer.payload.as_ref() else {
        let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
        g.phase = UpdatePhase::Error {
            message: format!("Release v{version} has no downloadable Windows package."),
        };
        drop(g);
        waker();
        return;
    };

    let target_sha = payload.checksum.to_hex();
    let notes = cand
        .offer
        .notes
        .clone()
        .or_else(|| {
            captured
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .filter(|c| c.version == version)
                .and_then(|c| c.notes)
        })
        .filter(|n| !n.trim().is_empty());

    if let Some(ref existing) = previous_ready
        && existing.version == version
        && existing.sha256.eq_ignore_ascii_case(&target_sha)
        && load_valid_ready_receipt(updates_dir, &cfg.current_version, exe_name).is_some()
    {
        let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
        g.phase = UpdatePhase::Ready { version };
        g.notes = notes;
        g.progress_frac = 1000;
        drop(g);
        waker();
        return;
    }

    // Begin automatic background download immediately inside the app.
    {
        let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
        g.phase = UpdatePhase::Downloading {
            version: version.clone(),
        };
        g.notes = notes.clone();
        g.downloaded_bytes = 0;
        g.total_bytes = payload.size;
        g.progress_frac = 0;
    }
    waker();

    let stage_res = stage_verified_payload(
        engine,
        cfg,
        &version,
        &target_sha,
        payload,
        exe_name,
        dir_writable,
        updates_dir,
        notes.clone(),
        state,
        waker,
    );

    match stage_res {
        Ok(rec) => {
            if let Some(old) = ready_receipt.replace(rec.clone())
                && old.staged_path != rec.staged_path
            {
                match old.kind {
                    StagedKind::PortableBundle => {
                        let _ = fs::remove_dir_all(&old.staged_path);
                    }
                    StagedKind::SetupInstaller => {
                        if let Some(p) = old.staged_path.parent() {
                            let _ = fs::remove_dir_all(p);
                        }
                    }
                }
            }
            let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
            g.phase = UpdatePhase::Ready { version };
            g.notes = notes;
            g.downloaded_bytes = payload.size;
            g.total_bytes = payload.size;
            g.progress_frac = 1000;
        }
        Err(err) => {
            let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
            g.phase = UpdatePhase::Error { message: err };
            g.downloaded_bytes = 0;
            g.total_bytes = 0;
            g.progress_frac = 0;
        }
    }
    waker();
}

#[allow(clippy::too_many_arguments)]
fn stage_verified_payload(
    engine: &UpdateEngine,
    cfg: &UpdaterConfig,
    version: &str,
    target_sha: &str,
    payload: &rune_update::model::Payload,
    exe_name: &str,
    dir_writable: bool,
    updates_dir: &Path,
    notes: Option<String>,
    state: &Mutex<PortableStateSnapshot>,
    waker: &Arc<dyn Fn() + Send + Sync>,
) -> Result<StagedReadyReceipt, String> {
    let pid = std::process::id();
    let dl_dir = updates_dir.join(format!("portable-dl-{pid}"));
    let _ = fs::remove_dir_all(&dl_dir);
    fs::create_dir_all(&dl_dir)
        .map_err(|e| format!("creating download staging dir: {e}"))?;

    let mut last_wake = std::time::Instant::now();
    let filename = if dir_writable {
        match payload.format {
            PayloadFormat::Zip => "update.zip",
            _ => "update.pkg",
        }
    } else {
        "Win-Flow-setup.exe"
    };

    let dl_path = engine
        .download_verified_payload(payload, &dl_dir, filename, |phase| {
            if let StagePhase::Downloading { downloaded, total } = phase {
                let total_b = total.unwrap_or(payload.size);
                #[allow(clippy::cast_possible_truncation)]
                let frac = if total_b > 0 {
                    ((downloaded.min(total_b) as f64 / total_b as f64) * 1000.0)
                        .round()
                        .clamp(0.0, 1000.0) as u16
                } else {
                    0
                };
                if let Ok(mut g) = state.lock() {
                    g.downloaded_bytes = downloaded;
                    g.total_bytes = total_b;
                    g.progress_frac = frac;
                }
                if last_wake.elapsed() >= Duration::from_millis(120) {
                    last_wake = std::time::Instant::now();
                    waker();
                }
            }
        })
        .map_err(|e| {
            let _ = fs::remove_dir_all(&dl_dir);
            e.to_string()
        })?;

    if !dir_writable {
        let ready_dir = updates_dir.join(format!("portable-ready-{version}"));
        let _ = fs::remove_dir_all(&ready_dir);
        fs::create_dir_all(&ready_dir)
            .map_err(|e| format!("creating staged installer dir: {e}"))?;
        let final_setup = ready_dir.join("Win-Flow-setup.exe");
        fs::rename(&dl_path, &final_setup)
            .or_else(|_| fs::copy(&dl_path, &final_setup).map(|_| ()))
            .map_err(|e| format!("moving verified setup.exe: {e}"))?;
        let _ = fs::remove_dir_all(&dl_dir);

        let rec = StagedReadyReceipt {
            version: version.to_owned(),
            sha256: target_sha.to_owned(),
            staged_path: final_setup,
            kind: StagedKind::SetupInstaller,
            notes,
        };
        save_ready_receipt(updates_dir, &rec)?;
        return Ok(rec);
    }

    let unpack_dir = updates_dir.join(format!("portable-stage-{pid}"));
    let _ = fs::remove_dir_all(&unpack_dir);
    fs::create_dir_all(&unpack_dir)
        .map_err(|e| format!("creating unpack dir: {e}"))?;

    let unpack_res = match payload.format {
        PayloadFormat::Zip => extract_archive(&dl_path, &unpack_dir),
        other => Err(format!("unsupported portable payload format: {other:?}")),
    };
    let _ = fs::remove_dir_all(&dl_dir);
    if let Err(err) = unpack_res {
        let _ = fs::remove_dir_all(&unpack_dir);
        return Err(err);
    }

    let bundle_root = locate_bundle_dir(&unpack_dir, exe_name).inspect_err(|_| {
        let _ = fs::remove_dir_all(&unpack_dir);
    })?;

    let allow_any_channel = matches!(
        cfg.trust.windows_publisher,
        rune_update::trust::WindowsPublisherPolicy::Disabled
    );
    if let Err(err) = verify_version_banner_with_options(
        &bundle_root.join(exe_name),
        &cfg.app_slug,
        &cfg.app_name,
        version,
        cfg.build_channel,
        allow_any_channel,
    ) {
        let _ = fs::remove_dir_all(&unpack_dir);
        return Err(err);
    }

    let ready_dir = updates_dir.join(format!("portable-ready-{version}"));
    let _ = fs::remove_dir_all(&ready_dir);
    if let Err(err) = fs::rename(&bundle_root, &ready_dir) {
        copy_dir_recursive(&bundle_root, &ready_dir).map_err(|ce| {
            let _ = fs::remove_dir_all(&unpack_dir);
            format!("staging unpacked bundle ({err}; copy fallback: {ce})")
        })?;
    }
    let _ = fs::remove_dir_all(&unpack_dir);

    let rec = StagedReadyReceipt {
        version: version.to_owned(),
        sha256: target_sha.to_owned(),
        staged_path: ready_dir.clone(),
        kind: StagedKind::PortableBundle,
        notes,
    };
    save_ready_receipt(updates_dir, &rec)?;
    Ok(rec)
}

fn locate_bundle_dir(unpack_dir: &Path, exe_name: &str) -> Result<PathBuf, String> {
    if unpack_dir.join(exe_name).is_file() && !is_reparse_or_symlink(&unpack_dir.join(exe_name)) {
        return Ok(unpack_dir.to_path_buf());
    }
    let entries = fs::read_dir(unpack_dir)
        .map_err(|e| format!("reading unpacked directory: {e}"))?;
    let mut dirs = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if is_reparse_or_symlink(&p) {
            return Err(format!("refusing reparse point inside archive: {}", p.display()));
        }
        if p.is_dir() {
            dirs.push(p);
        }
    }
    if dirs.len() == 1
        && let Some(only) = dirs.into_iter().next()
        && only.join(exe_name).is_file()
        && !is_reparse_or_symlink(&only.join(exe_name))
    {
        return Ok(only);
    }
    Err(format!("update archive does not contain `{exe_name}`"))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("creating `{}`: {e}", dst.display()))?;
    let entries =
        fs::read_dir(src).map_err(|e| format!("reading `{}`: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("reading entry: {e}"))?;
        let src_path = entry.path();
        if is_reparse_or_symlink(&src_path) {
            continue;
        }
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else if src_path.is_file() {
            fs::copy(&src_path, &dst_path).map_err(|e| {
                format!("copying `{}` -> `{}`: {e}", src_path.display(), dst_path.display())
            })?;
        }
    }
    Ok(())
}

fn spawn_apply_handoff(
    rec: &StagedReadyReceipt,
    target_dir: &Path,
    exe_name: &str,
    updates_dir: &Path,
    _dir_writable: bool,
) -> Result<(), String> {
    match rec.kind {
        StagedKind::SetupInstaller => {
            #[cfg(target_os = "windows")]
            {
                winflow_win32::elevate::launch_elevated_setup(&rec.staged_path, target_dir)?;
                Ok(())
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = (target_dir, exe_name, updates_dir);
                Err("Setup installer updates are only supported on Windows".to_owned())
            }
        }
        StagedKind::PortableBundle => {
            let pid = std::process::id();
            let helper_exe = updates_dir.join(format!("winflow-apply-{pid}.exe"));
            let _ = fs::remove_file(&helper_exe);
            let staged_exe = rec.staged_path.join(exe_name);
            fs::copy(&staged_exe, &helper_exe).map_err(|e| {
                format!("staging portable apply helper `{}`: {e}", helper_exe.display())
            })?;

            let mut cmd = Command::new(&helper_exe);
            cmd.arg(APPLY_PORTABLE_FLAG)
                .arg("--wait-pid")
                .arg(pid.to_string())
                .arg("--target-dir")
                .arg(target_dir)
                .arg("--staged-dir")
                .arg(&rec.staged_path)
                .arg("--updates-dir")
                .arg(updates_dir)
                .arg("--exe-name")
                .arg(exe_name)
                .arg("--relaunch")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt as _;
                cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
            }
            cmd.spawn()
                .map(|_| ())
                .map_err(|e| format!("spawning portable update helper: {e}"))
        }
    }
}

/// Runs inside the detached `%LOCALAPPDATA%\WinFlow\updates\winflow-apply-<pid>.exe` helper when
/// invoked with `--apply-portable-update ...`. Waits for Win-Flow processes to exit, swaps the
/// staged portable bundle into `target_dir` with rollback protection, and relaunches Win-Flow.
pub(crate) fn run_if_asked_portable_apply() {
    let mut args = std::env::args_os().skip(1);
    if args.next().and_then(|s| s.into_string().ok()).as_deref() != Some(APPLY_PORTABLE_FLAG) {
        return;
    }

    let mut wait_pid: u32 = 0;
    let mut target_dir: Option<PathBuf> = None;
    let mut staged_dir: Option<PathBuf> = None;
    let mut updates_dir: Option<PathBuf> = None;
    let mut exe_name = "winflow-app.exe".to_owned();
    let mut relaunch = false;

    while let Some(arg) = args.next() {
        let key = arg.to_string_lossy();
        match key.as_ref() {
            "--wait-pid" => {
                wait_pid = args
                    .next()
                    .and_then(|v| v.to_string_lossy().parse::<u32>().ok())
                    .unwrap_or(0);
            }
            "--target-dir" => {
                target_dir = args.next().map(PathBuf::from);
            }
            "--staged-dir" => {
                staged_dir = args.next().map(PathBuf::from);
            }
            "--updates-dir" => {
                updates_dir = args.next().map(PathBuf::from);
            }
            "--exe-name" => {
                if let Some(v) = args.next()
                    && !v.to_string_lossy().is_empty()
                {
                    exe_name = v.to_string_lossy().into_owned();
                }
            }
            "--relaunch" => {
                relaunch = true;
            }
            _ => {}
        }
    }

    if let (Some(target), Some(staged)) = (target_dir, staged_dir) {
        let _ = apply_portable_bundle_blocking(
            wait_pid,
            &target,
            &staged,
            updates_dir.as_deref(),
            &exe_name,
            relaunch,
        );
    }
    std::process::exit(0);
}

fn apply_portable_bundle_blocking(
    wait_pid: u32,
    target_dir: &Path,
    staged_dir: &Path,
    updates_dir: Option<&Path>,
    exe_name: &str,
    relaunch: bool,
) -> Result<(), String> {
    if !target_dir.is_absolute()
        || !staged_dir.is_absolute()
        || is_reparse_or_symlink(target_dir)
        || is_reparse_or_symlink(staged_dir)
        || !target_dir.is_dir()
        || !staged_dir.is_dir()
    {
        return Err("invalid portable target or staged directory".to_owned());
    }

    // 1. Wait cleanly for the parent daemon and any child UI process inside `target_dir` to exit.
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while wait_pid != 0 && !process_gone(wait_pid) && std::time::Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
    let _ = close_for_install(target_dir, None, Duration::from_secs(6), false);

    // 2. Rename old executable aside so we can roll back cleanly if copying fails.
    let target_exe = target_dir.join(exe_name);
    let staged_exe = staged_dir.join(exe_name);
    if !staged_exe.is_file() {
        return Err("staged executable missing".to_owned());
    }
    let backup_exe = target_dir.join(format!(".{exe_name}.old-{}", std::process::id()));
    let _ = fs::remove_file(&backup_exe);

    let mut backed_up = false;
    if target_exe.is_file() {
        retry_transient_io(24, Duration::from_millis(120), || {
            fs::rename(&target_exe, &backup_exe)
        })
        .map_err(|e| format!("moving old executable aside: {e}"))?;
        backed_up = true;
    }

    // 3. Copy updated executable and companion bundle files (excluding README.txt so user edits stay).
    let copy_res = copy_staged_bundle_into_target(staged_dir, target_dir, exe_name);
    if let Err(err) = copy_res {
        if backed_up && !target_exe.is_file() {
            let _ = retry_transient_io(12, Duration::from_millis(100), || {
                fs::rename(&backup_exe, &target_exe)
            });
        }
        return Err(err);
    }

    // 4. Clean backup, staged dir, and ready receipt.
    if backed_up {
        let _ = fs::remove_file(&backup_exe);
    }
    let _ = fs::remove_dir_all(staged_dir);
    if let Some(udir) = updates_dir {
        let _ = fs::remove_file(udir.join(PORTABLE_READY_FILE));
    }

    // 5. Relaunch the updated portable app!
    if relaunch {
        let mut cmd = Command::new(&target_exe);
        cmd.current_dir(target_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt as _;
            cmd.creation_flags(DETACHED_PROCESS);
        }
        let _ = cmd.spawn();
    }
    Ok(())
}

fn copy_staged_bundle_into_target(
    staged_dir: &Path,
    target_dir: &Path,
    exe_name: &str,
) -> Result<(), String> {
    let entries =
        fs::read_dir(staged_dir).map_err(|e| format!("reading staged dir: {e}"))?;
    for entry in entries.flatten() {
        let src = entry.path();
        if is_reparse_or_symlink(&src) {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let dst = target_dir.join(&name);

        if src.is_dir() {
            copy_dir_recursive(&src, &dst)?;
        } else if src.is_file() {
            if name_str.eq_ignore_ascii_case("README.txt") && dst.exists() {
                continue;
            }
            let tmp = target_dir.join(format!(".{name_str}.new-{}", std::process::id()));
            let _ = fs::remove_file(&tmp);
            fs::copy(&src, &tmp).map_err(|e| format!("copying `{}`: {e}", name_str))?;
            if let Err(err) = retry_transient_io(16, Duration::from_millis(100), || {
                fs::rename(&tmp, &dst)
            }) {
                let _ = fs::remove_file(&tmp);
                return Err(format!("placing `{}` ({name_str}): {err}", dst.display()));
            }
        }
    }
    if !target_dir.join(exe_name).is_file() {
        return Err(format!("post-apply check failed: `{exe_name}` missing"));
    }
    Ok(())
}

fn retry_transient_io<F>(tries: usize, delay: Duration, mut op: F) -> std::io::Result<()>
where
    F: FnMut() -> std::io::Result<()>,
{
    let mut last_err = None;
    for attempt in 0..tries {
        match op() {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt + 1 < tries {
                    thread::sleep(delay);
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("retry exhausted")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!("winflow_pupd_{label}_{}_{nanos}", std::process::id()));
        fs::create_dir_all(&p).expect("create temp test dir");
        p
    }

    #[test]
    fn portable_apply_swaps_files_and_preserves_readme() {
        let root = unique_temp_dir("swap");
        let target = root.join("Win-Flow");
        let staged = root.join("updates").join("portable-ready-0.1.7");
        let updates = root.join("updates");
        fs::create_dir_all(&target).expect("target dir");
        fs::create_dir_all(&staged).expect("staged dir");

        fs::write(target.join("winflow-app.exe"), b"old-exe-v1").expect("old exe");
        fs::write(target.join("README.txt"), b"user-readme").expect("user readme");
        fs::write(staged.join("winflow-app.exe"), b"new-exe-v2").expect("new exe");
        fs::write(staged.join("notification-icon.png"), b"new-png").expect("new png");
        fs::write(staged.join("README.txt"), b"stock-readme").expect("stock readme");

        apply_portable_bundle_blocking(
            0,
            &target,
            &staged,
            Some(&updates),
            "winflow-app.exe",
            false,
        )
        .expect("portable apply succeeds");

        assert_eq!(
            fs::read(target.join("winflow-app.exe")).expect("read exe"),
            b"new-exe-v2"
        );
        assert_eq!(
            fs::read(target.join("notification-icon.png")).expect("read png"),
            b"new-png"
        );
        assert_eq!(
            fs::read(target.join("README.txt")).expect("read readme"),
            b"user-readme"
        );
        assert!(!staged.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn locate_bundle_handles_nested_or_flat_archive_roots() {
        let root = unique_temp_dir("locate");
        let nested = root.join("Win-Flow-v0.1.7-windows-x86_64");
        fs::create_dir_all(&nested).expect("nested");
        fs::write(nested.join("winflow-app.exe"), b"bin").expect("exe");

        let found = locate_bundle_dir(&root, "winflow-app.exe").expect("locate nested");
        assert_eq!(found, nested);

        let _ = fs::remove_dir_all(&root);
    }
}
