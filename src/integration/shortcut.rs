//! The "FindForge Quick Search" shortcut in the Start menu, which the user
//! can pin to the taskbar (FindForge never pins anything itself). It runs
//! `FindForge.exe --popup` and has an application ID of its own, so a pinned
//! copy stays a separate taskbar button instead of turning into FindForge's
//! window button.

use crate::sys::wide;
use std::path::{Path, PathBuf};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::{PropVariantChangeType, PVCHF_DEFAULT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    FOLDERID_Programs, IShellLinkW, SHGetKnownFolderPath, ShellLink, KF_FLAG_DEFAULT,
};

pub const SHORTCUT_NAME: &str = "FindForge Quick Search.lnk";
/// Application ID of the launcher shortcut.
pub const LAUNCHER_APP_ID: &str = "ZheerKhalid.FindForge.QuickSearch";
pub const LAUNCHER_ARGS: &str = "--popup";

/// The user's Start menu programs folder.
pub fn start_menu_folder() -> Option<PathBuf> {
    // SAFETY: the returned string is freed by windows-rs' PWSTR handling below.
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const std::ffi::c_void));
        s.map(PathBuf::from)
    }
}

/// Where the shortcut goes in the Start menu.
pub fn start_menu_shortcut() -> Option<PathBuf> {
    start_menu_folder().map(|d| d.join(SHORTCUT_NAME))
}

/// Runs `f` with COM ready on this thread.
fn with_com<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    // SAFETY: balanced with CoUninitialize when it succeeded.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let r = f();
        if init {
            CoUninitialize();
        }
        r
    }
}

/// Writes the shortcut `link` to `exe --popup`.
pub fn create(link: &Path, exe: &Path) -> Result<(), String> {
    let err = |what: &str, e: windows::core::Error| format!("Could not {what}: {}", e.message());
    with_com(|| unsafe {
        let sl: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| err("create the shortcut", e))?;
        let exe_w = wide(&exe.to_string_lossy());
        sl.SetPath(PCWSTR(exe_w.as_ptr()))
            .map_err(|e| err("set the program", e))?;
        let args = wide(LAUNCHER_ARGS);
        sl.SetArguments(PCWSTR(args.as_ptr()))
            .map_err(|e| err("set the arguments", e))?;
        let desc = wide("Search your files with FindForge's quick search popup");
        let _ = sl.SetDescription(PCWSTR(desc.as_ptr()));
        let _ = sl.SetIconLocation(PCWSTR(exe_w.as_ptr()), 0);
        if let Some(dir) = exe.parent() {
            let d = wide(&dir.to_string_lossy());
            let _ = sl.SetWorkingDirectory(PCWSTR(d.as_ptr()));
        }
        let store: IPropertyStore = sl.cast().map_err(|e| err("set the app ID", e))?;
        let bstr = windows::core::PROPVARIANT::from(LAUNCHER_APP_ID);
        let mut value = windows::core::PROPVARIANT::default();
        PropVariantChangeType(&mut value, &bstr, PVCHF_DEFAULT, VT_LPWSTR)
            .map_err(|e| err("set the app ID", e))?;
        store
            .SetValue(&PKEY_AppUserModel_ID, &value)
            .map_err(|e| err("set the app ID", e))?;
        store.Commit().map_err(|e| err("set the app ID", e))?;
        let file: IPersistFile = sl.cast().map_err(|e| err("save the shortcut", e))?;
        let path = wide(&link.to_string_lossy());
        file.Save(PCWSTR(path.as_ptr()), true)
            .map_err(|e| err("save the shortcut", e))?;
        Ok(())
    })
}

/// What a shortcut points at: `(program, arguments, app ID)`.
pub fn read(link: &Path) -> Result<(String, String, String), String> {
    with_com(|| unsafe {
        let sl: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message())?;
        let file: IPersistFile = sl.cast().map_err(|e| e.message())?;
        let path = wide(&link.to_string_lossy());
        file.Load(PCWSTR(path.as_ptr()), STGM_READ)
            .map_err(|e| e.message())?;
        let mut target = [0u16; 1024];
        sl.GetPath(&mut target, std::ptr::null_mut(), 0)
            .map_err(|e| e.message())?;
        let mut args = [0u16; 1024];
        sl.GetArguments(&mut args).map_err(|e| e.message())?;
        let store: IPropertyStore = sl.cast().map_err(|e| e.message())?;
        let id = store
            .GetValue(&PKEY_AppUserModel_ID)
            .map(|v| v.to_string())
            .unwrap_or_default();
        Ok((
            crate::sys::from_wide(&target),
            crate::sys::from_wide(&args),
            id,
        ))
    })
}

/// Is this a launcher shortcut FindForge made (so it may be removed)?
pub fn is_ours(link: &Path) -> bool {
    read(link).is_ok_and(|(_, args, id)| args == LAUNCHER_ARGS && id == LAUNCHER_APP_ID)
}

/// Removes the shortcut if it is FindForge's own; a missing one is fine.
pub fn remove(link: &Path) -> Result<(), String> {
    if !link.exists() {
        return Ok(());
    }
    if !is_ours(link) {
        return Err(format!(
            "{} was not made by FindForge; it was left alone.",
            link.display()
        ));
    }
    std::fs::remove_file(link).map_err(|e| format!("Could not remove the shortcut: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A temporary folder on D: (or the temp folder when there is no D:).
    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
            if let Some(parent) = self.0.parent() {
                // Only goes when empty (no other test still uses it).
                let _ = std::fs::remove_dir(parent);
            }
        }
    }
    fn temp_dir(name: &str) -> TempDir {
        let base = if Path::new("D:\\").exists() {
            PathBuf::from("D:\\findforge-test-tmp")
        } else {
            std::env::temp_dir()
        };
        let dir = base.join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        TempDir(dir)
    }

    #[test]
    fn creates_reads_and_removes_a_launcher_shortcut() {
        let dir = temp_dir("shortcut");
        let link = dir.0.join(SHORTCUT_NAME);
        let exe = PathBuf::from(r"C:\Program Files\FindForge\FindForge.exe");
        create(&link, &exe).unwrap();
        let (target, args, id) = read(&link).unwrap();
        assert_eq!(target, exe.to_string_lossy());
        assert_eq!(args, LAUNCHER_ARGS);
        assert_eq!(id, LAUNCHER_APP_ID);
        assert!(is_ours(&link));
        remove(&link).unwrap();
        assert!(!link.exists());
        remove(&link).unwrap();
    }

    #[test]
    fn leaves_other_shortcuts_alone() {
        let dir = temp_dir("shortcut-other");
        let link = dir.0.join(SHORTCUT_NAME);
        std::fs::write(&link, b"not a shortcut").unwrap();
        assert!(!is_ours(&link));
        assert!(remove(&link).is_err());
        assert!(link.exists());
    }
}
