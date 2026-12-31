//! Guided 4-step First-Run Onboarding Wizard:
//! Welcome -> 3-Language Selection -> Streaming Download Manager -> Mic & CapsLock Quick Test.

use rune::tok::space;
use rune::{
    Cursor, El, ScrollSpec, Spring, SystemMaterial, TextStyle, col, el, icon, row, text,
};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};
use winflow_asr::catalog::artifacts_for_languages;
use winflow_core::LanguageMode;

use crate::bridge::AppCommand;
use crate::downloader::{ModelDownloadPhase, format_speed};
use crate::theme::{
    ICON_ALERT, ICON_ARROW_RIGHT, ICON_CHECK, ICON_DOWNLOAD, ICON_GLOBE, ICON_KEYBOARD, ICON_MIC,
    ICON_REFRESH, ICON_SHIELD, ICON_WAVE, WinFlowPalette, radii,
};
use crate::ui::dashboard::DashboardState;
use crate::ui::widgets::{
    GlassTier, apply_glass_surface, apply_window_glass_material, format_mib, hairline,
    inline_keycap, primary_pill_cta, status_pill, surface_card,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum OnboardingStep {
    #[default]
    Welcome,
    SelectLanguages,
    DownloadModels,
    MicAndTest,
}

impl OnboardingStep {
    const fn index(self) -> usize {
        match self {
            Self::Welcome => 0,
            Self::SelectLanguages => 1,
            Self::DownloadModels => 2,
            Self::MicAndTest => 3,
        }
    }
}

pub(crate) fn preferred_language_mode(english: bool, hindi: bool, hinglish: bool) -> LanguageMode {
    match (english, hindi, hinglish) {
        (true, true, _) | (true, false, true) => LanguageMode::Auto,
        (true, false, false) => LanguageMode::English,
        (false, true, false) => LanguageMode::Hindi,
        (false, _, true) => LanguageMode::Hinglish,
        (false, false, false) => LanguageMode::English,
    }
}

pub(crate) fn view(s: &DashboardState, p: &WinFlowPalette, kit: &Kit) -> El {
    let top_bar = row()
        .key("onb-top-bar")
        .w_full()
        .h(56.0)
        .px(28.0)
        .center_y()
        .justify_between()
        .child(
            row()
                .gap(10.0)
                .center_y()
                .child(
                    el().size(30.0, 30.0)
                        .radius(9.0)
                        .continuous_corners()
                        .center()
                        .fill(p.accent_soft)
                        .child(icon(&ICON_WAVE, 15.0).color(p.accent)),
                )
                .child(
                    text("Win-Flow Setup")
                        .font(TextStyle::new(14.5, 600.0).lh(18.0))
                        .color(p.theme.text),
                ),
        )
        .child(step_pills(p, s.onb_step))
        .child(
            Button::new("Skip setup")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .disabled(s.snapshot.downloading_models)
                .on_press(|s: &mut DashboardState| {
                    let lang = preferred_language_mode(s.onb_english, s.onb_hindi, s.onb_hinglish);
                    s.show_onboarding = false;
                    s.send(AppCommand::CompleteOnboarding { language: lang });
                })
                .build(kit),
        );

    let stage_content = match s.onb_step {
        OnboardingStep::Welcome => step_welcome(s, p),
        OnboardingStep::SelectLanguages => step_select_languages(s, p, kit),
        OnboardingStep::DownloadModels => step_download_models(s, p, kit),
        OnboardingStep::MicAndTest => step_mic_and_test(s, p, kit),
    };

    let stage_card = apply_glass_surface(
        col()
            .key("onb-stage-card")
            .w_full()
            .max_w(720.0)
            .padding(28.0)
            .gap(20.0),
        p,
        GlassTier::Modal,
        radii::MODAL_OUTER,
    )
    .child(stage_content);

    let root = col()
        .key("onboarding-root")
        .w_full()
        .h_full()
        .child(top_bar)
        .child(el().w_full().h(1.0).fill(p.hairline).a11y_hidden())
        .child(
            col()
                .key("onb-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .px(28.0)
                .py(28.0)
                .items_center()
                .child(stage_card),
        );

    apply_window_glass_material(root, p, SystemMaterial::Sidebar, GlassTier::Sidebar)
}

fn step_pills(p: &WinFlowPalette, active: OnboardingStep) -> El {
    let steps = ["Welcome", "Languages", "Download", "Quick Test"];
    let active_idx = active.index();
    let mut bar = row().key("onb-step-pills").gap(8.0).center_y();

    for (idx, label) in steps.into_iter().enumerate() {
        let is_done = idx < active_idx;
        let is_curr = idx == active_idx;

        let pill_bg = if is_curr {
            p.accent_soft
        } else if is_done {
            p.success_soft
        } else {
            p.surface_subtle
        };
        let pill_fg = if is_curr {
            p.accent
        } else if is_done {
            p.success
        } else {
            p.theme.text_secondary
        };

        bar = bar.child(
            row()
                .key(format!("onb-step-{idx}"))
                .h(26.0)
                .px(10.0)
                .gap(5.0)
                .center_y()
                .radius(radii::PILL)
                .continuous_corners()
                .fill(pill_bg)
                .child(if is_done {
                    icon(&ICON_CHECK, 11.0).color(pill_fg)
                } else {
                    text(format!("{}.", idx + 1))
                        .font(TextStyle::new(11.0, 600.0).lh(13.0))
                        .color(pill_fg)
                })
                .child(
                    text(label)
                        .font(TextStyle::new(11.5, if is_curr { 600.0 } else { 500.0 }).lh(14.0))
                        .color(pill_fg),
                ),
        );
    }
    bar
}

fn step_welcome(_s: &DashboardState, p: &WinFlowPalette) -> El {
    let highlights = row()
        .key("onb-welcome-tiles")
        .w_full()
        .gap(12.0)
        .child(feature_tile(
            p,
            "tile-privacy",
            &ICON_SHIELD,
            "100% Offline Privacy",
            "Speech recognition stays locally on your Windows PC — zero cloud uploads or accounts.",
        ))
        .child(feature_tile(
            p,
            "tile-caps",
            &ICON_KEYBOARD,
            "Instant CapsLock",
            "Hold for push-to-talk, tap for hands-free, or auto-copy when no field is focused.",
        ))
        .child(feature_tile(
            p,
            "tile-langs",
            &ICON_GLOBE,
            "3 Focused Languages",
            "English, Hindi (देवनागरी), and Hinglish run cleanly with selective ~68.5 MiB weights.",
        ));

    col()
        .key("onb-welcome")
        .w_full()
        .gap(20.0)
        .child(
            col()
                .gap(8.0)
                .child(status_pill(
                    p.success,
                    "100% Open Source & Local".to_owned(),
                    p.success_soft,
                    p.success,
                ))
                .child(
                    text("Speak naturally anywhere on Windows.")
                        .font(TextStyle::new(26.0, 700.0).lh(32.0))
                        .color(p.theme.text),
                )
                .child(
                    text("Let's choose your offline languages, fetch the tiny verified speech pack, and verify your microphone in under a minute.")
                        .font(TextStyle::new(13.5, 400.0).lh(19.0))
                        .color(p.theme.text_secondary)
                        .wrap()
                        .w_full(),
                ),
        )
        .child(highlights)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    text("Models are verified by SHA-256 checksums before unpacking.")
                        .font(TextStyle::new(12.0, 400.0).lh(16.0))
                        .color(p.theme.text_secondary),
                )
                .child(primary_pill_cta(p, "onb-welcome-next", "Get Started", |s| {
                    s.onb_step = OnboardingStep::SelectLanguages;
                })),
        )
}

