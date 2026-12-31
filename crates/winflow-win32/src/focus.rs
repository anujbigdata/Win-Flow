//! Active foreground window & UI Automation editable input detection.
//!
//! Determines whether Win-Flow should auto-paste into the focused control or fall back
//! cleanly to copying the transcript into the Windows clipboard.

use std::cell::RefCell;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextEditPattern,
    IUIAutomationTextPattern2, IUIAutomationValuePattern, UIA_ButtonControlTypeId,
    UIA_CONTROLTYPE_ID, UIA_CheckBoxControlTypeId, UIA_CustomControlTypeId,
    UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_GroupControlTypeId, UIA_ImageControlTypeId, UIA_ListControlTypeId,
    UIA_ListItemControlTypeId, UIA_MenuItemControlTypeId, UIA_PaneControlTypeId,
    UIA_ScrollBarControlTypeId, UIA_TabItemControlTypeId, UIA_TextControlTypeId,
    UIA_TextEditPatternId, UIA_TextPattern2Id, UIA_TreeItemControlTypeId, UIA_ValuePatternId,
    UIA_WindowControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GUI_CARETBLINKING, GUITHREADINFO, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo,
    GetWindowThreadProcessId, IsIconic,
};
use windows::core::{BOOL, PWSTR};
use winflow_core::FocusTarget;

thread_local! {
    static UIA_INSTANCE: RefCell<Option<IUIAutomation>> = const { RefCell::new(None) };
}

/// Opaque verified handle binding a focus probe result to a specific live Win32 window & PID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetWindowToken {
    pub hwnd_raw: isize,
    pub pid: u32,
}

/// Focus classification bundled with its window verification token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbedForeground {
    pub target: FocusTarget,
    pub token: Option<TargetWindowToken>,
}

/// Probes the current Windows foreground window and returns both target classification and a
/// window verification token checked right before text injection.
pub fn probe_foreground_guarded() -> ProbedForeground {
    // SAFETY: Win32 foreground inspection APIs are safe to query from worker threads.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return ProbedForeground {
            target: FocusTarget::NonEditable {
                reason: "No active window".to_owned(),
            },
            token: None,
        };
    }

    // SAFETY: `IsIconic` queries minimized status of a valid HWND.
    if unsafe { IsIconic(hwnd) }.as_bool() {
        return ProbedForeground {
            target: FocusTarget::NonEditable {
                reason: "Foreground window minimized".to_owned(),
            },
            token: None,
        };
    }

    let class_name = window_class_name(hwnd);
    let mut pid = 0u32;
    // SAFETY: `GetWindowThreadProcessId` returns thread ID and writes `pid`.
    let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let process_name = process_exe_name(pid).unwrap_or_else(|| "Active App".to_owned());

    if let Some(shell_reason) = classify_non_editable_shell(&class_name, &process_name) {
        return ProbedForeground {
            target: FocusTarget::NonEditable {
                reason: shell_reason.to_owned(),
            },
            token: None,
        };
    }

    let token = Some(TargetWindowToken {
        hwnd_raw: hwnd.0 as isize,
        pid,
    });
    let (has_caret, focused_edit_class) = inspect_gui_thread_focus(tid);
    if focused_edit_class || is_known_terminal_process(&process_name) {
        return ProbedForeground {
            target: FocusTarget::Editable {
                app_name: process_name,
            },
            token,
        };
    }

    if let Some(uia_verdict) = probe_uia_focus(hwnd, &process_name, has_caret) {
        return ProbedForeground {
            target: uia_verdict,
            token,
        };
    }

    let target = if has_caret || is_known_editor_process(&process_name) {
        FocusTarget::Editable {
            app_name: process_name,
        }
    } else {
        FocusTarget::Unknown {
            app_name: process_name,
        }
    };
    ProbedForeground { target, token }
}

/// Probes the current Windows foreground window and focused control.
pub fn probe_foreground_target() -> FocusTarget {
    probe_foreground_guarded().target
}

