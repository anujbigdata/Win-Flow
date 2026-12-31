//! Shared Liquid Glass primitives, modal overlays, keycaps, and accessible fallbacks.

use std::time::{SystemTime, UNIX_EPOCH};

use rune::tok::{space, type_};
use rune::{
    BackdropBlur, Color, Cursor, El, Shadow, SystemMaterial, TextStyle, col, el, row, text,
};
use rune_kit::{Kit, Switch};
use winflow_core::{DurationMs, UnixMs};

use crate::theme::{GlassSpec, WinFlowPalette, radii};
use crate::ui::dashboard::DashboardState;

/// Material hierarchy for Win-Flow's Liquid Glass surfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GlassTier {
    Sidebar,
    Toolbar,
    Modal,
    Elevated,
    HudPill,
}

impl GlassTier {
    const fn spec(self, p: &WinFlowPalette) -> GlassSpec {
        match self {
            Self::Sidebar => p.sidebar_glass,
            Self::Toolbar => p.toolbar_glass,
            Self::Modal => p.modal_glass,
            Self::Elevated => p.elevated_glass,
            Self::HudPill => p.hud_pill_glass,
        }
    }
}

/// Applies Liquid Glass styling (translucent fill, backdrop blur, top-lit specular border rim,
/// gentle inner highlight, ambient depth shadow, and continuous concentric corners), degrading
/// automatically to opaque high-contrast surfaces when Windows Transparency Effects are off.
pub(crate) fn apply_glass_surface(
    mut box_el: El,
    p: &WinFlowPalette,
    tier: GlassTier,
    radius_pt: f32,
) -> El {
    let spec = tier.spec(p);
    box_el = box_el.radius(radius_pt).continuous_corners();

    if p.glass_enabled() {
        if spec.blur_sigma > 0.0 {
            box_el = box_el.backdrop_blur(
                BackdropBlur::new(spec.blur_sigma)
                    .saturate(1.55)
                    .contrast(1.04),
            );
        }
        box_el = box_el
            .fill(spec.translucent_fill)
            .gradient(spec.sheen_top, spec.sheen_bottom)
            .border_gradient(1.0, spec.rim_top, spec.rim_bottom)
            .box_shadow(Shadow {
                x: 0.0,
                y: 1.0,
                blur: 0.0,
                spread: 0.0,
                color: spec.inner_highlight,
                inset: true,
            });
        if spec.ambient_blur > 0.0 {
            box_el = box_el.shadow(spec.ambient_y, spec.ambient_blur, spec.ambient_shadow);
        }
        box_el
    } else {
        let border_w = if p.a11y.increased_contrast { 1.5 } else { 1.0 };
        let mut fallback = box_el
            .fill(spec.solid_fallback)
            .border(border_w, p.hairline_strong);
        if tier == GlassTier::Modal && spec.ambient_blur > 0.0 {
            fallback = fallback.shadow(spec.ambient_y, spec.ambient_blur * 0.5, spec.ambient_shadow);
        }
        fallback
    }
}

/// Applies opt-in Windows 11 Acrylic behind-window material on transparent windows/overlays when
/// effects are allowed, falling back cleanly when reduced transparency or high contrast is enabled.
pub(crate) fn apply_window_glass_material(
    node: El,
    p: &WinFlowPalette,
    material: SystemMaterial,
    tier: GlassTier,
) -> El {
    let spec = tier.spec(p);
    if p.glass_enabled() {
        node.fill(spec.translucent_fill).system_material(material)
    } else {
        node.fill(spec.solid_fallback)
    }
}

/// Ideal reading-width wrapper keeping calm negative space balanced on desktop windows.
pub(crate) fn page_column(key: &'static str) -> El {
    col().key(key).w_full().max_w(840.0).gap(24.0)
}

