//! The search view: filter chips, the virtualised results table, the status
//! bar, selection, keyboard handling and the actions on results.

use super::app::{index_summary, App, DemoSelect, FilterDialog, Msg, RenameDialog, RowCache, Tab};
use super::icons;
use super::theme::{pal, pal_ctx, regular, semibold, Icon, Palette};
use super::widgets;
use crate::engine::Row;
use crate::index::Hit;
use crate::query::SortKey;
use crate::settings::default_columns;
use crate::{export, shell, util};
use eframe::egui::{
    self, pos2, text::LayoutJob, text::TextFormat, text::TextWrapping, vec2, Align, Align2,
    Color32, CornerRadius, CursorIcon, Frame, Key, Layout, Margin, Rect, RichText, Sense, Stroke,
    Ui,
};
use std::ops::Range;

pub(super) const ROW_H: f32 = 30.0;
const HEADER_H: f32 = 34.0;
/// Opening more files than this at once is almost certainly a slip.
const OPEN_LIMIT: usize = 12;

fn column_title(id: &str) -> &'static str {
    match id {
        "name" => "NAME",
        "path" => "PATH",
        "size" => "SIZE",
        "modified" => "DATE MODIFIED",
        "created" => "DATE CREATED",
        "rating" => "RATING",
        _ => "TYPE",
    }
}

fn column_label(id: &str) -> &'static str {
    match id {
        "name" => "Name",
        "path" => "Path",
        "size" => "Size",
        "modified" => "Date modified",
        "created" => "Date created",
        "rating" => "Rating",
        _ => "Type",
    }
}

/// A visible column: index into the settings and its place on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ColumnBox {
    pub index: usize,
    pub x: f32,
    pub width: f32,
}

/// Lays the visible columns out from `left`. Spare room goes to the path
/// column (or the name column when the path is hidden); when there is too
/// little room the path column gives way first, then the name column.
pub(super) fn layout_columns(
    columns: &[crate::settings::ColumnSetting],
    left: f32,
    available: f32,
) -> Vec<ColumnBox> {
    const MIN_PATH: f32 = 110.0;
    const MIN_NAME: f32 = 170.0;
    let visible: Vec<usize> = (0..columns.len()).filter(|i| columns[*i].visible).collect();
    let mut widths: Vec<f32> = visible.iter().map(|i| columns[*i].width).collect();
    let find = |id: &str| visible.iter().position(|i| columns[*i].id == id);
    let (path, name) = (find("path"), find("name"));
    let total: f32 = widths.iter().sum();
    if total < available {
        if let Some(k) = path.or(name) {
            widths[k] += available - total;
        }
    } else {
        // Both give way in proportion to how much they can spare.
        let deficit = total - available;
        let slack =
            |k: Option<usize>, min: f32| k.map(|k| (widths[k] - min).max(0.0)).unwrap_or(0.0);
        let (sp, sn) = (slack(path, MIN_PATH), slack(name, MIN_NAME));
        let share = if sp + sn > 0.0 {
            (deficit / (sp + sn)).min(1.0)
        } else {
            0.0
        };
        if let Some(k) = path {
            widths[k] -= sp * share;
        }
        if let Some(k) = name {
            widths[k] -= sn * share;
        }
    }
    let mut x = left;
    visible
        .into_iter()
        .zip(widths)
        .map(|(index, width)| {
            let b = ColumnBox { index, x, width };
            x += width;
            b
        })
        .collect()
}

/// A single-line layout of `name` with the matched ranges in the accent colour.
fn name_job(
    name: &str,
    ranges: &[Range<usize>],
    color: Color32,
    mark: Color32,
    max_width: f32,
) -> LayoutJob {
    name_job_wrapped(name, ranges, color, mark, max_width, 14.0, 1, Align::LEFT)
}

/// Like [`name_job`], at a font size, wrapped to at most `rows` lines (the
/// last cut with an ellipsis) and aligned.
#[allow(clippy::too_many_arguments)]
pub(super) fn name_job_wrapped(
    name: &str,
    ranges: &[Range<usize>],
    color: Color32,
    mark: Color32,
    max_width: f32,
    size: f32,
    rows: usize,
    halign: Align,
) -> LayoutJob {
    let mut job = LayoutJob {
        halign,
        ..Default::default()
    };
    let plain = TextFormat {
        font_id: regular(size),
        color,
        ..Default::default()
    };
    let hot = TextFormat {
        font_id: semibold(size),
        color: mark,
        ..Default::default()
    };
    let mut at = 0;
    for r in ranges {
        if r.start < at || r.end > name.len() || name.get(r.clone()).is_none() {
            continue;
        }
        if r.start > at {
            job.append(&name[at..r.start], 0.0, plain.clone());
        }
        job.append(&name[r.clone()], 0.0, hot.clone());
        at = r.end;
    }
    if at < name.len() {
        job.append(&name[at..], 0.0, plain);
    }
    job.wrap = TextWrapping {
        max_width: max_width.max(8.0),
        max_rows: rows.max(1),
        break_anywhere: rows <= 1,
        overflow_character: Some('…'),
    };
    job
}

/// How long a search took, for the status bar.
fn fmt_took(ms: f64) -> String {
    if ms < 10.0 {
        format!("{ms:.1} ms")
    } else if ms < 1000.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{:.1} s", ms / 1000.0)
    }
}

/// The colour of filled rating stars.
pub(super) fn star_color(p: &Palette) -> Color32 {
    if p.dark {
        Color32::from_rgb(250, 190, 60)
    } else {
        Color32::from_rgb(224, 150, 10)
    }
}

/// One line about the ratings a search read, when worth saying.
fn rating_note(r: &crate::rating::RatingStats) -> Option<String> {
    if r.unread > 0 {
        Some(format!(
            "ratings stopped: {} not read (counted as unrated)",
            util::fmt_count(r.unread as u64)
        ))
    } else if r.read > 0 {
        Some(format!(
            "read {} {}",
            util::fmt_count(r.read as u64),
            if r.read == 1 { "rating" } else { "ratings" }
        ))
    } else {
        None
    }
}

/// One line about a search that looked inside files.
fn content_note(c: &crate::query::ContentStats) -> String {
    let files = |n: usize| {
        format!(
            "{} {}",
            util::fmt_count(n as u64),
            if n == 1 { "file" } else { "files" }
        )
    };
    let mut note = format!("looked inside {}", files(c.searched));
    if c.skipped > 0 {
        note.push_str(&format!(", skipped {}", files(c.skipped)));
    }
    if c.limited {
        note.push_str(" (too many candidates: narrow the search)");
    }
    note
}

pub(super) enum RowEvent {
    Click {
        index: usize,
        ctrl: bool,
        shift: bool,
    },
    Open(usize),
    Menu(usize),
    Drag(usize),
}

impl App {
    pub(super) fn type_name(&mut self, ext: &str, is_dir: bool) -> String {
        let key = (ext.to_string(), is_dir);
        if let Some(n) = self.type_names.get(&key) {
            return n.clone();
        }
        let name = if self.demo {
            icons::demo_type_name(ext, is_dir)
        } else {
            shell::type_name(ext, is_dir)
        };
        self.type_names.insert(key, name.clone());
        name
    }

    fn hit_count(&self) -> usize {
        self.results.as_ref().map(|r| r.hits.len()).unwrap_or(0)
    }

    pub(super) fn hit_count_pub(&self) -> usize {
        self.hit_count()
    }

    // ----------------------------------------------------------------------------------
    // Selection
    // ----------------------------------------------------------------------------------

    fn hit_at(&self, index: usize) -> Option<Hit> {
        self.results.as_ref()?.hits.get(index).copied()
    }

    fn select_only(&mut self, index: usize) {
        self.selected.clear();
        if let Some(h) = self.hit_at(index) {
            self.selected.insert(h);
        }
        self.cursor = Some(index);
        self.anchor = Some(index);
    }

    fn select_range(&mut self, to: usize, keep: bool) {
        let from = self.anchor.or(self.cursor).unwrap_or(to);
        if !keep {
            self.selected.clear();
        }
        if let Some(r) = &self.results {
            let (a, b) = (
                from.min(to),
                from.max(to).min(r.hits.len().saturating_sub(1)),
            );
            if a < r.hits.len() {
                self.selected.extend(r.hits[a..=b].iter().copied());
            }
        }
        self.cursor = Some(to);
        self.anchor = Some(from);
    }

    /// Moves the cursor with a key, in the layout of the current view.
    fn nav(&mut self, key: super::layout::Nav, shift: bool) {
        let n = self.hit_count();
        let mut g = self.grid.unwrap_or_else(|| {
            super::layout::Grid::new(
                crate::settings::ViewMode::Details,
                16.0,
                n,
                800.0,
                self.list_view.1,
            )
        });
        g.n = n;
        if let Some(next) = super::layout::navigate(&g, self.cursor, key) {
            self.move_cursor_to(next, shift);
        }
    }

