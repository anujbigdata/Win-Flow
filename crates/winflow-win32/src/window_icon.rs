//! Windows taskbar and window icon helpers:
//! - Explicit `AppUserModelID` binding so the Taskbar links `--ui-child` to `com.winflow.app`
//! - Class (`GCLP_HICON` / `GCLP_HICONSM`) and window (`WM_SETICON`) icon assignment from the
//!   executable's embedded PE `RT_GROUP_ICON` resource (`winflow.ico`).

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GCLP_HICON, GCLP_HICONSM, GetSystemMetrics, GetWindow, GetWindowTextLengthW,
    GetWindowThreadProcessId, GW_OWNER, HICON, ICON_BIG, ICON_SMALL, IMAGE_ICON, IsWindowVisible,
    LR_SHARED, LoadImageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SendMessageW,
    SetClassLongPtrW, WM_SETICON,
};
use windows::core::{BOOL, PCWSTR};

/// Binds the current process to an explicit Windows `AppUserModelID` so Taskbar buttons and
/// jump lists associate with the installed Start Menu shortcut.
pub fn set_process_app_user_model_id(app_id: &str) -> bool {
    let mut wide: Vec<u16> = app_id.encode_utf16().collect();
    wide.push(0);
    // SAFETY: `wide` is a valid null-terminated UTF-16 string for the duration of the call.
    unsafe { SetCurrentProcessExplicitAppUserModelID(PCWSTR(wide.as_ptr())).is_ok() }
}

struct EnumState {
    pid: u32,
    big_icon: isize,
    small_icon: isize,
    updated: usize,
}

unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` points to a stack-pinned `EnumState` for the duration of `EnumWindows`.
    let state = unsafe { &mut *(lparam.0 as *mut EnumState) };

    let mut win_pid = 0u32;
    // SAFETY: `hwnd` is a valid handle provided by `EnumWindows`, `win_pid` is writable.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut win_pid));
    }
    if win_pid != state.pid {
        return BOOL(1);
    }

    // Only stamp visible, unowned, titled top-level windows (skip hidden winit helper windows).
    // SAFETY: `IsWindowVisible`, `GetWindowTextLengthW`, and `GetWindow` safely inspect `hwnd`.
    let is_visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    let has_title = unsafe { GetWindowTextLengthW(hwnd) > 0 };
    let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }.is_ok_and(|o| !o.0.is_null());
    if !is_visible || !has_title || has_owner {
        return BOOL(1);
    }

    // SAFETY: `hwnd` belongs to the current process; `big_icon` and `small_icon` are shared PE
    // resource `HICON` handles valid for the lifetime of the process.
    unsafe {
        if state.big_icon != 0 {
            SetClassLongPtrW(hwnd, GCLP_HICON, state.big_icon);
            SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(state.big_icon)),
            );
        }
        if state.small_icon != 0 {
            SetClassLongPtrW(hwnd, GCLP_HICONSM, state.small_icon);
            SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(state.small_icon)),
            );
        }
    }
    state.updated += 1;
    BOOL(1)
}

fn load_pe_icon(resource_id: u16, cx: i32, cy: i32) -> Option<HICON> {
    // SAFETY: `GetModuleHandleW(None)` returns the current executable's `HMODULE` without
    // incrementing its reference count.
    let module = unsafe { GetModuleHandleW(None) }.ok()?;
    let res_ptr = usize::from(resource_id) as *const u16;
    // SAFETY: `res_ptr` is an integer resource ID (`MAKEINTRESOURCEW`) with `LR_SHARED`, so
    // Windows manages the handle lifetime and never frees it until process exit.
    let handle = unsafe {
        LoadImageW(
            Some(module.into()),
            PCWSTR(res_ptr),
            IMAGE_ICON,
            cx,
            cy,
            LR_SHARED,
        )
    }
    .ok()?;
    if handle.is_invalid() || handle.0.is_null() {
        None
    } else {
        Some(HICON(handle.0))
    }
}

/// Loads `ICON_BIG` and `ICON_SMALL` from the current executable's embedded PE icon resource
/// (`resource_id`, e.g. `1`) and applies them to every unowned top-level window of the current
/// process via both `SetClassLongPtrW` (`GCLP_HICON` / `GCLP_HICONSM`) and `WM_SETICON`.
///
/// Returns the number of top-level windows updated.
pub fn apply_process_window_icons(resource_id: u16) -> usize {
    // SAFETY: `GetSystemMetrics` queries standard system icon dimensions.
    let (cx_big, cy_big, cx_small, cy_small) = unsafe {
        (
            GetSystemMetrics(SM_CXICON).max(32),
            GetSystemMetrics(SM_CYICON).max(32),
            GetSystemMetrics(SM_CXSMICON).max(16),
            GetSystemMetrics(SM_CYSMICON).max(16),
        )
    };

    let big_icon = load_pe_icon(resource_id, cx_big, cy_big)
        .map(|h| h.0 as isize)
        .unwrap_or(0);
    let small_icon = load_pe_icon(resource_id, cx_small, cy_small)
        .map(|h| h.0 as isize)
        .unwrap_or(0);

    if big_icon == 0 && small_icon == 0 {
        return 0;
    }

    // SAFETY: `GetCurrentProcessId` has no preconditions.
    let pid = unsafe { GetCurrentProcessId() };
    let mut state = EnumState {
        pid,
        big_icon,
        small_icon,
        updated: 0,
    };
    let state_ptr = (&raw mut state) as isize;
    // SAFETY: `enum_windows_cb` only mutates `state` synchronously during `EnumWindows`.
    let _ = unsafe { EnumWindows(Some(enum_windows_cb), LPARAM(state_ptr)) };
    state.updated
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_user_model_id_succeeds() {
        assert!(set_process_app_user_model_id("com.winflow.app"));
    }

    #[test]
    fn apply_process_window_icons_does_not_panic_without_windows() {
        let updated = apply_process_window_icons(1);
        assert_eq!(updated, 0);
    }
}