fn feature_tile(
    p: &WinFlowPalette,
    key: &'static str,
    glyph: &'static rune::Icon,
    title: &str,
    desc: &str,
) -> El {
    surface_card(p, key)
        .grow(1.0)
        .min_w(0.0)
        .padding(14.0)
        .gap(8.0)
        .child(
            el().size(28.0, 28.0)
                .radius(8.0)
                .continuous_corners()
                .center()
                .fill(p.accent_soft)
                .child(icon(glyph, 14.0).color(p.accent)),
        )
        .child(
            text(title.to_owned())
                .font(TextStyle::new(13.0, 600.0).lh(17.0))
                .color(p.theme.text),
        )
        .child(
            text(desc.to_owned())
                .font(TextStyle::new(11.5, 400.0).lh(16.0))
                .color(p.theme.text_secondary)
                .wrap()
                .w_full(),
        )
}

fn step_select_languages(s: &DashboardState, p: &WinFlowPalette, kit: &Kit) -> El {
    let any_selected = s.onb_english || s.onb_hindi || s.onb_hinglish;
    let artifacts = artifacts_for_languages(s.onb_english, s.onb_hindi, s.onb_hinglish);
    let total_dl_bytes: u64 = artifacts
        .iter()
        .filter(|art| {
            !s.snapshot
                .model_statuses
                .iter()
                .any(|m| m.id == art.id && m.present)
        })
        .map(|a| a.compressed_bytes)
        .sum();
    let full_pack_bytes: u64 = artifacts.iter().map(|a| a.compressed_bytes).sum();

    let cards = row()
        .key("onb-lang-3-grid")
        .w_full()
        .gap(12.0)
        .child(select_lang_card(
            p,
            "onb-lang-en",
            "English",
            "US & Global English",
            "~31.9 MiB model",
            "Fast streaming English with smart punctuation.",
            s.onb_english,
            |s| s.onb_english = !s.onb_english,
        ))
        .child(select_lang_card(
            p,
            "onb-lang-hi",
            "Hindi · हिन्दी",
            "Devanagari Script (।)",
            "~30.4 MiB model",
            "Clean Hindi dictation in standard Devanagari.",
            s.onb_hindi,
            |s| s.onb_hindi = !s.onb_hindi,
        ))
        .child(select_lang_card(
            p,
            "onb-lang-hinglish",
            "Hinglish",
            "Mixed Hindi + English",
            "Shares Hindi model",
            "Mix Hindi and inline English words naturally.",
            s.onb_hinglish,
            |s| s.onb_hinglish = !s.onb_hinglish,
        ));

    let shared_summary = surface_card(p, "onb-lang-summary")
        .padding(14.0)
        .gap(8.0)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    text(if any_selected {
                        format!(
                            "Selected mode: {}",
                            preferred_language_mode(s.onb_english, s.onb_hindi, s.onb_hinglish)
                                .display_name()
                        )
                    } else {
                        "Select at least one language to continue".to_owned()
                    })
                    .font(TextStyle::new(13.0, 600.0).lh(17.0))
                    .color(if any_selected { p.theme.text } else { p.warning }),
                )
                .child(
                    Button::new("Select All 3 (Recommended)")
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut DashboardState| {
                            s.onb_english = true;
                            s.onb_hindi = true;
                            s.onb_hinglish = true;
                        })
                        .build(kit),
                ),
        )
        .child(
            text(if !any_selected {
                "Pick English, Hindi, or Hinglish above (you can customize anytime in Settings)."
                    .to_owned()
            } else if total_dl_bytes == 0 {
                format!(
                    "All {} required offline files ({}) are already installed and verified.",
                    artifacts.len(),
                    format_mib(full_pack_bytes)
                )
            } else {
                format!(
                    "Includes core VAD + punctuation ({} files, {} download needed).",
                    artifacts.len(),
                    format_mib(total_dl_bytes)
                )
            })
            .font(TextStyle::new(12.0, 400.0).lh(16.0))
            .color(p.theme.text_secondary)
            .wrap()
            .w_full(),
        );

    let next_label = if total_dl_bytes == 0 && any_selected {
        "Verified · Continue".to_owned()
    } else {
        format!("Download ({})", format_mib(total_dl_bytes))
    };

    let next_btn = if any_selected {
        primary_pill_cta(p, "onb-lang-next", &next_label, move |s| {
            let lang = preferred_language_mode(s.onb_english, s.onb_hindi, s.onb_hinglish);
            s.update_settings(|c| c.language = lang);
            s.onb_step = OnboardingStep::DownloadModels;
            if total_dl_bytes > 0 {
                s.send(AppCommand::DownloadSelectedModels {
                    english: s.onb_english,
                    hindi: s.onb_hindi,
                    hinglish: s.onb_hinglish,
                });
            }
        })
    } else {
        Button::new("Pick a Language")
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Regular)
            .disabled(true)
            .build(kit)
    };

    col()
        .key("onb-select-languages")
        .w_full()
        .gap(16.0)
        .child(
            col()
                .gap(4.0)
                .child(
                    text("Choose your languages")
                        .font(TextStyle::new(21.0, 600.0).lh(26.0))
                        .color(p.theme.text),
                )
                .child(
                    text("Select any combination of Win-Flow's 3 offline languages. Only needed models will be downloaded.")
                        .font(TextStyle::new(13.0, 400.0).lh(18.0))
                        .color(p.theme.text_secondary)
                        .wrap()
                        .w_full(),
                ),
        )
        .child(cards)
        .child(shared_summary)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    Button::new("Back")
                        .variant(ButtonVariant::Outline)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut DashboardState| s.onb_step = OnboardingStep::Welcome)
                        .build(kit),
                )
                .child(next_btn),
        )
}

