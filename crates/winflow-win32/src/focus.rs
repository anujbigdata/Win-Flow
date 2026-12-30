//! Active foreground window & UI Automation editable input detection.
//!
//! Determines whether Win-Flow should auto-paste into the focused control or fall back
//! cleanly to copying the transcript into the Windows clipboard.

use std::cell::RefCell;

use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationValuePattern, UIA_ButtonControlTypeId,
    UIA_CheckBoxControlTypeId, UIA_ComboBoxControlTypeId, UIA_CONTROLTYPE_ID,
    UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_ImageControlTypeId,
    UIA_ListControlTypeId, UIA_ListItemControlTypeId, UIA_MenuItemControlTypeId,
    UIA_ScrollBarControlTypeId, UIA_TabItemControlTypeId, UIA_TreeItemControlTypeId,
    UIA_ValuePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GUI_CARETBLINKING, GUITHREADINFO, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo,
    GetWindowThreadProcessId, IsIconic,
};
use windows::core::PWSTR;
use winflow_core::FocusTarget;

thread_local! {
    static UIA_INSTANCE: RefCell<Option<IUIAutomation>> = const { RefCell::new(None) };
}

/// Probes the current Windows foreground window and focused control to decide whether
/// dictated text can be pasted directly or should be copied to the clipboard.
pub fn probe_foreground_target() -> FocusTarget {
    // SAFETY: Win32 foreground inspection APIs are thread-safe to read from worker threads.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return FocusTarget::NonEditable {
            reason: "No active window".to_owned(),
        };
    }

    // SAFETY: `IsIconic` queries minimized status of a valid HWND.
    if unsafe { IsIconic(hwnd) }.as_bool() {
        return FocusTarget::NonEditable {
            reason: "Foreground window minimized".to_owned(),
        };
    }

    let class_name = window_class_name(hwnd);
    let mut pid = 0u32;
    // SAFETY: `GetWindowThreadProcessId` returns thread ID and writes `pid`.
    let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let process_name = process_exe_name(pid).unwrap_or_else(|| "Active App".to_owned());

    if let Some(shell_reason) = classify_non_editable_shell(&class_name, &process_name) {
        return FocusTarget::NonEditable {
            reason: shell_reason.to_owned(),
        };
    }

    let has_caret = thread_has_caret(tid);
    if is_known_terminal_process(&process_name) {
        return FocusTarget::Editable {
            app_name: process_name,
        };
    }

    if let Some(uia_verdict) = probe_uia_focus(&process_name, has_caret) {
        return uia_verdict;
    }

    if has_caret {
        return FocusTarget::Editable {
            app_name: process_name,
        };
    }

    FocusTarget::Unknown {
        app_name: process_name,
    }
}

fn classify_non_editable_shell(class_name: &str, process_name: &str) -> Option<&'static str> {
    if matches!(class_name, "Progman" | "WorkerW") {
        return Some("Desktop focused");
    }
    if matches!(class_name, "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
        return Some("Taskbar focused");
    }
    if process_name.eq_ignore_ascii_case("LockApp.exe") {
        return Some("Lock screen active");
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
    )
}

fn is_known_editor_process(process_name: &str) -> bool {
    let lower = process_name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "code.exe"
            | "cursor.exe"
            | "windsurf.exe"
            | "devenv.exe"
            | "notepad.exe"
            | "notepad++.exe"
            | "sublime_text.exe"
            | "winword.exe"
            | "obsidian.exe"
            | "slack.exe"
            | "discord.exe"
            | "teams.exe"
            | "ms-teams.exe"
            | "telegram.exe"
    )
}

fn thread_has_caret(tid: u32) -> bool {
    if tid == 0 {
        return false;
    }
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `cbSize` is properly initialized for `GetGUIThreadInfo`.
    if unsafe { GetGUIThreadInfo(tid, &mut info) }.is_err() {
        return false;
    }
    let blinking = (info.flags & GUI_CARETBLINKING) != Default::default();
    let non_empty_caret = !is_empty_rect(info.rcCaret);
    blinking || non_empty_caret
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
    String::from_utf16_lossy(&buf[..len as usize])
}

fn process_exe_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: Opens process with read-only limited query permission and closes handle explicitly.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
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
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    full.rsplit(['\\', '/']).next().map(str::to_owned)
}

fn probe_uia_focus(process_name: &str, has_caret: bool) -> Option<FocusTarget> {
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
        let elem = unsafe { uia.GetFocusedElement() }.ok()?;
        let enabled = unsafe { elem.CurrentIsEnabled() }.map(|b| b.as_bool()).unwrap_or(true);
        if !enabled {
            return Some(FocusTarget::NonEditable {
                reason: format!("Disabled control in {process_name}"),
            });
        }

        let control_type = unsafe { elem.CurrentControlType() }.ok()?;
        let is_read_only = unsafe { elem.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
            .ok()
            .and_then(|vp| unsafe { vp.CurrentIsReadOnly() }.ok())
            .map(|b| b.as_bool());

        classify_uia_control(control_type, is_read_only, has_caret, process_name)
    })
}

fn classify_uia_control(
    control_type: UIA_CONTROLTYPE_ID,
    is_read_only: Option<bool>,
    has_caret: bool,
    process_name: &str,
) -> Option<FocusTarget> {
    if is_read_only == Some(true) {
        return Some(FocusTarget::NonEditable {
            reason: format!("Read-only field in {process_name}"),
        });
    }

    if control_type == UIA_EditControlTypeId {
        return Some(FocusTarget::Editable {
            app_name: process_name.to_owned(),
        });
    }

    if control_type == UIA_ComboBoxControlTypeId && is_read_only == Some(false) {
        return Some(FocusTarget::Editable {
            app_name: process_name.to_owned(),
        });
    }

    if control_type == UIA_DocumentControlTypeId {
        if is_read_only == Some(false) || has_caret || is_known_editor_process(process_name) {
            return Some(FocusTarget::Editable {
                app_name: process_name.to_owned(),
            });
        }
        return Some(FocusTarget::NonEditable {
            reason: format!("No active text input in {process_name}"),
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
    .contains(&control_type)
        && !has_caret
    {
        return Some(FocusTarget::NonEditable {
            reason: format!("No text input focused in {process_name}"),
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
        assert_eq!(
            classify_uia_control(UIA_EditControlTypeId, Some(false), false, "notepad.exe"),
            Some(FocusTarget::Editable {
                app_name: "notepad.exe".to_owned()
            })
        );
        assert_eq!(
            classify_uia_control(UIA_DocumentControlTypeId, None, false, "chrome.exe"),
            Some(FocusTarget::NonEditable {
                reason: "No active text input in chrome.exe".to_owned()
            })
        );
        assert_eq!(
            classify_uia_control(UIA_EditControlTypeId, Some(true), false, "notepad.exe"),
            Some(FocusTarget::NonEditable {
                reason: "Read-only field in notepad.exe".to_owned()
            })
        );
    }
}
