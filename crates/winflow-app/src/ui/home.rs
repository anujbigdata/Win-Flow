//! Home / History page: minimalist horizontal stats ribbon, search toolbar, and
//! content-first virtualized transcript timeline.

use std::borrow::Cow;

use rune::tok::{radius, space};
use rune::{El, GrowthSpec, ScrollSpec, TextStyle, col, el, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, CopyButton, IconButton, IconButtonVariant, Kit, TextInput,
};
use winflow_core::{DeliveryOutcome, TranscriptEntry};

use crate::bridge::AppCommand;
use crate::theme::{ICON_SEARCH, ICON_TRASH, WinFlowPalette};
use crate::ui::dashboard::DashboardState;
use crate::ui::widgets::{
    format_duration_short, format_relative_time, page_column, page_header, surface_card,
};

pub(crate) fn view(s: &DashboardState, p: &WinFlowPalette, kit: &Kit) -> El {
    let stats = s.snapshot.history.stats();
    let saved_label = if stats.estimated_time_saved_secs == 0 {
        "0 s".to_owned()
    } else if stats.estimated_time_saved_secs < 60 {
        format!("{} s", stats.estimated_time_saved_secs)
    } else {
        format!("{} min", stats.estimated_time_saved_secs / 60)
    };
    let query = s.history_search.text.trim().to_owned();
    let match_count = matching_count(&s.snapshot.history.entries, &query);

    let kpi_ribbon = row()
        .key("kpi-ribbon")
        .w_full()
        .py(14.0)
        .px(4.0)
        .radius(radius::LG)
        .fill(p.surface)
        .border(1.0, p.hairline)
        .center_y()
        .child(kpi_cell(p, "kpi-words", &stats.total_words.to_string(), "Words"))
        .child(kpi_divider(p, "kpi-div-1"))
        .child(kpi_cell(
            p,
            "kpi-count",
            &stats.total_dictations.to_string(),
            "Sessions",
        ))
        .child(kpi_divider(p, "kpi-div-2"))
        .child(kpi_cell(
            p,
            "kpi-wpm",
            &format!("{} wpm", stats.average_wpm),
            "Avg Pace",
        ))
        .child(kpi_divider(p, "kpi-div-3"))
        .child(kpi_cell(p, "kpi-saved", &saved_label, "Time Saved"));

    let search_bar = row()
        .key("history-toolbar")
        .w_full()
        .gap(space::S2)
        .center_y()
        .child(
            TextInput::new(&s.history_search)
                .leading_icon(&ICON_SEARCH)
                .placeholder("Search transcripts, target apps, or languages...")
                .clear_button()
                .width(None)
                .on_edit(|s: &mut DashboardState| &mut s.history_search)
                .build(kit)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            Button::new("Clear")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Regular)
                .disabled(s.snapshot.history.entries.is_empty())
                .on_press(|s: &mut DashboardState| s.send(AppCommand::ClearHistory))
                .build(kit),
        );

    let list_section = if s.snapshot.history.entries.is_empty() {
        empty_state(
            p,
            "history-empty-card",
            p.accent,
            "Ready on CapsLock",
            "Hold CapsLock for push-to-talk or quick tap for hands-free dictation. Pastes into focused editors or copies automatically to your clipboard.",
        )
    } else if match_count == 0 {
        empty_state(
            p,
            "history-no-match",
            p.theme.text_secondary,
            "No matching transcripts",
            "Try another keyword or clear the search box.",
        )
    } else {
        let p_copy = *p;
        let kit_copy = kit.clone();
        col()
            .key("history-virtual-list")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                match_count,
                100.0,
                |s: &DashboardState, i| {
                    let q = s.history_search.text.trim();
                    let id = nth_matching(&s.snapshot.history.entries, q, i)
                        .map(|e| e.id)
                        .unwrap_or(0);
                    Cow::Owned(format!("hist-{id}"))
                },
                move |s: &DashboardState, i| {
                    let q = s.history_search.text.trim();
                    if let Some(entry) = nth_matching(&s.snapshot.history.entries, q, i) {
                        history_row(entry, &p_copy, &kit_copy)
                    } else {
                        el().size(1.0, 1.0)
                    }
                },
            )
    };

    col()
        .key("home-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .px(32.0)
        .py(28.0)
        .child(
            page_column("home-col")
                .child(page_header(
                    p,
                    "History",
                    "On-device voice transcripts — never leaves your PC.",
                ))
                .child(kpi_ribbon)
                .child(search_bar)
                .child(list_section),
        )
}

