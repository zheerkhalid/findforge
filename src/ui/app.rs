//! Application state, background work plumbing and the window frame
//! (header with the search box, navigation rail, dialogs, toasts).

use super::icons::IconCache;
use super::preview::Preview;
use super::theme::{self, pal, pal_ctx, regular, semibold, Icon};
use super::widgets;
use crate::desktop::{self, Desktop, DesktopEvent};
use crate::engine::{self, Engine, EngineStatus, Row, SearchRequest, SearchResults, VolState};
use crate::index::Hit;
use crate::query::{self, FilterDef, SearchOptions, SortKey};
use crate::settings::{Bookmark, Settings, ThemeChoice, DEFAULT_WINDOW, MIN_WINDOW};
use crate::shell::IconImage;
use crate::{demo, sys};
use eframe::egui::{
    self, vec2, Align, Align2, Color32, CornerRadius, Frame, Key, Layout, Margin, Rect, RichText,
    Sense, Stroke, TextureHandle, Ui,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

/// How the app was started.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Show an invented index and never touch the disk.
    pub demo: bool,
    /// Render one frame of the chosen view to this PNG, then exit.
    pub screenshot: Option<PathBuf>,
    /// Which view to open first (`search`, `preview`, `filter`, `syntax`,
    /// `bookmarks`, `history`, `index`, `settings`, `about`, `rename`,
    /// `delete`, `columns`, `empty`).
    pub view: Option<String>,
    /// Force the light theme (for screenshots).
    pub light: bool,
    /// Start hidden in the notification area (`--tray`).
    pub start_hidden: bool,
    /// Text to put in the search box.
    pub initial_query: Option<String>,
    /// Started with `--popup` (FindForge was not running yet): open the
    /// quick search popup once ready.
    pub popup: Option<crate::integration::launcher::PopupRequest>,
}

/// The two pages of Settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SettingsPage {
    #[default]
    General,
    Integration,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Search,
    Bookmarks,
    History,
    Index,
    Settings,
}

/// Results of background work, delivered to the window thread.
pub enum Msg {
    Toast(String, bool),
    /// An icon for a key of the icon cache.
    Icon(String, Option<IconImage>),
    Preview(super::preview::Loaded),
    /// A rename / delete finished: the full path that is gone.
    Removed(String),
    /// Ratings were written: how many worked, which failed and why, and how
    /// many items (folders) were left out.
    RatingsWritten {
        stars: u8,
        ok: usize,
        failed: Vec<(String, String)>,
        skipped: usize,
    },
    /// The folder of a File Explorer window, for the popup (lookup number).
    QuickScope(u64, Option<String>),
}

pub struct Toast {
    pub text: String,
    pub error: bool,
    pub born: Instant,
}

struct Shot {
    path: PathBuf,
    frames: u32,
    requested: bool,
}

/// What was last sent to the search thread.
#[derive(Clone, PartialEq)]
pub(super) struct Submitted {
    pub text: String,
    pub filter: Option<String>,
    pub options: SearchOptions,
    pub sort: SortKey,
    pub ascending: bool,
    pub then_by: Vec<query::SortLevel>,
}

/// What the search box holds, checked once per change of the text: the
/// `sort:` terms taken out, and the terms the parser rejects (searched
/// without them, and shown under the box).
#[derive(Clone, Debug, Default)]
pub(super) struct Checked {
    pub key: String,
    /// The text that is searched for.
    pub text: String,
    /// Sort levels written in the box (`sort:rating-desc,size`).
    pub sort: Option<Vec<(String, bool)>>,
    /// Bad terms: byte range in the box text and the parser's message.
    pub bad: Vec<(std::ops::Range<usize>, String)>,
}

/// The size limit being edited in its popup.
#[derive(Clone, Debug, Default)]
pub(super) struct SizeEdit {
    pub min: String,
    pub min_unit: usize,
    pub max: String,
    pub max_unit: usize,
    pub error: Option<String>,
}

/// Autocomplete under the search box.
#[derive(Clone, Debug, Default)]
pub(super) struct Assist {
    pub items: Vec<crate::query::assist::Suggestion>,
    /// Recent searches are listed instead of suggestions.
    pub history: bool,
    pub selected: usize,
    /// Closed with Esc (or a click elsewhere) until the text changes.
    pub dismissed_for: Option<String>,
    /// Caret position (bytes) seen last frame.
    pub caret: usize,
    /// A suggestion was picked: put the caret here (chars) next frame.
    pub set_caret: Option<usize>,
}

/// Display data of the rows currently on screen.
#[derive(Default)]
pub(super) struct RowCache {
    pub results_id: u64,
    pub epoch: u64,
    pub start: usize,
    pub rows: Vec<Row>,
}

pub(super) struct RenameDialog {
    pub path: String,
    pub text: String,
    pub error: Option<String>,
    pub focus: bool,
}

pub(super) struct FilterDialog {
    /// Index into `settings.user_filters`, or `None` for a new filter.
    pub index: Option<usize>,
    pub name: String,
    pub query: String,
    pub error: Option<String>,
}

pub(super) struct BookmarkDialog {
    pub index: Option<usize>,
    pub name: String,
    pub query: String,
    pub filter: Option<String>,
}

/// Width of the pinned sidebar and of the unpinned strip, in points.
const RAIL_W: f32 = 208.0;
const STRIP_W: f32 = 52.0;
/// Seconds the mouse rests on the strip before the rail slides out, and
/// seconds away from it before it folds again.
const RAIL_HOVER_DELAY: f64 = 0.35;
const RAIL_LEAVE_DELAY: f64 = 0.30;

pub struct App {
    pub(super) demo: bool,
    pub(super) elevated: bool,
    pub(super) hwnd: isize,
    pub(super) settings: Settings,
    pub(super) engine: Engine,
    pub(super) status: EngineStatus,
    pub(super) tab: Tab,
    pub(super) utc_offset: i32,

    // Searching
    pub(super) search: String,
    pub(super) focus_search: bool,
    pub(super) select_search_text: bool,
    pub(super) search_has_focus: bool,
    pub(super) filter: Option<String>,
    pub(super) submitted: Option<Submitted>,
    pub(super) submitted_epoch: u64,
    submitted_layout: u64,
    pub(super) last_submit: Instant,
    pub(super) last_typed: Instant,
    pub(super) history_noted: String,
    next_id: u64,
    pub(super) results: Option<SearchResults>,
    pub(super) row_cache: RowCache,

    // Selection (by hit, so it survives a refreshed result list)
    pub(super) selected: HashSet<Hit>,
    pub(super) cursor: Option<usize>,
    pub(super) anchor: Option<usize>,
    /// Full paths of the selection, for when hits become void.
    kept: Kept,
    /// Enter was pressed in the search box: open the first result as soon
    /// as the results belong to the text in the box.
    pub(super) pending_enter: Option<PendingEnter>,
    /// Where the results are drawn.
    pub(super) results_area: Rect,
    /// The settings file could not be read: it is not overwritten.
    settings_locked: bool,
    /// The drives as listed on the Settings page, and since when.
    pub(super) drives_seen: Option<(Instant, Vec<crate::volumes::VolumeInfo>)>,
    pub(super) scroll_to_cursor: bool,
    pub(super) list_view: (f32, f32),
    pub(super) release_pointer: bool,

    pub(super) icons: IconCache,
    pub(super) thumbs: super::thumbcache::ThumbTextures,
    /// Geometry of the result view as last drawn (keyboard movement).
    pub(super) grid: Option<super::layout::Grid>,
    /// Scroll offset of the result view along its scrolling axis.
    pub(super) grid_scroll: f32,
    /// Rubber-band selection: start in content coordinates, and the
    /// selection it started from (Ctrl adds to it).
    pub(super) band: Option<(egui::Pos2, Option<HashSet<Hit>>)>,
    /// After a zoom: the item that was under the mouse and its distance
    /// from the top (or left) of the view, to keep it there.
    pub(super) zoom_anchor: Option<(usize, f32)>,
    /// The view or zoom changed at this time; saved once it rests.
    pub(super) view_dirty_at: Option<Instant>,
    pub(super) sort_open: bool,
    pub(super) size_limit: crate::size_limit::SizeLimit,
    pub(super) size_edit: SizeEdit,
    pub(super) checked: Checked,
    pub(super) assist: Assist,
    pub(super) type_names: std::collections::HashMap<(String, bool), String>,
    pub(super) preview: Preview,

    // Dialogs
    pub(super) about_open: bool,
    pub(super) help_open: bool,
    pub(super) columns_open: bool,
    /// When the column chooser was last closed (egui time).
    pub(super) columns_closed_at: f64,
    pub(super) history_open: bool,
    pub(super) rename: Option<RenameDialog>,
    pub(super) confirm_delete: Option<Vec<String>>,
    pub(super) filter_dialog: Option<FilterDialog>,
    pub(super) bookmark_dialog: Option<BookmarkDialog>,
    pub(super) toasts: Vec<Toast>,
    pub(super) new_folder_text: String,
    pub(super) new_rating_folder: String,
    pub(super) new_exclude_folder: String,
    pub(super) new_exclude_name: String,
    pub(super) autostart: bool,
    pub(super) hotkey_text: String,

    pub(super) tx: Sender<Msg>,
    rx: Receiver<Msg>,
    pub(super) desktop: Option<Desktop>,
    desk_rx: Receiver<DesktopEvent>,
    quitting: bool,
    /// The quick search popup.
    pub(super) quick: super::quick::Quick,
    /// Open the popup when the start-up hiding is done (`--popup`).
    pending_popup: Option<crate::integration::launcher::PopupRequest>,
    /// Settings: which page (general or Windows integration).
    pub(super) settings_page: SettingsPage,
    /// The Windows integration page's own state.
    pub(super) integration: super::integration_page::PageState,
    /// Frames left before a `--tray` start hides the window (the window
    /// system shows it right after the first frame, so hiding must wait).
    hide_countdown: u8,
    pub(super) logo: Option<TextureHandle>,
    shot: Option<Shot>,
    screenshot_run: bool,
    /// For screenshots: what to select once results are in.
    pub(super) pending_demo_select: Option<DemoSelect>,
    /// The demo's own right-click menu: where (None: by the focused item)
    /// and the pass it was opened in.
    pub(super) demo_menu: Option<(Option<egui::Pos2>, u64)>,
    /// Where the focused item was last drawn.
    pub(super) cursor_rect: Option<Rect>,
    /// For screenshots: show the focused item's path tooltip without a mouse.
    pub(super) force_path_tip: bool,
    /// Unpinned sidebar: the full rail is slid out over the results.
    pub(super) rail_flyout: bool,
    /// Since when the mouse rests on the strip (egui time).
    rail_hover_since: Option<f64>,
    /// Since when the mouse is away from the slid-out rail.
    rail_away_since: Option<f64>,
    /// No sliding out on hover until the mouse has left the strip (after a
    /// click on the strip, or after the rail folded away).
    rail_hold: bool,
    /// For background threads that need to wake the window.
    pub(super) pending_ctx: Option<egui::Context>,
    /// Whether the index was still being built when the search was sent.
    submitted_busy: bool,
    /// The window as last seen: size when not maximized, and maximized or not.
    window_seen: (Option<[f32; 2]>, bool),
}

