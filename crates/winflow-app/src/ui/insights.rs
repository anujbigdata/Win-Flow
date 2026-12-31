//! Local 100% offline Insights page: WPM arc gauge, target-app breakdown bars,
//! local dictionary/clipboard efficiency, and 12-week calendar streak heatmap.

use std::time::{SystemTime, UNIX_EPOCH};

use rune::shape::{LineCap, Shape};
use rune::tok::space;
use rune::{El, ScrollSpec, TextStyle, col, el, icon, row, text};
use winflow_core::{DayActivityBucket, InsightsReport};

use crate::theme::{
    ICON_APP, ICON_BOOK, ICON_FLAME, ICON_SHIELD, WinFlowPalette, radii,
};
use crate::ui::dashboard::DashboardState;
use crate::ui::widgets::{
    hairline, page_column, status_pill, surface_card, underline_tab,
};

pub(crate) fn view(s: &DashboardState, p: &WinFlowPalette) -> El {
    let now_ms = if s.snapshot.history.entries.iter().all(|e| e.created_at_unix_ms.get() == 0) {
        0
    } else {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0)
    };
    let report = s.snapshot.history.insights(now_ms);
    let subtab = s.insights_subtab;

    let header = row()
        .key("insights-header-row")
        .w_full()
        .center_y()
        .justify_between()
        .gap(space::S3)
        .child(
            col()
                .gap(4.0)
                .child(
                    text("Insights")
                        .font(TextStyle::new(23.0, 600.0).lh(29.0))
                        .color(p.theme.text),
                )
                .child(
                    text("Your voice speed, app habits, and streaks — computed 100% offline.")
                        .font(TextStyle::new(13.0, 400.0).lh(18.0))
                        .color(p.theme.text_secondary),
                ),
        )
        .child(
            row()
                .px(10.0)
                .py(5.0)
                .gap(6.0)
                .center_y()
                .radius(radii::PILL)
                .continuous_corners()
                .fill(p.success_soft)
                .child(icon(&ICON_SHIELD, 13.0).color(p.success))
                .child(
                    text("On-Device Only")
                        .font(TextStyle::new(11.5, 600.0).lh(14.0))
                        .color(p.success),
                ),
        );

    let tab_bar = col()
        .key("insights-tabs-wrap")
        .w_full()
        .child(
            row()
                .key("insights-tabs")
                .gap(24.0)
                .center_y()
                .child(underline_tab(p, "ins-tab-0", "Your Usage", subtab == 0, |s| {
                    s.insights_subtab = 0;
                }))
                .child(underline_tab(
                    p,
                    "ins-tab-1",
                    "Apps & Languages",
                    subtab == 1,
                    |s| {
                        s.insights_subtab = 1;
                    },
                )),
        )
        .child(hairline(p, "insights-tab-line"));

    let body = if subtab == 1 {
        build_breakdown_subtab(s, &report, p)
    } else {
        build_usage_subtab(s, &report, p)
    };

    col()
        .key("insights-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .px(32.0)
        .py(28.0)
        .child(
            page_column("insights-col")
                .child(header)
                .child(tab_bar)
                .child(body),
        )
}

fn build_usage_subtab(s: &DashboardState, report: &InsightsReport, p: &WinFlowPalette) -> El {
    let wpm_card = build_wpm_gauge_card(report, p);
    let fixes_card = build_local_efficiency_card(s, report, p);
    let words_card = build_total_words_card(report, p);

    let top_row = row()
        .key("insights-top-bento")
        .w_full()
        .gap(16.0)
        .child(wpm_card.w(212.0))
        .child(fixes_card.w(224.0))
        .child(words_card.grow(1.0).min_w(0.0));

    let bottom_row = row()
        .key("insights-bottom-bento")
        .w_full()
        .gap(16.0)
        .child(build_app_usage_card(report, p).grow(1.0).min_w(0.0))
        .child(build_streak_heatmap_card(report, p).w(356.0));

    col()
        .key("insights-usage-body")
        .w_full()
        .gap(16.0)
        .child(top_row)
        .child(bottom_row)
}

