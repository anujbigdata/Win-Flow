//! Shared modern minimalist UI primitives and formatting helpers for Win-Flow.

use std::time::{SystemTime, UNIX_EPOCH};

use rune::tok::{radius, space, type_};
use rune::{Color, El, TextStyle, col, el, row, text};
use rune_kit::{Kit, Switch};

use crate::theme::WinFlowPalette;
use crate::ui::dashboard::DashboardState;

/// Ideal reading-width wrapper keeping minimalist whitespace balanced on wide windows.
pub(crate) fn page_column(key: &'static str) -> El {
    col().key(key).w_full().max_w(780.0).gap(24.0)
}

/// Editorial page header: refined display title and single muted subtitle line.
pub(crate) fn page_header(p: &WinFlowPalette, title: &str, subtitle: &str) -> El {
    col()
        .key("page-header")
        .gap(4.0)
        .child(
            text(title.to_owned())
                .font(TextStyle::new(22.0, 600.0).lh(28.0))
                .color(p.theme.text),
        )
        .child(
            text(subtitle.to_owned())
                .font(TextStyle::new(13.0, 400.0).lh(18.0))
                .color(p.theme.text_secondary)
                .wrap()
                .w_full(),
        )
}

/// Minimalist quiet surface panel with hairline rim and subtle elevation.
pub(crate) fn surface_card(p: &WinFlowPalette, key: &'static str) -> El {
    col()
        .key(key)
        .w_full()
        .padding(16.0)
        .gap(space::S3)
        .radius(radius::LG)
        .fill(p.surface)
        .border(1.0, p.hairline)
}

/// Compact grouped container for hairline-separated settings rows (no excess outer padding).
pub(crate) fn grouped_card(p: &WinFlowPalette, key: &'static str) -> El {
    col()
        .key(key)
        .w_full()
        .px(16.0)
        .py(4.0)
        .radius(radius::LG)
        .fill(p.surface)
        .border(1.0, p.hairline)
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
pub(crate) fn status_pill(
    dot: Color,
    label: String,
    bg: Color,
    fg: Color,
) -> El {
    row()
        .h(24.0)
        .px(9.0)
        .gap(6.0)
        .center_y()
        .radius(12.0)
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

pub(crate) fn format_duration_short(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms} ms")
    } else {
        let secs = ms as f64 / 1000.0;
        format!("{secs:.1} s")
    }
}

pub(crate) fn format_relative_time(unix_ms: u64) -> String {
    if unix_ms == 0 {
        return "Just now".to_owned();
    }
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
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
