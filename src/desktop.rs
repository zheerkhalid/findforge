//! Desktop integration: the global hotkeys, the tray icon, "start with
//! Windows", the single-instance handshake, the quick search popup's
//! triggers (hotkey, launcher, Explorer's menu) and the optional take-over
//! of Windows search. A small hidden window on its own thread receives the
//! messages, so they arrive even while the main window is hidden.

use crate::integration::intercept::{self, Action, Front, Interceptor};
use crate::integration::launcher::{self, PopupRequest};
use crate::integration::{popup_win, registry};
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
    POINT, WPARAM,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, SendInput, UnregisterHotKey, HOT_KEY_MODIFIERS, INPUT,
    INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, MOD_NOREPEAT,
    VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub use crate::integration::hotkeys::{parse_hotkey, Hotkey};

fn hwnd(raw: isize) -> HWND {
    HWND(raw as *mut std::ffi::c_void)
}

// --------------------------------------------------------------------------------------
// Window helpers
// --------------------------------------------------------------------------------------

/// Shows the window (if hidden or minimised) and brings it to the front.
/// If it is the quick search popup right now, it turns back into the main
/// window first.
pub fn show_and_focus(raw: isize) {
    if raw == 0 {
        return;
    }
    if popup_win::is_active() {
        popup_win::leave(raw, true);
        return;
    }
    // SAFETY: a window handle of this process; stale handles just fail.
    unsafe {
        if !IsWindowVisible(hwnd(raw)).as_bool() {
            let cmd = if popup_win::take_maximize_on_show() {
                SW_SHOWMAXIMIZED
            } else {
                SW_SHOW
            };
            let _ = ShowWindow(hwnd(raw), cmd);
        }
        if IsIconic(hwnd(raw)).as_bool() {
            let _ = ShowWindow(hwnd(raw), SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd(raw));
    }
}

/// Hides the window completely (it stays reachable from the tray / hotkey).
pub fn hide_window(raw: isize) {
    if raw == 0 {
        return;
    }
    // SAFETY: a window handle of this process.
    unsafe {
        let _ = ShowWindow(hwnd(raw), SW_HIDE);
    }
}

pub fn is_visible(raw: isize) -> bool {
    // SAFETY: a window handle of this process.
    raw != 0 && unsafe { IsWindowVisible(hwnd(raw)).as_bool() }
}

/// Is this window the one the user is working in right now?
pub fn is_foreground(raw: isize) -> bool {
    // SAFETY: no arguments.
    raw != 0 && unsafe { GetForegroundWindow() } == hwnd(raw)
}

// --------------------------------------------------------------------------------------
// The quick search popup
// --------------------------------------------------------------------------------------

/// Size of the popup in points, as last left by the user.
static POPUP_SIZE: Mutex<[f32; 2]> = Mutex::new(crate::integration::placement::DEFAULT_POPUP);

/// Tells the popup triggers what size to open it at.
pub fn set_popup_size(size: [f32; 2]) {
    if let Ok(mut g) = POPUP_SIZE.lock() {
        *g = crate::integration::placement::clamp_popup_size(size);
    }
}

fn popup_size() -> [f32; 2] {
    POPUP_SIZE
        .lock()
        .map(|g| *g)
        .unwrap_or(crate::integration::placement::DEFAULT_POPUP)
}

/// What opening the popup found out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PopupOpened {
    /// The window that was in front before (to search the folder of a File
    /// Explorer window).
    pub previous: isize,
    pub request: PopupRequest,
}

/// Turns the main window into the popup next to the taskbar and shows it.
/// `None` when it already was the popup.
pub fn open_popup(main: isize, request: PopupRequest) -> Option<PopupOpened> {
    if main == 0 {
        return None;
    }
    let previous = popup_win::foreground();
    let (rect, _, _) = popup_win::target(popup_size());
    popup_win::enter(main, rect).then_some(PopupOpened { previous, request })
}