fn build_wpm_gauge_card(report: &InsightsReport, p: &WinFlowPalette) -> El {
    let wpm = report.stats.average_wpm;
    let frac = (wpm as f32 / 220.0).clamp(0.0, 1.0);
    let track_color = p.hairline_strong;
    let arc_color = *p.chart_scale.get(4).unwrap_or(&p.accent);
    let pace_label = if wpm == 0 {
        "No sessions yet".to_owned()
    } else if report.peak_wpm > wpm {
        format!("Peak {} WPM", report.peak_wpm)
    } else {
        let ratio = (wpm as f32 / 40.0).max(1.0);
        format!("{ratio:.1}x typing speed")
    };

    let gauge = el()
        .key("wpm-arc-gauge")
        .w(152.0)
        .h(92.0)
        .center()
        .shape_with(move |size, _scale| {
            let cx = size[0] * 0.5;
            let cy = size[1] - 12.0;
            let radius = (size[0] * 0.5 - 14.0).min(cy - 8.0).max(20.0);
            let steps = 28usize;

            let arc_points = |end_frac: f32| -> Vec<[f32; 2]> {
                let count = ((steps as f32 * end_frac).round() as usize).max(2);
                let mut pts = Vec::with_capacity(count + 1);
                for i in 0..=count {
                    let t = (i as f32 / steps as f32).min(end_frac);
                    let angle = std::f32::consts::PI * (1.0 - t);
                    pts.push([cx + radius * angle.cos(), cy - radius * angle.sin()]);
                }
                pts
            };

            let track = arc_points(1.0);
            let mut shape = Shape::new().stroke_with(track, false, 11.0, LineCap::Round, track_color);
            if frac > 0.02 {
                let fill = arc_points(frac);
                shape = shape.stroke_with(fill, false, 11.0, LineCap::Round, arc_color);
            }
            shape
        })
        .child(
            col()
                .pt(26.0)
                .items_center()
                .gap(2.0)
                .child(
                    text(if wpm == 0 {
                        "Pace".to_owned()
                    } else {
                        pace_label
                    })
                    .font(TextStyle::new(11.0, 500.0).lh(14.0))
                    .color(p.theme.text_secondary),
                ),
        );

    surface_card(p, "ins-wpm-card")
        .gap(8.0)
        .child(
            text(wpm.to_string())
                .font(TextStyle::new(28.0, 700.0).lh(32.0))
                .color(p.theme.text),
        )
        .child(
            text("WORDS PER MINUTE")
                .font(TextStyle::new(10.5, 600.0).lh(13.0))
                .color(p.theme.text_secondary),
        )
        .child(el().w_full().center().pt(6.0).child(gauge))
}

fn build_local_efficiency_card(
    s: &DashboardState,
    report: &InsightsReport,
    p: &WinFlowPalette,
) -> El {
    let vocab_count = s.snapshot.dictionary.entries.len();
    let snippet_count = s.snapshot.dictionary.snippets.len();
    let active_rules = vocab_count.saturating_add(snippet_count);

    surface_card(p, "ins-efficiency-card")
        .gap(10.0)
        .child(
            text(report.stats.total_dictations.to_string())
                .font(TextStyle::new(28.0, 700.0).lh(32.0))
                .color(p.theme.text),
        )
        .child(
            text("LOCAL SESSIONS")
                .font(TextStyle::new(10.5, 600.0).lh(13.0))
                .color(p.theme.text_secondary),
        )
        .child(hairline(p, "ins-eff-sep"))
        .child(metric_split_row(
            p,
            "Auto-pasted in apps",
            &report.pasted_count.to_string(),
        ))
        .child(metric_split_row(
            p,
            "Clipboard fallback",
            &report.clipboard_fallback_count.to_string(),
        ))
        .child(metric_split_row(
            p,
            "Custom words & snippets",
            &active_rules.to_string(),
        ))
}

fn metric_split_row(p: &WinFlowPalette, label: &str, value: &str) -> El {
    row()
        .w_full()
        .center_y()
        .justify_between()
        .gap(8.0)
        .child(
            text(label.to_owned())
                .font(TextStyle::new(12.5, 400.0).lh(16.0))
                .color(p.theme.text_secondary),
        )
        .child(
            text(value.to_owned())
                .font(TextStyle::new(13.0, 600.0).lh(16.0))
                .color(p.theme.text),
        )
}

