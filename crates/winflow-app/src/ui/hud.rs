//! Non-activating floating pill HUD overlay with smooth spring-animated waveform bars,
//! live partial preview, processing shimmer, and clipboard fallback toast.

use std::sync::Arc;
use std::time::Duration;

use rune::tok::motion;
use rune::{Color, Cx, El, Live, LiveText, Spring, TextStyle, Transition, Tx, col, el, icon, row, text};
use winflow_audio::BAND_COUNT;
use winflow_core::{HudPresentation, LanguageMode, ToastKind};

use crate::bridge::AppBridge;
use crate::theme::{ICON_CHECK, WinFlowPalette};

pub(crate) const HUD_OVERLAY_KEY: &str = "winflow-hud";
pub(crate) const HUD_SIZE: (f32, f32) = (460.0, 72.0);

/// State owned by the transparent floating HUD overlay window.
pub(crate) struct HudState {
    pub presentation: HudPresentation,
    pub bars: Arc<[Live<f32>; BAND_COUNT]>,
    pub live_caption: Arc<LiveText>,
    pub show_live_preview: bool,
}

impl HudState {
    pub(crate) fn from_bridge(bridge: &AppBridge, show_live_preview: bool) -> Self {
        Self {
            presentation: HudPresentation::Hidden,
            bars: bridge.bars(),
            live_caption: bridge.hud_caption(),
            show_live_preview,
        }
    }
}

pub(crate) type HudScene = (&'static str, fn(&mut HudState));

/// Named headless snapshots covering every HUD visual state.
pub(crate) const HUD_SCENES: &[HudScene] = &[
    ("listening-auto", scene_listening_auto),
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
    let caption = "kal meeting baje schedule kar dena please";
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
        detail: "No input focused · Press Ctrl+V".to_owned(),
    };
}

fn scene_error_toast(s: &mut HudState) {
    s.live_caption.set_instant("Speech models missing");
    s.presentation = HudPresentation::Toast {
        kind: ToastKind::Error,
        title: "Offline models missing".to_owned(),
        detail: "Open Languages tab to install (~68.5 MiB)".to_owned(),
    };
}

/// Animates harmonic wave shimmer while ASR second-pass decoding runs without rebuilding views.
pub(crate) fn hud_poll(s: &mut HudState, t: f64, tx: &mut Tx) -> bool {
    if matches!(s.presentation, HudPresentation::Processing { .. }) {
        for (i, bar) in s.bars.iter().enumerate() {
            let phase = t * 7.5 - (i as f64) * 0.42;
            let val = 0.24 + 0.62 * (0.5 + 0.5 * phase.sin()) as f32;
            bar.set(val);
        }
        tx.wake_after(Duration::from_millis(16));
    }
    false
}

pub(crate) fn hud_view(s: &HudState, _cx: &mut Cx<HudState>) -> El {
    let p = WinFlowPalette::for_dark(true);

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

    row()
        .key("hud-root")
        .w_full()
        .h_full()
        .center()
        .child(inner)
}

fn pill_container(key: &'static str, p: &WinFlowPalette) -> El {
    row()
        .key(key)
        .h(40.0)
        .pl(10.0)
        .pr(16.0)
        .gap(10.0)
        .center_y()
        .radius(20.0)
        .fill(p.hud_bg)
        .border(1.0, p.hud_border)
        .shadow(6.0, 20.0, Color::BLACK.alpha(0.45))
        .shadow(0.5, 2.0, Color::WHITE.alpha(0.06))
        .motion(motion::SNAPPY)
        .transition(
            Transition::scale(0.92)
                .combined(Transition::offset(0.0, 10.0))
                .combined(Transition::opacity()),
        )
}

fn language_chip(p: &WinFlowPalette, lang: LanguageMode, locked: bool) -> El {
    let badge_fill = if locked {
        p.recording_dot.alpha(0.18)
    } else {
        Color::WHITE.alpha(0.08)
    };
    let dot_color = if locked { p.recording_dot } else { p.accent };

    row()
        .key("lang-chip")
        .h(22.0)
        .px(8.0)
        .gap(5.0)
        .center_y()
        .radius(11.0)
        .fill(badge_fill)
        .child(el().key("dot").size(6.0, 6.0).radius(3.0).fill(dot_color))
        .child(
            text(lang.short_badge())
                .key("code")
                .font(TextStyle::new(11.5, 600.0).lh(14.0))
                .color(p.hud_text),
        )
}

fn waveform_strip(s: &HudState, p: &WinFlowPalette, locked: bool) -> El {
    let mut strip = row()
        .key("waveform")
        .h(22.0)
        .gap(3.0)
        .center_y();

    for i in 0..BAND_COUNT {
        let color = p.hud_bar_color(i, BAND_COUNT, locked);
        strip = strip.child(
            el().key(format!("bar-{i}"))
                .size(2.8, 20.0)
                .radius(1.4)
                .fill(color)
                .live_h_frac(s.bars[i].smooth(Spring::new(0.10, 0.0))),
        );
    }
    strip
}

fn build_listening_pill(
    s: &HudState,
    p: &WinFlowPalette,
    language: LanguageMode,
    locked_hands_free: bool,
    partial_text: &str,
) -> El {
    let mut pill = pill_container("hud-listening", p)
        .child(language_chip(p, language, locked_hands_free))
        .child(waveform_strip(s, p, locked_hands_free));

    if s.show_live_preview && !partial_text.trim().is_empty() {
        pill = pill
            .child(el().w(1.0).h(14.0).fill(Color::WHITE.alpha(0.12)))
            .child(
                el().key("caption-wrap")
                    .max_w(210.0)
                    .center_y()
                    .child(
                        text("")
                            .key("live-caption")
                            .font(TextStyle::new(12.5, 500.0).lh(16.0))
                            .color(p.hud_text)
                            .truncate()
                            .live_text_reflow(&s.live_caption),
                    ),
            );
    } else {
        let hint = if locked_hands_free {
            "Hands-free · Esc cancels"
        } else {
            "Listening"
        };
        pill = pill.child(
            text(hint)
                .key("status-hint")
                .font(TextStyle::new(12.0, 500.0).lh(15.0))
                .color(p.hud_muted),
        );
    }

    pill
}

fn build_processing_pill(s: &HudState, p: &WinFlowPalette, language: LanguageMode) -> El {
    pill_container("hud-processing", p)
        .child(language_chip(p, language, false))
        .child(waveform_strip(s, p, false))
        .child(
            text("Finishing...")
                .key("processing-label")
                .font(TextStyle::new(12.0, 500.0).lh(15.0))
                .color(p.hud_muted),
        )
}

fn build_toast_pill(p: &WinFlowPalette, kind: &ToastKind, title: &str, detail: &str) -> El {
    let (badge_bg, symbol) = match kind {
        ToastKind::CopiedToClipboard => (
            p.success.alpha(0.18),
            icon(&ICON_CHECK, 13.0).color(p.success),
        ),
        ToastKind::Info => (
            p.accent.alpha(0.18),
            el().size(6.5, 6.5).radius(3.25).fill(p.accent),
        ),
        ToastKind::Error => (
            p.danger.alpha(0.18),
            el().size(6.5, 6.5).radius(3.25).fill(p.danger),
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

    pill_container("hud-toast", p)
        .max_w(430.0)
        .child(
            el().key("toast-icon")
                .size(22.0, 22.0)
                .radius(11.0)
                .center()
                .fill(badge_bg)
                .child(symbol),
        )
        .child(content)
}