// --------------------------------------------------------------------------------------
// Background message window
// --------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopEvent {
    /// The global hotkey was pressed (the window has already been shown).
    Hotkey,
    /// Another copy of the program was started, or the tray icon was clicked
    /// (the window has already been shown).
    Show,
    /// "Exit" was chosen in the tray menu.
    Exit,
    /// The hotkey could not be registered (another program owns it).
    HotkeyUnavailable,
    /// The quick search hotkey could not be registered.
    QuickHotkeyUnavailable,
    /// The popup was opened (already on screen).
    PopupOpened(PopupOpened),
    /// The quick search hotkey was pressed while the popup is open.
    PopupToggle,
    /// The quick search hotkey was pressed while the main window is in front.
    QuickInMain,
}

const WM_TRAY: u32 = WM_APP + 1;
const WM_SET_HOTKEY: u32 = WM_APP + 2;
const WM_SET_TRAY: u32 = WM_APP + 3;
const WM_QUIT_THREAD: u32 = WM_APP + 4;
const WM_SHOW_MAIN: u32 = WM_APP + 5;
const WM_SET_QUICK: u32 = WM_APP + 6;
const WM_SET_INTERCEPT: u32 = WM_APP + 7;
const WM_POPUP_READY: u32 = WM_APP + 8;
const WM_RUN_ACTIONS: u32 = WM_APP + 9;
const HOTKEY_ID: i32 = 1;
const QUICK_HOTKEY_ID: i32 = 2;
const TICK_TIMER: usize = 7;
const MENU_SHOW: usize = 1;
const MENU_EXIT: usize = 2;
const CLASS_NAME: PCWSTR = w!("FindForgeDesktopWindow");

struct State {
    tx: Sender<DesktopEvent>,
    wake: Box<dyn Fn() + Send>,
    main_window: isize,
    tray: bool,
    window: isize,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn emit(event: DesktopEvent) {
    if let Ok(guard) = STATE.lock() {
        if let Some(s) = guard.as_ref() {
            let _ = s.tx.send(event);
            (s.wake)();
        }
    }
}

unsafe fn tray_data(window: HWND) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        ..Default::default()
    };
    let module = GetModuleHandleW(PCWSTR::null()).unwrap_or_default();
    // Icon resource 1 is the application icon embedded by the build script.
    data.hIcon = LoadIconW(HINSTANCE(module.0), PCWSTR(std::ptr::without_provenance(1)))
        .or_else(|_| LoadIconW(HINSTANCE::default(), IDI_APPLICATION))
        .unwrap_or_default();
    for (i, c) in "FindForge".encode_utf16().enumerate() {
        data.szTip[i] = c;
    }
    data
}

fn tray_on() -> bool {
    STATE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.tray))
        .unwrap_or(false)
}

unsafe fn set_tray(window: HWND, on: bool) {
    if on == tray_on() {
        return;
    }
    let data = tray_data(window);
    let _ = Shell_NotifyIconW(if on { NIM_ADD } else { NIM_DELETE }, &data);
    if let Ok(mut g) = STATE.lock() {
        if let Some(s) = g.as_mut() {
            s.tray = on;
        }
    }
}

/// The message File Explorer sends when it (re)starts: its tray icons are
/// gone and have to be added again.
fn taskbar_created() -> u32 {
    static MSG: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    // SAFETY: a static string.
    *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

unsafe fn tray_menu(window: HWND) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let _ = AppendMenuW(menu, MF_STRING, MENU_SHOW, w!("Show FindForge"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, MENU_EXIT, w!("Exit"));
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    // Needed so the menu closes when the user clicks elsewhere.
    let _ = SetForegroundWindow(window);
    let choice = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        0,
        window,
        None,
    );
    let _ = DestroyMenu(menu);
    match choice.0 as usize {
        MENU_SHOW => show_main(DesktopEvent::Show),
        MENU_EXIT => {
            // The main window must be awake to process the exit.
            let main = main_window();
            if popup_win::is_active() {
                popup_win::leave(main, false);
            }
            if main != 0 {
                let _ = ShowWindow(hwnd(main), SW_SHOWNOACTIVATE);
            }
            emit(DesktopEvent::Exit);
        }
        _ => {}
    }
}