fn kpi_cell(p: &WinFlowPalette, key: &'static str, value: &str, label: &str) -> El {
    col()
        .key(key)
        .grow(1.0)
        .min_w(0.0)
        .px(16.0)
        .gap(2.0)
        .child(
            text(value.to_owned())
                .font(TextStyle::new(20.0, 600.0).lh(26.0))
                .color(p.theme.text),
        )
        .child(
            text(label.to_owned())
                .font(TextStyle::new(11.5, 500.0).lh(15.0))
                .color(p.theme.text_secondary),
        )
}

fn kpi_divider(p: &WinFlowPalette, key: &'static str) -> El {
    el().key(key)
        .w(1.0)
        .h(32.0)
        .fill(p.hairline)
        .a11y_hidden()
}

fn empty_state(
    p: &WinFlowPalette,
    key: &'static str,
    dot_color: rune::Color,
    title: &str,
    description: &str,
) -> El {
    surface_card(p, key)
        .py(24.0)
        .px(20.0)
        .gap(6.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(el().size(7.0, 7.0).radius(3.5).fill(dot_color))
                .child(
                    text(title.to_owned())
                        .font(TextStyle::new(14.0, 600.0).lh(19.0))
                        .color(p.theme.text),
                ),
        )
        .child(
            text(description.to_owned())
                .font(TextStyle::new(12.5, 400.0).lh(18.0))
                .color(p.theme.text_secondary)
                .wrap()
                .w_full(),
        )
}

fn history_row(entry: &TranscriptEntry, p: &WinFlowPalette, kit: &Kit) -> El {
    let entry_id = entry.id;
    let (dot_color, delivery_summary) = match &entry.delivery {
        DeliveryOutcome::Pasted { app_name } => (p.success, format!("Pasted in {app_name}")),
        DeliveryOutcome::CopiedToClipboard { reason } => {
            (p.warning, format!("Copied ({reason})"))
        }
    };

    let meta_text = format!(
        "{delivery_summary} · {} · {} wpm · {} · {}",
        entry.language.display_name(),
        entry.wpm,
        format_duration_short(entry.duration_ms),
        format_relative_time(entry.created_at_unix_ms),
    );

    let actions = row()
        .gap(2.0)
        .center_y()
        .child(
            CopyButton::new(entry.text.clone())
                .icon_variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .build(kit),
        )
        .child(
            IconButton::new(&ICON_TRASH)
                .variant(IconButtonVariant::GhostDanger)
                .control_size(ControlSize::Small)
                .help("Delete transcript")
                .on_press(move |s: &mut DashboardState| {
                    s.send(AppCommand::DeleteHistoryEntry(entry_id));
                })
                .build(kit),
        );

    let card = col()
        .key("hist-card")
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(6.0)
        .radius(radius::LG)
        .fill(p.surface)
        .border(1.0, p.hairline)
        .child(
            text(entry.text.clone())
                .font(TextStyle::new(13.5, 400.0).lh(19.0))
                .color(p.theme.text)
                .wrap()
                .w_full(),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .gap(space::S2)
                .child(
                    row()
                        .gap(7.0)
                        .center_y()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(el().size(6.0, 6.0).radius(3.0).fill(dot_color))
                        .child(
                            text(meta_text)
                                .font(TextStyle::new(11.5, 400.0).lh(15.0))
                                .color(p.theme.text_secondary),
                        ),
                )
                .child(actions),
        );

    col().w_full().pb(8.0).child(card)
}

fn entry_matches(entry: &TranscriptEntry, q: &str) -> bool {
    if q.is_empty() {
        return true;
    }
    let needle = q.to_lowercase();
    entry.text.to_lowercase().contains(&needle)
        || entry.language.display_name().to_lowercase().contains(&needle)
        || match &entry.delivery {
            DeliveryOutcome::Pasted { app_name } => app_name.to_lowercase().contains(&needle),
            DeliveryOutcome::CopiedToClipboard { reason } => {
                reason.to_lowercase().contains(&needle)
            }
        }
}

fn matching_count(entries: &[TranscriptEntry], q: &str) -> usize {
    if q.is_empty() {
        entries.len()
    } else {
        entries.iter().filter(|e| entry_matches(e, q)).count()
    }
}

fn nth_matching<'a>(
    entries: &'a [TranscriptEntry],
    q: &str,
    idx: usize,
) -> Option<&'a TranscriptEntry> {
    if q.is_empty() {
        entries.get(idx)
    } else {
        entries.iter().filter(|e| entry_matches(e, q)).nth(idx)
    }
}
