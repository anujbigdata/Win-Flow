//! Dedicated `WH_KEYBOARD_LL` hook intercepting `CapsLock` (`VK_CAPITAL`) without toggling
//! Windows Caps Lock state, plus optional `Esc` cancellation during active dictation.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CAPITAL, VK_CONTROL, VK_ESCAPE, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT,
    LLKHF_INJECTED, MSG, PostThreadMessageW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN,
    WM_SYSKEYUP,
};

/// Events emitted from the low-level Caps Lock keyboard hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookEvent {
    CapsDown { timestamp_ms: u64 },
    CapsUp { timestamp_ms: u64 },
    CancelEsc { timestamp_ms: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HookDecision {
    PassThrough,
    Consume(Option<HookEvent>),
}

struct HookShared {
    tx: Mutex<Option<Sender<HookEvent>>>,
    caps_down: AtomicBool,
    cancel_on_esc: AtomicBool,
}

static HOOK_SHARED: OnceLock<Arc<HookShared>> = OnceLock::new();

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn shared_state() -> &'static Arc<HookShared> {
    HOOK_SHARED.get_or_init(|| {
        Arc::new(HookShared {
            tx: Mutex::new(None),
            caps_down: AtomicBool::new(false),
            cancel_on_esc: AtomicBool::new(false),
        })
    })
}

/// Active `WH_KEYBOARD_LL` Caps Lock hook handle; stops and unhooks cleanly on drop.
pub struct CapsHook {
    thread_id: Arc<AtomicU32>,
    worker: Option<JoinHandle<()>>,
    shared: Arc<HookShared>,
}

impl CapsHook {
    /// Installs the Windows low-level keyboard hook on a dedicated non-blocking thread.
    pub fn install(event_tx: Sender<HookEvent>) -> Result<Self, String> {
        let shared = Arc::clone(shared_state());
        shared.caps_down.store(false, Ordering::Release);
        shared.cancel_on_esc.store(false, Ordering::Release);
        *lock_unpoisoned(&shared.tx) = Some(event_tx);

        let thread_id = Arc::new(AtomicU32::new(0));
        let thread_id_for_worker = Arc::clone(&thread_id);
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), String>>(1);

        let worker = thread::Builder::new()
            .name("winflow-caps-hook".to_owned())
            .spawn(move || hook_thread_main(thread_id_for_worker, ready_tx))
            .map_err(|e| format!("failed to spawn Caps Lock hook thread: {e}"))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                thread_id,
                worker: Some(worker),
                shared,
            }),
            Ok(Err(err)) => {
                let _ = worker.join();
                Err(err)
            }
            Err(_) => {
                let _ = worker.join();
                Err("Caps Lock hook thread exited before initialization".to_owned())
            }
        }
    }

    /// Enables or disables swallowing `Esc` as a dictation cancel trigger.
    pub fn set_cancel_on_esc(&self, active: bool) {
        self.shared.cancel_on_esc.store(active, Ordering::Release);
    }

    /// Stops the hook thread and removes `WH_KEYBOARD_LL`.
    pub fn stop(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        self.shared.cancel_on_esc.store(false, Ordering::Release);
        self.shared.caps_down.store(false, Ordering::Release);
        *lock_unpoisoned(&self.shared.tx) = None;

        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            // SAFETY: `tid` is the live OS thread ID of `self.worker`, which pumps `GetMessageW`.
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(worker) = self.worker.take()
            && worker.thread().id() != thread::current().id()
        {
            let _ = worker.join();
        }
    }
}