#[allow(clippy::too_many_arguments)]
fn select_lang_card(
    p: &WinFlowPalette,
    key: &'static str,
    title: &str,
    region: &str,
    size_tag: &str,
    desc: &str,
    checked: bool,
    on_toggle: impl Fn(&mut DashboardState) + 'static,
) -> El {
    let check_box = if checked {
        el().size(18.0, 18.0)
            .radius(5.0)
            .center()
            .fill(p.accent)
            .child(icon(&ICON_CHECK, 11.0).color(p.cta_fg))
    } else {
        el().size(18.0, 18.0)
            .radius(5.0)
            .border(1.4, p.hairline_strong)
    };

    surface_card(p, key)
        .role("button")
        .label(title)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .grow(1.0)
        .min_w(0.0)
        .padding(14.0)
        .gap(5.0)
        .fill(if checked { p.accent_soft } else { p.surface })
        .border(
            if checked { 1.6 } else { 1.0 },
            if checked { p.accent_ring } else { p.hairline },
        )
        .hover(p.theme.hover)
        .on_press(on_toggle)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    text(title.to_owned())
                        .font(TextStyle::new(14.0, 600.0).lh(18.0))
                        .color(p.theme.text),
                )
                .child(check_box),
        )
        .child(
            text(region.to_owned())
                .font(TextStyle::new(11.5, 500.0).lh(15.0))
                .color(if checked { p.accent } else { p.theme.text_secondary }),
        )
        .child(
            text(size_tag.to_owned())
                .font(TextStyle::new(11.0, 600.0).lh(14.0))
                .color(p.theme.text_secondary),
        )
        .child(
            text(desc.to_owned())
                .font(TextStyle::new(11.5, 400.0).lh(15.5))
                .color(p.theme.text_secondary)
                .wrap()
                .w_full(),
        )
}

