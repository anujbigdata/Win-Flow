//! Win-Flow desktop entrypoint: GPU-rendered Rune tray daemon, floating pill HUD overlay,
//! and multi-page dashboard.

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

mod bridge;
mod downloader;
mod gpu;
#[cfg(target_os = "windows")]
mod ipc;
mod model_updater;
mod portable_updater;
mod theme;
mod tray;
mod ui;
mod updater;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rune::{
    Align, App, AppSpec, ContentSizing, KeyPolicy, OverlayInput, OverlayLevel, OverlayOptions,
    OverlaySpec, ScreenEdge, Tray,
};
use winflow_core::{AppSettings, HudPosition};

use crate::bridge::{AppBridge, UiSnapshot, load_initial_snapshot};
#[cfg(not(target_os = "windows"))]
use crate::bridge::{AppCommand, start_orchestrator};
use crate::tray::install_tray;
use crate::ui::dashboard::{APP_SCENES, DashboardState, dashboard_on_key, dashboard_view};
use crate::ui::hud::{HUD_OVERLAY_KEY, HUD_SCENES, HUD_SIZE, HudState, hud_poll, hud_view};

fn is_headless_invocation() -> bool {
    // Rune headless tooling CLI flags (--snap, --tree, --script, ...) are only active in debug
    // builds (or when Rune's `tooling` feature is explicitly enabled).
    if !cfg!(debug_assertions) {
        return false;
    }
    std::env::args().any(|a| {
        matches!(
            a.as_str(),
            "--snap"
                | "--tree"
                | "--script"
                | "--list-scenes"
                | "--list-windows"
                | "--trace"
                | "--strip"
                | "--video"
                | "--html"
                | "--desktop"
        )
    })
}

