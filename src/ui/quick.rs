//! The quick search popup: a small window next to the taskbar with a search
//! box, kind tabs and a result list. It searches the same index as the main
//! window, on a search thread of its own, so the main window's search and
//! results stay as they were.

use super::app::{App, Msg, Tab};
use super::icons;
use super::theme::{pal, pal_ctx, regular, semibold, Icon};
use super::widgets;
use crate::desktop::{self, PopupOpened};
use crate::engine::{Row, SearchRequest, SearchResults};
use crate::integration::launcher::{self, PopupRequest};
use crate::integration::placement::{self, Edge};
use crate::integration::{explorer, popup_win};
use crate::query::{self, SortKey};
use crate::{shell, util};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, Frame, Key, Margin, Rect,
    RichText, Sense, Stroke, Ui,
};
use std::time::{Duration, Instant};

/// The tabs: label, filter term, and the main window's filter of the same
/// kind (for "Open in FindForge").
pub(super) const TABS: [(&str, Option<&str>, Option<&str>); 8] = [
    ("All", None, None),
    ("Files", Some("type:file"), None),
    ("Folders", Some("type:folder"), Some("Folders")),
    ("Documents", Some("type:document"), Some("Documents")),
    ("Pictures", Some("type:picture"), Some("Pictures")),
    ("Videos", Some("type:video"), Some("Video")),
    ("Audio", Some("type:audio"), Some("Audio")),
    ("Programs", Some("type:executable"), Some("Executables")),
];

const ROW_H: f32 = 46.0;

/// What was last sent to the popup's search thread.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Sent {
    text: String,
    filter: Option<String>,
}

/// An active resize: the window's rectangle and the mouse when it started.
#[derive(Clone, Copy, Debug)]
struct Resize {
    start: placement::PxRect,
    scale: f32,
    /// The mouse on screen (pixels) when the drag started.
    pointer: (i32, i32),
}

/// State of the popup.
pub(super) struct Quick {
    /// The popup is on screen (the window is the popup, or a screenshot of
    /// it is being made).
    pub open: bool,
    pub text: String,
    pub tab: usize,
    /// Search only in this folder.
    pub scope: Option<String>,
    /// Waiting for the folder of this File Explorer window.
    scope_lookup: Option<u64>,
    lookups: u64,
    results: Option<SearchResults>,
    rows: (u64, usize, Vec<Row>),
    next_id: u64,
    sent: Option<Sent>,
    sent_epoch: u64,
    sent_layout: u64,
    last_sent: Instant,
    pub cursor: usize,
    /// The file the cursor is on (to stay on it when the list changes).
    on: Option<(crate::index::Hit, String)>,
    /// Enter waits for the results of the text in the box.
    pending_enter: Option<super::app::PendingEnter>,
    scroll_to_cursor: bool,
    focus: bool,
    was_focused: bool,
    opened_at: Instant,
    /// Told the take-over of Windows search that the box has the keyboard.
    ready_sent: bool,
    /// Opened by `--popup` when FindForge was not running: FindForge ends
    /// with the popup unless something else keeps it running.
    pub from_launch: bool,
    resize: Option<Resize>,
    /// The taskbar side the popup sits against.
    edge: Edge,
}

impl Default for Quick {
    fn default() -> Self {
        Quick {
            open: false,
            text: String::new(),
            tab: 0,
            scope: None,
            scope_lookup: None,
            lookups: 0,
            results: None,
            rows: (u64::MAX, 0, Vec::new()),
            next_id: 0,
            sent: None,
            sent_epoch: 0,
            sent_layout: 0,
            last_sent: Instant::now(),
            cursor: 0,
            on: None,
            pending_enter: None,
            scroll_to_cursor: false,
            focus: false,
            was_focused: false,
            opened_at: Instant::now(),
            ready_sent: false,
            from_launch: false,
            resize: None,
            edge: Edge::Bottom,
        }
    }
}

impl Quick {
    /// Back to empty, ready for the next time (so the popup never shows the
    /// last search for a moment when it opens again).
    fn reset(&mut self) {
        let keep = (self.next_id, self.lookups);
        *self = Quick::default();
        (self.next_id, self.lookups) = keep;
    }

    /// Shows the popup, empty, with the keyboard in the search box.
    pub(super) fn begin(&mut self) {
        self.open = true;
        self.focus = true;
        self.opened_at = Instant::now();
    }