fn step_download_models(s: &DashboardState, p: &WinFlowPalette, kit: &Kit) -> El {
    let selected = artifacts_for_languages(s.onb_english, s.onb_hindi, s.onb_hinglish);
    let all_selected_ready = selected.iter().all(|art| {
        s.snapshot
            .model_statuses
            .iter()
            .any(|m| m.id == art.id && m.present)
    });

    let done = s.snapshot.download_bytes_done;
    let total = s.snapshot.download_bytes_total.max(1);
    #[allow(clippy::cast_possible_truncation)]
    let pct = if all_selected_ready && !s.snapshot.downloading_models {
        100u8
    } else {
        ((done.saturating_mul(100)) / total).min(100) as u8
    };

    let speed_caption = if s.snapshot.downloading_models {
        format!(
            "{} / {} · {}",
            format_mib(done),
            format_mib(s.snapshot.download_bytes_total),
            format_speed(s.snapshot.download_speed_bps)
        )
    } else if all_selected_ready {
        "All selected files verified on disk".to_owned()
    } else {
        "Ready to stream verified archives".to_owned()
    };

    let progress_box = surface_card(p, "onb-dl-card")
        .padding(16.0)
        .gap(12.0)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(icon(&ICON_DOWNLOAD, 15.0).color(p.accent))
                        .child(
                            text(
                                s.snapshot
                                    .download_status
                                    .clone()
                                    .unwrap_or_else(|| "Preparing offline package...".to_owned()),
                            )
                            .font(TextStyle::new(13.0, 600.0).lh(17.0))
                            .color(p.theme.text),
                        ),
                )
                .child(
                    text(format!("{pct}%"))
                        .font(TextStyle::new(15.0, 700.0).lh(18.0))
                        .color(p.accent),
                ),
        )
        .child(
            el().key("onb-dl-track")
                .w_full()
                .h(8.0)
                .radius(4.0)
                .fill(p.surface_subtle)
                .border(1.0, p.hairline)
                .child(
                    el().key("onb-dl-fill")
                        .w_full()
                        .h_full()
                        .radius(4.0)
                        .origin(0.0, 0.5)
                        .fill(if s.snapshot.download_error.is_some() {
                            p.danger
                        } else if all_selected_ready {
                            p.success
                        } else {
                            p.accent
                        })
                        .live_w_frac(&*s.bridge.model_dl_progress()),
                ),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    text(speed_caption)
                        .font(TextStyle::new(12.0, 500.0).lh(15.0))
                        .color(p.theme.text_secondary),
                )
                .child(
                    text(s.snapshot.models_dir.clone())
                        .font(TextStyle::new(11.0, 400.0).lh(14.0))
                        .color(p.theme.text_secondary)
                        .truncate(),
                ),
        );

    let mut file_list = surface_card(p, "onb-dl-files").padding(14.0).gap(6.0);
    for (i, art) in selected.iter().enumerate() {
        if i > 0 {
            file_list = file_list.child(hairline(p, format!("onb-file-sep-{i}")));
        }
        let installed = s
            .snapshot
            .model_statuses
            .iter()
            .any(|m| m.id == art.id && m.present);
        let phase = s
            .snapshot
            .download_file_phases
            .iter()
            .find(|(id, _)| *id == art.id)
            .map(|(_, ph)| ph.clone());

        let status = if installed {
            status_pill(p.success, "Verified".to_owned(), p.success_soft, p.success)
        } else {
            match phase {
                Some(ModelDownloadPhase::Downloading { percent }) => status_pill(
                    p.accent,
                    format!("{percent}%"),
                    p.accent_soft,
                    p.accent,
                ),
                Some(ModelDownloadPhase::Verifying) => {
                    status_pill(p.accent, "Verifying...".to_owned(), p.accent_soft, p.accent)
                }
                Some(ModelDownloadPhase::Failed(_)) => {
                    status_pill(p.danger, "Failed".to_owned(), p.danger_soft, p.danger)
                }
                Some(ModelDownloadPhase::Installed) => {
                    status_pill(p.success, "Verified".to_owned(), p.success_soft, p.success)
                }
                Some(ModelDownloadPhase::Pending) | None => status_pill(
                    p.theme.text_secondary,
                    "Queued".to_owned(),
                    p.surface_subtle,
                    p.theme.text_secondary,
                ),
            }
        };

        file_list = file_list.child(
            row()
                .key(format!("onb-file-{}", art.id))
                .w_full()
                .py(4.0)
                .center_y()
                .justify_between()
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text(art.unpacked_filename.to_owned())
                                .font(TextStyle::new(12.5, 500.0).lh(16.0))
                                .color(p.theme.text),
                        )
                        .child(
                            text(format_mib(art.compressed_bytes))
                                .font(TextStyle::new(11.0, 400.0).lh(14.0))
                                .color(p.theme.text_secondary),
                        ),
                )
                .child(status),
        );
    }

    let mut content = col()
        .key("onb-download-step")
        .w_full()
        .gap(16.0)
        .child(
            col()
                .gap(4.0)
                .child(
                    text("Downloading selective offline models")
                        .font(TextStyle::new(21.0, 600.0).lh(26.0))
                        .color(p.theme.text),
                )
                .child(
                    text("Streamed directly via Rust TLS with constant-time SHA-256 verification and automatic partial cleanup.")
                        .font(TextStyle::new(13.0, 400.0).lh(18.0))
                        .color(p.theme.text_secondary)
                        .wrap()
                        .w_full(),
                ),
        )
        .child(progress_box)
        .child(file_list);

    if let Some(err) = &s.snapshot.download_error {
        content = content.child(
            surface_card(p, "onb-dl-error")
                .padding(14.0)
                .fill(p.danger_soft)
                .border(1.0, p.danger)
                .child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .center_y()
                        .child(icon(&ICON_ALERT, 16.0).color(p.danger))
                        .child(
                            col()
                                .grow(1.0)
                                .shrink()
                                .min_w(0.0)
                                .child(
                                    text(err.clone())
                                        .font(TextStyle::new(12.5, 500.0).lh(17.0))
                                        .color(p.theme.text)
                                        .wrap()
                                        .w_full(),
                                ),
                        ),
                ),
        );
    }

    let right_actions = if s.snapshot.downloading_models {
        row().gap(8.0).center_y().child(
            Button::new("Cancel Download")
                .variant(ButtonVariant::Danger)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut DashboardState| s.send(AppCommand::CancelModelDownload))
                .build(kit),
        )
    } else if all_selected_ready {
        row()
            .gap(8.0)
            .center_y()
            .child(primary_pill_cta(p, "onb-dl-next", "Continue to Quick Test", |s| {
                s.onb_step = OnboardingStep::MicAndTest;
            }))
    } else {
        row()
            .gap(8.0)
            .center_y()
            .child(
                Button::new("Skip for now")
                    .variant(ButtonVariant::GhostMuted)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut DashboardState| s.onb_step = OnboardingStep::MicAndTest)
                    .build(kit),
            )
            .child(
                Button::new("Retry Download")
                    .leading(icon(&ICON_REFRESH, 13.0))
                    .variant(ButtonVariant::Contrast)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut DashboardState| {
                        s.send(AppCommand::DownloadSelectedModels {
                            english: s.onb_english,
                            hindi: s.onb_hindi,
                            hinglish: s.onb_hinglish,
                        });
                    })
                    .build(kit),
            )
    };

    content.child(
        row()
            .w_full()
            .center_y()
            .justify_between()
            .child(
                Button::new("Back")
                    .variant(ButtonVariant::Outline)
                    .control_size(ControlSize::Regular)
                    .disabled(s.snapshot.downloading_models)
                    .on_press(|s: &mut DashboardState| {
                        s.onb_step = OnboardingStep::SelectLanguages;
                    })
                    .build(kit),
            )
            .child(right_actions),
    )
}