fn build_total_words_card(report: &InsightsReport, p: &WinFlowPalette) -> El {
    let words = report.stats.total_words;
    let saved_mins = report.stats.estimated_time_saved_secs / 60;
    let saved_badge = if report.stats.estimated_time_saved_secs == 0 {
        "Ready to dictate".to_owned()
    } else if saved_mins == 0 {
        format!("{}s saved", report.stats.estimated_time_saved_secs)
    } else {
        format!("{saved_mins} min saved")
    };

    let book_pages = (words as f64 / 280.0).max(0.0);
    let flavor = if words == 0 {
        "Hold CapsLock in any app to start tracking offline words.".to_owned()
    } else if book_pages >= 1.0 {
        format!("That's roughly {:.1} pages of clear writing.", book_pages)
    } else {
        "Every session stays private inside local storage.".to_owned()
    };

    // Build crisp proportional bar + neat wrapping legend underneath (prevents segment overflow).
    let (bar, legend_row) = if report.language_breakdown.is_empty() || words == 0 {
        (
            el().key("lang-prop-empty")
                .w_full()
                .h(10.0)
                .radius(5.0)
                .continuous_corners()
                .fill(p.surface_subtle)
                .border(1.0, p.hairline),
            row().key("lang-legend-empty"),
        )
    } else {
        let mut bar_row = row().key("lang-prop-bar").w_full().h(10.0).gap(3.0);
        let mut leg = row().key("lang-prop-legend").w_full().gap(10.0).flex_wrap();
        for (idx, bucket) in report.language_breakdown.iter().take(4).enumerate() {
            let color = *p
                .chart_scale
                .get(4usize.saturating_sub(idx))
                .unwrap_or(&p.accent);
            let weight = (bucket.words as f32).max(1.0);
            bar_row = bar_row.child(
                el().key(format!("lang-seg-{idx}"))
                    .grow(weight)
                    .min_w(4.0)
                    .h_full()
                    .radius(4.0)
                    .continuous_corners()
                    .fill(color),
            );
            leg = leg.child(
                row()
                    .key(format!("lang-leg-{idx}"))
                    .gap(5.0)
                    .center_y()
                    .child(el().size(7.0, 7.0).radius(3.5).fill(color))
                    .child(
                        text(format!("{} · {}", bucket.language.short_badge(), bucket.words))
                            .font(TextStyle::new(11.0, 500.0).lh(14.0))
                            .color(p.theme.text_secondary),
                    ),
            );
        }
        (bar_row, leg)
    };

    surface_card(p, "ins-words-card")
        .gap(10.0)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .gap(space::S2)
                .child(
                    text(words.to_string())
                        .font(TextStyle::new(28.0, 700.0).lh(32.0))
                        .color(p.theme.text),
                )
                .child(status_pill(p.success, saved_badge, p.success_soft, p.success)),
        )
        .child(
            text("TOTAL WORDS DICTATED")
                .font(TextStyle::new(10.5, 600.0).lh(13.0))
                .color(p.theme.text_secondary),
        )
        .child(hairline(p, "ins-words-sep"))
        .child(
            text(flavor)
                .font(TextStyle::new(12.5, 400.0).lh(17.0))
                .color(p.theme.text_secondary)
                .wrap()
                .w_full(),
        )
        .child(bar)
        .child(legend_row)
}