    /// The filter part of the search: the tab's kind and the folder.
    fn filter(&self) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        if let Some(f) = TABS.get(self.tab).and_then(|t| t.1) {
            parts.push(f.to_string());
        }
        if let Some(s) = &self.scope {
            parts.push(launcher::scope_term(s));
        }
        (!parts.is_empty()).then(|| parts.join(" "))
    }

    /// Searching starts with something typed, a folder or a kind tab.
    fn wants_search(&self) -> bool {
        !self.text.trim().is_empty() || self.scope.is_some() || self.tab != 0
    }

    fn count(&self) -> usize {
        self.results.as_ref().map_or(0, |r| r.hits.len())
    }
}

/// Text for the main window's search box that matches the popup's search.
pub(super) fn main_search_text(
    text: &str,
    tab: usize,
    scope: Option<&str>,
) -> (String, Option<String>) {
    let mut parts: Vec<String> = Vec::new();
    if let Some(s) = scope {
        parts.push(launcher::scope_term(s));
    }
    let (_, term, filter) = TABS.get(tab).copied().unwrap_or(TABS[0]);
    if filter.is_none() {
        if let Some(t) = term {
            parts.push(t.to_string());
        }
    }
    if !text.trim().is_empty() {
        parts.push(text.trim().to_string());
    }
    (parts.join(" "), filter.map(str::to_string))
}

impl App {
    // ----------------------------------------------------------------------------------
    // Opening and closing
    // ----------------------------------------------------------------------------------

    /// The window just became the popup (hotkey, launcher, Explorer menu,
    /// "Try it", or the take-over of Windows search).
    pub(super) fn quick_opened(&mut self, ctx: &egui::Context, opened: PopupOpened) {
        let from_launch = self.quick.from_launch;
        self.quick.reset();
        self.quick.from_launch = from_launch;
        self.quick.open = true;
        self.quick.focus = true;
        self.quick.opened_at = Instant::now();
        self.quick.edge = popup_win::last_edge();
        self.quick.scope = opened.request.scope.clone();
        if self.quick.scope.is_none()
            && self.settings.quick_explorer_scope
            && opened.previous != 0
            && popup_win::class_name(opened.previous) == explorer::EXPLORER_CLASS
        {
            // Ask File Explorer for its folder on a short-lived thread; the
            // popup is already usable meanwhile.
            self.quick.lookups += 1;
            let token = self.quick.lookups;
            self.quick.scope_lookup = Some(token);
            let (tx, ctx2, window) = (self.tx.clone(), ctx.clone(), opened.previous);
            let _ = std::thread::Builder::new()
                .name("findforge-explorer-folder".into())
                .spawn(move || {
                    let folder = explorer::folder_of(window);
                    let _ = tx.send(Msg::QuickScope(token, folder));
                    ctx2.request_repaint();
                });
        }
        ctx.request_repaint();
    }

    /// The folder of the Explorer window arrived.
    pub(super) fn quick_scope_found(&mut self, token: u64, folder: Option<String>) {
        if self.quick.scope_lookup == Some(token) {
            self.quick.scope_lookup = None;
            if self.quick.open && self.quick.scope.is_none() {
                self.quick.scope = folder.and_then(|f| launcher::normalize_scope(&f));
            }
        }
    }

    /// Opens the popup from inside FindForge ("Try it", or a launch with
    /// `--popup`).
    pub(super) fn open_quick_here(&mut self, ctx: &egui::Context, request: PopupRequest) {
        if self.hwnd == 0 {
            return;
        }
        desktop::set_popup_size(self.popup_size());
        match desktop::open_popup(self.hwnd, request.clone()) {
            Some(opened) => self.quick_opened(ctx, opened),
            None => {
                // Already the popup: take the new folder.
                self.quick.scope = request.scope;
            }
        }
    }

    pub(super) fn popup_size(&self) -> [f32; 2] {
        self.settings
            .quick_size
            .map(placement::clamp_popup_size)
            .unwrap_or(placement::DEFAULT_POPUP)
    }

    /// Puts the popup away. With `show_main`, the main window comes up.
    pub(super) fn close_quick(&mut self, ctx: &egui::Context, show_main: bool) {
        if !self.quick.open {
            return;
        }
        if self.screenshot_run() {
            return;
        }
        let from_launch = self.quick.from_launch;
        self.quick.reset();
        popup_win::leave(self.hwnd, show_main);
        // Started just for this popup, and nothing keeps FindForge around
        // (no tray icon, no hotkey): end it, so no invisible copy lingers.
        if from_launch
            && !show_main
            && !self.settings.tray_icon
            && !(self.settings.quick_enabled || self.settings.hotkey_enabled)
            && !desktop::is_visible(self.hwnd)
        {
            self.quit(ctx);
        }
    }

    // ----------------------------------------------------------------------------------
    // Searching
    // ----------------------------------------------------------------------------------

