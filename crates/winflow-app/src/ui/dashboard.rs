//! Minimalist Liquid Glass dashboard shell: collapsible sidebar, top utility bar,
//! centered editorial views, and Manage Languages modal overlay.

use rune::tok::space;
use rune::wgpu::Backend;
use rune::{
    Cursor, Cx, DeviceType, El, SystemMaterial, TextEdit, TextStyle, Transition, Tx, col, el,
    icon, row, text,
};
use rune_kit::shell::{Sidebar, SidebarRow};
use rune_kit::{Button, ButtonVariant, Card, ControlSize, Kit};
use winflow_asr::ModelsLoadState;
use winflow_core::{
    AppSettings, DeliveryOutcome, DurationMs, HistoryStore, LanguageMode, TranscriptEntry,
    TranscriptId, UnixMs,
};

use crate::bridge::{AppBridge, AppCommand, UiSnapshot};
use crate::downloader::ModelDownloadPhase;
use crate::gpu::GpuDeviceSummary;
use crate::theme::{
    ICON_BOOK, ICON_CHEVRON_RIGHT, ICON_CLOSE, ICON_DOWNLOAD, ICON_GLOBE, ICON_HOME,
    ICON_INSIGHTS, ICON_SLIDERS, ICON_WAVE, WinFlowPalette, app_kit_for, radii,
};
use crate::ui::languages::build_manage_languages_modal;
use crate::ui::onboarding::OnboardingStep;
use crate::ui::widgets::{
    GlassTier, apply_glass_surface, apply_window_glass_material, glass_modal_overlay, status_pill,
};
use crate::updater::UpdatePhase;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum NavTab {
    #[default]
    Home,
    Insights,
    Languages,
    Dictionary,
    Settings,
}

impl NavTab {
    const fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Insights => "Insights",
            Self::Languages => "Languages",
            Self::Dictionary => "Dictionary",
            Self::Settings => "Settings",
        }
    }
}

pub(crate) struct DashboardState {
    pub tab: NavTab,
    pub insights_subtab: usize,
    pub languages_modal_open: bool,
    pub sidebar_collapsed: bool,
    pub show_onboarding: bool,
    pub onb_step: OnboardingStep,
    pub onb_english: bool,
    pub onb_hindi: bool,
    pub onb_hinglish: bool,
    pub onb_show_extra_picker: bool,
    pub onb_extra_codes: Vec<String>,
    pub show_all_languages: bool,
    pub language_region_filter: usize,
    pub dismissed_update_version: Option<String>,
    pub snapshot: UiSnapshot,
    pub bridge: AppBridge,
    pub history_search: TextEdit,
    pub language_search: TextEdit,
    pub dict_spoken: TextEdit,
    pub dict_written: TextEdit,
    pub snippet_trigger: TextEdit,
    pub snippet_expansion: TextEdit,
}

