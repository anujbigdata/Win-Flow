//! Windows `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` startup registration.

use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey,
    RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::core::PCWSTR;

const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "WinFlow";

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Checks whether Win-Flow is currently registered to launch at Windows sign-in.
pub fn is_launch_at_login_enabled() -> bool {
    let subkey = to_wide_nul(RUN_SUBKEY);
    let name = to_wide_nul(VALUE_NAME);
    let mut size: u32 = 0;
    // SAFETY: Queries existence of a `REG_SZ` string value under `HKEY_CURRENT_USER`.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    status.is_ok() && size > 2
}

/// Enables or disables automatic launch of the current Win-Flow executable at sign-in.
pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let quoted_cmd = format!("\"{}\" --background", exe.display());

    let subkey = to_wide_nul(RUN_SUBKEY);
    let name = to_wide_nul(VALUE_NAME);
    let mut hkey = HKEY::default();

    // SAFETY: Opens `HKCU\...\Run` for writing and guarantees `RegCloseKey` before returning.
    unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            KEY_SET_VALUE | KEY_READ,
            &mut hkey,
        )
        .ok()
        .map_err(|e| format!("RegOpenKeyExW failed: {e}"))?;

        let result = if enabled {
            let wide = to_wide_nul(&quoted_cmd);
            let bytes =
                std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * size_of::<u16>());
            RegSetValueExW(hkey, PCWSTR(name.as_ptr()), None, REG_SZ, Some(bytes))
                .ok()
                .map_err(|e| format!("RegSetValueExW failed: {e}"))
        } else {
            let status = RegDeleteValueW(hkey, PCWSTR(name.as_ptr()));
            if status.is_ok() || status.0 == 2 {
                Ok(())
            } else {
                Err(format!("RegDeleteValueW failed: {status:?}"))
            }
        };

        let _ = RegCloseKey(hkey);
        result
    }
}
