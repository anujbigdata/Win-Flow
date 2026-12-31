//! Dictionary & Snippets page: personal hotword overrides and spoken voice expansions
//! presented in quiet hairline-divided groups.

use rune::tok::space;
use rune::{El, ScrollSpec, TextEdit, TextStyle, col, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Switch, TextInput,
};

use crate::bridge::AppCommand;
use crate::theme::{ICON_ARROW_RIGHT, ICON_BOOK, ICON_SCISSORS, ICON_TRASH, WinFlowPalette};
use crate::ui::dashboard::DashboardState;
use crate::ui::widgets::{grouped_card, hairline, page_column, page_header, section_kicker};

pub(crate) fn view(s: &DashboardState, p: &WinFlowPalette, kit: &Kit) -> El {
    let vocab_count = if s.snapshot.dictionary.entries.len() == 1 {
        "1 rule".to_owned()
    } else {
        format!("{} rules", s.snapshot.dictionary.entries.len())
    };

    let vocab_form = row()
        .key("vocab-form")
        .w_full()
        .py(12.0)
        .gap(space::S2)
        .center_y()
        .child(
            TextInput::new(&s.dict_spoken)
                .placeholder("Spoken phrase (e.g. tiny asr)")
                .width(None)
                .on_edit(|s: &mut DashboardState| &mut s.dict_spoken)
                .build(kit)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            TextInput::new(&s.dict_written)
                .placeholder("Preferred spelling (e.g. TinyASR)")
                .width(None)
                .on_edit(|s: &mut DashboardState| &mut s.dict_written)
                .on_submit(|s: &mut DashboardState, _| submit_vocab(s))
                .build(kit)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            Button::new("Add Word")
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Regular)
                .on_press(submit_vocab)
                .build(kit),
        );

    let mut vocab_card = grouped_card(p, "vocab-card").child(vocab_form);

    if s.snapshot.dictionary.entries.is_empty() {
        vocab_card = vocab_card.child(hairline(p, "vocab-empty-sep")).child(
            row().w_full().py(12.0).child(
                text("No custom words yet. Added spellings boost TinyASR context biasing and enforce exact casing.")
                    .font(TextStyle::new(12.5, 400.0).lh(17.0))
                    .color(p.theme.text_secondary)
                    .wrap()
                    .w_full(),
            ),
        );
    } else {
        for (i, entry) in s.snapshot.dictionary.entries.iter().enumerate() {
            let id = entry.id;
            vocab_card = vocab_card.child(hairline(p, format!("vocab-sep-{i}"))).child(
                row()
                    .key(format!("vocab-{id}"))
                    .w_full()
                    .py(10.0)
                    .center_y()
                    .justify_between()
                    .gap(space::S3)
                    .child(
                        row()
                            .gap(8.0)
                            .center_y()
                            .grow(1.0)
                            .min_w(0.0)
                            .child(
                                text(entry.spoken.clone())
                                    .font(TextStyle::new(13.0, 400.0).lh(18.0))
                                    .color(p.theme.text_secondary),
                            )
                            .child(
                                rune::icon(&ICON_ARROW_RIGHT, 12.0).color(p.theme.text_secondary),
                            )
                            .child(
                                text(entry.replacement.clone())
                                    .font(TextStyle::new(13.5, 500.0).lh(18.0))
                                    .color(p.theme.text),
                            ),
                    )
                    .child(
                        row()
                            .gap(space::S2)
                            .center_y()
                            .child(
                                Switch::new(entry.enabled)
                                    .label("Enable word rule")
                                    .hide_label()
                                    .on_toggle(move |s: &mut DashboardState| {
                                        s.send(AppCommand::ToggleDictionaryEntry(id));
                                    })
                                    .build(kit),
                            )
                            .child(
                                IconButton::new(&ICON_TRASH)
                                    .variant(IconButtonVariant::GhostDanger)
                                    .control_size(ControlSize::Small)
                                    .help("Remove word rule")
                                    .on_press(move |s: &mut DashboardState| {
                                        s.send(AppCommand::RemoveDictionaryEntry(id));
                                    })
                                    .build(kit),
                            ),
                    ),
            );
        }
    }

    let snippet_count = if s.snapshot.dictionary.snippets.len() == 1 {
        "1 snippet".to_owned()
    } else {
        format!("{} snippets", s.snapshot.dictionary.snippets.len())
    };

    let snippet_form = row()
        .key("snippet-form")
        .w_full()
        .py(12.0)
        .gap(space::S2)
        .center_y()
        .child(
            TextInput::new(&s.snippet_trigger)
                .placeholder("Spoken trigger (e.g. my email)")
                .width(None)
                .on_edit(|s: &mut DashboardState| &mut s.snippet_trigger)
                .build(kit)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            TextInput::new(&s.snippet_expansion)
                .placeholder("Expanded template text")
                .width(None)
                .on_edit(|s: &mut DashboardState| &mut s.snippet_expansion)
                .on_submit(|s: &mut DashboardState, _| submit_snippet(s))
                .build(kit)
                .grow(1.5)
                .min_w(0.0),
        )
        .child(
            Button::new("Add Snippet")
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Regular)
                .on_press(submit_snippet)
                .build(kit),
        );

    let mut snippets_card = grouped_card(p, "snippets-card").child(snippet_form);

    if s.snapshot.dictionary.snippets.is_empty() {
        snippets_card = snippets_card.child(hairline(p, "snip-empty-sep")).child(
            row().w_full().py(12.0).child(
                text("Say a trigger phrase alone — like \"my calendar link\" — to expand it into your full template.")
                    .font(TextStyle::new(12.5, 400.0).lh(17.0))
                    .color(p.theme.text_secondary)
                    .wrap()
                    .w_full(),
            ),
        );
    } else {
        for (i, snip) in s.snapshot.dictionary.snippets.iter().enumerate() {
            let id = snip.id;
            snippets_card = snippets_card.child(hairline(p, format!("snip-sep-{i}"))).child(
                row()
                    .key(format!("snip-{id}"))
                    .w_full()
                    .py(10.0)
                    .center_y()
                    .justify_between()
                    .gap(space::S3)
                    .child(
                        col()
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .gap(2.0)
                            .child(
                                text(format!("\"{}\"", snip.trigger))
                                    .font(TextStyle::new(12.0, 600.0).lh(16.0))
                                    .color(p.accent),
                            )
                            .child(
                                text(snip.expansion.clone())
                                    .font(TextStyle::new(13.0, 400.0).lh(18.0))
                                    .color(p.theme.text)
                                    .wrap()
                                    .w_full(),
                            ),
                    )
                    .child(
                        row()
                            .gap(space::S2)
                            .center_y()
                            .child(
                                Switch::new(snip.enabled)
                                    .label("Enable snippet")
                                    .hide_label()
                                    .on_toggle(move |s: &mut DashboardState| {
                                        s.send(AppCommand::ToggleSnippet(id));
                                    })
                                    .build(kit),
                            )
                            .child(
                                IconButton::new(&ICON_TRASH)
                                    .variant(IconButtonVariant::GhostDanger)
                                    .control_size(ControlSize::Small)
                                    .help("Remove snippet")
                                    .on_press(move |s: &mut DashboardState| {
                                        s.send(AppCommand::RemoveSnippet(id));
                                    })
                                    .build(kit),
                            ),
                    ),
            );
        }
    }

    col()
        .key("dictionary-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .px(32.0)
        .py(28.0)
        .child(
            page_column("dictionary-col")
                .child(page_header(
                    p,
                    "Dictionary",
                    "Teach Win-Flow your domain terms, names, and instant voice expansions.",
                ))
                .child(
                    col()
                        .gap(space::S2)
                        .child(section_header_row(p, &ICON_BOOK, "Personal Vocabulary", vocab_count))
                        .child(vocab_card),
                )
                .child(
                    col()
                        .gap(space::S2)
                        .child(section_header_row(p, &ICON_SCISSORS, "Voice Snippets", snippet_count))
                        .child(snippets_card),
                ),
        )
}

