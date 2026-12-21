//! Turns FindForge's own window into the quick search popup and back.
//!
//! While FindForge sits in the tray its window is hidden, and a hidden
//! window does not draw. So the popup is not a second window: the one
//! window is given the popup's shape (no title bar, no taskbar button,
//! above other windows) and place while it is still hidden, then shown.
//! Closing the popup hides it and puts the old shape and place back, still
//! hidden, before the main window is ever shown again. All of this is done
//! with plain window calls, so it is quick (no new window, no new drawing
//! context).

use super::placement::{self, Placement, PxRect};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_GETTASKBARPOS, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::*;

fn hwnd(raw: isize) -> HWND {
    HWND(raw as *mut std::ffi::c_void)
}

fn px(r: RECT) -> PxRect {
    PxRect::new(r.left, r.top, r.right, r.bottom)
}

/// The main window as it was before it became the popup.
struct Saved {
    style: isize,
    ex_style: isize,
    placement: WINDOWPLACEMENT,
    visible: bool,
}

static SAVED: Mutex<Option<Saved>> = Mutex::new(None);
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The main window was maximized when it was put away into the popup while
/// hidden; it is maximized again when it is next shown.
static MAXIMIZE_ON_SHOW: AtomicBool = AtomicBool::new(false);
/// The taskbar side the popup was last placed against.
static LAST_EDGE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn edge_code(e: placement::Edge) -> u8 {
    match e {
        placement::Edge::Bottom => 0,
        placement::Edge::Top => 1,
        placement::Edge::Left => 2,
        placement::Edge::Right => 3,
    }
}

/// The taskbar side the popup was last placed against (the popup grows
/// away from it when resized).
pub fn last_edge() -> placement::Edge {
    match LAST_EDGE.load(Ordering::SeqCst) {
        1 => placement::Edge::Top,
        2 => placement::Edge::Left,
        3 => placement::Edge::Right,
        _ => placement::Edge::Bottom,
    }
}

/// Is the window currently the popup?
pub fn is_active() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

/// Should the next "show the main window" maximize it? (Clears the flag.)
pub fn take_maximize_on_show() -> bool {
    MAXIMIZE_ON_SHOW.swap(false, Ordering::SeqCst)
}

/// Where the popup goes for a size in points: the monitor under the mouse,
/// next to its taskbar, lined up with the mouse when it is on the taskbar.
pub fn target(size_pt: [f32; 2]) -> (PxRect, f32, placement::Edge) {
    // SAFETY: plain queries with valid out-pointers.
    unsafe {
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let ok = GetMonitorInfoW(monitor, &mut info).as_bool();
        let (mon, work) = if ok {
            (px(info.rcMonitor), px(info.rcWork))
        } else {
            let r = PxRect::new(0, 0, 1280, 800);
            (r, r)
        };
        let (mut dx, mut dy) = (96u32, 96u32);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_err() {
            dx = 96;
        }
        let scale = dx as f32 / 96.0;
        let mut bar = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        let taskbar = (SHAppBarMessage(ABM_GETTASKBARPOS, &mut bar) != 0).then(|| px(bar.rc));
        let (edge, gap) = placement::taskbar_edge(mon, work, taskbar);
        let p = Placement {
            monitor: mon,
            work,
            edge,
            overlap: if work == mon { gap } else { 0 },
            scale,
            along: placement::along_from_cursor(mon, work, edge, (cursor.x, cursor.y)),
        };
        LAST_EDGE.store(edge_code(edge), Ordering::SeqCst);
        (placement::place(&p, size_pt), scale, edge)
    }
}