fn build_app_usage_card(report: &InsightsReport, p: &WinFlowPalette) -> El {
    let total_words = report.stats.total_words.max(1);
    let mut card = surface_card(p, "ins-app-usage-card")
        .gap(14.0)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    text("Desktop usage")
                        .font(TextStyle::new(17.0, 600.0).lh(22.0))
                        .color(p.theme.text),
                )
                .child(
                    text(format!("{} TARGETS", report.app_breakdown.len()))
                        .font(TextStyle::new(11.0, 600.0).lh(14.0))
                        .color(p.theme.text_secondary),
                ),
        );

    if report.app_breakdown.is_empty() {
        return card.child(
            text("Target apps (VS Code, Chrome, Notepad, or Desktop Clipboard) appear here once you complete your first dictation.")
                .font(TextStyle::new(12.5, 400.0).lh(18.0))
                .color(p.theme.text_secondary)
                .wrap()
                .w_full(),
        );
    }

    let max_words = report
        .app_breakdown
        .first()
        .map(|a| a.words.max(1))
        .unwrap_or(1);

    for (idx, bucket) in report.app_breakdown.iter().take(5).enumerate() {
        let pct = ((bucket.words * 100) / total_words).max(1);
        let width_frac = (bucket.words as f32 / max_words as f32).clamp(0.14, 1.0);
        let bar_color = *p
            .chart_scale
            .get(4usize.saturating_sub(idx.min(3)))
            .unwrap_or(&p.accent);

        let bar_track = el()
            .grow(1.0)
            .min_w(0.0)
            .h(22.0)
            .child(
                el().w_frac(width_frac)
                    .h_full()
                    .radius(6.0)
                    .continuous_corners()
                    .fill(bar_color)
                    .center()
                    .child(
                        text(format!("{pct}%"))
                            .font(TextStyle::new(11.0, 600.0).lh(13.0))
                            .color(p.cta_fg),
                    ),
            );

        card = card.child(
            row()
                .key(format!("app-usage-{idx}"))
                .w_full()
                .gap(10.0)
                .center_y()
                .child(icon(&ICON_APP, 14.0).color(p.theme.text_secondary))
                .child(
                    row()
                        .w(122.0)
                        .min_w(122.0)
                        .child(
                            text(bucket.app_name.clone())
                                .font(TextStyle::new(12.0, 500.0).lh(15.0))
                                .color(p.theme.text)
                                .truncate(),
                        ),
                )
                .child(bar_track)
                .child(
                    text(format!("{} w", bucket.words))
                        .font(TextStyle::new(11.5, 500.0).lh(14.0))
                        .color(p.theme.text_secondary),
                ),
        );
    }

    card
}

fn build_streak_heatmap_card(report: &InsightsReport, p: &WinFlowPalette) -> El {
    let max_day_words = report
        .heatmap_days
        .iter()
        .map(|d| d.words)
        .max()
        .unwrap_or(0)
        .max(1);

    let day_labels = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let mut labels_col = col().key("hm-dow-col").gap(4.0).mr(4.0);
    for lbl in day_labels {
        labels_col = labels_col.child(
            el().h(15.0).center_y().child(
                text(lbl)
                    .font(TextStyle::new(10.0, 500.0).lh(12.0))
                    .color(p.theme.text_secondary),
            ),
        );
    }

    let mut cols_row = row().key("hm-weeks-row").gap(4.0).child(labels_col);
    for week_idx in 0..12usize {
        let mut week_col = col().key(format!("hm-w-{week_idx}")).gap(4.0);
        for dow_idx in 0..7usize {
            let slot_idx = week_idx * 7 + dow_idx;
            let cell_data = report.heatmap_days.get(slot_idx);
            let cell_color = heatmap_cell_color(cell_data, max_day_words, p);
            let is_today = cell_data.is_some_and(|c| c.is_today);

            let mut box_el = el()
                .size(15.0, 15.0)
                .radius(4.0)
                .continuous_corners()
                .fill(cell_color);
            if is_today {
                box_el = box_el.border(1.4, p.theme.text);
            }
            week_col = week_col.child(box_el);
        }
        cols_row = cols_row.child(week_col);
    }

    let legend = row()
        .key("hm-legend")
        .w_full()
        .center_y()
        .justify_between()
        .child(
            row()
                .gap(5.0)
                .center_y()
                .child(
                    text("Less")
                        .font(TextStyle::new(10.5, 400.0).lh(13.0))
                        .color(p.theme.text_secondary),
                )
                .child(el().size(11.0, 11.0).radius(3.0).fill(p.chart_scale[0]))
                .child(el().size(11.0, 11.0).radius(3.0).fill(p.chart_scale[1]))
                .child(el().size(11.0, 11.0).radius(3.0).fill(p.chart_scale[2]))
                .child(el().size(11.0, 11.0).radius(3.0).fill(p.chart_scale[3]))
                .child(el().size(11.0, 11.0).radius(3.0).fill(p.chart_scale[4]))
                .child(
                    text("More")
                        .font(TextStyle::new(10.5, 400.0).lh(13.0))
                        .color(p.theme.text_secondary),
                ),
        )
        .child(
            row()
                .gap(5.0)
                .center_y()
                .child(
                    el().size(11.0, 11.0)
                        .radius(3.0)
                        .border(1.3, p.theme.text),
                )
                .child(
                    text("Today")
                        .font(TextStyle::new(10.5, 500.0).lh(13.0))
                        .color(p.theme.text_secondary),
                ),
        );

    surface_card(p, "ins-streak-card")
        .gap(12.0)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(icon(&ICON_FLAME, 15.0).color(p.accent))
                        .child(
                            text(format!("{} day streak", report.current_streak_days))
                                .font(TextStyle::new(17.0, 600.0).lh(22.0))
                                .color(p.theme.text),
                        ),
                )
                .child(
                    text(format!("BEST | {} DAYS", report.longest_streak_days))
                        .font(TextStyle::new(10.5, 600.0).lh(14.0))
                        .color(p.theme.text_secondary),
                ),
        )
        .child(cols_row)
        .child(legend)
}

