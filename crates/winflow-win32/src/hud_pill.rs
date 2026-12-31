//! Zero-GPU pure-Win32 floating pill HUD (`[✕ | equalizer | ■]`) and toast overlay.
//!
//! Renders into a software ARGB premultiplied `DIBSection` and commits via `UpdateLayeredWindow`
//! so the background tray daemon never initializes DX12, `wgpu`, or GPU UMD drivers.
//!
//! Focus guarantees:
//! - Uses `WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TOOLWINDOW`.
//! - Always displays via `ShowWindow(hwnd, SW_SHOWNOACTIVATE)`.
//! - Responds `MA_NOACTIVATE` to `WM_MOUSEACTIVATE` so clicking Cancel (`✕`) or Stop (`■`)
//!   never steals foreground keyboard focus from the user's editor, browser, or IDE.

#![cfg(target_os = "windows")]

use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::ptr::null_mut;
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET,
    DEFAULT_PITCH, DEFAULT_QUALITY, DIB_RGB_COLORS, DeleteDC, DeleteObject, DrawTextW, DT_CALCRECT,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, FF_SWISS, GdiFlush, GetDC,
    GetMonitorInfoW, HDC, HFONT, HGDIOBJ, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint, OUT_DEFAULT_PRECIS, ReleaseDC, SelectObject, SetBkColor, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, GetWindowRect, HTCLIENT, HTTRANSPARENT,
    HWND_TOPMOST, IDC_ARROW, IDC_HAND, KillTimer, LoadCursorW, MA_NOACTIVATE, MSG, PostMessageW,
    PostQuitMessage, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER,
    SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPos, TranslateMessage, ULW_ALPHA,
    UpdateLayeredWindow, WM_APP, WM_DESTROY, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_NCHITTEST, WM_NCDESTROY, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::PCWSTR;

use winflow_core::{HudPosition, HudPresentation, ToastKind};

/// Logical equalizer band count matching `winflow_audio::BAND_COUNT`.
pub const HUD_BAND_COUNT: usize = 12;

const WM_APP_SYNC: u32 = WM_APP + 1;
const WM_APP_SHUTDOWN: u32 = WM_APP + 2;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
const TIMER_ANIM_ID: usize = 1;
const ANIM_FRAME_MS: u32 = 16;

const PILL_W_DP: f32 = 186.0;
const TOAST_MAX_W_DP: f32 = 420.0;
const TOAST_MIN_W_DP: f32 = 196.0;
const PILL_H_DP: f32 = 46.0;
const MARGIN_SHADOW_DP: f32 = 12.0;
const SCREEN_EDGE_MARGIN_DP: f32 = 20.0;
const BTN_DIAMETER_DP: f32 = 30.0;

/// Button action triggered directly from the floating Win32 HUD without stealing focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HudButtonAction {
    Cancel,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HitPart {
    None,
    Cancel,
    Stop,
    PillBody,
}

#[derive(Clone)]
struct SharedHudState {
    presentation: HudPresentation,
    edge: HudPosition,
    target_bars: [f32; HUD_BAND_COUNT],
}

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Owned handle to the dedicated pure-Win32 layered HUD thread.
pub struct Win32Hud {
    shared: Arc<Mutex<SharedHudState>>,
    hwnd_raw: usize,
    worker: Option<JoinHandle<()>>,
}

impl Win32Hud {
    /// Spawns the lightweight Win32 layered HUD thread. Consumes ~0% CPU while hidden and
    /// initializes zero DX12/GPU resources.
    pub fn spawn(
        initial_edge: HudPosition,
        on_action: impl Fn(HudButtonAction) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let shared = Arc::new(Mutex::new(SharedHudState {
            presentation: HudPresentation::Hidden,
            edge: initial_edge,
            target_bars: [0.14; HUD_BAND_COUNT],
        }));

        let (ready_tx, ready_rx) = mpsc::channel::<Result<usize, String>>();
        let state_ref = Arc::clone(&shared);
        let action_cb: Arc<dyn Fn(HudButtonAction) + Send + Sync> = Arc::new(on_action);

        let worker = thread::Builder::new()
            .name("winflow-win32-hud".to_owned())
            .spawn(move || {
                run_hud_thread(state_ref, action_cb, ready_tx);
            })
            .map_err(|e| format!("failed to spawn Win32 HUD thread: {e}"))?;

        let hwnd_raw = ready_rx
            .recv()
            .map_err(|_| "Win32 HUD thread exited during startup".to_owned())??;

        Ok(Self {
            shared,
            hwnd_raw,
            worker: Some(worker),
        })
    }

    pub fn set_presentation(&self, presentation: HudPresentation) {
        {
            let mut guard = lock_unpoisoned(&self.shared);
            guard.presentation = presentation;
        }
        self.wake_sync();
    }

    pub fn set_edge(&self, edge: HudPosition) {
        {
            let mut guard = lock_unpoisoned(&self.shared);
            guard.edge = edge;
        }
        self.wake_sync();
    }

    pub fn set_bars(&self, bars: &[f32; HUD_BAND_COUNT]) {
        let mut guard = lock_unpoisoned(&self.shared);
        guard.target_bars = *bars;
    }

    fn wake_sync(&self) {
        let hwnd = HWND(self.hwnd_raw as *mut c_void);
        if !hwnd.0.is_null() {
            // SAFETY: Posting WM_APP_SYNC to a thread-owned HWND wakes `GetMessageW` safely.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_APP_SYNC, WPARAM(0), LPARAM(0)) };
        }
    }