impl DashboardState {
    pub(crate) fn new(bridge: AppBridge, snapshot: UiSnapshot) -> Self {
        let show_onboarding = !snapshot.settings.onboarding_completed;
        Self {
            tab: NavTab::Home,
            insights_subtab: 0,
            languages_modal_open: false,
            sidebar_collapsed: false,
            show_onboarding,
            onb_step: OnboardingStep::Welcome,
            onb_english: true,
            onb_hindi: true,
            onb_hinglish: true,
            onb_show_extra_picker: false,
            onb_extra_codes: Vec::new(),
            show_all_languages: false,
            language_region_filter: 0,
            dismissed_update_version: None,
            snapshot,
            bridge,
            history_search: TextEdit::new(""),
            language_search: TextEdit::new(""),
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
    ("home-update-ready", |s| {
        scene_home(s);
        s.snapshot.update.phase = UpdatePhase::Ready {
            version: "0.7.0".to_owned(),
        };
        s.snapshot.update.progress_frac = 1000;
    }),
    ("insights", |s| {
        scene_home(s);
        s.tab = NavTab::Insights;
    }),
    ("languages", |s| {
        scene_home(s);
        s.tab = NavTab::Languages;
    }),
    ("languages-ota-ready", |s| {
        scene_home(s);
        s.tab = NavTab::Languages;
        s.snapshot.legacy_en_migration_available = true;
        s.snapshot.models_update.phase = crate::model_updater::ModelsUpdatePhase::Available {
            count: 1,
            total_bytes: 35_370_459,
            upstream_commit: "1aeee83863b9".to_owned(),
            notes: "TinyASR v11 English acoustic model (-26% fewer errors).".to_owned(),
        };
    }),
    ("languages-expanded", |s| {
        scene_home(s);
        s.tab = NavTab::Languages;
        s.show_all_languages = true;
    }),
    ("languages-modal", |s| {
        scene_home(s);
        s.tab = NavTab::Settings;
        s.languages_modal_open = true;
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
    ("onboarding-welcome", |s| {
        scene_home(s);
        s.show_onboarding = true;
        s.onb_step = OnboardingStep::Welcome;
    }),
    ("onboarding-languages", |s| {
        scene_home(s);
        s.show_onboarding = true;
        s.onb_step = OnboardingStep::SelectLanguages;
        if let Some(m) = s.snapshot.model_statuses.get_mut(0) {
            m.present = false;
        }
    }),
    ("onboarding-downloading", |s| {
        scene_home(s);
        s.show_onboarding = true;
        s.onb_step = OnboardingStep::DownloadModels;
        s.snapshot.downloading_models = true;
        s.snapshot.download_bytes_done = 37_200_000;
        s.snapshot.download_bytes_total = 73_745_724;
        s.snapshot.download_speed_bps = 6_400_000;
        s.snapshot.download_status = Some("Downloading hi-mr-ur.tzf.gz (2/5) · 48%".to_owned());
        s.bridge.model_dl_progress().set(0.52);
        for m in &mut s.snapshot.model_statuses {
            if m.id == "asr-hi" || m.id == "vad" || m.id == "lid" || m.id == "para" {
                m.present = false;
            }
        }
        s.snapshot.download_file_phases = vec![
            ("asr-en".to_owned(), ModelDownloadPhase::Installed),
            ("asr-hi".to_owned(), ModelDownloadPhase::Downloading { percent: 48 }),
            ("vad".to_owned(), ModelDownloadPhase::Pending),
            ("lid".to_owned(), ModelDownloadPhase::Pending),
            ("para".to_owned(), ModelDownloadPhase::Pending),
        ];
    }),
    ("onboarding-offline-error", |s| {
        scene_home(s);
        s.show_onboarding = true;
        s.onb_step = OnboardingStep::DownloadModels;
        s.snapshot.downloading_models = false;
        s.snapshot.download_bytes_done = 0;
        s.snapshot.download_bytes_total = 73_745_724;
        s.snapshot.download_status = Some("Download failed".to_owned());
        s.snapshot.download_error = Some(
            "You appear to be offline or HuggingFace is unreachable right now. Check your internet connection and retry.".to_owned(),
        );
        for m in &mut s.snapshot.model_statuses {
            m.present = false;
        }
        s.snapshot.download_file_phases = vec![
            ("asr-en".to_owned(), ModelDownloadPhase::Failed("Offline".to_owned())),
            ("asr-hi".to_owned(), ModelDownloadPhase::Pending),
            ("vad".to_owned(), ModelDownloadPhase::Pending),
            ("lid".to_owned(), ModelDownloadPhase::Pending),
            ("para".to_owned(), ModelDownloadPhase::Pending),
        ];
    }),
    ("onboarding-test", |s| {
        scene_home(s);
        s.show_onboarding = true;
        s.onb_step = OnboardingStep::MicAndTest;
        s.snapshot.caps_test_detected = true;
        s.bridge.mic_test_level().set(0.62);
    }),
];

fn scene_home(s: &mut DashboardState) {
    // Use real epoch offsets near 2026-12 so streak heatmap + Insights breakdown populate cleanly.
    const DAY_MS: u64 = 86_400_000;
    let now_base: u64 = 1_798_660_000_000;
    let mut history = HistoryStore::default();
    let samples: [(&str, LanguageMode, &str, u64, &str, bool); 6] = [
        (
            "Kal subah 10 baje architecture review schedule kar dena, please.",
            LanguageMode::Hinglish,
            "hi",
            0,
            "VS Code",
            true,
        ),
        (
            "Everything runs completely offline with selective TinyASR models.",
            LanguageMode::English,
            "en",
            DAY_MS,
            "Chrome",
            true,
        ),
        (
            "नमस्ते, आज का काम समय पर पूरा हो जाएगा।",
            LanguageMode::Hindi,
            "hi-Deva",
            DAY_MS * 2,
            "Notepad",
            true,
        ),
        (
            "Push to talk works seamlessly inside terminals and editors.",
            LanguageMode::English,
            "en",
            DAY_MS * 3,
            "Windows Terminal",
            true,
        ),
        (
            "Copied fallback keeps transcripts safe whenever no editor is open.",
            LanguageMode::Auto,
            "en",
            DAY_MS * 5,
            "Desktop",
            false,
        ),
        (
            "Meeting notes finalize karke team ko send kar do.",
            LanguageMode::Hinglish,
            "hi",
            DAY_MS * 7,
            "VS Code",
            true,
        ),
    ];

    for (idx, (phrase, lang, code, age, app_name, pasted)) in samples.into_iter().enumerate() {
        let wc = winflow_core::count_words(phrase);
        let dur_ms = (wc as u64 * 360).max(1_800);
        history.push(
            TranscriptEntry {
                id: TranscriptId::new((idx as u64) + 1),
                created_at_unix_ms: UnixMs::new(now_base.saturating_sub(age)),
                language: lang,
                detected_lang_code: code.to_owned(),
                text: phrase.to_owned(),
                raw_text: phrase.to_lowercase(),
                duration_ms: DurationMs::new(dur_ms),
                word_count: wc,
                wpm: winflow_core::compute_wpm(wc, DurationMs::new(dur_ms)),
                delivery: if pasted {
                    DeliveryOutcome::Pasted {
                        app_name: app_name.to_owned(),
                    }
                } else {
                    DeliveryOutcome::CopiedToClipboard {
                        reason: app_name.to_owned(),
                    }
                },
            },
            200,
        );
    }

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
    let p = WinFlowPalette::resolve(cx, s.snapshot.settings.theme);
    let kit = app_kit_for(&p);

    if s.show_onboarding {
        return crate::ui::onboarding::view(s, &p, &kit);
    }

    let live_gpu = cx.gpu_adapter_info().map(GpuDeviceSummary::from_info);

    let sidebar_panel = build_sidebar(s, &p, &kit);
    let content_pane = build_content_pane(s, &p, &kit, live_gpu.as_ref());

    let mut shell = row()
        .key("dashboard-root")
        .w_full()
        .h_full()
        .child(sidebar_panel)
        .child(el().w(1.0).h_full().fill(p.hairline).a11y_hidden())
        .child(content_pane);

    if s.languages_modal_open {
        let modal_body = build_manage_languages_modal(s, &p, &kit);
        shell = shell.child(glass_modal_overlay(
            &p,
            "manage-languages-modal",
            760.0,
            |s| s.languages_modal_open = false,
            modal_body,
        ));
    }

    if let Some(corner_popup) = build_corner_update_popup(s, &p, &kit) {
        shell = shell.child(corner_popup);
    }

    shell
}

fn build_corner_update_popup(s: &DashboardState, p: &WinFlowPalette, kit: &Kit) -> Option<El> {
    let (version, restarting) = match &s.snapshot.update.phase {
        UpdatePhase::Ready { version } | UpdatePhase::Installed { version } => {
            if s.dismissed_update_version.as_deref() == Some(version.as_str()) {
                return None;
            }
            (version.clone(), false)
        }
        UpdatePhase::Restarting { version } => (version.clone(), true),
        _ => return None,
    };

    let busy_guard = s.snapshot.is_listening || s.snapshot.downloading_models;
    let dismiss_ver = version.clone();

    let mut header = row()
        .w_full()
        .center_y()
        .justify_between()
        .gap(space::S2)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    el().size(24.0, 24.0)
                        .radius(7.0)
                        .center()
                        .fill(p.accent_soft)
                        .child(icon(&ICON_DOWNLOAD, 13.0).color(p.accent)),
                )
                .child(
                    text(format!("Update Ready · v{version}"))
                        .font(TextStyle::new(13.0, 600.0).lh(17.0))
                        .color(p.theme.text),
                ),
        );

    if !restarting {
        header = header.child(
            el().key("corner-update-dismiss")
                .role("button")
                .label("Dismiss update notice")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .size(22.0, 22.0)
                .radius(6.0)
                .center()
                .hover(p.theme.hover)
                .on_press(move |s: &mut DashboardState| {
                    s.dismissed_update_version = Some(dismiss_ver.clone());
                })
                .child(icon(&ICON_CLOSE, 11.0).color(p.theme.text_secondary)),
        );
    }

    let detail = if restarting {
        format!("Closing Win-Flow to install v{version} and relaunch...")
    } else if busy_guard {
        format!("v{version} downloaded in background. Finish active task to restart.")
    } else {
        format!("Win-Flow v{version} was downloaded in the background. Restart to apply.")
    };

    let action_btn = if restarting {
        status_pill(
            p.accent,
            "Restarting...".to_owned(),
            p.accent_soft,
            p.accent,
        )
    } else {
        Button::new("Restart to Update")
            .variant(ButtonVariant::Contrast)
            .control_size(ControlSize::Small)
            .disabled(busy_guard)
            .on_press(|s: &mut DashboardState| s.send(AppCommand::InstallUpdate))
            .build(kit)
    };

    let card = apply_glass_surface(
        col()
            .key("corner-update-card")
            .w(316.0)
            .padding(14.0)
            .gap(10.0)
            .child(header)
            .child(
                text(detail)
                    .font(TextStyle::new(12.0, 400.0).lh(16.5))
                    .color(p.theme.text_secondary)
                    .wrap()
                    .w_full(),
            )
            .child(row().w_full().justify_end().child(action_btn)),
        p,
        GlassTier::Modal,
        radii::CARD,
    );

    Some(
        el().key("corner-update-anchor")
            .pin(None, None, Some(20.0), Some(20.0))
            .child(card),
    )
}

fn build_sidebar(s: &DashboardState, p: &WinFlowPalette, kit: &Kit) -> El {
    let compact = s.sidebar_collapsed;

    let brand_header = if compact {
        row()
            .key("brand-row-compact")
            .w_full()
            .py(8.0)
            .center()
            .child(
                el().size(32.0, 32.0)
                    .radius(9.0)
                    .continuous_corners()
                    .center()
                    .fill(p.accent_soft)
                    .cursor(Cursor::Pointer)
                    .on_press(|s: &mut DashboardState| s.sidebar_collapsed = false)
                    .child(icon(&ICON_WAVE, 16.0).color(p.accent)),
            )
    } else {
        row()
            .key("brand-row")
            .w_full()
            .py(8.0)
            .px(4.0)
            .center_y()
            .justify_between()
            .child(
                row()
                    .gap(10.0)
                    .center_y()
                    .child(
                        el().size(28.0, 28.0)
                            .radius(8.0)
                            .continuous_corners()
                            .center()
                            .fill(p.accent_soft)
                            .child(icon(&ICON_WAVE, 15.0).color(p.accent)),
                    )
                    .child(
                        text("Win-Flow")
                            .font(TextStyle::new(14.5, 600.0).lh(18.0))
                            .color(p.theme.text),
                    ),
            )
            .child(
                el().role("button")
                    .label("Collapse sidebar")
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .size(24.0, 24.0)
                    .radius(6.0)
                    .center()
                    .hover(p.theme.hover)
                    .on_press(|s: &mut DashboardState| s.sidebar_collapsed = true)
                    .child(icon(&ICON_CHEVRON_RIGHT, 12.0).color(p.theme.text_secondary)),
            )
    };

    let nav_items = [
        (NavTab::Home, &ICON_HOME),
        (NavTab::Insights, &ICON_INSIGHTS),
        (NavTab::Languages, &ICON_GLOBE),
        (NavTab::Dictionary, &ICON_BOOK),
        (NavTab::Settings, &ICON_SLIDERS),
    ];

    let mut sb = Sidebar::new()
        .label("Win-Flow Navigation")
        .inset(if compact { 10.0 } else { 12.0 })
        .header_gap(6.0)
        .header_padding(12.0, 14.0)
        .row_gap(3.0)
        .header(brand_header);

    for (tab, glyph) in nav_items {
        let selected = s.tab == tab;
        let label = if compact { "" } else { tab.label() };
        let mut row_builder = SidebarRow::new(label)
            .icon(glyph)
            .height(36.0)
            .selected(selected)
            .on_select(move |state: &mut DashboardState, _| {
                state.tab = tab;
            });
        if !compact && tab == NavTab::Settings && s.snapshot.update.has_actionable_update() {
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

    sb = sb.footer(build_sidebar_dock(s, p, kit, compact));

    let sidebar_box = el()
        .key("sidebar-pane")
        .w(if compact { 68.0 } else { 228.0 })
        .h_full()
        .child(sb.build(kit));
    apply_window_glass_material(sidebar_box, p, SystemMaterial::Sidebar, GlassTier::Sidebar)
}

fn build_sidebar_dock(s: &DashboardState, p: &WinFlowPalette, kit: &Kit, compact: bool) -> El {
    let (dot_color, status_text) = if s.snapshot.is_listening {
        (p.recording_dot, "Listening")
    } else {
        match &s.snapshot.models_state {
            ModelsLoadState::Ready { .. } => (p.success, "Ready"),
            ModelsLoadState::Loading => (p.accent, "Loading"),
            ModelsLoadState::Missing { .. } => (p.warning, "Setup needed"),
            ModelsLoadState::Error(_) => (p.danger, "Error"),
        }
    };

    if compact {
        return col()
            .key("sidebar-dock-compact")
            .w_full()
            .items_center()
            .gap(10.0)
            .child(el().size(7.0, 7.0).radius(3.5).fill(dot_color))
            .child(
                el().role("button")
                    .label(if s.snapshot.is_listening {
                        "Stop dictation"
                    } else {
                        "Start dictation"
                    })
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .size(36.0, 36.0)
                    .radius(radii::PILL)
                    .center()
                    .fill(if s.snapshot.is_listening {
                        p.danger
                    } else {
                        p.cta_bg
                    })
                    .on_press(|s: &mut DashboardState| s.send(AppCommand::ToggleDictationFromUi))
                    .child(icon(&ICON_WAVE, 15.0).color(p.cta_fg)),
            );
    }

    let trigger_btn = Button::new(if s.snapshot.is_listening {
        "Stop"
    } else {
        "Dictate"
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
        );

    if let UpdatePhase::Downloading { version } = &s.snapshot.update.phase {
        let pct = (f32::from(s.snapshot.update.progress_frac) / 10.0)
            .clamp(0.0, 100.0)
            .round() as u32;
        dock = dock.child(
            row()
                .key("sidebar-update-progress")
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    text(format!("Downloading v{version}"))
                        .font(TextStyle::new(11.0, 500.0).lh(14.0))
                        .color(p.accent),
                )
                .child(
                    text(format!("{pct}%"))
                        .font(TextStyle::new(11.0, 500.0).lh(14.0))
                        .color(p.theme.text_secondary),
                ),
        );
    }

    dock.child(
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
                                .font(TextStyle::new(12.0, 500.0).lh(15.0))
                                .color(p.theme.text),
                        ),
                )
                .child(
                    text(format!("v{}", env!("CARGO_PKG_VERSION")))
                        .font(TextStyle::new(11.0, 400.0).lh(14.0))
                        .color(p.theme.text_secondary),
                ),
        )
        .child(trigger_btn)
}

fn build_content_pane(
    s: &DashboardState,
    p: &WinFlowPalette,
    kit: &Kit,
    live_gpu: Option<&GpuDeviceSummary>,
) -> El {
    let lang_label = match s.snapshot.settings.language {
        LanguageMode::Auto => "Auto".to_owned(),
        other => other.display_name().to_owned(),
    };

    let top_strip = row()
        .key("top-utility-strip")
        .w_full()
        .h(44.0)
        .px(space::S6)
        .center_y()
        .justify_end()
        .child(
            row()
                .role("button")
                .label("Manage recognition languages")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .radius(radii::PILL)
                .continuous_corners()
                .hover(p.theme.hover)
                .on_press(|s: &mut DashboardState| s.languages_modal_open = true)
                .child(status_pill(p.success, lang_label, p.surface_subtle, p.theme.text)),
        );

    let mut page_area = col().key("page-host").w_full().grow(1.0).min_h(0.0);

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

    let raw_body = match s.tab {
        NavTab::Home => crate::ui::home::view(s, p, kit),
        NavTab::Insights => crate::ui::insights::view(s, p),
        NavTab::Languages => crate::ui::languages::view(s, p, kit),
        NavTab::Dictionary => crate::ui::dictionary::view(s, p, kit),
        NavTab::Settings => crate::ui::settings::view(s, p, kit, live_gpu),
    };
    let tab_body = if p.a11y.reduced_motion {
        raw_body
    } else {
        raw_body.transition(Transition::opacity())
    };

    page_area = page_area.child(tab_body);

    col()
        .key("main-content-pane")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(p.canvas)
        .child(top_strip)
        .child(el().w_full().h(1.0).fill(p.hairline).a11y_hidden())
        .child(page_area)
}

pub(crate) fn dashboard_on_key(s: &mut DashboardState, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
    match ev.key {
        rune::Key::Escape if s.languages_modal_open => {
            s.languages_modal_open = false;
            true
        }
        rune::Key::Command('l') => {
            s.send(AppCommand::CycleLanguage);
            true
        }
        rune::Key::Command('w') => {
            tx.close_window();
            true
        }
        _ => false,
    }
}