fn main_window() -> isize {
    STATE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.main_window))
        .unwrap_or(0)
}

fn own_window() -> isize {
    STATE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.window))
        .unwrap_or(0)
}

fn show_main(event: DesktopEvent) {
    show_and_focus(main_window());
    emit(event);
}

/// The quick search hotkey, the launcher or Explorer's menu asked for the
/// popup.
fn popup_requested(request: PopupRequest, toggle: bool) {
    let main = main_window();
    if popup_win::is_active() {
        if toggle {
            emit(DesktopEvent::PopupToggle);
        } else {
            // A new scope from Explorer's menu while it is open: re-open.
            // SAFETY: a window of this process.
            unsafe {
                let _ = SetForegroundWindow(hwnd(main));
            }
            emit(DesktopEvent::PopupOpened(PopupOpened {
                previous: 0,
                request,
            }));
        }
        return;
    }
    if toggle && is_visible(main) && is_foreground(main) {
        // Already working in FindForge: its own search box is right there.
        emit(DesktopEvent::QuickInMain);
        return;
    }
    if let Some(opened) = open_popup(main, request) {
        emit(DesktopEvent::PopupOpened(opened));
    }
}

// --------------------------------------------------------------------------------------
// Taking over Windows search (experimental, off by default)
// --------------------------------------------------------------------------------------

struct Take {
    logic: Interceptor,
    keyboard: Option<HHOOK>,
    front: Option<HWINEVENTHOOK>,
    /// Actions decided inside the keyboard hook, run right after it.
    queued: Vec<Action>,
}

// SAFETY: the hook handles are only used on the desktop thread.
unsafe impl Send for Take {}

static TAKE: Mutex<Option<Take>> = Mutex::new(None);

fn now_ms() -> u64 {
    // SAFETY: no arguments.
    unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }
}

/// The program of the window in front.
unsafe fn front_of(window: HWND) -> Front {
    let mut pid = 0u32;
    GetWindowThreadProcessId(window, Some(&mut pid));
    if pid == 0 {
        return Front::Other;
    }
    if pid == GetCurrentProcessId() {
        return Front::Popup;
    }
    let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
        return Front::Other;
    };
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(
        process,
        PROCESS_NAME_WIN32,
        PWSTR(buf.as_mut_ptr()),
        &mut len,
    )
    .is_ok();
    let _ = CloseHandle(process);
    if !ok {
        return Front::Other;
    }
    intercept::classify(&String::from_utf16_lossy(&buf[..len as usize]))
}

unsafe extern "system" fn front_changed(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _window: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    let front_window = GetForegroundWindow();
    let front = front_of(front_window);
    let actions = match TAKE.lock() {
        Ok(mut g) => match g.as_mut() {
            Some(t) => t
                .logic
                .front_changed(front, front_window.0 as isize, now_ms()),
            None => Vec::new(),
        },
        Err(_) => Vec::new(),
    };
    run_actions(actions);
}

fn key_down(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: no pointers.
    unsafe { (GetAsyncKeyState(i32::from(vk.0)) as u16 & 0x8000) != 0 }
}