/// Verifies immediately before `SendInput` that the foreground window is still active, non-shell,
/// non-UAC/lockscreen, and (when provided) matches the window & PID captured on probe.
pub fn verify_foreground_before_inject(expected: Option<TargetWindowToken>) -> Result<(), String> {
    // SAFETY: Queries current foreground window handle safely.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return Err("No active foreground window".to_owned());
    }
    // SAFETY: Checks minimized state on non-null foreground HWND.
    if unsafe { IsIconic(hwnd) }.as_bool() {
        return Err("Target window was minimized".to_owned());
    }

    let class_name = window_class_name(hwnd);
    let mut pid = 0u32;
    // SAFETY: Reads owning PID of foreground HWND.
    let _ = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let process_name = process_exe_name(pid).unwrap_or_default();
    if let Some(reason) = classify_non_editable_shell(&class_name, &process_name) {
        return Err(reason.to_owned());
    }

    if let Some(tok) = expected {
        let cur_hwnd = hwnd.0 as isize;
        if cur_hwnd != tok.hwnd_raw || (tok.pid != 0 && pid != tok.pid) {
            return Err("Active window changed during dictation — copied safely to clipboard".to_owned());
        }
    }
    Ok(())
}

fn classify_non_editable_shell(class_name: &str, process_name: &str) -> Option<&'static str> {
    if matches!(class_name, "Progman" | "WorkerW") {
        return Some("Desktop focused");
    }
    if matches!(class_name, "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
        return Some("Taskbar focused");
    }
    if process_name.eq_ignore_ascii_case("LockApp.exe")
        || process_name.eq_ignore_ascii_case("LogonUI.exe")
        || process_name.eq_ignore_ascii_case("consent.exe")
        || process_name.eq_ignore_ascii_case("CredentialUIBroker.exe")
    {
        return Some("Protected Windows security screen active");
    }
    None
}

fn is_known_terminal_process(process_name: &str) -> bool {
    let lower = process_name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "windowsterminal.exe"
            | "wt.exe"
            | "cmd.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "alacritty.exe"
            | "wezterm-gui.exe"
            | "mintty.exe"
            | "conemu64.exe"
            | "conemu.exe"
            | "hyper.exe"
    )
}

fn is_known_editor_process(process_name: &str) -> bool {
    let lower = process_name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "antigravity.exe"
            | "code.exe"
            | "code - insiders.exe"
            | "vscodium.exe"
            | "cursor.exe"
            | "windsurf.exe"
            | "zed.exe"
            | "devenv.exe"
            | "notepad.exe"
            | "notepad++.exe"
            | "sublime_text.exe"
            | "winword.exe"
            | "excel.exe"
            | "powerpnt.exe"
            | "onenote.exe"
            | "obsidian.exe"
            | "typora.exe"
            | "logseq.exe"
            | "notion.exe"
            | "chatgpt.exe"
            | "claude.exe"
            | "perplexity.exe"
            | "slack.exe"
            | "discord.exe"
            | "teams.exe"
            | "ms-teams.exe"
            | "telegram.exe"
            | "whatsapp.exe"
            | "whatsapp.root.exe"
            | "pycharm64.exe"
            | "idea64.exe"
            | "clion64.exe"
            | "rustrover64.exe"
            | "webstorm64.exe"
            | "goland64.exe"
            | "rider64.exe"
            | "studio64.exe"
    )
}

fn is_known_edit_window_class(class_name: &str) -> bool {
    let lower = class_name.to_ascii_lowercase();
    lower == "edit"
        || lower.starts_with("richedit")
        || lower == "scintilla"
        || lower == "consolewindowclass"
        || lower == "cascadia_hosting_window_class"
        || lower.contains("textbox")
}