fn window_handle(cc: &eframe::CreationContext<'_>) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match cc.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

/// Starts the window.
pub fn run(options: Options, icon: egui::IconData) -> eframe::Result<()> {
    // The real program opens the way it was last closed.
    let remembered = (!options.demo && options.screenshot.is_none())
        .then(|| Settings::load(&sys::app_dir()))
        .map(|s| (s.window_size, s.window_maximized));
    let (size, maximized) = remembered.unwrap_or((None, false));
    let viewport = egui::ViewportBuilder::default()
        .with_title(if options.demo {
            "FindForge (demo)"
        } else {
            "FindForge"
        })
        .with_inner_size(size.unwrap_or(DEFAULT_WINDOW))
        .with_min_inner_size(MIN_WINDOW)
        .with_maximized(maximized)
        .with_icon(icon.clone());
    let native = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "FindForge",
        native,
        Box::new(move |cc| Ok(Box::new(App::new(cc, options, icon)))),
    )
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, options: Options, icon: egui::IconData) -> Self {
        let ctx = &cc.egui_ctx;
        theme::install(ctx);
        // Ctrl+Plus / Ctrl+Minus zoom the results, not the whole window.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let demo = options.demo;
        let (mut settings, loaded) = if demo {
            (demo_settings(), crate::settings::Loaded::Fine)
        } else {
            Settings::load_checked(&sys::app_dir())
        };
        if loaded == crate::settings::Loaded::Damaged {
            Settings::keep_damaged(&sys::app_dir());
        }
        if options.light {
            settings.theme = ThemeChoice::Light;
        }
        theme::apply_choice(ctx, settings.theme);

        let logo = (icon.width > 0).then(|| {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            );
            ctx.load_texture("logo", image, egui::TextureOptions::LINEAR)
        });
        let wake = {
            let ctx = ctx.clone();
            Box::new(move || ctx.request_repaint())
        };
        let now = sys::now_unix() as u32;
        let engine = if demo {
            let index = demo::index(now);
            let status = demo::status(&index, now);
            let e = Engine::with_index(index, wake);
            e.set_status(status);
            e
        } else {
            Engine::start(
                engine::config_from_settings(&settings, Some(sys::app_dir())),
                wake,
            )
        };
        let (tx, rx) = channel();
        let (desk_tx, desk_rx) = channel();
        let hwnd = window_handle(cc);
        let live = !demo && options.screenshot.is_none();
        let desktop = if live && hwnd != 0 {
            let wake = ctx.clone();
            Desktop::start(hwnd, desk_tx, Box::new(move || wake.request_repaint()))
        } else {
            None
        };
        if let Some(d) = &desktop {
            if settings.hotkey_enabled {
                d.set_hotkey(desktop::parse_hotkey(&settings.hotkey));
            }
            d.set_tray(settings.tray_icon);
            if settings.quick_enabled {
                d.set_quick_hotkey(desktop::parse_hotkey(&settings.quick_hotkey));
                d.set_take_over(settings.quick_replace_search);
            }
        }
        desktop::set_popup_size(
            settings
                .quick_size
                .unwrap_or(crate::integration::placement::DEFAULT_POPUP),
        );
        let mut app = App {
            demo,
            elevated: if demo { true } else { sys::is_elevated() },
            hwnd,
            status: engine.status(),
            engine,
            tab: Tab::Search,
            utc_offset: sys::local_utc_offset(),
            search: options.initial_query.clone().unwrap_or_default(),
            focus_search: true,
            select_search_text: false,
            search_has_focus: false,
            filter: None,
            submitted: None,
            submitted_epoch: 0,
            submitted_layout: 0,
            last_submit: Instant::now(),
            last_typed: Instant::now(),
            history_noted: String::new(),
            next_id: 0,
            results: None,
            row_cache: RowCache::default(),
            selected: HashSet::new(),
            cursor: None,
            anchor: None,
            kept: Kept::default(),
            pending_enter: None,
            results_area: Rect::NOTHING,
            settings_locked: loaded == crate::settings::Loaded::Unreadable,
            drives_seen: None,
            scroll_to_cursor: false,
            list_view: (0.0, 0.0),
            release_pointer: false,
            icons: IconCache::new(tx.clone(), ctx.clone(), demo),
            thumbs: super::thumbcache::ThumbTextures::new(demo, ctx.clone()),
            grid: None,
            grid_scroll: 0.0,
            band: None,
            zoom_anchor: None,
            view_dirty_at: None,
            sort_open: false,
            size_limit: settings.size_limit.unwrap_or_default(),
            size_edit: SizeEdit::default(),
            checked: Checked::default(),
            assist: Assist::default(),
            type_names: Default::default(),
            preview: Preview::default(),
            about_open: false,
            help_open: false,
            columns_open: false,
            columns_closed_at: -1.0,
            history_open: false,
            rename: None,
            confirm_delete: None,
            filter_dialog: None,
            bookmark_dialog: None,
            toasts: Vec::new(),
            new_folder_text: String::new(),
            new_rating_folder: String::new(),
            new_exclude_folder: String::new(),
            new_exclude_name: String::new(),
            autostart: live && desktop::autostart_enabled(),
            hotkey_text: settings.hotkey.clone(),
            settings,
            tx,
            rx,
            desktop,
            desk_rx,
            quick: Default::default(),
            pending_popup: if live { options.popup.clone() } else { None },
            settings_page: SettingsPage::General,
            integration: Default::default(),
            quitting: false,
            hide_countdown: if options.start_hidden && live { 4 } else { 0 },
            logo,
            screenshot_run: options.screenshot.is_some(),
            shot: options.screenshot.clone().map(|path| Shot {
                path,
                frames: 0,
                requested: false,
            }),
            pending_demo_select: None,
            demo_menu: None,
            cursor_rect: None,
            force_path_tip: false,
            rail_flyout: false,
            rail_hover_since: None,
            rail_away_since: None,
            rail_hold: false,
            pending_ctx: Some(ctx.clone()),
            submitted_busy: false,
            window_seen: (None, false),
        };
        if !demo {
            app.engine.track_changes(true);
        }
        match loaded {
            crate::settings::Loaded::Fine => {}
            crate::settings::Loaded::Damaged => app.toast(
                format!(
                    "The settings file was damaged. What could be read was kept; the old file is saved as {}.",
                    crate::settings::DAMAGED_FILE
                ),
                true,
            ),
            crate::settings::Loaded::Unreadable => app.toast(
                "The settings file is in use by another program. Changes to the settings are not saved until FindForge is started again.",
                true,
            ),
        }
        app.apply_rating_settings();
        app.apply_view(options.view.as_deref().unwrap_or("search"));
        app
    }

    /// Hands the "keep ratings in the index" folders to the engine.
    pub(super) fn apply_rating_settings(&mut self) {
        if self.demo {
            return;
        }
        self.engine.ratings().set_keep_folders(
            &self.settings.rating_folders,
            self.settings.rating_keep_paused,
        );
    }

    /// Opens the view named on the command line (used for screenshots).
    fn apply_view(&mut self, view: &str) {
        if self.demo && self.search.is_empty() {
            self.search = "report".into();
        }
        match view {
            "bookmarks" => self.tab = Tab::Bookmarks,
            "history" => self.tab = Tab::History,
            "index" => self.tab = Tab::Index,
            "settings" => self.tab = Tab::Settings,
            "about" => self.about_open = true,
            "syntax" => self.help_open = true,
            "columns" => self.columns_open = true,
            "preview" => {
                self.settings.preview = true;
                self.search = "report ext:txt|ext:png".into();
                self.pending_demo_select = Some(DemoSelect::Rows(vec![1]));
            }
            "filter" => {
                self.search.clear();
                self.filter = Some("Video".into());
                self.settings.sort_key = "size".into();
                self.settings.sort_ascending = false;
            }
            "rename" => self.pending_demo_select = Some(DemoSelect::Rename(2)),
            "delete" => self.pending_demo_select = Some(DemoSelect::Delete(vec![1, 2, 4])),
            "empty" => self.search = "quarterly zebra invoice".into(),
            "rtl" => {
                self.settings.preview = true;
                self.search = "ڕاپۆرت | گۆرانی | تقرير | بەڵگە".into();
                self.pending_demo_select = Some(DemoSelect::Rows(vec![1]));
            }
            "select" => self.pending_demo_select = Some(DemoSelect::Rows(vec![1, 2, 3, 5])),
            // 1.3.1: the sidebar, Show in folder, path tooltips.
            "sidebar-unpinned" => {
                self.settings.sidebar_pinned = false;
                self.pending_demo_select = Some(DemoSelect::Rows(vec![2]));
            }
            "sidebar-flyout" => {
                self.settings.sidebar_pinned = false;
                self.rail_flyout = true;
                self.pending_demo_select = Some(DemoSelect::Rows(vec![2]));
            }
            "context-menu" => {
                self.pending_demo_select = Some(DemoSelect::Menu(vec![1, 2]));
            }
            // 1.4.0: the quick search popup and the Windows integration page.
            "quick" => {
                self.quick.open = true;
                self.quick.text = "report".into();
                self.quick.cursor = 1;
            }
            "quick-scoped" => {
                self.quick.open = true;
                self.quick.text = "2026".into();
                self.quick.tab = 3;
                self.quick.scope = Some("C:\\Users\\Alex\\Documents".into());
            }
            "quick-empty" => self.quick.open = true,
            "integration" => {
                // As on a fresh install: nothing turned on.
                self.tab = Tab::Settings;
                self.settings_page = SettingsPage::Integration;
                self.settings.tray_icon = false;
                self.settings.hotkey_enabled = false;
            }
            "integration-more" => {
                self.tab = Tab::Settings;
                self.settings_page = SettingsPage::Integration;
                self.settings.quick_enabled = true;
                self.settings.quick_replace_search = true;
                self.integration.demo_status.explorer_menu = true;
                self.integration.scroll_to = Some(520.0);
            }
            "integration-on" => {
                self.tab = Tab::Settings;
                self.settings_page = SettingsPage::Integration;
                self.settings.quick_enabled = true;
                self.settings.quick_explorer_scope = true;
                self.integration.demo_status.explorer_menu = true;
                self.integration.demo_status.launcher_shortcut = true;
            }
            "offer" => self.integration.offer_open = true,
            "path-tooltip" | "path-tooltip-icons" | "path-tooltip-rtl" => {
                self.force_path_tip = true;
                if view == "path-tooltip-icons" {
                    self.settings.view_mode = crate::settings::ViewMode::LargeIcons;
                    self.settings.icon_size = 96.0;
                    self.search = "trip\\ | videos\\".into();
                } else if view == "path-tooltip-rtl" {
                    self.search = "ڕاپۆرت | گۆرانی | تقرير | بەڵگە".into();
                }
                self.pending_demo_select = Some(DemoSelect::Rows(vec![1]));
            }
            // 1.3: views, thumbnails, sorting, the size limit, search help.
            "large-icons" | "xl-icons" | "medium-icons" | "tiles" | "content" | "list" => {
                use crate::settings::ViewMode;
                let mode = match view {
                    "xl-icons" => ViewMode::ExtraLargeIcons,
                    "medium-icons" => ViewMode::MediumIcons,
                    "tiles" => ViewMode::Tiles,
                    "content" => ViewMode::Content,
                    "list" => ViewMode::List,
                    _ => ViewMode::LargeIcons,
                };
                self.settings.view_mode = mode;
                self.settings.icon_size = mode.default_icon_size();
                self.settings.preview = true;
                self.search = "trip\\ | videos\\".into();
                self.pending_demo_select =
                    Some(DemoSelect::Rows(vec![if view == "tiles" { 3 } else { 0 }]));
            }
            "preview-video" => {
                self.settings.preview = true;
                self.search = "videos\\ ext:mp4;mov;mkv".into();
                self.pending_demo_select = Some(DemoSelect::Rows(vec![1]));
            }
            "preview-picture" => {
                self.settings.preview = true;
                self.search = "trip\\ ext:jpg".into();
                self.pending_demo_select = Some(DemoSelect::Rows(vec![2]));
            }
            "sort" => {
                self.search = "\"Northern Echo\\\"".into();
                if let Some(c) = self.settings.columns.iter_mut().find(|c| c.id == "rating") {
                    c.visible = true;
                }
                self.settings.sort_key = "rating".into();
                self.settings.sort_ascending = false;
                self.settings.sort_then = vec![crate::settings::SortLevelSetting {
                    key: "size".into(),
                    ascending: false,
                }];
                self.sort_open = true;
            }
            "sort-columns" => {
                self.search = "\"Northern Echo\\\"".into();
                if let Some(c) = self.settings.columns.iter_mut().find(|c| c.id == "rating") {
                    c.visible = true;
                }
                self.settings.sort_key = "rating".into();
                self.settings.sort_ascending = false;
                self.settings.sort_then = vec![crate::settings::SortLevelSetting {
                    key: "size".into(),
                    ascending: false,
                }];
                self.pending_demo_select = Some(DemoSelect::Rows(vec![1]));
            }
            "size-limit" => {
                self.search.clear();
                self.filter = Some("Video".into());
                self.size_limit = crate::size_limit::SizeLimit {
                    min: Some(200 << 20),
                    max: None,
                    folders_too: false,
                };
                self.settings.sort_key = "size".into();
                self.settings.sort_ascending = false;
            }
            "no-match" => {
                self.settings.preview = true;
                self.search = "zebra crossing".into();
            }
            "rtl-icons" => {
                self.settings.view_mode = crate::settings::ViewMode::LargeIcons;
                self.settings.icon_size = 96.0;
                self.search = "ڕاپۆرت | گۆرانی | تقرير | بەڵگە".into();
                self.pending_demo_select = Some(DemoSelect::Rows(vec![1]));
            }
            "assist" => {
                self.search = "report si".into();
                self.pending_demo_select = None;
            }
            "bad-term" => {
                self.search = "report size:abc".into();
                self.pending_demo_select = Some(DemoSelect::Rows(vec![1]));
            }
            "rating" => {
                // The Rating column, sorted by rating, most stars first.
                self.search = "\"Northern Echo\\Album 1\\\"".into();
                if let Some(c) = self.settings.columns.iter_mut().find(|c| c.id == "rating") {
                    c.visible = true;
                }
                if let Some(c) = self
                    .settings
                    .columns
                    .iter_mut()
                    .find(|c| c.id == "modified")
                {
                    c.visible = false;
                }
                self.settings.sort_key = "rating".into();
                self.settings.sort_ascending = false;
                self.pending_demo_select = Some(DemoSelect::Rows(vec![2]));
            }
            "rating-search" => {
                self.search = "rating:>=4 ext:jpg".into();
                if let Some(c) = self.settings.columns.iter_mut().find(|c| c.id == "rating") {
                    c.visible = true;
                }
                self.pending_demo_select = Some(DemoSelect::Rows(vec![1]));
            }
            _ => self.pending_demo_select = Some(DemoSelect::Rows(vec![2])),
        }
    }

    // ----------------------------------------------------------------------------------
    // Plumbing
    // ----------------------------------------------------------------------------------

    pub(super) fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toasts.push(Toast {
            text: text.into(),
            error,
            born: Instant::now(),
        });
    }

    /// Saves the settings (never in demo mode).
    pub(super) fn save_settings(&mut self) {
        if self.demo || self.settings_locked {
            return;
        }
        if let Err(e) = self.settings.save(&sys::app_dir()) {
            self.toast(e, true);
        }
    }

    /// Tells the engine that what is indexed has changed.
    pub(super) fn reindex(&mut self) {
        if self.demo {
            return;
        }
        self.engine.reconfigure(engine::config_from_settings(
            &self.settings,
            Some(sys::app_dir()),
        ));
    }

    pub(super) fn all_filters(&self) -> Vec<FilterDef> {
        let mut v = query::builtin_filters();
        v.extend(self.settings.user_filters.iter().cloned());
        v
    }

    fn filter_query(&self) -> Option<String> {
        let chosen = self.filter.as_ref().and_then(|name| {
            self.all_filters()
                .into_iter()
                .find(|f| &f.name == name)
                .map(|f| f.query)
        });
        crate::size_limit::combine(chosen, &self.size_limit)
    }

    /// Checks the search box text (once per change): `sort:` terms and bad
    /// terms are taken out; what is left is searched.
    pub(super) fn check_search(&mut self) {
        let opts = self.search_options();
        let key = format!("{}\u{1}{:?}", self.search, opts);
        if self.checked.key == key {
            return;
        }
        let mut checked = Checked {
            key,
            ..Default::default()
        };
        let mut text = self.search.clone();
        if !opts.regex {
            match crate::query::assist::split_sort(&text) {
                Ok((rest, sort)) => {
                    checked.sort = sort;
                    if checked.sort.is_some() {
                        text = rest;
                    }
                }
                Err((range, message)) => {
                    checked.bad.push((range.clone(), message));
                    let mut t = self.search.clone();
                    t.replace_range(range, "");
                    text = t;
                    if let Ok((rest, sort)) = crate::query::assist::split_sort(&text) {
                        checked.sort = sort;
                        text = rest;
                    }
                }
            }
        }
        let lint = crate::query::assist::lint(&text, &opts, query_now());
        if !lint.bad.is_empty() {
            // Ranges of the bad terms in the box itself.
            for b in &lint.bad {
                let piece = &text[b.range.clone()];
                if let Some(at) = self.search.find(piece) {
                    checked.bad.push((at..at + piece.len(), b.message.clone()));
                } else {
                    checked.bad.push((0..0, b.message.clone()));
                }
            }
            text = lint.rest;
        }
        checked.text = text;
        self.checked = checked;
    }

    /// The sort levels in effect: written in the box, or chosen in the
    /// headers / the Sort dialog.
    pub(super) fn sort_levels(&self) -> Vec<(String, bool)> {
        if let Some(s) = self.checked.sort.as_ref().filter(|s| !s.is_empty()) {
            return s.clone();
        }
        let mut v = vec![(self.settings.sort_key.clone(), self.settings.sort_ascending)];
        v.extend(
            self.settings
                .sort_then
                .iter()
                .map(|l| (l.key.clone(), l.ascending)),
        );
        v
    }

    /// Stores sort levels picked in the headers or the Sort dialog.
    pub(super) fn set_sort_levels(&mut self, levels: Vec<(String, bool)>) {
        let Some(((key, asc), rest)) = levels.split_first() else {
            return;
        };
        self.settings.sort_key = key.clone();
        self.settings.sort_ascending = *asc;
        self.settings.sort_then = rest
            .iter()
            .map(|(k, a)| crate::settings::SortLevelSetting {
                key: k.clone(),
                ascending: *a,
            })
            .collect();
        self.settings.repair();
        self.save_settings();
    }

    pub(super) fn search_options(&self) -> SearchOptions {
        SearchOptions {
            match_case: self.settings.match_case,
            whole_word: self.settings.whole_word,
            match_path: self.settings.match_path,
            regex: self.settings.regex,
            match_diacritics: self.settings.match_diacritics,
            include_hidden: self.settings.include_hidden,
            include_system: self.settings.include_system,
        }
    }

    /// Sends the current search to the search thread when it differs from
    /// what was sent last, or when the index changed (at most once a second).
    fn drive_search(&mut self, ctx: &egui::Context) {
        self.check_search();
        let levels: Vec<query::SortLevel> = self
            .sort_levels()
            .iter()
            .map(|(k, a)| query::SortLevel::new(SortKey::from_id(k), *a))
            .collect();
        let levels = query::clean_levels(&levels);
        let want = Submitted {
            text: self.checked.text.clone(),
            filter: self.filter_query(),
            options: self.search_options(),
            sort: levels.first().map(|l| l.key).unwrap_or(SortKey::Name),
            ascending: levels.first().map(|l| l.ascending).unwrap_or(true),
            then_by: levels.iter().skip(1).copied().collect(),
        };
        let epoch = self.engine.epoch();
        let layout = self.engine.layout();
        let changed = self.submitted.as_ref() != Some(&want);
        let mut stale = epoch != self.submitted_epoch;
        // After a rescan the results shown stand for nothing any more:
        // search again right away, whatever kind of search it is.
        let void = layout != self.submitted_layout;
        stale |= void;
        if stale && !changed && !void {
            if looks_inside_files(&want) {
                // Reading files is slow: never restart such a search while it
                // runs, and repeat it rarely (or once the index is complete).
                let finished = self
                    .results
                    .as_ref()
                    .is_some_and(|r| r.id == self.next_id && !r.provisional);
                let index_ready = self.submitted_busy && !self.status.busy;
                stale = finished
                    && (index_ready || self.last_submit.elapsed() > Duration::from_secs(60));
            } else {
                // The index keeps changing on a busy drive: do not search on
                // every single change.
                let wait = Duration::from_millis(1000).saturating_sub(self.last_submit.elapsed());
                if !wait.is_zero() && self.results.is_some() {
                    ctx.request_repaint_after(wait);
                    stale = false;
                }
            }
        }
        if changed || stale {
            if changed {
                self.last_typed = Instant::now();
            }
            self.next_id += 1;
            self.engine.submit(SearchRequest {
                id: self.next_id,
                text: want.text.clone(),
                filter: want.filter.clone(),
                options: want.options,
                sort: want.sort,
                ascending: want.ascending,
                then_by: want.then_by.clone(),
            });
            self.submitted = Some(want);
            self.submitted_busy = self.status.busy;
            self.submitted_epoch = epoch;
            self.submitted_layout = layout;
            self.last_submit = Instant::now();
        }
        if let Some(r) = self.engine.poll_results() {
            self.take_results(r);
        }
        self.keep_paths();
        // A search that stays put for a while goes into the history.
        let text = self.search.trim().to_string();
        if !text.is_empty()
            && text != self.history_noted
            && self.last_typed.elapsed() > Duration::from_secs(3)
            && self
                .results
                .as_ref()
                .map(|r| r.error.is_none())
                .unwrap_or(false)
        {
            self.note_history();
        } else if !text.is_empty() && text != self.history_noted {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    /// Remembers the current search text in the history.
    pub(super) fn note_history(&mut self) {
        let text = self.search.trim().to_string();
        if text.is_empty() || text == self.history_noted {
            return;
        }
        self.history_noted = text.clone();
        if self.settings.keep_history && self.settings.history.first() != Some(&text) {
            self.settings.push_history(&text);
            self.save_settings();
        }
    }

    /// True while a search that reads files (contents or ratings) is still
    /// running.
    pub(super) fn reading_files(&self) -> bool {
        self.submitted.as_ref().is_some_and(looks_inside_files)
            && self
                .results
                .as_ref()
                .is_none_or(|r| r.id != self.next_id || r.provisional)
    }

    /// The results shown answer the search as it is now.
    pub(super) fn results_current(&self) -> bool {
        self.results
            .as_ref()
            .is_some_and(|r| r.id == self.next_id && !r.provisional)
    }

    /// The search sent last looks inside files (`content:`).
    pub(super) fn submitted_reads_content(&self) -> bool {
        self.submitted.as_ref().is_some_and(reads_content)
    }

    /// Remembers the window size, to open the same way next time.
    fn watch_window(&mut self, ctx: &egui::Context) {
        if self.quick.open || crate::integration::popup_win::is_active() {
            // The popup's size is not the main window's.
            return;
        }
        let (rect, maximized, minimized) = ctx.input(|i| {
            let v = i.viewport();
            (
                v.inner_rect,
                v.maximized.unwrap_or(false),
                v.minimized.unwrap_or(false),
            )
        });
        let Some(rect) = rect else { return };
        if minimized || rect.width() < MIN_WINDOW[0] - 1.0 || rect.height() < MIN_WINDOW[1] - 1.0 {
            return;
        }
        self.window_seen.1 = maximized;
        if !maximized {
            self.window_seen.0 = Some([rect.width().round(), rect.height().round()]);
        }
    }

    /// Writes the remembered window size to the settings when it changed.
    fn save_window(&mut self) {
        if self.demo || self.shot.is_some() {
            return;
        }
        let (size, maximized) = self.window_seen;
        let size = size.or(self.settings.window_size);
        if size != self.settings.window_size || maximized != self.settings.window_maximized {
            self.settings.window_size = size;
            self.settings.window_maximized = maximized;
            self.save_settings();
        }
    }

    /// Remembers the paths of the selected items while the hits still stand
    /// for them.
    fn keep_paths(&mut self) {
        let Some(r) = &self.results else { return };
        if r.layout != self.engine.layout() {
            return;
        }
        let at = |i: Option<usize>| i.and_then(|i| r.hits.get(i).copied());
        let (cursor, anchor) = (at(self.cursor), at(self.anchor));
        let few = self.selected.len() <= KEEP_PATHS;
        // The same for the same items, in whatever order they come.
        let items = self
            .selected
            .iter()
            .take(if few { KEEP_PATHS } else { 0 })
            .fold(0u64, |a, h| {
                use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
                a.wrapping_add(BuildHasherDefault::<DefaultHasher>::default().hash_one(h))
            });
        let key = Some((cursor, anchor, self.selected.len(), items, r.epoch));
        if key == self.kept.key {
            return;
        }
        let mut hits: Vec<Hit> = cursor.into_iter().chain(anchor).collect();
        if few {
            hits.extend(self.selected.iter().copied());
        }
        let paths: Vec<String> = self
            .engine
            .rows(&hits)
            .into_iter()
            .map(|r| {
                if r.exists {
                    r.full_path()
                } else {
                    String::new()
                }
            })
            .collect();
        if r.layout != self.engine.layout() {
            return; // Changed just now: keep what is known.
        }
        let mut paths = paths.into_iter();
        self.kept = Kept {
            key,
            cursor: cursor.and_then(|_| paths.next()),
            anchor: anchor.and_then(|_| paths.next()),
            selected: paths.collect(),
        };
    }

    fn take_results(&mut self, r: SearchResults) {
        let same_layout = self.results.as_ref().is_none_or(|o| o.layout == r.layout);
        if same_layout {
            // Keep the cursor on the same item if it is still there.
            let hit_at =
                |i: Option<usize>| i.and_then(|i| Some((i, *self.results.as_ref()?.hits.get(i)?)));
            let (cursor, anchor) = (hit_at(self.cursor), hit_at(self.anchor));
            self.cursor = cursor.and_then(|(near, h)| position_of(&r.hits, h, near));
            self.anchor = anchor.and_then(|(near, h)| position_of(&r.hits, h, near));
            keep_present(&mut self.selected, &r.hits);
        } else {
            // Hits were numbered anew: find the same files by their paths.
            let k = std::mem::take(&mut self.kept);
            let (c, a) = (k.cursor.is_some(), k.anchor.is_some());
            let paths: Vec<String> = k.cursor.into_iter().chain(k.anchor).collect();
            let fixed = paths.len();
            let paths = [paths, k.selected].concat();
            (self.cursor, self.anchor) = (None, None);
            self.selected.clear();
            if !paths.is_empty() {
                // One path may be wanted for the cursor, the anchor and the
                // selection: `locate` names the first, so look up by path.
                let first = |i: usize| paths.iter().position(|p| *p == paths[i]);
                let found: std::collections::HashMap<usize, usize> = self
                    .engine
                    .locate(&r.hits, &paths)
                    .into_iter()
                    .map(|(pos, i)| (i, pos))
                    .collect();
                let place = |i: usize| first(i).and_then(|f| found.get(&f).copied());
                if c {
                    self.cursor = place(0);
                }
                if a {
                    self.anchor = place(c as usize);
                }
                self.selected = (fixed..paths.len())
                    .filter_map(place)
                    .map(|pos| r.hits[pos])
                    .collect();
            }
        }
        if self.cursor.is_none() {
            self.anchor = None;
        }
        self.row_cache = RowCache::default();
        self.results = Some(r);
        self.run_demo_select();
    }

    fn drain_messages(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Toast(text, error) => self.toast(text, error),
                Msg::Icon(key, image) => self.icons.loaded(ctx, key, image),
                Msg::Preview(loaded) => self.preview.loaded(ctx, loaded),
                Msg::Removed(path) => self.engine.note_removed(&path),
                Msg::QuickScope(token, folder) => self.quick_scope_found(token, folder),
                Msg::RatingsWritten {
                    stars,
                    ok,
                    failed,
                    skipped,
                } => self.after_rating(stars, ok, failed, skipped),
            }
        }
        while let Ok(ev) = self.desk_rx.try_recv() {
            match ev {
                DesktopEvent::Hotkey | DesktopEvent::Show => {
                    // The window was turned back from the popup already.
                    if self.quick.open {
                        self.close_quick(ctx, true);
                    }
                    self.tab = Tab::Search;
                    self.focus_search = true;
                    self.select_search_text = true;
                }
                DesktopEvent::Exit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                DesktopEvent::HotkeyUnavailable => self.toast(
                    format!(
                        "The hotkey {} is already used by another program.",
                        self.settings.hotkey
                    ),
                    true,
                ),
                DesktopEvent::QuickHotkeyUnavailable => self.toast(
                    format!(
                        "The quick search key {} is already used by another program. Pick another in Settings › Windows integration.",
                        self.settings.quick_hotkey
                    ),
                    true,
                ),
                DesktopEvent::PopupOpened(opened) => self.quick_opened(ctx, opened),
                DesktopEvent::PopupToggle => self.close_quick(ctx, false),
                DesktopEvent::QuickInMain => {
                    self.tab = Tab::Search;
                    self.focus_search = true;
                    self.select_search_text = true;
                }
            }
        }
    }

    /// Applies hotkey / tray settings to the background window.
    pub(super) fn apply_desktop_settings(&mut self) {
        if let Some(d) = &self.desktop {
            d.set_hotkey(if self.settings.hotkey_enabled {
                desktop::parse_hotkey(&self.settings.hotkey)
            } else {
                None
            });
            d.set_tray(self.settings.tray_icon);
            let quick = self.settings.quick_enabled;
            d.set_quick_hotkey(if quick {
                desktop::parse_hotkey(&self.settings.quick_hotkey)
            } else {
                None
            });
            d.set_take_over(quick && self.settings.quick_replace_search);
        }
        desktop::set_popup_size(self.popup_size());
    }

    /// Ends FindForge.
    pub(super) fn quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    pub(super) fn modal_open(&self) -> bool {
        self.about_open
            || self.help_open
            || self.rename.is_some()
            || self.confirm_delete.is_some()
            || self.filter_dialog.is_some()
            || self.bookmark_dialog.is_some()
            || self.sort_open
            || self.integration.offer_open
    }

    fn handle_close(&mut self, ctx: &egui::Context) {
        if self.quick.open
            && !self.quitting
            && !self.screenshot_run
            && ctx.input(|i| i.viewport().close_requested())
        {
            // Alt+F4 in the popup closes the popup only.
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_quick(ctx, false);
            return;
        }
        if ctx.input(|i| i.viewport().close_requested())
            && !self.quitting
            && self.settings.close_to_tray
            && self.settings.tray_icon
            && self.desktop.is_some()
            && self.shot.is_none()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            desktop::hide_window(self.hwnd);
            self.save_window();
        }
        if self.hide_countdown > 1 {
            self.hide_countdown -= 1;
            ctx.request_repaint();
        } else if self.hide_countdown == 1 {
            self.hide_countdown = 0;
            if let Some(req) = self.pending_popup.take() {
                // Started for the popup: the window becomes the popup at once.
                self.quick.from_launch = true;
                self.open_quick_here(ctx, req);
                if !self.quick.open {
                    self.quick.from_launch = false;
                }
            } else if self.settings.tray_icon && self.desktop.is_some() {
                desktop::hide_window(self.hwnd);
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
        }
    }

    fn handle_screenshot(&mut self, ctx: &egui::Context) {
        let Some(shot) = &mut self.shot else { return };
        ctx.request_repaint();
        shot.frames += 1;
        if shot.frames == 1 {
            ctx.set_pixels_per_point(1.0);
        }
        if shot.frames == 3 {
            // Now that one point is one pixel, this gives an exact 1280 x 800
            // image (the popup: its default size).
            let size = if self.quick.open {
                let [w, h] = crate::integration::placement::DEFAULT_POPUP;
                vec2(w, h)
            } else {
                vec2(1280.0, 800.0)
            };
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        }
        let image = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            let [w, h] = image.size;
            if let Some(parent) = shot.path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let result = image::save_buffer(
                &shot.path,
                image.as_raw(),
                w as u32,
                h as u32,
                image::ColorType::Rgba8,
            );
            if let Err(e) = result {
                eprintln!("screenshot failed: {e}");
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            self.shot = None;
            return;
        }
        let busy = self.results.is_none()
            || self.status.busy
            || self.icons.pending() > 0
            || self.thumbs.pending() > 0
            || self.preview.loading();
        if !shot.requested && shot.frames > 40 && (!busy || shot.frames > 1500) {
            shot.requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
    }

    pub(super) fn taking_screenshot(&self) -> bool {
        self.shot.is_some()
    }

    /// Started with `--screenshot` (also after the picture is taken, while
    /// the window closes).
    pub(super) fn screenshot_run(&self) -> bool {
        self.screenshot_run
    }

    // ----------------------------------------------------------------------------------
    // Frame: header and navigation
    // ----------------------------------------------------------------------------------

    fn header(&mut self, ctx: &egui::Context) {
        let p = pal_ctx(ctx);
        egui::TopBottomPanel::top("header")
            .exact_height(64.0)
            .frame(Frame::new().fill(p.rail).inner_margin(Margin::symmetric(18, 0)))
            .show(ctx, |ui| {
                let full = ui.max_rect();
                ui.painter().hline(
                    full.x_range().expand(18.0),
                    full.bottom(),
                    Stroke::new(1.0_f32, p.border),
                );
                ui.horizontal_centered(|ui| {
                    // The sidebar: pinned open or folded to a strip.
                    let tip = if self.settings.sidebar_pinned {
                        "Unpin the sidebar (Ctrl+Shift+B)"
                    } else {
                        "Pin the sidebar (Ctrl+Shift+B)"
                    };
                    if widgets::icon_button(ui, Icon::MENU, tip).clicked() {
                        self.toggle_sidebar_pin();
                    }
                    ui.add_space(2.0);
                    // Brand
                    let (rect, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                    if let Some(logo) = &self.logo {
                        ui.painter().image(
                            logo.id(),
                            rect,
                            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    ui.add_space(2.0);
                    ui.label(RichText::new("FindForge").font(semibold(19.0)));
                    if self.demo {
                        widgets::badge(ui, "DEMO", p.info)
                            .on_hover_text("An invented index. Nothing on this PC is read or changed.");
                    }
                    ui.add_space(190.0 - ui.min_rect().width().min(190.0));
                    self.search_box(ui);
                    self.option_toggles(ui);

                    // Right side: rights and About
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::icon_button(ui, Icon::INFO, "About FindForge").clicked() {
                            self.about_open = true;
                        }
                        ui.add_space(4.0);
                        let fast = "With administrator rights, NTFS drives are indexed in seconds from the master file table and kept up to date from the change journal.";
                        if self.elevated {
                            widgets::badge(ui, &Icon::SHIELD.with("Administrator"), p.accent)
                                .on_hover_text(fast);
                        } else {
                            let b = widgets::ghost_button(ui, "Restart as administrator")
                                .on_hover_text(format!("{fast} Without them FindForge walks the folders (slower the first time) and watches them for changes."));
                            if b.clicked() {
                                self.restart_as_admin(ctx);
                            }
                        }
                    });
                });
            });
    }

    pub(super) fn restart_as_admin(&mut self, ctx: &egui::Context) {
        if self.demo {
            self.toast("Demo: nothing on this PC is changed.", false);
            return;
        }
        match sys::restart_as_admin("--restarted") {
            Ok(()) => {
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(e) => self.toast(e, true),
        }
    }

    /// Whether the suggestion list under the search box is showing.
    pub(super) fn assist_open(&self) -> bool {
        !self.assist.items.is_empty() || (self.assist.history && !self.history_items().is_empty())
    }

    /// The box has the keyboard (screenshots of the demo count as such: their
    /// window may not be the active one).
    fn assist_focus(&self) -> bool {
        self.search_has_focus || (self.demo && self.taking_screenshot() && !self.search.is_empty())
    }

    /// Recent searches for the list under the box.
    fn history_items(&self) -> Vec<String> {
        if !self.settings.keep_history {
            return Vec::new();
        }
        self.settings.history.iter().take(10).cloned().collect()
    }

    /// Closes the suggestions until the text changes (Esc, a click elsewhere).
    pub(super) fn dismiss_assist(&mut self) {
        self.assist.items.clear();
        self.assist.history = false;
        self.assist.dismissed_for = Some(self.search.clone());
    }

    /// Takes suggestion number `k`.
    fn accept_suggestion(&mut self, k: usize) {
        if self.assist.history {
            if let Some(h) = self.history_items().get(k) {
                self.search = h.clone();
                self.assist.set_caret = Some(self.search.chars().count());
            }
            self.assist.history = false;
            self.assist.items.clear();
            return;
        }
        let Some(sug) = self.assist.items.get(k).cloned() else {
            return;
        };
        let r = sug.replace.clone();
        if r.start <= r.end
            && r.end <= self.search.len()
            && self.search.is_char_boundary(r.start)
            && self.search.is_char_boundary(r.end)
        {
            self.search.replace_range(r.clone(), &sug.insert);
            let caret = r.start + sug.insert.len();
            self.assist.set_caret = Some(self.search[..caret].chars().count());
        }
        self.assist.items.clear();
        self.assist.selected = 0;
        self.tab = Tab::Search;
    }

    /// Extensions of the results on screen, for `ext:` suggestions.
    fn recent_exts(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for r in &self.row_cache.rows {
            if !r.is_dir && !r.ext.is_empty() && !v.contains(&r.ext) {
                v.push(r.ext.clone());
                if v.len() >= 6 {
                    break;
                }
            }
        }
        v
    }

    fn search_box(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let width = (ui.available_width() - 470.0).clamp(260.0, 620.0);
        let enabled = !self.modal_open();
        // Keys for the suggestion list, before the text box sees them.
        if self.assist_open() && self.search_has_focus && enabled {
            let n = if self.assist.history {
                self.history_items().len()
            } else {
                self.assist.items.len()
            };
            let (up, down, tab, enter) = ui.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
                    i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
                    i.consume_key(egui::Modifiers::NONE, Key::Tab),
                    i.consume_key(egui::Modifiers::NONE, Key::Enter),
                )
            });
            if n > 0 {
                if down {
                    self.assist.selected = (self.assist.selected + 1) % n;
                }
                if up {
                    self.assist.selected = (self.assist.selected + n - 1) % n;
                }
                if tab || enter {
                    let k = self.assist.selected.min(n - 1);
                    self.accept_suggestion(k);
                }
            }
        }
        let frame = Frame::new()
            .fill(if p.dark { p.card } else { p.bg })
            .stroke(Stroke::new(
                1.0_f32,
                if !self.checked.bad.is_empty() {
                    p.danger.gamma_multiply(0.8)
                } else if self.search_has_focus {
                    p.accent
                } else {
                    p.border
                },
            ))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 6));
        let bad: Vec<std::ops::Range<usize>> =
            self.checked.bad.iter().map(|b| b.0.clone()).collect();
        let colors = (p.text, p.accent, p.info, p.muted, p.danger);
        let out =
            frame.show(ui, |ui| {
                ui.set_width(width);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(Icon::SEARCH.glyph())
                            .size(15.0)
                            .color(p.faint),
                    );
                    let hint = match self.filter.as_deref() {
                        Some(f) => format!("Search in {f}"),
                        None => "Search every file and folder".to_string(),
                    };
                    let edit_width = ui.available_width() - 88.0;
                    // Operators in a soft colour, bad terms underlined in red
                    // (right-to-left text is drawn by bidi instead).
                    let mut layouter = |ui: &Ui, text: &str, wrap: f32| {
                        let job = highlight_job(text, &bad, wrap, colors);
                        ui.fonts(|f| f.layout_job(job))
                    };
                    let rtl = super::bidi::needs_native(&self.search);
                    let search = &mut self.search;
                    let mut output = ui
                        .add_enabled_ui(enabled, |ui| {
                            super::bidi::show_edit(ui, search, 16.0, p.text, |edit| {
                                let edit = edit
                                    .id(egui::Id::new("search-box"))
                                    .hint_text(RichText::new(hint).color(p.faint))
                                    .frame(false)
                                    .desired_width(edit_width)
                                    .font(regular(16.0));
                                if rtl {
                                    edit
                                } else {
                                    edit.layouter(&mut layouter)
                                }
                            })
                        })
                        .inner;
                    let resp = output.response.clone();
                    if self.focus_search && enabled {
                        resp.request_focus();
                        self.focus_search = false;
                        if self.select_search_text {
                            self.select_search_text = false;
                            let end = egui::text::CCursor::new(self.search.chars().count());
                            output.state.cursor.set_char_range(Some(
                                egui::text::CCursorRange::two(egui::text::CCursor::new(0), end),
                            ));
                            output.state.clone().store(ui.ctx(), resp.id);
                        }
                    }
                    if let Some(c) = self.assist.set_caret.take() {
                        resp.request_focus();
                        output
                            .state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::one(
                                egui::text::CCursor::new(c),
                            )));
                        output.state.clone().store(ui.ctx(), resp.id);
                    }
                    let gained = resp.gained_focus();
                    self.search_has_focus = resp.has_focus();
                    if resp.changed() {
                        self.tab = Tab::Search;
                    }
                    // The caret, as a byte offset, for the suggestions.
                    let caret_chars = output
                        .state
                        .cursor
                        .char_range()
                        .map(|r| r.primary.index)
                        .unwrap_or(self.search.chars().count());
                    let caret = self
                        .search
                        .char_indices()
                        .nth(caret_chars)
                        .map(|(i, _)| i)
                        .unwrap_or(self.search.len());
                    self.update_assist(caret, gained, ui.input(|i| i.key_pressed(Key::ArrowDown)));
                    if !self.search.is_empty() {
                        if widgets::icon_button(ui, Icon::CLOSE, "Clear (Esc)").clicked() {
                            self.search.clear();
                            self.focus_search = true;
                        }
                    } else {
                        ui.add_space(4.0);
                        ui.label(RichText::new("Ctrl+F").size(11.5).color(p.faint));
                        ui.add_space(4.0);
                    }
                    let hist = widgets::icon_button(ui, Icon::CHEVRON_DOWN, "Recent searches");
                    if hist.clicked() {
                        let open = !self.assist.history;
                        self.assist.items.clear();
                        self.assist.history = open;
                        self.assist.selected = 0;
                        self.assist.dismissed_for = None;
                        self.focus_search = true;
                    }
                });
            });
        self.assist_popup(ui, out.response.rect);
    }

    /// Works out the suggestions for the text and caret (when they change).
    fn update_assist(&mut self, caret: usize, gained_focus: bool, down: bool) {
        if !self.assist_focus() {
            return;
        }
        if self.assist.dismissed_for.as_deref() == Some(self.search.as_str()) {
            return;
        }
        self.assist.dismissed_for = None;
        if self.search.trim().is_empty() {
            self.assist.items.clear();
            if gained_focus || down {
                self.assist.history = true;
            }
            return;
        }
        if self.assist.history && self.assist.caret == caret {
            return;
        }
        self.assist.history = false;
        let text_changed = self.checked.key.split('\u{1}').next() != Some(self.search.as_str());
        if caret == self.assist.caret && !text_changed && !self.assist.items.is_empty() {
            return;
        }
        let items = crate::query::assist::suggest(&self.search, caret, &self.recent_exts());
        // Nothing to add when the only suggestion is what is typed already.
        let useless = items.len() == 1
            && self.search.get(items[0].replace.clone()) == Some(items[0].insert.as_str());
        self.assist.items = if useless { Vec::new() } else { items };
        if caret != self.assist.caret {
            self.assist.selected = 0;
        }
        self.assist.selected = self
            .assist
            .selected
            .min(self.assist.items.len().saturating_sub(1));
        self.assist.caret = caret;
    }

    /// The list of suggestions (or recent searches) under the search box.
    fn assist_popup(&mut self, ui: &mut Ui, rect: Rect) {
        if !self.assist_open() || !self.assist_focus() && !self.assist.history {
            return;
        }
        let p = pal(ui);
        let history = self.assist.history;
        let rows: Vec<(String, String)> = if history {
            self.history_items()
                .into_iter()
                .map(|h| (h, String::new()))
                .collect()
        } else {
            self.assist
                .items
                .iter()
                .map(|s| (s.label.clone(), s.detail.clone()))
                .collect()
        };
        let mut picked: Option<usize> = None;
        let mut clear_history = false;
        let selected = self.assist.selected;
        let area = egui::Area::new(egui::Id::new("assist-popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.left_bottom() + vec2(0.0, 4.0))
            .show(ui.ctx(), |ui| {
                Frame::new()
                    .fill(p.card)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(6))
                    .show(ui, |ui| {
                        ui.set_width(rect.width().max(380.0) - 12.0);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if history {
                            ui.label(RichText::new("  Recent searches").size(12.0).color(p.faint));
                        }
                        for (k, (label, detail)) in rows.iter().enumerate() {
                            let (r, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 30.0),
                                Sense::click(),
                            );
                            if k == selected || resp.hovered() {
                                ui.painter().rect_filled(
                                    r,
                                    CornerRadius::same(7),
                                    if k == selected { p.selected } else { p.hover },
                                );
                            }
                            let icon = if history { Icon::HISTORY } else { Icon::SEARCH };
                            ui.painter().text(
                                r.left_center() + vec2(14.0, 0.0),
                                Align2::CENTER_CENTER,
                                icon.glyph(),
                                regular(13.0),
                                p.faint,
                            );
                            let label_w = if detail.is_empty() {
                                r.width() - 40.0
                            } else {
                                170.0
                            };
                            widgets::text_in(
                                ui,
                                Rect::from_min_size(
                                    r.min + vec2(30.0, 0.0),
                                    vec2(label_w, r.height()),
                                ),
                                label,
                                egui::FontId::monospace(13.5),
                                if history { p.text } else { p.accent },
                            );
                            if !detail.is_empty() {
                                widgets::text_in(
                                    ui,
                                    Rect::from_min_max(
                                        r.min + vec2(30.0 + label_w + 8.0, 0.0),
                                        r.max - vec2(8.0, 0.0),
                                    ),
                                    detail,
                                    regular(12.5),
                                    p.muted,
                                );
                            }
                            if resp.clicked() {
                                picked = Some(k);
                            }
                        }
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(if history {
                                    "  ↑ ↓ to choose, Enter to search"
                                } else {
                                    "  ↑ ↓ to choose, Tab or Enter to complete, Esc to close"
                                })
                                .size(11.5)
                                .color(p.faint),
                            );
                            if history {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Clear history")
                                                    .size(12.0)
                                                    .color(p.accent),
                                            )
                                            .frame(false),
                                        )
                                        .clicked()
                                    {
                                        clear_history = true;
                                    }
                                });
                            }
                        });
                    });
            });
        if let Some(k) = picked {
            self.accept_suggestion(k);
            self.focus_search = true;
        } else if clear_history {
            self.settings.history.clear();
            self.save_settings();
            self.assist.history = false;
        } else if ui.input(|i| i.pointer.any_click())
            && !area
                .response
                .rect
                .contains(ui.input(|i| i.pointer.interact_pos()).unwrap_or_default())
            && !rect.contains(ui.input(|i| i.pointer.interact_pos()).unwrap_or_default())
        {
            self.dismiss_assist();
        }
    }

    /// Match case / whole word / path / regex switches next to the search box.
    fn option_toggles(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        ui.add_space(2.0);
        let mut changed = false;
        let mut toggle = |ui: &mut Ui, label: &str, tip: &str, value: &mut bool| {
            let (fill, fg, stroke) = if *value {
                (
                    p.accent.gamma_multiply(0.16),
                    p.accent,
                    Stroke::new(1.0_f32, p.accent.gamma_multiply(0.6)),
                )
            } else {
                (
                    Color32::TRANSPARENT,
                    p.muted,
                    Stroke::new(1.0_f32, p.border),
                )
            };
            let b = egui::Button::new(RichText::new(label).font(semibold(12.5)).color(fg))
                .fill(fill)
                .stroke(stroke)
                .corner_radius(CornerRadius::same(8))
                .min_size(vec2(34.0, 32.0));
            let prev = ui.spacing().button_padding;
            ui.spacing_mut().button_padding = vec2(6.0, 4.0);
            let r = ui.add(b).on_hover_text(tip);
            ui.spacing_mut().button_padding = prev;
            if r.clicked() {
                *value = !*value;
                changed = true;
            }
        };
        ui.spacing_mut().item_spacing.x = 4.0;
        toggle(ui, "Aa", "Match case", &mut self.settings.match_case);
        toggle(ui, "W", "Whole words only", &mut self.settings.whole_word);
        toggle(
            ui,
            "\\",
            "Match the full path, not just the name",
            &mut self.settings.match_path,
        );
        toggle(ui, ".*", "Regular expression", &mut self.settings.regex);
        ui.spacing_mut().item_spacing.x = 8.0;
        if widgets::icon_button(ui, Icon::HELP, "Search syntax").clicked() {
            self.help_open = true;
        }
        if changed {
            self.save_settings();
            self.focus_search = true;
        }
    }

    /// Pins or unpins the navigation sidebar (Ctrl+Shift+B, the header
    /// button, the View menu, the pin on the sidebar). Remembered.
    pub(super) fn toggle_sidebar_pin(&mut self) {
        self.settings.sidebar_pinned = !self.settings.sidebar_pinned;
        self.rail_flyout = false;
        self.rail_hover_since = None;
        self.rail_away_since = None;
        self.rail_hold = true;
        self.save_settings();
    }

    /// The navigation sidebar: pinned, the full 208-point rail; unpinned, a
    /// thin strip of icons that slides the full rail out over the results
    /// on hover (after a short pause) or a click, and folds it away again
    /// when the mouse leaves.
    fn rail(&mut self, ctx: &egui::Context) {
        let p = pal_ctx(ctx);
        let pinned = self.settings.sidebar_pinned;
        let (width, margin) = if pinned {
            (RAIL_W, Margin::symmetric(10, 14))
        } else {
            (STRIP_W, Margin::symmetric(6, 14))
        };
        let panel = egui::SidePanel::left("rail")
            .exact_width(width)
            .resizable(false)
            .frame(Frame::new().fill(p.rail).inner_margin(margin))
            .show(ctx, |ui| {
                let full = ui.max_rect();
                ui.painter().vline(
                    full.right() + margin.right as f32,
                    full.y_range().expand(14.0),
                    Stroke::new(1.0_f32, p.border),
                );
                self.rail_contents(ui, !pinned)
            });
        let open_now = panel.inner;
        if pinned {
            self.rail_flyout = false;
            return;
        }
        let strip = panel.response.rect;
        let now = ctx.input(|i| i.time);
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        let over_strip = pointer.is_some_and(|q| strip.contains(q));
        if open_now {
            self.rail_flyout = true;
        }
        // Hovering the strip for a moment slides the rail out (not right
        // after a click on the strip, nor while a menu or dialog is up).
        if !self.rail_flyout && over_strip && !self.rail_hold && !self.modal_open() {
            let since = *self.rail_hover_since.get_or_insert(now);
            if now - since >= RAIL_HOVER_DELAY {
                self.rail_flyout = true;
            } else {
                ctx.request_repaint_after(Duration::from_millis(60));
            }
        } else if !over_strip {
            self.rail_hover_since = None;
            if !self.rail_flyout {
                self.rail_hold = false;
            }
        }
        let t =
            ctx.animate_bool_with_time(egui::Id::new("rail-flyout-anim"), self.rail_flyout, 0.14);
        if t <= 0.0 {
            return;
        }
        let x = strip.left() - (1.0 - t) * RAIL_W;
        let area = egui::Area::new(egui::Id::new("rail-flyout"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(x, strip.top()))
            .constrain(false)
            .interactable(true)
            .show(ctx, |ui| {
                let shadow = egui::Shadow {
                    offset: [6, 0],
                    blur: 18,
                    spread: 0,
                    color: Color32::from_black_alpha(if p.dark { 110 } else { 40 }),
                };
                Frame::new()
                    .fill(p.rail)
                    .shadow(shadow)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .inner_margin(Margin::symmetric(10, 14))
                    .show(ui, |ui| {
                        let inner = vec2(RAIL_W - 22.0, strip.height() - 30.0);
                        ui.set_min_size(inner);
                        ui.set_max_size(inner);
                        self.rail_contents(ui, false)
                    })
                    .inner
            });
        let flyout = area.response.rect;
        if area.inner {
            // A page was picked or the rail was pinned: fold away.
            self.rail_flyout = false;
            self.rail_hold = true;
        }
        let inside = pointer.is_some_and(|q| flyout.contains(q) || strip.contains(q));
        let keep = self.taking_screenshot()
            || ctx.is_context_menu_open()
            || ctx.memory(|m| m.any_popup_open());
        if self.rail_flyout && !inside && !keep {
            let since = *self.rail_away_since.get_or_insert(now);
            if now - since >= RAIL_LEAVE_DELAY {
                self.rail_flyout = false;
            } else {
                ctx.request_repaint_after(Duration::from_millis(60));
            }
        } else {
            self.rail_away_since = None;
        }
    }

    /// The pages, the index state and the version. `compact`: icons only
    /// (the unpinned strip). Returns true when the user picked a page, or
    /// asked for the full rail (compact) / pinned it (in the fly-out).
    fn rail_contents(&mut self, ui: &mut Ui, compact: bool) -> bool {
        let p = pal(ui);
        let mut done = false;
        ui.spacing_mut().item_spacing.y = 4.0;
        let items: [(Tab, Icon, &str, Option<usize>); 5] = [
            (Tab::Search, Icon::SEARCH, "Search", None),
            (
                Tab::Bookmarks,
                Icon::STAR,
                "Bookmarks",
                Some(self.settings.bookmarks.len()),
            ),
            (
                Tab::History,
                Icon::HISTORY,
                "History",
                Some(self.settings.history.len()),
            ),
            (
                Tab::Index,
                Icon::DATABASE,
                "Index",
                Some(self.status.volumes.len()),
            ),
            (Tab::Settings, Icon::SETTINGS, "Settings", None),
        ];
        for (tab, icon, label, count) in items {
            if tab == Tab::Settings {
                ui.add_space(8.0);
                widgets::divider(ui);
                ui.add_space(8.0);
            }
            let active = self.tab == tab;
            let (rect, resp) =
                ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
            if active {
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(9), p.selected);
                let bar = Rect::from_min_size(rect.left_center() - vec2(0.0, 9.0), vec2(3.0, 18.0));
                ui.painter()
                    .rect_filled(bar, CornerRadius::same(2), p.accent);
            } else if resp.hovered() {
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(9), p.hover);
            }
            let fg = if active { p.text } else { p.muted };
            let icon_at = if compact {
                rect.center()
            } else {
                rect.left_center() + vec2(24.0, 0.0)
            };
            ui.painter().text(
                icon_at,
                Align2::CENTER_CENTER,
                if icon.glyph().is_empty() && compact {
                    &label[..1]
                } else {
                    icon.glyph()
                },
                regular(16.0),
                if active { p.accent } else { fg },
            );
            if !compact {
                ui.painter().text(
                    rect.left_center() + vec2(46.0, -1.0),
                    Align2::LEFT_CENTER,
                    label,
                    if active {
                        semibold(14.5)
                    } else {
                        regular(14.5)
                    },
                    fg,
                );
                if let Some(n) = count {
                    ui.painter().text(
                        rect.right_center() - vec2(12.0, 1.0),
                        Align2::RIGHT_CENTER,
                        n.to_string(),
                        regular(12.5),
                        p.faint,
                    );
                }
            }
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                self.tab = tab;
                if tab == Tab::Search {
                    self.focus_search = true;
                }
                if compact {
                    // A click on the strip goes straight to the page.
                    self.rail_hold = true;
                } else {
                    done = true;
                }
            }
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.add_space(2.0);
            let pinned = self.settings.sidebar_pinned;
            let (pin_icon, pin_tip) = if pinned {
                (
                    Icon::UNPIN,
                    "Unpin the sidebar: fold it to a strip of icons (Ctrl+Shift+B)",
                )
            } else {
                (Icon::PIN, "Pin the sidebar open (Ctrl+Shift+B)")
            };
            if compact {
                let (text, color, spin) = index_summary(&self.status, p.ok, p.warn, p.muted);
                ui.vertical_centered(|ui| {
                    if widgets::icon_button(ui, pin_icon, pin_tip).clicked() {
                        self.toggle_sidebar_pin();
                    }
                    if widgets::icon_button(ui, Icon::CHEVRON_RIGHT, "Show the sidebar").clicked() {
                        done = true;
                    }
                    ui.add_space(4.0);
                    if spin {
                        ui.add(egui::Spinner::new().size(12.0).color(p.accent))
                            .on_hover_text(text);
                    } else {
                        let (dot, r) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                        ui.painter().circle_filled(dot.center(), 4.0, color);
                        r.on_hover_text(text);
                    }
                });
                return;
            }
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(
                    RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                        .size(12.0)
                        .color(p.faint),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::icon_button(ui, pin_icon, pin_tip).clicked() {
                        self.toggle_sidebar_pin();
                        done = true;
                    }
                });
            });
            // Index state at a glance.
            ui.add_space(2.0);
            let (text, color, spin) = index_summary(&self.status, p.ok, p.warn, p.muted);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                if spin {
                    ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                } else {
                    let (dot, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4.0, color);
                }
                ui.label(RichText::new(text).size(12.0).color(p.muted));
            });
        });
        done
    }

    // ----------------------------------------------------------------------------------
    // Keyboard
    // ----------------------------------------------------------------------------------

    fn handle_keys(&mut self, ctx: &egui::Context) {
        let (find, escape, f5) = ctx.input(|i| {
            (
                (i.modifiers.command && i.key_pressed(Key::F)) || i.key_pressed(Key::F3),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::F5),
            )
        });
        let sidebar = ctx.input(|i| {
            i.modifiers.command && i.modifiers.shift && !i.modifiers.alt && i.key_pressed(Key::B)
        });
        if sidebar && !self.modal_open() {
            self.toggle_sidebar_pin();
        }
        if find && !self.modal_open() {
            self.tab = Tab::Search;
            self.focus_search = true;
            self.select_search_text = true;
        }
        if f5 && !self.modal_open() {
            if self.demo {
                self.toast("Demo: the invented index never changes.", false);
            } else {
                self.engine.rescan(None);
                self.toast("Rescanning…", false);
            }
        }
        if escape {
            self.pending_enter = None;
        }
        if escape && self.search_has_focus && self.assist_open() && !self.modal_open() {
            // Esc first closes the suggestions.
            self.dismiss_assist();
        } else if escape && ctx.memory(|m| m.any_popup_open()) {
            // An open list or the Size popup: egui closes it.
        } else if escape {
            if self.demo_menu.is_some() {
                self.demo_menu = None;
            } else if self.rail_flyout {
                self.rail_flyout = false;
                self.rail_hold = true;
            } else if self.rename.is_some() {
                self.rename = None;
            } else if self.confirm_delete.is_some() {
                self.confirm_delete = None;
            } else if self.filter_dialog.is_some() {
                self.filter_dialog = None;
            } else if self.bookmark_dialog.is_some() {
                self.bookmark_dialog = None;
            } else if self.sort_open {
                self.sort_open = false;
            } else if self.integration.offer_open {
                // Closes itself and notes the answer.
            } else if self.about_open {
                self.about_open = false;
            } else if self.help_open {
                self.help_open = false;
            } else if self.history_open {
                self.history_open = false;
            } else if self.columns_open {
                self.columns_open = false;
            } else if self.tab != Tab::Search {
                self.tab = Tab::Search;
                self.focus_search = true;
            } else if !self.selected.is_empty() && !self.search_has_focus {
                self.selected.clear();
            } else if !self.search.is_empty() {
                self.search.clear();
                self.focus_search = true;
            } else if self.filter.is_some() {
                self.filter = None;
            }
        }
        if self.tab == Tab::Search && !self.modal_open() {
            self.results_keys(ctx);
        }
    }

    // ----------------------------------------------------------------------------------
    // Dialogs and toasts
    // ----------------------------------------------------------------------------------

    fn about_dialog(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }
        let p = pal_ctx(ctx);
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("about"))
            .frame(
                Frame::new()
                    .fill(p.card)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin::same(28)),
            )
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(84.0, 84.0), Sense::hover());
                    if let Some(logo) = &self.logo {
                        ui.painter().image(
                            logo.id(),
                            rect,
                            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new("FindForge").font(semibold(26.0)));
                    ui.label(
                        RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                            .color(p.muted),
                    );
                    ui.add_space(10.0);
                    ui.label("Every file name on your drives, found as you type.");
                    ui.add_space(10.0);
                    ui.label(RichText::new("Developed by Zheer Khalid").font(semibold(15.0)));
                    ui.add_space(2.0);
                    ui.hyperlink_to(
                        RichText::new("zheer.dev").color(p.accent),
                        "https://zheer.dev",
                    );
                    ui.hyperlink_to(
                        RichText::new("github.com/zheerkhalid/findforge").color(p.accent),
                        "https://github.com/zheerkhalid/findforge",
                    );
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("Free and open source under the MIT License.")
                            .size(12.0)
                            .color(p.faint),
                    );
                    ui.add_space(14.0);
                    if widgets::primary_button(ui, "Close", true).clicked() {
                        close = true;
                    }
                });
            });
        if close || modal.should_close() {
            self.about_open = false;
        }
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        self.toasts
            .retain(|t| t.born.elapsed().as_secs_f32() < if t.error { 8.0 } else { 3.5 });
        if self.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        let p = pal_ctx(ctx);
        egui::Area::new(egui::Id::new("toasts"))
            .anchor(Align2::RIGHT_BOTTOM, vec2(-18.0, -46.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
                    for t in self.toasts.iter().rev().take(4) {
                        let color = if t.error { p.danger } else { p.accent };
                        Frame::new()
                            .fill(p.card)
                            .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.7)))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(14, 10))
                            .show(ui, |ui| {
                                ui.set_max_width(420.0);
                                ui.horizontal(|ui| {
                                    let icon = if t.error { Icon::ERROR } else { Icon::DONE };
                                    ui.label(RichText::new(icon.glyph()).color(color));
                                    if super::bidi::needs_native(&t.text) {
                                        // One joined line (a renamed Kurdish file…).
                                        super::bidi::label(ui, &t.text, 14.0, false, p.text);
                                    } else {
                                        ui.add(egui::Label::new(t.text.as_str()).wrap());
                                    }
                                });
                            });
                    }
                });
            });
    }

    /// The standard page header: title, subtitle and right-aligned actions.
    pub(super) fn page_header(
        ui: &mut Ui,
        title: &str,
        subtitle: &str,
        actions: impl FnOnce(&mut Ui),
    ) {
        let p = pal(ui);
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 52.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(title).font(semibold(24.0)));
                    ui.label(RichText::new(subtitle).color(p.muted));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), actions);
            },
        );
        ui.add_space(6.0);
    }

    /// Adds the current search to the bookmarks (after asking for a name).
    pub(super) fn bookmark_current(&mut self) {
        let query = self.search.trim().to_string();
        if query.is_empty() && self.filter.is_none() {
            self.toast("Type a search first, then bookmark it.", false);
            return;
        }
        let name = if query.is_empty() {
            self.filter.clone().unwrap_or_default()
        } else {
            query.clone()
        };
        self.bookmark_dialog = Some(BookmarkDialog {
            index: None,
            name,
            query,
            filter: self.filter.clone(),
        });
    }

    pub(super) fn run_bookmark(&mut self, b: &Bookmark) {
        self.search = b.query.clone();
        self.filter = b
            .filter
            .clone()
            .filter(|f| self.all_filters().iter().any(|x| &x.name == f));
        self.tab = Tab::Search;
        self.focus_search = true;
    }
}

