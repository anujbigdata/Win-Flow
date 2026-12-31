//! Home page: quiet shortcut line, compact metrics, and searchable transcript history.

use std::borrow::Cow;
use std::time::{SystemTime, UNIX_EPOCH};

use rune::tok::space;
use rune::{El, ScrollSpec, TextStyle, col, el, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, CopyButton, IconButton, IconButtonVariant, Kit, TextInput,
};
use winflow_core::{DeliveryOutcome, TranscriptEntry, TranscriptId};

use crate::bridge::AppCommand;
use crate::theme::{ICON_SEARCH, ICON_TRASH, WinFlowPalette};
use crate::ui::dashboard::DashboardState;
use crate::ui::widgets::{
    format_duration_short, format_relative_time, glass_toolbar, inline_keycap, page_column,
    surface_card,
};

pub(crate) fn view(s: &DashboardState, p: &WinFlowPalette, kit: &Kit) -> El {
    let now_ms = if s.snapshot.history.entries.iter().all(|e| e.created_at_unix_ms.get() == 0) {
        0
    } else {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0)
    };
    let report = s.snapshot.history.insights(now_ms);
    let stats = report.stats;

    let greeting = row()
        .key("home-greeting")
        .w_full()
        .center_y()
        .justify_between()
        .child(
            text("Home")
                .font(TextStyle::new(22.0, 600.0).lh(28.0))
                .color(p.theme.text),
        )
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(
                    text("Hold")
                        .font(TextStyle::new(12.5, 400.0).lh(16.0))
                        .color(p.theme.text_secondary),
                )
                .child(inline_keycap(p, "CapsLock"))
                .child(
                    text("to dictate")
                        .font(TextStyle::new(12.5, 400.0).lh(16.0))
                        .color(p.theme.text_secondary),
                ),
        );

    let streak_value = if report.current_streak_days == 0 {
        if stats.total_dictations > 0 {
            "Today".to_owned()
        } else {
            "0d".to_owned()
        }
    } else {
        format!("{}d", report.current_streak_days)
    };

    let kpi_row = row()
        .key("home-kpi-row")
        .w_full()
        .gap(12.0)
        .child(kpi_card(p, "kpi-streak", "Streak", &streak_value))
        .child(kpi_card(
            p,
            "kpi-wpm",
            "Average pace",
            &format!("{} WPM", stats.average_wpm),
        ))
        .child(kpi_card(
            p,
            "kpi-words",
            "Total words",
            &stats.total_words.to_string(),
        ));

    let query = s.history_search.text.trim().to_owned();
    let match_count = matching_count(&s.snapshot.history.entries, &query);

    let search_bar = glass_toolbar(p, "history-toolbar")
        .child(
            TextInput::new(&s.history_search)
                .leading_icon(&ICON_SEARCH)
                .placeholder("Search history...")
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
        empty_state(p, "history-empty-card", p.success, "No dictations yet")
    } else if match_count == 0 {
        empty_state(p, "history-no-match", p.theme.text_secondary, "No matches")
    } else {
        let p_copy = *p;
        let kit_copy = kit.clone();
        col()
            .key("history-virtual-list")
            .w_full()
            .growth(rune::GrowthSpec::default())
            .virtual_rows(
                match_count,
                92.0,
                |s: &DashboardState, i| {
                    let q = s.history_search.text.trim();
                    let id = nth_matching(&s.snapshot.history.entries, q, i)
                        .map(|e| e.id)
                        .unwrap_or(TranscriptId::ZERO);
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
                .child(greeting)
                .child(kpi_row)
                .child(search_bar)
                .child(list_section),
        )
}

fn kpi_card(p: &WinFlowPalette, key: &'static str, title: &str, value: &str) -> El {
    surface_card(p, key)
        .grow(1.0)
        .min_w(0.0)
        .padding(16.0)
        .gap(4.0)
        .child(
            text(title.to_owned())
                .font(TextStyle::new(12.0, 500.0).lh(15.0))
                .color(p.theme.text_secondary),
        )
        .child(
            text(value.to_owned())
                .font(TextStyle::new(22.0, 600.0).lh(27.0))
                .color(p.theme.text),
        )
}

fn empty_state(p: &WinFlowPalette, key: &'static str, dot_color: rune::Color, title: &str) -> El {
    surface_card(p, key)
        .py(20.0)
        .px(18.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(el().size(7.0, 7.0).radius(3.5).fill(dot_color))
                .child(
                    text(title.to_owned())
                        .font(TextStyle::new(13.5, 500.0).lh(18.0))
                        .color(p.theme.text_secondary),
                ),
        )
}

fn history_row(entry: &TranscriptEntry, p: &WinFlowPalette, kit: &Kit) -> El {
    let entry_id = entry.id;
    let (dot_color, delivery_summary) = match &entry.delivery {
        DeliveryOutcome::Pasted { app_name } => (p.success, app_name.clone()),
        DeliveryOutcome::CopiedToClipboard { .. } => (p.warning, "Clipboard".to_owned()),
    };

    let meta_text = format!(
        "{delivery_summary} · {} wpm · {} · {}",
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

    let card = surface_card(p, "hist-card")
        .px(16.0)
        .py(12.0)
        .gap(6.0)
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
            DeliveryOutcome::CopiedToClipboard { reason } => reason.to_lowercase().contains(&needle),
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
