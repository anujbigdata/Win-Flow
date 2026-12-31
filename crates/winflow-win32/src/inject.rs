//! Atomic Windows clipboard management, focus-verified delivery, and `SendInput` guards.

use std::ptr;
use std::sync::atomic::{Ordering, compiler_fence};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU,
    VK_RETURN, VK_RMENU, VK_RWIN, VK_SHIFT, VK_V,
};
use windows::core::PCWSTR;
use winflow_core::InjectionMethod;

use crate::focus::{TargetWindowToken, verify_foreground_before_inject};

const MAX_CLIPBOARD_UNITS: usize = 16 * 1024 * 1024;

/// Result of focus-verified text delivery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryStatus {
    Injected,
    CopiedFallback { reason: String },
}

/// Zeroizes clipboard secret strings (`prior` user clipboard) when dropped from RAM.
struct SecretText(String);

impl Drop for SecretText {
    fn drop(&mut self) {
        // SAFETY: `self.0` owns a valid mutable UTF-8 byte allocation; overwriting with zeroes
        // before deallocation maintains UTF-8 validity (`0x00` is valid ASCII UTF-8) and scrubs
        // prior passwords/tokens from heap RAM.
        unsafe {
            let bytes = self.0.as_bytes_mut();
            for b in bytes {
                ptr::write_volatile(b, 0);
            }
            compiler_fence(Ordering::SeqCst);
        }
    }
}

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

struct OwnedHGlobal(Option<HGLOBAL>);

impl OwnedHGlobal {
    fn alloc_zeroed_bytes(bytes: &[u8]) -> Result<Self, String> {
        // SAFETY: Allocates movable clipboard memory; `Drop` frees on early failure before ownership
        // transfers to Windows via `SetClipboardData`.
        unsafe {
            let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes.len())
                .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
            let guard = Self(Some(hmem));
            let dst = GlobalLock(hmem) as *mut u8;
            if dst.is_null() {
                return Err("GlobalLock failed".to_owned());
            }
            ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
            let _ = GlobalUnlock(hmem);
            Ok(guard)
        }
    }

    fn handle(&self) -> Option<HANDLE> {
        self.0.map(|h| HANDLE(h.0))
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for OwnedHGlobal {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            // SAFETY: `h` was allocated by `GlobalAlloc` and not transferred to the clipboard.
            unsafe {
                let _ = GlobalFree(Some(h));
            }
        }
    }
}

struct LockedGlobal {
    hmem: HGLOBAL,
    ptr: *const u16,
    max_units: usize,
}

impl LockedGlobal {
    fn lock_utf16(hmem: HGLOBAL) -> Option<Self> {
        // SAFETY: Queries allocation byte length while `ClipboardLock` is active.
        let alloc_bytes = unsafe { GlobalSize(hmem) };
        if alloc_bytes < size_of::<u16>() {
            return None;
        }
        // SAFETY: `hmem` is an active clipboard global memory handle.
        let ptr = unsafe { GlobalLock(hmem) } as *const u16;
        if ptr.is_null() {
            return None;
        }
        let max_units = (alloc_bytes / size_of::<u16>()).min(MAX_CLIPBOARD_UNITS);
        Some(Self {
            hmem,
            ptr,
            max_units,
        })
    }

    fn read_lossy(&self) -> String {
        // SAFETY: `ptr` points to at least `max_units` `u16` values from `GlobalSize`.
        let slice = unsafe { std::slice::from_raw_parts(self.ptr, self.max_units) };
        let nul_pos = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        let units = slice.get(..nul_pos).unwrap_or(slice);
        String::from_utf16_lossy(units)
    }
}

impl Drop for LockedGlobal {
    fn drop(&mut self) {
        // SAFETY: Paired 1:1 with successful `GlobalLock` inside `lock_utf16`.
        unsafe {
            let _ = GlobalUnlock(self.hmem);
        }
    }
}