/// Editorial page header: clean display title and optional concise subtitle.
pub(crate) fn page_header(p: &WinFlowPalette, title: &str, subtitle: &str) -> El {
    let mut col_el = col().key("page-header").gap(4.0).child(
        text(title.to_owned())
            .font(TextStyle::new(22.0, 600.0).lh(28.0))
            .color(p.theme.text),
    );
    if !subtitle.trim().is_empty() {
        col_el = col_el.child(
            text(subtitle.to_owned())
                .font(TextStyle::new(13.0, 400.0).lh(18.0))
                .color(p.theme.text_secondary)
                .wrap()
                .w_full(),
        );
    }
    col_el
}

/// High-contrast crisp content card keeping primary text legible against any backdrop.
pub(crate) fn surface_card(p: &WinFlowPalette, key: &'static str) -> El {
    let base = col().key(key).w_full().padding(18.0).gap(space::S3);
    apply_glass_surface(base, p, GlassTier::Elevated, radii::CARD)
}

/// Elevated Liquid Glass floating card / toolbar container.
pub(crate) fn glass_toolbar(p: &WinFlowPalette, key: &'static str) -> El {
    let base = row()
        .key(key)
        .w_full()
        .padding(8.0)
        .gap(space::S2)
        .center_y();
    apply_glass_surface(base, p, GlassTier::Toolbar, radii::PANEL)
}

/// Centered Liquid Glass modal container over a dimmed click-to-dismiss scrim.
pub(crate) fn glass_modal_overlay(
    p: &WinFlowPalette,
    key: &'static str,
    width_pt: f32,
    on_dismiss: impl Fn(&mut DashboardState) + 'static,
    modal_body: El,
) -> El {
    let modal_box = apply_glass_surface(
        col()
            .key("modal-dialog-box")
            .w(width_pt)
            .max_w(width_pt)
            .padding(24.0)
            .gap(18.0),
        p,
        GlassTier::Modal,
        radii::MODAL_OUTER,
    )
    .on_press(|_: &mut DashboardState| {})
    .child(modal_body);

    el().key(key)
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .fill(p.scrim)
        .on_press(on_dismiss)
        .child(modal_box)
}

/// High-contrast pill primary action button matching sleek desktop CTA geometry.
pub(crate) fn primary_pill_cta(
    p: &WinFlowPalette,
    key: &'static str,
    label: &str,
    on_press: impl Fn(&mut DashboardState) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(36.0)
        .px(18.0)
        .center()
        .radius(radii::PILL)
        .continuous_corners()
        .fill(p.cta_bg)
        .hover_brightness(0.92)
        .press_scale(0.97)
        .on_press(on_press)
        .child(
            text(label.to_owned())
                .font(TextStyle::new(13.0, 600.0).lh(16.0))
                .color(p.cta_fg),
        )
}

/// Crisp keyboard keycap badge (`[Caps]`, `[Esc]`).
pub(crate) fn inline_keycap(p: &WinFlowPalette, label: &str) -> El {
    el().px(7.0)
        .py(2.0)
        .radius(radii::BADGE)
        .continuous_corners()
        .fill(p.surface_subtle)
        .border(1.0, p.hairline_strong)
        .child(
            text(label.to_owned())
                .font(TextStyle::new(11.5, 600.0).lh(14.0))
                .color(p.theme.text),
        )
}

