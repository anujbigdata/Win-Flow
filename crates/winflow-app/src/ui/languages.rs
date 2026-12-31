//! Languages view & Screenshot-2-style Liquid Glass Manage Languages modal
//! strictly presenting Win-Flow's 3 offline languages (English, Hindi, Hinglish).

use rune::tok::space;
use rune::{Cursor, El, ScrollSpec, TextStyle, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Kit, SegmentedControl, Switch, TextInput,
};
use winflow_asr::ModelsLoadState;
use winflow_core::{HinglishScript, LanguageMode};

use crate::bridge::{AppCommand, ModelFileStatus};
use crate::theme::{
    ICON_CHECK, ICON_CLOSE, ICON_DOWNLOAD, ICON_MINUS, ICON_SEARCH, WinFlowPalette, radii,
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
        native_subtitle: "English",
        model_tag: "en-ru-uk · ~33.4 MiB",
        summary: "Pure English + EOU punctuation",
    },
    ThreeLangSpec {
        mode: LanguageMode::Hindi,
        title: "Hindi",
        native_subtitle: "हिन्दी · Devanagari",
        model_tag: "hi-mr-ur · ~31.8 MiB",
        summary: "Pure Devanagari script (।)",
    },
    ThreeLangSpec {
        mode: LanguageMode::Hinglish,
        title: "Hinglish",
        native_subtitle: "Hinglish · Mixed",
        model_tag: "hi-mr-ur · Shared",
        summary: "Mixed Hindi + inline English",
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
                .gap(3.0)
                .child(
                    text("Languages")
                        .font(TextStyle::new(20.0, 600.0).lh(25.0))
                        .color(p.theme.text),
                )
                .child(
                    text("Select from Win-Flow's 3 offline languages — Auto mode activates all 3.")
                        .font(TextStyle::new(12.5, 400.0).lh(17.0))
                        .color(p.theme.text_secondary)
                        .wrap()
                        .w_full(),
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
        .placeholder("Filter English, Hindi, or Hinglish...")
        .clear_button()
        .width(None)
        .on_edit(|s: &mut DashboardState| &mut s.language_search)
        .build(kit);

    let mut cards_grid = row().key("lang-modal-3-grid").w_full().gap(10.0);
    let mut visible_count = 0usize;
    for spec in &THREE_LANGUAGES {
        if !q.is_empty()
            && !spec.title.to_lowercase().contains(&q)
            && !spec.native_subtitle.to_lowercase().contains(&q)
            && !spec.summary.to_lowercase().contains(&q)
        {
            continue;
        }
        visible_count += 1;
        let card_selected = is_auto || active == spec.mode;
        cards_grid = cards_grid.child(modal_lang_card(p, spec, card_selected, is_auto));
    }

    let left_col = col()
        .key("lang-modal-left")
        .grow(1.45)
        .min_w(0.0)
        .gap(12.0)
        .child(search_input)
        .child(if visible_count == 0 {
            surface_card(p, "lang-search-empty")
                .py(20.0)
                .child(
                    text("No matching language — clear the filter to see English, Hindi, and Hinglish.")
                        .font(TextStyle::new(12.5, 400.0).lh(17.0))
                        .color(p.theme.text_secondary)
                        .wrap(),
                )
        } else {
            cards_grid
        })
        .child(modal_script_bar(s, p, kit));

    let mut selected_col = col()
        .key("lang-modal-right")
        .grow(0.85)
        .min_w(210.0)
        .padding(14.0)
        .gap(10.0)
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
                    text("Active Mode")
                        .font(TextStyle::new(12.5, 600.0).lh(16.0))
                        .color(p.theme.text),
                )
                .child(
                    text(if is_auto { "3 / 3" } else { "1 / 3" })
                        .font(TextStyle::new(11.5, 600.0).lh(14.0))
                        .color(p.accent),
                ),
        );

    for spec in &THREE_LANGUAGES {
        let on = is_auto || active == spec.mode;
        if on {
            let mode_to_drop = spec.mode;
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
                            .color(p.theme.text)
                            .truncate(),
                    )
                    .child(
                        el().role("button")
                            .label(format!("Switch away from {}", spec.title))
                            .focusable(true)
                            .cursor(Cursor::Pointer)
                            .size(22.0, 22.0)
                            .radius(11.0)
                            .center()
                            .hover(p.theme.hover)
                            .on_press(move |s: &mut DashboardState| {
                                let fallback = if is_auto {
                                    match mode_to_drop {
                                        LanguageMode::English => LanguageMode::Hinglish,
                                        _ => LanguageMode::English,
                                    }
                                } else {
                                    LanguageMode::Auto
                                };
                                s.send(AppCommand::SetLanguage(fallback));
                            })
                            .child(icon(&ICON_MINUS, 11.0).color(p.theme.text_secondary)),
                    ),
            );
        }
    }

    selected_col = selected_col
        .child(hairline(p, "modal-sel-sep"))
        .child(
            text(if is_auto {
                "Auto Mode routes English turns to en-ru-uk and Hindi or Hinglish speech to hi-mr-ur."
            } else {
                "Single manual lock disables cross-language routing and keeps one engine active."
            })
            .font(TextStyle::new(11.5, 400.0).lh(15.5))
            .color(p.theme.text_secondary)
            .wrap()
            .w_full(),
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
                    "Download selective pack (~68.5 MiB)".to_owned()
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
                .color(p.theme.text_secondary)
                .truncate(),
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

/// Dedicated full-page Languages view with behavior switches and selective 5-file pack status.
pub(crate) fn view(s: &DashboardState, p: &WinFlowPalette, kit: &Kit) -> El {
    let active_lang = s.snapshot.settings.language;

    let auto_card = auto_language_card(p, active_lang == LanguageMode::Auto);

    let mut manual_cards = row().key("manual-language-cards").w_full().gap(space::S3);
    for spec in &THREE_LANGUAGES {
        manual_cards = manual_cards.child(language_card(
            p,
            spec,
            active_lang == spec.mode,
        ));
    }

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
            "Hindi / Hinglish script",
            "Devanagari + English mixes scripts naturally; Romanized Latin converts Devanagari into Latin.",
            script_control,
        ))
        .child(hairline(p, "sep-lang-1"))
        .child(setting_toggle_row(
            p,
            kit,
            "auto-lid-switch",
            "Smart English routing (TinyLID)",
            "Routes pure English turns to en-ru-uk and Hindi or Hinglish speech to hi-mr-ur.",
            s.snapshot.settings.auto_lid_in_hinglish,
            |s| s.update_settings(|cfg| cfg.auto_lid_in_hinglish = !cfg.auto_lid_in_hinglish),
        ))
        .child(hairline(p, "sep-lang-2"))
        .child(setting_toggle_row(
            p,
            kit,
            "low-ram-switch",
            "Low RAM mode",
            "Unloads inactive model packs between sessions when using a single manual language.",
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
                                text("Selective 3-language model pack (~68.5 MiB compressed)")
                                    .font(TextStyle::new(13.5, 500.0).lh(18.0))
                                    .color(p.theme.text),
                            ),
                    )
                    .child(
                        text(s.snapshot.models_dir.clone())
                            .font(TextStyle::new(11.5, 400.0).lh(15.0))
                            .color(p.theme.text_secondary),
                    ),
            )
            .child(
                row()
                    .gap(space::S2)
                    .center_y()
                    .child(model_pill)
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

    col()
        .key("languages-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .px(32.0)
        .py(28.0)
        .child(
            page_column("languages-col")
                .child(page_header(
                    p,
                    "Languages",
                    "Win-Flow focuses strictly on English, Hindi, and Hinglish using 5 selective TinyASR files.",
                ))
                .child(auto_card)
                .child(
                    col()
                        .gap(space::S2)
                        .child(section_kicker(p, "Manual Single-Language Override"))
                        .child(manual_cards),
                )
                .child(
                    col()
                        .gap(space::S2)
                        .child(section_kicker(p, "Transcription Behavior"))
                        .child(behavior_card),
                )
                .child(
                    col()
                        .gap(space::S2)
                        .child(section_kicker(p, "Selective Offline Models"))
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

fn auto_language_card(p: &WinFlowPalette, selected: bool) -> El {
    let status_meta = if selected {
        row()
            .gap(5.0)
            .center_y()
            .child(icon(&ICON_CHECK, 13.0).color(p.accent))
            .child(
                text("Active · EN · HI · HING")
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
                            text("Auto Mode — English, Hindi & Hinglish")
                                .font(TextStyle::new(14.5, 600.0).lh(20.0))
                                .color(p.theme.text),
                        ),
                )
                .child(status_meta),
        )
        .child(
            text("Speak any of the three languages — or switch mid-sentence. Silero VAD + TinyLID route English to en-ru-uk and Hindi or Hinglish to hi-mr-ur.")
                .font(TextStyle::new(12.5, 400.0).lh(17.0))
                .color(p.theme.text_secondary)
                .wrap()
                .w_full(),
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

fn model_file_row(item: &ModelFileStatus, p: &WinFlowPalette) -> El {
    let role_desc = match item.id {
        "asr-en" => "English encoder/decoder + EOU head",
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