    pub fn shutdown(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        let hwnd = HWND(self.hwnd_raw as *mut c_void);
        if !hwnd.0.is_null() {
            // SAFETY: Requests thread-safe DestroyWindow & WM_QUIT on the HUD thread.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_APP_SHUTDOWN, WPARAM(0), LPARAM(0)) };
            self.hwnd_raw = 0;
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Win32Hud {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

struct PillMetrics {
    win_w: i32,
    win_h: i32,
    pill_x: f32,
    pill_y: f32,
    pill_w: f32,
    pill_h: f32,
    cancel_cx: f32,
    cancel_cy: f32,
    stop_cx: f32,
    stop_cy: f32,
    btn_r: f32,
    wave_start_x: f32,
    dpi_scale: f32,
}

impl PillMetrics {
    fn for_capsule(dpi_scale: f32) -> Self {
        Self::with_pill_width(PILL_W_DP, dpi_scale)
    }

    fn with_pill_width(pill_w_dp: f32, dpi_scale: f32) -> Self {
        let margin = (MARGIN_SHADOW_DP * dpi_scale).round();
        let pill_w = (pill_w_dp * dpi_scale).round();
        let pill_h = (PILL_H_DP * dpi_scale).round();
        let win_w = (pill_w + margin * 2.0).round() as i32;
        let win_h = (pill_h + margin * 2.0).round() as i32;

        let btn_r = (BTN_DIAMETER_DP * 0.5) * dpi_scale;
        let pad_x = 8.0 * dpi_scale;
        let cancel_cx = margin + pad_x + btn_r;
        let stop_cx = margin + pill_w - pad_x - btn_r;
        let cy = margin + pill_h * 0.5;
        let bars_total_w =
            (HUD_BAND_COUNT as f32) * (3.2 * dpi_scale) + ((HUD_BAND_COUNT - 1) as f32) * (4.0 * dpi_scale);
        let wave_start_x = (margin + pill_w * 0.5) - bars_total_w * 0.5;

        Self {
            win_w,
            win_h,
            pill_x: margin,
            pill_y: margin,
            pill_w,
            pill_h,
            cancel_cx,
            cancel_cy: cy,
            stop_cx,
            stop_cy: cy,
            btn_r,
            wave_start_x,
            dpi_scale,
        }
    }

    fn hit_test(&self, x: f32, y: f32, show_buttons: bool) -> HitPart {
        if show_buttons {
            let hit_r = self.btn_r + 3.0 * self.dpi_scale;
            let dc_sq = (x - self.cancel_cx).powi(2) + (y - self.cancel_cy).powi(2);
            if dc_sq <= hit_r * hit_r {
                return HitPart::Cancel;
            }
            let ds_sq = (x - self.stop_cx).powi(2) + (y - self.stop_cy).powi(2);
            if ds_sq <= hit_r * hit_r {
                return HitPart::Stop;
            }
        }
        let d = sd_round_box(
            x - (self.pill_x + self.pill_w * 0.5),
            y - (self.pill_y + self.pill_h * 0.5),
            self.pill_w * 0.5,
            self.pill_h * 0.5,
            self.pill_h * 0.5,
        );
        if d <= 1.0 {
            HitPart::PillBody
        } else {
            HitPart::None
        }
    }
}

struct WindowUserState {
    shared: Arc<Mutex<SharedHudState>>,
    on_action: Arc<dyn Fn(HudButtonAction) + Send + Sync>,
    smooth_bars: [f32; HUD_BAND_COUNT],
    wave_phase: f32,
    hover: HitPart,
    pressed: HitPart,
    tracking_leave: bool,
    visible: bool,
    timer_running: bool,
    last_pres: HudPresentation,
    last_edge: HudPosition,
    pixels: Vec<u32>,
}

fn run_hud_thread(
    shared: Arc<Mutex<SharedHudState>>,
    on_action: Arc<dyn Fn(HudButtonAction) + Send + Sync>,
    ready_tx: mpsc::Sender<Result<usize, String>>,
) {
    // SAFETY: Configures crisp per-monitor DPI scaling strictly on this HUD thread.
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    // SAFETY: Current process module handle for Win32 window registration.
    let hinstance: HINSTANCE = match unsafe { GetModuleHandleW(None) } {
        Ok(h) => h.into(),
        Err(e) => {
            let _ = ready_tx.send(Err(format!("GetModuleHandleW failed: {e}")));
            return;
        }
    };

    let class_name: Vec<u16> = std::ffi::OsStr::new("WinFlowLayeredHudClass")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // SAFETY: Standard Win32 stock arrow cursor.
    let arrow = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(hud_wnd_proc),
        hInstance: hinstance,
        hCursor: arrow,
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };

    // SAFETY: `wc.lpszClassName` points to valid NUL-terminated UTF-16 buffer for this thread.
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0 {
        let _ = ready_tx.send(Err("RegisterClassExW failed for HUD window".to_owned()));
        return;
    }

    let initial_edge = lock_unpoisoned(&shared).edge;
    let user_state = Box::new(WindowUserState {
        shared,
        on_action,
        smooth_bars: [0.14; HUD_BAND_COUNT],
        wave_phase: 0.0,
        hover: HitPart::None,
        pressed: HitPart::None,
        tracking_leave: false,
        visible: false,
        timer_running: false,
        last_pres: HudPresentation::Hidden,
        last_edge: initial_edge,
        pixels: Vec::new(),
    });
    let state_ptr = Box::into_raw(user_state);

    let title: Vec<u16> = std::ffi::OsStr::new("Win-Flow HUD")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // SAFETY: Creates hidden non-activating layered topmost popup window; `state_ptr` ownership passes to WM_NCDESTROY.
    let hwnd = match unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            0,
            0,
            212,
            70,
            None,
            None,
            Some(hinstance),
            None,
        )
    } {
        Ok(h) => h,
        Err(err) => {
            // SAFETY: Reclaim `state_ptr` cleanly on failure.
            let _ = unsafe { Box::from_raw(state_ptr) };
            let _ = ready_tx.send(Err(format!("CreateWindowExW HUD failed: {err}")));
            return;
        }
    };

    // SAFETY: Binds `state_ptr` to `GWLP_USERDATA` on thread-owned window prior to entering message loop.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
    }

    let _ = ready_tx.send(Ok(hwnd.0 as usize));