/// The search text laid out with operators in soft colours and bad terms
/// underlined. `colors` = (text, operator, value, logic, error).
fn highlight_job(
    text: &str,
    bad: &[std::ops::Range<usize>],
    wrap: f32,
    colors: (Color32, Color32, Color32, Color32, Color32),
) -> egui::text::LayoutJob {
    use crate::query::assist::{highlight, Tok};
    use egui::text::{LayoutJob, TextFormat};
    let (plain, op, value, logic, error) = colors;
    let font = regular(16.0);
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap;
    if text.is_empty() {
        return job;
    }
    // Colour per byte, then runs.
    let mut color = vec![plain; text.len()];
    let mut under = vec![false; text.len()];
    for (r, t) in highlight(text) {
        if r.end <= text.len() {
            let c = match t {
                Tok::Operator => op,
                Tok::Value => value,
                Tok::Logic => logic,
                Tok::Quoted => plain,
            };
            for b in r {
                color[b] = c;
            }
        }
    }
    for r in bad {
        if r.end <= text.len() {
            for b in r.clone() {
                under[b] = true;
                color[b] = error;
            }
        }
    }
    let mut start = 0;
    let bounds: Vec<usize> = text
        .char_indices()
        .map(|(i, _)| i)
        .skip(1)
        .chain(std::iter::once(text.len()))
        .collect();
    for &end in &bounds {
        let next_differs =
            end == text.len() || color[end] != color[start] || under[end] != under[start];
        if next_differs {
            job.append(
                &text[start..end],
                0.0,
                TextFormat {
                    font_id: font.clone(),
                    color: color[start],
                    underline: if under[start] {
                        Stroke::new(1.5_f32, error)
                    } else {
                        Stroke::NONE
                    },
                    ..Default::default()
                },
            );
            start = end;
        }
    }
    job
}

