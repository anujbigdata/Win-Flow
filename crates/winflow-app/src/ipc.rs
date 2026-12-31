//! Split-process IPC protocol (Option C2) over authenticated Win32 Named Pipes.
//!
//! Architecture:
//! - Background daemon owns Tray, CapsHook, Audio capture, TinyASR, UpdaterHost, Win32Hud, and
//!   persisted JSON stores with zero DX12 / GPU dependencies.
//! - Ephemeral `--ui-child` renders the Rune DX12 Dashboard / Onboarding / Settings window over
//!   two unidirectional pipe channels (`cmd` = UI -> Daemon, `ev` = Daemon -> UI), authenticated
//!   via a 256-bit random session token stored only inside user-private AppData (`ipc.json`).

#![cfg(target_os = "windows")]

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use winflow_core::save_json_pretty;
use winflow_win32::pipe::{
    accept_authenticated_pipe, connect_authenticated_pipe, random_hex_token, recv_frame,
    unique_pipe_base, wake_pipe_for_shutdown, write_frame,
};

use crate::bridge::{AppCommand, OrchestratorEvent, UiSnapshot};

pub(crate) const DAEMON_MUTEX_NAME: &str = r"Local\WinFlow-Daemon-Lock-v1";
const IPC_ENDPOINT_FILE: &str = "ipc.json";
const TELEMETRY_INTERVAL: Duration = Duration::from_millis(45);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct DaemonEndpoint {
    pub pid: u32,
    pub cmd_pipe: String,
    pub ev_pipe: String,
    pub token: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum IpcClientFrame {
    Command(AppCommand),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum IpcServerFrame {
    Snapshot(Box<UiSnapshot>),
    LiveTelemetry {
        mic_test_level: f32,
        model_dl_progress: f32,
        update_progress: f32,
    },
    FocusWindow,
    QuitChild,
}

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn endpoint_file_path(root: &Path) -> PathBuf {
    root.join(IPC_ENDPOINT_FILE)
}

#[derive(Clone, Copy, Default)]
struct TelemetryCache {
    mic_test_level: f32,
    model_dl_progress: f32,
    update_progress: f32,
    last_sent: Option<Instant>,
}

struct ServerShared {
    latest_snap: UiSnapshot,
    ev_client: Option<File>,
    child_proc: Option<Child>,
    telemetry: TelemetryCache,
}

/// Daemon-side authenticated Win32 Named Pipe hub & `--ui-child` process lifecycle manager.
pub(crate) struct IpcServerHost {
    endpoint_path: PathBuf,
    cmd_pipe: String,
    ev_pipe: String,
    token: String,
    shutdown: AtomicBool,
    shared: Mutex<ServerShared>,
    cmd_accept_thread: Mutex<Option<JoinHandle<()>>>,
    ev_accept_thread: Mutex<Option<JoinHandle<()>>>,
}

impl IpcServerHost {
    pub(crate) fn start(
        root_dir: &Path,
        orch_tx: Sender<OrchestratorEvent>,
        initial_snap: UiSnapshot,
    ) -> Result<Arc<Self>, String> {
        let token = random_hex_token()?;
        let cmd_pipe = unique_pipe_base("cmd");
        let ev_pipe = unique_pipe_base("ev");
        let endpoint_path = endpoint_file_path(root_dir);

        let endpoint = DaemonEndpoint {
            pid: std::process::id(),
            cmd_pipe: cmd_pipe.clone(),
            ev_pipe: ev_pipe.clone(),
            token: token.clone(),
        };
        save_json_pretty(&endpoint_path, &endpoint)
            .map_err(|e| format!("failed to persist IPC endpoint: {e}"))?;

        let host = Arc::new(Self {
            endpoint_path,
            cmd_pipe,
            ev_pipe,
            token,
            shutdown: AtomicBool::new(false),
            shared: Mutex::new(ServerShared {
                latest_snap: initial_snap,
                ev_client: None,
                child_proc: None,
                telemetry: TelemetryCache::default(),
            }),
            cmd_accept_thread: Mutex::new(None),
            ev_accept_thread: Mutex::new(None),
        });

        let cmd_host = Arc::clone(&host);
        let cmd_tx = orch_tx.clone();
        let cmd_handle = thread::Builder::new()
            .name("winflow-ipc-cmd-accept".to_owned())
            .spawn(move || run_cmd_accept_loop(&cmd_host, &cmd_tx))
            .ok();
        *lock_unpoisoned(&host.cmd_accept_thread) = cmd_handle;

        let ev_host = Arc::clone(&host);
        let ev_tx = orch_tx;
        let ev_handle = thread::Builder::new()
            .name("winflow-ipc-ev-accept".to_owned())
            .spawn(move || run_ev_accept_loop(&ev_host, &ev_tx))
            .ok();
        *lock_unpoisoned(&host.ev_accept_thread) = ev_handle;

        Ok(host)
    }

    pub(crate) fn push_snapshot(&self, snap: &UiSnapshot) {
        let Ok(payload) = serde_json::to_vec(&IpcServerFrame::Snapshot(Box::new(snap.clone())))
        else {
            return;
        };
        let mut guard = lock_unpoisoned(&self.shared);
        guard.latest_snap = snap.clone();
        if let Some(mut stream) = guard.ev_client.take()
            && write_frame(&mut stream, &payload).is_ok()
        {
            guard.ev_client = Some(stream);
        }
    }

    pub(crate) fn push_telemetry(
        &self,
        mic_level: Option<f32>,
        dl_progress: Option<f32>,
        update_progress: Option<f32>,
    ) {
        let mut guard = lock_unpoisoned(&self.shared);
        if let Some(v) = mic_level {
            guard.telemetry.mic_test_level = v;
        }
        if let Some(v) = dl_progress {
            guard.telemetry.model_dl_progress = v;
        }
        if let Some(v) = update_progress {
            guard.telemetry.update_progress = v;
        }
        if guard.ev_client.is_none() {
            return;
        }
        if guard
            .telemetry
            .last_sent
            .is_some_and(|t| t.elapsed() < TELEMETRY_INTERVAL)
        {
            return;
        }
        let frame = IpcServerFrame::LiveTelemetry {
            mic_test_level: guard.telemetry.mic_test_level,
            model_dl_progress: guard.telemetry.model_dl_progress,
            update_progress: guard.telemetry.update_progress,
        };
        let Ok(payload) = serde_json::to_vec(&frame) else {
            return;
        };
        if let Some(mut stream) = guard.ev_client.take()
            && write_frame(&mut stream, &payload).is_ok()
        {
            guard.telemetry.last_sent = Some(Instant::now());
            guard.ev_client = Some(stream);
        }
    }

    #[allow(dead_code)]
    pub(crate) fn is_child_open(&self) -> bool {
        let mut guard = lock_unpoisoned(&self.shared);
        if let Some(child) = guard.child_proc.as_mut() {
            match child.try_wait() {
                Ok(None) => return true,
                _ => {
                    guard.child_proc = None;
                }
            }
        }
        guard.ev_client.is_some()
    }

    /// Ensures the ephemeral Rune DX12 window (`--ui-child`) is open and focused.
    pub(crate) fn open_or_focus_ui(&self) {
        let mut guard = lock_unpoisoned(&self.shared);
        if let Some(child) = guard.child_proc.as_mut() {
            match child.try_wait() {
                Ok(None) => {
                    if let Some(mut stream) = guard.ev_client.take()
                        && let Ok(payload) = serde_json::to_vec(&IpcServerFrame::FocusWindow)
                        && write_frame(&mut stream, &payload).is_ok()
                    {
                        guard.ev_client = Some(stream);
                    }
                    return;
                }
                _ => {
                    guard.child_proc = None;
                    guard.ev_client = None;
                }
            }
        }

        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        // Security: Never pass secret auth token in process arguments; child reads `ipc.json`.
        if let Ok(child) = Command::new(exe)
            .arg("--ui-child")
            .arg("--cmd-pipe")
            .arg(&self.cmd_pipe)
            .arg("--ev-pipe")
            .arg(&self.ev_pipe)
            .spawn()
        {
            guard.child_proc = Some(child);
        }
    }

    /// Instructs `--ui-child` (if running) to close promptly so its exe handle is unlocked.
    pub(crate) fn close_child_and_wait(&self) {
        let child_opt = {
            let mut guard = lock_unpoisoned(&self.shared);
            if let Some(mut stream) = guard.ev_client.take()
                && let Ok(payload) = serde_json::to_vec(&IpcServerFrame::QuitChild)
            {
                let _ = write_frame(&mut stream, &payload);
            }
            guard.child_proc.take()
        };

        if let Some(mut child) = child_opt {
            let deadline = Instant::now() + Duration::from_millis(1800);
            while Instant::now() < deadline {
                match child.try_wait() {
                    Ok(Some(_)) | Err(_) => return,
                    Ok(None) => thread::sleep(Duration::from_millis(25)),
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub(crate) fn shutdown(&self) {
        if self.shutdown.swap(true, Ordering::AcqRel) {
            return;
        }
        self.close_child_and_wait();
        let _ = fs::remove_file(&self.endpoint_path);
        wake_pipe_for_shutdown(&self.cmd_pipe);
        wake_pipe_for_shutdown(&self.ev_pipe);

        if let Some(h) = lock_unpoisoned(&self.cmd_accept_thread).take() {
            let _ = h.join();
        }
        if let Some(h) = lock_unpoisoned(&self.ev_accept_thread).take() {
            let _ = h.join();
        }
    }
}

fn run_cmd_accept_loop(host: &Arc<IpcServerHost>, orch_tx: &Sender<OrchestratorEvent>) {
    while !host.shutdown.load(Ordering::Acquire) {
        let Ok(mut stream) = accept_authenticated_pipe(&host.cmd_pipe, &host.token) else {
            if host.shutdown.load(Ordering::Acquire) {
                break;
            }
            thread::sleep(Duration::from_millis(25));
            continue;
        };
        if host.shutdown.load(Ordering::Acquire) {
            break;
        }

        let tx = orch_tx.clone();
        let host_ref = Arc::clone(host);
        let _ = thread::Builder::new()
            .name("winflow-ipc-cmd-rx".to_owned())
            .spawn(move || {
                while !host_ref.shutdown.load(Ordering::Acquire) {
                    let Ok(bytes) = recv_frame(&mut stream) else {
                        break;
                    };
                    if let Ok(IpcClientFrame::Command(cmd)) =
                        serde_json::from_slice::<IpcClientFrame>(&bytes)
                        && tx.send(OrchestratorEvent::Command(cmd)).is_err()
                    {
                        break;
                    }
                }
                if !host_ref.shutdown.load(Ordering::Acquire) {
                    let _ = tx.send(OrchestratorEvent::ChildUiDisconnected);
                }
            });
    }
}

fn run_ev_accept_loop(host: &Arc<IpcServerHost>, orch_tx: &Sender<OrchestratorEvent>) {
    while !host.shutdown.load(Ordering::Acquire) {
        let Ok(mut stream) = accept_authenticated_pipe(&host.ev_pipe, &host.token) else {
            if host.shutdown.load(Ordering::Acquire) {
                break;
            }
            thread::sleep(Duration::from_millis(25));
            continue;
        };
        if host.shutdown.load(Ordering::Acquire) {
            break;
        }

        let mut guard = lock_unpoisoned(&host.shared);
        if let Ok(payload) =
            serde_json::to_vec(&IpcServerFrame::Snapshot(Box::new(guard.latest_snap.clone())))
            && write_frame(&mut stream, &payload).is_ok()
        {
            guard.ev_client = Some(stream);
        }
        drop(guard);
        let _ = orch_tx;
    }
}

fn read_endpoint(path: &Path) -> Option<DaemonEndpoint> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Used when `winflow-app.exe` is launched interactively while a background daemon already owns
/// `DAEMON_MUTEX_NAME`: signals the running daemon to open/focus `--ui-child` and exits.
pub(crate) fn signal_existing_daemon_open(root_dir: &Path) -> bool {
    let ep_path = endpoint_file_path(root_dir);
    let deadline = Instant::now() + Duration::from_millis(900);
    while Instant::now() < deadline {
        if let Some(ep) = read_endpoint(&ep_path)
            && let Ok(mut file) =
                connect_authenticated_pipe(&ep.cmd_pipe, &ep.token, Duration::from_millis(600))
            && let Ok(payload) =
                serde_json::to_vec(&IpcClientFrame::Command(AppCommand::OpenDashboard))
            && write_frame(&mut file, &payload).is_ok()
        {
            return true;
        }
        thread::sleep(Duration::from_millis(40));
    }
    false
}

/// Connected client handle held inside `--ui-child`.
pub(crate) struct UiChildIpcClient {
    pub initial_snapshot: Option<UiSnapshot>,
    pub ev_stream: File,
}

pub(crate) fn connect_ui_child(
    root_dir: &Path,
    cmd_pipe: &str,
    ev_pipe: &str,
    cmd_rx: std::sync::mpsc::Receiver<AppCommand>,
) -> Result<UiChildIpcClient, String> {
    let ep_path = endpoint_file_path(root_dir);
    let ep = read_endpoint(&ep_path)
        .ok_or_else(|| format!("IPC endpoint missing at {}", ep_path.display()))?;

    let mut cmd_stream =
        connect_authenticated_pipe(cmd_pipe, &ep.token, Duration::from_secs(3))
            .map_err(|e| format!("failed to connect command pipe: {e}"))?;
    let mut ev_stream =
        connect_authenticated_pipe(ev_pipe, &ep.token, Duration::from_secs(3))
            .map_err(|e| format!("failed to connect event pipe: {e}"))?;

    // Pull initial snapshot immediately before constructing DashboardState.
    let initial_snapshot = match recv_frame(&mut ev_stream) {
        Ok(bytes) => match serde_json::from_slice::<IpcServerFrame>(&bytes) {
            Ok(IpcServerFrame::Snapshot(snap)) => Some(*snap),
            _ => None,
        },
        Err(_) => None,
    };

    // Forward outgoing UI commands asynchronously.
    let _ = thread::Builder::new()
        .name("winflow-ui-cmd-tx".to_owned())
        .spawn(move || {
            while let Ok(cmd) = cmd_rx.recv() {
                if let Ok(payload) = serde_json::to_vec(&IpcClientFrame::Command(cmd))
                    && write_frame(&mut cmd_stream, &payload).is_err()
                {
                    break;
                }
            }
        });

    Ok(UiChildIpcClient {
        initial_snapshot,
        ev_stream,
    })
}

pub(crate) fn spawn_ui_event_pump(
    mut ev_stream: File,
    app_handle: rune::AppHandle<crate::ui::dashboard::DashboardState>,
    bridge: crate::bridge::AppBridge,
    local_gpus: Vec<crate::gpu::GpuDeviceSummary>,
) -> Option<JoinHandle<()>> {
    thread::Builder::new()
        .name("winflow-ui-ev-rx".to_owned())
        .spawn(move || {
            while let Ok(bytes) = recv_frame(&mut ev_stream) {
                let Ok(frame) = serde_json::from_slice::<IpcServerFrame>(&bytes) else {
                    continue;
                };
                match frame {
                    IpcServerFrame::Snapshot(mut next) => {
                        next.detected_gpus = local_gpus.clone();
                        app_handle.update(move |ui, tx| {
                            ui.apply_snapshot(*next, tx);
                        });
                    }
                    IpcServerFrame::LiveTelemetry {
                        mic_test_level,
                        model_dl_progress,
                        update_progress,
                    } => {
                        bridge.mic_test_level().set(mic_test_level);
                        bridge.model_dl_progress().set(model_dl_progress);
                        bridge.update_progress().set(update_progress);
                    }
                    IpcServerFrame::FocusWindow => {
                        app_handle.open();
                        app_handle.focus();
                    }
                    IpcServerFrame::QuitChild => {
                        app_handle.quit();
                        break;
                    }
                }
            }
        })
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use winflow_core::LanguageMode;

    #[test]
    fn ipc_frames_round_trip_through_serde_json() {
        let cmd = IpcClientFrame::Command(AppCommand::SetLanguage(LanguageMode::Hindi));
        let cmd_json = serde_json::to_vec(&cmd).expect("serialize cmd");
        let parsed_cmd: IpcClientFrame = serde_json::from_slice(&cmd_json).expect("deserialize cmd");
        assert!(matches!(
            parsed_cmd,
            IpcClientFrame::Command(AppCommand::SetLanguage(LanguageMode::Hindi))
        ));

        let snap = UiSnapshot::for_headless(winflow_core::AppSettings::default());
        let ev = IpcServerFrame::Snapshot(Box::new(snap));
        let ev_json = serde_json::to_vec(&ev).expect("serialize snap");
        let parsed_ev: IpcServerFrame = serde_json::from_slice(&ev_json).expect("deserialize snap");
        assert!(matches!(parsed_ev, IpcServerFrame::Snapshot(_)));
    }
}
