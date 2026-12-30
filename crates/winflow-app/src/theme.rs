//! Minimalist visual design tokens, color system, and vector glyphs for Win-Flow.

use rune::tok::{self, Theme};
use rune::{Color, Icon, oklch};
use rune_kit::Kit;

/// Refined monochrome palette accented with a single crisp teal signature.
#[derive(Clone, Copy)]
pub(crate) struct WinFlowPalette {
    pub theme: Theme,
    pub canvas: Color,
    pub sidebar_bg: Color,
    pub surface: Color,
    pub surface_subtle: Color,
    pub hairline: Color,
    pub hairline_strong: Color,
    pub accent: Color,
    pub accent_soft: Color,
    pub hud_bg: Color,
    pub hud_border: Color,
    pub hud_text: Color,
    pub hud_muted: Color,
    pub recording_dot: Color,
    pub success: Color,
    pub warning: Color,
    pub danger: Color,
}

impl WinFlowPalette {
    pub(crate) fn for_dark(dark: bool) -> Self {
        let theme = tok::theme(dark);
        let accent = if dark {
            oklch(0.74, 0.135, 188.0)
        } else {
            oklch(0.51, 0.145, 192.0)
        };
        let accent_soft = if dark {
            oklch(0.24, 0.045, 190.0).alpha(0.55)
        } else {
            oklch(0.952, 0.022, 192.0)
        };

        let (canvas, sidebar_bg, surface, surface_subtle, hairline, hairline_strong) = if dark {
            (
                oklch(0.145, 0.007, 255.0),
                oklch(0.122, 0.006, 255.0),
                oklch(0.178, 0.008, 255.0),
                oklch(0.205, 0.008, 255.0),
                Color::WHITE.alpha(0.065),
                Color::WHITE.alpha(0.115),
            )
        } else {
            (
                oklch(0.985, 0.003, 255.0),
                oklch(0.962, 0.004, 255.0),
                Color::WHITE,
                oklch(0.945, 0.005, 255.0),
                Color::BLACK.alpha(0.075),
                Color::BLACK.alpha(0.13),
            )
        };

        Self {
            theme,
            canvas,
            sidebar_bg,
            surface,
            surface_subtle,
            hairline,
            hairline_strong,
            accent,
            accent_soft,
            hud_bg: oklch(0.13, 0.012, 255.0).alpha(0.95),
            hud_border: Color::WHITE.alpha(0.12),
            hud_text: oklch(0.96, 0.004, 240.0),
            hud_muted: oklch(0.70, 0.010, 240.0),
            recording_dot: oklch(0.67, 0.20, 24.0),
            success: if dark {
                oklch(0.74, 0.15, 154.0)
            } else {
                oklch(0.52, 0.15, 154.0)
            },
            warning: if dark {
                oklch(0.78, 0.14, 76.0)
            } else {
                oklch(0.58, 0.15, 72.0)
            },
            danger: oklch(0.65, 0.20, 24.0),
        }
    }

    /// Frequency-graded waveform bar color across the 12-band equalizer.
    pub(crate) fn hud_bar_color(&self, index: usize, total: usize, locked: bool) -> Color {
        let frac = if total <= 1 {
            0.5
        } else {
            let center = (total - 1) as f32 * 0.5;
            1.0 - ((index as f32 - center).abs() / center)
        };
        if locked {
            oklch(0.72 + 0.12 * frac, 0.16, 25.0 + 18.0 * frac)
        } else {
            oklch(0.73 + 0.12 * frac, 0.14, 196.0 - 26.0 * frac)
        }
    }
}

/// Builds the `rune-kit` token set tuned with Win-Flow's minimalist teal accent.
pub(crate) fn app_kit(dark: bool) -> Kit {
    let p = WinFlowPalette::for_dark(dark);
    let mut kit = Kit::neutral(dark);
    kit.c.bg_accent = p.accent;
    kit.c.border_focus = p.accent;
    if !dark {
        kit.c.layer_04 = oklch(0.865, 0.007, 255.0);
    }
    kit
}

pub(crate) static ICON_WAVE: Icon = Icon {
    name: "wf-wave",
    view: 16.0,
    body: r#"<path d="M3.5 6.2V9.8M6.5 3.6V12.4M9.5 5.2V10.8M12.5 7V9" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
};

pub(crate) static ICON_HOME: Icon = Icon {
    name: "wf-home",
    view: 16.0,
    body: r#"<path d="M2.5 7.2L8 2.7L13.5 7.2V13H9.8V9.2H6.2V13H2.5Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" fill="none"/>"#,
};

pub(crate) static ICON_GLOBE: Icon = Icon {
    name: "wf-globe",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.5" stroke="currentColor" stroke-width="1.25" fill="none"/><ellipse cx="8" cy="8" rx="2.5" ry="5.5" stroke="currentColor" stroke-width="1.15" fill="none"/><path d="M2.8 8H13.2" stroke="currentColor" stroke-width="1.15"/>"#,
};

pub(crate) static ICON_BOOK: Icon = Icon {
    name: "wf-book",
    view: 16.0,
    body: r#"<path d="M3.2 3.4H7.2C8 3.4 8 4.1 8 4.5V12.8C8 12.1 7.2 11.9 6.6 11.9H3.2V3.4Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round" fill="none"/><path d="M12.8 3.4H8.8C8 3.4 8 4.1 8 4.5V12.8C8 12.1 8.8 11.9 9.4 11.9H12.8V3.4Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round" fill="none"/>"#,
};

pub(crate) static ICON_SLIDERS: Icon = Icon {
    name: "wf-sliders",
    view: 16.0,
    body: r#"<path d="M2.8 5H13.2M2.8 11H13.2" stroke="currentColor" stroke-width="1.25" stroke-linecap="round"/><circle cx="5.8" cy="5" r="1.6" fill="currentColor"/><circle cx="10.4" cy="11" r="1.6" fill="currentColor"/>"#,
};

pub(crate) static ICON_MIC: Icon = Icon {
    name: "wf-mic",
    view: 16.0,
    body: r#"<rect x="6" y="2.2" width="4" height="6.8" rx="2" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M4 7.5C4 9.7 5.8 11.4 8 11.4C10.2 11.4 12 9.7 12 7.5M8 11.5V13.8M5.8 13.8H10.2" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" fill="none"/>"#,
};

pub(crate) static ICON_SEARCH: Icon = Icon {
    name: "wf-search",
    view: 16.0,
    body: r#"<circle cx="7" cy="7" r="4.1" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M10.1 10.1L13.2 13.2" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

pub(crate) static ICON_TRASH: Icon = Icon {
    name: "wf-trash",
    view: 16.0,
    body: r#"<path d="M3.2 4.5H12.8M6 2.7H10M5 4.5V12.6C5 13.1 5.4 13.5 5.9 13.5H10.1C10.6 13.5 11 13.1 11 12.6V4.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub(crate) static ICON_CHECK: Icon = Icon {
    name: "wf-check",
    view: 16.0,
    body: r#"<path d="M3.2 8.4L6.4 11.6L12.8 4.8" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