/// The current time, for checking dates in search terms.
fn query_now() -> crate::query::Now {
    crate::query::Now {
        unix: sys::now_unix() as i64,
        utc_offset_secs: sys::local_utc_offset(),
    }
}

/// Whether a search reads file contents (`content:`).
fn reads_content(s: &Submitted) -> bool {
    let has = |t: &str| t.to_ascii_lowercase().contains("content:");
    has(&s.text) || s.filter.as_deref().is_some_and(has)
}

/// Whether a search reads files (contents, or ratings to filter or sort
/// by), which can be slow.
fn looks_inside_files(s: &Submitted) -> bool {
    let rating = |t: &str| {
        let t = t.to_ascii_lowercase();
        t.contains("rating:") || t.contains("rated:") || t.contains("stars:")
    };
    reads_content(s)
        || s.sort == SortKey::Rating
        || s.then_by.iter().any(|l| l.key == SortKey::Rating)
        || rating(&s.text)
        || s.filter.as_deref().is_some_and(rating)
}

/// One line about the state of the index: `(text, colour, busy)`.
pub(super) fn index_summary(
    status: &EngineStatus,
    ok: Color32,
    warn: Color32,
    idle: Color32,
) -> (String, Color32, bool) {
    if let Some(v) = status.volumes.iter().find_map(|v| match &v.state {
        VolState::Scanning { found } => Some(format!(
            "Indexing {} {}",
            v.root,
            crate::util::fmt_count(*found)
        )),
        VolState::Loading => Some(format!("Loading {}", v.root)),
        _ => None,
    }) {
        return (v, warn, true);
    }
    if status.volumes.is_empty() {
        return ("Nothing indexed".into(), idle, false);
    }
    if status.volumes.iter().any(|v| v.refreshing) {
        return ("Refreshing the index".into(), ok, true);
    }
    if status
        .volumes
        .iter()
        .any(|v| matches!(v.state, VolState::Failed(_)))
    {
        return ("A drive could not be indexed".into(), warn, false);
    }
    if status.volumes.iter().all(|v| v.live) {
        ("Index is live".into(), ok, false)
    } else {
        ("Index ready".into(), idle, false)
    }
}