fn heatmap_cell_color(
    bucket: Option<&DayActivityBucket>,
    max_words: usize,
    p: &WinFlowPalette,
) -> rune::Color {
    let Some(day) = bucket else {
        return p.chart_scale[0];
    };
    if day.words == 0 {
        return p.chart_scale[0];
    }
    let ratio = day.words as f32 / max_words as f32;
    if ratio < 0.25 {
        p.chart_scale[1]
    } else if ratio < 0.50 {
        p.chart_scale[2]
    } else if ratio < 0.80 {
        p.chart_scale[3]
    } else {
        p.chart_scale[4]
    }
}

fn build_breakdown_subtab(s: &DashboardState, report: &InsightsReport, p: &WinFlowPalette) -> El {
    let mut apps_list = surface_card(p, "ins-all-apps-card").gap(10.0).child(
        row()
            .w_full()
            .center_y()
            .gap(8.0)
            .child(icon(&ICON_APP, 14.0).color(p.accent))
            .child(
                text("All Recorded Apps & Targets")
                    .font(TextStyle::new(15.0, 600.0).lh(20.0))
                    .color(p.theme.text),
            ),
    );
    if report.app_breakdown.is_empty() {
        apps_list = apps_list.child(
            text("No transcripts recorded yet.")
                .font(TextStyle::new(12.5, 400.0).lh(17.0))
                .color(p.theme.text_secondary),
        );
    } else {
        for (i, item) in report.app_breakdown.iter().enumerate() {
            apps_list = apps_list
                .child(hairline(p, format!("all-app-sep-{i}")))
                .child(metric_split_row(
                    p,
                    &item.app_name,
                    &format!("{} sessions · {} words", item.sessions, item.words),
                ));
        }
    }

    let mut lang_list = surface_card(p, "ins-all-langs-card").gap(10.0).child(
        row()
            .w_full()
            .center_y()
            .gap(8.0)
            .child(icon(&ICON_BOOK, 14.0).color(p.accent))
            .child(
                text("Language Split (EN · HI · Hinglish)")
                    .font(TextStyle::new(15.0, 600.0).lh(20.0))
                    .color(p.theme.text),
            ),
    );
    if report.language_breakdown.is_empty() {
        lang_list = lang_list.child(
            text("Language breakdown appears after dictating in English, Hindi, or Hinglish.")
                .font(TextStyle::new(12.5, 400.0).lh(17.0))
                .color(p.theme.text_secondary),
        );
    } else {
        for (i, item) in report.language_breakdown.iter().enumerate() {
            lang_list = lang_list
                .child(hairline(p, format!("all-lang-sep-{i}")))
                .child(metric_split_row(
                    p,
                    item.language.display_name(),
                    &format!("{} sessions · {} words", item.sessions, item.words),
                ));
        }
    }

    let _ = s;
    col()
        .key("insights-breakdown-body")
        .w_full()
        .gap(16.0)
        .child(apps_list)
        .child(lang_list)
}
