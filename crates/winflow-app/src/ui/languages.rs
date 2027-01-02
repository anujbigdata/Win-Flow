//! Languages view & Screenshot-2-style Liquid Glass Manage Languages modal
//! strictly presenting Win-Flow's 3 offline languages (English, Hindi, Hinglish).

use rune::tok::space;
use rune::{Cursor, El, ScrollSpec, TextStyle, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Kit, SegmentedControl, Switch, TextInput,
};
use winflow_asr::ModelsLoadState;
use winflow_asr::catalog_all::{ALL_CATALOG_LANGUAGES, CatalogLanguage, LanguageGroup, catalog_language_by_code, pack_by_id};
use winflow_core::{HinglishScript, LanguageMode};

use crate::bridge::{AppCommand, ModelFileStatus};
use crate::model_updater::ModelsUpdatePhase;
use crate::theme::{
    ICON_CHECK, ICON_CLOSE, ICON_DOWNLOAD, ICON_MINUS, ICON_SEARCH, ICON_TRASH, WinFlowPalette,
    radii,
};
use crate::ui::dashboard::DashboardState;
use crate::ui::widgets::{
    format_mib, grouped_card, hairline, page_column, page_header, primary_pill_cta,
    section_kicker, setting_row, setting_toggle_row, status_pill, surface_card,
};

struct ThreeLangSpec {
    mode: LanguageMode,
    title: &'static str,
    native_subtitle: &'static str,
    model_tag: &'static str,
    summary: &'static str,
}

const THREE_LANGUAGES: [ThreeLangSpec; 3] = [
    ThreeLangSpec {
        mode: LanguageMode::English,
        title: "English",
        native_subtitle: "Global",
        model_tag: "en · 35.4 MB",
        summary: "Pure English (v11)",
    },
    ThreeLangSpec {
        mode: LanguageMode::Hindi,
        title: "Hindi",
        native_subtitle: "हिन्दी",
        model_tag: "hi-mr-ur · 31.8 MB",
        summary: "Devanagari script (।)",
    },
    ThreeLangSpec {
        mode: LanguageMode::Hinglish,
        title: "Hinglish",
        native_subtitle: "Mixed",
        model_tag: "hi-mr-ur · Shared",
        summary: "Hindi + inline English",
    },
];

