//! Settings page: Caps Lock ergonomics, clipboard/paste delivery, WASAPI audio input,
//! smart dedicated-first GPU preference + hardware inspection, and appearance/startup.

use rune::tok::{radius, space};
use rune::{DeviceType, El, ScrollSpec, Spring, TextStyle, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, SegmentedControl};
use winflow_core::{CapsLockMode, GpuPreference, HudPosition, InjectionMethod, ThemePreference};

use crate::bridge::AppCommand;
use crate::gpu::GpuDeviceSummary;
use crate::theme::{ICON_GLOBE, ICON_KEYBOARD, ICON_MIC, ICON_REFRESH, WinFlowPalette};
use crate::ui::dashboard::DashboardState;
use crate::ui::widgets::{
    grouped_card, hairline, page_column, page_header, section_kicker, setting_row,
    setting_toggle_row, status_pill,
};
use crate::updater::{RELEASE_PAGE_URL, UpdatePhase};

pub(crate) fn view(
    s: &DashboardState,
    p: &WinFlowPalette,
    kit: &Kit,
    live_gpu: Option<&GpuDeviceSummary>,
) -> El {
    let cfg = &s.snapshot.settings;

    // 0. Languages & Selective Models quick launcher
    let lang_summary = format!(
        "Active: {} · English, Hindi & Hinglish (3 offline languages)",
        cfg.language.display_name()
    );
    let languages_card = grouped_card(p, "settings-languages-card")
        .child(setting_row(
            p,
            "manage-languages-row",
            "Manage Languages",
            &lang_summary,
            row()
                .gap(8.0)
                .center_y()
                .child(icon(&ICON_GLOBE, 14.0).color(p.accent))
                .child(
                    Button::new("Manage Languages")
                        .variant(ButtonVariant::Outline)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut DashboardState| s.languages_modal_open = true)
                        .build(kit),
                ),
        ))
        .child(hairline(p, "lang-wiz-sep"))
        .child(setting_row(
            p,
            "setup-wizard-row",
            "First-run setup wizard",
            "Revisit guided language downloads, mic permissions, and CapsLock testing.",
            Button::new("Run Setup Wizard")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut DashboardState| {
                    s.onb_step = crate::ui::onboarding::OnboardingStep::Welcome;
                    s.show_onboarding = true;
                })
                .build(kit),
        ));

    // 1. Trigger
    let caps_idx = match cfg.caps_lock_mode {
        CapsLockMode::Hybrid => 0,
        CapsLockMode::HoldOnly => 1,
        CapsLockMode::TapToggle => 2,
    };
    let caps_seg = SegmentedControl::new(&["Hybrid", "Hold Only", "Tap Toggle"], Some(caps_idx))
        .fit()
        .on_pick(|s: &mut DashboardState, idx, _| {
            let mode = match idx {
                1 => CapsLockMode::HoldOnly,
                2 => CapsLockMode::TapToggle,
                _ => CapsLockMode::Hybrid,
            };
            s.update_settings(|c| c.caps_lock_mode = mode);
        })
        .build(kit);

    let trigger_card = grouped_card(p, "settings-trigger-card").child(setting_row(
        p,
        "caps-mode-row",
        "Caps Lock activation mode",
        "Suppresses Windows Caps Lock toggle. Shift + CapsLock toggles real Caps Lock; Esc cancels.",
        row()
            .gap(8.0)
            .center_y()
            .child(icon(&ICON_KEYBOARD, 14.0).color(p.theme.text_secondary))
            .child(caps_seg),
    ));

    // 2. Delivery & Clipboard
    let inj_idx = match cfg.injection_method {
        InjectionMethod::AutoClipboardPaste => 0,
        InjectionMethod::DirectUnicodeTyping => 1,
        InjectionMethod::ClipboardOnly => 2,
    };
    let inj_seg =
        SegmentedControl::new(&["Clipboard Paste", "Unicode Typing", "Clipboard Only"], Some(inj_idx))
            .fit()
            .on_pick(|s: &mut DashboardState, idx, _| {
                let method = match idx {
                    1 => InjectionMethod::DirectUnicodeTyping,
                    2 => InjectionMethod::ClipboardOnly,
                    _ => InjectionMethod::AutoClipboardPaste,
                };
                s.update_settings(|c| c.injection_method = method);
            })
            .build(kit);

    let output_card = grouped_card(p, "settings-output-card")
        .child(setting_row(
            p,
            "inj-method-row",
            "Focused text field delivery",
            "When no editable field is focused, Win-Flow automatically copies to clipboard with a HUD toast.",
            inj_seg,
        ))
        .child(hairline(p, "out-sep-1"))
        .child(setting_toggle_row(
            p,
            kit,
            "restore-clip-row",
            "Restore prior clipboard after pasting",
            "Restores your previous clipboard text once Ctrl+V completes inside an editor.",
            cfg.restore_clipboard_after_paste,
            |s| s.update_settings(|c| c.restore_clipboard_after_paste = !c.restore_clipboard_after_paste),
        ))
        .child(hairline(p, "out-sep-2"))
        .child(setting_toggle_row(
            p,
            kit,
            "unknown-focus-row",
            "Paste into unrecognized windows",
            "Off: unrecognized surfaces safely fall back to clipboard copy instead of Ctrl+V.",
            cfg.paste_in_unrecognized_apps,
            |s| s.update_settings(|c| c.paste_in_unrecognized_apps = !c.paste_in_unrecognized_apps),
        ))
        .child(hairline(p, "out-sep-3"))
        .child(setting_toggle_row(
            p,
            kit,
            "hud-preview-row",
            "Show live words in floating HUD",
            "Streams partial words inside the floating pill while you speak.",
            cfg.show_live_preview_in_hud,
            |s| s.update_settings(|c| c.show_live_preview_in_hud = !c.show_live_preview_in_hud),
        ));

    // 3. Audio Input (WASAPI)
    let mut mic_card = grouped_card(p, "settings-mic-card")
        .child(
            row()
                .key("mic-meter-row")
                .w_full()
                .py(12.0)
                .gap(space::S3)
                .center_y()
                .child(
                    row()
                        .gap(7.0)
                        .center_y()
                        .child(icon(&ICON_MIC, 14.0).color(if s.snapshot.mic_test_active {
                            p.accent
                        } else {
                            p.theme.text_secondary
                        }))
                        .child(
                            text("Input level")
                                .font(TextStyle::new(13.0, 500.0).lh(18.0))
                                .color(p.theme.text),
                        ),
                )
                .child(
                    el().key("mic-meter-track")
                        .grow(1.0)
                        .h(6.0)
                        .radius(3.0)
                        .fill(p.hairline_strong)
                        .child(
                            el().key("mic-meter-fill")
                                .w_full()
                                .h_full()
                                .radius(3.0)
                                .origin(0.0, 0.5)
                                .fill(p.accent)
                                .live_w_frac(
                                    s.bridge
                                        .mic_test_level()
                                        .smooth(Spring::new(0.10, 0.0)),
                                ),
                        ),
                )
                .child(
                    row()
                        .gap(space::S2)
                        .center_y()
                        .child(
                            Button::new(if s.snapshot.mic_test_active {
                                "Stop"
                            } else {
                                "Test Mic"
                            })
                            .variant(if s.snapshot.mic_test_active {
                                ButtonVariant::Danger
                            } else {
                                ButtonVariant::Outline
                            })
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut DashboardState| s.send(AppCommand::ToggleMicTest))
                            .build(kit),
                        )
                        .child(
                            Button::new("Refresh")
                                .variant(ButtonVariant::GhostMuted)
                                .control_size(ControlSize::Small)
                                .on_press(|s: &mut DashboardState| s.send(AppCommand::RefreshDevices))
                                .build(kit),
                        ),
                ),
        )
        .child(hairline(p, "mic-sep-default"))
        .child(mic_choice_row(
            p,
            "mic-system-default",
            None,
            "System Default Microphone",
            "Automatically follows your Windows default communications input",
            cfg.selected_mic_id.is_none(),
        ));

    for (i, dev) in s.snapshot.devices.iter().enumerate() {
        let selected = cfg.selected_mic_id.as_deref() == Some(dev.id.as_str());
        let subtitle = format!(
            "{} Hz · {} ch{}",
            dev.sample_rate,
            dev.channels,
            if dev.is_default { " · Default" } else { "" }
        );
        mic_card = mic_card
            .child(hairline(p, format!("mic-sep-{i}")))
            .child(mic_choice_row(
                p,
                format!("mic-dev-{i}"),
                Some(dev.id.clone()),
                &dev.name,
                &subtitle,
                selected,
            ));
    }

    // 4. Graphics & GPU Rendering
    let gpu_idx = match cfg.gpu_preference {
        GpuPreference::PreferDiscrete => 0,
        GpuPreference::PreferIntegrated => 1,
        GpuPreference::PrimaryDisplay => 2,
    };
    let gpu_seg = SegmentedControl::new(
        &["Dedicated First", "Integrated", "Primary Display"],
        Some(gpu_idx),
    )
    .fit()
    .on_pick(|s: &mut DashboardState, idx, _| {
        let next = match idx {
            1 => GpuPreference::PreferIntegrated,
            2 => GpuPreference::PrimaryDisplay,
            _ => GpuPreference::PreferDiscrete,
        };
        s.update_settings(|c| c.gpu_preference = next);
    })
    .build(kit);

    let active_gpu_summary = match live_gpu {
        Some(gpu) => {
            let dot = match gpu.device_type {
                DeviceType::DiscreteGpu => p.success,
                DeviceType::IntegratedGpu => p.accent,
                _ => p.theme.text_secondary,
            };
            let bg = match gpu.device_type {
                DeviceType::DiscreteGpu => p.accent_soft,
                _ => p.surface_subtle,
            };
            status_pill(
                dot,
                format!("{} · {}", gpu.name, gpu.class_label()),
                bg,
                p.theme.text,
            )
        }
        None => status_pill(
            p.theme.text_secondary,
            "Pending surface init".to_owned(),
            p.surface_subtle,
            p.theme.text_secondary,
        ),
    };

    let detected_list = if s.snapshot.detected_gpus.is_empty() {
        "No hardware adapters reported yet".to_owned()
    } else {
        let joined: Vec<String> = s
            .snapshot
            .detected_gpus
            .iter()
            .map(|g| format!("{} ({})", g.name, g.class_label()))
            .collect();
        format!("Detected: {}", joined.join(" · "))
    };
    let gpu_subtitle = match live_gpu {
        Some(g) => format!("{:?} active · {detected_list}", g.backend),
        None => detected_list,
    };

    let gpu_card = grouped_card(p, "settings-gpu-card")
        .child(setting_row(
            p,
            "gpu-pref-row",
            "GPU acceleration policy",
            "Dedicated First uses discrete graphics (e.g. NVIDIA/AMD) when available and falls back to iGPU on integrated-only PCs.",
            gpu_seg,
        ))
        .child(hairline(p, "gpu-sep-1"))
        .child(setting_row(
            p,
            "gpu-active-row",
            "Active GPU renderer",
            &gpu_subtitle,
            active_gpu_summary,
        ));

    // 5. Appearance & Startup
    let theme_idx = match cfg.theme {
        ThemePreference::System => 0,
        ThemePreference::Light => 1,
        ThemePreference::Dark => 2,
    };
    let theme_seg = SegmentedControl::new(&["System", "Light", "Dark"], Some(theme_idx))
        .fit()
        .on_pick(|s: &mut DashboardState, idx, _| {
            let next = match idx {
                1 => ThemePreference::Light,
                2 => ThemePreference::Dark,
                _ => ThemePreference::System,
            };
            s.update_settings(|c| c.theme = next);
        })
        .build(kit);

    let hud_pos_idx = match cfg.hud_position {
        HudPosition::BottomCenter => 0,
        HudPosition::TopCenter => 1,
    };
    let hud_pos_seg =
        SegmentedControl::new(&["Bottom Center", "Top Center"], Some(hud_pos_idx))
            .fit()
            .on_pick(|s: &mut DashboardState, idx, _| {
                let next = if idx == 1 {
                    HudPosition::TopCenter
                } else {
                    HudPosition::BottomCenter
                };
                s.update_settings(|c| c.hud_position = next);
            })
            .build(kit);

    let system_card = grouped_card(p, "settings-system-card")
        .child(setting_row(
            p,
            "theme-row",
            "Dashboard theme",
            "Floating HUD always stays dark matte for readability over any window.",
            theme_seg,
        ))
        .child(hairline(p, "sys-sep-1"))
        .child(setting_row(
            p,
            "hud-pos-row",
            "Floating HUD position",
            "Edge where the dictation pill appears on your active monitor.",
            hud_pos_seg,
        ))
        .child(hairline(p, "sys-sep-2"))
        .child(setting_toggle_row(
            p,
            kit,
            "autostart-row",
            "Launch at Windows startup",
            "Starts silently in the system tray (--background) when you sign into Windows.",
            cfg.launch_at_login,
            |s| s.update_settings(|c| c.launch_at_login = !c.launch_at_login),
        ));

    let updates_card = build_updates_card(s, p, kit);

    col()
        .key("settings-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .px(32.0)
        .py(28.0)
        .child(
            page_column("settings-col")
                .child(page_header(
                    p,
                    "Settings",
                    "Caps Lock behavior, text delivery, WASAPI audio, GPU selection, appearance, and updates.",
                ))
                .child(
                    col()
                        .gap(space::S2)
                        .child(section_kicker(p, "Languages"))
                        .child(languages_card),
                )
                .child(
                    col()
                        .gap(space::S2)
                        .child(section_kicker(p, "App & Updates"))
                        .child(updates_card),
                )
                .child(
                    col()
                        .gap(space::S2)
                        .child(section_kicker(p, "Trigger"))
                        .child(trigger_card),
                )
                .child(
                    col()
                        .gap(space::S2)
                        .child(section_kicker(p, "Delivery & Clipboard"))
                        .child(output_card),
                )
                .child(
                    col()
                        .gap(space::S2)
                        .child(section_kicker(p, "Audio Input"))
                        .child(mic_card),
                )
                .child(
                    col()
                        .gap(space::S2)
                        .child(section_kicker(p, "Graphics & GPU Rendering"))
                        .child(gpu_card),
                )
                .child(
                    col()
                        .gap(space::S2)
                        .child(section_kicker(p, "Appearance & Startup"))
                        .child(system_card),
                ),
        )
}