impl Drop for CapsHook {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

fn hook_thread_main(thread_id: Arc<AtomicU32>, ready_tx: mpsc::SyncSender<Result<(), String>>) {
    // SAFETY: `GetCurrentThreadId` returns the current Win32 thread ID.
    let tid = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
    thread_id.store(tid, Ordering::Release);

    // SAFETY: `GetModuleHandleW(None)` retrieves the current executable HMODULE; `SetWindowsHookExW`
    // installs a global `WH_KEYBOARD_LL` hook dispatched on this thread's message queue.
    let hook: HHOOK = unsafe {
        let hmod = GetModuleHandleW(None).unwrap_or_default();
        match SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), Some(HINSTANCE(hmod.0)), 0) {
            Ok(h) => h,
            Err(err) => {
                let _ = ready_tx.send(Err(format!("SetWindowsHookExW failed: {err}")));
                return;
            }
        }
    };

    let _ = ready_tx.send(Ok(()));

    let mut msg = MSG::default();
    // SAFETY: Standard Win32 message loop draining queued hook callbacks until `WM_QUIT`.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnhookWindowsHookEx(hook);
    }
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // Never allow a Rust panic to unwind across the C Win32 hook boundary.
    let consumed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if code == HC_ACTION as i32
            && lparam.0 != 0
            && let Ok(msg) = u32::try_from(wparam.0)
        {
            // SAFETY: Win32 guarantees `lparam` points to a valid `KBDLLHOOKSTRUCT` when `code == HC_ACTION`.
            let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let is_down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
            let is_up = matches!(msg, WM_KEYUP | WM_SYSKEYUP);
            let injected = (kb.flags & LLKHF_INJECTED) != Default::default();

            if (is_down || is_up) && !injected {
                let modifier_held = any_modifier_held();
                let shared = shared_state();
                let decision = classify_key_event(
                    kb.vkCode,
                    is_down,
                    is_up,
                    u64::from(kb.time),
                    modifier_held,
                    &shared.caps_down,
                    shared.cancel_on_esc.load(Ordering::Acquire),
                );
                if let HookDecision::Consume(maybe_event) = decision {
                    if let Some(ev) = maybe_event
                        && let Some(tx) = lock_unpoisoned(&shared.tx).as_ref()
                    {
                        let _ = tx.send(ev);
                    }
                    return true;
                }
            }
        }
        false
    }));

    if matches!(consumed, Ok(true)) {
        return LRESULT(1);
    }

    // SAFETY: Forward unhandled events (or panic-recovered events) down the hook chain as required by Win32.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn any_modifier_held() -> bool {
    // SAFETY: `GetAsyncKeyState` safely reads asynchronous key bitmasks for Shift/Ctrl/Alt.
    unsafe {
        GetAsyncKeyState(i32::from(VK_SHIFT.0)) < 0
            || GetAsyncKeyState(i32::from(VK_CONTROL.0)) < 0
            || GetAsyncKeyState(i32::from(VK_MENU.0)) < 0
    }
}

fn classify_key_event(
    vk_code: u32,
    is_down: bool,
    is_up: bool,
    timestamp_ms: u64,
    modifier_held: bool,
    caps_down_flag: &AtomicBool,
    cancel_on_esc: bool,
) -> HookDecision {
    if vk_code == u32::from(VK_CAPITAL.0) {
        if modifier_held && !caps_down_flag.load(Ordering::Acquire) {
            // Allow `Shift+CapsLock` / `Ctrl+CapsLock` to toggle native Windows Caps Lock.
            return HookDecision::PassThrough;
        }
        if is_down {
            let was_down = caps_down_flag.swap(true, Ordering::AcqRel);
            let event = (!was_down).then_some(HookEvent::CapsDown { timestamp_ms });
            return HookDecision::Consume(event);
        }
        if is_up {
            let was_down = caps_down_flag.swap(false, Ordering::AcqRel);
            let event = was_down.then_some(HookEvent::CapsUp { timestamp_ms });
            return HookDecision::Consume(event);
        }
    }

    if vk_code == u32::from(VK_ESCAPE.0) && cancel_on_esc && is_down {
        return HookDecision::Consume(Some(HookEvent::CancelEsc { timestamp_ms }));
    }

    HookDecision::PassThrough
}

/// Convenience helper for spawning a channel-backed [`CapsHook`].
pub fn start_caps_hook() -> Result<(CapsHook, Receiver<HookEvent>), String> {
    let (tx, rx) = mpsc::channel();
    let hook = CapsHook::install(tx)?;
    Ok((hook, rx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppresses_caps_repeats_and_passes_through_modified_caps() {
        let down_flag = AtomicBool::new(false);
        let vk_caps = u32::from(VK_CAPITAL.0);

        // Shift+CapsLock passes through to OS when dictation isn't active.
        assert_eq!(
            classify_key_event(vk_caps, true, false, 10, true, &down_flag, false),
            HookDecision::PassThrough
        );

        // Plain CapsDown fires once, then OS auto-repeats are consumed silently.
        assert_eq!(
            classify_key_event(vk_caps, true, false, 100, false, &down_flag, false),
            HookDecision::Consume(Some(HookEvent::CapsDown { timestamp_ms: 100 }))
        );
        assert_eq!(
            classify_key_event(vk_caps, true, false, 150, false, &down_flag, false),
            HookDecision::Consume(None)
        );
        assert_eq!(
            classify_key_event(vk_caps, false, true, 400, false, &down_flag, false),
            HookDecision::Consume(Some(HookEvent::CapsUp { timestamp_ms: 400 }))
        );
    }

    #[test]
    fn escape_only_intercepted_when_cancel_flag_is_active() {
        let down_flag = AtomicBool::new(false);
        let vk_esc = u32::from(VK_ESCAPE.0);

        assert_eq!(
            classify_key_event(vk_esc, true, false, 10, false, &down_flag, false),
            HookDecision::PassThrough
        );
        assert_eq!(
            classify_key_event(vk_esc, true, false, 20, false, &down_flag, true),
            HookDecision::Consume(Some(HookEvent::CancelEsc { timestamp_ms: 20 }))
        );
    }
}