/// Reads plain UTF-16 text from the Windows clipboard cleanly, bounded by `GlobalSize`.
pub fn read_clipboard_text() -> Option<String> {
    let _lock = ClipboardLock::acquire().ok()?;
    // SAFETY: `CF_UNICODETEXT` handle belongs to the clipboard while `ClipboardLock` is held.
    let handle = unsafe { GetClipboardData(u32::from(CF_UNICODETEXT.0)) }.ok()?;
    let hmem = HGLOBAL(handle.0);
    let locked = LockedGlobal::lock_utf16(hmem)?;
    Some(locked.read_lossy())
}

/// Writes UTF-16 text to the Windows clipboard cleanly without memory leaks on failure.
pub fn write_clipboard_text(text: &str) -> Result<(), String> {
    write_clipboard_inner(text, false)
}

fn write_clipboard_inner(text: &str, suppress_history_and_cloud: bool) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide
        .len()
        .checked_mul(size_of::<u16>())
        .ok_or_else(|| "Clipboard buffer size overflow".to_owned())?;
    // SAFETY: `wide` is a contiguous initialized `[u16]` slice.
    let raw_bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), byte_len) };

    let _lock = ClipboardLock::acquire()?;
    // SAFETY: Clipboard lock is held.
    unsafe {
        EmptyClipboard().map_err(|e| format!("EmptyClipboard failed: {e}"))?;
    }

    let mut owned = OwnedHGlobal::alloc_zeroed_bytes(raw_bytes)?;
    let handle = owned.handle();
    // SAFETY: On `Ok`, Windows owns `owned` memory so `.disarm()` prevents double-free.
    unsafe {
        SetClipboardData(u32::from(CF_UNICODETEXT.0), handle)
            .map_err(|e| format!("SetClipboardData failed: {e}"))?;
    }
    owned.disarm();

    if suppress_history_and_cloud {
        mark_clipboard_transient();
    }
    Ok(())
}

fn mark_clipboard_transient() {
    // Tell Windows Clipboard History (Win+V) and Cloud Sync not to capture transient paste swaps.
    let zero_dword = 0u32.to_le_bytes();
    for (name, payload) in [
        ("ExcludeClipboardContentFromMonitorProcessing\0", zero_dword.as_slice()),
        ("CanIncludeInClipboardHistory\0", zero_dword.as_slice()),
        ("CanUploadToCloudClipboard\0", zero_dword.as_slice()),
    ] {
        let wide: Vec<u16> = name.encode_utf16().collect();
        // SAFETY: `wide` is NUL-terminated UTF-16 passed to `RegisterClipboardFormatW`.
        let fmt = unsafe { RegisterClipboardFormatW(PCWSTR(wide.as_ptr())) };
        if fmt != 0
            && let Ok(mut guard) = OwnedHGlobal::alloc_zeroed_bytes(payload)
            && unsafe { SetClipboardData(fmt, guard.handle()) }.is_ok()
        {
            guard.disarm();
        }
    }
}

/// Injects `text` into the verified foreground window, or safely falls back to clipboard copy
/// if focus shifted or a protected Windows screen became active mid-dictation.
pub fn deliver_text_verified(
    text: &str,
    method: InjectionMethod,
    restore_clipboard: bool,
    expected_window: Option<TargetWindowToken>,
) -> Result<DeliveryStatus, String> {
    if method == InjectionMethod::ClipboardOnly {
        write_clipboard_text(text)?;
        return Ok(DeliveryStatus::Injected);
    }

    if let Err(reason) = verify_foreground_before_inject(expected_window) {
        write_clipboard_text(text)?;
        return Ok(DeliveryStatus::CopiedFallback { reason });
    }

    let safe_text = sanitize_for_injection(text);
    match method {
        InjectionMethod::ClipboardOnly => unreachable!(),
        InjectionMethod::DirectUnicodeTyping => {
            send_unicode_keystrokes(&safe_text)?;
            Ok(DeliveryStatus::Injected)
        }
        InjectionMethod::AutoClipboardPaste => {
            paste_via_clipboard(&safe_text, restore_clipboard)?;
            Ok(DeliveryStatus::Injected)
        }
    }
}

