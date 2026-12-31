//! Windows `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` startup registration.

use std::path::Path;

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

/// Validates that the startup executable path is a local non-symlink `.exe` without quotes,
/// UNC prefixes, or control characters that could split `HKCU\...\Run` command lines.
fn validate_autostart_exe_path(exe: &Path) -> Result<String, String> {
    if !exe.is_absolute() {
        return Err("Startup executable path must be absolute".to_owned());
    }
    let meta = std::fs::symlink_metadata(exe)
        .map_err(|e| format!("Could not inspect executable path: {e}"))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("Refusing symlink or non-file startup executable".to_owned());
    }
    let raw = exe
        .to_str()
        .ok_or_else(|| "Startup executable path contains invalid UTF-8".to_owned())?;
    if raw.starts_with(r"\\") {
        return Err("Refusing UNC network share path in startup registry".to_owned());
    }
    if raw.chars().any(|c| c == '"' || c.is_control()) {
        return Err("Refusing quotes or control characters in startup path".to_owned());
    }
    if !raw.to_ascii_lowercase().ends_with(".exe") {
        return Err("Startup target must be a .exe binary".to_owned());
    }
    Ok(format!("\"{raw}\" --background"))
}

/// Checks whether Win-Flow is currently registered to launch at Windows sign-in.
pub fn is_launch_at_login_enabled() -> bool {
    let subkey = to_wide_nul(RUN_SUBKEY);
    let name = to_wide_nul(VALUE_NAME);
    let mut buf = [0u16; 1024];
    let mut byte_size = u32::try_from(size_of_val(&buf)).unwrap_or(u32::MAX);
    // SAFETY: Queries `REG_SZ` string value under `HKEY_CURRENT_USER` into fixed stack buffer.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut byte_size),
        )
    };
    if status.is_err() || byte_size <= 2 {
        return false;
    }
    let unit_len = (byte_size as usize / size_of::<u16>()).min(buf.len());
    let text = buf
        .get(..unit_len)
        .map(String::from_utf16_lossy)
        .unwrap_or_default();
    let trimmed = text.trim_end_matches('\0');
    trimmed.to_ascii_lowercase().contains("winflow-app.exe")
}

/// Enables or disables automatic launch of the current Win-Flow executable at sign-in.
pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    let quoted_cmd = if enabled {
        let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
        validate_autostart_exe_path(&exe)?
    } else {
        String::new()
    };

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
            let byte_len = wide.len().saturating_mul(size_of::<u16>());
            let bytes = std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), byte_len);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unc_or_quote_injected_startup_paths() {
        assert!(validate_autostart_exe_path(Path::new(r"\\evil\share\winflow-app.exe")).is_err());
        assert!(validate_autostart_exe_path(Path::new(r#"C:\bad"cmd\winflow-app.exe"#)).is_err());
        assert!(validate_autostart_exe_path(Path::new("relative\\winflow-app.exe")).is_err());
        if let Ok(cur) = std::env::current_exe() {
            assert!(validate_autostart_exe_path(&cur).is_ok());
        }
    }
}
