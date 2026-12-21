//! The folder shown by a File Explorer window, read through the Windows
//! shell's list of open folder windows (the documented `ShellWindows`
//! object). Nothing is changed in Explorer; it is only asked.

use crate::sys::from_wide;
use windows::core::Interface;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IServiceProvider,
    CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Shell::{
    IFolderView, IPersistFolder2, IShellBrowser, IShellWindows, SHGetPathFromIDListW,
    SID_STopLevelBrowser, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, IsWindowVisible, GA_ROOT};

/// Explorer folder windows have this class.
pub const EXPLORER_CLASS: &str = "CabinetWClass";

/// The file-system folder that the Explorer window `top` (a top-level
/// window handle) shows in its active tab, if it shows one (not "This PC",
/// "Home" or a search).
///
/// Runs COM on the calling thread; call it from a short-lived thread.
pub fn folder_of(top: isize) -> Option<String> {
    // SAFETY: COM is initialised for this call and released at the end;
    // every interface is dropped before CoUninitialize.
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = find(top);
        if init {
            CoUninitialize();
        }
        result
    }
}

unsafe fn find(top: isize) -> Option<String> {
    let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER).ok()?;
    let count = windows.Count().ok()?;
    // With tabs (Windows 11) one top-level window holds several browsers;
    // the visible one is the active tab.
    let mut fallback = None;
    for i in 0..count {
        let Ok(item) = windows.Item(&windows::core::VARIANT::from(i)) else {
            continue;
        };
        let Ok(sp) = item.cast::<IServiceProvider>() else {
            continue;
        };
        let Ok(browser) = sp.QueryService::<IShellBrowser>(&SID_STopLevelBrowser) else {
            continue;
        };
        let Ok(tab) = browser.GetWindow() else {
            continue;
        };
        if GetAncestor(tab, GA_ROOT) != HWND(top as *mut std::ffi::c_void) {
            continue;
        }
        let Some(path) = path_of(&browser) else {
            continue;
        };
        if IsWindowVisible(tab).as_bool() {
            return Some(path);
        }
        fallback.get_or_insert(path);
    }
    fallback
}

unsafe fn path_of(browser: &IShellBrowser) -> Option<String> {
    let view = browser.QueryActiveShellView().ok()?;
    let fv = view.cast::<IFolderView>().ok()?;
    let folder: IPersistFolder2 = fv.GetFolder().ok()?;
    let pidl = folder.GetCurFolder().ok()?;
    let mut buf = [0u16; 260];
    let ok = SHGetPathFromIDListW(pidl, &mut buf).as_bool();
    CoTaskMemFree(Some(pidl as *const std::ffi::c_void));
    let path = from_wide(&buf);
    (ok && !path.is_empty()).then_some(path)
}