fn build_updates_card(s: &DashboardState, p: &WinFlowPalette, kit: &Kit) -> El {
    let upd = &s.snapshot.update;
    let cfg = &s.snapshot.settings;
    let busy_guard = s.snapshot.is_listening || s.snapshot.downloading_models;

    let edition = if upd.is_portable {
        "Portable edition"
    } else {
        "Installed edition"
    };
    let title = format!("Win-Flow v{} · {edition}", upd.current_version);

    let (subtitle, control) = match &upd.phase {
        UpdatePhase::Disabled { reason } => (
            reason.clone(),
            Button::new("View Releases")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut DashboardState| {
                    s.send(AppCommand::OpenReleaseUrl(RELEASE_PAGE_URL.to_owned()))
                })
                .build(kit),
        ),
        UpdatePhase::Idle => (
            "Signed background updates keep Win-Flow current from GitHub Releases.".to_owned(),
            Button::new("Check for Updates")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut DashboardState| s.send(AppCommand::CheckForUpdates))
                .build(kit),
        ),
        UpdatePhase::Checking => (
            "Checking GitHub Releases for a verified newer release...".to_owned(),
            status_pill(p.accent, "Checking...".to_owned(), p.accent_soft, p.accent),
        ),
        UpdatePhase::Downloading { version } => {
            let sub = match upd.progress_caption() {
                Some(caption) => format!("Downloading v{version} · {caption}"),
                None => format!("Downloading and verifying Win-Flow v{version}..."),
            };
            (
                sub,
                status_pill(
                    p.accent,
                    format!("Downloading v{version}"),
                    p.accent_soft,
                    p.accent,
                ),
            )
        }
        UpdatePhase::Ready { version } => {
            let sub = if busy_guard {
                format!("Win-Flow v{version} verified — finish dictation or model download to restart.")
            } else {
                format!("Win-Flow v{version} is downloaded, verified, and staged for launch.")
            };
            let btn = Button::new("Restart to Update")
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Small)
                .disabled(busy_guard)
                .on_press(|s: &mut DashboardState| s.send(AppCommand::InstallUpdate))
                .build(kit);
            (sub, btn)
        }
        UpdatePhase::Installed { version } => {
            let btn = Button::new("Restart Now")
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Small)
                .disabled(busy_guard)
                .on_press(|s: &mut DashboardState| s.send(AppCommand::InstallUpdate))
                .build(kit);
            (
                format!("Win-Flow v{version} is already installed — restart to switch to it."),
                btn,
            )
        }
        UpdatePhase::Restarting { version } => (
            format!("Applying Win-Flow v{version} and relaunching cleanly..."),
            status_pill(p.accent, "Restarting...".to_owned(), p.accent_soft, p.accent),
        ),
        UpdatePhase::UpToDate => (
            "You are running the latest verified release.".to_owned(),
            row()
                .gap(space::S2)
                .center_y()
                .child(status_pill(
                    p.success,
                    "Up to date".to_owned(),
                    p.surface_subtle,
                    p.theme.text,
                ))
                .child(
                    Button::new("Check Again")
                        .leading(icon(&ICON_REFRESH, 13.0))
                        .variant(ButtonVariant::Outline)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut DashboardState| s.send(AppCommand::CheckForUpdates))
                        .build(kit),
                ),
        ),
        UpdatePhase::DownloadRequired { version, url } => {
            let target_url = url.clone();
            (
                format!(
                    "Win-Flow v{version} is available. This folder is read-only — download the installer directly."
                ),
                Button::new("Download Update")
                    .variant(ButtonVariant::Contrast)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut DashboardState| {
                        s.send(AppCommand::OpenReleaseUrl(target_url.clone()))
                    })
                    .build(kit),
            )
        }
        UpdatePhase::Error { message } => (
            message.clone(),
            Button::new("Retry Check")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut DashboardState| s.send(AppCommand::CheckForUpdates))
                .build(kit),
        ),
    };

    let mut card =
        grouped_card(p, "settings-updates-card").child(setting_row(p, "update-status-row", &title, &subtitle, control));

    if matches!(
        upd.phase,
        UpdatePhase::Downloading { .. } | UpdatePhase::Restarting { .. }
    ) {
        card = card.child(
            col()
                .key("update-progress-wrap")
                .w_full()
                .pb(12.0)
                .child(
                    el().key("update-progress-track")
                        .w_full()
                        .h(6.0)
                        .radius(3.0)
                        .fill(p.hairline_strong)
                        .child(
                            el().key("update-progress-fill")
                                .w_full()
                                .h_full()
                                .radius(3.0)
                                .origin(0.0, 0.5)
                                .fill(p.accent)
                                .live_w_frac(&*s.bridge.update_progress()),
                        ),
                ),
        );
    }

    if let Some(ref notes) = upd.notes
        && matches!(
            upd.phase,
            UpdatePhase::Downloading { .. }
                | UpdatePhase::Ready { .. }
                | UpdatePhase::DownloadRequired { .. }
                | UpdatePhase::Installed { .. }
                | UpdatePhase::Restarting { .. }
        )
    {
        let trimmed = notes.trim();
        let preview = if trimmed.chars().count() > 360 {
            let cut: String = trimmed.chars().take(357).collect();
            format!("{cut}...")
        } else {
            trimmed.to_owned()
        };
        card = card.child(
            col()
                .key("update-notes-wrap")
                .w_full()
                .pb(12.0)
                .child(
                    col()
                        .key("update-notes-box")
                        .w_full()
                        .px(12.0)
                        .py(10.0)
                        .gap(4.0)
                        .radius(radius::MD)
                        .fill(p.surface_subtle)
                        .border(1.0, p.hairline)
                        .child(
                            text("Release notes")
                                .font(TextStyle::new(11.0, 600.0).lh(14.0))
                                .color(p.theme.text_secondary),
                        )
                        .child(
                            text(preview)
                                .font(TextStyle::new(12.0, 400.0).lh(17.0))
                                .color(p.theme.text)
                                .wrap()
                                .w_full(),
                        ),
                ),
        );
    }

    card.child(hairline(p, "upd-sep-1")).child(setting_toggle_row(
        p,
        kit,
        "auto-updates-row",
        "Automatic background updates",
        "Silently downloads and verifies new releases on launch so you can restart in one click.",
        cfg.auto_check_updates,
        |s| s.update_settings(|c| c.auto_check_updates = !c.auto_check_updates),
    ))
}