    fn move_cursor_to(&mut self, next: usize, shift: bool) {
        if shift {
            self.select_range(next, false);
        } else {
            self.select_only(next);
        }
        self.scroll_to_cursor = true;
    }

    /// Hits the actions apply to: the selection in list order, or the cursor row.
    fn action_hits(&self) -> Vec<Hit> {
        let Some(r) = &self.results else {
            return Vec::new();
        };
        if self.selected.is_empty() {
            return self
                .cursor
                .and_then(|c| r.hits.get(c).copied())
                .into_iter()
                .collect();
        }
        if self.selected.len() <= 2000 {
            // Keep the order of the list for small selections.
            let mut v: Vec<(usize, Hit)> = Vec::new();
            let near = self.cursor.unwrap_or(0);
            let lo = near.saturating_sub(200_000);
            let hi = (near + 200_000).min(r.hits.len());
            for (i, h) in r.hits[lo..hi].iter().enumerate() {
                if self.selected.contains(h) {
                    v.push((lo + i, *h));
                    if v.len() == self.selected.len() {
                        break;
                    }
                }
            }
            if v.len() == self.selected.len() {
                return v.into_iter().map(|(_, h)| h).collect();
            }
        }
        r.hits
            .iter()
            .copied()
            .filter(|h| self.selected.contains(h))
            .collect()
    }

    fn action_paths(&self) -> Vec<String> {
        self.engine.paths(&self.action_hits())
    }

    fn demo_blocked(&mut self) -> bool {
        if self.demo {
            self.toast(
                "Demo: these files are invented, so there is nothing to act on.",
                false,
            );
        }
        self.demo
    }

    // ----------------------------------------------------------------------------------
    // Actions
    // ----------------------------------------------------------------------------------

    pub(super) fn open_selected(&mut self) {
        let paths = self.action_paths();
        if paths.is_empty() {
            return;
        }
        self.note_history();
        if self.demo_blocked() {
            return;
        }
        if paths.len() > OPEN_LIMIT {
            self.toast(
                format!(
                    "{} items are selected. Open at most {OPEN_LIMIT} at a time.",
                    paths.len()
                ),
                true,
            );
            return;
        }
        for p in &paths {
            if let Err(e) = shell::open(p) {
                self.toast(e, true);
                break;
            }
        }
    }

    /// Lets the user pick the program to open the focused result with.
    fn open_with_selected(&mut self) {
        let paths = self.action_paths();
        let Some(first) = paths.first() else { return };
        self.note_history();
        if self.demo_blocked() {
            return;
        }
        if let Err(e) = shell::open_with(first) {
            self.toast(e, true);
        }
    }

    /// "Show in folder": File Explorer at the folder of the selected items,
    /// with them selected (one window per folder).
    pub(super) fn reveal_selected(&mut self) {
        let paths = self.action_paths();
        if paths.is_empty() {
            return;
        }
        self.note_history();
        if self.demo {
            // Never open the real Explorer for invented files.
            let folders = shell::group_by_parent(&paths).len();
            self.toast(demo_reveal_notice(paths.len(), folders), false);
            return;
        }
        match shell::reveal_many(&paths) {
            Ok(o) => {
                if o.folders_left_out > 0 {
                    self.toast(
                        format!(
                            "Showed the first {} folders; {} more were left out.",
                            shell::REVEAL_MAX_FOLDERS,
                            o.folders_left_out
                        ),
                        false,
                    );
                } else if o.missing > 0 {
                    self.toast(
                        if o.missing == 1 {
                            "One item no longer exists and was left out.".to_string()
                        } else {
                            format!("{} items no longer exist and were left out.", o.missing)
                        },
                        false,
                    );
                }
            }
            Err(e) => self.toast(e, true),
        }
    }

    pub(super) fn copy_paths(&mut self) {
        let paths = self.action_paths();
        if paths.is_empty() {
            return;
        }
        match shell::copy_text(&paths.join("\r\n")) {
            Ok(()) => self.toast(
                if paths.len() == 1 {
                    "Path copied.".to_string()
                } else {
                    format!("{} paths copied.", paths.len())
                },
                false,
            ),
            Err(e) => self.toast(e, true),
        }
    }

    fn copy_names(&mut self) {
        let hits = self.action_hits();
        let names: Vec<String> = self
            .engine
            .rows(&hits)
            .into_iter()
            .filter(|r| r.exists)
            .map(|r| r.name)
            .collect();
        if names.is_empty() {
            return;
        }
        match shell::copy_text(&names.join("\r\n")) {
            Ok(()) => self.toast(
                if names.len() == 1 {
                    "Name copied.".to_string()
                } else {
                    format!("{} names copied.", names.len())
                },
                false,
            ),
            Err(e) => self.toast(e, true),
        }
    }

    fn copy_files(&mut self) {
        let paths = self.action_paths();
        if paths.is_empty() || self.demo_blocked() {
            return;
        }
        match shell::copy_files(&paths) {
            Ok(()) => self.toast(
                if paths.len() == 1 {
                    "Copied. Paste it in any folder.".to_string()
                } else {
                    format!("{} items copied. Paste them in any folder.", paths.len())
                },
                false,
            ),
            Err(e) => self.toast(e, true),
        }
    }

    fn show_properties(&mut self) {
        let paths = self.action_paths();
        let Some(first) = paths.first() else { return };
        if self.demo_blocked() {
            return;
        }
        if let Err(e) = shell::properties(self.hwnd, first) {
            self.toast(e, true);
        }
    }

