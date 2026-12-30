//! Minimalist dashboard shell: clean sidebar, quiet utility strip, and centered editorial views.

use rune::tok::{radius, space};
use rune::wgpu::Backend;
use rune::{Cx, DeviceType, El, TextEdit, TextStyle, Transition, Tx, col, el, icon, row, text};
use rune_kit::shell::{Sidebar, SidebarRow};
use rune_kit::{Button, ButtonVariant, Card, ControlSize, Keybind, KeybindVariant, Kit};
use winflow_asr::ModelsLoadState;
use winflow_core::{
    AppSettings, DeliveryOutcome, HistoryStore, LanguageMode, ThemePreference, TranscriptEntry,
};

use crate::bridge::{AppBridge, AppCommand, UiSnapshot};
use crate::gpu::GpuDeviceSummary;
use crate::theme::{
    ICON_BOOK, ICON_GLOBE, ICON_HOME, ICON_SLIDERS, ICON_WAVE, WinFlowPalette, app_kit,
};
use crate::ui::widgets::status_pill;
use crate::updater::UpdatePhase;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum NavTab {
    #[default]
    Home,
    Languages,
    Dictionary,
    Settings,
}

impl NavTab {
    const fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Languages => "Languages",
            Self::Dictionary => "Dictionary",
            Self::Settings => "Settings",
        }
    }
}

pub(crate) struct DashboardState {
    pub tab: NavTab,
    pub snapshot: UiSnapshot,
    pub bridge: AppBridge,
    pub history_search: TextEdit,
    pub dict_spoken: TextEdit,
    pub dict_written: TextEdit,
    pub snippet_trigger: TextEdit,
    pub snippet_expansion: TextEdit,
}

impl DashboardState {
    pub(crate) fn new(bridge: AppBridge, snapshot: UiSnapshot) -> Self {
        Self {
            tab: NavTab::Home,
            snapshot,
            bridge,
            history_search: TextEdit::new(""),
            dict_spoken: TextEdit::new(""),
            dict_written: TextEdit::new(""),
            snippet_trigger: TextEdit::new(""),
            snippet_expansion: TextEdit::new(""),
        }
    }

    pub(crate) fn apply_snapshot(&mut self, next: UiSnapshot, _tx: &mut Tx) {
        self.snapshot = next;
    }

    pub(crate) fn send(&self, cmd: AppCommand) {
        self.bridge.send(cmd);
    }

    pub(crate) fn update_settings(&self, mutator: impl FnOnce(&mut AppSettings)) {
        let mut next = self.snapshot.settings.clone();
        mutator(&mut next);
        self.send(AppCommand::UpdateSettings(next));
    }
}

