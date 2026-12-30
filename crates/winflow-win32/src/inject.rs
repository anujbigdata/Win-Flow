//! Atomic Windows clipboard management and `SendInput` text delivery.

use std::ptr;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_RETURN, VK_V,
};
use winflow_core::InjectionMethod;

struct ClipboardLock;

impl ClipboardLock {
    fn acquire() -> Result<Self, String> {
        for _ in 0..8 {
            // SAFETY: `OpenClipboard(None)` locks the system clipboard for this thread; paired
            // with `CloseClipboard` in `Drop`.
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Self);
            }
            thread::sleep(Duration::from_millis(5));
        }
        Err("Could not open Windows clipboard".to_owned())
    }
}

impl Drop for ClipboardLock {
    fn drop(&mut self) {
        // SAFETY: Only constructed after a successful `OpenClipboard`.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// Reads plain UTF-16 text from the Windows clipboard if available.
pub fn read_clipboard_text() -> Option<String> {
    let _lock = ClipboardLock::acquire().ok()?;
    // SAFETY: `CF_UNICODETEXT` handle belongs to the clipboard while `ClipboardLock` is held.
    let handle = unsafe { GetClipboardData(u32::from(CF_UNICODETEXT.0)) }.ok()?;
    let hmem = windows::Win32::Foundation::HGLOBAL(handle.0);
    let ptr = unsafe { GlobalLock(hmem) } as *const u16;
    if ptr.is_null() {
        return None;
    }

    let mut len = 0usize;
    // SAFETY: Clipboard `CF_UNICODETEXT` is NUL-terminated UTF-16. Bounded scan prevents
    // pathological reads on malformed handles.
    unsafe {
        while len < 16 * 1024 * 1024 && *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        let text = String::from_utf16_lossy(slice);
        let _ = GlobalUnlock(hmem);
        Some(text)
    }
}

/// Writes UTF-16 text to the Windows clipboard cleanly.
pub fn write_clipboard_text(text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * size_of::<u16>();

    let _lock = ClipboardLock::acquire()?;
    // SAFETY: Clipboard lock is held; allocates a movable HGLOBAL owned by Windows once
    // `SetClipboardData` succeeds.
    unsafe {
        EmptyClipboard().map_err(|e| format!("EmptyClipboard failed: {e}"))?;
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len)
            .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
        let dst = GlobalLock(hmem) as *mut u16;
        if dst.is_null() {
            return Err("GlobalLock failed".to_owned());
        }
        ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
        let _ = GlobalUnlock(hmem);
        SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(hmem.0)))
            .map_err(|e| format!("SetClipboardData failed: {e}"))?;
    }
    Ok(())
}

/// Injects `text` into the focused editable window using `method`, or copies it to clipboard.
pub fn deliver_text(
    text: &str,
    method: InjectionMethod,
    restore_clipboard: bool,
) -> Result<(), String> {
    match method {
        InjectionMethod::ClipboardOnly => write_clipboard_text(text),
        InjectionMethod::DirectUnicodeTyping => send_unicode_keystrokes(text),
        InjectionMethod::AutoClipboardPaste => paste_via_clipboard(text, restore_clipboard),
    }
}

fn paste_via_clipboard(text: &str, restore_clipboard: bool) -> Result<(), String> {
    let prior = if restore_clipboard {
        read_clipboard_text()
    } else {
        None
    };

    write_clipboard_text(text)?;
    // SAFETY: `GetClipboardSequenceNumber` reads a monotonic process-global counter.
    let seq_after_write = unsafe { GetClipboardSequenceNumber() };

    let inputs = [
        vk_input(VK_CONTROL, KEYBD_EVENT_FLAGS(0)),
        vk_input(VK_V, KEYBD_EVENT_FLAGS(0)),
        vk_input(VK_V, KEYEVENTF_KEYUP),
        vk_input(VK_CONTROL, KEYEVENTF_KEYUP),
    ];
    send_input_batch(&inputs)?;

    if let Some(previous_text) = prior {
        thread::spawn(move || {
            // Allow Chromium/Electron/Win32 apps time to read CF_UNICODETEXT on WM_PASTE.
            thread::sleep(Duration::from_millis(200));
            // SAFETY: Only restore if the user has not copied something else in the meantime.
            if unsafe { GetClipboardSequenceNumber() } == seq_after_write {
                let _ = write_clipboard_text(&previous_text);
            }
        });
    }
    Ok(())
}

fn send_unicode_keystrokes(text: &str) -> Result<(), String> {
    let inputs = build_unicode_inputs(text);
    if inputs.is_empty() {
        return Ok(());
    }
    // Send in bounded chunks so large dictations do not overflow input queue limits.
    for chunk in inputs.chunks(256) {
        send_input_batch(chunk)?;
    }
    Ok(())
}

fn build_unicode_inputs(text: &str) -> Vec<INPUT> {
    let mut inputs = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        if unit == b'\r' as u16 {
            continue;
        }
        if unit == b'\n' as u16 {
            inputs.push(vk_input(VK_RETURN, KEYBD_EVENT_FLAGS(0)));
            inputs.push(vk_input(VK_RETURN, KEYEVENTF_KEYUP));
        } else {
            inputs.push(unicode_input(unit, KEYEVENTF_UNICODE));
            inputs.push(unicode_input(unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
        }
    }
    inputs
}

fn vk_input(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn unicode_input(scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send_input_batch(inputs: &[INPUT]) -> Result<(), String> {
    // SAFETY: `inputs` is a valid contiguous slice of Win32 `INPUT` structs.
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        return Err(format!(
            "SendInput dispatched {sent} of {} events",
            inputs.len()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_input_builder_handles_devanagari_and_newlines() {
        let inputs = build_unicode_inputs("Hi\nनमस्ते");
        // "Hi" (4) + "\n" (2) + "नमस्ते" (6 UTF-16 code units * 2 = 12) = 18 events.
        assert_eq!(inputs.len(), 18);
    }
}