    fn quick_search(&mut self, ctx: &egui::Context) {
        if !self.quick.wants_search() {
            self.quick.results = None;
            self.quick.sent = None;
            return;
        }
        let want = Sent {
            text: self.quick.text.trim().to_string(),
            filter: self.quick.filter(),
        };
        let (epoch, layout) = (self.engine.epoch(), self.engine.layout());
        let changed = self.quick.sent.as_ref() != Some(&want);
        // (After a rescan the rows stand for nothing any more: at once.)
        let stale = layout != self.quick.sent_layout
            || epoch != self.quick.sent_epoch
                && self.quick.last_sent.elapsed() > Duration::from_millis(1000);
        if changed || stale {
            let levels: Vec<query::SortLevel> = self
                .sort_levels()
                .iter()
                .map(|(k, a)| query::SortLevel::new(SortKey::from_id(k), *a))
                .collect();
            let levels = query::clean_levels(&levels);
            self.quick.next_id += 1;
            self.engine.submit_quick(SearchRequest {
                id: self.quick.next_id,
                text: want.text.clone(),
                filter: want.filter.clone(),
                options: self.search_options(),
                sort: levels.first().map(|l| l.key).unwrap_or(SortKey::Name),
                ascending: levels.first().map(|l| l.ascending).unwrap_or(true),
                then_by: levels.iter().skip(1).copied().collect(),
            });
            if changed {
                self.quick.cursor = 0;
                self.quick.on = None;
                self.quick.scroll_to_cursor = true;
            }
            self.quick.sent = Some(want);
            self.quick.sent_epoch = epoch;
            self.quick.sent_layout = layout;
            self.quick.last_sent = Instant::now();
        } else if epoch != self.quick.sent_epoch {
            ctx.request_repaint_after(Duration::from_millis(1000));
        }
        if let Some(r) = self.engine.poll_quick() {
            if r.id == self.quick.next_id || !r.provisional {
                let n = r.hits.len();
                // The list changed under the cursor: stay on the same file.
                if let Some((hit, path)) =
                    self.quick.on.take().filter(|_| r.id == self.quick.next_id)
                {
                    let near = self.quick.cursor;
                    let at = super::app::position_of(&r.hits, hit, near).or_else(|| {
                        let found = self.engine.locate(&r.hits, &[path]);
                        found.first().map(|(pos, _)| *pos)
                    });
                    self.quick.cursor = at.unwrap_or(near);
                }
                self.quick.results = Some(r);
                self.quick.rows = (u64::MAX, 0, Vec::new());
                if self.quick.cursor >= n {
                    self.quick.cursor = n.saturating_sub(1);
                }
            }
        }
        let hit = self
            .quick
            .results
            .as_ref()
            .and_then(|r| r.hits.get(self.quick.cursor).copied());
        if self.quick.on.as_ref().map(|o| o.0) != hit {
            let path = hit.and_then(|h| self.engine.paths(&[h]).pop());
            if let (Some(h), Some(p)) = (hit, path) {
                self.quick.on = Some((h, p));
            }
        }
    }

    /// Display data of rows `start..start+n`, read once per result list.
    fn quick_rows(&mut self, start: usize, n: usize) -> Vec<Row> {
        let Some(r) = &self.quick.results else {
            return Vec::new();
        };
        let id = r.id ^ (r.epoch << 32);
        let (cid, cstart, rows) = &self.quick.rows;
        if *cid == id && *cstart <= start && start + n <= cstart + rows.len() {
            return rows[start - cstart..start - cstart + n].to_vec();
        }
        let from = start.saturating_sub(20);
        let to = (start + n + 40).min(r.hits.len());
        let rows = self.engine.rows(&r.hits[from..to]);
        self.quick.rows = (id, from, rows);
        let (_, cstart, rows) = &self.quick.rows;
        let a = (start - cstart).min(rows.len());
        let b = (a + n).min(rows.len());
        rows[a..b].to_vec()
    }

    fn quick_path(&mut self, index: usize) -> Option<String> {
        let hit = *self.quick.results.as_ref()?.hits.get(index)?;
        self.engine.paths(&[hit]).into_iter().next()
    }

    // ----------------------------------------------------------------------------------
    // Actions
    // ----------------------------------------------------------------------------------

    fn quick_open(&mut self, ctx: &egui::Context, index: usize) {
        let Some(path) = self.quick_path(index) else {
            return;
        };
        if self.demo {
            self.toast(
                "Demo: these files are invented, so nothing is opened.",
                false,
            );
            return;
        }
        self.remember_quick_search();
        match shell::open(&path) {
            Ok(()) => self.close_quick(ctx, false),
            Err(e) => self.toast(e, true),
        }
    }