    let mut msg = MSG::default();
    // SAFETY: Classic blocking `GetMessageW` loop — consumes 0% CPU whenever HUD is Hidden.
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        // SAFETY: Dispatch queued Win32 messages cleanly to `hud_wnd_proc`.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn hud_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Reads pointer installed via `SetWindowLongPtrW(GWLP_USERDATA)`.
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowUserState;
    if state_ptr.is_null() {
        // SAFETY: Forward early creation messages before GWLP_USERDATA is set.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: Valid until WM_NCDESTROY; accessed strictly on the owning HUD thread.
    let st = unsafe { &mut *state_ptr };

    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),

        WM_NCHITTEST => {
            let show_buttons = matches!(
                st.last_pres,
                HudPresentation::Listening { .. } | HudPresentation::Processing { .. }
            );
            if !show_buttons {
                return LRESULT(HTTRANSPARENT as isize);
            }
            let (sx, sy) = unpack_lparam_xy(lparam);
            let mut rc = RECT::default();
            // SAFETY: Queries screen bounds of our own popup HWND to translate hit coordinates.
            if !unsafe { GetWindowRect(hwnd, &mut rc) }.is_ok() {
                return LRESULT(HTTRANSPARENT as isize);
            }
            let cx = (i32::from(sx) - rc.left) as f32;
            let cy = (i32::from(sy) - rc.top) as f32;
            let dpi_scale = window_dpi_scale(hwnd);
            let m = PillMetrics::for_capsule(dpi_scale);
            if matches!(m.hit_test(cx, cy, true), HitPart::Cancel | HitPart::Stop) {
                LRESULT(HTCLIENT as isize)
            } else {
                LRESULT(HTTRANSPARENT as isize)
            }
        }

        WM_MOUSEMOVE => {
            let (x, y) = unpack_lparam_xy(lparam);
            let dpi_scale = window_dpi_scale(hwnd);
            let m = PillMetrics::for_capsule(dpi_scale);
            let show_buttons = matches!(
                st.last_pres,
                HudPresentation::Listening { .. } | HudPresentation::Processing { .. }
            );
            let hit = m.hit_test(x as f32, y as f32, show_buttons);
            if hit != st.hover {
                st.hover = hit;
                render_and_commit(hwnd, st);
            }
            let cursor_id = if matches!(hit, HitPart::Cancel | HitPart::Stop) {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            // SAFETY: Stock system cursor handle update.
            unsafe {
                if let Ok(c) = LoadCursorW(None, cursor_id) {
                    let _ = SetCursor(Some(c));
                }
            }
            if !st.tracking_leave {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: `tme` points to stack-allocated struct on owning thread.
                if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                    st.tracking_leave = true;
                }
            }
            LRESULT(0)
        }

        WM_MOUSELEAVE_MSG => {
            st.tracking_leave = false;
            if st.hover != HitPart::None || st.pressed != HitPart::None {
                st.hover = HitPart::None;
                st.pressed = HitPart::None;
                render_and_commit(hwnd, st);
            }
            LRESULT(0)
        }

        WM_LBUTTONDOWN => {
            let (x, y) = unpack_lparam_xy(lparam);
            let dpi_scale = window_dpi_scale(hwnd);
            let m = PillMetrics::for_capsule(dpi_scale);
            let show_buttons = matches!(
                st.last_pres,
                HudPresentation::Listening { .. } | HudPresentation::Processing { .. }
            );
            st.pressed = m.hit_test(x as f32, y as f32, show_buttons);
            LRESULT(0)
        }

        WM_LBUTTONUP => {
            let (x, y) = unpack_lparam_xy(lparam);
            let dpi_scale = window_dpi_scale(hwnd);
            let m = PillMetrics::for_capsule(dpi_scale);
            let show_buttons = matches!(
                st.last_pres,
                HudPresentation::Listening { .. } | HudPresentation::Processing { .. }
            );
            let release_hit = m.hit_test(x as f32, y as f32, show_buttons);
            let down_hit = st.pressed;
            st.pressed = HitPart::None;
            if release_hit == down_hit {
                match release_hit {
                    HitPart::Cancel => (st.on_action)(HudButtonAction::Cancel),
                    HitPart::Stop => (st.on_action)(HudButtonAction::Stop),
                    _ => {}
                }
            }
            LRESULT(0)
        }

        WM_APP_SYNC => {
            sync_from_shared(hwnd, st);
            LRESULT(0)
        }

        WM_TIMER if wparam.0 == TIMER_ANIM_ID => {
            animate_and_render(hwnd, st);
            LRESULT(0)
        }

        WM_APP_SHUTDOWN => {
            if st.timer_running {
                // SAFETY: Valid HUD HWND & timer ID on owning thread.
                let _ = unsafe { KillTimer(Some(hwnd), TIMER_ANIM_ID) };
                st.timer_running = false;
            }
            // SAFETY: Destroying own HUD window triggers WM_DESTROY -> PostQuitMessage(0).
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }

        WM_DESTROY => {
            // SAFETY: Signals GetMessageW loop exit cleanly.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }

        WM_NCDESTROY => {
            // SAFETY: Zero out GWLP_USERDATA and reclaim `WindowUserState` allocation once.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(state_ptr));
            }
            LRESULT(0)
        }

        // SAFETY: Unhandled Win32 messages fall back cleanly.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn sync_from_shared(hwnd: HWND, st: &mut WindowUserState) {
    let (pres, edge, target_bars) = {
        let g = lock_unpoisoned(&st.shared);
        (g.presentation.clone(), g.edge, g.target_bars)
    };
    st.last_pres = pres.clone();
    st.last_edge = edge;

    let should_show = !matches!(pres, HudPresentation::Hidden);
    let wants_timer = matches!(
        pres,
        HudPresentation::Listening { .. } | HudPresentation::Processing { .. }
    );