/// Floating Liquid Glass "Manage Languages" modal inspired by modern desktop pickers.
pub(crate) fn build_manage_languages_modal(
    s: &DashboardState,
    p: &WinFlowPalette,
    kit: &Kit,
) -> El {
    let active = s.snapshot.settings.language;
    let is_auto = active == LanguageMode::Auto;
    let q = s.language_search.text.trim().to_lowercase();

    let header = row()
        .key("lang-modal-hdr")
        .w_full()
        .center_y()
        .justify_between()
        .gap(space::S3)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(
                    text("Languages")
                        .font(TextStyle::new(20.0, 600.0).lh(25.0))
                        .color(p.theme.text),
                ),
        )
        .child(
            row()
                .gap(10.0)
                .center_y()
                .child(
                    text("Auto-detect")
                        .font(TextStyle::new(12.5, 500.0).lh(16.0))
                        .color(p.theme.text),
                )
                .child(
                    Switch::new(is_auto)
                        .label("Auto-detect all 3 languages")
                        .hide_label()
                        .on_toggle(|s: &mut DashboardState| {
                            let next = if s.snapshot.settings.language == LanguageMode::Auto {
                                LanguageMode::English
                            } else {
                                LanguageMode::Auto
                            };
                            s.send(AppCommand::SetLanguage(next));
                        })
                        .build(kit),
                )
                .child(
                    el().role("button")
                        .label("Close languages dialog")
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .size(28.0, 28.0)
                        .radius(14.0)
                        .center()
                        .fill(p.surface_subtle)
                        .hover(p.theme.hover)
                        .on_press(|s: &mut DashboardState| s.languages_modal_open = false)
                        .child(icon(&ICON_CLOSE, 12.0).color(p.theme.text_secondary)),
                ),
        );

    let search_input = TextInput::new(&s.language_search)
        .leading_icon(&ICON_SEARCH)
        .placeholder("Search 70+ languages (English, Hindi, Tamil, French...)")
        .clear_button()
        .width(None)
        .on_edit(|s: &mut DashboardState| &mut s.language_search)
        .build(kit);

    let show_catalog = s.show_all_languages || !q.is_empty();
    let mut visible_count = 0usize;
    let main_picker = if !show_catalog {
        let mut cards_grid = row().key("lang-modal-3-grid").w_full().gap(10.0);
        for spec in &THREE_LANGUAGES {
            visible_count += 1;
            let card_selected = is_auto && active_extra_none(s) || active == spec.mode;
            cards_grid = cards_grid.child(modal_lang_card(p, spec, card_selected, is_auto));
        }
        cards_grid
    } else {
        build_modal_catalog_grid(s, p, kit, &q, &mut visible_count)
    };

    let explore_toggle = row()
        .w_full()
        .center_y()
        .justify_between()
        .child(
            text(if show_catalog {
                "TinyASR catalog"
            } else {
                "Default 3 active"
            })
            .font(TextStyle::new(11.5, 500.0).lh(15.0))
            .color(p.theme.text_secondary),
        )
        .child(
            Button::new(if s.show_all_languages {
                "Show default 3"
            } else {
                "All 70+ languages"
            })
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut DashboardState| {
                s.show_all_languages = !s.show_all_languages;
            })
            .build(kit),
        );

    let left_col = col()
        .key("lang-modal-left")
        .grow(1.45)
        .min_w(0.0)
        .gap(10.0)
        .child(search_input)
        .child(explore_toggle)
        .child(if visible_count == 0 {
            surface_card(p, "lang-search-empty")
                .py(20.0)
                .child(
                    text("No matching language — clear the filter to browse all TinyASR packs.")
                        .font(TextStyle::new(12.5, 400.0).lh(17.0))
                        .color(p.theme.text_secondary)
                        .wrap(),
                )
        } else {
            main_picker
        })
        .child(modal_script_bar(s, p, kit));

    let mut selected_col = col()
        .key("lang-modal-right")
        .grow(0.85)
        .min_w(210.0)
        .padding(14.0)
        .gap(8.0)
        .radius(radii::CARD)
        .continuous_corners()
        .fill(p.surface_subtle)
        .border(1.0, p.hairline)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    text("Active")
                        .font(TextStyle::new(12.5, 600.0).lh(16.0))
                        .color(p.theme.text),
                )
                .child(
                    text(if let Some(extra) = &s.snapshot.settings.selected_extra_language {
                        format!("1 ({extra})")
                    } else if is_auto {
                        format!("{}", s.snapshot.settings.enabled_languages.len())
                    } else {
                        "1".to_owned()
                    })
                    .font(TextStyle::new(11.5, 600.0).lh(14.0))
                    .color(p.accent),
                ),
        );

    if let Some(extra_code) = &s.snapshot.settings.selected_extra_language {
        let title = catalog_language_by_code(extra_code)
            .map(|c| format!("{} ({})", c.title, c.native))
            .unwrap_or_else(|| extra_code.clone());
        selected_col = selected_col.child(
            row()
                .key("sel-row-extra-override")
                .w_full()
                .py(5.0)
                .center_y()
                .justify_between()
                .child(
                    text(title)
                        .font(TextStyle::new(12.5, 500.0).lh(16.0))
                        .color(p.theme.text),
                )
                .child(
                    el().role("button")
                        .label("Return to Auto mode")
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .size(22.0, 22.0)
                        .radius(11.0)
                        .center()
                        .hover(p.theme.hover)
                        .on_press(|s: &mut DashboardState| {
                            s.send(AppCommand::SetExplicitExtraLanguage(None))
                        })
                        .child(icon(&ICON_MINUS, 11.0).color(p.theme.text_secondary)),
                ),
        );
    } else if is_auto {
        for code in &s.snapshot.settings.enabled_languages {
            if let Some(cat) = catalog_language_by_code(code) {
                let code_own = code.clone();
                selected_col = selected_col.child(
                    row()
                        .key(format!("sel-row-{}", cat.code))
                        .w_full()
                        .py(4.0)
                        .center_y()
                        .justify_between()
                        .child(
                            text(format!("{} ({})", cat.title, cat.native))
                                .font(TextStyle::new(12.5, 500.0).lh(16.0))
                                .color(p.theme.text),
                        )
                        .child(
                            el().role("button")
                                .label(format!("Disable {}", cat.title))
                                .focusable(true)
                                .cursor(Cursor::Pointer)
                                .size(22.0, 22.0)
                                .radius(11.0)
                                .center()
                                .hover(p.theme.hover)
                                .on_press(move |s: &mut DashboardState| {
                                    s.send(AppCommand::ToggleEnabledLanguage {
                                        code: code_own.clone(),
                                    });
                                })
                                .child(icon(&ICON_MINUS, 11.0).color(p.theme.text_secondary)),
                        ),
                );
            }
        }
    } else {
        for spec in &THREE_LANGUAGES {
            let on = active == spec.mode;
            if on {
                selected_col = selected_col.child(
                    row()
                        .key(format!("sel-row-{}", spec.title))
                        .w_full()
                        .py(5.0)
                        .center_y()
                        .justify_between()
                        .child(
                            text(format!("{} ({})", spec.title, spec.native_subtitle))
                                .font(TextStyle::new(12.5, 500.0).lh(16.0))
                                .color(p.theme.text),
                        )
                        .child(
                            el().role("button")
                                .label(format!("Switch back to Auto from {}", spec.title))
                                .focusable(true)
                                .cursor(Cursor::Pointer)
                                .size(22.0, 22.0)
                                .radius(11.0)
                                .center()
                                .hover(p.theme.hover)
                                .on_press(|s: &mut DashboardState| {
                                    s.send(AppCommand::SetLanguage(LanguageMode::Auto));
                                })
                                .child(icon(&ICON_MINUS, 11.0).color(p.theme.text_secondary)),
                        ),
                );
            }
        }
    }

    selected_col = selected_col.child(hairline(p, "modal-sel-sep")).child(
        text(if is_auto {
            "Auto routing active"
        } else {
            "Single language locked"
        })
        .font(TextStyle::new(11.5, 400.0).lh(15.5))
        .color(p.theme.text_secondary),
    );

    let footer = row()
        .key("lang-modal-footer")
        .w_full()
        .center_y()
        .justify_between()
        .child(
            status_pill(
                if s.snapshot.model_statuses.iter().all(|m| m.present) {
                    p.success
                } else {
                    p.warning
                },
                if s.snapshot.model_statuses.iter().all(|m| m.present) {
                    "All 5 selective model files ready".to_owned()
                } else {
                    "Download selective pack (~70.3 MiB)".to_owned()
                },
                p.surface_subtle,
                p.theme.text_secondary,
            ),
        )
        .child(primary_pill_cta(p, "lang-modal-save", "Save and close", |s| {
            s.languages_modal_open = false;
        }));

    col()
        .key("lang-modal-body")
        .w_full()
        .gap(18.0)
        .child(header)
        .child(
            row()
                .w_full()
                .gap(16.0)
                .child(left_col)
                .child(selected_col),
        )
        .child(footer)
}