/// Backward-compatible wrapper calling [`deliver_text_verified`] without a prior token.
pub fn deliver_text(
    text: &str,
    method: InjectionMethod,
    restore_clipboard: bool,
) -> Result<(), String> {
    deliver_text_verified(text, method, restore_clipboard, None).map(|_| ())
}

fn paste_via_clipboard(text: &str, restore_clipboard: bool) -> Result<(), String> {
    let prior = if restore_clipboard {
        read_clipboard_text().map(SecretText)
    } else {
        None
    };

    write_clipboard_inner(text, restore_clipboard)?;
    // SAFETY: `GetClipboardSequenceNumber` reads a monotonic process-global counter.
    let seq_after_write = unsafe { GetClipboardSequenceNumber() };

    release_held_modifiers()?;

    let inputs = [
        vk_input(VK_CONTROL, KEYBD_EVENT_FLAGS(0)),
        vk_input(VK_V, KEYBD_EVENT_FLAGS(0)),
        vk_input(VK_V, KEYEVENTF_KEYUP),
        vk_input(VK_CONTROL, KEYEVENTF_KEYUP),
    ];
    send_input_batch(&inputs)?;

    if let Some(previous) = prior {
        thread::spawn(move || {
            // Allow Chromium/Electron apps (including Antigravity/VS Code) ample time to read
            // CF_UNICODETEXT after receiving Ctrl+V before restoring prior clipboard text.
            thread::sleep(Duration::from_millis(400));
            // SAFETY: Only restore if the user has not copied something else in the meantime.
            if unsafe { GetClipboardSequenceNumber() } == seq_after_write {
                let _ = write_clipboard_inner(&previous.0, true);
            }
            drop(previous);
        });
    }
    Ok(())
}

fn release_held_modifiers() -> Result<(), String> {
    let mut releases = Vec::new();
    for vk in [VK_SHIFT, VK_CONTROL, VK_MENU, VK_RMENU, VK_LWIN, VK_RWIN] {
        // SAFETY: `GetAsyncKeyState` inspects current key state safely.
        if unsafe { GetAsyncKeyState(i32::from(vk.0)) } < 0 {
            releases.push(vk_input(vk, KEYEVENTF_KEYUP));
        }
    }
    if !releases.is_empty() {
        send_input_batch(&releases)?;
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

fn send_unicode_keystrokes(text: &str) -> Result<(), String> {
    let inputs = build_unicode_inputs(text);
    if inputs.is_empty() {
        return Ok(());
    }
    release_held_modifiers()?;
    // Send in bounded chunks so large dictations do not overflow input queue limits.
    for chunk in inputs.chunks(256) {
        send_input_batch(chunk)?;
    }
    Ok(())
}

/// Strips dangerous ASCII/Unicode control sequences and bidirectional spoofing marks before key
/// or clipboard delivery while keeping valid newlines and tabs.
pub fn sanitize_for_injection(raw: &str) -> String {
    raw.chars()
        .filter(|&c| {
            if matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}') {
                return false;
            }
            if c.is_control() {
                matches!(c, '\n' | '\t')
            } else {
                true
            }
        })
        .collect()
}

fn build_unicode_inputs(text: &str) -> Vec<INPUT> {
    let clean = sanitize_for_injection(text);
    let mut inputs = Vec::with_capacity(clean.len().saturating_mul(2));
    for unit in clean.encode_utf16() {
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
    let cb_size = i32::try_from(size_of::<INPUT>())
        .map_err(|_| "INPUT struct size exceeds i32::MAX".to_owned())?;
    // SAFETY: `inputs` is a valid contiguous slice of Win32 `INPUT` structs.
    let sent = unsafe { SendInput(inputs, cb_size) };
    if usize::try_from(sent).ok() != Some(inputs.len()) {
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

    #[test]
    fn sanitize_strips_control_and_bidi_override_characters() {
        let dirty = "hello\x00\x07\x1b[2J\u{202E}world\n\tok";
        assert_eq!(sanitize_for_injection(dirty), "hello[2Jworld\n\tok");
    }
}