#[cfg(target_os = "windows")]
fn run_bench_ram() {
    use std::sync::mpsc;
    use winflow_asr::{AsrCommand, AsrEngine, AsrWorkerEvent, ModelsLoadState, catalog};
    use winflow_core::AppPaths;
    use winflow_win32::memory::{query_process_memory, trim_working_set};

    let print_mem = |tag: &str| {
        if let Some(m) = query_process_memory() {
            println!(
                "[ram] {tag:<28} ws={:>6.2} MB  private={:>6.2} MB  peak_ws={:>6.2} MB",
                m.working_set_mb(),
                m.private_mb(),
                m.peak_working_set_bytes as f64 / (1024.0 * 1024.0)
            );
        }
    };

    print_mem("1_cold_process");
    let models_dir = AppPaths::resolve_default().models_dir;
    if !catalog::core_and_any_pack_present(&models_dir) {
        println!("[ram] skipping ASR load (models missing in {})", models_dir.display());
        return;
    }

    let (tx, rx) = mpsc::channel();
    let Ok(engine) = AsrEngine::spawn(move |ev| {
        let _ = tx.send(ev);
    }) else {
        println!("[ram] AsrEngine spawn failed");
        return;
    };

    // 2a: Lazy prepare — registers files on disk without loading weights into RAM.
    engine.send(AsrCommand::PrepareModels {
        models_dir: models_dir.clone(),
        low_ram_mode: false,
        idle_unload_secs: 45,
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(AsrWorkerEvent::ModelsState(ModelsLoadState::Ready { .. })) => break,
            Ok(AsrWorkerEvent::ModelsState(ModelsLoadState::Error(err))) => {
                println!("[ram] lazy prepare error: {err}");
                break;
            }
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    print_mem("2a_after_lazy_prepare");

    // 2b: Eager load with shared Vad + TinyPar + worker thread pool.
    let load_t0 = std::time::Instant::now();
    engine.send(AsrCommand::EnsureModels {
        models_dir,
        low_ram_mode: false,
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(AsrWorkerEvent::ModelsState(ModelsLoadState::Ready { .. })) => break,
            Ok(AsrWorkerEvent::ModelsState(ModelsLoadState::Error(err))) => {
                println!("[ram] model load error: {err}");
                break;
            }
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let load_ms = load_t0.elapsed().as_millis();
    print_mem("2b_after_shared_eager");
    println!("[ram] eager shared load latency = {load_ms} ms");

    engine.send(AsrCommand::UnloadModels);
    let _ = rx.recv_timeout(Duration::from_secs(5));
    engine.shutdown();
    let _ = trim_working_set();
    print_mem("3_after_asr_drop_and_trim");
}

#[cfg(not(target_os = "windows"))]
fn run_bench_ram() {}

#[cfg(target_os = "windows")]
pub(crate) fn winflow_product_spec() -> rune_update::win_install::product::ProductSpec {
    use rune_update::win_install::product::ProductSpec;

    let data_root = winflow_core::AppPaths::resolve_default().root;
    ProductSpec::new(
        "Win-Flow",
        "com.winflow.app",
        "winflow-app.exe",
        env!("CARGO_PKG_VERSION"),
    )
    .with_publisher("Win-Flow Contributors")
    .with_homepage("https://github.com/anujbigdata/Win-Flow")
    .with_scheme("winflow")
    .with_app_artifact("winflow", "winflow-app")
    .with_protected_data_dirs(vec![data_root])
}

#[cfg(target_os = "windows")]
fn handle_windows_update_apply_flags() {
    use rune_update::win_install::ui::InstallUiText;
    use rune_update::windows::run_if_asked_with_ui;
    use rune_update::windows::supervisor::SupervisorConfig;

    let ui_text = InstallUiText::default().title("Win-Flow Update");
    run_if_asked_with_ui(
        || {
            // Only attach ProductSpec when installed via setup.exe (`install.json` present) so
            // portable `.zip` directories self-update purely in place without touching Registry.
            let is_installed = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|dir| dir.join("install.json").is_file()))
                .unwrap_or(false);
            SupervisorConfig {
                product: is_installed.then(winflow_product_spec),
                ..Default::default()
            }
        },
        ui_text,
    );
}

#[cfg(target_os = "windows")]
fn handle_windows_installer_flags() {
    use rune_update::win_install::cli::{WinInstallHostOptions, run_if_asked_with_options};
    use rune_update::win_install::ui::InstallUiText;

    let ui_text = InstallUiText::default().title("Win-Flow Setup");
    let options = WinInstallHostOptions::new()
        .with_ui_text(ui_text)
        .with_before_remove(Arc::new(|_ctx| {
            let _ = winflow_win32::autostart::set_launch_at_login(false);
            Ok(())
        }));

    run_if_asked_with_options(
        || Some(winflow_product_spec()),
        || Some(winflow_core::AppPaths::resolve_default().root),
        options,
    );
}

fn main() {
    if std::env::args_os()
        .nth(1)
        .and_then(|a| a.into_string().ok())
        .as_deref()
        == Some("--version")
    {
        use std::io::Write as _;
        println!("Win-Flow {} (stable)", env!("CARGO_PKG_VERSION"));
        let _ = std::io::stdout().flush();
        return;
    }

    if std::env::args_os().any(|a| a == "--bench-ram") {
        run_bench_ram();
        return;
    }

    #[cfg(target_os = "windows")]
    {
        let _ = winflow_win32::window_icon::set_process_app_user_model_id("com.winflow.app");
        portable_updater::run_if_asked_portable_apply();
        handle_windows_update_apply_flags();
        handle_windows_installer_flags();
    }

    let headless = is_headless_invocation();
    if headless {
        run_headless_rune();
        return;
    }

    #[cfg(target_os = "windows")]
    {
        if std::env::args().any(|a| a == "--ui-child") {
            run_windows_ui_child();
        } else {
            run_windows_daemon();
        }
    }

    #[cfg(not(target_os = "windows"))]
    run_single_process_rune();
}

fn run_headless_rune() {
    let settings = AppSettings {
        onboarding_completed: true,
        ..AppSettings::default()
    };
    let bridge = AppBridge::headless();
    let initial_snap = UiSnapshot::for_headless(settings);
    let init_edge = match initial_snap.settings.hud_position {
        HudPosition::BottomCenter => ScreenEdge::Bottom,
        HudPosition::TopCenter => ScreenEdge::Top,
    };

    let dash_bridge = bridge.clone();
    let dash_snap = initial_snap;
    let spec = AppSpec::<DashboardState> {
        min_size: Some((820.0, 560.0)),
        scenes: APP_SCENES,
        on_key: Some(dashboard_on_key),
        ..AppSpec::without_init("Win-Flow", (960.0, 660.0), dashboard_view)
    };

    #[cfg(target_os = "windows")]
    rune::set_app_icon_resource(1);

    let mut app = App::new_with(spec, move || DashboardState::new(dash_bridge, dash_snap))
        .transparent(true)
        .keep_running()
        .release_gpu_when_closed();

    let hud_options = OverlayOptions {
        prewarm: false,
        keys: KeyPolicy::None,
        input: OverlayInput::Regions,
        level: OverlayLevel::AboveOverlays,
        ..Default::default()
    };
    let _hud = app.overlay(
        OverlaySpec::new(HUD_OVERLAY_KEY, HUD_SIZE, hud_view)
            .options(hud_options)
            .edge(init_edge)
            .margin(20.0)
            .align(Align::Center)
            .sizing(ContentSizing::Fit)
            .min_size((184.0, 58.0))
            .max_size((460.0, 88.0))
            .release_gpu_after(Duration::from_secs(30))
            .poll(hud_poll)
            .scenes(HUD_SCENES),
        HudState::from_bridge(&bridge, true),
    );
    app.run();
}

#[cfg(target_os = "windows")]
fn arg_value(flag: &str) -> Option<String> {
    let mut args = std::env::args();
    while let Some(a) = args.next() {
        if a == flag {
            return args.next();
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn run_windows_ui_child() {
    let paths = winflow_core::AppPaths::resolve_default();
    let (bridge, cmd_rx) = AppBridge::new_pair();

    let ipc_client = match (arg_value("--cmd-pipe"), arg_value("--ev-pipe")) {
        (Some(cmd_pipe), Some(ev_pipe)) => {
            crate::ipc::connect_ui_child(&paths.root, &cmd_pipe, &ev_pipe, cmd_rx).ok()
        }
        _ => None,
    };

    let mut initial_snap = ipc_client
        .as_ref()
        .and_then(|c| c.initial_snapshot.clone())
        .unwrap_or_else(load_initial_snapshot);

    crate::gpu::apply_gpu_preference(initial_snap.settings.gpu_preference);
    let local_gpus = crate::gpu::collect_hardware_gpus();
    initial_snap.detected_gpus = local_gpus.clone();

    let dash_bridge = bridge.clone();
    let spec = AppSpec::<DashboardState> {
        min_size: Some((820.0, 560.0)),
        scenes: APP_SCENES,
        on_key: Some(dashboard_on_key),
        ..AppSpec::without_init("Win-Flow", (960.0, 660.0), dashboard_view)
    };

    rune::set_app_icon_resource(1);
    let app = App::new_with(spec, move || DashboardState::new(dash_bridge, initial_snap))
        .transparent(true);

    std::thread::spawn(|| {
        for _ in 0..60 {
            if winflow_win32::window_icon::apply_process_window_icons(1) > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });

    let ev_pump = ipc_client.and_then(|c| {
        crate::ipc::spawn_ui_event_pump(c.ev_stream, app.handle(), bridge.clone(), local_gpus)
    });

    app.run();
    drop(bridge);
    drop(ev_pump);
}

#[cfg(target_os = "windows")]
fn run_windows_daemon() {
    use std::sync::mpsc;
    use winflow_win32::hud_pill::{HudButtonAction, Win32Hud};
    use winflow_win32::pipe::DaemonInstanceGuard;

    let background_flag = std::env::args().any(|a| a == "--background");
    let paths = winflow_core::AppPaths::resolve_default();
    let _ = paths.ensure_dirs();

    let _daemon_guard = match DaemonInstanceGuard::try_acquire(crate::ipc::DAEMON_MUTEX_NAME) {
        Ok(Some(guard)) => Some(guard),
        Ok(None) => {
            if !background_flag {
                let _ = crate::ipc::signal_existing_daemon_open(&paths.root);
            }
            return;
        }
        Err(_) => None,
    };

    let initial_snap = crate::bridge::load_initial_snapshot_for_daemon();
    let show_ui_on_boot = !background_flag || !initial_snap.settings.onboarding_completed;
    let init_edge = initial_snap.settings.hud_position;
    let init_language = initial_snap.settings.language;

    let (bridge, cmd_rx) = AppBridge::new_pair();
    let cancel_bridge = bridge.clone();
    let Ok(hud_raw) = Win32Hud::spawn(init_edge, move |action| match action {
        HudButtonAction::Cancel => cancel_bridge.send(crate::bridge::AppCommand::CancelDictation),
        HudButtonAction::Stop => cancel_bridge.send(crate::bridge::AppCommand::StopDictation),
    }) else {
        return;
    };
    let win32_hud = Arc::new(hud_raw);

    let tray_slot: Arc<Mutex<Option<Tray>>> = Arc::new(Mutex::new(None));
    *tray_slot.lock().unwrap_or_else(|e| e.into_inner()) =
        install_tray(init_language, bridge.clone(), || {});

    let (orch_tx, orch_rx) = mpsc::channel();
    let Ok(ipc_host) =
        crate::ipc::IpcServerHost::start(&paths.root, orch_tx.clone(), initial_snap.clone())
    else {
        return;
    };

    if show_ui_on_boot {
        ipc_host.open_or_focus_ui();
    }

    crate::bridge::run_daemon_orchestrator_blocking(
        orch_tx,
        orch_rx,
        bridge,
        cmd_rx,
        initial_snap,
        Arc::clone(&ipc_host),
        Arc::clone(&win32_hud),
        Arc::clone(&tray_slot),
    );

    ipc_host.shutdown();
    drop(tray_slot.lock().unwrap_or_else(|e| e.into_inner()).take());
    drop(win32_hud);
}

#[cfg(not(target_os = "windows"))]
fn run_single_process_rune() {
    let background_flag = std::env::args().any(|a| a == "--background");
    let (bridge, cmd_rx) = AppBridge::new_pair();
    let initial_snap = load_initial_snapshot();
    let background = background_flag && initial_snap.settings.onboarding_completed;

    let show_live_preview = initial_snap.settings.show_live_preview_in_hud;
    let init_edge = match initial_snap.settings.hud_position {
        HudPosition::BottomCenter => ScreenEdge::Bottom,
        HudPosition::TopCenter => ScreenEdge::Top,
    };
    let init_language = initial_snap.settings.language;

    crate::gpu::apply_gpu_preference(initial_snap.settings.gpu_preference);

    let dash_bridge = bridge.clone();
    let dash_snap = initial_snap.clone();
    let spec = AppSpec::<DashboardState> {
        min_size: Some((820.0, 560.0)),
        scenes: APP_SCENES,
        on_key: Some(dashboard_on_key),
        ..AppSpec::without_init("Win-Flow", (960.0, 660.0), dashboard_view)
    };

    #[cfg(target_os = "windows")]
    rune::set_app_icon_resource(1);

    let mut app = App::new_with(spec, move || DashboardState::new(dash_bridge, dash_snap))
        .transparent(true)
        .keep_running()
        .release_gpu_when_closed();

    let _ = rune::set_app_icon(include_bytes!("../assets/notification-icon.png"));

    if background {
        app = app.windowless();
    }

    let hud_options = OverlayOptions {
        prewarm: true,
        keys: KeyPolicy::None,
        input: OverlayInput::Regions,
        level: OverlayLevel::AboveOverlays,
        ..Default::default()
    };

    let hud_bridge = bridge.clone();
    let hud_handle = app.overlay(
        OverlaySpec::new(HUD_OVERLAY_KEY, HUD_SIZE, hud_view)
            .options(hud_options)
            .edge(init_edge)
            .margin(20.0)
            .align(Align::Center)
            .sizing(ContentSizing::Fit)
            .min_size((184.0, 58.0))
            .max_size((460.0, 88.0))
            .release_gpu_after(Duration::from_secs(30))
            .poll(hud_poll)
            .scenes(HUD_SCENES),
        HudState::from_bridge(&hud_bridge, show_live_preview),
    );

    let app_handle = app.handle();
    let tray_slot: Arc<Mutex<Option<Tray>>> = Arc::new(Mutex::new(None));
    let quit_handle = app_handle.clone();
    *tray_slot.lock().unwrap_or_else(|e| e.into_inner()) =
        install_tray(init_language, bridge.clone(), move || quit_handle.quit());

    let orchestrator = start_orchestrator(
        bridge.clone(),
        cmd_rx,
        initial_snap,
        app_handle,
        hud_handle,
        Arc::clone(&tray_slot),
    );

    app.run();

    bridge.send(AppCommand::Shutdown);
    drop(tray_slot.lock().unwrap_or_else(|e| e.into_inner()).take());
    if let Some(handle) = orchestrator {
        let _ = handle.join();
    }
}

#[cfg(test)]
mod tests {
    use rune::AppSpec;

    use crate::bridge::{AppBridge, UiSnapshot};
    use crate::ui::dashboard::{APP_SCENES, DashboardState, NavTab, dashboard_view};
    use crate::ui::hud::{HUD_SCENES, HudState};
    use winflow_core::{AppSettings, HudPresentation};

    #[test]
    fn all_dashboard_and_hud_scenes_apply_without_panic() {
        let settings = AppSettings::default();
        for (name, apply) in APP_SCENES {
            let mut state =
                DashboardState::new(AppBridge::headless(), UiSnapshot::for_headless(settings.clone()));
            apply(&mut state);
            match *name {
                "home" | "home-update-ready" => assert_eq!(state.tab, NavTab::Home),
                "insights" => assert_eq!(state.tab, NavTab::Insights),
                "languages" | "languages-ota-ready" | "languages-expanded" => {
                    assert_eq!(state.tab, NavTab::Languages)
                }
                "languages-modal" => {
                    assert_eq!(state.tab, NavTab::Settings);
                    assert!(state.languages_modal_open);
                }
                "dictionary" => assert_eq!(state.tab, NavTab::Dictionary),
                "settings" | "settings-update-ready" | "settings-downloading" => {
                    assert_eq!(state.tab, NavTab::Settings)
                }
                "onboarding-welcome"
                | "onboarding-languages"
                | "onboarding-downloading"
                | "onboarding-offline-error"
                | "onboarding-test" => {
                    assert!(state.show_onboarding)
                }
                other => panic!("unexpected app scene: {other}"),
            }
            assert!(!state.snapshot.history.entries.is_empty());
        }

        let spec = AppSpec::<DashboardState> {
            scenes: APP_SCENES,
            ..AppSpec::without_init("Win-Flow Test", (1040.0, 700.0), dashboard_view)
        };
        let mut rt = rune::App::new_with(spec, || {
            DashboardState::new(AppBridge::headless(), UiSnapshot::for_headless(AppSettings::default()))
        })
        .headless_runtime((1040.0, 700.0), rune::Env::default());
        rt.frame(1.0 / 60.0);

        for (name, apply) in HUD_SCENES {
            let mut hud = HudState::from_bridge(&AppBridge::headless(), true);
            apply(&mut hud);
            assert!(
                !matches!(hud.presentation, HudPresentation::Hidden),
                "scene {name} must produce visible HUD presentation"
            );
        }
    }
}