pub(crate) type AppScene = (&'static str, fn(&mut DashboardState));

pub(crate) const APP_SCENES: &[AppScene] = &[
    ("home", scene_home),
    ("languages", |s| {
        scene_home(s);
        s.tab = NavTab::Languages;
    }),
    ("dictionary", |s| {
        scene_home(s);
        s.tab = NavTab::Dictionary;
    }),
    ("settings", |s| {
        scene_home(s);
        s.tab = NavTab::Settings;
    }),
    ("settings-update-ready", |s| {
        scene_home(s);
        s.tab = NavTab::Settings;
        s.snapshot.update.phase = UpdatePhase::Ready {
            version: "0.1.1".to_owned(),
        };
        s.snapshot.update.progress_frac = 1000;
        s.snapshot.update.notes = Some(
            "• Added one-click OpenCode-style auto-updates with Ed25519 manifest signing.\n• Fixed tray icon cleanup during seamless restarts."
                .to_owned(),
        );
    }),
    ("settings-downloading", |s| {
        scene_home(s);
        s.tab = NavTab::Settings;
        s.snapshot.update.phase = UpdatePhase::Downloading {
            version: "0.1.1".to_owned(),
        };
        s.snapshot.update.downloaded_bytes = 16 * 1024 * 1024;
        s.snapshot.update.total_bytes = 36 * 1024 * 1024;
        s.snapshot.update.progress_frac = 444;
        s.bridge.update_progress().set(0.444);
    }),
];

fn scene_home(s: &mut DashboardState) {
    let mut history = HistoryStore::default();
    history.push(
        TranscriptEntry {
            id: 1,
            created_at_unix_ms: 0,
            language: LanguageMode::Hinglish,
            detected_lang_code: "hi".to_owned(),
            text: "Kal subah 10 baje architecture review schedule kar dena, please.".to_owned(),
            raw_text: "kal subah 10 baje architecture review schedule kar dena please".to_owned(),
            duration_ms: 4_100,
            word_count: 11,
            wpm: 161,
            delivery: DeliveryOutcome::Pasted {
                app_name: "VS Code".to_owned(),
            },
        },
        200,
    );
    history.push(
        TranscriptEntry {
            id: 2,
            created_at_unix_ms: 0,
            language: LanguageMode::English,
            detected_lang_code: "en".to_owned(),
            text: "Everything runs completely offline with selective TinyASR models.".to_owned(),
            raw_text: "everything runs completely offline with selective tinyasr models".to_owned(),
            duration_ms: 3_500,
            word_count: 9,
            wpm: 154,
            delivery: DeliveryOutcome::CopiedToClipboard {
                reason: "Desktop".to_owned(),
            },
        },
        200,
    );
    history.push(
        TranscriptEntry {
            id: 3,
            created_at_unix_ms: 0,
            language: LanguageMode::Hindi,
            detected_lang_code: "hi-Deva".to_owned(),
            text: "नमस्ते, आज का काम समय पर पूरा हो जाएगा।".to_owned(),
            raw_text: "नमस्ते आज का काम समय पर पूरा हो जाएगा".to_owned(),
            duration_ms: 3_200,
            word_count: 8,
            wpm: 150,
            delivery: DeliveryOutcome::Pasted {
                app_name: "Notepad".to_owned(),
            },
        },
        200,
    );
    s.snapshot.history = history;
    s.snapshot.dictionary.add_entry("tiny asr", "TinyASR", false);
    s.snapshot.dictionary.add_entry("win flow", "Win-Flow", false);
    s.snapshot
        .dictionary
        .add_snippet("my standup", "Completed offline speech recognition pipeline integration.");
    s.snapshot.detected_gpus = vec![
        GpuDeviceSummary {
            name: "NVIDIA GeForce GTX 1650".to_owned(),
            device_type: DeviceType::DiscreteGpu,
            backend: Backend::Dx12,
        },
        GpuDeviceSummary {
            name: "AMD Radeon(TM) Graphics".to_owned(),
            device_type: DeviceType::IntegratedGpu,
            backend: Backend::Dx12,
        },
    ];
}

pub(crate) fn dashboard_view(s: &DashboardState, cx: &mut Cx<DashboardState>) -> El {
    let dark = match s.snapshot.settings.theme {
        ThemePreference::System => cx.system_dark(),
        ThemePreference::Dark => true,
        ThemePreference::Light => false,
    };
    let p = WinFlowPalette::for_dark(dark);
    let kit = app_kit(dark);
    let live_gpu = cx.gpu_adapter_info().map(GpuDeviceSummary::from_info);

    let sidebar_panel = build_sidebar(s, &p, &kit, live_gpu.as_ref());
    let content_pane = build_content_pane(s, &p, &kit, live_gpu.as_ref());

    row()
        .key("dashboard-root")
        .w_full()
        .h_full()
        .fill(p.canvas)
        .child(sidebar_panel)
        .child(el().w(1.0).h_full().fill(p.hairline).a11y_hidden())
        .child(content_pane)
}

fn build_sidebar(
    s: &DashboardState,
    p: &WinFlowPalette,
    kit: &Kit,
    live_gpu: Option<&GpuDeviceSummary>,
) -> El {
    let brand_header = row()
        .key("brand-row")
        .w_full()
        .py(8.0)
        .px(4.0)
        .gap(10.0)
        .center_y()
        .child(
            el().size(28.0, 28.0)
                .radius(8.0)
                .center()
                .fill(p.accent_soft)
                .child(icon(&ICON_WAVE, 15.0).color(p.accent)),
        )
        .child(
            col()
                .gap(1.0)
                .child(
                    text("Win-Flow")
                        .font(TextStyle::new(14.5, 600.0).lh(18.0))
                        .color(p.theme.text),
                )
                .child(
                    text("Local voice engine")
                        .font(TextStyle::new(11.0, 400.0).lh(14.0))
                        .color(p.theme.text_secondary),
                ),
        );

    let nav_items = [
        (NavTab::Home, &ICON_HOME),
        (NavTab::Languages, &ICON_GLOBE),
        (NavTab::Dictionary, &ICON_BOOK),
        (NavTab::Settings, &ICON_SLIDERS),
    ];

    let mut sb = Sidebar::new()
        .label("Win-Flow Navigation")
        .inset(12.0)
        .header_gap(4.0)
        .header_padding(12.0, 14.0)
        .row_gap(3.0)
        .header(brand_header);

    for (tab, glyph) in nav_items {
        let selected = s.tab == tab;
        let mut row_builder = SidebarRow::new(tab.label())
            .icon(glyph)
            .height(34.0)
            .selected(selected)
            .on_select(move |state: &mut DashboardState, _| {
                state.tab = tab;
            });
        if tab == NavTab::Settings && s.snapshot.update.has_actionable_update() {
            row_builder = row_builder.trailing(
                el().key("settings-update-dot")
                    .size(7.0, 7.0)
                    .radius(3.5)
                    .fill(p.accent),
            );
        }
        let row_el = row_builder.build(kit).key(format!("nav-{}", tab.label()));
        sb = sb.child(row_el);
    }

    sb = sb.footer(build_sidebar_dock(s, p, kit, live_gpu));

    el().key("sidebar-pane")
        .w(224.0)
        .h_full()
        .fill(p.sidebar_bg)
        .child(sb.build(kit))
}

fn build_sidebar_dock(
    s: &DashboardState,
    p: &WinFlowPalette,
    kit: &Kit,
    live_gpu: Option<&GpuDeviceSummary>,
) -> El {
    let (dot_color, status_text) = if s.snapshot.is_listening {
        (p.recording_dot, "Listening...")
    } else {
        match &s.snapshot.models_state {
            ModelsLoadState::Ready { .. } => (p.success, "Offline ready"),
            ModelsLoadState::Loading => (p.accent, "Loading ASR..."),
            ModelsLoadState::Missing { .. } => (p.warning, "Models missing"),
            ModelsLoadState::Error(_) => (p.danger, "Model error"),
        }
    };

    let trigger_btn = Button::new(if s.snapshot.is_listening {
        "Stop Dictation"
    } else {
        "Start Dictation"
    })
    .variant(if s.snapshot.is_listening {
        ButtonVariant::Danger
    } else {
        ButtonVariant::Neutral
    })
    .control_size(ControlSize::Regular)
    .on_press(|s: &mut DashboardState| s.send(AppCommand::ToggleDictationFromUi))
    .build(kit)
    .w_full();

    let gpu_caption = live_gpu
        .map(|g| format!("{} · {}", short_gpu_name(&g.name), g.class_label()))
        .or_else(|| {
            s.snapshot
                .detected_gpus
                .first()
                .map(|g| format!("{} · {}", short_gpu_name(&g.name), g.class_label()))
        });

    let mut dock = col()
        .key("sidebar-status-dock")
        .w_full()
        .gap(10.0)
        .child(
            el().key("sidebar-dock-sep")
                .w_full()
                .h(1.0)
                .fill(p.hairline)
                .a11y_hidden(),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(el().size(6.0, 6.0).radius(3.0).fill(dot_color))
                        .child(
                            text(status_text)
                                .font(TextStyle::new(11.5, 500.0).lh(14.0))
                                .color(p.theme.text),
                        ),
                )
                .child(
                    Keybind::new(&["Caps"])
                        .variant(KeybindVariant::Neutral)
                        .keep_case()
                        .build(kit),
                ),
        )
        .child(trigger_btn);

    let footer_caption = match gpu_caption {
        Some(gpu_line) => format!("v{} · {gpu_line}", env!("CARGO_PKG_VERSION")),
        None => format!("Win-Flow v{}", env!("CARGO_PKG_VERSION")),
    };
    dock = dock.child(
        text(footer_caption)
            .font(TextStyle::new(11.0, 400.0).lh(14.0))
            .color(p.theme.text_secondary)
            .truncate(),
    );

    dock
}