/// Settings for the demo: invented bookmarks, history and a filter.
fn demo_settings() -> Settings {
    let mut s = Settings::default();
    s.history = [
        "report",
        "ext:mp3;flac size:>20mb",
        "holiday *.jpg dm:lastyear",
        "invoice 2026 !draft",
        "parent:C:\\Users\\Alex\\Downloads size:>100mb",
        "\"annual report\"",
        "dupe: ext:pdf",
        "regex:^IMG_\\d{4}\\.cr3$",
        "budget|forecast ext:xlsx",
        "empty:",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    s.bookmarks = vec![
        Bookmark {
            name: "Large videos".into(),
            query: "size:>1gb".into(),
            filter: Some("Video".into()),
        },
        Bookmark {
            name: "Changed today".into(),
            query: "dm:today".into(),
            filter: None,
        },
        Bookmark {
            name: "Reports of 2026".into(),
            query: "report 2026 ext:pdf;docx;xlsx".into(),
            filter: None,
        },
        Bookmark {
            name: "Duplicate photos".into(),
            query: "dupe:".into(),
            filter: Some("Pictures".into()),
        },
        Bookmark {
            name: "Empty folders".into(),
            query: "empty:".into(),
            filter: None,
        },
        Bookmark {
            name: "Old installers in Downloads".into(),
            query: "downloads\\ ext:exe;msi dm:<2026".into(),
            filter: None,
        },
    ];
    s.user_filters = vec![
        FilterDef {
            name: "Source code".into(),
            query: "ext:rs;ts;tsx;py;css;js;json".into(),
        },
        FilterDef {
            name: "Huge files".into(),
            query: "size:>1gb".into(),
        },
    ];
    s.exclude_names = vec!["node_modules".into(), "*.tmp".into()];
    s.exclude_folders = vec!["C:\\Windows\\Temp".into()];
    s.tray_icon = true;
    s.hotkey_enabled = true;
    // Newest first shows a nice mix of kinds in the demo.
    s.sort_key = "modified".into();
    s.sort_ascending = false;
    s
}

/// Largest selection that is kept (by path) when a drive is scanned again.
const KEEP_PATHS: usize = 500;

/// What [`App::keep_paths`] compares: cursor and anchor item, how many are
/// selected and which, and the epoch of the results (a rename changes paths).
type KeptKey = (Option<Hit>, Option<Hit>, usize, u64, u64);

/// The selection by path; see [`App::keep_paths`].
#[derive(Default)]
struct Kept {
    key: Option<KeptKey>,
    cursor: Option<String>,
    anchor: Option<String>,
    selected: Vec<String>,
}

/// Enter pressed while the results may still belong to an earlier text.
pub(super) struct PendingEnter {
    pub at: Instant,
    /// The text of the box after the key press (known one frame later).
    pub text: Option<String>,
    pub modifiers: egui::Modifiers,
}

impl PendingEnter {
    pub fn new(modifiers: egui::Modifiers) -> PendingEnter {
        PendingEnter {
            at: Instant::now(),
            text: None,
            modifiers,
        }
    }

    /// Whether the key press still counts: not for long, and not after more
    /// was typed.
    pub fn holds(&mut self, text: &str) -> bool {
        self.holds_after(text, self.at.elapsed())
    }

    fn holds_after(&mut self, text: &str, waited: Duration) -> bool {
        let same = self.text.get_or_insert_with(|| text.to_string()) == text;
        same && waited < Duration::from_secs(3)
    }
}

/// Where `hit` is in `hits`, looking around `near` first.
pub(super) fn position_of(hits: &[Hit], hit: Hit, near: usize) -> Option<usize> {
    let lo = near.saturating_sub(2000).min(hits.len());
    let hi = near.saturating_add(2000).min(hits.len());
    hits[lo..hi]
        .iter()
        .position(|h| *h == hit)
        .map(|p| p + lo)
        .or_else(|| hits.iter().position(|h| *h == hit))
}

/// Takes items out of the selection that are not in the list any more.
fn keep_present(selected: &mut HashSet<Hit>, hits: &[Hit]) {
    use rayon::prelude::*;
    if selected.is_empty() {
        return;
    }
    let present: Vec<Hit> = hits
        .par_iter()
        .copied()
        .filter(|h| selected.contains(h))
        .collect();
    if present.len() != selected.len() {
        *selected = present.into_iter().collect();
    }
}

/// What a demo screenshot wants selected once results are in.
pub(super) enum DemoSelect {
    Rows(Vec<usize>),
    /// Select these rows and open the right-click menu by the first.
    Menu(Vec<usize>),
    Rename(usize),
    Delete(Vec<usize>),
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.status = self.engine.status();
        self.drain_messages(ctx);
        self.thumbs.drain(ctx);
        if !self.demo {
            let (paths, overflow) = self.engine.take_changed();
            if overflow {
                self.thumbs.clear();
                self.preview.forget();
            } else if !paths.is_empty() {
                for p in &paths {
                    self.thumbs.invalidate(p);
                    self.preview.forget_path(p);
                }
            }
        }
        self.watch_window(ctx);
        if self
            .view_dirty_at
            .is_some_and(|t| t.elapsed() > Duration::from_millis(600))
        {
            self.view_dirty_at = None;
            self.save_settings();
        } else if self.view_dirty_at.is_some() {
            ctx.request_repaint_after(Duration::from_millis(650));
        }
        self.handle_close(ctx);
        self.handle_screenshot(ctx);
        if crate::integration::popup_win::is_active() && !self.quick.open {
            // The window became the popup on another thread and its event is
            // still on the way: draw the popup, never the main window, in it.
            self.quick.begin();
        }
        if self.quick.open {
            self.quick_ui(ctx);
            self.toasts_ui(ctx);
            return;
        }
        self.drive_search(ctx);
        self.handle_keys(ctx);

        self.header(ctx);
        self.rail(ctx);

        let p = pal_ctx(ctx);
        match self.tab {
            Tab::Search => self.search_view(ctx),
            _ => {
                egui::CentralPanel::default()
                    .frame(
                        Frame::new()
                            .fill(p.bg)
                            .inner_margin(Margin::symmetric(24, 18)),
                    )
                    .show(ctx, |ui| match self.tab {
                        Tab::Bookmarks => self.bookmarks_ui(ui),
                        Tab::History => self.history_ui(ui),
                        Tab::Index => self.index_ui(ui),
                        _ => self.settings_ui(ui),
                    });
            }
        }

        if self.tab == Tab::Search {
            self.demo_menu_ui(ctx);
        }
        self.dialogs(ctx);
        self.about_dialog(ctx);
        self.integration_offer(ctx);
        self.toasts_ui(ctx);
        if self.status.busy || self.engine.rating_progress().is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // Screenshots must not depend on where the mouse happens to be:
        // no hover highlights, no tooltips.
        if self.shot.is_some() {
            raw_input.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::PointerMoved(_)
                        | egui::Event::MouseMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::MouseWheel { .. }
                )
            });
            raw_input.events.push(egui::Event::PointerGone);
        }
        // A drag-out or a shell menu ran its own message loop and swallowed
        // the mouse-up: tell egui that the button is no longer down.
        if self.release_pointer {
            self.release_pointer = false;
            raw_input.events.push(egui::Event::PointerGone);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.view_dirty_at.take().is_some() {
            self.save_settings();
        }
        self.save_window();
        self.desktop = None;
        self.engine.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(slots: std::ops::Range<u32>) -> Vec<Hit> {
        slots
            .map(|slot| Hit {
                vol: 0,
                slot,
                gen: 0,
            })
            .collect()
    }

    /// 1.4 bug: with more than 50 000 items selected, a new search that found
    /// fewer selected everything it found, so Del meant files never chosen.
    #[test]
    fn a_large_selection_never_grows_onto_other_files() {
        let mut selected: HashSet<Hit> = hits(0..60_000).into_iter().collect();
        keep_present(&mut selected, &hits(59_990..60_050));
        let mut left: Vec<u32> = selected.iter().map(|h| h.slot).collect();
        left.sort();
        assert_eq!(left, (59_990..60_000).collect::<Vec<u32>>());
        keep_present(&mut selected, &hits(0..5));
        assert!(selected.is_empty());
    }

    #[test]
    fn items_are_found_near_and_far() {
        let list = hits(0..10_000);
        assert_eq!(position_of(&list, list[9_000], 10), Some(9_000));
        assert_eq!(position_of(&list, list[3], usize::MAX), Some(3));
        assert_eq!(position_of(&list[..5], list[7], 3), None);
        assert_eq!(position_of(&[], list[7], 3), None);
    }

    #[test]
    fn enter_counts_until_more_is_typed() {
        let mut e = PendingEnter::new(egui::Modifiers::NONE);
        assert!(e.holds("report") && e.holds("report"));
        assert!(!e.holds("reports"));
        assert!(!e.holds_after("report", Duration::from_secs(4)));
    }
}
