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

use crate::bridge::{AppBridge, AppCommand, UiSnapshot, load_initial_snapshot, start_orchestrator};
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

    #[cfg(target_os = "windows")]
    {
        handle_windows_update_apply_flags();
        handle_windows_installer_flags();
    }

    let headless = is_headless_invocation();
    let background_flag = !headless && std::env::args().any(|a| a == "--background");

    let (bridge, cmd_rx_opt, mut initial_snap) = if headless {
        // Default headless dashboard snapshots render the main shell unless an onboarding scene is selected.
        let settings = AppSettings {
            onboarding_completed: true,
            ..AppSettings::default()
        };
        (AppBridge::headless(), None, UiSnapshot::for_headless(settings))
    } else {
        let (bridge, rx) = AppBridge::new_pair();
        let snap = load_initial_snapshot();
        (bridge, Some(rx), snap)
    };
    let _ = &mut initial_snap;
    let background = background_flag && initial_snap.settings.onboarding_completed;

    let show_live_preview = initial_snap.settings.show_live_preview_in_hud;
    let init_edge = match initial_snap.settings.hud_position {
        HudPosition::BottomCenter => ScreenEdge::Bottom,
        HudPosition::TopCenter => ScreenEdge::Top,
    };
    let init_language = initial_snap.settings.language;

    // Configure Dedicated-first GPU selection before creating any window, prewarm, or overlay.
    crate::gpu::apply_gpu_preference(initial_snap.settings.gpu_preference);

    let dash_bridge = bridge.clone();
    let dash_snap = initial_snap.clone();
    let spec = AppSpec::<DashboardState> {
        min_size: Some((820.0, 560.0)),
        scenes: APP_SCENES,
        on_key: Some(dashboard_on_key),
        ..AppSpec::without_init("Win-Flow", (960.0, 660.0), dashboard_view)
    };

    let mut app = App::new_with(spec, move || DashboardState::new(dash_bridge, dash_snap))
        .transparent(true)
        .keep_running()
        .release_gpu_when_closed();

    if !headless {
        let _ = rune::set_app_icon(include_bytes!("../assets/notification-icon.png"));
    }

    if background {
        app = app.windowless();
    }

    let hud_options = OverlayOptions {
        prewarm: !headless,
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

    if !headless {
        let quit_handle = app_handle.clone();
        *tray_slot.lock().unwrap_or_else(|e| e.into_inner()) = install_tray(
            init_language,
            bridge.clone(),
            move || quit_handle.quit(),
        );
    }

    let orchestrator = cmd_rx_opt.and_then(|cmd_rx| {
        start_orchestrator(
            bridge.clone(),
            cmd_rx,
            initial_snap,
            app_handle,
            hud_handle,
            Arc::clone(&tray_slot),
        )
    });

    app.run();

    // Ensure background workers and tray icon tear down cleanly once the event loop exits.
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
                "home" => assert_eq!(state.tab, NavTab::Home),
                "insights" => assert_eq!(state.tab, NavTab::Insights),
                "languages" => assert_eq!(state.tab, NavTab::Languages),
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
