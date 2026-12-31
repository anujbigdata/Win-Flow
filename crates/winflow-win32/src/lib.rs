//! Isolated Win32 boundary for Win-Flow:
//! - Low-level Caps Lock keyboard hook (`WH_KEYBOARD_LL`)
//! - Foreground editable control detection (`IUIAutomation` + `GetGUIThreadInfo`)
//! - Unicode clipboard-paste / `SendInput` text injection
//! - Windows sign-in startup registration

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

#[cfg(target_os = "windows")]
pub mod autostart;
#[cfg(target_os = "windows")]
pub mod caps_hook;
#[cfg(target_os = "windows")]
pub mod elevate;
#[cfg(target_os = "windows")]
pub mod focus;
#[cfg(target_os = "windows")]
pub mod hud_pill;
#[cfg(target_os = "windows")]
pub mod inject;
#[cfg(target_os = "windows")]
pub mod memory;
#[cfg(target_os = "windows")]
pub mod pipe;
#[cfg(target_os = "windows")]
pub mod window_icon;

use winflow_core::CapsLockMode;

/// Returns whether this build targets Windows Win32 hooks and UI Automation.
pub fn platform_supported() -> bool {
    cfg!(target_os = "windows")
}

/// Queries the current Windows Caps Lock toggle state (`VK_CAPITAL` low bit).
pub fn is_caps_lock_toggled(_mode: CapsLockMode) -> bool {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CAPITAL};
        // SAFETY: `GetKeyState` safely reads the `VK_CAPITAL` toggle state bit.
        let state = unsafe { GetKeyState(i32::from(VK_CAPITAL.0)) };
        (state & 1) != 0
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}
