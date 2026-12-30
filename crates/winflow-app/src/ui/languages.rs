//! Languages & Selective Offline Models page: clean Auto multi-language mode,
//! quiet manual language overrides, behavior toggles, and 5-file integrity view.

use rune::tok::{radius, space};
use rune::{El, ScrollSpec, TextStyle, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, SegmentedControl};
use winflow_asr::ModelsLoadState;
use winflow_core::{HinglishScript, LanguageMode};

use crate::bridge::{AppCommand, ModelFileStatus};
use crate::theme::{ICON_CHECK, WinFlowPalette};
use crate::ui::dashboard::DashboardState;
use crate::ui::widgets::{
    format_mib, grouped_card, hairline, page_column, page_header, section_kicker, setting_row,
    setting_toggle_row, status_pill,
};

pub(crate) fn view(s: &DashboardState, p: &WinFlowPalette, kit: &Kit) -> El {
    let active_lang = s.snapshot.settings.language;

    let auto_card = auto_language_card(p, active_lang == LanguageMode::Auto);

    let manual_cards = row()
        .key("manual-language-cards")
        .w_full()
        .gap(space::S3)
        .child(language_card(
            p,
            "lang-en",
            LanguageMode::English,
            "English",
            "en-ru-uk · en",
            "Pure English + EOU head",
            active_lang == LanguageMode::English,
        ))
        .child(language_card(
            p,
            "lang-hi",
            LanguageMode::Hindi,
            "Hindi · हिन्दी",
            "hi-mr-ur · hi-Deva",
            "Pure Devanagari output (।)",
            active_lang == LanguageMode::Hindi,
        ))
        .child(language_card(
            p,
            "lang-hinglish",
            LanguageMode::Hinglish,
            "Hinglish",
            "hi-mr-ur · hi",
            "Mixed Hindi + inline English",
            active_lang == LanguageMode::Hinglish,
        ));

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
            ModelsLoadState::Ready { .. } => status_pill(
                p.success,
                "5 / 5 Ready".to_owned(),
                p.surface_subtle,
                p.theme.text,
            ),
            ModelsLoadState::Loading => status_pill(
                p.accent,
                "Loading".to_owned(),
                p.accent_soft,
                p.accent,
            ),
            ModelsLoadState::Error(_) => status_pill(
                p.danger,
                "Load error".to_owned(),
                p.surface_subtle,
                p.danger,
            ),
            ModelsLoadState::Missing { .. } => status_pill(
                p.warning,
                "Missing".to_owned(),
                p.surface_subtle,
                p.warning,
            ),
        }
    } else {
        status_pill(
            p.warning,
            format!("{missing_count} / 5 missing"),
            p.surface_subtle,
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
                        text("Selective model pack (~68.5 MiB compressed)")
                            .font(TextStyle::new(13.5, 500.0).lh(18.0))
                            .color(p.theme.text),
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

    if let Some(dl_status) = &s.snapshot.download_status {
        models_card = models_card.child(hairline(p, "model-dl-sep")).child(
            row().w_full().py(8.0).child(
                text(dl_status.clone())
                    .font(TextStyle::new(12.0, 500.0).lh(16.0))
                    .color(p.accent),
            ),
        );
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
                    "Auto mode keeps English, Hindi, and Hinglish active together using 5 selective TinyASR files.",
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

    col()
        .key("lang-auto")
        .role("button")
        .label("Auto: English, Hindi, and Hinglish")
        .focusable(true)
        .w_full()
        .padding(16.0)
        .gap(6.0)
        .radius(radius::LG)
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

fn language_card(
    p: &WinFlowPalette,
    key: &'static str,
    mode: LanguageMode,
    title: &str,
    model_tag: &str,
    summary: &str,
    selected: bool,
) -> El {
    col()
        .key(key)
        .role("button")
        .label(title)
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .padding(14.0)
        .gap(4.0)
        .radius(radius::LG)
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
                    text(title.to_owned())
                        .font(TextStyle::new(13.5, 600.0).lh(18.0))
                        .color(p.theme.text),
                )
                .child(radio_dot(p, selected)),
        )
        .child(
            text(model_tag.to_owned())
                .font(TextStyle::new(11.5, 500.0).lh(15.0))
                .color(if selected {
                    p.accent
                } else {
                    p.theme.text_secondary
                }),
        )
        .child(
            text(summary.to_owned())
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