/// Inspects foreground GUI thread caret & focus HWND (`idThread = 0` queries the active
/// foreground thread across UWP/child input threads, falling back to the outer `tid`).
fn inspect_gui_thread_focus(tid: u32) -> (bool, bool) {
    let mut info = GUITHREADINFO {
        cbSize: u32::try_from(size_of::<GUITHREADINFO>()).unwrap_or(0),
        ..Default::default()
    };
    // SAFETY: `cbSize` is properly initialized; `0` targets the system foreground thread.
    let ok = unsafe { GetGUIThreadInfo(0, &mut info) }.is_ok()
        || (tid != 0 && unsafe { GetGUIThreadInfo(tid, &mut info) }.is_ok());
    if !ok {
        return (false, false);
    }
    let blinking = (info.flags & GUI_CARETBLINKING) != Default::default();
    let non_empty_caret = !is_empty_rect(info.rcCaret);
    let caret_hwnd_present = !info.hwndCaret.0.is_null();
    let focus_class_is_edit = !info.hwndFocus.0.is_null()
        && is_known_edit_window_class(&window_class_name(info.hwndFocus));
    (
        blinking || non_empty_caret || caret_hwnd_present,
        focus_class_is_edit,
    )
}

fn is_empty_rect(r: RECT) -> bool {
    r.right <= r.left && r.bottom <= r.top
}

fn window_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    // SAFETY: `buf` is stack-allocated with exact buffer length passed to `GetClassNameW`.
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    let take = usize::try_from(len).unwrap_or(0).min(buf.len());
    buf.get(..take)
        .map(String::from_utf16_lossy)
        .unwrap_or_default()
}

fn process_exe_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: Opens process with read-only limited query permission and closes handle explicitly.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 512];
    let mut len = u32::try_from(buf.len()).unwrap_or(512);
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .is_ok();
    unsafe {
        let _ = CloseHandle(handle);
    }
    if !ok || len == 0 {
        return None;
    }
    let take = usize::try_from(len).unwrap_or(0).min(buf.len());
    let full = buf.get(..take).map(String::from_utf16_lossy)?;
    full.rsplit(['\\', '/']).next().map(str::to_owned)
}

#[derive(Clone, Debug, Default)]
struct UiaFocusSignals {
    is_enabled: bool,
    control_type: UIA_CONTROLTYPE_ID,
    is_read_only: Option<bool>,
    has_text_edit: bool,
    has_live_uia_caret: bool,
    has_keyboard_focus: bool,
    is_keyboard_focusable: bool,
    aria_role: Option<String>,
}