/// The window's current rectangle and the DPI scale of its monitor.
pub fn current(raw: isize) -> Option<(PxRect, f32)> {
    // SAFETY: a window of this process; stale handles just fail.
    unsafe {
        let mut r = RECT::default();
        GetWindowRect(hwnd(raw), &mut r).ok()?;
        let monitor = MonitorFromWindow(hwnd(raw), MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (96u32, 96u32);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_err() {
            dx = 96;
        }
        Some((px(r), dx as f32 / 96.0))
    }
}

/// Moves and sizes the window (twice: moving to a monitor with another DPI
/// makes the window system resize it on the way).
pub fn set_rect(raw: isize, r: PxRect, flags: SET_WINDOW_POS_FLAGS) {
    // SAFETY: a window of this process.
    unsafe {
        for _ in 0..2 {
            let _ = SetWindowPos(
                hwnd(raw),
                HWND_TOPMOST,
                r.left,
                r.top,
                r.width(),
                r.height(),
                flags | SWP_NOACTIVATE,
            );
        }
    }
}

/// Makes the window the popup at `rect` and shows it in front. Returns
/// false when it already is the popup (then it is only moved to the front).
pub fn enter(raw: isize, rect: PxRect) -> bool {
    if raw == 0 {
        return false;
    }
    let w = hwnd(raw);
    if is_active() {
        // SAFETY: a window of this process.
        unsafe {
            let _ = SetForegroundWindow(w);
        }
        return false;
    }
    // SAFETY: a window of this process; every change is undone by `leave`.
    unsafe {
        let mut wp = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        let _ = GetWindowPlacement(w, &mut wp);
        let saved = Saved {
            style: GetWindowLongPtrW(w, GWL_STYLE),
            ex_style: GetWindowLongPtrW(w, GWL_EXSTYLE),
            placement: wp,
            visible: IsWindowVisible(w).as_bool() && !IsIconic(w).as_bool(),
        };
        if let Ok(mut g) = SAVED.lock() {
            *g = Some(saved);
        }
        ACTIVE.store(true, Ordering::SeqCst);
        let style = GetWindowLongPtrW(w, GWL_STYLE);
        let ex = GetWindowLongPtrW(w, GWL_EXSTYLE);
        let _ = ShowWindow(w, SW_HIDE);
        // Out of minimized / maximized, with the popup as the normal place.
        let mut popup = wp;
        popup.showCmd = SW_HIDE.0 as u32;
        popup.flags = WINDOWPLACEMENT_FLAGS(0);
        popup.rcNormalPosition = RECT {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        };
        let _ = SetWindowPlacement(w, &popup);
        let chrome =
            (WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU).0 as isize;
        SetWindowLongPtrW(w, GWL_STYLE, (style & !chrome) | WS_POPUP.0 as isize);
        SetWindowLongPtrW(
            w,
            GWL_EXSTYLE,
            (ex & !(WS_EX_APPWINDOW.0 as isize)) | WS_EX_TOOLWINDOW.0 as isize,
        );
        // Rounded corners on Windows 11 (ignored elsewhere).
        let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            w,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        set_rect(raw, rect, SWP_FRAMECHANGED);
        let _ = ShowWindow(w, SW_SHOWNORMAL);
        set_rect(raw, rect, SWP_FRAMECHANGED);
        let _ = SetForegroundWindow(w);
    }
    true
}

/// Puts the popup away: hides it and gives the main window back its shape
/// and place. With `show_main`, or when the main window was open before,
/// the main window is shown again (without taking the keyboard).
pub fn leave(raw: isize, show_main: bool) {
    if raw == 0 || !is_active() {
        return;
    }
    let saved = SAVED.lock().ok().and_then(|mut g| g.take());
    let w = hwnd(raw);
    // SAFETY: a window of this process; restores what `enter` saved.
    unsafe {
        let _ = ShowWindow(w, SW_HIDE);
        let _ = SetWindowPos(
            w,
            HWND_NOTOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        if let Some(s) = saved {
            SetWindowLongPtrW(
                w,
                GWL_STYLE,
                s.style & !((WS_MAXIMIZE | WS_MINIMIZE | WS_VISIBLE).0 as isize),
            );
            SetWindowLongPtrW(w, GWL_EXSTYLE, s.ex_style);
            let _ = SetWindowPos(
                w,
                HWND::default(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            let was_max = s.placement.showCmd == SW_SHOWMAXIMIZED.0 as u32
                || (s.style & WS_MAXIMIZE.0 as isize) != 0;
            let was_min = s.placement.showCmd == SW_SHOWMINIMIZED.0 as u32
                || (s.style & WS_MINIMIZE.0 as isize) != 0;
            let mut wp = s.placement;
            wp.showCmd = SW_HIDE.0 as u32;
            // Twice: going back to a monitor with another DPI resizes on the way.
            let _ = SetWindowPlacement(w, &wp);
            let _ = SetWindowPlacement(w, &wp);
            ACTIVE.store(false, Ordering::SeqCst);
            if s.visible || show_main {
                let cmd = if was_max {
                    SW_SHOWMAXIMIZED
                } else if show_main {
                    SW_SHOWNORMAL
                } else {
                    SW_SHOWNOACTIVATE
                };
                let _ = ShowWindow(w, cmd);
                if show_main {
                    let _ = SetForegroundWindow(w);
                }
            } else if was_min && !s.visible && (s.style & WS_VISIBLE.0 as isize) != 0 {
                // It was minimized on the taskbar: put it back there.
                let _ = ShowWindow(w, SW_SHOWMINNOACTIVE);
            } else if was_max {
                MAXIMIZE_ON_SHOW.store(true, Ordering::SeqCst);
            }
        } else {
            ACTIVE.store(false, Ordering::SeqCst);
        }
    }
}

/// The mouse position on screen, in pixels.
pub fn cursor_pos() -> (i32, i32) {
    let mut pt = POINT::default();
    // SAFETY: a valid out-pointer.
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    (pt.x, pt.y)
}

/// The window in front right now (before the popup takes over).
pub fn foreground() -> isize {
    // SAFETY: no arguments.
    unsafe { GetForegroundWindow().0 as isize }
}

/// The window class of a window (`CabinetWClass` for File Explorer).
pub fn class_name(raw: isize) -> String {
    let mut buf = [0u16; 128];
    // SAFETY: the buffer outlives the call.
    let n = unsafe { GetClassNameW(hwnd(raw), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}
