//! Floating Liquid Glass pill HUD overlay (`[✕ | equalizer | ■]`), keeping window focus
//! untouched (`KeyPolicy::None`) while offering clickable Cancel and Stop targets (`OverlayInput::Regions`).

use std::sync::Arc;
use std::time::Duration;

use rune::tok::motion;
use rune::{
    Color, Cursor, Cx, El, Live, LiveText, Shadow, Spring, SystemMaterial, TextStyle, Transition,
    Tx, col, el, icon, row, text,
};
use winflow_audio::BAND_COUNT;
use winflow_core::{HudPresentation, LanguageMode, ThemePreference, ToastKind};

use crate::bridge::{AppBridge, AppCommand};
use crate::theme::{
    ICON_ALERT, ICON_CHECK, ICON_CLOSE, ICON_STOP, ICON_WAVE, WinFlowPalette, radii,
};
use crate::ui::widgets::{GlassTier, apply_window_glass_material};

pub(crate) const HUD_OVERLAY_KEY: &str = "winflow-hud";
pub(crate) const HUD_SIZE: (f32, f32) = (476.0, 126.0);

/// State owned by the transparent floating HUD overlay window.
pub(crate) struct HudState {
    pub presentation: HudPresentation,
    pub bars: Arc<[Live<f32>; BAND_COUNT]>,
    pub live_caption: Arc<LiveText>,
    pub show_live_preview: bool,
    pub bridge: AppBridge,
}

impl HudState {
    pub(crate) fn from_bridge(bridge: &AppBridge, show_live_preview: bool) -> Self {
        Self {
            presentation: HudPresentation::Hidden,
            bars: bridge.bars(),
            live_caption: bridge.hud_caption(),
            show_live_preview,
            bridge: bridge.clone(),
        }
    }
}