    /// Sets the rating of the selected files (0 removes it), on a worker
    /// thread; failures are reported when it is done.
    pub(super) fn set_rating(&mut self, stars: u8) {
        let hits = self.action_hits();
        if hits.is_empty() {
            return;
        }
        const LIMIT: usize = 5000;
        if hits.len() > LIMIT {
            self.toast(
                format!(
                    "Rate at most {} files at once.",
                    util::fmt_count(LIMIT as u64)
                ),
                true,
            );
            return;
        }
        let ratings = self.engine.ratings().clone();
        if self.demo {
            // Nothing on disk changes: the invented rating is replaced.
            let rows = self.engine.rows(&hits);
            let mut skipped = 0;
            for row in &rows {
                if !row.is_dir && ratings.can_have_rating(&row.ext) {
                    ratings.demo_set(&row.full_path(), row.mtime, row.size, stars);
                } else {
                    skipped += 1;
                }
            }
            self.after_rating(stars, rows.len() - skipped, Vec::new(), skipped);
            return;
        }
        let paths: Vec<String> = self
            .engine
            .rows(&hits)
            .iter()
            .filter(|r| r.exists && !r.is_dir)
            .map(|r| r.full_path())
            .collect();
        let folders = hits.len() - paths.len();
        if paths.is_empty() {
            self.toast("Folders cannot have a rating.", true);
            return;
        }
        let tx = self.tx.clone();
        let ctx = self.pending_ctx.clone();
        std::thread::spawn(move || {
            let failed = ratings.write_stars(&paths, stars);
            let ok = paths.len() - failed.len();
            let _ = tx.send(Msg::RatingsWritten {
                stars,
                ok,
                failed,
                skipped: folders,
            });
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    }

    /// Reports how setting ratings went and refreshes rating searches.
    pub(super) fn after_rating(
        &mut self,
        stars: u8,
        ok: usize,
        failed: Vec<(String, String)>,
        skipped: usize,
    ) {
        let what = match stars {
            0 => "Rating removed from".to_string(),
            1 => "Rated 1 star:".to_string(),
            n => format!("Rated {n} stars:"),
        };
        if ok > 0 {
            let files = if ok == 1 { "file" } else { "files" };
            self.toast(
                format!("{what} {} {files}", util::fmt_count(ok as u64)),
                false,
            );
        }
        if let Some((path, why)) = failed.first() {
            let name = path.rsplit('\\').next().unwrap_or(path);
            let more = if failed.len() > 1 {
                format!(" ({} more files failed)", failed.len() - 1)
            } else {
                String::new()
            };
            self.toast(format!("Could not rate \"{name}\": {why}.{more}"), true);
        } else if skipped > 0 && ok == 0 {
            self.toast("These items cannot have a rating.", true);
        }
        // Results filtered or sorted by rating may have changed.
        self.submitted = None;
        self.row_cache = RowCache::default();
    }

    pub(super) fn start_rename(&mut self) {
        let hits = self.action_hits();
        let Some(row) = hits
            .first()
            .and_then(|h| self.engine.rows(&[*h]).pop())
            .filter(|r| r.exists)
        else {
            return;
        };
        self.rename = Some(RenameDialog {
            path: row.full_path(),
            text: row.name.clone(),
            error: None,
            focus: true,
        });
    }

    pub(super) fn start_delete(&mut self) {
        let paths = self.action_paths();
        if paths.is_empty() {
            return;
        }
        if self.settings.confirm_delete || self.demo {
            self.confirm_delete = Some(paths);
        } else {
            self.delete_paths(paths);
        }
    }

    /// Sends files to the Recycle Bin on a background thread.
    pub(super) fn delete_paths(&mut self, paths: Vec<String>) {
        if self.demo_blocked() {
            return;
        }
        let (tx, ctx, window) = (self.tx.clone(), self.pending_ctx.clone(), self.hwnd);
        self.selected.clear();
        std::thread::spawn(move || {
            let n = paths.len();
            let done = shell::recycle(window, &paths);
            // Also after an error: some of them may be gone.
            for p in paths {
                let _ = tx.send(Msg::Removed(p));
            }
            match done {
                Ok(()) => {
                    let _ = tx.send(Msg::Toast(
                        if n == 1 {
                            "Moved to the Recycle Bin.".into()
                        } else {
                            format!("{n} items moved to the Recycle Bin.")
                        },
                        false,
                    ));
                }
                Err(e) => {
                    let _ = tx.send(Msg::Toast(e, true));
                }
            }
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    }

    fn export_results(&mut self) {
        let Some(hits) = self.results.as_ref().map(|r| r.hits.clone()) else {
            return;
        };
        if hits.is_empty() {
            self.toast("There are no results to export.", false);
            return;
        }
        if self.demo {
            self.toast("Demo: nothing is written to this PC.", false);
            return;
        }
        let picked = rfd::FileDialog::new()
            .set_title("Export results")
            .set_file_name("FindForge results.csv")
            .add_filter("CSV (name, path, size, dates, type)", &["csv"])
            .add_filter("Text (one full path per line)", &["txt"])
            .save_file();
        self.release_pointer = true;
        let Some(path) = picked else { return };
        let format = export::Format::from_path(&path);
        let offset = self.utc_offset;
        // The engine handle cannot move to another thread, so resolve rows here
        // in pieces; this is quick even for millions of rows.
        match export::export(&self.engine, &hits, &path, format, offset) {
            Ok(n) => self.toast(
                format!("{} results exported.", util::fmt_count(n as u64)),
                false,
            ),
            Err(e) => self.toast(e, true),
        }
    }

    fn shell_menu(&mut self, index: usize, at: Option<egui::Pos2>, pass: u64) {
        if let Some(h) = self.hit_at(index) {
            if !self.selected.contains(&h) {
                self.select_only(index);
            } else {
                self.cursor = Some(index);
            }
        }
        if self.demo {
            // Invented files have no Explorer menu: FindForge's own actions.
            self.demo_menu = Some((at, pass));
            return;
        }
        // The clicked item first: the menu is built for its folder.
        let mut paths = self.action_paths();
        if let Some(clicked) = self.hit_at(index).map(|h| self.engine.paths(&[h])) {
            if let Some(c) = clicked.first() {
                paths.retain(|p| p != c);
                paths.insert(0, c.clone());
            }
        }
        let result = shell::context_menu(self.hwnd, &paths, true, true, true);
        self.release_pointer = true;
        match result {
            Ok(shell::MenuChoice::ShowInFolder) => self.reveal_selected(),
            Ok(shell::MenuChoice::Rename) => self.start_rename(),
            Ok(shell::MenuChoice::Rating(stars)) => self.set_rating(stars),
            Ok(shell::MenuChoice::Invoked(verb)) if verb == "delete" => {
                for p in paths {
                    self.engine.note_removed(&p);
                }
            }
            Ok(_) => {}
            Err(e) => self.toast(e, true),
        }
    }

    fn drag_out(&mut self, index: usize) {
        if let Some(h) = self.hit_at(index) {
            if !self.selected.contains(&h) {
                self.select_only(index);
            }
        }
        if self.demo {
            return;
        }
        let paths = self.action_paths();
        if paths.is_empty() {
            return;
        }
        match shell::drag_out(self.hwnd, &paths) {
            // Perhaps moved: the engine looks whether they are gone.
            Ok(true) => paths.iter().for_each(|p| self.engine.note_removed(p)),
            Ok(false) => {}
            Err(e) => self.toast(e, true),
        }
        self.release_pointer = true;
    }

    // ----------------------------------------------------------------------------------
    // Keyboard
    // ----------------------------------------------------------------------------------

    fn enter_pressed(&mut self, m: egui::Modifiers) {
        if m.alt {
            self.show_properties();
        } else if m.command {
            self.reveal_selected();
        } else {
            if self.cursor.is_none() && self.hit_count() > 0 {
                self.select_only(0);
            }
            self.open_selected();
        }
    }

    /// Carries out an Enter pressed in the search box once the results are
    /// those of the text in it.
    fn open_when_ready(&mut self, ctx: &egui::Context) {
        let Some(mut e) = self.pending_enter.take() else {
            return;
        };
        if !e.holds(&self.search) {
            return;
        }
        if self.results_current() {
            self.enter_pressed(e.modifiers);
        } else {
            self.pending_enter = Some(e);
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    pub(super) fn results_keys(&mut self, ctx: &egui::Context) {
        use super::layout::Nav;
        let in_box = self.search_has_focus;
        // The suggestions under the search box take the arrows and Enter.
        let popup = in_box && self.assist_open();
        self.open_when_ready(ctx);
        // What has the keyboard, when it is not the search box: a text field
        // or an open list keeps all keys, a button keeps Enter.
        let (elsewhere, enter_elsewhere) = {
            let focused = ctx.memory(|m| m.focused()).filter(|_| !in_box);
            let text = focused.is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some());
            let row = |id| {
                ctx.read_response(id)
                    .is_some_and(|r| self.results_area.contains_rect(r.rect))
            };
            (
                text || (!in_box && ctx.memory(|m| m.any_popup_open())),
                focused.is_some_and(|id| !row(id)),
            )
        };
        // Views: Ctrl+Shift+1…8 as in File Explorer; zoom with Ctrl+Plus,
        // Ctrl+Minus and Ctrl+0.
        let (view_key, zoom_in, zoom_out, zoom_reset, left, right) = ctx.input(|i| {
            let m = i.modifiers;
            let digits = [
                Key::Num1,
                Key::Num2,
                Key::Num3,
                Key::Num4,
                Key::Num5,
                Key::Num6,
                Key::Num7,
                Key::Num8,
            ];
            let view = if m.command && m.shift {
                digits
                    .iter()
                    .position(|k| i.key_pressed(*k))
                    .map(|p| p as u8 + 1)
            } else {
                None
            };
            let plain_ctrl = m.command && !m.shift && !m.alt;
            (
                view,
                plain_ctrl && (i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals)),
                plain_ctrl && i.key_pressed(Key::Minus),
                plain_ctrl && i.key_pressed(Key::Num0),
                i.key_pressed(Key::ArrowLeft) && !m.command && !elsewhere,
                i.key_pressed(Key::ArrowRight) && !m.command && !elsewhere,
            )
        });
        if let Some(n) = view_key.and_then(crate::settings::ViewMode::from_shortcut) {
            self.set_view(n);
        }
        if zoom_in || zoom_out {
            self.zoom_by(ctx, if zoom_in { 1.0 } else { -1.0 });
            self.scroll_to_cursor = true;
        }
        if zoom_reset {
            self.set_view(crate::settings::ViewMode::Details);
        }
        let i = ctx.input(|i| {
            (
                i.modifiers,
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::PageDown),
                i.key_pressed(Key::PageUp),
                i.key_pressed(Key::Home),
                i.key_pressed(Key::End),
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::F2),
                i.key_pressed(Key::Delete),
                i.key_pressed(Key::A),
                i.key_pressed(Key::B),
                i.key_pressed(Key::P),
            )
        });
        let (m, down, up, pgdn, pgup, home, end, enter, f2, del, a, b, pkey) = i;
        let [down, up, pgdn, pgup, home, end, enter, f2, del, a] =
            [down, up, pgdn, pgup, home, end, enter, f2, del, a].map(|k| k && !elsewhere);
        let enter = enter && !enter_elsewhere;
        let (down, up, enter) = if popup {
            (false, false, false)
        } else {
            (down, up, enter)
        };
        if down {
            self.nav(Nav::Down, m.shift);
        }
        if up {
            self.nav(Nav::Up, m.shift);
        }
        if pgdn {
            self.nav(Nav::PageDown, m.shift);
        }
        if pgup {
            self.nav(Nav::PageUp, m.shift);
        }
        if !in_box {
            if left {
                self.nav(Nav::Left, m.shift);
            }
            if right {
                self.nav(Nav::Right, m.shift);
            }
            if home {
                self.nav(Nav::Home, m.shift);
            }
            if end {
                self.nav(Nav::End, m.shift);
            }
            if del {
                self.start_delete();
            }
            if m.command && a {
                if let Some(r) = &self.results {
                    self.selected = r.hits.iter().copied().collect();
                }
            }
        }
        if enter && in_box {
            // The results may still be those of the text before the last key:
            // wait for the ones of this text.
            self.pending_enter = Some(super::app::PendingEnter::new(m));
            // Keep typing where the user left off.
            self.focus_search = true;
            ctx.request_repaint();
        } else if enter {
            self.enter_pressed(m);
        }
        if f2 {
            self.start_rename();
        }
        // Ctrl+B bookmarks; Ctrl+Shift+B (the sidebar) is handled for every page.
        if m.command && !m.shift && b {
            self.bookmark_current();
        }
        if m.command && m.shift && ctx.input(|i| i.key_pressed(Key::E)) {
            self.reveal_selected();
        }
        if m.command && pkey {
            self.settings.preview = !self.settings.preview;
            self.save_settings();
        }
        // Ctrl+C copies the files, Ctrl+Shift+C their paths (unless the user
        // is copying text out of the search box).
        let copy = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)));
        let has_selection = !self.selected.is_empty() || self.cursor.is_some();
        if m.command && m.shift && ctx.input(|i| i.key_pressed(Key::C)) && has_selection {
            self.copy_paths();
        } else if copy && has_selection && !in_box && !elsewhere {
            self.copy_files();
        }
        // Typing anywhere goes to the search box.
        if !in_box {
            let typed: String = ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Text(t) => Some(t.as_str()),
                        _ => None,
                    })
                    .collect()
            });
            if !typed.is_empty()
                && !m.command
                && !m.alt
                && ctx.memory(|mem| mem.focused().is_none())
            {
                self.search.push_str(&typed);
                self.focus_search = true;
            }
        }
    }

    // ----------------------------------------------------------------------------------
    // The view
    // ----------------------------------------------------------------------------------

    pub(super) fn search_view(&mut self, ctx: &egui::Context) {
        let p = pal_ctx(ctx);
        egui::TopBottomPanel::bottom("statusbar")
            .exact_height(32.0)
            .frame(
                Frame::new()
                    .fill(p.rail)
                    .inner_margin(Margin::symmetric(18, 0)),
            )
            .show(ctx, |ui| self.status_bar(ui));
        if self.settings.preview {
            egui::SidePanel::right("preview")
                .exact_width(340.0)
                .resizable(false)
                .frame(Frame::new().fill(p.rail).inner_margin(Margin::same(18)))
                .show(ctx, |ui| {
                    let full = ui.max_rect();
                    ui.painter().vline(
                        full.left() - 18.0,
                        full.y_range().expand(18.0),
                        Stroke::new(1.0_f32, p.border),
                    );
                    self.preview_ui(ui)
                });
        }
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(p.bg)
                    .inner_margin(Margin::symmetric(24, 14)),
            )
            .show(ctx, |ui| {
                self.search_problems(ui);
                self.chips_row(ui);
                ui.add_space(4.0);
                Frame::new()
                    .fill(p.card)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_height(ui.available_height());
                        self.table(ui);
                    });
            });
        self.columns_popup(ctx);
        self.sort_dialog(ctx);
    }

    /// Terms of the search that the parser rejects: said plainly, while the
    /// rest of the search runs without them.
    fn search_problems(&mut self, ui: &mut Ui) {
        if self.checked.bad.is_empty() {
            return;
        }
        let p = pal(ui);
        let (range, message) = self.checked.bad[0].clone();
        let term = self.search.get(range).unwrap_or("").trim().to_string();
        let more = self.checked.bad.len() - 1;
        Frame::new()
            .fill(p.danger.gamma_multiply(0.10))
            .stroke(Stroke::new(1.0_f32, p.danger.gamma_multiply(0.5)))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 5))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(Icon::WARNING.glyph()).color(p.danger));
                    if !term.is_empty() {
                        ui.label(
                            RichText::new(&term)
                                .font(egui::FontId::monospace(13.0))
                                .color(p.danger)
                                .underline(),
                        );
                    }
                    ui.label(RichText::new(&message).size(13.0).color(p.text));
                    let rest = if more > 0 {
                        format!("({more} more) Searching without these terms.")
                    } else {
                        "Searching without it.".to_string()
                    };
                    ui.label(RichText::new(rest).size(13.0).color(p.muted));
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Syntax help").size(13.0).color(p.accent),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        self.help_open = true;
                    }
                });
            });
        ui.add_space(4.0);
    }

    fn chips_row(&mut self, ui: &mut Ui) {
        let filters = self.all_filters();
        let builtin = crate::query::builtin_filters().len();
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 34.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                // Tools on the right first, so the chips know how much room is left.
                let compact = ui.available_width() < 980.0;
                let tools_width = if compact { 420.0 } else { 600.0 };
                let chips_width = (ui.available_width() - tools_width).max(0.0);
                ui.allocate_ui_with_layout(
                    vec2(chips_width, 34.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        egui::ScrollArea::horizontal()
                            .id_salt("chips")
                            .max_width(chips_width)
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                self.size_chip(ui);
                                if widgets::chip(ui, "All", None, self.filter.is_none()).clicked() {
                                    self.filter = None;
                                    self.focus_search = true;
                                }
                                for (i, f) in filters.iter().enumerate() {
                                    let active = self.filter.as_deref() == Some(f.name.as_str());
                                    let mut resp = widgets::chip(ui, &f.name, None, active);
                                    if i >= builtin {
                                        resp = resp.on_hover_text(format!(
                                            "{}\nRight-click to edit.",
                                            f.query
                                        ));
                                    }
                                    if resp.clicked() {
                                        self.filter =
                                            if active { None } else { Some(f.name.clone()) };
                                        self.focus_search = true;
                                    }
                                    if resp.secondary_clicked() && i >= builtin {
                                        self.filter_dialog = Some(FilterDialog {
                                            index: Some(i - builtin),
                                            name: f.name.clone(),
                                            query: f.query.clone(),
                                            error: None,
                                        });
                                    }
                                }
                            });
                    },
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    self.more_menu(ui);
                    ui.add_space(4.0);
                    self.view_button(ui, compact);
                    self.sort_button(ui, compact);
                    self.size_button(ui, compact);
                    ui.add_space(4.0);
                    if widgets::icon_button(ui, Icon::EXPORT, "Export the results (CSV or text)")
                        .clicked()
                    {
                        self.export_results();
                    }
                    if widgets::icon_button(ui, Icon::STAR, "Bookmark this search (Ctrl+B)")
                        .clicked()
                    {
                        self.bookmark_current();
                    }
                    if widgets::icon_button(ui, Icon::COLUMNS, "Choose columns").clicked() {
                        // A click on the button while the chooser is open has
                        // already closed it (it closes on any press outside).
                        let now = ui.input(|i| i.time);
                        if now - self.columns_closed_at > 0.4 {
                            self.columns_open = true;
                        }
                    }
                    let pv = widgets::icon_button(ui, Icon::PREVIEW, "Preview pane (Ctrl+P)");
                    if self.settings.preview {
                        let p = pal(ui);
                        ui.painter().rect_stroke(
                            pv.rect.shrink(2.0),
                            CornerRadius::same(8),
                            Stroke::new(1.0_f32, p.accent.gamma_multiply(0.7)),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if pv.clicked() {
                        self.settings.preview = !self.settings.preview;
                        self.save_settings();
                    }
                    if widgets::icon_button(ui, Icon::ADD, "New filter").clicked() {
                        self.filter_dialog = Some(FilterDialog {
                            index: None,
                            name: String::new(),
                            query: self.search.trim().to_string(),
                            error: None,
                        });
                    }
                });
            },
        );
    }

    /// The "more" button: every action on the selection, for mouse users.
    fn more_menu(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let has = !self.selected.is_empty() || self.cursor.is_some();
        let button = egui::Button::new(RichText::new(Icon::MORE.glyph()).size(15.0).color(p.muted))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(8))
            .min_size(vec2(32.0, 32.0));
        let resp = ui
            .add(button)
            .on_hover_text("Actions for the selected results");
        let mut act: Option<u8> = None;
        let popup_id = ui.make_persistent_id("more-actions");
        if resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup_id));
        }
        egui::popup::popup_below_widget(
            ui,
            popup_id,
            &resp,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                ui.set_min_width(250.0);
                self.action_items(ui, has, &mut act);
            },
        );
        self.run_action(act);
    }

    /// Every action on the selection: the "more" button's menu and, in the
    /// demo, the right-click menu (the real one is the Explorer menu).
    fn action_items(&mut self, ui: &mut Ui, has: bool, act: &mut Option<u8>) {
        let p = pal(ui);
        let mut item = |ui: &mut Ui, n: u8, icon: Icon, label: &str, keys: &str| {
            let text = icon.with(label);
            let b = ui.add_enabled(
                has,
                egui::Button::new(text).shortcut_text(keys).frame(false),
            );
            if b.clicked() {
                *act = Some(n);
                ui.memory_mut(|m| m.close_popup());
            }
        };
        item(ui, 1, Icon::OPEN, "Open", "Enter");
        item(ui, 9, Icon::APP, "Open with…", "");
        item(ui, 2, Icon::FOLDER_OPEN, "Show in folder", "Ctrl+Shift+E");
        ui.separator();
        item(ui, 3, Icon::COPY, "Copy", "Ctrl+C");
        item(ui, 4, Icon::LINK, "Copy full path", "Ctrl+Shift+C");
        item(ui, 5, Icon::DOCUMENT, "Copy name", "");
        ui.separator();
        item(ui, 6, Icon::RENAME, "Rename…", "F2");
        item(ui, 7, Icon::DELETE, "Move to Recycle Bin…", "Del");
        item(ui, 8, Icon::INFO, "Properties", "Alt+Enter");
        ui.separator();
        ui.label(RichText::new("Rating").size(12.0).color(p.faint));
        for stars in (0..=5u8).rev() {
            let (r, resp) =
                ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
            let resp = if has {
                resp
            } else {
                resp.on_hover_text("Select files first.")
            };
            if resp.hovered() && has {
                ui.painter().rect_filled(r, CornerRadius::same(5), p.hover);
            }
            let stars_rect = Rect::from_min_size(r.min + vec2(8.0, 0.0), vec2(96.0, r.height()));
            let dim = if has { 1.0 } else { 0.4 };
            widgets::paint_stars(
                ui,
                stars_rect,
                stars,
                star_color(&p).gamma_multiply(dim),
                p.faint.gamma_multiply(0.7 * dim),
            );
            let label = match stars {
                0 => "No rating".to_string(),
                1 => "1 star".to_string(),
                n => format!("{n} stars"),
            };
            ui.painter().text(
                r.left_center() + vec2(110.0, 0.0),
                Align2::LEFT_CENTER,
                label,
                regular(13.0),
                if has { p.text } else { p.faint },
            );
            if resp.clicked() && has {
                *act = Some(20 + stars);
                ui.memory_mut(|m| m.close_popup());
            }
        }
        ui.separator();
        ui.menu_button(Icon::GRID.with("View"), |ui| self.view_menu_items(ui));
        if ui
            .add(egui::Button::new(Icon::SORT.with("Sort by…")).frame(false))
            .clicked()
        {
            *act = Some(31);
            ui.memory_mut(|m| m.close_popup());
        }
        ui.separator();
        let shown = self
            .settings
            .columns
            .iter()
            .any(|c| c.id == "rating" && c.visible);
        let label = if shown {
            "Hide the Rating column"
        } else {
            "Show the Rating column"
        };
        if ui
            .add(egui::Button::new(Icon::COLUMNS.with(label)).frame(false))
            .clicked()
        {
            *act = Some(30);
            ui.memory_mut(|m| m.close_popup());
        }
    }

    /// The demo's right-click menu (FindForge's own actions), at the mouse
    /// or, for screenshots, next to the focused item.
    pub(super) fn demo_menu_ui(&mut self, ctx: &egui::Context) {
        let Some((at, born)) = self.demo_menu else {
            return;
        };
        if self.tab != Tab::Search {
            self.demo_menu = None;
            return;
        }
        let pos = at
            .or_else(|| {
                self.cursor_rect
                    .map(|r| r.left_top() + vec2(150.0, r.height() - 6.0))
            })
            .unwrap_or(pos2(420.0, 220.0));
        let has = !self.selected.is_empty() || self.cursor.is_some();
        let mut act = None;
        let area = egui::Area::new(egui::Id::new("demo-context-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .constrain(true)
            .show(ctx, |ui| {
                Frame::menu(ui.style()).show(ui, |ui| {
                    ui.set_min_width(250.0);
                    ui.set_max_width(280.0);
                    let p = pal(ui);
                    ui.label(
                        RichText::new("Demo: FindForge's actions. On real files this is the Explorer menu, with Show in folder at the top.")
                            .size(11.5)
                            .color(p.faint),
                    );
                    ui.separator();
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.spacing_mut().interact_size.y = 26.0;
                    ui.spacing_mut().button_padding = vec2(6.0, 3.0);
                    ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                        self.action_items(ui, has, &mut act);
                    });
                });
            });
        let fresh = ctx.cumulative_pass_nr() <= born + 1;
        let pointer = ctx.input(|i| i.pointer.interact_pos());
        let clicked_outside = ctx.input(|i| i.pointer.any_pressed())
            && !pointer.is_some_and(|p| area.response.rect.contains(p));
        if act.is_some() || (!fresh && clicked_outside) {
            self.demo_menu = None;
        }
        self.run_action(act);
    }

    fn run_action(&mut self, act: Option<u8>) {
        match act {
            Some(1) => self.open_selected(),
            Some(2) => self.reveal_selected(),
            Some(3) => self.copy_files(),
            Some(4) => self.copy_paths(),
            Some(5) => self.copy_names(),
            Some(6) => self.start_rename(),
            Some(7) => self.start_delete(),
            Some(8) => self.show_properties(),
            Some(9) => self.open_with_selected(),
            Some(n @ 20..=25) => self.set_rating(n - 20),
            Some(31) => self.sort_open = true,
            Some(30) => {
                if let Some(c) = self.settings.columns.iter_mut().find(|c| c.id == "rating") {
                    c.visible = !c.visible;
                }
                self.save_settings();
            }
            _ => {}
        }
    }

    fn columns_popup(&mut self, ctx: &egui::Context) {
        if !self.columns_open {
            return;
        }
        let p = pal_ctx(ctx);
        let mut changed = false;
        let mut close = false;
        let area = egui::Area::new(egui::Id::new("columns-popup"))
            .order(egui::Order::Foreground)
            .anchor(
                Align2::RIGHT_TOP,
                vec2(
                    if self.settings.preview {
                        -470.0
                    } else {
                        -130.0
                    },
                    118.0,
                ),
            )
            .show(ctx, |ui| {
                Frame::new()
                    .fill(p.card)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_width(210.0);
                        ui.label(RichText::new("Columns").font(semibold(15.0)));
                        ui.add_space(2.0);
                        for c in self.settings.columns.iter_mut() {
                            let label = column_label(&c.id);
                            if c.id == "name" {
                                // Always shown.
                                let mut on = true;
                                widgets::checkbox(ui, &mut on, label);
                            } else if widgets::checkbox(ui, &mut c.visible, label).changed() {
                                changed = true;
                            }
                        }
                        ui.add_space(6.0);
                        ui.allocate_ui_with_layout(
                            vec2(ui.available_width(), 34.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                if widgets::ghost_button(ui, "Reset").clicked() {
                                    self.settings.columns = default_columns();
                                    changed = true;
                                }
                                if widgets::primary_button(ui, "Done", true).clicked() {
                                    close = true;
                                }
                            },
                        );
                    });
            });
        if changed {
            self.save_settings();
        }
        let outside_click = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .map(|pos| !area.response.rect.contains(pos))
                    .unwrap_or(false)
        });
        if close || (outside_click && !self.taking_screenshot()) {
            self.columns_open = false;
            self.columns_closed_at = ctx.input(|i| i.time);
        }
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let full = ui.max_rect();
        ui.painter().hline(
            full.x_range().expand(18.0),
            full.top(),
            Stroke::new(1.0_f32, p.border),
        );
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let small = |t: String, c: Color32| RichText::new(t).size(12.5).color(c);
            match &self.results {
                Some(r) if r.error.is_some() => {
                    ui.label(small(
                        format!(
                            "{}  {}",
                            Icon::WARNING.glyph(),
                            r.error.clone().unwrap_or_default()
                        ),
                        p.danger,
                    ));
                }
                Some(r) => {
                    let n = r.hits.len();
                    let what = if n == 1 { "object" } else { "objects" };
                    ui.label(small(
                        format!("{} {what}", util::fmt_count(n as u64)),
                        p.text,
                    ));
                    if !self.selected.is_empty() {
                        let sel = self.selected.len();
                        let size = if sel <= 100_000 {
                            let total = self.engine.total_size(self.selected.iter().copied());
                            format!(" · {}", util::fmt_size(total))
                        } else {
                            String::new()
                        };
                        ui.label(small(
                            format!("{} selected{size}", util::fmt_count(sel as u64)),
                            p.accent,
                        ));
                    } else if n > 0 {
                        ui.label(small(util::fmt_size(r.total_bytes), p.muted));
                    }
                    if let Some(c) = &r.content {
                        ui.label(small(content_note(c), p.muted)).on_hover_text(
                            "content: reads plain-text files of up to 32 MB. Other files are skipped.",
                        );
                    }
                    if let Some(note) = r.rating.as_ref().and_then(rating_note) {
                        if !self.taking_screenshot() {
                            ui.label(small(note, p.muted)).on_hover_text(
                                "Ratings are read from the files once and remembered until a file changes.",
                            );
                        }
                    }
                    let took = r.took.as_secs_f64() * 1000.0;
                    let took = if self.taking_screenshot() { 4.0 } else { took };
                    ui.label(small(fmt_took(took), p.faint));
                    let rating_progress = if self.reading_files() {
                        self.engine.rating_progress()
                    } else {
                        None
                    };
                    if let Some((done, total)) = rating_progress {
                        ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                        ui.label(small(
                            format!(
                                "Reading ratings {} of {}",
                                util::fmt_count(done as u64),
                                util::fmt_count(total as u64)
                            ),
                            p.muted,
                        ));
                        let frac = if total > 0 { done as f32 / total as f32 } else { 0.0 };
                        ui.add(
                            egui::ProgressBar::new(frac)
                                .desired_width(110.0)
                                .desired_height(6.0)
                                .fill(p.accent),
                        );
                        if ui
                            .add(egui::Button::new(small("Stop".into(), p.accent)).frame(false))
                            .on_hover_text("Stop reading ratings and show the results with what is known; the rest count as unrated.")
                            .clicked()
                        {
                            self.engine.stop_rating_reads();
                        }
                    } else if self.reading_files() {
                        ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                        let what = if self.submitted_reads_content() {
                            "Looking inside files…"
                        } else {
                            "Reading ratings…"
                        };
                        ui.label(small(what.into(), p.muted));
                    }
                }
                None => {
                    ui.label(small("Searching…".into(), p.muted));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Zoom: Details … Extra large icons, like Ctrl+mouse wheel.
                if ui.available_width() > 420.0 {
                    let mut level = super::layout::zoom_level(
                        self.settings.view_mode,
                        self.settings.icon_size,
                    );
                    let before = level;
                    ui.spacing_mut().slider_width = 90.0;
                    let r = ui
                        .add(
                            egui::Slider::new(&mut level, 0.0..=super::layout::ZOOM_MAX)
                                .show_value(false),
                        )
                        .on_hover_text(format!(
                            "View: {} (Ctrl+mouse wheel, Ctrl+Plus, Ctrl+Minus; Ctrl+0 goes back to Details)",
                            self.settings.view_mode.label()
                        ));
                    if r.changed() && level != before {
                        self.set_zoom_level(level);
                    }
                    ui.label(small(Icon::ZOOM_IN.glyph().to_string(), p.faint));
                }
                let (text, color, spin) = index_summary(&self.status, p.ok, p.warn, p.muted);
                let total = util::fmt_count(self.status.total_entries as u64);
                ui.label(small(format!("{total} indexed"), p.faint));
                ui.label(small(text, p.muted));
                if spin {
                    ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                } else {
                    let (dot, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4.0, color);
                }
            });
        });
    }

    fn table_header(&mut self, ui: &mut Ui, cols: &[ColumnBox], rect: Rect) {
        let p = pal(ui);
        ui.painter().hline(
            rect.x_range().shrink(4.0),
            rect.bottom() - 1.0,
            Stroke::new(1.0_f32, p.border),
        );
        let levels = self.sort_levels();
        let multi = levels.len() > 1;
        let mut new_sort: Option<(String, bool, bool)> = None;
        let mut resized = false;
        let mut open_chooser = false;
        for c in cols {
            let id = self.settings.columns[c.index].id.clone();
            let right_aligned = id == "size";
            let pad_left = if id == "name" { 36.0 } else { 8.0 };
            let r = Rect::from_min_max(
                pos2(c.x + pad_left, rect.top()),
                pos2(c.x + c.width - 10.0, rect.bottom()),
            );
            let resp = ui
                .interact(r, ui.id().with(("hdr", c.index)), Sense::click())
                .on_hover_text(format!(
                    "Sort by {}. Shift+click: then by this column (again to flip). Ctrl+Shift+click: remove it.",
                    column_label(&id).to_lowercase()
                ));
            let level = levels
                .iter()
                .position(|(k, _)| SortKey::from_id(k) == SortKey::from_id(&id));
            let active = level.is_some();
            let color = if active {
                p.text
            } else if resp.hovered() {
                p.muted
            } else {
                p.faint
            };
            let arrow_glyph = match level {
                None => String::new(),
                Some(l) => {
                    let g = if levels[l].1 {
                        Icon::SORT_UP.glyph()
                    } else {
                        Icon::SORT_DOWN.glyph()
                    };
                    if multi {
                        format!("{g}{}", l + 1)
                    } else {
                        g.to_string()
                    }
                }
            };
            let arrow = arrow_glyph.as_str();
            let title = column_title(&id);
            if right_aligned {
                widgets::text_in_right(
                    ui,
                    r,
                    format!("{arrow} {title}").trim(),
                    semibold(12.0),
                    color,
                );
            } else {
                widgets::text_in(
                    ui,
                    r,
                    format!("{title} {arrow}").trim(),
                    semibold(12.0),
                    color,
                );
            }
            if resp.clicked() {
                let m = ui.input(|i| i.modifiers);
                new_sort = Some((id.clone(), m.shift, m.command));
            }
            if resp.secondary_clicked() {
                open_chooser = true;
            }
            // Drag the right edge to resize.
            let grip = Rect::from_min_max(
                pos2(c.x + c.width - 5.0, rect.top() + 4.0),
                pos2(c.x + c.width + 5.0, rect.bottom() - 4.0),
            );
            let g = ui.interact(grip, ui.id().with(("grip", c.index)), Sense::drag());
            if g.hovered() || g.dragged() {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                ui.painter().vline(
                    grip.center().x,
                    grip.y_range(),
                    Stroke::new(1.0_f32, p.accent.gamma_multiply(0.8)),
                );
            }
            if g.dragged() {
                let w = &mut self.settings.columns[c.index].width;
                *w = (*w + g.drag_delta().x).clamp(60.0, 1200.0);
            }
            if g.drag_stopped() {
                resized = true;
            }
        }
        if let Some((key, shift, ctrl)) = new_sort {
            if self.checked.sort.is_some() {
                self.toast(
                    "The search box sorts with sort:. Remove it to sort with the column headers.",
                    false,
                );
            } else {
                let mut lv = levels.clone();
                super::layout::header_click(&mut lv, &key, shift, ctrl);
                self.set_sort_levels(lv);
            }
        }
        if resized {
            self.save_settings();
        }
        if open_chooser {
            self.columns_open = true;
        }
    }

    fn table(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        // States without a list.
        let total = self.hit_count();
        if self.status.total_entries == 0 && self.status.busy {
            let (text, _, _) = index_summary(&self.status, p.ok, p.warn, p.muted);
            widgets::busy_state(
                ui,
                "Building the index",
                &format!("{text}. Results appear as soon as the first drive is ready."),
            );
            return;
        }
        match &self.results {
            None => {
                widgets::busy_state(ui, "Searching", "One moment…");
                return;
            }
            Some(r) if r.error.is_some() => {
                let e = r.error.clone().unwrap_or_default();
                widgets::empty_state(ui, Icon::WARNING, p.warn, "This search has a problem", &e);
                ui.vertical_centered(|ui| {
                    if widgets::ghost_button(ui, &Icon::HELP.with("Search syntax")).clicked() {
                        self.help_open = true;
                    }
                });
                return;
            }
            Some(_) if total == 0 => {
                let hint = if self.status.total_entries == 0 {
                    "Nothing is indexed yet. Choose what to index in Settings."
                } else if self.reading_files() {
                    if self.submitted_reads_content() {
                        "Still looking inside files…"
                    } else {
                        "Still reading ratings…"
                    }
                } else if self.results.as_ref().is_some_and(|r| r.rating.is_some())
                    && self
                        .results
                        .as_ref()
                        .and_then(|r| r.query.as_ref())
                        .is_some_and(|q| q.has_rating())
                {
                    "No file with that rating. Ratings are read from pictures, music, videos and documents whose type can store one."
                } else if self.results.as_ref().is_some_and(|r| r.content.is_some()) {
                    if self.demo {
                        "Demo: the invented files have no contents to look inside."
                    } else {
                        "No file with that text inside. content: reads plain-text files of up to 32 MB; check the other words of the search too."
                    }
                } else if self.filter.is_some() || self.size_limit.is_active() {
                    "Nothing matches the search together with the filters. Clear them, or try fewer words."
                } else {
                    "Check the spelling, or try fewer words. Terms are matched against names; add a backslash to match folders in the path."
                };
                // Say what narrowed the search down, and offer to undo it.
                let mut active: Vec<String> = Vec::new();
                if let Some(f) = &self.filter {
                    active.push(format!("filter \"{f}\""));
                }
                if self.size_limit.is_active() {
                    active.push(format!("size {}", self.size_limit.label()));
                }
                let title = if active.is_empty() {
                    "No files match".to_string()
                } else {
                    format!("No files match with {}", active.join(" and "))
                };
                widgets::empty_state(ui, Icon::SEARCH, p.muted, &title, hint);
                if !active.is_empty() {
                    ui.vertical_centered(|ui| {
                        if widgets::ghost_button(ui, &Icon::CLOSE.with("Clear filters")).clicked() {
                            self.filter = None;
                            self.set_size_limit(crate::size_limit::SizeLimit::default());
                            self.focus_search = true;
                        }
                    });
                }
                return;
            }
            Some(_) => {}
        }

        let full = ui.available_rect_before_wrap();
        self.results_area = full;
        ui.set_clip_rect(full.intersect(ui.clip_rect()));
        if self.settings.view_mode != crate::settings::ViewMode::Details {
            self.grid_view(ui);
            return;
        }
        // Ctrl+wheel: from Details to List and the icon views.
        let (offset_now, _) = self.list_view;
        self.zoom_results(ui, full, |pos| {
            let y = pos.y - full.top() - HEADER_H;
            let i = ((y + offset_now) / ROW_H).floor();
            (i >= 0.0 && (i as usize) < total).then_some((i as usize, y.max(0.0)))
        });
        let (header_rect, _) = ui.allocate_exact_size(vec2(full.width(), HEADER_H), Sense::hover());
        let cols = layout_columns(
            &self.settings.columns,
            header_rect.left(),
            header_rect.width() - 10.0,
        );
        self.table_header(ui, &cols, header_rect);

        // Scroll so that the cursor row is visible.
        let mut area = egui::ScrollArea::vertical()
            .id_salt("results")
            .auto_shrink([false, false]);
        if let Some((i, at)) = self.zoom_anchor.take().filter(|(i, _)| *i < total) {
            // Back from another view: the item under the mouse stays put.
            self.scroll_to_cursor = false;
            area = area.vertical_scroll_offset((i as f32 * ROW_H - at).max(0.0));
        }
        if self.scroll_to_cursor {
            self.scroll_to_cursor = false;
            if let Some(c) = self.cursor {
                let (offset, height) = self.list_view;
                let top = c as f32 * ROW_H;
                if top < offset {
                    area = area.vertical_scroll_offset(top);
                } else if top + ROW_H > offset + height && height > 0.0 {
                    area = area.vertical_scroll_offset(top + ROW_H - height);
                }
            }
        }
        let results = self.results.clone().expect("checked above");
        let query = results.query.clone();
        let mut events: Vec<RowEvent> = Vec::new();
        let offset_secs = self.utc_offset;
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut bg_menu = false;
        let mut bg_click = false;
        let out = area.show_rows(ui, ROW_H, total, |ui, range| {
            // The empty space below the rows: a click clears the selection,
            // a right-click opens the view menu.
            let viewport = ui.clip_rect();
            let below = Rect::from_min_max(
                pos2(viewport.left(), ui.min_rect().top() + total as f32 * ROW_H),
                viewport.max,
            );
            if below.height() > 1.0 {
                let bg = ui.interact(below, ui.id().with("below-rows"), Sense::click());
                bg_menu = bg.secondary_clicked();
                bg_click = bg.clicked();
                bg.context_menu(|ui| self.view_menu_items(ui));
            }
            // Fetch what is on screen (plus a margin) in one go.
            let cached = self.row_cache.results_id == results.id
                && self.row_cache.epoch == self.engine.epoch()
                && range.start >= self.row_cache.start
                && range.end <= self.row_cache.start + self.row_cache.rows.len();
            if !cached {
                let start = range.start.saturating_sub(20);
                let end = (range.end + 20).min(total);
                self.row_cache = RowCache {
                    results_id: results.id,
                    epoch: self.engine.epoch(),
                    start,
                    rows: self.engine.rows(&results.hits[start..end]),
                };
            }
            for index in range {
                let row = self.row_cache.rows[index - self.row_cache.start].clone();
                let hit = results.hits[index];
                let (rect, resp) = ui.allocate_exact_size(
                    vec2(ui.available_width(), ROW_H),
                    Sense::click_and_drag(),
                );
                let selected = self.selected.contains(&hit);
                let is_cursor = self.cursor == Some(index);
                let body = rect.shrink2(vec2(0.0, 1.0));
                if selected {
                    ui.painter()
                        .rect_filled(body, CornerRadius::same(7), p.selected);
                } else if resp.hovered() {
                    ui.painter()
                        .rect_filled(body, CornerRadius::same(7), p.hover);
                }
                if is_cursor && !self.search_has_focus {
                    ui.painter().rect_stroke(
                        body,
                        CornerRadius::same(7),
                        Stroke::new(1.0_f32, p.accent.gamma_multiply(0.55)),
                        egui::StrokeKind::Inside,
                    );
                }
                self.paint_row(ui, &p, rect, &cols, &row, query.as_deref(), offset_secs);
                if is_cursor {
                    self.cursor_rect = Some(rect);
                }
                let resp = self.with_path_tip(ui, resp, &row, is_cursor);
                let m = ui.input(|i| i.modifiers);
                if resp.double_clicked() {
                    events.push(RowEvent::Open(index));
                } else if resp.clicked() {
                    events.push(RowEvent::Click {
                        index,
                        ctrl: m.command,
                        shift: m.shift,
                    });
                }
                if resp.secondary_clicked() {
                    events.push(RowEvent::Menu(index));
                }
                if resp.drag_started_by(egui::PointerButton::Primary) {
                    events.push(RowEvent::Drag(index));
                }
            }
        });
        self.list_view = (out.state.offset.y, out.inner_rect.height());
        self.grid = Some(super::layout::Grid::new(
            crate::settings::ViewMode::Details,
            16.0,
            total,
            out.inner_rect.width(),
            out.inner_rect.height(),
        ));
        if bg_click && !ui.input(|i| i.modifiers.command) {
            self.selected.clear();
        }
        let _ = bg_menu;
        self.run_row_events(ui, events);
    }

    /// The full-path tooltip of an item, in every view. For screenshots
    /// (`--view path-tooltip`) the focused item's tooltip is shown without
    /// a mouse.
    pub(super) fn with_path_tip(
        &mut self,
        ui: &Ui,
        resp: egui::Response,
        row: &crate::engine::Row,
        is_cursor: bool,
    ) -> egui::Response {
        if self.force_path_tip && is_cursor && self.demo_menu.is_none() {
            let tip = super::pathtip::build(row, self.utc_offset);
            let at = resp.rect.left_bottom() + vec2(180.0, 6.0);
            egui::show_tooltip_at(
                ui.ctx(),
                ui.layer_id(),
                resp.id.with("forced-tip"),
                at,
                |ui| super::pathtip::show(ui, &tip),
            );
            return resp;
        }
        if !resp.hovered() || self.band.is_some() || self.demo_menu.is_some() {
            return resp;
        }
        let offset = self.utc_offset;
        let row = row.clone();
        resp.on_hover_ui_at_pointer(move |ui| {
            let tip = super::pathtip::build(&row, offset);
            super::pathtip::show(ui, &tip);
        })
    }

    /// Clicks, double-clicks, right-clicks and drags on items of any view.
    pub(super) fn run_row_events(&mut self, ui: &mut Ui, events: Vec<RowEvent>) {
        for ev in events {
            match ev {
                RowEvent::Click { index, ctrl, shift } => {
                    if shift {
                        self.select_range(index, ctrl);
                    } else if ctrl {
                        if let Some(h) = self.hit_at(index) {
                            if !self.selected.remove(&h) {
                                self.selected.insert(h);
                            }
                        }
                        self.cursor = Some(index);
                        self.anchor = Some(index);
                    } else {
                        self.select_only(index);
                    }
                    ui.memory_mut(|m| m.surrender_focus(egui::Id::new("search-box")));
                }
                RowEvent::Open(index) => {
                    self.select_only(index);
                    self.open_selected();
                }
                RowEvent::Menu(index) => {
                    let at = ui.input(|i| i.pointer.interact_pos());
                    let pass = ui.ctx().cumulative_pass_nr();
                    self.shell_menu(index, at, pass);
                }
                RowEvent::Drag(index) => self.drag_out(index),
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_row(
        &mut self,
        ui: &Ui,
        p: &Palette,
        rect: Rect,
        cols: &[ColumnBox],
        row: &Row,
        query: Option<&crate::query::Query>,
        offset_secs: i32,
    ) {
        if !row.exists {
            // Deleted since the search ran; the list refreshes within a second.
            return;
        }
        let dim = row.flags & (crate::index::flags::HIDDEN | crate::index::flags::SYSTEM) != 0;
        let name_color = if dim { p.muted } else { p.text };
        for c in cols {
            let id = self.settings.columns[c.index].id.as_str().to_owned();
            let cell = Rect::from_min_max(
                pos2(c.x + 8.0, rect.top()),
                pos2(c.x + c.width - 10.0, rect.bottom()),
            );
            if cell.width() < 6.0 {
                continue;
            }
            match id.as_str() {
                "name" => {
                    let icon =
                        Rect::from_center_size(pos2(c.x + 20.0, rect.center().y), vec2(18.0, 18.0));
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
                    let text_rect = Rect::from_min_max(pos2(c.x + 36.0, rect.top()), cell.max);
                    let ranges = query.map(|q| q.highlights(&row.name)).unwrap_or_default();
                    // Right-to-left names are drawn by Windows so letters join
                    // and runs are ordered; it also says where the matched
                    // letters ended up.
                    if super::bidi::needs_native(&row.name)
                        && super::bidi::paint_marked(
                            ui, text_rect, &row.name, 14.0, name_color, p.accent, &ranges,
                        )
                        .is_some()
                    {
                        continue;
                    }
                    let job = name_job(&row.name, &ranges, name_color, p.accent, text_rect.width());
                    let galley = ui.fonts(|f| f.layout_job(job));
                    ui.painter().galley(
                        pos2(
                            text_rect.left(),
                            text_rect.center().y - galley.size().y / 2.0,
                        ),
                        galley,
                        name_color,
                    );
                }
                "path" => {
                    widgets::text_in(ui, cell, &row.dir, regular(13.5), p.muted);
                }
                "size" => {
                    if !row.is_dir {
                        widgets::text_in_right(
                            ui,
                            cell,
                            &util::fmt_size(row.size),
                            regular(13.5),
                            p.text,
                        );
                    }
                }
                "modified" => {
                    widgets::text_in(
                        ui,
                        cell,
                        &util::fmt_time(row.mtime, offset_secs),
                        regular(13.5),
                        p.muted,
                    );
                }
                "created" => {
                    widgets::text_in(
                        ui,
                        cell,
                        &util::fmt_time(row.ctime, offset_secs),
                        regular(13.5),
                        p.muted,
                    );
                }
                "rating" => {
                    let path = row.full_path();
                    let ratings = self.engine.ratings().clone();
                    match ratings.lookup(&path, &row.ext, row.is_dir, row.mtime, row.size) {
                        crate::rating::Lookup::Known(v) => {
                            widgets::paint_stars(
                                ui,
                                cell,
                                crate::rating::stars(v),
                                star_color(p),
                                p.faint.gamma_multiply(0.55),
                            );
                        }
                        crate::rating::Lookup::Pending => {
                            widgets::paint_stars(
                                ui,
                                cell,
                                0,
                                star_color(p),
                                p.faint.gamma_multiply(0.22),
                            );
                        }
                        crate::rating::Lookup::NotApplicable => {}
                    }
                }
                _ => {
                    let t = self.type_name(&row.ext, row.is_dir);
                    widgets::text_in(ui, cell, &t, regular(13.5), p.muted);
                }
            }
        }
    }

    /// For screenshots: selects rows / opens a dialog once results are in.
    pub(super) fn run_demo_select(&mut self) {
        let Some(sel) = self.pending_demo_select.take() else {
            return;
        };
        if !self.demo || self.hit_count() == 0 {
            return;
        }
        let n = self.hit_count();
        match sel {
            DemoSelect::Rows(rows) => {
                for (k, r) in rows.iter().filter(|r| **r < n).enumerate() {
                    if k == 0 {
                        self.select_only(*r);
                    } else if let Some(h) = self.hit_at(*r) {
                        self.selected.insert(h);
                    }
                }
            }
            DemoSelect::Menu(rows) => {
                for (k, r) in rows.iter().filter(|r| **r < n).enumerate() {
                    if k == 0 {
                        self.select_only(*r);
                    } else if let Some(h) = self.hit_at(*r) {
                        self.selected.insert(h);
                    }
                }
                self.cursor = rows.first().copied().filter(|r| *r < n);
                self.demo_menu = Some((None, u64::MAX - 1));
            }
            DemoSelect::Rename(r) => {
                self.select_only(r.min(n - 1));
                self.start_rename();
            }
            DemoSelect::Delete(rows) => {
                for r in rows.iter().filter(|r| **r < n) {
                    if let Some(h) = self.hit_at(*r) {
                        self.selected.insert(h);
                    }
                }
                self.cursor = rows.first().copied();
                self.start_delete();
            }
        }
        let _ = Tab::Search;
    }
}

/// What the demo says instead of opening Explorer.
pub(super) fn demo_reveal_notice(items: usize, folders: usize) -> String {
    let what = if items == 1 {
        "the item".to_string()
    } else {
        format!("{items} items")
    };
    let windows = if folders == 1 {
        "File Explorer".to_string()
    } else {
        format!("{folders} File Explorer windows (one per folder)")
    };
    format!(
        "Demo: this would show {what} selected in {windows}. Nothing is opened for invented files."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::default_columns;

    #[test]
    fn demo_reveal_notice_counts_items_and_folders() {
        assert_eq!(
            demo_reveal_notice(1, 1),
            "Demo: this would show the item selected in File Explorer. Nothing is opened for invented files."
        );
        assert!(demo_reveal_notice(3, 2).contains("3 items selected in 2 File Explorer windows"));
    }

    #[test]
    fn columns_fill_the_width() {
        let mut cols = default_columns();
        let boxes = layout_columns(&cols, 10.0, 1400.0);
        // "created" is hidden by default.
        assert_eq!(boxes.len(), 5);
        assert_eq!(boxes[0].x, 10.0);
        let total: f32 = boxes.iter().map(|b| b.width).sum();
        assert!((total - 1400.0).abs() < 0.01);
        for w in boxes.windows(2) {
            assert!((w[0].x + w[0].width - w[1].x).abs() < 0.01);
        }
        // The path column takes the spare room.
        let path = boxes.iter().find(|b| cols[b.index].id == "path").unwrap();
        assert!(path.width > cols[path.index].width);
        // Too narrow: the path and name columns give way together.
        let wanted: f32 = boxes.iter().map(|b| cols[b.index].width).sum();
        let tight = layout_columns(&cols, 0.0, wanted - 100.0);
        let total: f32 = tight.iter().map(|b| b.width).sum();
        assert!((total - (wanted - 100.0)).abs() < 0.01);
        assert!(tight[0].width < cols[0].width && tight[1].width < cols[1].width);
        let tighter = layout_columns(&cols, 0.0, 640.0);
        let total: f32 = tighter.iter().map(|b| b.width).sum();
        assert!((total - 640.0).abs() < 0.01, "{total}");
        assert!(tighter[0].width < cols[0].width && tighter[0].width >= 170.0);
        // Far too narrow: the minimum widths are kept (the table is cut off).
        let narrow = layout_columns(&cols, 0.0, 300.0);
        assert_eq!(narrow[0].width, 170.0);
        // Without the path column the name column stretches.
        for c in cols.iter_mut() {
            if c.id == "path" {
                c.visible = false;
            }
        }
        let boxes = layout_columns(&cols, 0.0, 1400.0);
        assert_eq!(boxes.len(), 4);
        assert!(boxes[0].width > cols[0].width);
    }

    #[test]
    fn highlighted_names_keep_their_text() {
        let job = name_job(
            "Annual report.pdf",
            std::slice::from_ref(&(7..13)),
            Color32::WHITE,
            Color32::RED,
            300.0,
        );
        assert_eq!(job.text, "Annual report.pdf");
        assert_eq!(job.sections.len(), 3);
        // Ranges that do not fit the text are ignored rather than trusted.
        let job = name_job(
            "résumé",
            &[1..2, 0..99, 3..3],
            Color32::WHITE,
            Color32::RED,
            300.0,
        );
        assert_eq!(job.text, "résumé");
        let job = name_job("abc", &[], Color32::WHITE, Color32::RED, 300.0);
        assert_eq!(job.sections.len(), 1);
    }

    #[test]
    fn status_bar_wording() {
        assert_eq!(fmt_took(4.04), "4.0 ms");
        assert_eq!(fmt_took(43.6), "44 ms");
        assert_eq!(fmt_took(2340.0), "2.3 s");
        let mut c = crate::query::ContentStats {
            searched: 1,
            skipped: 0,
            limited: false,
        };
        assert_eq!(content_note(&c), "looked inside 1 file");
        c.searched = 1200;
        c.skipped = 3;
        c.limited = true;
        let note = content_note(&c);
        assert!(
            note.starts_with("looked inside 1,200 files, skipped 3 files"),
            "{note}"
        );
        assert!(note.contains("narrow"));
    }

    #[test]
    fn titles() {
        for c in default_columns() {
            assert!(!column_title(&c.id).is_empty());
            assert_eq!(
                column_title(&c.id).to_lowercase(),
                column_label(&c.id).to_lowercase()
            );
        }
    }
}
