//! Liquid Glass design system tokens, Windows accessibility fallbacks, and unified vector glyphs.

use rune::tok::{self, Theme};
use rune::{Color, Cx, Icon, oklch};
use rune_kit::Kit;
use winflow_core::ThemePreference;

/// Concentric radius hierarchy shared across window chrome, modals, cards, and pill controls.
pub(crate) mod radii {
    pub(crate) const MODAL_OUTER: f32 = 22.0;
    pub(crate) const CARD: f32 = 16.0;
    pub(crate) const PANEL: f32 = 12.0;
    pub(crate) const CONTROL: f32 = 10.0;
    pub(crate) const BADGE: f32 = 8.0;
    pub(crate) const PILL: f32 = 999.0;
}

/// Snapshot of host accessibility preferences observed from Rune [`Cx`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct VisualA11y {
    pub dark: bool,
    pub reduced_transparency: bool,
    pub increased_contrast: bool,
    pub reduced_motion: bool,
}

/// Layered Liquid Glass surface specification with an opaque high-contrast fallback.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GlassSpec {
    pub translucent_fill: Color,
    pub solid_fallback: Color,
    pub blur_sigma: f32,
    pub rim_top: Color,
    pub rim_bottom: Color,
    pub sheen_top: Color,
    pub sheen_bottom: Color,
    pub inner_highlight: Color,
    pub ambient_y: f32,
    pub ambient_blur: f32,
    pub ambient_shadow: Color,
}

/// Complete Win-Flow visual design system resolved for dark/light mode and Windows accessibility.
#[derive(Clone, Copy)]
pub(crate) struct WinFlowPalette {
    pub theme: Theme,
    pub a11y: VisualA11y,
    pub canvas: Color,
    pub surface: Color,
    pub surface_subtle: Color,
    pub hairline: Color,
    pub hairline_strong: Color,
    pub accent: Color,
    pub accent_soft: Color,
    pub accent_ring: Color,
    pub cta_bg: Color,
    pub cta_fg: Color,
    pub hud_text: Color,
    pub hud_muted: Color,
    pub hud_cancel_bg: Color,
    pub hud_cancel_hover: Color,
    pub hud_stop_bg: Color,
    pub hud_stop_hover: Color,
    pub recording_dot: Color,
    pub success: Color,
    pub success_soft: Color,
    pub warning: Color,
    pub warning_soft: Color,
    pub danger: Color,
    pub danger_soft: Color,
    pub scrim: Color,
    pub chart_scale: [Color; 5],
    pub sidebar_glass: GlassSpec,
    pub toolbar_glass: GlassSpec,
    pub modal_glass: GlassSpec,
    pub elevated_glass: GlassSpec,
    pub hud_pill_glass: GlassSpec,
}

impl WinFlowPalette {
    /// Resolves the palette against the live [`Cx`] environment (system dark mode, reduced
    /// transparency, increased contrast, Windows contrast theme, and reduced motion).
    pub(crate) fn resolve<S>(cx: &Cx<S>, pref: ThemePreference) -> Self {
        let dark = match pref {
            ThemePreference::System => cx.system_dark(),
            ThemePreference::Dark => true,
            ThemePreference::Light => false,
        };
        let a11y = VisualA11y {
            dark,
            reduced_transparency: cx.system_reduced_transparency(),
            increased_contrast: cx.system_increased_contrast() || cx.system_contrast().is_some(),
            reduced_motion: cx.system_reduced_motion(),
        };
        Self::from_a11y(a11y)
    }

    /// Resolves a default light or dark palette when a [`Cx`] is unavailable (unit tests/defaults).
    pub(crate) fn for_dark(dark: bool) -> Self {
        Self::from_a11y(VisualA11y {
            dark,
            ..VisualA11y::default()
        })
    }

    /// Returns `true` when layered blur and native translucent glass should render.
    #[inline]
    pub(crate) const fn glass_enabled(&self) -> bool {
        !self.a11y.reduced_transparency && !self.a11y.increased_contrast
    }

