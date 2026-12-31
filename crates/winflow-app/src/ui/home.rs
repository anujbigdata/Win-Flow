//! Home page: calm shortcut greeting, 3 Liquid Glass KPI cards, starter checklist + spotlight,
//! and virtualized searchable transcript feed.

use std::borrow::Cow;
use std::time::{SystemTime, UNIX_EPOCH};

use rune::tok::space;
use rune::{Cursor, El, GrowthSpec, ScrollSpec, TextStyle, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, CopyButton, IconButton, IconButtonVariant, Kit, TextInput,
};
use winflow_core::{DeliveryOutcome, TranscriptEntry, TranscriptId};

use crate::bridge::AppCommand;
use crate::theme::{
    ICON_ARROW_RIGHT, ICON_BOOK, ICON_CHECK, ICON_CHEVRON_RIGHT, ICON_FLAME, ICON_SEARCH,
    ICON_SHIELD, ICON_TRASH, ICON_WAVE, WinFlowPalette, radii,
};
use crate::ui::dashboard::{DashboardState, NavTab};
use crate::ui::widgets::{
    format_duration_short, format_relative_time, glass_toolbar, inline_keycap, page_column,
    status_pill, surface_card,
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

    let saved_label = if stats.estimated_time_saved_secs == 0 {
        "Ready to start".to_owned()
    } else if stats.estimated_time_saved_secs < 60 {
        format!("Saved {} s vs typing", stats.estimated_time_saved_secs)
    } else {
        format!("Saved {} min vs typing", stats.estimated_time_saved_secs / 60)
    };

    let greeting = col()
        .key("home-greeting")
        .w_full()
        .gap(8.0)
        .child(
            text(if stats.total_dictations == 0 {
                "Welcome to Win-Flow"
            } else {
                "Ready to dictate"
            })
            .font(TextStyle::new(24.0, 600.0).lh(30.0))
            .color(p.theme.text),
        )
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(
                    text("Hold down")
                        .font(TextStyle::new(13.0, 400.0).lh(18.0))
                        .color(p.theme.text_secondary),
                )
                .child(inline_keycap(p, "CapsLock"))
                .child(
                    text("or quick-tap for hands-free in any textbox.")
                        .font(TextStyle::new(13.0, 400.0).lh(18.0))
                        .color(p.theme.text_secondary),
                ),
        );

    let streak_value = if report.current_streak_days == 0 {
        if stats.total_dictations > 0 {
            "Today".to_owned()
        } else {
            "0 days".to_owned()
        }
    } else if report.current_streak_days == 1 {
        "1 day".to_owned()
    } else {
        format!("{} days", report.current_streak_days)
    };

    let kpi_row = row()
        .key("home-kpi-row")
        .w_full()
        .gap(14.0)
        .child(kpi_card(
            p,
            "kpi-streak",
            &ICON_FLAME,
            "Active streak",
            &streak_value,
            &format!("Best: {} days offline", report.longest_streak_days),
        ))
        .child(kpi_card(
            p,
            "kpi-wpm",
            &ICON_WAVE,
            "Average pace",
            &format!("{} WPM", stats.average_wpm),
            &saved_label,
        ))
        .child(kpi_card(
            p,
            "kpi-words",
            &ICON_BOOK,
            "Total words",
            &stats.total_words.to_string(),
            &format!("{} completed sessions", stats.total_dictations),
        ));

    let guide_row = row()
        .key("home-guide-split")
        .w_full()
        .gap(14.0)
        .child(checklist_card(s, p).grow(1.05).min_w(0.0))
        .child(spotlight_card(p).grow(0.95).min_w(0.0));

    let query = s.history_search.text.trim().to_owned();
    let match_count = matching_count(&s.snapshot.history.entries, &query);

    let search_bar = glass_toolbar(p, "history-toolbar")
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
            "Your transcripts appear here",
            "Speak in English, Hindi, or Hinglish. Win-Flow inserts into focused inputs or automatically copies to your clipboard.",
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
                102.0,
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
                .child(guide_row)
                .child(search_bar)
                .child(list_section),
        )
}

fn kpi_card(
    p: &WinFlowPalette,
    key: &'static str,
    glyph: &'static rune::Icon,
    title: &str,
    value: &str,
    caption: &str,
) -> El {
    surface_card(p, key)
        .grow(1.0)
        .min_w(0.0)
        .padding(16.0)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    text(title.to_owned())
                        .font(TextStyle::new(12.0, 500.0).lh(15.0))
                        .color(p.theme.text_secondary),
                )
                .child(icon(glyph, 14.0).color(p.accent)),
        )
        .child(
            text(value.to_owned())
                .font(TextStyle::new(22.0, 600.0).lh(27.0))
                .color(p.theme.text),
        )
        .child(
            text(caption.to_owned())
                .font(TextStyle::new(11.5, 400.0).lh(15.0))
                .color(p.theme.text_secondary)
                .truncate(),
        )
}