    fn quick_reveal(&mut self, ctx: &egui::Context, index: usize) {
        let Some(path) = self.quick_path(index) else {
            return;
        };
        if self.demo {
            self.toast(super::results::demo_reveal_notice(1, 1), false);
            return;
        }
        self.remember_quick_search();
        match shell::reveal(&path) {
            Ok(()) => self.close_quick(ctx, false),
            Err(e) => self.toast(e, true),
        }
    }

    fn quick_menu(&mut self, ctx: &egui::Context, index: usize) {
        let Some(path) = self.quick_path(index) else {
            return;
        };
        self.quick.cursor = index;
        if self.demo {
            self.toast(
                "Demo: the Explorer menu of a real file would open here.",
                false,
            );
            return;
        }
        let result =
            shell::context_menu(self.hwnd, std::slice::from_ref(&path), false, true, false);
        self.release_pointer = true;
        match result {
            Ok(shell::MenuChoice::ShowInFolder) => self.quick_reveal(ctx, index),
            Ok(shell::MenuChoice::Invoked(verb)) if verb == "delete" => {
                self.engine.note_removed(&path)
            }
            Ok(_) => {}
            Err(e) => self.toast(e, true),
        }
    }

    /// "Open in FindForge": the same search in the main window.
    fn quick_to_main(&mut self, ctx: &egui::Context) {
        let (text, filter) = main_search_text(
            &self.quick.text,
            self.quick.tab,
            self.quick.scope.as_deref(),
        );
        self.search = text;
        self.filter = filter;
        self.tab = Tab::Search;
        self.focus_search = true;
        self.close_quick(ctx, true);
    }

    fn remember_quick_search(&mut self) {
        let text = self.quick.text.trim().to_string();
        if !text.is_empty()
            && self.settings.keep_history
            && self.settings.history.first() != Some(&text)
        {
            self.settings.push_history(&text);
            self.save_settings();
        }
    }

    // ----------------------------------------------------------------------------------
    // Drawing
    // ----------------------------------------------------------------------------------

    /// Draws the popup filling the window, and handles its keys.
    pub(super) fn quick_ui(&mut self, ctx: &egui::Context) {
        self.quick_search(ctx);
        let shot = self.screenshot_run();

        // Closing when another window is clicked (after it had the keyboard).
        let focused = ctx.input(|i| i.viewport().focused);
        if focused == Some(true) {
            self.quick.was_focused = true;
        } else if focused == Some(false)
            && self.quick.was_focused
            && !shot
            && self.quick.opened_at.elapsed() > Duration::from_millis(150)
        {
            self.close_quick(ctx, false);
            return;
        }

        // Keys first, so the search box does not take them.
        let n = self.quick.count();
        let (
            esc,
            enter,
            ctrl_enter,
            reveal,
            up,
            down,
            pgup,
            pgdn,
            home,
            end,
            [next_tab, prev_tab],
            number,
        ) = ctx.input_mut(|i| {
            let ctrl = egui::Modifiers::CTRL;
            let ctrl_shift = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
            let mut number = None;
            for (k, key) in [
                Key::Num1,
                Key::Num2,
                Key::Num3,
                Key::Num4,
                Key::Num5,
                Key::Num6,
                Key::Num7,
                Key::Num8,
            ]
            .into_iter()
            .enumerate()
            {
                if i.consume_key(ctrl, key) {
                    number = Some(k);
                }
            }
            (
                i.consume_key(egui::Modifiers::NONE, Key::Escape),
                i.consume_key(egui::Modifiers::NONE, Key::Enter),
                i.consume_key(ctrl, Key::Enter),
                i.consume_key(ctrl_shift, Key::E),
                i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, Key::PageUp),
                i.consume_key(egui::Modifiers::NONE, Key::PageDown),
                i.consume_key(ctrl, Key::Home),
                i.consume_key(ctrl, Key::End),
                {
                    // Shift first: Ctrl+Tab also matches with Shift held.
                    let back = i.consume_key(ctrl_shift, Key::Tab);
                    [i.consume_key(ctrl, Key::Tab), back]
                },
                number,
            )
        });
        if esc {
            self.close_quick(ctx, false);
            return;
        }
        let page = 8usize;
        let c = self.quick.cursor;
        let moved = if up {
            Some(c.saturating_sub(1))
        } else if down {
            Some((c + 1).min(n.saturating_sub(1)))
        } else if pgup {
            Some(c.saturating_sub(page))
        } else if pgdn {
            Some((c + page).min(n.saturating_sub(1)))
        } else if home {
            Some(0)
        } else if end {
            Some(n.saturating_sub(1))
        } else {
            None
        };
        if let Some(m) = moved {
            self.quick.cursor = m;
            self.quick.scroll_to_cursor = true;
        }
        if next_tab {
            self.quick.tab = (self.quick.tab + 1) % TABS.len();
        }
        if prev_tab {
            self.quick.tab = (self.quick.tab + TABS.len() - 1) % TABS.len();
        }
        if let Some(t) = number {
            self.quick.tab = t;
        }
        if n > 0 && (ctrl_enter || reveal) {
            self.quick_reveal(ctx, self.quick.cursor);
            return;
        }
        if enter {
            self.quick.pending_enter = Some(super::app::PendingEnter::new(egui::Modifiers::NONE));
            ctx.request_repaint();
        } else if let Some(mut e) = self.quick.pending_enter.take() {
            // The results may still be those of the text before the last key.
            if e.holds(&self.quick.text) {
                let ready = self
                    .quick
                    .results
                    .as_ref()
                    .is_some_and(|r| r.id == self.quick.next_id && !r.provisional);
                if ready && n > 0 {
                    self.quick_open(ctx, self.quick.cursor);
                    return;
                }
                if !ready {
                    self.quick.pending_enter = Some(e);
                    ctx.request_repaint_after(Duration::from_millis(50));
                }
            }
        }