    if !should_show {
        if st.timer_running {
            // SAFETY: Stops timer while HUD is hidden so idle daemon uses 0% CPU.
            let _ = unsafe { KillTimer(Some(hwnd), TIMER_ANIM_ID) };
            st.timer_running = false;
        }
        if st.visible {
            // SAFETY: Hides HUD window without affecting active focus.
            let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd, SW_HIDE) };
            st.visible = false;
        }
        st.smooth_bars = [0.14; HUD_BAND_COUNT];
        return;
    }

    // Seed smooth bars immediately on initial show.
    if !st.visible {
        st.smooth_bars = target_bars;
    }

    render_and_commit(hwnd, st);

    if !st.visible {
        // SAFETY: Shows floating layered HUD without activating it.
        let _ = unsafe {
            windows::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd, SW_SHOWNOACTIVATE)
        };
        st.visible = true;
    }

    if wants_timer && !st.timer_running {
        // SAFETY: Runs smooth ~60fps equalizer animation strictly while active.
        let _ = unsafe { SetTimer(Some(hwnd), TIMER_ANIM_ID, ANIM_FRAME_MS, None) };
        st.timer_running = true;
    } else if !wants_timer && st.timer_running {
        // SAFETY: Stops timer cleanly when showing static toast pill.
        let _ = unsafe { KillTimer(Some(hwnd), TIMER_ANIM_ID) };
        st.timer_running = false;
    }
}

fn animate_and_render(hwnd: HWND, st: &mut WindowUserState) {
    let target_bars = {
        let g = lock_unpoisoned(&st.shared);
        g.target_bars
    };

    if matches!(st.last_pres, HudPresentation::Processing { .. }) {
        st.wave_phase = (st.wave_phase + 0.19) % std::f32::consts::TAU;
        for (i, bar) in st.smooth_bars.iter_mut().enumerate() {
            let ripple = 0.22 + 0.26 * (0.5 + 0.5 * (st.wave_phase - (i as f32) * 0.52).sin());
            *bar += (ripple - *bar) * 0.28;
        }
    } else {
        for (bar, &target) in st.smooth_bars.iter_mut().zip(target_bars.iter()) {
            *bar += (target - *bar) * 0.38;
        }
    }

    render_and_commit(hwnd, st);
}

fn window_dpi_scale(hwnd: HWND) -> f32 {
    // SAFETY: Queries monitor-adjusted DPI for our own HUD window.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        1.0
    } else {
        (dpi as f32 / 96.0).clamp(1.0, 3.0)
    }
}

fn primary_work_area() -> RECT {
    // SAFETY: Primary monitor work area excl. taskbar (`MONITOR_DEFAULTTOPRIMARY`).
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `mi.cbSize` initialized cleanly.
    if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        mi.rcWork
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        }
    }
}

fn compute_window_origin(work: RECT, edge: HudPosition, win_w: i32, win_h: i32, dpi_scale: f32) -> (i32, i32) {
    let margin_outer = (SCREEN_EDGE_MARGIN_DP * dpi_scale).round() as i32;
    let margin_shadow = (MARGIN_SHADOW_DP * dpi_scale).round() as i32;
    let x = work.left + ((work.right - work.left) - win_w) / 2;
    let y = match edge {
        HudPosition::BottomCenter => work.bottom - win_h - margin_outer + margin_shadow,
        HudPosition::TopCenter => work.top + margin_outer - margin_shadow,
    };
    let max_x = (work.right - win_w).max(work.left);
    let max_y = (work.bottom - win_h).max(work.top);
    (x.clamp(work.left, max_x), y.clamp(work.top, max_y))
}

fn render_and_commit(hwnd: HWND, st: &mut WindowUserState) {
    let dpi_scale = window_dpi_scale(hwnd);

    let (metrics, toast_parts) = match &st.last_pres {
        HudPresentation::Hidden => return,
        HudPresentation::Listening { .. } | HudPresentation::Processing { .. } => {
            (PillMetrics::for_capsule(dpi_scale), None)
        }
        HudPresentation::Toast {
            kind,
            title,
            detail,
        } => {
            let (title_w, detail_w) = measure_toast_text_widths(dpi_scale, title, detail);
            let text_w = title_w.max(detail_w);
            let content_w_dp = (14.0 + 24.0 + 10.0 + (text_w as f32 / dpi_scale) + 16.0)
                .clamp(TOAST_MIN_W_DP, TOAST_MAX_W_DP);
            (
                PillMetrics::with_pill_width(content_w_dp, dpi_scale),
                Some((kind.clone(), title.clone(), detail.clone())),
            )
        }
    };

    let buf_len = (metrics.win_w * metrics.win_h).max(1) as usize;
    st.pixels.clear();
    st.pixels.resize(buf_len, 0);

    if let Some((kind, title, detail)) = toast_parts {
        rasterize_toast_background(&mut st.pixels, &metrics, &kind);
        composite_toast_text(&mut st.pixels, &metrics, &title, &detail);
    } else {
        let (locked, is_processing) = match st.last_pres {
            HudPresentation::Listening {
                locked_hands_free, ..
            } => (locked_hands_free, false),
            HudPresentation::Processing { .. } => (false, true),
            _ => (false, false),
        };
        rasterize_dictation_pill(
            &mut st.pixels,
            &metrics,
            &st.smooth_bars,
            locked,
            is_processing,
            st.hover,
        );
    }

    commit_layered_bitmap(hwnd, &metrics, st.last_edge, &st.pixels);
}