    pub(crate) fn from_a11y(a11y: VisualA11y) -> Self {
        let dark = a11y.dark;
        let mut theme = tok::theme(dark);
        if a11y.increased_contrast {
            theme.text = if dark { Color::WHITE } else { oklch(0.12, 0.01, 255.0) };
            theme.text_secondary = if dark {
                oklch(0.84, 0.01, 255.0)
            } else {
                oklch(0.28, 0.01, 255.0)
            };
        }

        // Deep slate-teal ink on light alabaster studio canvas; luminous aqua-teal in dark mode.
        let accent = if dark {
            oklch(0.75, 0.135, 186.0)
        } else {
            oklch(0.45, 0.115, 190.0)
        };
        let accent_soft = if dark {
            oklch(0.27, 0.055, 188.0).alpha(0.55)
        } else {
            oklch(0.945, 0.025, 188.0)
        };
        let accent_ring = if dark {
            oklch(0.74, 0.145, 186.0)
        } else {
            oklch(0.48, 0.135, 190.0)
        };

        let (
            canvas,
            sidebar_bg,
            surface,
            surface_subtle,
            hairline,
            hairline_strong,
            cta_bg,
            cta_fg,
            scrim,
        ) = if dark {
            (
                oklch(0.142, 0.008, 255.0),
                oklch(0.118, 0.007, 255.0),
                oklch(0.180, 0.009, 255.0),
                oklch(0.215, 0.010, 255.0),
                Color::WHITE.alpha(if a11y.increased_contrast { 0.18 } else { 0.085 }),
                Color::WHITE.alpha(if a11y.increased_contrast { 0.34 } else { 0.15 }),
                Color::WHITE,
                oklch(0.14, 0.008, 255.0),
                Color::BLACK.alpha(0.56),
            )
        } else {
            (
                oklch(0.978, 0.004, 95.0),
                oklch(0.955, 0.005, 95.0),
                Color::WHITE,
                oklch(0.946, 0.006, 95.0),
                Color::BLACK.alpha(if a11y.increased_contrast { 0.20 } else { 0.075 }),
                Color::BLACK.alpha(if a11y.increased_contrast { 0.38 } else { 0.14 }),
                oklch(0.18, 0.010, 255.0),
                Color::WHITE,
                Color::BLACK.alpha(0.32),
            )
        };

        let success = if dark {
            oklch(0.74, 0.15, 154.0)
        } else {
            oklch(0.49, 0.145, 156.0)
        };
        let success_soft = if dark {
            oklch(0.26, 0.055, 155.0).alpha(0.55)
        } else {
            oklch(0.945, 0.035, 155.0)
        };
        let warning = if dark {
            oklch(0.78, 0.14, 76.0)
        } else {
            oklch(0.56, 0.145, 72.0)
        };
        let warning_soft = if dark {
            oklch(0.29, 0.055, 74.0).alpha(0.55)
        } else {
            oklch(0.955, 0.035, 76.0)
        };
        let danger = if dark {
            oklch(0.68, 0.20, 24.0)
        } else {
            oklch(0.56, 0.20, 24.0)
        };
        let danger_soft = if dark {
            oklch(0.28, 0.075, 24.0).alpha(0.55)
        } else {
            oklch(0.955, 0.035, 24.0)
        };

        let chart_scale = if dark {
            [
                oklch(0.22, 0.010, 255.0),
                oklch(0.35, 0.055, 186.0),
                oklch(0.49, 0.085, 186.0),
                oklch(0.63, 0.115, 186.0),
                oklch(0.76, 0.135, 186.0),
            ]
        } else {
            [
                oklch(0.93, 0.008, 95.0),
                oklch(0.84, 0.045, 184.0),
                oklch(0.71, 0.075, 186.0),
                oklch(0.54, 0.095, 190.0),
                oklch(0.39, 0.085, 194.0),
            ]
        };

        let sidebar_glass = if dark {
            GlassSpec {
                translucent_fill: oklch(0.118, 0.008, 255.0).alpha(0.86),
                solid_fallback: sidebar_bg,
                blur_sigma: 22.0,
                rim_top: Color::WHITE.alpha(0.16),
                rim_bottom: Color::WHITE.alpha(0.04),
                sheen_top: Color::WHITE.alpha(0.035),
                sheen_bottom: Color::TRANSPARENT,
                inner_highlight: Color::WHITE.alpha(0.06),
                ambient_y: 0.0,
                ambient_blur: 0.0,
                ambient_shadow: Color::TRANSPARENT,
            }
        } else {
            GlassSpec {
                translucent_fill: oklch(0.968, 0.004, 95.0).alpha(0.78),
                solid_fallback: sidebar_bg,
                blur_sigma: 22.0,
                rim_top: Color::WHITE.alpha(0.75),
                rim_bottom: Color::BLACK.alpha(0.06),
                sheen_top: Color::WHITE.alpha(0.36),
                sheen_bottom: Color::WHITE.alpha(0.04),
                inner_highlight: Color::WHITE.alpha(0.55),
                ambient_y: 0.0,
                ambient_blur: 0.0,
                ambient_shadow: Color::TRANSPARENT,
            }
        };

        let toolbar_glass = if dark {
            GlassSpec {
                translucent_fill: oklch(0.20, 0.011, 255.0).alpha(0.72),
                solid_fallback: surface,
                blur_sigma: 16.0,
                rim_top: Color::WHITE.alpha(0.20),
                rim_bottom: Color::WHITE.alpha(0.05),
                sheen_top: Color::WHITE.alpha(0.06),
                sheen_bottom: Color::TRANSPARENT,
                inner_highlight: Color::WHITE.alpha(0.09),
                ambient_y: 4.0,
                ambient_blur: 14.0,
                ambient_shadow: Color::BLACK.alpha(0.28),
            }
        } else {
            GlassSpec {
                translucent_fill: Color::WHITE.alpha(0.78),
                solid_fallback: surface,
                blur_sigma: 16.0,
                rim_top: Color::WHITE.alpha(0.92),
                rim_bottom: Color::BLACK.alpha(0.07),
                sheen_top: Color::WHITE.alpha(0.55),
                sheen_bottom: Color::WHITE.alpha(0.08),
                inner_highlight: Color::WHITE.alpha(0.85),
                ambient_y: 4.0,
                ambient_blur: 14.0,
                ambient_shadow: Color::BLACK.alpha(0.07),
            }
        };

        let modal_glass = if dark {
            GlassSpec {
                translucent_fill: oklch(0.185, 0.010, 255.0).alpha(0.86),
                solid_fallback: surface,
                blur_sigma: 24.0,
                rim_top: Color::WHITE.alpha(0.24),
                rim_bottom: Color::WHITE.alpha(0.06),
                sheen_top: Color::WHITE.alpha(0.07),
                sheen_bottom: Color::TRANSPARENT,
                inner_highlight: Color::WHITE.alpha(0.12),
                ambient_y: 16.0,
                ambient_blur: 40.0,
                ambient_shadow: Color::BLACK.alpha(0.48),
            }
        } else {
            GlassSpec {
                translucent_fill: Color::WHITE.alpha(0.88),
                solid_fallback: surface,
                blur_sigma: 24.0,
                rim_top: Color::WHITE.alpha(0.96),
                rim_bottom: Color::BLACK.alpha(0.09),
                sheen_top: Color::WHITE.alpha(0.65),
                sheen_bottom: Color::WHITE.alpha(0.10),
                inner_highlight: Color::WHITE.alpha(0.92),
                ambient_y: 16.0,
                ambient_blur: 36.0,
                ambient_shadow: Color::BLACK.alpha(0.14),
            }
        };

        let elevated_glass = if dark {
            GlassSpec {
                translucent_fill: surface.alpha(0.86),
                solid_fallback: surface,
                blur_sigma: 12.0,
                rim_top: Color::WHITE.alpha(0.14),
                rim_bottom: Color::WHITE.alpha(0.04),
                sheen_top: Color::WHITE.alpha(0.03),
                sheen_bottom: Color::TRANSPARENT,
                inner_highlight: Color::WHITE.alpha(0.06),
                ambient_y: 3.0,
                ambient_blur: 10.0,
                ambient_shadow: Color::BLACK.alpha(0.22),
            }
        } else {
            GlassSpec {
                translucent_fill: Color::WHITE.alpha(0.88),
                solid_fallback: surface,
                blur_sigma: 12.0,
                rim_top: Color::WHITE.alpha(0.90),
                rim_bottom: Color::BLACK.alpha(0.06),
                sheen_top: Color::WHITE.alpha(0.40),
                sheen_bottom: Color::WHITE.alpha(0.04),
                inner_highlight: Color::WHITE.alpha(0.80),
                ambient_y: 2.0,
                ambient_blur: 10.0,
                ambient_shadow: Color::BLACK.alpha(0.05),
            }
        };

        let hud_pill_glass = GlassSpec {
            translucent_fill: oklch(0.105, 0.010, 255.0).alpha(0.86),
            solid_fallback: oklch(0.115, 0.010, 255.0),
            blur_sigma: 20.0,
            rim_top: Color::WHITE.alpha(0.26),
            rim_bottom: Color::WHITE.alpha(0.07),
            sheen_top: Color::WHITE.alpha(0.09),
            sheen_bottom: Color::TRANSPARENT,
            inner_highlight: Color::WHITE.alpha(0.14),
            ambient_y: 8.0,
            ambient_blur: 22.0,
            ambient_shadow: Color::BLACK.alpha(0.42),
        };

        Self {
            theme,
            a11y,
            canvas,
            surface,
            surface_subtle,
            hairline,
            hairline_strong,
            accent,
            accent_soft,
            accent_ring,
            cta_bg,
            cta_fg,
            hud_text: oklch(0.97, 0.004, 240.0),
            hud_muted: oklch(0.73, 0.010, 240.0),
            hud_cancel_bg: Color::WHITE.alpha(0.15),
            hud_cancel_hover: Color::WHITE.alpha(0.25),
            hud_stop_bg: oklch(0.64, 0.21, 24.0),
            hud_stop_hover: oklch(0.69, 0.215, 24.0),
            recording_dot: oklch(0.64, 0.21, 24.0),
            success,
            success_soft,
            warning,
            warning_soft,
            danger,
            danger_soft,
            scrim,
            chart_scale,
            sidebar_glass,
            toolbar_glass,
            modal_glass,
            elevated_glass,
            hud_pill_glass,
        }
    }