fn read_uia_signals(elem: &IUIAutomationElement) -> Option<UiaFocusSignals> {
    // SAFETY: All `IUIAutomationElement` getters are invoked on a live STA UIA COM pointer.
    let is_enabled = unsafe { elem.CurrentIsEnabled() }
        .map(|b| b.as_bool())
        .unwrap_or(true);
    let control_type = unsafe { elem.CurrentControlType() }.ok()?;
    let is_read_only = unsafe { elem.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
        .ok()
        .and_then(|vp| unsafe { vp.CurrentIsReadOnly() }.ok())
        .map(|b| b.as_bool());
    let has_text_edit =
        unsafe { elem.GetCurrentPatternAs::<IUIAutomationTextEditPattern>(UIA_TextEditPatternId) }
            .is_ok();
    let mut has_live_uia_caret = false;
    if let Ok(tp2) =
        unsafe { elem.GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id) }
    {
        let mut active = BOOL(0);
        if unsafe { tp2.GetCaretRange(&mut active) }.is_ok() && active.as_bool() {
            has_live_uia_caret = true;
        }
    }
    let has_keyboard_focus = unsafe { elem.CurrentHasKeyboardFocus() }
        .map(|b| b.as_bool())
        .unwrap_or(false);
    let is_keyboard_focusable = unsafe { elem.CurrentIsKeyboardFocusable() }
        .map(|b| b.as_bool())
        .unwrap_or(false);
    let aria_role = unsafe { elem.CurrentAriaRole() }
        .ok()
        .map(|b| b.to_string().trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    Some(UiaFocusSignals {
        is_enabled,
        control_type,
        is_read_only,
        has_text_edit,
        has_live_uia_caret,
        has_keyboard_focus,
        is_keyboard_focusable,
        aria_role,
    })
}

fn should_wake_lazy_chromium_ax(signals: &UiaFocusSignals) -> bool {
    [
        UIA_PaneControlTypeId,
        UIA_WindowControlTypeId,
        UIA_DocumentControlTypeId,
    ]
    .contains(&signals.control_type)
        && signals.is_read_only.is_none()
        && !signals.has_text_edit
        && !signals.has_live_uia_caret
        && signals.aria_role.is_none()
}

fn probe_uia_focus(hwnd: HWND, process_name: &str, has_caret: bool) -> Option<FocusTarget> {
    UIA_INSTANCE.with(|slot| {
        if slot.borrow().is_none() {
            // SAFETY: Initializes STA COM once on this thread and creates `CUIAutomation`.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                if let Ok(uia) = CoCreateInstance::<_, IUIAutomation>(
                    &CUIAutomation,
                    None,
                    CLSCTX_INPROC_SERVER,
                ) {
                    *slot.borrow_mut() = Some(uia);
                }
            }
        }

        let guard = slot.borrow();
        let uia = guard.as_ref()?;
        // SAFETY: `uia` is a live `IUIAutomation` COM pointer on this STA thread.
        let mut signals = unsafe { uia.GetFocusedElement() }
            .ok()
            .and_then(|el| read_uia_signals(&el));

        // Chromium / Electron / WebView2 builds its accessibility tree lazily on the first UIA
        // query; nudge `ElementFromHandle(hwnd)` and re-query once if focus returned a bare shell.
        if signals
            .as_ref()
            .is_none_or(should_wake_lazy_chromium_ax)
        {
            // SAFETY: `hwnd` was verified non-null foreground window above.
            let _ = unsafe { uia.ElementFromHandle(hwnd) };
            thread::sleep(Duration::from_millis(15));
            if let Some(refreshed) = unsafe { uia.GetFocusedElement() }
                .ok()
                .and_then(|el| read_uia_signals(&el))
            {
                signals = Some(refreshed);
            }
        }

        let signals = signals?;
        classify_uia_signals(&signals, has_caret, process_name)
    })
}

