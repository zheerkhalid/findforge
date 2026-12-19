//! Reading and writing `System.Rating` through the Windows property system,
//! and finding out which file types can carry it.
//!
//! Everything here may block on the disk: call it from worker threads, never
//! from the window thread.

use crate::sys::{from_wide, wide};
use windows::core::{Interface, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION,
};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_READONLY, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Registry::{
    RegCloseKey, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CLASSES_ROOT, HKEY_LOCAL_MACHINE,
    KEY_READ, RRF_RT_REG_SZ,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
};
use windows::Win32::UI::Shell::PropertiesSystem::{
    IPropertyStore, IPropertyStoreCapabilities, SHGetPropertyStoreFromParsingName,
    GETPROPERTYSTOREFLAGS, GPS_DEFAULT, GPS_READWRITE, PROPERTYKEY,
};

/// `System.Rating`: {64440492-4C8B-11D1-8B70-080036B11A03}, 9 (a UInt32, 0–99).
const PKEY_RATING: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows::core::GUID::from_u128(0x64440492_4c8b_11d1_8b70_080036b11a03),
    pid: 9,
};

/// Makes the calling thread a member of the multithreaded COM apartment
/// (once per thread). Property handlers are free-threaded, so worker threads
/// can use them from there.
pub fn ensure_com() {
    thread_local! {
        static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    DONE.with(|d| {
        if !d.get() {
            // SAFETY: initialising COM on this thread; a thread that is
            // already in another apartment just keeps it (RPC_E_CHANGED_MODE).
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            d.set(true);
        }
    });
}

/// Lowers the CPU and I/O priority of the calling thread (background work).
pub fn background_priority() {
    // SAFETY: changes only the priority of the current thread.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
}

/// Reads the raw rating (0–99; 0 = none) of a file.
pub fn read(path: &str) -> Result<u32, String> {
    read_with(path, READ_FLAGS)
}

/// The flags reads use.
pub const READ_FLAGS: GETPROPERTYSTOREFLAGS = GPS_DEFAULT;

/// [`read`] with other property store flags (for measurements).
pub fn read_with(path: &str, flags: GETPROPERTYSTOREFLAGS) -> Result<u32, String> {
    ensure_com();
    let w = wide(path);
    // SAFETY: `w` is NUL-terminated and outlives the call; the store and the
    // value are released when dropped.
    unsafe {
        let store: IPropertyStore =
            SHGetPropertyStoreFromParsingName(PCWSTR(w.as_ptr()), None, flags)
                .map_err(|e| e.message())?;
        let value: PROPVARIANT = store.GetValue(&PKEY_RATING).map_err(|e| e.message())?;
        if value.is_empty() {
            return Ok(0);
        }
        Ok(u32::try_from(&value).unwrap_or(0).min(99))
    }
}

/// Why a rating could not be written.
fn describe_write_error(e: &windows::core::Error) -> String {
    let code = e.code();
    if code == ERROR_SHARING_VIOLATION.to_hresult() || code == ERROR_LOCK_VIOLATION.to_hresult() {
        "it is open in another program".into()
    } else if code == ERROR_ACCESS_DENIED.to_hresult() {
        "access is denied (read-only or protected)".into()
    } else {
        let m = e.message();
        let m = m.trim().trim_end_matches('.');
        if m.is_empty() {
            format!("error 0x{:08X}", code.0 as u32)
        } else {
            m.to_string()
        }
    }
}

/// Writes the raw rating (0 removes it) to a file and commits it.
pub fn write(path: &str, value: u32) -> Result<(), String> {
    ensure_com();
    let w = wide(path);
    // SAFETY: as in `read`.
    unsafe {
        let attrs = GetFileAttributesW(PCWSTR(w.as_ptr()));
        if attrs == INVALID_FILE_ATTRIBUTES {
            return Err("the file no longer exists".into());
        }
        if attrs & FILE_ATTRIBUTE_READONLY.0 != 0 {
            return Err("the file is read-only".into());
        }
        let store: IPropertyStore =
            match SHGetPropertyStoreFromParsingName(PCWSTR(w.as_ptr()), None, GPS_READWRITE) {
                Ok(s) => s,
                Err(e) => {
                    // No writable handler for this type at all.
                    if e.code().0 as u32 == 0x8004_0154 || e.code().0 as u32 == 0x8000_4002 {
                        return Err("this type of file cannot store a rating".into());
                    }
                    return Err(describe_write_error(&e));
                }
            };
        if let Ok(caps) = store.cast::<IPropertyStoreCapabilities>() {
            // S_OK: writable; S_FALSE (which the binding reports as success)
            // or an error: not. Call through the vtable to see the HRESULT.
            let hr = (Interface::vtable(&caps).IsPropertyWritable)(
                Interface::as_raw(&caps),
                &PKEY_RATING,
            );
            if hr.0 != 0 {
                return Err("this type of file cannot store a rating".into());
            }
        }
        let pv = if value == 0 {
            PROPVARIANT::new()
        } else {
            PROPVARIANT::from(value.min(99))
        };
        store
            .SetValue(&PKEY_RATING, &pv)
            .map_err(|e| match e.code().0 as u32 {
                // INPLACE_E_NOTSUPPORTED / STG_E_ACCESSDENIED-ish "not supported" codes.
                0x8003_0005 => "access is denied".to_string(),
                0x8004_0154 | 0x8000_4001 | 0x8007_0032 => {
                    "this type of file cannot store a rating".to_string()
                }
                _ => describe_write_error(&e),
            })?;
        store.Commit().map_err(|e| describe_write_error(&e))?;
    }
    Ok(())
}

fn reg_string(root: HKEY, key: &str, value: Option<&str>) -> Option<String> {
    let k = wide(key);
    let v = value.map(wide);
    let mut buf = vec![0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: buffers outlive the call; `len` holds the buffer size in bytes.
    let ok = unsafe {
        RegGetValueW(
            root,
            PCWSTR(k.as_ptr()),
            v.as_ref()
                .map(|v| PCWSTR(v.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut len),
        )
    };
    ok.is_ok().then(|| from_wide(&buf))
}

fn key_exists(root: HKEY, key: &str) -> bool {
    let k = wide(key);
    let mut h = HKEY::default();
    // SAFETY: opens and closes a registry key for reading.
    unsafe {
        if RegOpenKeyExW(root, PCWSTR(k.as_ptr()), 0, KEY_READ, &mut h).is_ok() {
            let _ = RegCloseKey(h);
            true
        } else {
            false
        }
    }
}

/// Is a property handler registered for this extension (lower case, no dot)?
pub fn has_property_handler(ext: &str) -> bool {
    key_exists(
        HKEY_LOCAL_MACHINE,
        &format!(
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\PropertySystem\\PropertyHandlers\\.{ext}"
        ),
    )
}

/// Does the type's registration list `System.Rating` among the properties
/// Explorer shows for it (third-party handlers that declare ratings)?
pub fn type_lists_rating(ext: &str) -> bool {
    let mut keys = vec![format!("SystemFileAssociations\\.{ext}")];
    if let Some(progid) = reg_string(HKEY_CLASSES_ROOT, &format!(".{ext}"), None) {
        if !progid.is_empty() {
            keys.push(progid);
        }
    }
    if let Some(kind) = reg_string(HKEY_CLASSES_ROOT, &format!(".{ext}"), Some("PerceivedType")) {
        if !kind.is_empty() {
            keys.push(format!("SystemFileAssociations\\{kind}"));
        }
    }
    keys.iter().any(|k| {
        ["FullDetails", "PreviewDetails", "InfoTip"]
            .iter()
            .any(|v| {
                reg_string(HKEY_CLASSES_ROOT, k, Some(v))
                    .is_some_and(|s| s.to_ascii_lowercase().contains("system.rating"))
            })
    })
}