    /// Frequency-graded waveform bar color across the equalizer strip.
    pub(crate) fn hud_bar_color(&self, index: usize, total: usize, locked: bool) -> Color {
        let frac = if total <= 1 {
            0.5
        } else {
            let center = (total - 1) as f32 * 0.5;
            1.0 - ((index as f32 - center).abs() / center)
        };
        if locked {
            oklch(0.84 + 0.12 * frac, 0.09, 25.0 + 14.0 * frac)
        } else {
            oklch(0.86 + 0.10 * frac, 0.06, 192.0 - 16.0 * frac)
        }
    }
}

/// Builds a `rune-kit` token set calibrated for Win-Flow's Liquid Glass theme and a11y flags.
pub(crate) fn app_kit_for(p: &WinFlowPalette) -> Kit {
    let mut kit = Kit::neutral(p.a11y.dark);
    kit.c.bg_accent = p.accent;
    kit.c.border_focus = p.accent_ring;
    if !p.a11y.dark {
        kit.c.layer_04 = oklch(0.865, 0.007, 95.0);
    }
    kit
}

/// Convenience wrapper for callers that only have dark/light boolean.
#[allow(dead_code)]
pub(crate) fn app_kit(dark: bool) -> Kit {
    app_kit_for(&WinFlowPalette::for_dark(dark))
}