fn commit_layered_bitmap(
    hwnd: HWND,
    m: &PillMetrics,
    edge: HudPosition,
    argb_pixels: &[u32],
) {
    let work = primary_work_area();
    let (dst_x, dst_y) = compute_window_origin(work, edge, m.win_w, m.win_h, m.dpi_scale);

    // SAFETY: Acquire screen DC cleanly and release before returning.
    let screen_dc = unsafe { GetDC(None) };
    // SAFETY: Create offscreen memory DC compatible with screen.
    let mem_dc = unsafe { CreateCompatibleDC(Some(screen_dc)) };
    if mem_dc.0.is_null() {
        // SAFETY: Releases screen DC cleanly.
        unsafe {
            let _ = ReleaseDC(None, screen_dc);
        }
        return;
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: m.win_w,
            biHeight: -m.win_h, // Top-down DIB matches row-major pixel order.
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits_ptr: *mut c_void = null_mut();
    // SAFETY: Allocates top-down 32-bpp DIBSection matching `m.win_w * m.win_h`.
    let hbmp = unsafe {
        CreateDIBSection(Some(screen_dc), &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
    };
    let Ok(bmp) = hbmp else {
        // SAFETY: Releases temporary DCs on error.
        unsafe {
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
        }
        return;
    };

    if !bits_ptr.is_null() {
        // SAFETY: `bits_ptr` holds `m.win_w * m.win_h` 32-bit BGRA pixels owned by `bmp`.
        unsafe {
            std::ptr::copy_nonoverlapping(
                argb_pixels.as_ptr(),
                bits_ptr.cast::<u32>(),
                argb_pixels.len(),
            );
        }
    }

    // SAFETY: Selects bitmap into `mem_dc`, commits via `UpdateLayeredWindow`, restores & frees GDI objects.
    unsafe {
        let old_obj = SelectObject(mem_dc, HGDIOBJ(bmp.0));
        let dst_pt = POINT { x: dst_x, y: dst_y };
        let dst_sz = SIZE {
            cx: m.win_w,
            cy: m.win_h,
        };
        let src_pt = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };

        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            dst_x,
            dst_y,
            m.win_w,
            m.win_h,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
        let _ = UpdateLayeredWindow(
            hwnd,
            Some(screen_dc),
            Some(&dst_pt),
            Some(&dst_sz),
            Some(mem_dc),
            Some(&src_pt),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );

        let _ = SelectObject(mem_dc, old_obj);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
    }
}

/// Premultiplied BGRA pixel helper (GDI `DIB_RGB_COLORS` top-down layout is 0xAA_RR_GG_BB in LE `u32`).
#[inline]
fn blend_premul(dst: &mut u32, r: f32, g: f32, b: f32, alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.001 {
        return;
    }
    let cur = *dst;
    let d_a = ((cur >> 24) & 0xFF) as f32 / 255.0;
    let d_r = ((cur >> 16) & 0xFF) as f32 / 255.0;
    let d_g = ((cur >> 8) & 0xFF) as f32 / 255.0;
    let d_b = (cur & 0xFF) as f32 / 255.0;

    let inv = 1.0 - a;
    let out_a = (a + d_a * inv).clamp(0.0, 1.0);
    let out_r = (r * a + d_r * inv).clamp(0.0, 1.0);
    let out_g = (g * a + d_g * inv).clamp(0.0, 1.0);
    let out_b = (b * a + d_b * inv).clamp(0.0, 1.0);

    let pa = (out_a * 255.0).round() as u32;
    let pr = (out_r * 255.0).round() as u32;
    let pg = (out_g * 255.0).round() as u32;
    let pb = (out_b * 255.0).round() as u32;
    *dst = (pa << 24) | (pr << 16) | (pg << 8) | pb;
}

#[inline]
fn sd_round_box(px: f32, py: f32, bx: f32, by: f32, radius: f32) -> f32 {
    let qx = px.abs() - (bx - radius);
    let qy = py.abs() - (by - radius);
    let out = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    out + inside - radius
}

#[inline]
fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let denom = bax * bax + bay * bay;
    let h = if denom > 0.0001 {
        ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    (dx * dx + dy * dy).sqrt()
}

fn draw_pill_shell(pixels: &mut [u32], m: &PillMetrics) {
    let cx = m.pill_x + m.pill_w * 0.5;
    let cy = m.pill_y + m.pill_h * 0.5;
    let half_w = m.pill_w * 0.5;
    let half_h = m.pill_h * 0.5;
    let radius = half_h;
    let shadow_blur = 8.5 * m.dpi_scale;
    let shadow_dy = 3.0 * m.dpi_scale;

    for py_i in 0..m.win_h {
        let py = py_i as f32 + 0.5;
        let v_frac = ((py - m.pill_y) / m.pill_h).clamp(0.0, 1.0);
        for px_i in 0..m.win_w {
            let px = px_i as f32 + 0.5;
            let idx = (py_i * m.win_w + px_i) as usize;
            let Some(cell) = pixels.get_mut(idx) else {
                continue;
            };

            // 1. Soft drop shadow underneath capsule.
            let ds = sd_round_box(px - cx, py - (cy + shadow_dy), half_w, half_h, radius);
            if ds > 0.0 && ds < shadow_blur {
                let t = 1.0 - (ds / shadow_blur);
                blend_premul(cell, 0.0, 0.0, 0.0, 0.34 * t * t);
            }

            // 2. Capsule interior dark glass gradient (`#1B1E23` -> `#111317`, high contrast).
            let d = sd_round_box(px - cx, py - cy, half_w, half_h, radius);
            let cov = (0.75 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                let r = 0.115 - 0.038 * v_frac;
                let g = 0.122 - 0.040 * v_frac;
                let b = 0.138 - 0.044 * v_frac;
                blend_premul(cell, r, g, b, 0.94 * cov);
            }

            // 3. Subtle 1px specular rim border (brighter at top, softer at bottom).
            let border_dist = (d + 0.6).abs();
            let rim_cov = ((1.0 - border_dist).clamp(0.0, 1.0)) * cov;
            if rim_cov > 0.0 {
                let rim_alpha = (0.25 - 0.15 * v_frac).clamp(0.08, 0.28);
                blend_premul(cell, 1.0, 1.0, 1.0, rim_alpha * rim_cov);
            }
        }
    }
}

fn rasterize_dictation_pill(
    pixels: &mut [u32],
    m: &PillMetrics,
    bars: &[f32; HUD_BAND_COUNT],
    locked: bool,
    processing: bool,
    hover: HitPart,
) {
    draw_pill_shell(pixels, m);

    let s = m.dpi_scale;
    // Left Cancel button (`✕`) + Right Stop button (`■`)
    let cancel_bg_alpha = if hover == HitPart::Cancel { 0.26 } else { 0.14 };
    let stop_bg_alpha = if processing {
        0.65
    } else if hover == HitPart::Stop {
        1.0
    } else {
        0.92
    };
    let (stop_r, stop_g, stop_b) = if hover == HitPart::Stop {
        (0.97, 0.44, 0.44)
    } else {
        (0.94, 0.27, 0.27)
    };

    let cross_half = 4.3 * s;
    let cross_thick = 0.95 * s;
    let sq_half = 4.6 * s;
    let sq_radius = 1.6 * s;

    let min_y = (m.pill_y - 2.0).max(0.0) as i32;
    let max_y = ((m.pill_y + m.pill_h + 2.0).ceil() as i32).min(m.win_h);
    let min_x = (m.pill_x - 2.0).max(0.0) as i32;
    let max_x = ((m.pill_x + m.pill_w + 2.0).ceil() as i32).min(m.win_w);

    for py_i in min_y..max_y {
        let py = py_i as f32 + 0.5;
        for px_i in min_x..max_x {
            let px = px_i as f32 + 0.5;
            let idx = (py_i * m.win_w + px_i) as usize;
            let Some(cell) = pixels.get_mut(idx) else {
                continue;
            };

            // Left Cancel circle + `×`
            let dc = ((px - m.cancel_cx).powi(2) + (py - m.cancel_cy).powi(2)).sqrt() - m.btn_r;
            let cc = (0.7 - dc).clamp(0.0, 1.0);
            if cc > 0.0 {
                blend_premul(cell, 1.0, 1.0, 1.0, cancel_bg_alpha * cc);
                let d1 = sd_segment(
                    px,
                    py,
                    m.cancel_cx - cross_half,
                    m.cancel_cy - cross_half,
                    m.cancel_cx + cross_half,
                    m.cancel_cy + cross_half,
                ) - cross_thick;
                let d2 = sd_segment(
                    px,
                    py,
                    m.cancel_cx + cross_half,
                    m.cancel_cy - cross_half,
                    m.cancel_cx - cross_half,
                    m.cancel_cy + cross_half,
                ) - cross_thick;
                let x_cov = (0.7 - d1.min(d2)).clamp(0.0, 1.0);
                if x_cov > 0.0 {
                    blend_premul(cell, 0.96, 0.97, 0.99, 0.92 * x_cov);
                }
            }

            // Right Stop circle + `■`
            let ds = ((px - m.stop_cx).powi(2) + (py - m.stop_cy).powi(2)).sqrt() - m.btn_r;
            let sc = (0.7 - ds).clamp(0.0, 1.0);
            if sc > 0.0 {
                blend_premul(cell, stop_r, stop_g, stop_b, stop_bg_alpha * sc);
                let d_sq = sd_round_box(
                    px - m.stop_cx,
                    py - m.stop_cy,
                    sq_half,
                    sq_half,
                    sq_radius,
                );
                let sq_cov = (0.7 - d_sq).clamp(0.0, 1.0);
                if sq_cov > 0.0 {
                    blend_premul(cell, 1.0, 1.0, 1.0, 0.96 * sq_cov);
                }
            }
        }
    }

    // 12 rounded equalizer bars
    let bar_w = 3.2 * s;
    let bar_half_w = bar_w * 0.5;
    let bar_gap = 4.0 * s;
    let max_bar_h = 22.0 * s;
    let min_bar_h = bar_w;
    let cy = m.pill_y + m.pill_h * 0.5;

    let (br, bg, bb) = if locked {
        (0.18, 0.83, 0.75) // Soft mint-cyan while locked hands-free
    } else if processing {
        (0.65, 0.88, 0.84)
    } else {
        (0.95, 0.97, 0.99)
    };

    for (i, &level) in bars.iter().enumerate() {
        let bx = m.wave_start_x + (i as f32) * (bar_w + bar_gap) + bar_half_w;
        let bh = (min_bar_h + (max_bar_h - min_bar_h) * level.clamp(0.0, 1.0)).max(min_bar_h);
        let half_h = bh * 0.5;
        let x0 = ((bx - bar_half_w - 1.5).floor() as i32).max(0);
        let x1 = ((bx + bar_half_w + 1.5).ceil() as i32).min(m.win_w);
        let y0 = ((cy - half_h - 1.5).floor() as i32).max(0);
        let y1 = ((cy + half_h + 1.5).ceil() as i32).min(m.win_h);

        for py_i in y0..y1 {
            let py = py_i as f32 + 0.5;
            for px_i in x0..x1 {
                let px = px_i as f32 + 0.5;
                let d = sd_round_box(px - bx, py - cy, bar_half_w, half_h, bar_half_w);
                let cov = (0.7 - d).clamp(0.0, 1.0);
                if cov > 0.0
                    && let Some(cell) = pixels.get_mut((py_i * m.win_w + px_i) as usize)
                {
                    blend_premul(cell, br, bg, bb, 0.95 * cov);
                }
            }
        }
    }
}

fn rasterize_toast_background(pixels: &mut [u32], m: &PillMetrics, kind: &ToastKind) {
    draw_pill_shell(pixels, m);

    let s = m.dpi_scale;
    let badge_r = 12.0 * s;
    let badge_cx = m.pill_x + 12.0 * s + badge_r;
    let badge_cy = m.pill_y + m.pill_h * 0.5;

    let (ir, ig, ib, bg_a) = match kind {
        ToastKind::CopiedToClipboard => (0.14, 0.77, 0.42, 0.22),
        ToastKind::Info => (0.18, 0.83, 0.75, 0.22),
        ToastKind::Error => (0.94, 0.31, 0.31, 0.24),
    };

    let x0 = ((badge_cx - badge_r - 2.0).floor() as i32).max(0);
    let x1 = ((badge_cx + badge_r + 2.0).ceil() as i32).min(m.win_w);
    let y0 = ((badge_cy - badge_r - 2.0).floor() as i32).max(0);
    let y1 = ((badge_cy + badge_r + 2.0).ceil() as i32).min(m.win_h);

    for py_i in y0..y1 {
        let py = py_i as f32 + 0.5;
        for px_i in x0..x1 {
            let px = px_i as f32 + 0.5;
            let idx = (py_i * m.win_w + px_i) as usize;
            let Some(cell) = pixels.get_mut(idx) else {
                continue;
            };
            let db = ((px - badge_cx).powi(2) + (py - badge_cy).powi(2)).sqrt() - badge_r;
            let bc = (0.7 - db).clamp(0.0, 1.0);
            if bc > 0.0 {
                blend_premul(cell, ir, ig, ib, bg_a * bc);
            }

            // Semantic crisp checkmark / exclamation / wave inside badge
            let d_sym = match kind {
                ToastKind::CopiedToClipboard => {
                    let s1 = sd_segment(
                        px,
                        py,
                        badge_cx - 4.2 * s,
                        badge_cy + 0.4 * s,
                        badge_cx - 1.2 * s,
                        badge_cy + 3.4 * s,
                    );
                    let s2 = sd_segment(
                        px,
                        py,
                        badge_cx - 1.2 * s,
                        badge_cy + 3.4 * s,
                        badge_cx + 4.4 * s,
                        badge_cy - 3.2 * s,
                    );
                    s1.min(s2) - 0.95 * s
                }
                ToastKind::Error => {
                    let stem = sd_segment(
                        px,
                        py,
                        badge_cx,
                        badge_cy - 4.2 * s,
                        badge_cx,
                        badge_cy + 1.0 * s,
                    ) - 0.95 * s;
                    let dot = ((px - badge_cx).powi(2) + (py - (badge_cy + 4.0 * s)).powi(2)).sqrt()
                        - 1.15 * s;
                    stem.min(dot)
                }
                ToastKind::Info => {
                    let b1 = sd_segment(
                        px,
                        py,
                        badge_cx - 3.2 * s,
                        badge_cy - 2.0 * s,
                        badge_cx - 3.2 * s,
                        badge_cy + 2.0 * s,
                    );
                    let b2 = sd_segment(
                        px,
                        py,
                        badge_cx,
                        badge_cy - 4.0 * s,
                        badge_cx,
                        badge_cy + 4.0 * s,
                    );
                    let b3 = sd_segment(
                        px,
                        py,
                        badge_cx + 3.2 * s,
                        badge_cy - 2.0 * s,
                        badge_cx + 3.2 * s,
                        badge_cy + 2.0 * s,
                    );
                    b1.min(b2).min(b3) - 0.9 * s
                }
            };
            let sc = (0.7 - d_sym).clamp(0.0, 1.0);
            if sc > 0.0 {
                blend_premul(cell, ir, ig, ib, 0.98 * sc);
            }
        }
    }
}

fn create_ui_font(px_height: i32, weight: i32) -> HFONT {
    let face: Vec<u16> = std::ffi::OsStr::new("Segoe UI")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: Standard Win32 UI font creation; caller frees with `DeleteObject`.
    unsafe {
        CreateFontW(
            -px_height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            DEFAULT_QUALITY,
            (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
            PCWSTR(face.as_ptr()),
        )
    }
}

fn measure_toast_text_widths(dpi_scale: f32, title: &str, detail: &str) -> (i32, i32) {
    // SAFETY: Offscreen GDI text measurement using temporary screen DC.
    let screen_dc = unsafe { GetDC(None) };
    // SAFETY: Create compatible DC for text width measurement.
    let mem_dc = unsafe { CreateCompatibleDC(Some(screen_dc)) };
    if mem_dc.0.is_null() {
        // SAFETY: Releases screen DC safely.
        unsafe {
            let _ = ReleaseDC(None, screen_dc);
        }
        return (120, 0);
    }

    let title_font = create_ui_font((13.0 * dpi_scale).round() as i32, 600);
    let detail_font = create_ui_font((11.0 * dpi_scale).round() as i32, 400);

    let title_w = measure_line_width(mem_dc, title_font, title);
    let detail_w = if detail.trim().is_empty() {
        0
    } else {
        measure_line_width(mem_dc, detail_font, detail)
    };

    // SAFETY: Clean up fonts and temporary DCs.
    unsafe {
        let _ = DeleteObject(HGDIOBJ(title_font.0));
        let _ = DeleteObject(HGDIOBJ(detail_font.0));
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
    }
    (title_w, detail_w)
}

fn measure_line_width(hdc: HDC, font: HFONT, text: &str) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let mut rc = RECT::default();
    // SAFETY: `DrawTextW(DT_CALCRECT)` computes bounding box in pixels without painting.
    unsafe {
        let old = SelectObject(hdc, HGDIOBJ(font.0));
        let _ = DrawTextW(
            hdc,
            &mut wide,
            &mut rc,
            DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
        );
        let _ = SelectObject(hdc, old);
    }
    (rc.right - rc.left).max(0)
}

fn composite_toast_text(pixels: &mut [u32], m: &PillMetrics, title: &str, detail: &str) {
    let s = m.dpi_scale;
    let text_x = (m.pill_x + 44.0 * s).round() as i32;
    let text_max_x = (m.pill_x + m.pill_w - 14.0 * s).round() as i32;
    let box_w = (text_max_x - text_x).max(20);
    let has_detail = !detail.trim().is_empty();
    let box_h = m.win_h;

    let title_font = create_ui_font((13.0 * s).round() as i32, 600);
    let detail_font = create_ui_font((11.0 * s).round() as i32, 400);

    let title_y = if has_detail {
        (m.pill_y + 8.0 * s).round() as i32
    } else {
        (m.pill_y + (m.pill_h - 16.0 * s) * 0.5).round() as i32
    };
    draw_gdi_alpha_text(
        pixels,
        m.win_w,
        m.win_h,
        title_font,
        title,
        text_x,
        title_y,
        box_w,
        box_h - title_y,
        (0.95, 0.97, 0.99),
    );

    if has_detail {
        let detail_y = (m.pill_y + 24.5 * s).round() as i32;
        draw_gdi_alpha_text(
            pixels,
            m.win_w,
            m.win_h,
            detail_font,
            detail,
            text_x,
            detail_y,
            box_w,
            box_h - detail_y,
            (0.64, 0.69, 0.76),
        );
    }

    // SAFETY: Release temporary GDI font handles.
    unsafe {
        let _ = DeleteObject(HGDIOBJ(title_font.0));
        let _ = DeleteObject(HGDIOBJ(detail_font.0));
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_gdi_alpha_text(
    dst: &mut [u32],
    dst_w: i32,
    dst_h: i32,
    font: HFONT,
    text: &str,
    ox: i32,
    oy: i32,
    box_w: i32,
    box_h: i32,
    rgb: (f32, f32, f32),
) {
    if text.is_empty() || box_w <= 0 || box_h <= 0 {
        return;
    }

    // SAFETY: Offscreen 32-bit DIB scratch surface to convert white-on-black GDI glyph coverage
    // cleanly into exact premultiplied alpha coverage without losing alpha bits.
    let screen_dc = unsafe { GetDC(None) };
    // SAFETY: Memory DC compatible with screen.
    let mem_dc = unsafe { CreateCompatibleDC(Some(screen_dc)) };
    if mem_dc.0.is_null() {
        // SAFETY: Releases screen DC cleanly.
        unsafe {
            let _ = ReleaseDC(None, screen_dc);
        }
        return;
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: box_w,
            biHeight: -box_h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits: *mut c_void = null_mut();
    // SAFETY: Allocates zeroed black top-down 32-bit DIB scratch buffer.
    let Ok(bmp) = (unsafe {
        CreateDIBSection(Some(screen_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
    }) else {
        // SAFETY: Frees temporary DCs on error.
        unsafe {
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
        }
        return;
    };

    if !bits.is_null() {
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: box_w,
            bottom: box_h,
        };
        // SAFETY: Selects font + DIB into `mem_dc`, draws white text on black scratch DIB, flushes GDI.
        unsafe {
            let old_bmp = SelectObject(mem_dc, HGDIOBJ(bmp.0));
            let old_font = SelectObject(mem_dc, HGDIOBJ(font.0));
            SetBkMode(mem_dc, TRANSPARENT);
            SetBkColor(mem_dc, COLORREF(0));
            SetTextColor(mem_dc, COLORREF(0x00FF_FFFF));
            let _ = DrawTextW(
                mem_dc,
                &mut wide,
                &mut rc,
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            let _ = GdiFlush();

            let len = (box_w * box_h) as usize;
            let src = std::slice::from_raw_parts(bits.cast::<u32>(), len);
            for y in 0..box_h {
                let dy = oy + y;
                if dy < 0 || dy >= dst_h {
                    continue;
                }
                for x in 0..box_w {
                    let dx = ox + x;
                    if dx < 0 || dx >= dst_w {
                        continue;
                    }
                    let Some(&px) = src.get((y * box_w + x) as usize) else {
                        continue;
                    };
                    let r = ((px >> 16) & 0xFF) as f32;
                    let g = ((px >> 8) & 0xFF) as f32;
                    let b = (px & 0xFF) as f32;
                    let coverage = (0.299 * r + 0.587 * g + 0.114 * b) / 255.0;
                    if coverage > 0.01
                        && let Some(cell) = dst.get_mut((dy * dst_w + dx) as usize)
                    {
                        blend_premul(cell, rgb.0, rgb.1, rgb.2, coverage);
                    }
                }
            }

            let _ = SelectObject(mem_dc, old_font);
            let _ = SelectObject(mem_dc, old_bmp);
        }
    }

    // SAFETY: Release temporary scratch bitmap and DCs.
    unsafe {
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
    }
}

fn unpack_lparam_xy(lparam: LPARAM) -> (i16, i16) {
    let raw = lparam.0 as u32;
    let x = (raw & 0xFFFF) as i16;
    let y = ((raw >> 16) & 0xFFFF) as i16;
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pill_hit_regions_place_cancel_and_stop_inside_capsule() {
        let m = PillMetrics::for_capsule(1.0);
        assert_eq!(
            m.hit_test(m.cancel_cx, m.cancel_cy, true),
            HitPart::Cancel
        );
        assert_eq!(m.hit_test(m.stop_cx, m.stop_cy, true), HitPart::Stop);
        assert_eq!(
            m.hit_test(m.pill_x + m.pill_w * 0.5, m.pill_y + m.pill_h * 0.5, true),
            HitPart::PillBody
        );
        assert_eq!(m.hit_test(0.0, 0.0, true), HitPart::None);
    }

    #[test]
    fn software_pill_rasterizer_renders_visible_capsule_and_toast() {
        let m = PillMetrics::for_capsule(1.25);
        let mut pixels = vec![0u32; (m.win_w * m.win_h) as usize];
        rasterize_dictation_pill(
            &mut pixels,
            &m,
            &[0.4; HUD_BAND_COUNT],
            true,
            false,
            HitPart::None,
        );
        let nonzero = pixels.iter().filter(|&&p| (p >> 24) > 0).count();
        assert!(nonzero > 2_000, "expected visible capsule pixels");

        pixels.fill(0);
        rasterize_toast_background(&mut pixels, &m, &ToastKind::CopiedToClipboard);
        composite_toast_text(&mut pixels, &m, "Copied to clipboard", "No text input focused");
        let toast_nonzero = pixels.iter().filter(|&&p| (p >> 24) > 0).count();
        assert!(toast_nonzero > 2_000, "expected visible toast pixels");
    }

    #[test]
    fn clamp_window_origin_keeps_hud_inside_work_area() {
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        };
        let (bx, by) = compute_window_origin(work, HudPosition::BottomCenter, 210, 70, 1.0);
        assert!(bx > 800 && bx < 920);
        assert!((930..=980).contains(&by));

        let (tx, ty) = compute_window_origin(work, HudPosition::TopCenter, 210, 70, 1.0);
        assert_eq!(bx, tx);
        assert!((0..=30).contains(&ty));
    }
}
