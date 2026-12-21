//! The per-user registry entries FindForge can add, and their removal.
//!
//! Everything is under `HKEY_CURRENT_USER`, below a prefix that is
//! `Software` for real and `Software\FindForgeTest` in the tests, so the
//! very same code is exercised without touching Explorer's or the startup
//! keys of the PC the tests run on.

use crate::sys::wide;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, WIN32_ERROR};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE,
    REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE,
};

/// The startup list, relative to the prefix.
pub const RUN_KEY: &str = r"Microsoft\Windows\CurrentVersion\Run";
pub const RUN_VALUE: &str = "FindForge";
/// The verb name used in Explorer's menus.
pub const MENU_VERB: &str = "FindForge.Search";
/// Where the "Search with FindForge" item is registered, relative to the
/// prefix: on folders, on the background of a folder window, on drives.
pub const MENU_KEYS: [&str; 3] = [
    r"Classes\Directory\shell\FindForge.Search",
    r"Classes\Directory\Background\shell\FindForge.Search",
    r"Classes\Drive\shell\FindForge.Search",
];
pub const MENU_TEXT: &str = "Search with FindForge";

/// A place in `HKEY_CURRENT_USER` to write under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hive {
    prefix: String,
}

fn not_found(e: WIN32_ERROR) -> bool {
    e == ERROR_FILE_NOT_FOUND || e == ERROR_PATH_NOT_FOUND
}

impl Hive {
    /// The real per-user hive (`HKCU\Software`).
    pub fn real() -> Hive {
        Hive {
            prefix: "Software".into(),
        }
    }

    /// A sandbox `HKCU\Software\FindForgeTest\<name>` for tests.
    pub fn test(name: &str) -> Hive {
        Hive {
            prefix: format!(r"Software\FindForgeTest\{name}"),
        }
    }

    /// The full key path below `HKEY_CURRENT_USER`.
    pub fn path(&self, rel: &str) -> String {
        if rel.is_empty() {
            self.prefix.clone()
        } else {
            format!(r"{}\{rel}", self.prefix)
        }
    }

    /// Writes a string value (`None` = the key's default value), creating
    /// the key as needed.
    pub fn set_string(&self, rel: &str, name: Option<&str>, data: &str) -> Result<(), String> {
        let key = wide(&self.path(rel));
        let name_w = name.map(wide);
        let data_w = wide(data);
        // SAFETY: valid strings and buffers; the key is closed.
        unsafe {
            let mut h = HKEY::default();
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                0,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut h,
                None,
            )
            .ok()
            .map_err(|e| format!("Could not open HKCU\\{}: {e}", self.path(rel)))?;
            let bytes = std::slice::from_raw_parts(data_w.as_ptr() as *const u8, data_w.len() * 2);
            let r = RegSetValueExW(
                h,
                name_w
                    .as_ref()
                    .map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr())),
                0,
                REG_SZ,
                Some(bytes),
            );
            let _ = RegCloseKey(h);
            r.ok()
                .map_err(|e| format!("Could not write to HKCU\\{}: {e}", self.path(rel)))
        }
    }

    /// Reads a string value, if the key and value exist.
    pub fn get_string(&self, rel: &str, name: Option<&str>) -> Option<String> {
        let key = wide(&self.path(rel));
        let name_w = name.map(wide);
        // SAFETY: valid strings; the buffer is sized by the first query.
        unsafe {
            let mut h = HKEY::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                0,
                KEY_QUERY_VALUE,
                &mut h,
            )
            .is_err()
            {
                return None;
            }
            let name_p = name_w
                .as_ref()
                .map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
            let mut kind = REG_VALUE_TYPE::default();
            let mut len = 0u32;
            let mut out = None;
            if RegQueryValueExW(h, name_p, None, Some(&mut kind), None, Some(&mut len)).is_ok()
                && kind == REG_SZ
            {
                let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
                let mut bytes = (buf.len() * 2) as u32;
                if RegQueryValueExW(
                    h,
                    name_p,
                    None,
                    None,
                    Some(buf.as_mut_ptr() as *mut u8),
                    Some(&mut bytes),
                )
                .is_ok()
                {
                    out = Some(crate::sys::from_wide(&buf));
                }
            }
            let _ = RegCloseKey(h);
            out
        }
    }

    /// Does the key exist?
    pub fn key_exists(&self, rel: &str) -> bool {
        let key = wide(&self.path(rel));
        // SAFETY: valid string; the key is closed.
        unsafe {
            let mut h = HKEY::default();
            let ok = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                0,
                KEY_QUERY_VALUE,
                &mut h,
            )
            .is_ok();
            if ok {
                let _ = RegCloseKey(h);
            }
            ok
        }
    }

    /// Removes one value; a missing key or value is fine.
    pub fn delete_value(&self, rel: &str, name: &str) -> Result<(), String> {
        let key = wide(&self.path(rel));
        let name_w = wide(name);
        // SAFETY: valid strings; the key is closed.
        unsafe {
            let mut h = HKEY::default();
            let r = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                0,
                KEY_SET_VALUE,
                &mut h,
            );
            if not_found(r) {
                return Ok(());
            }
            r.ok()
                .map_err(|e| format!("Could not open HKCU\\{}: {e}", self.path(rel)))?;
            let r = RegDeleteValueW(h, PCWSTR(name_w.as_ptr()));
            let _ = RegCloseKey(h);
            if r.is_ok() || not_found(r) {
                Ok(())
            } else {
                Err(format!(
                    "Could not remove {name} from HKCU\\{}: {}",
                    self.path(rel),
                    r.0
                ))
            }
        }
    }

    /// Removes a key with everything below it; a missing key is fine.
    pub fn delete_tree(&self, rel: &str) -> Result<(), String> {
        let full = self.path(rel);
        // Never delete a whole hive or prefix by accident.
        if rel.trim_matches('\\').is_empty() && !full.starts_with(r"Software\FindForgeTest") {
            return Err("Refusing to delete the registry prefix itself.".into());
        }
        let key = wide(&full);
        // SAFETY: valid string.
        let r = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr())) };
        if r.is_ok() || not_found(r) {
            // RegDeleteTree empties the key; remove the key itself too.
            let r2 = unsafe {
                windows::Win32::System::Registry::RegDeleteKeyW(
                    HKEY_CURRENT_USER,
                    PCWSTR(key.as_ptr()),
                )
            };
            if r2.is_ok() || not_found(r2) {
                return Ok(());
            }
            return Err(format!("Could not remove HKCU\\{full}: {}", r2.0));
        }
        Err(format!("Could not remove HKCU\\{full}: {}", r.0))
    }
}

