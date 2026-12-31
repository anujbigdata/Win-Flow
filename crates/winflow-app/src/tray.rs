//! System tray icon rendering and dynamic context menu for Win-Flow.

use rune::{Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};
use winflow_core::LanguageMode;

use crate::bridge::{AppCommand, AppBridge};

/// Generates a crisp 44x44 RGBA microphone-ring icon for the Windows notification area.
pub(crate) fn tray_icon(listening: bool) -> TrayIcon {
    const SIZE: u32 = 44;
    let center = (SIZE as f32 - 1.0) * 0.5;
    let rgb = if listening {
        [239_u8, 88, 72]
    } else {
        [232_u8, 244, 248]
    };

    let mut pixels = vec![0_u8; (SIZE * SIZE * 4) as usize];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();

            // Outer glowing ring + stylized microphone capsule center.
            let ring = (1.6 - (dist - 14.0).abs()).clamp(0.0, 1.0);
            let inner = if listening {
                (6.2 - dist).clamp(0.0, 1.0)
            } else {
                let in_capsule = dx.abs() <= 3.6 && (-6.5..=4.5).contains(&dy);
                let capsule = if in_capsule {
                    1.0
                } else if dy < -2.5 {
                    (3.6 - (dx * dx + (dy + 2.8) * (dy + 2.8)).sqrt()).clamp(0.0, 1.0)
                } else {
                    (3.6 - (dx * dx + (dy - 1.2) * (dy - 1.2)).sqrt()).clamp(0.0, 1.0)
                };
                let stem = if dx.abs() <= 1.1 && (4.5..=9.2).contains(&dy) {
                    0.95
                } else {
                    0.0
                };
                capsule.max(stem)
            };

            #[allow(clippy::cast_possible_truncation)]
            let alpha = (ring.max(inner) * 255.0).clamp(0.0, 255.0).round() as u8;
            let idx = ((y * SIZE + x) * 4) as usize;
            if let Some(px) = pixels.get_mut(idx..idx + 4) {
                px.copy_from_slice(&[rgb[0], rgb[1], rgb[2], alpha]);
            }
        }
    }

    TrayIcon::rgba(SIZE, SIZE, pixels)
}

pub(crate) fn tray_menu(language: LanguageMode, listening: bool) -> Vec<TrayItem> {
    vec![
        TrayItem::action("open", "Open Win-Flow"),
        TrayItem::action(
            "toggle_dictation",
            if listening {
                "Stop Dictation"
            } else {
                "Start Dictation"
            },
        ),
        TrayItem::submenu(
            format!("Language ({})", language.display_name()),
            [
                TrayItem::check(
                    "lang_auto",
                    "Auto (English · Hindi · Hinglish)",
                    language == LanguageMode::Auto,
                ),
                TrayItem::check("lang_en", "English only (en)", language == LanguageMode::English),
                TrayItem::check(
                    "lang_hi",
                    "Hindi only (hi-Deva)",
                    language == LanguageMode::Hindi,
                ),
                TrayItem::check(
                    "lang_hinglish",
                    "Hinglish only (hi + en)",
                    language == LanguageMode::Hinglish,
                ),
            ],
        ),
        TrayItem::Separator,
        TrayItem::action("quit", "Quit Win-Flow"),
    ]
}

pub(crate) fn tray_tooltip(language: LanguageMode, listening: bool) -> String {
    if listening {
        format!("Win-Flow · Listening ({})", language.short_badge())
    } else {
        format!(
            "Win-Flow · Hold or tap CapsLock ({})",
            language.display_name()
        )
    }
}

/// Installs the Windows notification area tray icon and binds menu/click events to `bridge`.
pub(crate) fn install_tray(
    language: LanguageMode,
    bridge: AppBridge,
    quit_cb: impl Fn() + Send + Sync + 'static,
) -> Option<Tray> {
    let spec = TraySpec::new("dev.winflow.app", "Win-Flow", tray_icon(false))
        .tooltip(tray_tooltip(language, false))
        .menu(tray_menu(language, false));

    match Tray::new(spec, move |event| match event {
        TrayEvent::Activate { .. } => {
            bridge.send(AppCommand::OpenDashboard);
        }
        TrayEvent::Menu(id) => match id.as_str() {
            "open" => bridge.send(AppCommand::OpenDashboard),
            "toggle_dictation" => bridge.send(AppCommand::ToggleDictationFromUi),
            "lang_auto" => bridge.send(AppCommand::SetLanguage(LanguageMode::Auto)),
            "lang_en" => bridge.send(AppCommand::SetLanguage(LanguageMode::English)),
            "lang_hi" => bridge.send(AppCommand::SetLanguage(LanguageMode::Hindi)),
            "lang_hinglish" => bridge.send(AppCommand::SetLanguage(LanguageMode::Hinglish)),
            "quit" => {
                bridge.send(AppCommand::Shutdown);
                quit_cb();
            }
            _ => {}
        },
        _ => {}
    }) {
        Ok(tray) => Some(tray),
        Err(err) => {
            eprintln!("winflow: system tray unavailable: {err}");
            None
        }
    }
}