fn short_gpu_name(full: &str) -> &str {
    full.strip_prefix("NVIDIA GeForce ")
        .or_else(|| full.strip_prefix("AMD Radeon(TM) "))
        .unwrap_or(full)
}

fn build_content_pane(
    s: &DashboardState,
    p: &WinFlowPalette,
    kit: &Kit,
    live_gpu: Option<&GpuDeviceSummary>,
) -> El {
    let lang_label = match s.snapshot.settings.language {
        LanguageMode::Auto => "Auto · EN + HI + Hinglish".to_owned(),
        other => other.display_name().to_owned(),
    };

    let top_strip = row()
        .key("top-utility-strip")
        .w_full()
        .h(48.0)
        .px(space::S6)
        .center_y()
        .justify_between()
        .child(
            text(s.snapshot.settings.caps_lock_mode.display_name())
                .font(TextStyle::new(11.5, 400.0).lh(15.0))
                .color(p.theme.text_secondary),
        )
        .child(
            row()
                .role("button")
                .label("Switch recognition language")
                .focusable(true)
                .radius(radius::MD)
                .hover(p.theme.hover)
                .on_press(|s: &mut DashboardState| s.send(AppCommand::CycleLanguage))
                .child(status_pill(p.accent, lang_label, p.surface_subtle, p.theme.text)),
        );

    let mut page_area = col()
        .key("page-host")
        .w_full()
        .grow(1.0)
        .min_h(0.0);

    if let Some(err) = s
        .snapshot
        .caps_hook_error
        .as_ref()
        .or(s.snapshot.last_error.as_ref())
    {
        page_area = page_area.child(
            el().px(space::S6).pt(space::S2).child(
                Card::new()
                    .accent(p.danger)
                    .title("Runtime Notice", None)
                    .description(err.clone())
                    .build(kit),
            ),
        );
    }

    let tab_body = match s.tab {
        NavTab::Home => crate::ui::home::view(s, p, kit),
        NavTab::Languages => crate::ui::languages::view(s, p, kit),
        NavTab::Dictionary => crate::ui::dictionary::view(s, p, kit),
        NavTab::Settings => crate::ui::settings::view(s, p, kit, live_gpu),
    }
    .transition(Transition::opacity());

    page_area = page_area.child(tab_body);

    col()
        .key("main-content-pane")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .child(top_strip)
        .child(el().w_full().h(1.0).fill(p.hairline).a11y_hidden())
        .child(page_area)
}

pub(crate) fn dashboard_on_key(_s: &mut DashboardState, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
    match ev.key {
        rune::Key::Command('w') => {
            tx.close_window();
            true
        }
        _ => false,
    }
}