// --------------------------------------------------------------------------------------
// Start with Windows
// --------------------------------------------------------------------------------------

/// The command stored in the Run key.
pub fn run_command(exe: &str) -> String {
    format!("\"{exe}\" --tray")
}

pub fn autostart_enabled(hive: &Hive) -> bool {
    hive.get_string(RUN_KEY, Some(RUN_VALUE)).is_some()
}

/// Adds or removes the per-user "start with Windows" entry.
pub fn set_autostart(hive: &Hive, exe: &str, on: bool) -> Result<(), String> {
    if on {
        hive.set_string(RUN_KEY, Some(RUN_VALUE), &run_command(exe))
            .map_err(|e| format!("Could not add the startup entry. {e}"))
    } else {
        hive.delete_value(RUN_KEY, RUN_VALUE)
            .map_err(|e| format!("Could not remove the startup entry. {e}"))
    }
}

// --------------------------------------------------------------------------------------
// "Search with FindForge" in Explorer's menus
// --------------------------------------------------------------------------------------

/// The command Explorer runs: `%V` is the folder (also for the background
/// of a folder window and for drives).
pub fn menu_command(exe: &str) -> String {
    format!("\"{exe}\" --popup --in \"%V\"")
}

/// Is the menu item registered (all three places)?
pub fn explorer_menu_enabled(hive: &Hive) -> bool {
    MENU_KEYS.iter().all(|k| hive.key_exists(k))
}

/// Is any part of the menu item registered?
pub fn explorer_menu_present(hive: &Hive) -> bool {
    MENU_KEYS.iter().any(|k| hive.key_exists(k))
}

/// Adds or removes "Search with FindForge" on folders, folder backgrounds
/// and drives. A failed add removes what was written.
pub fn set_explorer_menu(hive: &Hive, exe: &str, on: bool) -> Result<(), String> {
    if !on {
        let mut first_err = None;
        for k in MENU_KEYS {
            if let Err(e) = hive.delete_tree(k) {
                first_err.get_or_insert(e);
            }
        }
        return first_err.map_or(Ok(()), Err);
    }
    let write = || -> Result<(), String> {
        for k in MENU_KEYS {
            hive.set_string(k, None, MENU_TEXT)?;
            hive.set_string(k, Some("Icon"), &format!("\"{exe}\",0"))?;
            hive.set_string(&format!(r"{k}\command"), None, &menu_command(exe))?;
        }
        Ok(())
    };
    write().inspect_err(|_| {
        for k in MENU_KEYS {
            let _ = hive.delete_tree(k);
        }
    })
}

/// What FindForge has registered, for the settings page and "Remove all".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Registered {
    pub autostart: bool,
    pub explorer_menu: bool,
}

pub fn registered(hive: &Hive) -> Registered {
    Registered {
        autostart: autostart_enabled(hive),
        explorer_menu: explorer_menu_present(hive),
    }
}

