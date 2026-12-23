//! User settings, stored as JSON in `%LOCALAPPDATA%\FindForge\settings.json`.

use crate::query::FilterDef;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    Dark,
    Light,
    System,
}

/// How the results are shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ViewMode {
    /// The table with columns (the default).
    #[default]
    Details,
    /// Small icons with names, filling column after column.
    List,
    /// A thumbnail with name, type, size, date and rating beside it.
    Tiles,
    /// One wide row per item with a thumbnail and all its facts.
    Content,
    SmallIcons,
    MediumIcons,
    LargeIcons,
    ExtraLargeIcons,
}

impl ViewMode {
    /// In the order of the menus; `Ctrl+Shift+1…8` follow Explorer's order
    /// (see [`ViewMode::from_shortcut`]).
    pub const ALL: [ViewMode; 8] = [
        ViewMode::ExtraLargeIcons,
        ViewMode::LargeIcons,
        ViewMode::MediumIcons,
        ViewMode::SmallIcons,
        ViewMode::List,
        ViewMode::Details,
        ViewMode::Tiles,
        ViewMode::Content,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ViewMode::Details => "Details",
            ViewMode::List => "List",
            ViewMode::Tiles => "Tiles",
            ViewMode::Content => "Content",
            ViewMode::SmallIcons => "Small icons",
            ViewMode::MediumIcons => "Medium icons",
            ViewMode::LargeIcons => "Large icons",
            ViewMode::ExtraLargeIcons => "Extra large icons",
        }
    }

    /// `Ctrl+Shift+n` (1 to 8), as in File Explorer.
    pub fn from_shortcut(n: u8) -> Option<ViewMode> {
        ViewMode::ALL.get((n as usize).checked_sub(1)?).copied()
    }

    pub fn shortcut(self) -> u8 {
        ViewMode::ALL.iter().position(|m| *m == self).unwrap_or(5) as u8 + 1
    }

    /// Icon grids whose size Ctrl+wheel changes continuously.
    pub fn is_icon_grid(self) -> bool {
        matches!(
            self,
            ViewMode::MediumIcons | ViewMode::LargeIcons | ViewMode::ExtraLargeIcons
        )
    }

    /// The icon size a mode starts with, in points.
    pub fn default_icon_size(self) -> f32 {
        match self {
            ViewMode::ExtraLargeIcons => 256.0,
            ViewMode::LargeIcons => 96.0,
            ViewMode::MediumIcons => 48.0,
            ViewMode::Tiles => 48.0,
            ViewMode::Content => 48.0,
            _ => 16.0,
        }
    }

    /// The icon-grid mode a continuous size belongs to.
    pub fn for_icon_size(size: f32) -> ViewMode {
        if size >= 176.0 {
            ViewMode::ExtraLargeIcons
        } else if size >= 72.0 {
            ViewMode::LargeIcons
        } else {
            ViewMode::MediumIcons
        }
    }
}

/// Smallest and largest icon size of the icon grids (Ctrl+wheel).
pub const ICON_SIZE_MIN: f32 = 32.0;
pub const ICON_SIZE_MAX: f32 = 256.0;

/// One further sort level ("then by size").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SortLevelSetting {
    /// Column id, as `sort_key`.
    pub key: String,
    pub ascending: bool,
}

/// A saved search.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub name: String,
    pub query: String,
    /// Name of the filter that was active, if any.
    #[serde(default)]
    pub filter: Option<String>,
}