fn modal_lang_card(
    p: &WinFlowPalette,
    spec: &ThreeLangSpec,
    selected: bool,
    is_auto: bool,
) -> El {
    let mode = spec.mode;
    let border_w = if selected { 1.6 } else { 1.0 };
    let border_col = if selected { p.accent_ring } else { p.hairline };

    col()
        .key(format!("modal-card-{}", spec.title))
        .role("button")
        .label(spec.title)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .grow(1.0)
        .min_w(0.0)
        .padding(14.0)
        .gap(5.0)
        .radius(radii::CARD)
        .continuous_corners()
        .fill(if selected { p.accent_soft } else { p.surface })
        .border(border_w, border_col)
        .hover(p.theme.hover)
        .on_press(move |s: &mut DashboardState| {
            let next = if is_auto {
                mode
            } else if s.snapshot.settings.language == mode {
                LanguageMode::Auto
            } else {
                mode
            };
            s.send(AppCommand::SetLanguage(next));
        })
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    text(spec.title)
                        .font(TextStyle::new(14.0, 600.0).lh(18.0))
                        .color(p.theme.text),
                )
                .child(radio_dot(p, selected)),
        )
        .child(
            text(spec.native_subtitle)
                .font(TextStyle::new(12.0, 500.0).lh(16.0))
                .color(if selected { p.accent } else { p.theme.text_secondary }),
        )
        .child(
            text(spec.model_tag)
                .font(TextStyle::new(11.0, 400.0).lh(14.0))
                .color(p.theme.text_secondary),
        )
}

fn modal_script_bar(s: &DashboardState, p: &WinFlowPalette, kit: &Kit) -> El {
    let script_idx = match s.snapshot.settings.hinglish_script {
        HinglishScript::MixedDevanagari => 0,
        HinglishScript::RomanizedLatin => 1,
    };
    let script_seg = SegmentedControl::new(&["Devanagari", "Romanized"], Some(script_idx))
        .fit()
        .on_pick(|s: &mut DashboardState, idx, _| {
            let next = if idx == 1 {
                HinglishScript::RomanizedLatin
            } else {
                HinglishScript::MixedDevanagari
            };
            s.update_settings(|cfg| cfg.hinglish_script = next);
        })
        .build(kit);

    row()
        .key("modal-script-bar")
        .w_full()
        .px(12.0)
        .py(8.0)
        .radius(radii::PANEL)
        .continuous_corners()
        .fill(p.surface_subtle)
        .border(1.0, p.hairline)
        .center_y()
        .justify_between()
        .gap(space::S2)
        .child(
            text("Hinglish script")
                .font(TextStyle::new(12.5, 500.0).lh(16.0))
                .color(p.theme.text),
        )
        .child(script_seg)
}