fn checklist_card(s: &DashboardState, p: &WinFlowPalette) -> El {
    let models_ready = s.snapshot.model_statuses.iter().all(|m| m.present);
    let has_dictation = !s.snapshot.history.entries.is_empty();
    let has_vocab = !s.snapshot.dictionary.entries.is_empty();
    let has_snippet = !s.snapshot.dictionary.snippets.is_empty();

    let done_count = [models_ready, has_dictation, has_vocab, has_snippet]
        .into_iter()
        .filter(|&v| v)
        .count();
    let frac = done_count as f32 / 4.0;

    surface_card(p, "home-checklist-card")
        .gap(12.0)
        .child(
            col()
                .gap(6.0)
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .justify_between()
                        .child(
                            text("Get the most out of Win-Flow")
                                .font(TextStyle::new(14.5, 600.0).lh(19.0))
                                .color(p.theme.text),
                        )
                        .child(
                            text(format!("{done_count}/4"))
                                .font(TextStyle::new(11.5, 600.0).lh(14.0))
                                .color(p.accent),
                        ),
                )
                .child(
                    el().w_full()
                        .h(5.0)
                        .radius(2.5)
                        .fill(p.surface_subtle)
                        .child(
                            el().w_frac(frac.max(0.06))
                                .h_full()
                                .radius(2.5)
                                .fill(p.accent),
                        ),
                ),
        )
        .child(checklist_item(
            p,
            "chk-models",
            "Verify 3 selective offline languages",
            models_ready,
            |s| s.languages_modal_open = true,
        ))
        .child(checklist_item(
            p,
            "chk-first",
            "Record your first voice dictation",
            has_dictation,
            |s| s.send(AppCommand::ToggleDictationFromUi),
        ))
        .child(checklist_item(
            p,
            "chk-vocab",
            "Add a custom word spelling",
            has_vocab,
            |s| s.tab = NavTab::Dictionary,
        ))
        .child(checklist_item(
            p,
            "chk-snip",
            "Create a hands-free voice snippet",
            has_snippet,
            |s| s.tab = NavTab::Dictionary,
        ))
}

fn checklist_item(
    p: &WinFlowPalette,
    key: &'static str,
    title: &str,
    done: bool,
    on_press: impl Fn(&mut DashboardState) + 'static,
) -> El {
    let badge = if done {
        el().size(18.0, 18.0)
            .radius(9.0)
            .center()
            .fill(p.accent_soft)
            .child(icon(&ICON_CHECK, 11.0).color(p.accent))
    } else {
        el().size(18.0, 18.0)
            .radius(9.0)
            .border(1.3, p.hairline_strong)
    };

    row()
        .key(key)
        .role("button")
        .label(title)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .px(8.0)
        .py(6.0)
        .radius(radii::CONTROL)
        .continuous_corners()
        .hover(p.theme.hover)
        .center_y()
        .justify_between()
        .on_press(on_press)
        .child(
            row()
                .gap(9.0)
                .center_y()
                .child(badge)
                .child(
                    text(title.to_owned())
                        .font(TextStyle::new(12.5, if done { 400.0 } else { 500.0 }).lh(17.0))
                        .color(if done {
                            p.theme.text_secondary
                        } else {
                            p.theme.text
                        }),
                ),
        )
        .child(icon(&ICON_CHEVRON_RIGHT, 12.0).color(p.theme.text_secondary))
}

fn spotlight_card(p: &WinFlowPalette) -> El {
    let mini_preview = row()
        .key("spotlight-mini-viz")
        .w_full()
        .h(74.0)
        .px(14.0)
        .gap(12.0)
        .center_y()
        .radius(radii::PANEL)
        .continuous_corners()
        .fill(p.surface_subtle)
        .border(1.0, p.hairline)
        .child(
            row()
                .gap(4.0)
                .items_end()
                .h(42.0)
                .child(el().size(9.0, 16.0).radius(3.0).fill(p.chart_scale[1]))
                .child(el().size(9.0, 26.0).radius(3.0).fill(p.chart_scale[2]))
                .child(el().size(9.0, 38.0).radius(3.0).fill(p.chart_scale[4]))
                .child(el().size(9.0, 22.0).radius(3.0).fill(p.chart_scale[3]))
                .child(el().size(9.0, 32.0).radius(3.0).fill(p.chart_scale[4])),
        )
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text("Auto Clipboard Fallback")
                        .font(TextStyle::new(12.0, 600.0).lh(15.0))
                        .color(p.theme.text),
                )
                .child(
                    text("When no input is open, text copies automatically.")
                        .font(TextStyle::new(11.0, 400.0).lh(14.0))
                        .color(p.theme.text_secondary)
                        .wrap()
                        .w_full(),
                ),
        );

    surface_card(p, "home-spotlight-card")
        .gap(10.0)
        .child(mini_preview)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    text("Local Insights & Activity")
                        .font(TextStyle::new(14.5, 600.0).lh(19.0))
                        .color(p.theme.text),
                )
                .child(status_pill(
                    p.success,
                    "100% Offline".to_owned(),
                    p.success_soft,
                    p.success,
                )),
        )
        .child(
            text("Inspect speaking speed, target-app distribution, and 12-week activity streaks privately.")
                .font(TextStyle::new(12.0, 400.0).lh(17.0))
                .color(p.theme.text_secondary)
                .wrap()
                .w_full(),
        )
        .child(
            row()
                .role("button")
                .label("Explore Insights")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .gap(6.0)
                .center_y()
                .on_press(|s: &mut DashboardState| s.tab = NavTab::Insights)
                .child(icon(&ICON_SHIELD, 13.0).color(p.accent))
                .child(
                    text("Explore Insights")
                        .font(TextStyle::new(12.5, 600.0).lh(16.0))
                        .color(p.accent),
                )
                .child(icon(&ICON_ARROW_RIGHT, 12.0).color(p.accent)),
        )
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
        DeliveryOutcome::CopiedToClipboard { reason } => (p.warning, format!("Copied ({reason})")),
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