fn mic_choice_row(
    p: &WinFlowPalette,
    key: impl Into<String>,
    dev_id: Option<String>,
    title: &str,
    subtitle: &str,
    selected: bool,
) -> El {
    let mut ring = el()
        .size(16.0, 16.0)
        .radius(8.0)
        .center()
        .border(1.5, if selected { p.accent } else { p.hairline_strong });
    if selected {
        ring = ring.child(el().size(6.0, 6.0).radius(3.0).fill(p.accent));
    }

    row()
        .key(key.into())
        .role("button")
        .label(title)
        .focusable(true)
        .w_full()
        .px(10.0)
        .py(10.0)
        .my(3.0)
        .radius(radius::MD)
        .fill(if selected { p.accent_soft } else { p.surface })
        .hover(p.theme.hover)
        .center_y()
        .justify_between()
        .gap(space::S3)
        .on_press(move |s: &mut DashboardState| {
            let chosen = dev_id.clone();
            s.update_settings(|c| c.selected_mic_id = chosen);
        })
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(title.to_owned())
                        .font(TextStyle::new(13.5, if selected { 500.0 } else { 400.0 }).lh(18.0))
                        .color(p.theme.text),
                )
                .child(
                    text(subtitle.to_owned())
                        .font(TextStyle::new(11.5, 400.0).lh(15.0))
                        .color(p.theme.text_secondary),
                ),
        )
        .child(ring)
}