/// Dedicated full-page Languages view defaulting strictly to English, Hindi & Hinglish,
/// with an expandable searchable catalog covering all 70+ TinyASR offline languages.
pub(crate) fn view(s: &DashboardState, p: &WinFlowPalette, kit: &Kit) -> El {
    let active_lang = s.snapshot.settings.language;
    let extra_active = s.snapshot.settings.selected_extra_language.is_none();

    let extra_enabled_count = s
        .snapshot
        .settings
        .enabled_languages
        .iter()
        .filter(|c| !matches!(c.as_str(), "en" | "hi-Deva" | "hi"))
        .count();

    let auto_card = auto_language_card(p, active_lang == LanguageMode::Auto && extra_active, extra_enabled_count);

    let mut manual_cards = row().key("manual-language-cards").w_full().gap(space::S3);
    for spec in &THREE_LANGUAGES {
        manual_cards = manual_cards.child(language_card(
            p,
            spec,
            active_lang == spec.mode && extra_active,
        ));
    }

    let explorer_section = build_catalog_explorer_section(s, p, kit);

    let script_idx = match s.snapshot.settings.hinglish_script {
        HinglishScript::MixedDevanagari => 0,
        HinglishScript::RomanizedLatin => 1,
    };
    let script_control =
        SegmentedControl::new(&["Devanagari + English", "Romanized Latin"], Some(script_idx))
            .fit()
            .on_pick(|s: &mut DashboardState, idx, _| {
                let next = if idx == 1 {
                    HinglishScript::RomanizedLatin
                } else {
                    HinglishScript::MixedDevanagari
                };
                s.update_settings(|cfg| cfg.hinglish_script = next);
            })
            .build(kit);

    let behavior_card = grouped_card(p, "hinglish-behavior-card")
        .child(setting_row(
            p,
            "hinglish-script-row",
            "Hinglish script",
            "",
            script_control,
        ))
        .child(hairline(p, "sep-lang-1"))
        .child(setting_toggle_row(
            p,
            kit,
            "auto-lid-switch",
            "Smart English routing",
            "",
            s.snapshot.settings.auto_lid_in_hinglish,
            |s| s.update_settings(|cfg| cfg.auto_lid_in_hinglish = !cfg.auto_lid_in_hinglish),
        ))
        .child(hairline(p, "sep-lang-2"))
        .child(setting_toggle_row(
            p,
            kit,
            "low-ram-switch",
            "Low RAM mode",
            "",
            s.snapshot.settings.low_ram_mode,
            |s| s.update_settings(|cfg| cfg.low_ram_mode = !cfg.low_ram_mode),
        ));

    let missing_count = s
        .snapshot
        .model_statuses
        .iter()
        .filter(|m| !m.present)
        .count();

    let model_pill = if s.snapshot.downloading_models {
        status_pill(p.accent, "Downloading".to_owned(), p.accent_soft, p.accent)
    } else if missing_count == 0 {
        match &s.snapshot.models_state {
            ModelsLoadState::Ready { .. } => {
                status_pill(p.success, "5 / 5 Ready".to_owned(), p.success_soft, p.success)
            }
            ModelsLoadState::Loading => {
                status_pill(p.accent, "Loading".to_owned(), p.accent_soft, p.accent)
            }
            ModelsLoadState::Error(_) => {
                status_pill(p.danger, "Load error".to_owned(), p.danger_soft, p.danger)
            }
            ModelsLoadState::Missing { .. } => {
                status_pill(p.warning, "Missing".to_owned(), p.warning_soft, p.warning)
            }
        }
    } else {
        status_pill(
            p.warning,
            format!("{missing_count} / 5 missing"),
            p.warning_soft,
            p.warning,
        )
    };

    let mut models_card = grouped_card(p, "models-catalog-card").child(
        row()
            .w_full()
            .py(12.0)
            .center_y()
            .justify_between()
            .gap(space::S3)
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        row()
                            .gap(6.0)
                            .center_y()
                            .child(icon(&ICON_DOWNLOAD, 14.0).color(p.accent))
                            .child(
                                text("Selective 3-language pack (~70.3 MiB)")
                                    .font(TextStyle::new(13.5, 500.0).lh(18.0))
                                    .color(p.theme.text)
                                    .truncate()
                                    .grow(1.0)
                                    .min_w(0.0),
                            ),
                    )
                    .child(
                        text(s.snapshot.models_dir.clone())
                            .font(TextStyle::new(11.5, 400.0).lh(15.0))
                            .color(p.theme.text_secondary)
                            .truncate()
                            .w_full(),
                    ),
            )
            .child(
                row()
                    .gap(space::S2)
                    .center_y()
                    .child(model_pill)
                    .child(
                        Button::new(if matches!(s.snapshot.models_update.phase, ModelsUpdatePhase::Checking) {
                            "Checking..."
                        } else {
                            "Check"
                        })
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .disabled(
                            s.snapshot.downloading_models
                                || matches!(
                                    s.snapshot.models_update.phase,
                                    ModelsUpdatePhase::Checking
                                ),
                        )
                        .on_press(|s: &mut DashboardState| {
                            s.send(AppCommand::CheckForModelUpdates);
                        })
                        .build(kit),
                    )
                    .child(
                        Button::new(if s.snapshot.downloading_models {
                            "Downloading"
                        } else if missing_count > 0 {
                            "Download"
                        } else {
                            "Verify"
                        })
                        .variant(if missing_count > 0 {
                            ButtonVariant::Contrast
                        } else {
                            ButtonVariant::Outline
                        })
                        .control_size(ControlSize::Small)
                        .disabled(s.snapshot.downloading_models)
                        .on_press(|s: &mut DashboardState| {
                            s.send(AppCommand::DownloadMissingModels);
                        })
                        .build(kit),
                    ),
            ),
    );

    if let Some(ota_banner) = build_models_ota_row(s, p, kit, "model-ota-card") {
        models_card = models_card
            .child(hairline(p, "model-ota-sep"))
            .child(ota_banner);
    }

    if s.snapshot.downloading_models || s.snapshot.download_status.is_some() {
        let mut dl_col = col().w_full().py(8.0).gap(6.0);
        if let Some(dl_status) = &s.snapshot.download_status {
            dl_col = dl_col.child(
                row()
                    .w_full()
                    .center_y()
                    .justify_between()
                    .child(
                        text(dl_status.clone())
                            .font(TextStyle::new(12.0, 500.0).lh(16.0))
                            .color(if s.snapshot.download_error.is_some() {
                                p.danger
                            } else {
                                p.accent
                            }),
                    )
                    .child(if s.snapshot.downloading_models {
                        Button::new("Cancel")
                            .variant(ButtonVariant::Danger)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut DashboardState| s.send(AppCommand::CancelModelDownload))
                            .build(kit)
                    } else {
                        el().size(1.0, 1.0)
                    }),
            );
        }
        if s.snapshot.downloading_models {
            dl_col = dl_col.child(
                el().key("lang-dl-track")
                    .w_full()
                    .h(5.0)
                    .radius(2.5)
                    .fill(p.surface_subtle)
                    .child(
                        el().key("lang-dl-fill")
                            .w_full()
                            .h_full()
                            .radius(2.5)
                            .origin(0.0, 0.5)
                            .fill(p.accent)
                            .live_w_frac(&*s.bridge.model_dl_progress()),
                    ),
            );
        }
        models_card = models_card.child(hairline(p, "model-dl-sep")).child(dl_col);
    }

    for (i, item) in s.snapshot.model_statuses.iter().enumerate() {
        models_card = models_card
            .child(hairline(p, format!("model-sep-{i}")))
            .child(model_file_row(item, p));
    }

    let mut page = page_column("languages-col").child(page_header(p, "Languages", ""));

    if matches!(
        s.snapshot.models_update.phase,
        ModelsUpdatePhase::Available { .. }
            | ModelsUpdatePhase::AppUpgradeRequired { .. }
            | ModelsUpdatePhase::Error { .. }
    ) && let Some(top_ota) = build_models_ota_row(s, p, kit, "model-ota-top")
    {
        page = page.child(
            surface_card(p, "languages-ota-banner")
                .px(16.0)
                .py(6.0)
                .fill(p.accent_soft)
                .border(1.0, p.accent)
                .child(top_ota),
        );
    }

    col()
        .key("languages-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .px(32.0)
        .py(28.0)
        .child(
            page
                .child(auto_card)
                .child(
                    col()
                        .gap(space::S2)
                        .child(section_kicker(p, "Manual Override"))
                        .child(manual_cards),
                )
                .child(
                    col()
                        .gap(space::S2)
                        .child(section_kicker(p, "More Languages"))
                        .child(explorer_section),
                )
                .child(
                    col()
                        .gap(space::S2)
                        .child(section_kicker(p, "Behavior"))
                        .child(behavior_card),
                )
                .child(
                    col()
                        .gap(space::S2)
                        .child(section_kicker(p, "Models"))
                        .child(models_card),
                ),
        )
}