/// A column of the results table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColumnSetting {
    /// `name`, `path`, `size`, `modified`, `created`, `type`, `rating`.
    pub id: String,
    pub visible: bool,
    pub width: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,

    // ---- Search options -------------------------------------------------------------
    pub match_case: bool,
    pub whole_word: bool,
    pub match_path: bool,
    pub regex: bool,
    /// When false (the default) `resume` also finds `résumé`.
    pub match_diacritics: bool,

    // ---- What is indexed ------------------------------------------------------------
    /// Index every fixed drive automatically.
    pub index_fixed_drives: bool,
    /// Also index removable drives (USB sticks, card readers).
    pub index_removable: bool,
    /// Drives left out even though the options above would include them (`D:`).
    pub skip_volumes: Vec<String>,
    /// Extra folders to index (network shares, folders on skipped drives).
    pub folders: Vec<String>,
    /// Show hidden / system files and folders in results.
    pub include_hidden: bool,
    pub include_system: bool,
    /// Folders left out of the index (full paths).
    pub exclude_folders: Vec<String>,
    /// File or folder names left out of the index (wildcards allowed).
    pub exclude_names: Vec<String>,
    /// Minutes between rescans of volumes that cannot be watched live.
    pub rescan_minutes: u32,

    // ---- Results --------------------------------------------------------------------
    pub columns: Vec<ColumnSetting>,
    /// Column id the results are sorted by.
    pub sort_key: String,
    pub sort_ascending: bool,
    /// Further sort levels after `sort_key`, in order.
    pub sort_then: Vec<SortLevelSetting>,
    pub preview: bool,
    #[serde(deserialize_with = "lenient")]
    pub view_mode: ViewMode,
    /// Icon size of the icon grids, in points (Ctrl+wheel changes it).
    pub icon_size: f32,
    /// Thumbnails from Windows (as in File Explorer) in the icon views and
    /// the preview pane.
    pub show_thumbnails: bool,
    /// The size limit of the filter bar, when "Remember this filter" is on
    /// (applied at every start and shown as a chip).
    #[serde(deserialize_with = "lenient")]
    pub size_limit: Option<crate::size_limit::SizeLimit>,
    pub confirm_delete: bool,

    // ---- Ratings ----------------------------------------------------------------------
    /// Folders whose ratings are read ahead of time and kept, so rating
    /// searches there are instant.
    pub rating_folders: Vec<String>,
    /// The reading of those ratings is paused.
    pub rating_keep_paused: bool,

    // ---- History, bookmarks, filters ---------------------------------------------------
    pub keep_history: bool,
    pub history: Vec<String>,
    pub bookmarks: Vec<Bookmark>,
    pub user_filters: Vec<FilterDef>,

    // ---- Desktop integration -----------------------------------------------------------
    /// Global hotkey that brings the window to the front, e.g. `Ctrl+Alt+F`.
    pub hotkey: String,
    pub hotkey_enabled: bool,
    pub tray_icon: bool,
    /// Closing the window keeps FindForge running in the tray.
    pub close_to_tray: bool,
    /// Ask for administrator rights at every start (fast MFT indexing).
    pub always_admin: bool,

    // ---- Quick search popup and Windows integration (all off by default) -----------------
    /// The quick search popup opens with `quick_hotkey`.
    pub quick_enabled: bool,
    /// Hotkey of the quick search popup, e.g. `Ctrl+Alt+Space`.
    pub quick_hotkey: String,
    /// Size of the popup in points, as the user left it.
    pub quick_size: Option<[f32; 2]>,
    /// With File Explorer in front, the popup searches the folder it shows.
    pub quick_explorer_scope: bool,
    /// Typing in Windows search (Win+S, or Start then typing) opens the
    /// popup instead (experimental).
    pub quick_replace_search: bool,
    /// The one-time offer of the Windows integration was answered.
    pub integration_offer_done: bool,

    // ---- Window ---------------------------------------------------------------------------
    /// Size of the window when it was last closed (in points), so it opens
    /// the same way next time.
    pub window_size: Option<[f32; 2]>,
    pub window_maximized: bool,
    /// The navigation sidebar is pinned open (true) or folded to a thin
    /// icon strip that slides out on demand (false). Ctrl+Shift+B.
    pub sidebar_pinned: bool,
}

/// The smallest and the default window size, in points.
pub const MIN_WINDOW: [f32; 2] = [900.0, 560.0];
pub const DEFAULT_WINDOW: [f32; 2] = [1280.0, 800.0];