// ---------------------------------------------------------------------------
// Unified Geometric Stroke Icon Set (16x16 viewBox, consistent stroke caps)
// ---------------------------------------------------------------------------

pub(crate) static ICON_WAVE: Icon = Icon {
    name: "wf-wave",
    view: 16.0,
    body: r#"<path d="M3.2 6.5V9.5M6.4 3.5V12.5M9.6 5.0V11.0M12.8 6.8V9.2" stroke="currentColor" stroke-width="1.55" stroke-linecap="round"/>"#,
};

pub(crate) static ICON_HOME: Icon = Icon {
    name: "wf-home",
    view: 16.0,
    body: r#"<path d="M2.6 7.0L8 2.6L13.4 7.0V12.8C13.4 13.1 13.1 13.4 12.8 13.4H9.8V9.4H6.2V13.4H3.2C2.9 13.4 2.6 13.1 2.6 12.8Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub(crate) static ICON_INSIGHTS: Icon = Icon {
    name: "wf-insights",
    view: 16.0,
    body: r#"<path d="M2.8 13.2H13.2M4.5 13.2V8.6M8.0 13.2V4.2M11.5 13.2V6.4" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub(crate) static ICON_GLOBE: Icon = Icon {
    name: "wf-globe",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.4" stroke="currentColor" stroke-width="1.3" fill="none"/><ellipse cx="8" cy="8" rx="2.4" ry="5.4" stroke="currentColor" stroke-width="1.2" fill="none"/><path d="M2.8 8H13.2" stroke="currentColor" stroke-width="1.2"/>"#,
};