/// Removes every registry entry FindForge may have made. Goes on after an
/// error and reports the first one.
pub fn remove_all(hive: &Hive) -> Result<(), String> {
    let a = set_autostart(hive, "", false);
    let b = set_explorer_menu(hive, "", false);
    a.and(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Removes the sandbox key when the test ends, even if it fails.
    struct Sandbox(Hive);
    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = self.0.delete_tree("");
            // And the shared parent, once empty.
            let parent = Hive {
                prefix: r"Software\FindForgeTest".into(),
            };
            let key = wide(&parent.prefix);
            // Only succeeds when no other test is still using it.
            unsafe {
                let _ = windows::Win32::System::Registry::RegDeleteKeyW(
                    HKEY_CURRENT_USER,
                    PCWSTR(key.as_ptr()),
                );
            }
        }
    }

    const EXE: &str = r"D:\Programs\FindForge\FindForge.exe";

    #[test]
    fn real_paths_are_per_user_and_what_the_uninstaller_removes() {
        let h = Hive::real();
        assert_eq!(
            h.path(RUN_KEY),
            r"Software\Microsoft\Windows\CurrentVersion\Run"
        );
        assert_eq!(
            h.path(MENU_KEYS[1]),
            r"Software\Classes\Directory\Background\shell\FindForge.Search"
        );
        // The installer script lists the same keys for removal.
        let iss = include_str!("../../installer/FindForge.iss");
        for k in MENU_KEYS {
            assert!(iss.contains(&h.path(k)), "installer misses {k}");
        }
        assert!(iss.contains("--remove-integration"));
        assert!(Hive::test("x")
            .path("")
            .starts_with(r"Software\FindForgeTest\"));
    }

    #[test]
    fn commands_are_quoted() {
        assert_eq!(run_command(EXE), format!("\"{EXE}\" --tray"));
        assert_eq!(menu_command(EXE), format!("\"{EXE}\" --popup --in \"%V\""));
    }

    #[test]
    fn values_round_trip_in_the_sandbox() {
        let sb = Sandbox(Hive::test("values"));
        let h = &sb.0;
        assert_eq!(h.get_string(r"A\B", Some("v")), None);
        h.set_string(r"A\B", Some("v"), "héllo ✓").unwrap();
        h.set_string(r"A\B", None, "default").unwrap();
        assert_eq!(h.get_string(r"A\B", Some("v")).as_deref(), Some("héllo ✓"));
        assert_eq!(h.get_string(r"A\B", None).as_deref(), Some("default"));
        assert!(h.key_exists(r"A\B"));
        h.delete_value(r"A\B", "v").unwrap();
        h.delete_value(r"A\B", "v").unwrap();
        h.delete_value(r"Missing\Key", "v").unwrap();
        assert_eq!(h.get_string(r"A\B", Some("v")), None);
        h.delete_tree("A").unwrap();
        h.delete_tree("A").unwrap();
        assert!(!h.key_exists("A"));
        assert!(
            Hive::real().delete_tree("").is_err(),
            "never the real prefix"
        );
    }

    #[test]
    fn startup_entry_in_the_sandbox() {
        let sb = Sandbox(Hive::test("run"));
        let h = &sb.0;
        assert!(!autostart_enabled(h));
        set_autostart(h, EXE, true).unwrap();
        assert!(autostart_enabled(h));
        assert_eq!(
            h.get_string(RUN_KEY, Some(RUN_VALUE)).as_deref(),
            Some(run_command(EXE).as_str())
        );
        // Another program's entry in the same key is left alone.
        h.set_string(RUN_KEY, Some("SomethingElse"), "x.exe")
            .unwrap();
        set_autostart(h, EXE, false).unwrap();
        assert!(!autostart_enabled(h));
        assert_eq!(
            h.get_string(RUN_KEY, Some("SomethingElse")).as_deref(),
            Some("x.exe")
        );
        set_autostart(h, EXE, false).unwrap();
    }

    #[test]
    fn explorer_menu_in_the_sandbox() {
        let sb = Sandbox(Hive::test("menu"));
        let h = &sb.0;
        assert!(!explorer_menu_present(h));
        // A sibling verb of another program under the same shell key.
        h.set_string(r"Classes\Directory\shell\Other.Verb", None, "Other")
            .unwrap();
        set_explorer_menu(h, EXE, true).unwrap();
        assert!(explorer_menu_enabled(h));
        for k in MENU_KEYS {
            assert_eq!(h.get_string(k, None).as_deref(), Some(MENU_TEXT));
            assert_eq!(
                h.get_string(&format!(r"{k}\command"), None).as_deref(),
                Some(menu_command(EXE).as_str())
            );
            assert_eq!(
                h.get_string(k, Some("Icon")).as_deref(),
                Some(format!("\"{EXE}\",0").as_str())
            );
        }
        assert_eq!(
            registered(h),
            Registered {
                autostart: false,
                explorer_menu: true
            }
        );
        set_autostart(h, EXE, true).unwrap();
        remove_all(h).unwrap();
        assert_eq!(registered(h), Registered::default());
        for k in MENU_KEYS {
            assert!(!h.key_exists(k), "{k} left behind");
        }
        assert!(
            h.key_exists(r"Classes\Directory\shell\Other.Verb"),
            "others untouched"
        );
        // Removing twice is fine.
        remove_all(h).unwrap();
    }
}