fn radio_dot(p: &WinFlowPalette, selected: bool) -> El {
    let mut ring = el()
        .size(16.0, 16.0)
        .radius(8.0)
        .center()
        .border(1.5, if selected { p.accent } else { p.hairline_strong });
    if selected {
        ring = ring.child(el().size(6.0, 6.0).radius(3.0).fill(p.accent));
    }
    ring
}

fn auto_language_card(p: &WinFlowPalette, selected: bool, extra_count: usize) -> El {
    let badge_label = if extra_count > 0 {
        format!("Active · EN · HI · HING + {extra_count}")
    } else {
        "Active · EN · HI · HING".to_owned()
    };
    let status_meta = if selected {
        row()
            .gap(5.0)
            .center_y()
            .child(icon(&ICON_CHECK, 13.0).color(p.accent))
            .child(
                text(badge_label)
                    .font(TextStyle::new(11.5, 600.0).lh(15.0))
                    .color(p.accent),
            )
    } else {
        row().center_y().child(
            text("Recommended")
                .font(TextStyle::new(11.5, 500.0).lh(15.0))
                .color(p.theme.text_secondary),
        )
    };

    surface_card(p, "lang-auto")
        .role("button")
        .label("Auto: English, Hindi, and Hinglish")
        .focusable(true)
        .cursor(Cursor::Pointer)
        .padding(16.0)
        .gap(6.0)
        .fill(if selected { p.accent_soft } else { p.surface })
        .border(if selected { 1.5 } else { 1.0 }, if selected { p.accent } else { p.hairline })
        .hover(p.theme.hover)
        .on_press(|s: &mut DashboardState| {
            s.send(AppCommand::SetLanguage(LanguageMode::Auto));
        })
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .gap(space::S3)
                .child(
                    row()
                        .gap(10.0)
                        .center_y()
                        .child(radio_dot(p, selected))
                        .child(
                            text("Auto Mode")
                                .font(TextStyle::new(14.5, 600.0).lh(20.0))
                                .color(p.theme.text),
                        ),
                )
                .child(status_meta),
        )
        .child(
            text("English, Hindi & Hinglish active together")
                .font(TextStyle::new(12.5, 400.0).lh(17.0))
                .color(p.theme.text_secondary),
        )
}

fn language_card(p: &WinFlowPalette, spec: &ThreeLangSpec, selected: bool) -> El {
    let mode = spec.mode;
    surface_card(p, match mode {
        LanguageMode::English => "lang-en",
        LanguageMode::Hindi => "lang-hi",
        _ => "lang-hinglish",
    })
    .role("button")
    .label(spec.title)
    .focusable(true)
    .cursor(Cursor::Pointer)
    .grow(1.0)
    .min_w(0.0)
    .padding(14.0)
    .gap(4.0)
    .fill(if selected { p.accent_soft } else { p.surface })
    .border(if selected { 1.5 } else { 1.0 }, if selected { p.accent } else { p.hairline })
    .hover(p.theme.hover)
    .on_press(move |s: &mut DashboardState| {
        s.send(AppCommand::SetLanguage(mode));
    })
    .child(
        row()
            .w_full()
            .center_y()
            .justify_between()
            .child(
                text(format!("{} · {}", spec.title, spec.native_subtitle))
                    .font(TextStyle::new(13.0, 600.0).lh(18.0))
                    .color(p.theme.text),
            )
            .child(radio_dot(p, selected)),
    )
    .child(
        text(spec.model_tag.to_owned())
            .font(TextStyle::new(11.5, 500.0).lh(15.0))
            .color(if selected {
                p.accent
            } else {
                p.theme.text_secondary
            }),
    )
    .child(
        text(spec.summary.to_owned())
            .font(TextStyle::new(12.0, 400.0).lh(16.0))
            .color(p.theme.text_secondary)
            .wrap()
            .w_full(),
    )
}