pub(crate) static ICON_BOOK: Icon = Icon {
    name: "wf-book",
    view: 16.0,
    body: r#"<path d="M3.0 3.4H6.9C7.6 3.4 8 3.9 8 4.6V12.8C7.6 12.2 7.0 11.9 6.3 11.9H3.0V3.4Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" fill="none"/><path d="M13.0 3.4H9.1C8.4 3.4 8 3.9 8 4.6V12.8C8.4 12.2 9.0 11.9 9.7 11.9H13.0V3.4Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" fill="none"/>"#,
};

pub(crate) static ICON_SCISSORS: Icon = Icon {
    name: "wf-snippets",
    view: 16.0,
    body: r#"<circle cx="4.6" cy="4.6" r="1.8" stroke="currentColor" stroke-width="1.3" fill="none"/><circle cx="4.6" cy="11.4" r="1.8" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M6.0 5.9L12.6 11.8M6.0 10.1L12.6 4.2" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

pub(crate) static ICON_SLIDERS: Icon = Icon {
    name: "wf-sliders",
    view: 16.0,
    body: r#"<path d="M2.6 5.2H4.6M7.6 5.2H13.4M2.6 10.8H8.6M11.6 10.8H13.4" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/><circle cx="6.1" cy="5.2" r="1.5" stroke="currentColor" stroke-width="1.3" fill="none"/><circle cx="10.1" cy="10.8" r="1.5" stroke="currentColor" stroke-width="1.3" fill="none"/>"#,
};

pub(crate) static ICON_MIC: Icon = Icon {
    name: "wf-mic",
    view: 16.0,
    body: r#"<rect x="6.0" y="2.2" width="4.0" height="6.8" rx="2.0" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M4.0 7.6C4.0 9.8 5.8 11.5 8.0 11.5C10.2 11.5 12.0 9.8 12.0 7.6M8.0 11.5V13.8M5.8 13.8H10.2" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" fill="none"/>"#,
};

pub(crate) static ICON_SEARCH: Icon = Icon {
    name: "wf-search",
    view: 16.0,
    body: r#"<circle cx="7.0" cy="7.0" r="4.0" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M10.0 10.0L13.2 13.2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub(crate) static ICON_TRASH: Icon = Icon {
    name: "wf-trash",
    view: 16.0,
    body: r#"<path d="M3.2 4.5H12.8M6.0 2.7H10.0M5.0 4.5V12.5C5.0 13.0 5.4 13.4 5.9 13.4H10.1C10.6 13.4 11.0 13.0 11.0 12.5V4.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub(crate) static ICON_CHECK: Icon = Icon {
    name: "wf-check",
    view: 16.0,
    body: r#"<path d="M3.3 8.4L6.4 11.5L12.7 4.7" stroke="currentColor" stroke-width="1.55" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub(crate) static ICON_CLOSE: Icon = Icon {
    name: "wf-close",
    view: 16.0,
    body: r#"<path d="M4.2 4.2L11.8 11.8M11.8 4.2L4.2 11.8" stroke="currentColor" stroke-width="1.65" stroke-linecap="round"/>"#,
};

pub(crate) static ICON_STOP: Icon = Icon {
    name: "wf-stop",
    view: 16.0,
    body: r#"<rect x="4.5" y="4.5" width="7.0" height="7.0" rx="1.6" fill="currentColor"/>"#,
};

pub(crate) static ICON_DOWNLOAD: Icon = Icon {
    name: "wf-download",
    view: 16.0,
    body: r#"<path d="M8.0 2.6V10.0M5.2 7.4L8.0 10.2L10.8 7.4M3.2 12.8H12.8" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub(crate) static ICON_REFRESH: Icon = Icon {
    name: "wf-refresh",
    view: 16.0,
    body: r#"<path d="M12.8 6.4A5.1 5.1 0 0 0 3.6 5.2M3.2 9.6A5.1 5.1 0 0 0 12.4 10.8M12.8 3.2V6.4H9.6M3.2 12.8V9.6H6.4" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub(crate) static ICON_KEYBOARD: Icon = Icon {
    name: "wf-keyboard",
    view: 16.0,
    body: r#"<rect x="2.2" y="4.2" width="11.6" height="7.6" rx="1.8" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M4.6 7.0H5.4M7.6 7.0H8.4M10.6 7.0H11.4M5.4 9.5H10.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

pub(crate) static ICON_SHIELD: Icon = Icon {
    name: "wf-shield",
    view: 16.0,
    body: r#"<path d="M8.0 2.3L12.8 4.2V7.8C12.8 10.6 10.8 12.7 8.0 13.7C5.2 12.7 3.2 10.6 3.2 7.8V4.2Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" fill="none"/><path d="M6.0 8.1L7.4 9.5L10.2 6.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub(crate) static ICON_FLAME: Icon = Icon {
    name: "wf-flame",
    view: 16.0,
    body: r#"<path d="M8.4 2.3C8.4 4.5 6.3 5.5 6.3 7.8C6.3 9.0 7.1 9.9 8.1 9.9C9.2 9.9 9.9 8.9 9.8 7.6C11.2 8.4 12.0 9.6 12.0 11.0C12.0 12.7 10.3 13.8 8.0 13.8C5.6 13.8 4.0 12.3 4.0 9.9C4.0 7.2 6.2 4.7 8.4 2.3Z" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub(crate) static ICON_CHEVRON_RIGHT: Icon = Icon {
    name: "wf-chevron-right",
    view: 16.0,
    body: r#"<path d="M6.2 4.2L10.0 8.0L6.2 11.8" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub(crate) static ICON_MINUS: Icon = Icon {
    name: "wf-minus",
    view: 16.0,
    body: r#"<path d="M4.0 8.0H12.0" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};

pub(crate) static ICON_ARROW_RIGHT: Icon = Icon {
    name: "wf-arrow-right",
    view: 16.0,
    body: r#"<path d="M3.4 8.0H12.6M9.0 4.4L12.6 8.0L9.0 11.6" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub(crate) static ICON_ALERT: Icon = Icon {
    name: "wf-alert",
    view: 16.0,
    body: r#"<circle cx="8.0" cy="8.0" r="5.4" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M8.0 5.0V8.4M8.0 10.8V11.0" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"/>"#,
};

pub(crate) static ICON_APP: Icon = Icon {
    name: "wf-app",
    view: 16.0,
    body: r#"<rect x="2.6" y="3.0" width="10.8" height="10.0" rx="2.2" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M2.6 6.2H13.4" stroke="currentColor" stroke-width="1.2"/>"#,
};
