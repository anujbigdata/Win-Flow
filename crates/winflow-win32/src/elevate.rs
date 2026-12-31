//! Elevated Windows installer launcher used only when updating an executable inside a
//! read-only / UAC-protected directory (such as `C:\Program Files\Win-Flow`).

use std::path::Path;

use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::PCWSTR;

fn encode_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn build_quiet_root_args(target_dir: &Path) -> Result<String, String> {
    if !target_dir.is_absolute() {
        return Err("target install directory must be an absolute path".to_owned());
    }
    let dir_str = target_dir
        .to_str()
        .ok_or_else(|| "target directory contains invalid UTF-8".to_owned())?;
    if dir_str.contains(['"', '\0', '\r', '\n']) {
        return Err("target directory contains unsafe quote/control characters".to_owned());
    }
    Ok(format!("--quiet --root \"{dir_str}\""))
}

/// Launches a verified local `setup.exe` with Windows UAC elevation (`runas`) and
/// `--quiet --root "<target_dir>"` so protected directories can update in-app without
/// redirecting to a web browser.
pub fn launch_elevated_setup(setup_exe: &Path, target_dir: &Path) -> Result<(), String> {
    if !setup_exe.is_file() {
        return Err(format!("verified setup binary `{}` missing", setup_exe.display()));
    }
    let exe_str = setup_exe
        .to_str()
        .ok_or_else(|| "setup path contains invalid UTF-8".to_owned())?;
    let args = build_quiet_root_args(target_dir)?;

    let verb_w = encode_wide_null("runas");
    let exe_w = encode_wide_null(exe_str);
    let args_w = encode_wide_null(&args);
    let dir_w = setup_exe
        .parent()
        .and_then(|p| p.to_str())
        .map(encode_wide_null);

    // SAFETY: All string pointers point to valid null-terminated UTF-16 buffers alive across
    // `ShellExecuteW`. `ShellExecuteW` returns an `HINSTANCE` whose integer value `> 32` denotes
    // success per Win32 documentation.
    let res = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(exe_w.as_ptr()),
            PCWSTR(args_w.as_ptr()),
            dir_w
                .as_ref()
                .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
            SW_SHOWNORMAL,
        )
    };
    let code = res.0 as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(format!("Elevated installer launch declined or failed (code {code})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_relative_and_quote_injected_target_dirs() {
        assert!(build_quiet_root_args(Path::new("relative\\dir")).is_err());
        assert!(build_quiet_root_args(Path::new(r#"C:\WinFlow" --purge"#)).is_err());
        assert_eq!(
            build_quiet_root_args(Path::new(r"C:\Program Files\Win-Flow")).expect("valid args"),
            r#"--quiet --root "C:\Program Files\Win-Flow""#
        );
    }
}
