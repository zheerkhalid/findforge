//! Windows integration, all of it optional and off until the user turns it
//! on: the quick search popup and its hotkey, the taskbar launcher, the
//! "Search with FindForge" item in Explorer's menus, taking over typing in
//! Windows search, and starting with Windows.
//!
//! Everything FindForge adds is per user (`HKEY_CURRENT_USER` and the
//! user's Start menu), can be listed ([`Status`]) and removed in one go
//! ([`remove_all`]); the uninstaller removes the same things.
pub mod explorer;
pub mod hotkeys;
pub mod intercept;
pub mod launcher;
pub mod placement;
pub mod popup_win;
pub mod registry;
pub mod shortcut;

/// What FindForge has added to Windows right now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub autostart: bool,
    pub explorer_menu: bool,
    pub launcher_shortcut: bool,
}

impl Status {
    pub fn any(&self) -> bool {
        self.autostart || self.explorer_menu || self.launcher_shortcut
    }
}

/// Reads what is registered (real keys; read only).
pub fn status() -> Status {
    let hive = registry::Hive::real();
    let r = registry::registered(&hive);
    Status {
        autostart: r.autostart,
        explorer_menu: r.explorer_menu,
        launcher_shortcut: shortcut::start_menu_shortcut().is_some_and(|p| p.exists()),
    }
}

/// The path of this program, for the entries that start it.
pub fn exe_path() -> Option<String> {
    std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

/// Removes everything FindForge may have added to Windows (startup entry,
/// Explorer menu item, launcher shortcut). Goes on after an error and
/// returns all of them.
pub fn remove_all() -> Vec<String> {
    let mut errors = Vec::new();
    if let Err(e) = registry::remove_all(&registry::Hive::real()) {
        errors.push(e);
    }
    if let Some(link) = shortcut::start_menu_shortcut() {
        if let Err(e) = shortcut::remove(&link) {
            errors.push(e);
        }
    }
    errors
}