pub fn default_columns() -> Vec<ColumnSetting> {
    [
        ("name", true, 340.0),
        ("path", true, 380.0),
        ("size", true, 90.0),
        ("modified", true, 140.0),
        ("created", false, 140.0),
        ("type", true, 110.0),
        ("rating", false, 112.0),
    ]
    .into_iter()
    .map(|(id, visible, width)| ColumnSetting {
        id: id.to_string(),
        visible,
        width,
    })
    .collect()
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: ThemeChoice::Dark,
            match_case: false,
            whole_word: false,
            match_path: false,
            regex: false,
            match_diacritics: false,
            index_fixed_drives: true,
            index_removable: false,
            skip_volumes: Vec::new(),
            folders: Vec::new(),
            include_hidden: true,
            include_system: false,
            exclude_folders: Vec::new(),
            exclude_names: Vec::new(),
            rescan_minutes: 30,
            columns: default_columns(),
            sort_key: "name".into(),
            sort_ascending: true,
            sort_then: Vec::new(),
            preview: false,
            view_mode: ViewMode::Details,
            icon_size: 96.0,
            show_thumbnails: true,
            size_limit: None,
            confirm_delete: true,
            rating_folders: Vec::new(),
            rating_keep_paused: false,
            keep_history: true,
            history: Vec::new(),
            bookmarks: Vec::new(),
            user_filters: Vec::new(),
            hotkey: "Ctrl+Alt+F".into(),
            hotkey_enabled: false,
            tray_icon: false,
            close_to_tray: false,
            always_admin: false,
            quick_enabled: false,
            quick_hotkey: crate::integration::hotkeys::DEFAULT_QUICK_HOTKEY.into(),
            quick_size: None,
            quick_explorer_scope: false,
            quick_replace_search: false,
            integration_offer_done: false,
            window_size: None,
            window_maximized: false,
            sidebar_pinned: true,
        }
    }
}

pub const HISTORY_LIMIT: usize = 50;

/// Reads a value, or its default when it is not understood (a newer or
/// hand-edited file), without losing the other settings.
fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

const FILE: &str = "settings.json";
/// Where a damaged settings file is kept.
pub const DAMAGED_FILE: &str = "settings.damaged.json";

/// How loading the settings went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loaded {
    Fine,
    /// The file made no sense, at least in part.
    Damaged,
    /// The file is there but could not be opened.
    Unreadable,
}

/// The settings of a file that does not load as a whole: every value that is
/// understood, list items one by one, and defaults for the rest.
fn salvage(text: &str) -> Settings {
    use serde_json::Value;
    let Ok(Value::Object(found)) = serde_json::from_str::<Value>(text) else {
        return Settings::default();
    };
    let Ok(Value::Object(mut good)) = serde_json::to_value(Settings::default()) else {
        return Settings::default();
    };
    let understood = |all: &serde_json::Map<String, Value>| {
        serde_json::from_value::<Settings>(Value::Object(all.clone())).is_ok()
    };
    for (key, value) in found {
        let Some(default) = good.insert(key.clone(), value.clone()) else {
            good.remove(&key); // Not a setting (any more).
            continue;
        };
        if understood(&good) {
            continue;
        }
        good.insert(key.clone(), default);
        if let Value::Array(items) = value {
            let kept: Vec<Value> = items
                .into_iter()
                .filter(|item| {
                    let mut one = good.clone();
                    one.insert(key.clone(), Value::Array(vec![item.clone()]));
                    understood(&one)
                })
                .collect();
            good.insert(key, Value::Array(kept));
        }
    }
    serde_json::from_value(Value::Object(good)).unwrap_or_default()
}

fn defaults_has(id: &str) -> bool {
    default_columns().iter().any(|c| c.id == id)
}

impl Settings {
    pub fn load(dir: &Path) -> Settings {
        Settings::load_checked(dir).0
    }