fn build_models_ota_row(
    s: &DashboardState,
    p: &WinFlowPalette,
    kit: &Kit,
    key_prefix: &'static str,
) -> Option<El> {
    if s.snapshot.downloading_models {
        return None;
    }

    match &s.snapshot.models_update.phase {
        ModelsUpdatePhase::Available {
            count,
            total_bytes,
            notes,
            ..
        } => {
            let headline = if s.snapshot.legacy_en_migration_available && *count == 1 {
                format!("English v11 model available ({})", format_mib(*total_bytes))
            } else {
                format!(
                    "{count} compatible model update(s) ready ({})",
                    format_mib(*total_bytes)
                )
            };
            let btn_label = if s.snapshot.legacy_en_migration_available && *count == 1 {
                "Update English Model"
            } else {
                "Update Models"
            };
            let detail = if notes.trim().is_empty() {
                "Signed TinyASR model update ready.".to_owned()
            } else {
                notes.clone()
            };
            Some(
                row()
                    .key(format!("{key_prefix}-available-row"))
                    .w_full()
                    .py(10.0)
                    .center_y()
                    .justify_between()
                    .gap(space::S3)
                    .child(
                        col()
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .gap(2.0)
                            .child(
                                text(headline)
                                    .font(TextStyle::new(13.0, 600.0).lh(17.0))
                                    .color(p.accent),
                            )
                            .child(
                                text(detail)
                                    .font(TextStyle::new(11.5, 400.0).lh(15.0))
                                    .color(p.theme.text_secondary)
                                    .wrap()
                                    .w_full(),
                            ),
                    )
                    .child(
                        Button::new(btn_label)
                            .variant(ButtonVariant::Contrast)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut DashboardState| {
                                if s.snapshot.models_update.pending_entries.is_empty()
                                    && s.snapshot.legacy_en_migration_available
                                {
                                    s.send(AppCommand::UpgradeEnglishModel);
                                } else {
                                    s.send(AppCommand::ApplyModelUpdates);
                                }
                            })
                            .build(kit),
                    ),
            )
        }
        ModelsUpdatePhase::AppUpgradeRequired { incompatible_count } => Some(
            row()
                .key(format!("{key_prefix}-app-upgrade-row"))
                .w_full()
                .py(8.0)
                .center_y()
                .justify_between()
                .child(
                    text(format!(
                        "{incompatible_count} newer model update(s) require updating Win-Flow first."
                    ))
                    .font(TextStyle::new(12.0, 500.0).lh(16.0))
                    .color(p.warning),
                ),
        ),
        ModelsUpdatePhase::Error { message } => Some(
            row()
                .key(format!("{key_prefix}-err-row"))
                .w_full()
                .py(8.0)
                .center_y()
                .justify_between()
                .child(
                    text(message.clone())
                        .font(TextStyle::new(12.0, 400.0).lh(16.0))
                        .color(p.danger)
                        .wrap()
                        .w_full(),
                ),
        ),
        ModelsUpdatePhase::UpToDate => Some(
            row()
                .key(format!("{key_prefix}-uptodate-row"))
                .w_full()
                .py(6.0)
                .center_y()
                .justify_between()
                .child(
                    text(format!(
                        "Model manifest verified · TinyASR engine v{}",
                        s.snapshot.models_update.engine_version
                    ))
                    .font(TextStyle::new(11.5, 400.0).lh(15.0))
                    .color(p.theme.text_secondary),
                ),
        ),
        ModelsUpdatePhase::Idle | ModelsUpdatePhase::Checking | ModelsUpdatePhase::Applying => None,
    }
}

fn model_file_row(item: &ModelFileStatus, p: &WinFlowPalette) -> El {
    let role_desc = match item.id.as_str() {
        "asr-en" => "English encoder/decoder (v11)",
        "pack-en-ru-uk" => "Russian & Ukrainian acoustic pack (legacy EN fallback)",
        "asr-hi" => "Hindi & Hinglish ASR weights",
        "vad" => "Silero Voice Activity Detector",
        "lid" => "TinyLID language router (en / hi)",
        "para" => "TinyPar punctuation helper",
        _ => "Selective model artifact",
    };

    let (dot, state_text) = if item.present {
        (p.success, format!("{} · Verified", format_mib(item.size_bytes)))
    } else {
        (
            p.warning,
            format!("{} dl · Missing", format_mib(item.compressed_bytes)),
        )
    };

    row()
        .key(format!("model-{}", item.id))
        .w_full()
        .py(10.0)
        .center_y()
        .justify_between()
        .gap(space::S3)
        .child(
            col()
                .gap(1.0)
                .child(
                    text(item.unpacked_filename.to_owned())
                        .font(TextStyle::new(13.0, 500.0).lh(18.0))
                        .color(p.theme.text),
                )
                .child(
                    text(role_desc)
                        .font(TextStyle::new(11.5, 400.0).lh(15.0))
                        .color(p.theme.text_secondary),
                ),
        )
        .child(
            row()
                .gap(7.0)
                .center_y()
                .child(el().size(6.0, 6.0).radius(3.0).fill(dot))
                .child(
                    text(state_text)
                        .font(TextStyle::new(11.5, 500.0).lh(15.0))
                        .color(p.theme.text_secondary),
                ),
        )
}