pub(crate) type HudScene = (&'static str, fn(&mut HudState));

/// Named headless snapshots covering every HUD visual state.
pub(crate) const HUD_SCENES: &[HudScene] = &[
    ("listening-auto", scene_listening_auto),
    ("listening-compact", scene_listening_compact),
    ("listening", scene_listening),
    ("listening-locked", scene_listening_locked),
    ("listening-hindi", scene_listening_hindi),
    ("processing", scene_processing),
    ("copied-toast", scene_copied_toast),
    ("error-toast", scene_error_toast),
];

fn set_demo_wave(bars: &[Live<f32>; BAND_COUNT], profile: &[f32; BAND_COUNT]) {
    for (bar, &level) in bars.iter().zip(profile.iter()) {
        bar.set(level);
    }
}

fn scene_listening_compact(s: &mut HudState) {
    s.live_caption.set_instant("");
    s.show_live_preview = false;
    s.presentation = HudPresentation::Listening {
        language: LanguageMode::Auto,
        locked_hands_free: false,
        partial_text: String::new(),
        started_ms: 0,
    };
    set_demo_wave(&s.bars, &[0.16; BAND_COUNT]);
}

fn scene_listening_auto(s: &mut HudState) {
    let caption = "Auto · English, Hindi & Hinglish";
    s.live_caption.set_instant(caption);
    s.show_live_preview = true;
    s.presentation = HudPresentation::Listening {
        language: LanguageMode::Auto,
        locked_hands_free: false,
        partial_text: caption.to_owned(),
        started_ms: 0,
    };
    set_demo_wave(
        &s.bars,
        &[0.22, 0.42, 0.72, 0.90, 0.98, 0.76, 0.92, 0.82, 0.56, 0.38, 0.26, 0.20],
    );
}

fn scene_listening(s: &mut HudState) {
    let caption = "Let's finalize the offline speech pipeline today";
    s.live_caption.set_instant(caption);
    s.show_live_preview = true;
    s.presentation = HudPresentation::Listening {
        language: LanguageMode::English,
        locked_hands_free: false,
        partial_text: caption.to_owned(),
        started_ms: 0,
    };
    set_demo_wave(
        &s.bars,
        &[0.24, 0.42, 0.68, 0.88, 0.96, 0.72, 0.92, 0.80, 0.56, 0.38, 0.28, 0.20],
    );
}

fn scene_listening_locked(s: &mut HudState) {
    let caption = "kal meeting 5 baje schedule kar dena please";
    s.live_caption.set_instant(caption);
    s.show_live_preview = true;
    s.presentation = HudPresentation::Listening {
        language: LanguageMode::Hinglish,
        locked_hands_free: true,
        partial_text: caption.to_owned(),
        started_ms: 0,
    };
    set_demo_wave(
        &s.bars,
        &[0.30, 0.54, 0.76, 0.64, 0.95, 1.00, 0.82, 0.66, 0.88, 0.60, 0.40, 0.24],
    );
}

fn scene_listening_hindi(s: &mut HudState) {
    let caption = "नमस्ते आज मौसम बहुत अच्छा है";
    s.live_caption.set_instant(caption);
    s.show_live_preview = true;
    s.presentation = HudPresentation::Listening {
        language: LanguageMode::Hindi,
        locked_hands_free: true,
        partial_text: caption.to_owned(),
        started_ms: 0,
    };
    set_demo_wave(
        &s.bars,
        &[0.28, 0.48, 0.82, 0.94, 0.62, 0.86, 0.98, 0.74, 0.50, 0.68, 0.36, 0.22],
    );
}

fn scene_processing(s: &mut HudState) {
    s.live_caption.set_instant("Refining punctuation...");
    s.show_live_preview = true;
    s.presentation = HudPresentation::Processing {
        language: LanguageMode::English,
        latest_partial: "Refining punctuation...".to_owned(),
    };
    set_demo_wave(
        &s.bars,
        &[0.20, 0.32, 0.48, 0.66, 0.80, 0.84, 0.76, 0.58, 0.40, 0.28, 0.22, 0.18],
    );
}

fn scene_copied_toast(s: &mut HudState) {
    s.live_caption.set_instant("Copied to clipboard");
    s.presentation = HudPresentation::Toast {
        kind: ToastKind::CopiedToClipboard,
        title: "Copied to clipboard".to_owned(),
        detail: "No editable field focused · Press Ctrl+V".to_owned(),
    };
}

fn scene_error_toast(s: &mut HudState) {
    s.live_caption.set_instant("Speech models missing");
    s.presentation = HudPresentation::Toast {
        kind: ToastKind::Error,
        title: "Offline models missing".to_owned(),
        detail: "Open Manage Languages to download (~68.5 MiB)".to_owned(),
    };
}

/// Animates harmonic wave shimmer while ASR second-pass decoding runs without rebuilding views.
pub(crate) fn hud_poll(s: &mut HudState, t: f64, tx: &mut Tx) -> bool {
    if matches!(s.presentation, HudPresentation::Processing { .. }) {
        for (i, bar) in s.bars.iter().enumerate() {
            let phase = t * 7.5 - (i as f64) * 0.42;
            #[allow(clippy::cast_possible_truncation)]
            let val = 0.22 + 0.62 * (0.5 + 0.5 * phase.sin()) as f32;
            bar.set(val);
        }
        tx.wake_after(Duration::from_millis(16));
    }
    false
}

pub(crate) fn hud_view(s: &HudState, cx: &mut Cx<HudState>) -> El {
    let p = WinFlowPalette::resolve(cx, ThemePreference::Dark);

    let inner = match &s.presentation {
        HudPresentation::Hidden => return el().key("hud-hidden").size(1.0, 1.0),
        HudPresentation::Listening {
            language,
            locked_hands_free,
            partial_text,
            ..
        } => build_listening_pill(s, &p, *language, *locked_hands_free, partial_text),
        HudPresentation::Processing { language, .. } => build_processing_pill(s, &p, *language),
        HudPresentation::Toast {
            kind,
            title,
            detail,
        } => build_toast_pill(&p, kind, title, detail),
    };

    col()
        .key("hud-root")
        .w_full()
        .h_full()
        .px(8.0)
        .py(6.0)
        .center()
        .child(inner)
}

fn glass_pill_shell(key: &'static str, p: &WinFlowPalette) -> El {
    let spec = p.hud_pill_glass;
    let base = row()
        .key(key)
        .h(44.0)
        .px(7.0)
        .gap(10.0)
        .center_y()
        .radius(radii::PILL)
        .continuous_corners();

    let styled = if p.glass_enabled() {
        apply_window_glass_material(base, p, SystemMaterial::Glass, GlassTier::HudPill)
            .gradient(spec.sheen_top, spec.sheen_bottom)
            .border_gradient(1.0, spec.rim_top, spec.rim_bottom)
            .box_shadow(Shadow {
                x: 0.0,
                y: 1.0,
                blur: 0.0,
                spread: 0.0,
                color: spec.inner_highlight,
                inset: true,
            })
            .shadow(6.0, 18.0, Color::BLACK.alpha(0.38))
    } else {
        base.fill(spec.solid_fallback)
            .border(1.5, Color::WHITE.alpha(0.30))
    };

    if p.a11y.reduced_motion {
        styled
    } else {
        styled.motion(motion::SNAPPY).transition(
            Transition::scale(0.92)
                .combined(Transition::offset(0.0, 8.0))
                .combined(Transition::opacity()),
        )
    }
}

fn preview_ribbon(s: &HudState, p: &WinFlowPalette, language: LanguageMode, locked: bool) -> El {
    let spec = p.hud_pill_glass;
    let base = row()
        .key("hud-preview-ribbon")
        .max_w(380.0)
        .h(28.0)
        .px(11.0)
        .gap(8.0)
        .center_y()
        .radius(radii::PILL)
        .continuous_corners();

    let dot_color = if locked { p.recording_dot } else { p.accent };

    let styled = if p.glass_enabled() {
        apply_window_glass_material(base, p, SystemMaterial::Popover, GlassTier::HudPill)
            .border_gradient(1.0, spec.rim_top, spec.rim_bottom)
            .shadow(4.0, 12.0, Color::BLACK.alpha(0.28))
    } else {
        base.fill(spec.solid_fallback)
            .border(1.2, Color::WHITE.alpha(0.25))
    };

    styled
        .child(
            row()
                .key("preview-lang")
                .gap(5.0)
                .center_y()
                .child(el().size(5.5, 5.5).radius(2.75).fill(dot_color))
                .child(
                    text(language.short_badge())
                        .font(TextStyle::new(10.5, 600.0).lh(13.0))
                        .color(p.hud_muted),
                ),
        )
        .child(el().w(1.0).h(12.0).fill(Color::WHITE.alpha(0.14)).a11y_hidden())
        .child(
            el().key("preview-caption-wrap")
                .max_w(290.0)
                .center_y()
                .child(
                    text("")
                        .key("live-caption")
                        .font(TextStyle::new(12.0, 500.0).lh(15.0))
                        .color(p.hud_text)
                        .truncate()
                        .live_text_reflow(&s.live_caption),
                ),
        )
}

fn cancel_pill_button(p: &WinFlowPalette) -> El {
    el().key("hud-cancel-btn")
        .hit()
        .hit_slop(4.0)
        .role("button")
        .label("Cancel dictation")
        .cursor(Cursor::Pointer)
        .size(30.0, 30.0)
        .radius(15.0)
        .center()
        .fill(p.hud_cancel_bg)
        .hover_fill(p.hud_cancel_hover)
        .press_fill(Color::WHITE.alpha(0.32))
        .hover_scale(1.05)
        .press_scale(0.92)
        .on_press(|s: &mut HudState| s.bridge.send(AppCommand::CancelDictation))
        .child(icon(&ICON_CLOSE, 13.0).color(p.hud_text))
}

fn stop_pill_button(p: &WinFlowPalette) -> El {
    el().key("hud-stop-btn")
        .hit()
        .hit_slop(4.0)
        .role("button")
        .label("Stop and insert dictation")
        .cursor(Cursor::Pointer)
        .size(30.0, 30.0)
        .radius(15.0)
        .center()
        .fill(p.hud_stop_bg)
        .hover_fill(p.hud_stop_hover)
        .press_fill(p.hud_stop_bg)
        .hover_scale(1.05)
        .press_scale(0.92)
        .on_press(|s: &mut HudState| s.bridge.send(AppCommand::StopDictation))
        .child(icon(&ICON_STOP, 13.0).color(Color::WHITE))
}

fn waveform_strip(s: &HudState, p: &WinFlowPalette, locked: bool) -> El {
    let mut strip = row().key("waveform").h(20.0).px(4.0).gap(3.5).center_y();

    for (i, bar) in s.bars.iter().enumerate() {
        let color = p.hud_bar_color(i, BAND_COUNT, locked);
        strip = strip.child(
            el().key(format!("bar-{i}"))
                .size(3.0, 18.0)
                .radius(1.5)
                .fill(color)
                .live_h_frac(bar.smooth(Spring::new(0.10, 0.0))),
        );
    }
    strip
}

fn language_tag_badge(p: &WinFlowPalette, language: LanguageMode, locked: bool) -> El {
    let dot_color = if locked { p.recording_dot } else { p.accent };
    row()
        .key("hud-lang-tag")
        .h(20.0)
        .px(7.0)
        .gap(4.0)
        .center_y()
        .radius(10.0)
        .fill(Color::WHITE.alpha(0.08))
        .child(el().size(5.0, 5.0).radius(2.5).fill(dot_color))
        .child(
            text(language.short_badge())
                .font(TextStyle::new(10.0, 600.0).lh(12.0))
                .color(p.hud_muted),
        )
}

fn build_listening_pill(
    s: &HudState,
    p: &WinFlowPalette,
    language: LanguageMode,
    locked_hands_free: bool,
    partial_text: &str,
) -> El {
    let show_caption = s.show_live_preview && !partial_text.trim().is_empty();

    let mut capsule = glass_pill_shell("hud-listening", p).child(cancel_pill_button(p));

    if !show_caption {
        capsule = capsule.child(language_tag_badge(p, language, locked_hands_free));
    }

    capsule = capsule
        .child(waveform_strip(s, p, locked_hands_free))
        .child(stop_pill_button(p));

    if show_caption {
        col()
            .key("hud-listening-stack")
            .items_center()
            .gap(6.0)
            .child(preview_ribbon(s, p, language, locked_hands_free))
            .child(capsule)
    } else {
        capsule
    }
}

fn build_processing_pill(s: &HudState, p: &WinFlowPalette, language: LanguageMode) -> El {
    glass_pill_shell("hud-processing", p)
        .child(cancel_pill_button(p))
        .child(language_tag_badge(p, language, false))
        .child(waveform_strip(s, p, false))
        .child(
            row()
                .key("processing-chip")
                .pr(6.0)
                .center_y()
                .child(
                    text("Finishing...")
                        .key("processing-label")
                        .font(TextStyle::new(11.5, 500.0).lh(14.0))
                        .color(p.hud_muted),
                ),
        )
}

fn build_toast_pill(p: &WinFlowPalette, kind: &ToastKind, title: &str, detail: &str) -> El {
    let (badge_bg, symbol) = match kind {
        ToastKind::CopiedToClipboard => (
            p.success.alpha(0.20),
            icon(&ICON_CHECK, 13.0).color(p.success),
        ),
        ToastKind::Info => (p.accent.alpha(0.20), icon(&ICON_WAVE, 13.0).color(p.accent)),
        ToastKind::Error => (
            p.danger.alpha(0.22),
            icon(&ICON_ALERT, 13.0).color(p.danger),
        ),
    };

    let mut content = col().key("toast-copy").gap(1.0);
    content = content.child(
        text(title.to_owned())
            .key("toast-title")
            .font(TextStyle::new(12.5, 600.0).lh(15.0))
            .color(p.hud_text),
    );
    if !detail.trim().is_empty() {
        content = content.child(
            text(detail.to_owned())
                .key("toast-detail")
                .font(TextStyle::new(11.0, 400.0).lh(13.5))
                .color(p.hud_muted)
                .truncate(),
        );
    }

    glass_pill_shell("hud-toast", p)
        .h(46.0)
        .px(12.0)
        .max_w(420.0)
        .child(
            el().key("toast-icon")
                .size(24.0, 24.0)
                .radius(12.0)
                .center()
                .fill(badge_bg)
                .child(symbol),
        )
        .child(content)
}