/// Underlined tab header button (Screenshot 1 navigation bar inside views).
pub(crate) fn underline_tab(
    p: &WinFlowPalette,
    key: &'static str,
    label: &str,
    active: bool,
    on_press: impl Fn(&mut DashboardState) + 'static,
) -> El {
    col()
        .key(key)
        .role("tab")
        .label(label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .gap(8.0)
        .on_press(on_press)
        .child(
            text(label.to_owned())
                .font(TextStyle::new(13.5, if active { 600.0 } else { 500.0 }).lh(18.0))
                .color(if active {
                    p.theme.text
                } else {
                    p.theme.text_secondary
                }),
        )
        .child(
            el().w_full()
                .h(2.0)
                .radius(1.0)
                .fill(if active {
                    p.theme.text
                } else {
                    Color::TRANSPARENT
                })
                .a11y_hidden(),
        )
}

/// Compact grouped container for hairline-separated settings rows.
pub(crate) fn grouped_card(p: &WinFlowPalette, key: &'static str) -> El {
    let base = col().key(key).w_full().px(18.0).py(4.0);
    apply_glass_surface(base, p, GlassTier::Elevated, radii::CARD)
}

pub(crate) fn section_kicker(p: &WinFlowPalette, title: &str) -> El {
    text(title.to_uppercase())
        .font(TextStyle::new(11.0, 600.0).lh(14.0))
        .color(p.theme.text_secondary)
}

pub(crate) fn hairline(p: &WinFlowPalette, key: impl Into<String>) -> El {
    el().key(key.into())
        .w_full()
        .h(1.0)
        .fill(p.hairline)
        .a11y_hidden()
}

pub(crate) fn setting_row(
    p: &WinFlowPalette,
    key: &'static str,
    title: &str,
    subtitle: &str,
    control: El,
) -> El {
    let mut labels = col()
        .key("labels")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(text(title.to_owned()).font(type_::BODY).color(p.theme.text));
    if !subtitle.trim().is_empty() {
        labels = labels.child(
            text(subtitle.to_owned())
                .font(TextStyle::new(12.0, 400.0).lh(16.0))
                .color(p.theme.text_secondary)
                .wrap()
                .w_full(),
        );
    }

    row()
        .key(key)
        .w_full()
        .py(12.0)
        .gap(16.0)
        .center_y()
        .justify_between()
        .child(labels)
        .child(control)
}

pub(crate) fn setting_toggle_row(
    p: &WinFlowPalette,
    kit: &Kit,
    key: &'static str,
    title: &str,
    subtitle: &str,
    checked: bool,
    on_toggle: impl Fn(&mut DashboardState) + 'static,
) -> El {
    let control = Switch::new(checked)
        .label(title)
        .hide_label()
        .on_toggle(on_toggle)
        .build(kit);
    setting_row(p, key, title, subtitle, control)
}

/// Subtle tonal pill showing dot + short text without heavy card borders.
pub(crate) fn status_pill(dot: Color, label: String, bg: Color, fg: Color) -> El {
    row()
        .h(24.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .radius(radii::PILL)
        .continuous_corners()
        .fill(bg)
        .child(el().size(6.0, 6.0).radius(3.0).fill(dot))
        .child(
            text(label)
                .font(TextStyle::new(11.5, 500.0).lh(14.0))
                .color(fg),
        )
}

pub(crate) fn format_mib(bytes: u64) -> String {
    let mib = bytes as f64 / (1024.0 * 1024.0);
    format!("{mib:.1} MiB")
}

pub(crate) fn format_duration_short(duration: DurationMs) -> String {
    let ms = duration.get();
    if ms < 1_000 {
        format!("{ms} ms")
    } else {
        let secs = ms as f64 / 1000.0;
        format!("{secs:.1} s")
    }
}

pub(crate) fn format_relative_time(unix_ts: UnixMs) -> String {
    let unix_ms = unix_ts.get();
    if unix_ms == 0 {
        return "Just now".to_owned();
    }
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(unix_ms);

    if now_ms < unix_ms {
        return "Recent".to_owned();
    }
    let diff_secs = (now_ms - unix_ms) / 1000;
    if diff_secs < 60 {
        "Just now".to_owned()
    } else if diff_secs < 3600 {
        format!("{}m ago", diff_secs / 60)
    } else if diff_secs < 86_400 {
        format!("{}h ago", diff_secs / 3600)
    } else {
        let days = diff_secs / 86_400;
        if days <= 30 {
            format!("{days}d ago")
        } else {
            "Saved".to_owned()
        }
    }
}