fn active_extra_none(s: &DashboardState) -> bool {
    s.snapshot.settings.selected_extra_language.is_none()
}

fn pack_installed_in_snap(s: &DashboardState, pack_id: &str) -> bool {
    s.snapshot
        .model_statuses
        .iter()
        .any(|m| m.id == pack_id && m.present)
}

fn lang_enabled_in_snap(s: &DashboardState, code: &str) -> bool {
    s.snapshot
        .settings
        .enabled_languages
        .iter()
        .any(|c| c.eq_ignore_ascii_case(code))
}

fn filter_catalog_languages(q: &str, region_filter: usize) -> Vec<&'static CatalogLanguage> {
    ALL_CATALOG_LANGUAGES
        .iter()
        .filter(|cat| {
            match region_filter {
                1 => cat.group == LanguageGroup::IndianRegional || cat.group == LanguageGroup::DefaultThree,
                2 => cat.group == LanguageGroup::Global,
                _ => true,
            }
        })
        .filter(|cat| {
            if q.is_empty() {
                return true;
            }
            cat.title.to_lowercase().contains(q)
                || cat.native.to_lowercase().contains(q)
                || cat.code.to_lowercase().contains(q)
        })
        .collect()
}

fn build_modal_catalog_grid(
    s: &DashboardState,
    p: &WinFlowPalette,
    kit: &Kit,
    q: &str,
    visible_count: &mut usize,
) -> El {
    let matches = filter_catalog_languages(q, s.language_region_filter);
    *visible_count = matches.len();
    let mut list = col()
        .key("modal-catalog-scroll")
        .w_full()
        .max_h(260.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .gap(8.0);

    for chunk in matches.chunks(2) {
        let mut r = row().w_full().gap(8.0);
        for &cat in chunk {
            r = r.child(catalog_lang_tile(s, p, kit, cat));
        }
        if chunk.len() == 1 {
            r = r.child(el().grow(1.0).min_w(0.0));
        }
        list = list.child(r);
    }
    list
}

fn build_catalog_explorer_section(
    s: &DashboardState,
    p: &WinFlowPalette,
    kit: &Kit,
) -> El {
    let q = s.language_search.text.trim().to_lowercase();
    let expanded = s.show_all_languages || !q.is_empty();

    let extra_active: Vec<&'static CatalogLanguage> = ALL_CATALOG_LANGUAGES
        .iter()
        .filter(|c| c.group != LanguageGroup::DefaultThree)
        .filter(|c| {
            lang_enabled_in_snap(s, c.code)
                || s.snapshot
                    .settings
                    .selected_extra_language
                    .as_deref()
                    .is_some_and(|x| x.eq_ignore_ascii_case(c.code))
        })
        .collect();

    let header = row()
        .w_full()
        .center_y()
        .justify_between()
        .gap(space::S3)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text("Add Indian regional or global offline languages")
                        .font(TextStyle::new(13.5, 500.0).lh(18.0))
                        .color(p.theme.text),
                )
                .child(
                    text("Marathi, Tamil, Telugu, Gujarati, Bengali, Russian, French, Japanese, and 60+ more")
                        .font(TextStyle::new(11.5, 400.0).lh(15.0))
                        .color(p.theme.text_secondary),
                ),
        )
        .child(
            Button::new(if expanded { "Collapse" } else { "Browse 70+" })
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut DashboardState| {
                    s.show_all_languages = !s.show_all_languages;
                })
                .build(kit),
        );

    let mut container = surface_card(p, "all-languages-explorer")
        .padding(16.0)
        .gap(12.0)
        .child(header);

    if !extra_active.is_empty() && !expanded {
        let mut active_strip = row().w_full().gap(8.0);
        for cat in extra_active.iter().take(4) {
            let is_override = s
                .snapshot
                .settings
                .selected_extra_language
                .as_deref()
                .is_some_and(|x| x.eq_ignore_ascii_case(cat.code));
            let is_on = lang_enabled_in_snap(s, cat.code);
            let code_own = cat.code.to_owned();
            active_strip = active_strip.child(
                row()
                    .key(format!("extra-pill-{}", cat.code))
                    .px(10.0)
                    .py(6.0)
                    .gap(6.0)
                    .center_y()
                    .radius(radii::PANEL)
                    .continuous_corners()
                    .fill(if is_on || is_override {
                        p.accent_soft
                    } else {
                        p.surface_subtle
                    })
                    .border(
                        1.0,
                        if is_on || is_override {
                            p.accent
                        } else {
                            p.hairline
                        },
                    )
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut DashboardState| {
                        s.send(AppCommand::ToggleEnabledLanguage {
                            code: code_own.clone(),
                        });
                    })
                    .child(
                        text(format!("{} · {}", cat.title, cat.native))
                            .font(TextStyle::new(12.0, 500.0).lh(15.0))
                            .color(p.theme.text),
                    ),
            );
        }
        container = container.child(active_strip);
    }

    if expanded {
        let filter_seg =
            SegmentedControl::new(&["All", "India", "Global"], Some(s.language_region_filter))
                .fit()
                .on_pick(|s: &mut DashboardState, idx, _| {
                    s.language_region_filter = idx;
                })
                .build(kit);

        let search_row = row()
            .w_full()
            .gap(space::S2)
            .center_y()
            .child(
                el().grow(1.0).min_w(0.0).child(
                    TextInput::new(&s.language_search)
                        .leading_icon(&ICON_SEARCH)
                        .placeholder("Search Tamil, Marathi, Russian, French, Japanese...")
                        .clear_button()
                        .width(None)
                        .on_edit(|s: &mut DashboardState| &mut s.language_search)
                        .build(kit),
                ),
            )
            .child(filter_seg);

        container = container.child(search_row);

        let matches = filter_catalog_languages(&q, s.language_region_filter);
        if matches.is_empty() {
            container = container.child(
                text("No matching language found.")
                    .font(TextStyle::new(12.5, 400.0).lh(16.0))
                    .color(p.theme.text_secondary),
            );
        } else {
            let mut grid = col().w_full().gap(8.0);
            for chunk in matches.chunks(3) {
                let mut r = row().w_full().gap(8.0);
                for &cat in chunk {
                    r = r.child(catalog_lang_tile(s, p, kit, cat));
                }
                for _ in chunk.len()..3 {
                    r = r.child(el().grow(1.0).min_w(0.0));
                }
                grid = grid.child(r);
            }
            container = container.child(grid);
        }
    }

    container
}