fn classify_uia_signals(
    signals: &UiaFocusSignals,
    has_caret: bool,
    process_name: &str,
) -> Option<FocusTarget> {
    if !signals.is_enabled {
        return Some(FocusTarget::NonEditable {
            reason: format!("Disabled control in {process_name}"),
        });
    }

    if signals.is_read_only == Some(true) {
        return Some(FocusTarget::NonEditable {
            reason: format!("Read-only field in {process_name}"),
        });
    }

    if [
        UIA_ButtonControlTypeId,
        UIA_CheckBoxControlTypeId,
        UIA_ListControlTypeId,
        UIA_ListItemControlTypeId,
        UIA_TreeItemControlTypeId,
        UIA_MenuItemControlTypeId,
        UIA_TabItemControlTypeId,
        UIA_ImageControlTypeId,
        UIA_ScrollBarControlTypeId,
    ]
    .contains(&signals.control_type)
        && !has_caret
        && !signals.has_live_uia_caret
        && !signals.has_text_edit
    {
        return Some(FocusTarget::NonEditable {
            reason: format!("No text input focused in {process_name}"),
        });
    }

    let aria_is_textbox = matches!(
        signals.aria_role.as_deref(),
        Some("textbox" | "searchbox" | "combobox" | "spinbutton")
    );

    if signals.control_type == UIA_EditControlTypeId
        || aria_is_textbox
        || signals.has_text_edit
        || signals.has_live_uia_caret
        || signals.is_read_only == Some(false)
    {
        return Some(FocusTarget::Editable {
            app_name: process_name.to_owned(),
        });
    }

    if signals.control_type == UIA_DocumentControlTypeId {
        if has_caret || is_known_editor_process(process_name) {
            return Some(FocusTarget::Editable {
                app_name: process_name.to_owned(),
            });
        }
        return Some(FocusTarget::NonEditable {
            reason: format!("No active text input in {process_name}"),
        });
    }

    if [
        UIA_CustomControlTypeId,
        UIA_GroupControlTypeId,
        UIA_TextControlTypeId,
        UIA_PaneControlTypeId,
        UIA_WindowControlTypeId,
    ]
    .contains(&signals.control_type)
        && (has_caret
            || (is_known_editor_process(process_name)
                && (signals.has_keyboard_focus || signals.is_keyboard_focusable)))
    {
        return Some(FocusTarget::Editable {
            app_name: process_name.to_owned(),
        });
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_and_uia_classification_routes_desktop_vs_editors() {
        assert_eq!(
            classify_non_editable_shell("Progman", "explorer.exe"),
            Some("Desktop focused")
        );
        assert_eq!(
            classify_non_editable_shell("Shell_TrayWnd", "explorer.exe"),
            Some("Taskbar focused")
        );
        assert!(is_known_edit_window_class("Edit"));
        assert!(is_known_edit_window_class("RichEditD2DPT"));
        assert!(is_known_editor_process("Antigravity.exe"));

        // 1. Standard Win32/UIA Edit control
        assert_eq!(
            classify_uia_signals(
                &UiaFocusSignals {
                    is_enabled: true,
                    control_type: UIA_EditControlTypeId,
                    is_read_only: Some(false),
                    ..Default::default()
                },
                false,
                "notepad.exe"
            ),
            Some(FocusTarget::Editable {
                app_name: "notepad.exe".to_owned()
            })
        );

        // 2. Chromium/Electron <div contenteditable> or AI composer exposing Document +
        // TextPattern2 active caret or TextEditPattern without ValuePattern
        assert_eq!(
            classify_uia_signals(
                &UiaFocusSignals {
                    is_enabled: true,
                    control_type: UIA_DocumentControlTypeId,
                    has_live_uia_caret: true,
                    ..Default::default()
                },
                false,
                "chrome.exe"
            ),
            Some(FocusTarget::Editable {
                app_name: "chrome.exe".to_owned()
            })
        );
        assert_eq!(
            classify_uia_signals(
                &UiaFocusSignals {
                    is_enabled: true,
                    control_type: UIA_GroupControlTypeId,
                    aria_role: Some("textbox".to_owned()),
                    ..Default::default()
                },
                false,
                "Antigravity.exe"
            ),
            Some(FocusTarget::Editable {
                app_name: "Antigravity.exe".to_owned()
            })
        );

        // 3. Antigravity custom Electron editor element with keyboard focus
        assert_eq!(
            classify_uia_signals(
                &UiaFocusSignals {
                    is_enabled: true,
                    control_type: UIA_CustomControlTypeId,
                    has_keyboard_focus: true,
                    ..Default::default()
                },
                false,
                "Antigravity.exe"
            ),
            Some(FocusTarget::Editable {
                app_name: "Antigravity.exe".to_owned()
            })
        );

        // 4. Static webpage without caret / TextEdit / textbox role still copies to clipboard
        assert_eq!(
            classify_uia_signals(
                &UiaFocusSignals {
                    is_enabled: true,
                    control_type: UIA_DocumentControlTypeId,
                    ..Default::default()
                },
                false,
                "chrome.exe"
            ),
            Some(FocusTarget::NonEditable {
                reason: "No active text input in chrome.exe".to_owned()
            })
        );

        // 5. Read-only Edit still stays non-editable
        assert_eq!(
            classify_uia_signals(
                &UiaFocusSignals {
                    is_enabled: true,
                    control_type: UIA_EditControlTypeId,
                    is_read_only: Some(true),
                    ..Default::default()
                },
                false,
                "notepad.exe"
            ),
            Some(FocusTarget::NonEditable {
                reason: "Read-only field in notepad.exe".to_owned()
            })
        );
    }
}