unsafe extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let injected = info.flags.0 & LLKHF_INJECTED.0 != 0;
        let key = intercept::Key {
            vk: info.vkCode as u16,
            down,
            shift: key_down(VK_SHIFT),
        };
        let mods = intercept::Mods {
            ctrl: key_down(VK_CONTROL),
            alt: key_down(VK_MENU),
            win: key_down(VK_LWIN) || key_down(VK_RWIN),
        };
        // Never wait inside the hook: if the lock is busy, let the key pass.
        if let Ok(mut g) = TAKE.try_lock() {
            if let Some(t) = g.as_mut() {
                let (verdict, actions) = t.logic.key(key, mods, injected, now_ms());
                if !actions.is_empty() {
                    t.queued.extend(actions);
                    let own = own_window();
                    let _ = PostMessageW(hwnd(own), WM_RUN_ACTIONS, WPARAM(0), LPARAM(0));
                }
                if verdict == intercept::Verdict::Swallow {
                    return LRESULT(1);
                }
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

fn send_keys(keys: &[intercept::Key]) {
    let mut inputs: Vec<INPUT> = Vec::new();
    let key = |vk: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let shift_now = key_down(VK_SHIFT);
    for k in keys {
        let wrap = k.down && k.shift && !shift_now;
        if wrap {
            inputs.push(key(VK_SHIFT.0, false));
        }
        inputs.push(key(k.vk, !k.down));
        if wrap {
            inputs.push(key(VK_SHIFT.0, true));
        }
    }
    if !inputs.is_empty() {
        // SAFETY: a valid slice of keyboard inputs.
        unsafe {
            SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    }
}

/// Carries out what the take-over logic decided (on the desktop thread).
fn run_actions(actions: Vec<Action>) {
    for a in actions {
        match a {
            Action::Hook => {
                // SAFETY: a low-level hook in this process, on this thread
                // (which runs a message loop); removed by Unhook / turn off.
                unsafe {
                    let module = GetModuleHandleW(PCWSTR::null()).unwrap_or_default();
                    let h =
                        SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), HINSTANCE(module.0), 0)
                            .ok();
                    if let Ok(mut g) = TAKE.lock() {
                        if let Some(t) = g.as_mut() {
                            if let Some(old) = t.keyboard.take() {
                                let _ = UnhookWindowsHookEx(old);
                            }
                            t.keyboard = h;
                        }
                    }
                }
            }
            Action::Unhook => unhook_keyboard(),
            Action::Close(window, front) => {
                // SAFETY: posting / typing only; nothing waits.
                unsafe {
                    match front {
                        // The Start menu closes with Esc.
                        Front::Start => send_keys(&[
                            intercept::Key {
                                vk: VK_ESCAPE.0,
                                down: true,
                                shift: false,
                            },
                            intercept::Key {
                                vk: VK_ESCAPE.0,
                                down: false,
                                shift: false,
                            },
                        ]),
                        _ => {
                            let _ = PostMessageW(hwnd(window), WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                    }
                    let own = own_window();
                    let _ = SetTimer(hwnd(own), TICK_TIMER, 200, None);
                }
            }
            Action::ShowPopup => popup_requested(PopupRequest::default(), false),
            Action::Replay(keys) => send_keys(&keys),
        }
    }
}

fn unhook_keyboard() {
    let old = TAKE
        .lock()
        .ok()
        .and_then(|mut g| g.as_mut().and_then(|t| t.keyboard.take()));
    if let Some(h) = old {
        // SAFETY: our own hook.
        unsafe {
            let _ = UnhookWindowsHookEx(h);
        }
    }
}

/// Turns the take-over on or off (desktop thread).
unsafe fn set_take_over(on: bool) {
    let mut actions = Vec::new();
    let mut add_front_hook = false;
    let mut remove_front_hook = None;
    if let Ok(mut g) = TAKE.lock() {
        let t = g.get_or_insert_with(|| Take {
            logic: Interceptor::default(),
            keyboard: None,
            front: None,
            queued: Vec::new(),
        });
        actions = t.logic.set_enabled(on);
        if on && t.front.is_none() {
            add_front_hook = true;
        }
        if !on {
            remove_front_hook = t.front.take();
        }
    }
    if add_front_hook {
        let h = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(front_changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        if !h.is_invalid() {
            if let Ok(mut g) = TAKE.lock() {
                if let Some(t) = g.as_mut() {
                    t.front = Some(h);
                }
            }
        }
    }
    if let Some(h) = remove_front_hook {
        let _ = UnhookWinEvent(h);
    }
    run_actions(actions);
    if !on {
        unhook_keyboard();
    }
}

unsafe extern "system" fn wnd_proc(
    window: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        m if m == taskbar_created() && m != 0 => {
            if tray_on() {
                let _ = Shell_NotifyIconW(NIM_ADD, &tray_data(window));
            }
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == QUICK_HOTKEY_ID => {
            popup_requested(PopupRequest::default(), true);
            LRESULT(0)
        }
        WM_HOTKEY => {
            let main = main_window();
            if popup_win::is_active() {
                show_main(DesktopEvent::Hotkey);
            } else if is_visible(main) && is_foreground(main) {
                // Pressing the hotkey again puts the window away.
                if tray_on() {
                    hide_window(main);
                } else {
                    let _ = ShowWindow(hwnd(main), SW_MINIMIZE);
                }
            } else {
                show_main(DesktopEvent::Hotkey);
            }
            LRESULT(0)
        }
        WM_SHOW_MAIN => {
            show_main(DesktopEvent::Show);
            LRESULT(0)
        }
        WM_COPYDATA => {
            let data = &*(lparam.0 as *const COPYDATASTRUCT);
            if data.dwData == launcher::COPYDATA_KIND && !data.lpData.is_null() {
                let units = std::slice::from_raw_parts(
                    data.lpData as *const u16,
                    (data.cbData / 2) as usize,
                );
                if let Some(req) = launcher::decode(units) {
                    // Answer at once; open the popup right after.
                    if let Ok(mut g) = PENDING.lock() {
                        *g = Some(req);
                    }
                    let _ = PostMessageW(window, WM_RUN_ACTIONS, WPARAM(1), LPARAM(0));
                    return LRESULT(1);
                }
            }
            LRESULT(0)
        }
        WM_TRAY => {
            match lparam.0 as u32 {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => show_main(DesktopEvent::Show),
                WM_RBUTTONUP | WM_CONTEXTMENU => tray_menu(window),
                _ => {}
            }
            LRESULT(0)
        }
        WM_SET_HOTKEY | WM_SET_QUICK => {
            let id = if msg == WM_SET_HOTKEY {
                HOTKEY_ID
            } else {
                QUICK_HOTKEY_ID
            };
            let _ = UnregisterHotKey(window, id);
            if lparam.0 != 0
                && RegisterHotKey(
                    window,
                    id,
                    HOT_KEY_MODIFIERS(wparam.0 as u32) | MOD_NOREPEAT,
                    lparam.0 as u32,
                )
                .is_err()
            {
                emit(if msg == WM_SET_HOTKEY {
                    DesktopEvent::HotkeyUnavailable
                } else {
                    DesktopEvent::QuickHotkeyUnavailable
                });
            }
            LRESULT(0)
        }
        WM_SET_TRAY => {
            set_tray(window, wparam.0 != 0);
            LRESULT(0)
        }
        WM_SET_INTERCEPT => {
            set_take_over(wparam.0 != 0);
            LRESULT(0)
        }
        WM_POPUP_READY => {
            let actions = TAKE
                .lock()
                .ok()
                .and_then(|mut g| g.as_mut().map(|t| t.logic.popup_ready()))
                .unwrap_or_default();
            run_actions(actions);
            LRESULT(0)
        }
        WM_RUN_ACTIONS => {
            if wparam.0 == 1 {
                let req = PENDING.lock().ok().and_then(|mut g| g.take());
                if let Some(req) = req {
                    popup_requested(req, false);
                }
            }
            let actions: Vec<Action> = TAKE
                .lock()
                .ok()
                .and_then(|mut g| g.as_mut().map(|t| std::mem::take(&mut t.queued)))
                .unwrap_or_default();
            run_actions(actions);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TICK_TIMER => {
            let (actions, busy) = TAKE
                .lock()
                .ok()
                .and_then(|mut g| {
                    g.as_mut()
                        .map(|t| (t.logic.tick(now_ms()), t.logic.handing_over()))
                })
                .unwrap_or_default();
            if !busy {
                let _ = KillTimer(window, TICK_TIMER);
            }
            run_actions(actions);
            LRESULT(0)
        }
        WM_QUIT_THREAD => {
            let _ = UnregisterHotKey(window, HOTKEY_ID);
            let _ = UnregisterHotKey(window, QUICK_HOTKEY_ID);
            set_take_over(false);
            set_tray(window, false);
            let _ = DestroyWindow(window);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(window, msg, wparam, lparam),
    }
}

/// A popup request handed over by another FindForge process.
static PENDING: Mutex<Option<PopupRequest>> = Mutex::new(None);

/// Handle to the background message window. Dropping it removes the
/// hotkeys, the hooks and the tray icon.
pub struct Desktop {
    window: isize,
}

impl Desktop {
    /// Starts the background thread. `wake` is called after every event so
    /// the user interface runs and picks it up.
    pub fn start(
        main_window: isize,
        tx: Sender<DesktopEvent>,
        wake: Box<dyn Fn() + Send>,
    ) -> Option<Desktop> {
        if let Ok(mut g) = STATE.lock() {
            *g = Some(State {
                tx,
                wake,
                main_window,
                tray: false,
                window: 0,
            });
        }
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<isize>();
        std::thread::Builder::new()
            .name("findforge-desktop".into())
            .spawn(move || {
                // SAFETY: a standard window class, window and message loop,
                // all owned by this thread.
                unsafe {
                    let module = GetModuleHandleW(PCWSTR::null()).unwrap_or_default();
                    let class = WNDCLASSW {
                        lpfnWndProc: Some(wnd_proc),
                        hInstance: HINSTANCE(module.0),
                        lpszClassName: CLASS_NAME,
                        ..Default::default()
                    };
                    RegisterClassW(&class);
                    let window = CreateWindowExW(
                        WS_EX_TOOLWINDOW,
                        CLASS_NAME,
                        w!("FindForge"),
                        WS_POPUP,
                        0,
                        0,
                        0,
                        0,
                        HWND::default(),
                        HMENU::default(),
                        HINSTANCE(module.0),
                        None,
                    );
                    let Ok(window) = window else {
                        let _ = ready_tx.send(0);
                        return;
                    };
                    if let Ok(mut g) = STATE.lock() {
                        if let Some(s) = g.as_mut() {
                            s.window = window.0 as isize;
                        }
                    }
                    // Also when FindForge runs as administrator.
                    let _ =
                        ChangeWindowMessageFilterEx(window, taskbar_created(), MSGFLT_ALLOW, None);
                    let _ = ready_tx.send(window.0 as isize);
                    let mut msg = MSG::default();
                    while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            })
            .ok()?;
        let window = ready_rx.recv().ok().filter(|w| *w != 0)?;
        Some(Desktop { window })
    }

    fn post(&self, msg: u32, wparam: usize, lparam: isize) {
        // SAFETY: posting to our own window; a stale handle just fails.
        unsafe {
            let _ = PostMessageW(hwnd(self.window), msg, WPARAM(wparam), LPARAM(lparam));
        }
    }

    /// Registers (or with `None`, removes) the global hotkey. If it is taken,
    /// [`DesktopEvent::HotkeyUnavailable`] arrives shortly after.
    pub fn set_hotkey(&self, hotkey: Option<Hotkey>) {
        match hotkey {
            Some(h) => self.post(WM_SET_HOTKEY, h.modifiers as usize, h.vk as isize),
            None => self.post(WM_SET_HOTKEY, 0, 0),
        }
    }

    /// Registers (or removes) the quick search popup's hotkey.
    pub fn set_quick_hotkey(&self, hotkey: Option<Hotkey>) {
        match hotkey {
            Some(h) => self.post(WM_SET_QUICK, h.modifiers as usize, h.vk as isize),
            None => self.post(WM_SET_QUICK, 0, 0),
        }
    }

    pub fn set_tray(&self, on: bool) {
        self.post(WM_SET_TRAY, usize::from(on), 0);
    }

    /// Turns the take-over of Windows search on or off.
    pub fn set_take_over(&self, on: bool) {
        self.post(WM_SET_INTERCEPT, usize::from(on), 0);
    }

    /// The popup's search box has the keyboard (keys kept back from Windows
    /// search are typed into it now).
    pub fn popup_ready(&self) {
        self.post(WM_POPUP_READY, 0, 0);
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.post(WM_QUIT_THREAD, 0, 0);
    }
}

/// Is the key combination free right now? Registers it for a moment on a
/// throw-away basis and gives it back at once. (Only says whether another
/// program holds it; FindForge's own registration counts as taken.)
pub fn hotkey_free(h: Hotkey) -> bool {
    // SAFETY: a thread-level registration (no window), removed right away.
    unsafe {
        const PROBE_ID: i32 = 0xBFF0;
        if RegisterHotKey(
            HWND::default(),
            PROBE_ID,
            HOT_KEY_MODIFIERS(h.modifiers) | MOD_NOREPEAT,
            h.vk,
        )
        .is_ok()
        {
            let _ = UnregisterHotKey(HWND::default(), PROBE_ID);
            true
        } else {
            false
        }
    }
}

// --------------------------------------------------------------------------------------
// Single instance
// --------------------------------------------------------------------------------------

/// Exists for as long as this is the running copy of FindForge.
pub struct InstanceGuard(HANDLE);

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this value.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Tries to become the running copy without disturbing another one.
fn try_claim() -> Option<InstanceGuard> {
    // SAFETY: plain Win32 calls with valid strings.
    unsafe {
        let handle = CreateMutexW(None, false, w!("FindForge.Running")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            return None;
        }
        Some(InstanceGuard(handle))
    }
}

/// Claims the "running copy" role. Returns `None` when another copy already
/// has it; that copy is asked to show its window, or with `popup`, its quick
/// search popup.
///
/// With `wait`, the claim is retried for that long first: a copy that was
/// just told to restart with other rights needs a moment to exit.
pub fn single_instance(
    wait: Option<std::time::Duration>,
    popup: Option<&PopupRequest>,
) -> Option<InstanceGuard> {
    let started = std::time::Instant::now();
    loop {
        if let Some(guard) = try_claim() {
            return Some(guard);
        }
        match wait {
            Some(limit) if started.elapsed() < limit => {
                std::thread::sleep(std::time::Duration::from_millis(100))
            }
            _ => break,
        }
    }
    // SAFETY: plain Win32 calls with valid strings and buffers.
    unsafe {
        if let Ok(other) = FindWindowW(CLASS_NAME, PCWSTR::null()) {
            if !other.is_invalid() {
                // This process was started by the user, so it may hand the
                // right to come to the front over to the running copy.
                let mut pid = 0u32;
                GetWindowThreadProcessId(other, Some(&mut pid));
                if pid != 0 {
                    let _ = AllowSetForegroundWindow(pid);
                }
                match popup {
                    Some(req) => {
                        let data = launcher::encode(req);
                        let cds = COPYDATASTRUCT {
                            dwData: launcher::COPYDATA_KIND,
                            cbData: (data.len() * 2) as u32,
                            lpData: data.as_ptr() as *mut std::ffi::c_void,
                        };
                        let mut result = 0usize;
                        let _ = SendMessageTimeoutW(
                            other,
                            WM_COPYDATA,
                            WPARAM(0),
                            LPARAM(&cds as *const _ as isize),
                            SMTO_ABORTIFHUNG,
                            2000,
                            Some(&mut result),
                        );
                    }
                    None => {
                        let _ = PostMessageW(other, WM_SHOW_MAIN, WPARAM(0), LPARAM(0));
                    }
                }
            }
        }
    }
    None
}

// --------------------------------------------------------------------------------------
// Start with Windows
// --------------------------------------------------------------------------------------

/// Is FindForge set to start when the user signs in?
pub fn autostart_enabled() -> bool {
    registry::autostart_enabled(&registry::Hive::real())
}

/// Adds or removes the per-user "start with Windows" entry.
pub fn set_autostart(on: bool) -> Result<(), String> {
    let exe = crate::integration::exe_path().ok_or("Could not find the program path.")?;
    registry::set_autostart(&registry::Hive::real(), &exe, on)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_copy_claims_the_role() {
        // The test process itself plays "the running copy".
        let first = try_claim();
        if first.is_some() {
            assert!(try_claim().is_none(), "a second claim must fail");
            drop(first);
            let again = try_claim();
            assert!(
                again.is_some(),
                "the role is free again after the guard is dropped"
            );
        }
        // (If a real FindForge is running on this PC the role is taken:
        // nothing to check then, and nothing is disturbed. single_instance
        // itself is not called: it would message a running FindForge.)
    }
}