fn catalog_lang_tile(
    s: &DashboardState,
    p: &WinFlowPalette,
    kit: &Kit,
    cat: &'static CatalogLanguage,
) -> El {
    let installed = pack_installed_in_snap(s, cat.pack_id);
    let enabled = lang_enabled_in_snap(s, cat.code);
    let is_override = s
        .snapshot
        .settings
        .selected_extra_language
        .as_deref()
        .is_some_and(|x| x.eq_ignore_ascii_case(cat.code));
    let pack = pack_by_id(cat.pack_id);
    let size_text = if installed {
        if (cat.pack_id == "asr-hi" && cat.code != "hi-Deva" && cat.code != "hi")
            || (cat.pack_id == "asr-en" && cat.code != "en")
        {
            "0 MB · Shared".to_owned()
        } else {
            "Installed".to_owned()
        }
    } else if let Some(art) = pack {
        format_mib(art.compressed_bytes)
    } else {
        "Pack".to_owned()
    };

    let code_toggle = cat.code.to_owned();
    let code_only = cat.code.to_owned();
    let code_dl = cat.code.to_owned();
    let pack_id_del = cat.pack_id.to_owned();
    let can_uninstall = installed
        && !matches!(cat.pack_id, "asr-en" | "asr-hi")
        && !s.snapshot.downloading_models;

    let action_row = if installed {
        let mut r = row().w_full().center_y().justify_between().gap(4.0).child(
            Button::new(if enabled { "Active" } else { "Enable" })
                .variant(if enabled {
                    ButtonVariant::Outline
                } else {
                    ButtonVariant::Contrast
                })
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut DashboardState| {
                    s.send(AppCommand::ToggleEnabledLanguage {
                        code: code_toggle.clone(),
                    });
                })
                .build(kit),
        );
        let mut sub = row().gap(4.0).center_y().child(
            Button::new(if is_override { "Locked" } else { "Use only" })
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut DashboardState| {
                    let next = if s
                        .snapshot
                        .settings
                        .selected_extra_language
                        .as_deref()
                        .is_some_and(|x| x.eq_ignore_ascii_case(&code_only))
                    {
                        None
                    } else {
                        Some(code_only.clone())
                    };
                    s.send(AppCommand::SetExplicitExtraLanguage(next));
                })
                .build(kit),
        );
        if can_uninstall {
            sub = sub.child(
                el().role("button")
                    .label(format!("Uninstall {} pack", cat.title))
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .size(24.0, 24.0)
                    .radius(6.0)
                    .center()
                    .hover(p.theme.hover)
                    .on_press(move |s: &mut DashboardState| {
                        s.send(AppCommand::UninstallPack {
                            pack_id: pack_id_del.clone(),
                        });
                    })
                    .child(icon(&ICON_TRASH, 12.0).color(p.theme.text_secondary)),
            );
        }
        r = r.child(sub);
        r
    } else {
        row().w_full().center_y().justify_between().child(
            Button::new(if s.snapshot.downloading_models {
                "Wait..."
            } else {
                "Download"
            })
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Small)
            .disabled(s.snapshot.downloading_models)
            .on_press(move |s: &mut DashboardState| {
                s.send(AppCommand::DownloadLanguagePack {
                    code: code_dl.clone(),
                });
            })
            .build(kit),
        )
    };

    col()
        .key(format!("cat-{}", cat.code))
        .grow(1.0)
        .min_w(0.0)
        .padding(12.0)
        .gap(6.0)
        .radius(radii::PANEL)
        .continuous_corners()
        .fill(if enabled || is_override {
            p.accent_soft
        } else {
            p.surface
        })
        .border(
            if is_override || enabled { 1.4 } else { 1.0 },
            if is_override || enabled {
                p.accent
            } else {
                p.hairline
            },
        )
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    text(cat.title)
                        .font(TextStyle::new(13.0, 600.0).lh(17.0))
                        .color(p.theme.text),
                )
                .child(
                    text(size_text)
                        .font(TextStyle::new(10.5, 500.0).lh(14.0))
                        .color(if installed {
                            p.success
                        } else {
                            p.theme.text_secondary
                        }),
                ),
        )
        .child(
            text(cat.native)
                .font(TextStyle::new(11.5, 400.0).lh(15.0))
                .color(p.theme.text_secondary)
                .truncate(),
        )
        .child(action_row)
}