    /// Loads the settings and says what was wrong with the file. Of a
    /// damaged file, every setting that still makes sense is kept.
    pub fn load_checked(dir: &Path) -> (Settings, Loaded) {
        let mut tries = 0;
        let bytes = loop {
            match std::fs::read(dir.join(FILE)) {
                Ok(b) => break b,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return (Settings::default(), Loaded::Fine)
                }
                // Another program (a backup, a virus scanner) has it open.
                Err(_) if tries < 10 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(_) => return (Settings::default(), Loaded::Unreadable),
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        // Tolerate a byte order mark (some editors add one).
        let text = text.trim_start_matches('\u{feff}');
        let (mut s, loaded) = match serde_json::from_str(text) {
            Ok(s) => (s, Loaded::Fine),
            Err(_) => (salvage(text), Loaded::Damaged),
        };
        s.repair();
        (s, loaded)
    }

    /// Puts a copy of a damaged settings file aside, before it is
    /// overwritten.
    pub fn keep_damaged(dir: &Path) {
        let _ = std::fs::copy(dir.join(FILE), dir.join(DAMAGED_FILE));
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        // Written beside it and then put in place, so that a crash or a full
        // disk never leaves half a file.
        let part = dir.join("settings.json.part");
        let write = || -> std::io::Result<()> {
            use std::io::Write;
            let mut f = std::fs::File::create(&part)?;
            f.write_all(json.as_bytes())?;
            f.sync_all()?;
            drop(f);
            std::fs::rename(&part, dir.join(FILE))
        };
        write().map_err(|e| {
            let _ = std::fs::remove_file(&part);
            format!("Could not save settings: {e}")
        })
    }

    /// Makes loaded settings usable: every known column present exactly once.
    pub fn repair(&mut self) {
        let defaults = default_columns();
        self.columns
            .retain(|c| defaults.iter().any(|d| d.id == c.id));
        let mut seen: Vec<String> = Vec::new();
        self.columns.retain(|c| {
            let fresh = !seen.contains(&c.id);
            seen.push(c.id.clone());
            fresh
        });
        for d in defaults {
            if !self.columns.iter().any(|c| c.id == d.id) {
                self.columns.push(d);
            }
        }
        for c in &mut self.columns {
            c.width = c.width.clamp(50.0, 1200.0);
            if c.id == "name" {
                c.visible = true;
            }
        }
        self.rescan_minutes = self.rescan_minutes.clamp(1, 24 * 60);
        self.quick_size = self
            .quick_size
            .map(crate::integration::placement::clamp_popup_size);
        self.icon_size = if self.icon_size.is_finite() {
            self.icon_size.clamp(ICON_SIZE_MIN, ICON_SIZE_MAX)
        } else {
            96.0
        };
        // Sort levels: known columns, none twice (nor the main one), at most
        // four after the main level.
        let known = |k: &str| defaults_has(k);
        let mut seen = vec![self.sort_key.clone()];
        self.sort_then.retain(|l| {
            let fresh = known(&l.key) && !seen.contains(&l.key);
            seen.push(l.key.clone());
            fresh
        });
        self.sort_then
            .truncate(crate::query::MAX_SORT_LEVELS.saturating_sub(1));
        // A size that makes no sense (hand-edited file, odd display) is forgotten.
        self.window_size = self
            .window_size
            .filter(|s| s.iter().all(|v| v.is_finite()))
            .map(|[w, h]| {
                [
                    w.clamp(MIN_WINDOW[0], 10_000.0),
                    h.clamp(MIN_WINDOW[1], 10_000.0),
                ]
            });
        self.history.truncate(HISTORY_LIMIT);
    }

    /// Remembers a search (most recent first, no duplicates).
    pub fn push_history(&mut self, query: &str) {
        let q = query.trim();
        if q.is_empty() || !self.keep_history {
            return;
        }
        self.history.retain(|h| h != q);
        self.history.insert(0, q.to_string());
        self.history.truncate(HISTORY_LIMIT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_modes() {
        assert_eq!(ViewMode::from_shortcut(1), Some(ViewMode::ExtraLargeIcons));
        assert_eq!(ViewMode::from_shortcut(6), Some(ViewMode::Details));
        assert_eq!(ViewMode::from_shortcut(8), Some(ViewMode::Content));
        assert_eq!(ViewMode::from_shortcut(0), None);
        assert_eq!(ViewMode::from_shortcut(9), None);
        for m in ViewMode::ALL {
            assert_eq!(ViewMode::from_shortcut(m.shortcut()), Some(m));
        }
        assert_eq!(ViewMode::for_icon_size(40.0), ViewMode::MediumIcons);
        assert_eq!(ViewMode::for_icon_size(96.0), ViewMode::LargeIcons);
        assert_eq!(ViewMode::for_icon_size(256.0), ViewMode::ExtraLargeIcons);
        assert!(ViewMode::LargeIcons.is_icon_grid() && !ViewMode::Tiles.is_icon_grid());
        let json = serde_json::to_string(&ViewMode::ExtraLargeIcons).unwrap();
        assert_eq!(
            serde_json::from_str::<ViewMode>(&json).unwrap(),
            ViewMode::ExtraLargeIcons
        );
    }

    #[test]
    fn round_trip_and_tolerant_loading() {
        let dir =
            std::env::temp_dir().join(format!("findforge-settings-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(Settings::load(&dir), Settings::default());
        let mut s = Settings {
            theme: ThemeChoice::Light,
            regex: true,
            exclude_names: vec!["*.tmp".into()],
            ..Default::default()
        };
        s.bookmarks.push(Bookmark {
            name: "Big videos".into(),
            query: "size:>1gb".into(),
            filter: Some("Video".into()),
        });
        s.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), s);
        // Partial files keep defaults for the rest; broken files fall back entirely.
        std::fs::write(
            dir.join("settings.json"),
            r#"{"theme":"System","future_option":true,"columns":[{"id":"size","visible":true,"width":5.0},{"id":"bogus","visible":true,"width":80.0}]}"#,
        )
        .unwrap();
        let loaded = Settings::load(&dir);
        assert_eq!(loaded.theme, ThemeChoice::System);
        assert!(loaded.index_fixed_drives);
        assert_eq!(loaded.columns.len(), default_columns().len());
        assert_eq!(loaded.columns[0].id, "size");
        assert_eq!(loaded.columns[0].width, 50.0);
        assert!(loaded.columns.iter().all(|c| c.id != "bogus"));
        std::fs::write(dir.join("settings.json"), "\u{feff}{\"theme\":\"Light\"}").unwrap();
        assert_eq!(Settings::load(&dir).theme, ThemeChoice::Light);
        // The window size is kept within sane limits.
        std::fs::write(
            dir.join("settings.json"),
            r#"{"window_size":[200.0,99999.0],"window_maximized":true}"#,
        )
        .unwrap();
        let loaded = Settings::load(&dir);
        assert_eq!(loaded.window_size, Some([MIN_WINDOW[0], 10_000.0]));
        assert!(loaded.window_maximized);
        // View, thumbnails, sort levels and the remembered size limit.
        let mut s = Settings {
            view_mode: ViewMode::LargeIcons,
            icon_size: 120.0,
            show_thumbnails: false,
            sort_key: "rating".into(),
            sort_ascending: false,
            sort_then: vec![SortLevelSetting {
                key: "size".into(),
                ascending: false,
            }],
            size_limit: Some(crate::size_limit::SizeLimit {
                min: Some(200 << 20),
                max: None,
                folders_too: false,
            }),
            ..Default::default()
        };
        s.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), s);
        s.view_mode = ViewMode::Tiles;
        s.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir).view_mode, ViewMode::Tiles);
        std::fs::write(
            dir.join("settings.json"),
            r#"{"view_mode":"Nonsense","theme":"Light"}"#,
        )
        .unwrap();
        // An unknown view falls back to Details; the rest is kept.
        let loaded = Settings::load(&dir);
        assert_eq!(loaded.view_mode, ViewMode::Details);
        assert_eq!(loaded.theme, ThemeChoice::Light);
        std::fs::write(
            dir.join("settings.json"),
            r#"{"icon_size":9999.0,"sort_key":"size","sort_then":[{"key":"size","ascending":true},{"key":"bogus","ascending":true},{"key":"rating","ascending":false},{"key":"rating","ascending":true}],"size_limit":{"min":null,"max":null}}"#,
        )
        .unwrap();
        let loaded = Settings::load(&dir);
        assert_eq!(loaded.icon_size, ICON_SIZE_MAX);
        assert_eq!(
            loaded.sort_then,
            vec![SortLevelSetting {
                key: "rating".into(),
                ascending: false
            }]
        );
        // "Remember this limit" stays on while no limit is set.
        assert_eq!(loaded.size_limit, Some(Default::default()));
        assert!(loaded.show_thumbnails);
        std::fs::write(dir.join("settings.json"), "{{{").unwrap();
        assert_eq!(Settings::load(&dir), Settings::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// One bad value used to reset every setting, bookmarks included, and
    /// the next save made that final.
    #[test]
    fn a_damaged_file_loses_only_what_is_damaged() {
        let dir =
            std::env::temp_dir().join(format!("findforge-damaged-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(Settings::load_checked(&dir).1, Loaded::Fine);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        let text = r#"{"theme":"Purple","regex":true,"rescan_minutes":"soon","history":["a",5,"b"],
            "bookmarks":[{"name":"Big","query":"size:>1gb","filter":null},{"name":7}],"unknown":1}"#;
        std::fs::write(&file, text).unwrap();
        let (s, loaded) = Settings::load_checked(&dir);
        assert_eq!(loaded, Loaded::Damaged);
        assert!(s.regex);
        assert_eq!(s.theme, Settings::default().theme);
        assert_eq!(s.rescan_minutes, Settings::default().rescan_minutes);
        assert_eq!(s.history, ["a", "b"]);
        assert_eq!(s.bookmarks.len(), 1);
        assert_eq!(s.bookmarks[0].name, "Big");
        // The damaged file is kept aside when the settings are saved again.
        Settings::keep_damaged(&dir);
        s.save(&dir).unwrap();
        assert_eq!(Settings::load_checked(&dir), (s, Loaded::Fine));
        assert_eq!(
            std::fs::read_to_string(dir.join(DAMAGED_FILE)).unwrap(),
            text
        );
        assert!(!dir.join("settings.json.part").exists());
        // Cut off in the middle: nothing to keep, but noticed.
        std::fs::write(&file, &text[..40]).unwrap();
        assert_eq!(Settings::load_checked(&dir).1, Loaded::Damaged);
        // There, but not readable as a file.
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert_eq!(Settings::load_checked(&dir).1, Loaded::Unreadable);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sidebar_pin_round_trips_and_defaults_to_pinned() {
        let dir =
            std::env::temp_dir().join(format!("findforge-sidebar-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Pinned by default, also for settings files from before 1.3.1.
        assert!(Settings::default().sidebar_pinned);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), r#"{"theme":"Light"}"#).unwrap();
        assert!(Settings::load(&dir).sidebar_pinned);
        // Unpinned is remembered, and pinning again too.
        let mut s = Settings {
            sidebar_pinned: false,
            ..Default::default()
        };
        s.save(&dir).unwrap();
        let loaded = Settings::load(&dir);
        assert!(!loaded.sidebar_pinned);
        assert_eq!(loaded, s);
        s.sidebar_pinned = true;
        s.save(&dir).unwrap();
        assert!(Settings::load(&dir).sidebar_pinned);
        // A value that is not a boolean keeps the rest of the file.
        std::fs::write(
            dir.join("settings.json"),
            r#"{"sidebar_pinned":false,"theme":"Light"}"#,
        )
        .unwrap();
        let loaded = Settings::load(&dir);
        assert!(!loaded.sidebar_pinned);
        assert_eq!(loaded.theme, ThemeChoice::Light);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn history_is_deduplicated_and_bounded() {
        let mut s = Settings::default();
        for i in 0..80 {
            s.push_history(&format!("q{i}"));
        }
        s.push_history("q70");
        s.push_history("   ");
        assert_eq!(s.history.len(), HISTORY_LIMIT);
        assert_eq!(s.history[0], "q70");
        assert_eq!(s.history.iter().filter(|h| *h == "q70").count(), 1);
        s.keep_history = false;
        s.push_history("secret");
        assert!(!s.history.contains(&"secret".to_string()));
    }
}