fn step_mic_and_test(s: &DashboardState, p: &WinFlowPalette, kit: &Kit) -> El {
    let mic_name = s
        .snapshot
        .settings
        .selected_mic_id
        .as_deref()
        .and_then(|id| s.snapshot.devices.iter().find(|d| d.id == id))
        .map(|d| d.name.clone())
        .or_else(|| {
            s.snapshot
                .devices
                .iter()
                .find(|d| d.is_default)
                .map(|d| format!("System Default ({})", d.name))
        })
        .unwrap_or_else(|| "System Default Microphone".to_owned());

    let mic_card = surface_card(p, "onb-mic-card")
        .padding(16.0)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(icon(&ICON_MIC, 15.0).color(if s.snapshot.mic_test_active {
                            p.accent
                        } else {
                            p.theme.text_secondary
                        }))
                        .child(
                            col()
                                .gap(2.0)
                                .child(
                                    text("Microphone check")
                                        .font(TextStyle::new(13.5, 600.0).lh(17.0))
                                        .color(p.theme.text),
                                )
                                .child(
                                    text(mic_name)
                                        .font(TextStyle::new(11.5, 400.0).lh(15.0))
                                        .color(p.theme.text_secondary),
                                ),
                        ),
                )
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            Button::new(if s.snapshot.mic_test_active {
                                "Stop Test"
                            } else {
                                "Test Mic"
                            })
                            .variant(if s.snapshot.mic_test_active {
                                ButtonVariant::Danger
                            } else {
                                ButtonVariant::Outline
                            })
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut DashboardState| s.send(AppCommand::ToggleMicTest))
                            .build(kit),
                        )
                        .child(
                            Button::new("Refresh")
                                .variant(ButtonVariant::GhostMuted)
                                .control_size(ControlSize::Small)
                                .on_press(|s: &mut DashboardState| {
                                    s.send(AppCommand::RefreshDevices)
                                })
                                .build(kit),
                        ),
                ),
        )
        .child(
            el().key("onb-mic-track")
                .w_full()
                .h(7.0)
                .radius(3.5)
                .fill(p.surface_subtle)
                .border(1.0, p.hairline)
                .child(
                    el().key("onb-mic-fill")
                        .w_full()
                        .h_full()
                        .radius(3.5)
                        .origin(0.0, 0.5)
                        .fill(p.accent)
                        .live_w_frac(
                            s.bridge
                                .mic_test_level()
                                .smooth(Spring::new(0.10, 0.0)),
                        ),
                ),
        );

    let caps_ready = s.snapshot.caps_test_detected;
    let caps_status = if caps_ready {
        status_pill(
            p.success,
            "CapsLock Trigger Verified ✓".to_owned(),
            p.success_soft,
            p.success,
        )
    } else {
        status_pill(
            p.accent,
            "Press CapsLock on keyboard...".to_owned(),
            p.accent_soft,
            p.accent,
        )
    };

    let caps_card = surface_card(p, "onb-caps-card")
        .padding(16.0)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(icon(&ICON_KEYBOARD, 15.0).color(p.accent))
                        .child(
                            text("Shortcut quick test")
                                .font(TextStyle::new(13.5, 600.0).lh(17.0))
                                .color(p.theme.text),
                        ),
                )
                .child(caps_status),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .gap(space::S2)
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(
                            text("Press")
                                .font(TextStyle::new(12.0, 400.0).lh(16.0))
                                .color(p.theme.text_secondary),
                        )
                        .child(inline_keycap(p, "CapsLock"))
                        .child(
                            text("(or click check) · Use Shift + CapsLock for normal Caps Lock.")
                                .font(TextStyle::new(12.0, 400.0).lh(16.0))
                                .color(p.theme.text_secondary),
                        ),
                )
                .child(
                    Button::new("Mark Ready")
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut DashboardState| s.send(AppCommand::SimulateCapsTest))
                        .build(kit),
                ),
        );

    let chosen_lang = preferred_language_mode(s.onb_english, s.onb_hindi, s.onb_hinglish);

    col()
        .key("onb-quick-test")
        .w_full()
        .gap(16.0)
        .child(
            col()
                .gap(4.0)
                .child(
                    text("Permissions & Quick Test")
                        .font(TextStyle::new(21.0, 600.0).lh(26.0))
                        .color(p.theme.text),
                )
                .child(
                    text("Confirm Windows captures your microphone cleanly and test the CapsLock shortcut before jumping in.")
                        .font(TextStyle::new(13.0, 400.0).lh(18.0))
                        .color(p.theme.text_secondary)
                        .wrap()
                        .w_full(),
                ),
        )
        .child(mic_card)
        .child(caps_card)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    Button::new("Back")
                        .variant(ButtonVariant::Outline)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut DashboardState| {
                            s.onb_step = OnboardingStep::DownloadModels;
                        })
                        .build(kit),
                )
                .child(
                    row()
                        .key("onb-finish")
                        .role("button")
                        .label("Finish Setup")
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .h(36.0)
                        .px(18.0)
                        .gap(7.0)
                        .center()
                        .radius(radii::PILL)
                        .continuous_corners()
                        .fill(p.cta_bg)
                        .hover_brightness(0.92)
                        .press_scale(0.97)
                        .on_press(move |s: &mut DashboardState| {
                            s.show_onboarding = false;
                            s.tab = crate::ui::dashboard::NavTab::Home;
                            s.send(AppCommand::CompleteOnboarding {
                                language: chosen_lang,
                            });
                        })
                        .child(
                            text("Finish Setup")
                                .font(TextStyle::new(13.0, 600.0).lh(16.0))
                                .color(p.cta_fg),
                        )
                        .child(icon(&ICON_ARROW_RIGHT, 13.0).color(p.cta_fg)),
                ),
        )
}