fn section_header_row(
    p: &WinFlowPalette,
    glyph: &'static rune::Icon,
    title: &str,
    count_label: String,
) -> El {
    row()
        .w_full()
        .center_y()
        .justify_between()
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(rune::icon(glyph, 13.0).color(p.accent))
                .child(section_kicker(p, title)),
        )
        .child(
            text(count_label)
                .font(TextStyle::new(11.5, 400.0).lh(15.0))
                .color(p.theme.text_secondary),
        )
}

fn submit_vocab(s: &mut DashboardState) {
    let spoken = s.dict_spoken.text.trim().to_owned();
    let replacement = s.dict_written.text.trim().to_owned();
    if spoken.is_empty() || replacement.is_empty() {
        return;
    }
    s.dict_spoken = TextEdit::new("");
    s.dict_written = TextEdit::new("");
    s.send(AppCommand::AddDictionaryEntry {
        spoken,
        replacement,
    });
}

fn submit_snippet(s: &mut DashboardState) {
    let trigger = s.snippet_trigger.text.trim().to_owned();
    let expansion = s.snippet_expansion.text.trim().to_owned();
    if trigger.is_empty() || expansion.is_empty() {
        return;
    }
    s.snippet_trigger = TextEdit::new("");
    s.snippet_expansion = TextEdit::new("");
    s.send(AppCommand::AddSnippet { trigger, expansion });
}