        let p = pal_ctx(ctx);
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(p.bg)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .inner_margin(Margin::ZERO),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                self.quick_top(ui);
                self.quick_tabs(ui);
                let footer_h = 30.0;
                let list_h = (ui.available_height() - footer_h).max(40.0);
                let (list_rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), list_h), Sense::hover());
                let mut list_ui = ui.new_child(egui::UiBuilder::new().max_rect(list_rect));
                self.quick_list(&mut list_ui);
                self.quick_footer(ui);
            });
        self.quick_grip(ctx);

        // The take-over of Windows search waits for the box to have the
        // keyboard before typing what was kept back.
        if !self.quick.ready_sent && focused == Some(true) && self.quick.was_focused {
            if let Some(d) = &self.desktop {
                if !self.quick.focus {
                    self.quick.ready_sent = true;
                    d.popup_ready();
                }
            }
        }
    }

    fn quick_top(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let ctx = ui.ctx().clone();
        Frame::new()
            .inner_margin(Margin {
                left: 16,
                right: 10,
                top: 12,
                bottom: 8,
            })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(
                        RichText::new(Icon::SEARCH.glyph())
                            .size(18.0)
                            .color(p.accent),
                    );
                    // Right-side pieces first, so the box gets the rest.
                    let scope_w = if self.quick.scope.is_some() {
                        170.0
                    } else {
                        0.0
                    };
                    let box_w = (ui.available_width() - scope_w - 44.0).max(120.0);
                    let hint = if self.status.busy && self.status.total_entries == 0 {
                        "Loading the index…".to_string()
                    } else {
                        format!(
                            "Search {} files and folders",
                            util::fmt_count(self.status.total_entries as u64)
                        )
                    };
                    let edit =
                        super::bidi::show_edit(ui, &mut self.quick.text, 17.0, p.text, |e| {
                            e.hint_text(RichText::new(hint).color(p.faint))
                                .frame(false)
                                .desired_width(box_w)
                                .font(regular(17.0))
                                .id(egui::Id::new("quick-search-box"))
                        });
                    let edit = edit.response;
                    if self.quick.focus {
                        edit.request_focus();
                        self.quick.focus = false;
                    }
                    if !edit.has_focus() && !ctx.memory(|m| m.focused().is_some()) {
                        // Keep typing going to the box.
                        edit.request_focus();
                    }
                    if let Some(scope) = self.quick.scope.clone() {
                        let label = format!(
                            "{}  {}  {}",
                            Icon::FOLDER.glyph(),
                            launcher::scope_label(&scope),
                            Icon::CLOSE.glyph()
                        );
                        let r = widgets::chip(ui, &label, None, true).on_hover_text(format!(
                            "Searching only in {scope}. Click to search everywhere."
                        ));
                        if r.clicked() {
                            self.quick.scope = None;
                            self.quick.focus = true;
                        }
                    } else if self.quick.scope_lookup.is_some() {
                        ui.label(
                            RichText::new("Reading the folder…")
                                .size(12.0)
                                .color(p.faint),
                        );
                    }
                    if widgets::icon_button(
                        ui,
                        Icon::OPEN,
                        "Open this search in FindForge's main window",
                    )
                    .clicked()
                    {
                        self.quick_to_main(&ctx);
                    }
                });
            });
    }

    fn quick_tabs(&mut self, ui: &mut Ui) {
        Frame::new()
            .inner_margin(Margin {
                left: 12,
                right: 12,
                top: 0,
                bottom: 8,
            })
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for (i, (label, _, _)) in TABS.iter().enumerate() {
                        let r = widgets::chip(ui, label, None, self.quick.tab == i)
                            .on_hover_text(format!("Ctrl+{}", i + 1));
                        if r.clicked() {
                            self.quick.tab = i;
                            self.quick.focus = true;
                        }
                    }
                });
            });
        widgets::divider(ui);
    }

    fn quick_list(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let ctx = ui.ctx().clone();
        if !self.quick.wants_search() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(Icon::SEARCH.glyph()).size(30.0).color(p.faint));
                ui.add_space(8.0);
                ui.label(RichText::new("Type to find files and folders").size(15.0).color(p.muted));
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Pick a kind above, or use FindForge's search terms (ext:pdf, size:>10mb, dm:today).")
                        .size(12.5)
                        .color(p.faint),
                );
            });
            return;
        }
        if let Some(err) = self.quick.results.as_ref().and_then(|r| r.error.clone()) {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(err).size(13.0).color(p.danger));
            });
            return;
        }
        let n = self.quick.count();
        if n == 0 {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                let busy = self.quick.results.is_none() || self.status.busy;
                ui.label(
                    RichText::new(if busy {
                        "Searching…"
                    } else {
                        "Nothing found"
                    })
                    .size(15.0)
                    .color(p.muted),
                );
            });
            return;
        }
        let scroll_to = self.quick.scroll_to_cursor.then_some(self.quick.cursor);
        self.quick.scroll_to_cursor = false;
        let mut area = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt("quick-results");
        if let Some(c) = scroll_to {
            // Keep the cursor row in view.
            let view_h = ui.available_height();
            let top = c as f32 * ROW_H;
            let offset = ui
                .ctx()
                .data(|d| d.get_temp::<f32>(egui::Id::new("quick-offset")))
                .unwrap_or(0.0);
            let new = if top < offset {
                top
            } else if top + ROW_H > offset + view_h {
                top + ROW_H - view_h
            } else {
                offset
            };
            area = area.vertical_scroll_offset(new.max(0.0));
        }
        let mut open = None;
        let mut menu = None;
        let out = area.show_rows(ui, ROW_H, n, |ui, range| {
            let rows = self.quick_rows(range.start, range.len());
            for (k, row) in rows.iter().enumerate() {
                let index = range.start + k;
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                let selected = index == self.quick.cursor;
                let painter = ui.painter();
                let inner = rect.shrink2(vec2(6.0, 2.0));
                if selected {
                    painter.rect_filled(inner, CornerRadius::same(8), p.selected);
                } else if resp.hovered() {
                    painter.rect_filled(inner, CornerRadius::same(8), p.hover);
                }
                let icon = Rect::from_center_size(
                    pos2(rect.left() + 30.0, rect.center().y),
                    vec2(26.0, 26.0),
                );
                let tex = if self.demo {
                    None
                } else if !row.is_dir && shell::has_own_icon(&row.ext) {
                    let path = row.full_path();
                    self.icons.get(&row.ext, false, Some(&path))
                } else {
                    self.icons.get(&row.ext, row.is_dir, None)
                };
                match tex {
                    Some(tex) => {
                        ui.painter().image(
                            tex.id(),
                            icon,
                            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    None => icons::paint_glyph(ui, icon, &row.ext, row.is_dir),
                }
                let right_w = 150.0;
                let text_left = rect.left() + 54.0;
                let text_right = rect.right() - right_w - 12.0;
                let name_rect = Rect::from_min_max(
                    pos2(text_left, rect.top() + 5.0),
                    pos2(text_right, rect.top() + 25.0),
                );
                let dir_rect = Rect::from_min_max(
                    pos2(text_left, rect.top() + 24.0),
                    pos2(text_right, rect.bottom() - 4.0),
                );
                // Right-to-left names are drawn by Windows, joined and in order.
                let native = |text: &str, rect: Rect, size: f32, bold: bool, color: Color32| {
                    super::bidi::needs_native(text)
                        && super::bidi::paint(ui, rect, text, size, bold, color, false).is_some()
                };
                if !native(&row.name, name_rect, 14.0, true, p.text) {
                    widgets::text_in(ui, name_rect, &row.name, semibold(14.0), p.text);
                }
                if !native(&row.dir, dir_rect, 12.0, false, p.muted) {
                    widgets::text_in(ui, dir_rect, &row.dir, regular(12.0), p.muted);
                }
                let meta = Rect::from_min_max(
                    pos2(rect.right() - right_w - 12.0, rect.top() + 5.0),
                    pos2(rect.right() - 16.0, rect.bottom() - 4.0),
                );
                let size = if row.is_dir {
                    "Folder".to_string()
                } else {
                    util::fmt_size(row.size)
                };
                widgets::text_in_right(
                    ui,
                    Rect::from_min_max(meta.min, pos2(meta.right(), meta.top() + 20.0)),
                    &size,
                    regular(12.5),
                    p.muted,
                );
                widgets::text_in_right(
                    ui,
                    Rect::from_min_max(pos2(meta.left(), meta.top() + 19.0), meta.max),
                    &util::fmt_time(row.mtime, self.utc_offset),
                    regular(11.5),
                    p.faint,
                );
                let resp = resp.on_hover_text(row.full_path());
                if resp.clicked() {
                    self.quick.cursor = index;
                    self.quick.focus = true;
                }
                if resp.double_clicked() {
                    open = Some(index);
                }
                if resp.secondary_clicked() {
                    menu = Some(index);
                }
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
            }
        });
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("quick-offset"), out.state.offset.y));
        if let Some(i) = open {
            self.quick_open(&ctx, i);
        } else if let Some(i) = menu {
            self.quick_menu(&ctx, i);
        }
    }

    fn quick_footer(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        widgets::divider(ui);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 29.0), Sense::hover());
        let n = self.quick.count();
        let left = if self.quick.wants_search() && self.quick.results.is_some() {
            if n == 1 {
                "1 result".to_string()
            } else {
                format!("{} results", util::fmt_count(n as u64))
            }
        } else {
            String::new()
        };
        let painter = ui.painter();
        painter.text(
            pos2(rect.left() + 16.0, rect.center().y),
            Align2::LEFT_CENTER,
            left,
            regular(12.0),
            p.muted,
        );
        painter.text(
            pos2(rect.right() - 18.0, rect.center().y),
            Align2::RIGHT_CENTER,
            "Enter open · Ctrl+Enter show in folder · Ctrl+Tab kind · Esc close",
            regular(11.5),
            p.faint,
        );
    }

    /// The resize grip, in the corner away from the taskbar.
    fn quick_grip(&mut self, ctx: &egui::Context) {
        let p = pal_ctx(ctx);
        let screen = ctx.screen_rect();
        let (right, bottom) = placement::grip_corner(self.quick.edge);
        let size = 16.0;
        let corner = pos2(
            if right { screen.right() } else { screen.left() },
            if bottom {
                screen.bottom()
            } else {
                screen.top()
            },
        );
        let rect = Rect::from_two_pos(
            corner,
            corner
                + vec2(
                    if right { -size } else { size },
                    if bottom { -size } else { size },
                ),
        );
        egui::Area::new(egui::Id::new("quick-grip"))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.min)
            .show(ctx, |ui| {
                let (r, resp) = ui.allocate_exact_size(rect.size(), Sense::drag());
                let cursor = if right == bottom {
                    CursorIcon::ResizeNwSe
                } else {
                    CursorIcon::ResizeNeSw
                };
                if resp.hovered() || resp.dragged() {
                    ui.ctx().set_cursor_icon(cursor);
                }
                // Three short diagonal strokes.
                let painter = ui.painter();
                let c = if resp.hovered() || resp.dragged() {
                    p.muted
                } else {
                    p.faint
                };
                for k in 1..=3 {
                    let d = k as f32 * 4.0;
                    let a = pos2(
                        corner.x + if right { -d } else { d },
                        corner.y + if bottom { -2.0 } else { 2.0 },
                    );
                    let b = pos2(
                        corner.x + if right { -2.0 } else { 2.0 },
                        corner.y + if bottom { -d } else { d },
                    );
                    painter.line_segment([a, b], Stroke::new(1.2_f32, c));
                }
                let _ = r;
                if self.demo && !popup_win::is_active() {
                    return;
                }
                if resp.drag_started() {
                    if let Some((start, scale)) = popup_win::current(self.hwnd) {
                        self.quick.resize = Some(Resize {
                            start,
                            scale,
                            pointer: popup_win::cursor_pos(),
                        });
                    }
                }
                if let Some(rz) = self.quick.resize {
                    if resp.dragged() {
                        // The window moves while it is resized, so the mouse
                        // is followed on the screen, not in the window.
                        let (x, y) = popup_win::cursor_pos();
                        let r = placement::resize(
                            rz.start,
                            self.quick.edge,
                            x - rz.pointer.0,
                            y - rz.pointer.1,
                            rz.scale,
                        );
                        popup_win::set_rect(
                            self.hwnd,
                            r,
                            windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER,
                        );
                    }
                    if resp.drag_stopped() {
                        self.quick.resize = None;
                        if let Some((r, scale)) = popup_win::current(self.hwnd) {
                            let size = placement::size_in_points(r, scale);
                            self.settings.quick_size = Some(size);
                            desktop::set_popup_size(size);
                            self.save_settings();
                        }
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_filter_by_kind_and_folder() {
        let mut q = Quick::default();
        assert_eq!(q.filter(), None);
        assert!(!q.wants_search());
        q.tab = 3;
        assert_eq!(q.filter().as_deref(), Some("type:document"));
        assert!(q.wants_search());
        q.scope = Some(r"C:\Work".into());
        assert_eq!(
            q.filter().as_deref(),
            Some(r#"type:document path:"C:\Work\""#)
        );
        q.tab = 0;
        assert_eq!(q.filter().as_deref(), Some(r#"path:"C:\Work\""#));
        // Every tab's term is understood by the search.
        let now = query::Now {
            unix: 0,
            utc_offset_secs: 0,
        };
        for (_, term, _) in TABS {
            if let Some(t) = term {
                assert!(
                    query::parse("x", Some(t), &query::SearchOptions::default(), now).is_ok(),
                    "{t}"
                );
            }
        }
        for scope in [r"C:\", r"C:\My Files", r"\\nas\share"] {
            let t = launcher::scope_term(scope);
            assert!(
                query::parse("x", Some(&t), &query::SearchOptions::default(), now).is_ok(),
                "{t}"
            );
        }
    }

    #[test]
    fn folder_and_kind_really_narrow_the_results() {
        let index = crate::demo::index(1_790_000_000);
        let run = |text: &str, filter: Option<String>| {
            let r = crate::engine::search_now(
                &index,
                &SearchRequest {
                    id: 1,
                    text: text.into(),
                    filter,
                    options: query::SearchOptions::default(),
                    sort: SortKey::Name,
                    ascending: true,
                    then_by: Vec::new(),
                },
            );
            assert!(r.error.is_none(), "{:?}", r.error);
            r.hits
                .iter()
                .map(|h| crate::engine::row_of(&index, *h))
                .collect::<Vec<_>>()
        };
        let all = run("", None);
        assert!(all.len() > 20);
        // A folder that holds something in the demo.
        let folder = all
            .iter()
            .filter(|r| r.is_dir && r.dir.matches('\\').count() >= 2)
            .map(|r| r.full_path())
            .next()
            .expect("a nested folder");
        let mut q = Quick {
            scope: Some(folder.clone()),
            ..Default::default()
        };
        let inside = run("", q.filter());
        assert!(!inside.is_empty() && inside.len() < all.len());
        let prefix = format!("{folder}\\").to_lowercase();
        for r in &inside {
            assert!(
                r.full_path().to_lowercase().starts_with(&prefix),
                "{} outside {folder}",
                r.full_path()
            );
        }
        // The Folders tab inside it: folders only.
        q.tab = 2;
        for r in run("", q.filter()) {
            assert!(r.is_dir);
        }
        // Documents everywhere: only document extensions.
        q.scope = None;
        q.tab = 3;
        let docs = run("", q.filter());
        assert!(!docs.is_empty());
        let list = query::builtin_filters()
            .into_iter()
            .find(|f| f.name == "Documents")
            .expect("documents filter")
            .query;
        let exts: Vec<&str> = list.trim_start_matches("ext:").split(';').collect();
        for r in docs {
            assert!(
                !r.is_dir && exts.contains(&r.ext.to_lowercase().as_str()),
                "{}",
                r.name
            );
        }
    }

    #[test]
    fn main_window_gets_the_same_search() {
        assert_eq!(main_search_text("report", 0, None), ("report".into(), None));
        assert_eq!(
            main_search_text(" report ", 4, Some(r"C:\Photos")),
            (
                r#"path:"C:\Photos\" report"#.into(),
                Some("Pictures".into())
            )
        );
        assert_eq!(main_search_text("", 1, None), ("type:file".into(), None));
    }

    #[test]
    fn reset_keeps_ids_growing() {
        let mut q = Quick {
            next_id: 7,
            text: "x".into(),
            open: true,
            ..Default::default()
        };
        q.reset();
        assert_eq!(q.next_id, 7);
        assert!(!q.open);
        assert!(q.text.is_empty());
    }
}
