//! The result views other than Details: List, Small / Medium / Large /
//! Extra large icons, Tiles and Content. Only the items in view are laid
//! out, fetched from the index and given thumbnails, so a million results
//! scroll as smoothly as ten.

use super::app::{App, RowCache};
use super::icons;
use super::layout::{self, Grid};
use super::results::{name_job_wrapped, star_color, RowEvent};
use super::theme::{pal, regular, Palette};
use super::thumbcache::{request_for, Thumb};
use super::widgets;
use crate::engine::Row;
use crate::settings::ViewMode;
use crate::util;
use eframe::egui::{
    self, pos2, vec2, Align, Color32, CornerRadius, Rect, Sense, Stroke, TextureHandle, Ui,
};

impl App {
    /// Ctrl+wheel over the results: bigger or smaller items, in every view.
    /// `anchor` finds the item under a screen point (and its distance from
    /// the top / left of the view), so it stays put while the view changes.
    pub(super) fn zoom_results(
        &mut self,
        ui: &Ui,
        area: Rect,
        anchor: impl Fn(egui::Pos2) -> Option<(usize, f32)>,
    ) {
        let (zoom, pointer) = ui.input(|i| (i.zoom_delta(), i.pointer.hover_pos()));
        let Some(pointer) = pointer.filter(|p| area.contains(*p)) else {
            return;
        };
        if (zoom - 1.0).abs() < 1e-4 || self.modal_open() {
            return;
        }
        let steps = zoom.ln() / 0.1;
        if self.zoom_by(ui.ctx(), steps) {
            self.zoom_anchor = anchor(pointer);
        }
    }

    /// Zooms by `steps` (wheel notches, or ±1 for Ctrl+Plus / Ctrl+Minus).
    /// Returns whether the layout changed.
    pub(super) fn zoom_by(&mut self, ctx: &egui::Context, steps: f32) -> bool {
        let mode = self.settings.view_mode;
        let size = self.settings.icon_size;
        if mode.is_icon_grid() {
            let (m, s) = layout::zoom(mode, size, steps);
            self.settings.view_mode = m;
            self.settings.icon_size = s;
        } else {
            // The other views step from one to the next, a notch at a time.
            let id = egui::Id::new("zoom-acc");
            let acc: f32 = ctx.data(|d| d.get_temp(id)).unwrap_or(0.0) + steps;
            if acc.abs() >= 0.99 {
                let (m, s) = layout::zoom(mode, size, acc.signum());
                self.settings.view_mode = m;
                self.settings.icon_size = s;
                ctx.data_mut(|d| d.insert_temp(id, 0.0f32));
            } else {
                ctx.data_mut(|d| d.insert_temp(id, acc));
            }
        }
        let changed = self.settings.view_mode != mode || self.settings.icon_size != size;
        if changed {
            self.view_changed();
        }
        changed
    }

    /// Sets the view and size from the status-bar slider.
    pub(super) fn set_zoom_level(&mut self, level: f32) {
        let (m, s) = layout::from_zoom_level(level);
        if m != self.settings.view_mode || (m.is_icon_grid() && s != self.settings.icon_size) {
            self.settings.view_mode = m;
            if m.is_icon_grid() {
                self.settings.icon_size = s;
            }
            self.zoom_anchor = None;
            self.scroll_to_cursor = true;
            self.view_changed();
        }
    }

    /// Saves the view settings (not on every frame of a zoom: once it rests).
    pub(super) fn view_changed(&mut self) {
        self.view_dirty_at = Some(std::time::Instant::now());
    }

    /// The icon size in use, in points.
    pub(super) fn icon_points(&self) -> f32 {
        let mode = self.settings.view_mode;
        if mode.is_icon_grid() {
            self.settings.icon_size
        } else {
            mode.default_icon_size()
        }
    }

    /// Draws the grid views.
    pub(super) fn grid_view(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let mode = self.settings.view_mode;
        let total = self.hit_count_pub();
        let Some(results) = self.results.clone() else {
            return;
        };
        let full = ui.available_rect_before_wrap();
        if let Some(g) = self.grid {
            let (scroll, column_major) = (self.grid_scroll, g.column_major);
            self.zoom_results(ui, full, |pos| {
                let (x, y) = (pos.x - full.left(), pos.y - full.top());
                let (cx, cy) = if column_major {
                    (x + scroll, y)
                } else {
                    (x, y + scroll)
                };
                let i = g.index_at(cx, cy)?;
                Some((i, if column_major { x } else { y }))
            });
        }
        let icon = self.icon_points();
        let column_major = mode == ViewMode::List;
        let bar = ui.spacing().scroll.bar_width + ui.spacing().scroll.bar_outer_margin + 2.0;
        let (view_w, view_h) = if column_major {
            (full.width(), full.height() - bar)
        } else {
            (full.width() - bar, full.height())
        };
        let grid = Grid::new(mode, icon, total, view_w, view_h);
        let mut area = if column_major {
            egui::ScrollArea::horizontal()
        } else {
            egui::ScrollArea::vertical()
        }
        .id_salt(("grid", column_major))
        .auto_shrink([false, false]);
        // A changed size or view keeps the cursor item in view.
        let geometry_changed = self.grid.is_some_and(|g| {
            g.cell_w != grid.cell_w || g.cell_h != grid.cell_h || g.lanes != grid.lanes
        });
        if self.grid.is_some() && !geometry_changed && self.settings.view_mode == mode {
            // Nothing moved: do not jump back there at some later change.
            self.zoom_anchor = None;
        }
        let anchored = self
            .zoom_anchor
            .filter(|(i, _)| *i < total && (geometry_changed || self.grid.is_none()));
        if let Some((i, at)) = anchored {
            // Zoomed: the item under the mouse stays where it was.
            self.zoom_anchor = None;
            self.scroll_to_cursor = false;
            let (x, y) = grid.pos(i);
            let o = (if column_major { x } else { y } - at).max(0.0);
            area = if column_major {
                area.horizontal_scroll_offset(o)
            } else {
                area.vertical_scroll_offset(o)
            };
        } else if self.scroll_to_cursor || geometry_changed {
            self.scroll_to_cursor = false;
            if let Some(c) = self.cursor.filter(|c| *c < total) {
                let to = if geometry_changed {
                    let (x, y) = grid.pos(c);
                    let at = if column_major { x } else { y };
                    let extent = if column_major { view_w } else { view_h };
                    Some((at - extent / 3.0).max(0.0))
                } else {
                    grid.scroll_to(c, self.grid_scroll)
                };
                if let Some(o) = to {
                    area = if column_major {
                        area.horizontal_scroll_offset(o)
                    } else {
                        area.vertical_scroll_offset(o)
                    };
                }
            }
        }
        let query = results.query.clone();
        let mut events: Vec<RowEvent> = Vec::new();
        let ppp = ui.ctx().pixels_per_point();
        let thumbs_on = self.settings.show_thumbnails;
        let out = area.show_viewport(ui, |ui, viewport| {
            let (cw, ch) = grid.content_size();
            let size = vec2(cw.max(viewport.width()), ch.max(viewport.height()));
            let (content, bg) = ui.allocate_exact_size(size, Sense::click_and_drag());
            let origin = content.min;
            let offset = if column_major {
                viewport.min.x
            } else {
                viewport.min.y
            };
            let range = grid.visible(offset, 1);
            // Rows for what is on screen, in one go.
            let cached = self.row_cache.results_id == results.id
                && self.row_cache.epoch == self.engine.epoch()
                && range.start >= self.row_cache.start
                && range.end <= self.row_cache.start + self.row_cache.rows.len();
            if !cached && !range.is_empty() {
                let start = range.start.saturating_sub(grid.lanes * 2);
                let end = (range.end + grid.lanes * 2).min(total);
                self.row_cache = RowCache {
                    results_id: results.id,
                    epoch: self.engine.epoch(),
                    start,
                    rows: self.engine.rows(&results.hits[start..end]),
                };
            }
            // The empty space: rubber band, clicks that clear, the menu.
            self.background(ui, &bg, &grid, origin, &results.hits, &mut events);
            for index in range {
                let Some(row) = self
                    .row_cache
                    .rows
                    .get(index.wrapping_sub(self.row_cache.start))
                    .cloned()
                else {
                    continue;
                };
                let hit = results.hits[index];
                let (x, y) = grid.pos(index);
                let cell = Rect::from_min_size(origin + vec2(x, y), vec2(grid.cell_w, grid.cell_h));
                let body = cell.shrink(3.0);
                let resp =
                    ui.interact(body, ui.id().with(("cell", index)), Sense::click_and_drag());
                let selected = self.selected.contains(&hit);
                let in_band = self
                    .band_hits(&grid, origin, ui)
                    .is_some_and(|b| b.contains(&index));
                if selected || in_band {
                    ui.painter()
                        .rect_filled(body, CornerRadius::same(8), p.selected);
                } else if resp.hovered() {
                    ui.painter()
                        .rect_filled(body, CornerRadius::same(8), p.hover);
                }
                if self.cursor == Some(index) && !self.search_has_focus {
                    ui.painter().rect_stroke(
                        body,
                        CornerRadius::same(8),
                        Stroke::new(1.0_f32, p.accent.gamma_multiply(0.55)),
                        egui::StrokeKind::Inside,
                    );
                }
                if row.exists {
                    self.paint_item(
                        ui,
                        &p,
                        mode,
                        icon,
                        ppp,
                        thumbs_on,
                        body,
                        &row,
                        query.as_deref(),
                    );
                }
                let is_cursor = self.cursor == Some(index);
                if is_cursor {
                    self.cursor_rect = Some(body);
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
        self.grid_scroll = if column_major {
            out.state.offset.x
        } else {
            out.state.offset.y
        };
        self.grid = Some(grid);
        self.thumbs.end_frame();
        self.run_row_events(ui, events);
    }

    /// The empty space of a view: a drag draws a selection rectangle, a
    /// click clears the selection, a right-click opens the view menu.
    fn background(
        &mut self,
        ui: &mut Ui,
        bg: &egui::Response,
        grid: &Grid,
        origin: egui::Pos2,
        hits: &[crate::index::Hit],
        events: &mut Vec<RowEvent>,
    ) {
        let ctrl = ui.input(|i| i.modifiers.command);
        if bg.drag_started_by(egui::PointerButton::Primary) {
            if let Some(pos) = bg.interact_pointer_pos() {
                let base = ctrl.then(|| self.selected.clone());
                self.band = Some((pos2(pos.x - origin.x, pos.y - origin.y), base));
            }
        }
        if let (Some((start, base)), Some(pos)) =
            (self.band.clone(), ui.input(|i| i.pointer.interact_pos()))
        {
            let now = pos2(pos.x - origin.x, pos.y - origin.y);
            let r = Rect::from_two_pos(start, now);
            let p = pal(ui);
            let screen = r.translate(origin.to_vec2());
            ui.painter()
                .rect_filled(screen, CornerRadius::same(2), p.accent.gamma_multiply(0.12));
            ui.painter().rect_stroke(
                screen,
                CornerRadius::same(2),
                Stroke::new(1.0_f32, p.accent.gamma_multiply(0.7)),
                egui::StrokeKind::Inside,
            );
            if bg.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
                let picked = grid.in_rect(r.min.x, r.min.y, r.max.x, r.max.y);
                let mut sel = base.unwrap_or_default();
                for i in &picked {
                    if let Some(h) = hits.get(*i) {
                        sel.insert(*h);
                    }
                }
                self.selected = sel;
                if let Some(first) = picked.first() {
                    self.cursor = Some(*first);
                    self.anchor = Some(*first);
                }
                self.band = None;
            } else {
                // Scroll along when the band reaches the edge.
                ui.scroll_to_rect(Rect::from_center_size(pos, vec2(8.0, 8.0)), None);
                ui.ctx().request_repaint();
            }
        }
        if bg.clicked() && !ctrl {
            self.selected.clear();
            ui.memory_mut(|m| m.surrender_focus(egui::Id::new("search-box")));
        }
        bg.context_menu(|ui| {
            self.view_menu_items(ui);
        });
        let _ = events;
    }

    /// Indexes inside the rubber band being drawn, if any.
    fn band_hits(&self, grid: &Grid, origin: egui::Pos2, ui: &Ui) -> Option<Vec<usize>> {
        let (start, _) = self.band.as_ref()?;
        let pos = ui.input(|i| i.pointer.interact_pos())?;
        let now = pos2(pos.x - origin.x, pos.y - origin.y);
        let r = Rect::from_two_pos(*start, now);
        Some(grid.in_rect(r.min.x, r.min.y, r.max.x, r.max.y))
    }

    /// The picture of an item: its thumbnail, else its Shell icon, else a
    /// drawn glyph. Returns whether something was drawn from Windows.
    #[allow(clippy::too_many_arguments)]
    fn paint_picture(
        &mut self,
        ui: &Ui,
        rect: Rect,
        ppp: f32,
        thumbs_on: bool,
        row: &Row,
        frame: bool,
    ) {
        let px = layout::thumb_bucket(rect.width().max(rect.height()) * ppp);
        let tex: Option<TextureHandle> =
            match self.thumbs.get(request_for(row, px, thumbs_on, self.demo)) {
                Thumb::Ready(t) => Some(t),
                Thumb::Pending(other) => other,
                Thumb::None => None,
            };
        match tex {
            Some(t) => {
                let size = t.size_vec2();
                // Fit, keeping the shape.
                let scale = (rect.width() / size.x).min(rect.height() / size.y);
                let shown = Rect::from_center_size(
                    pos2(rect.center().x, rect.bottom() - size.y * scale / 2.0),
                    size * scale,
                );
                let is_photo = frame && size.x > 0.0 && (size.x - size.y).abs() > 1.0;
                if is_photo {
                    let p = pal(ui);
                    ui.painter()
                        .rect_filled(shown.expand(1.0), CornerRadius::same(3), p.border);
                }
                ui.painter().image(
                    t.id(),
                    shown,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            None => {
                // The small icon of the type while waiting (or in the demo).
                let small = if self.demo {
                    None
                } else {
                    self.icons.get(&row.ext, row.is_dir, None)
                };
                match small {
                    Some(t) if rect.width() <= 48.0 => {
                        ui.painter().image(
                            t.id(),
                            Rect::from_center_size(
                                rect.center(),
                                vec2(32.0, 32.0).min(rect.size()),
                            ),
                            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    _ => icons::paint_glyph(
                        ui,
                        rect.shrink(rect.width() * 0.08),
                        &row.ext,
                        row.is_dir,
                    ),
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_item(
        &mut self,
        ui: &Ui,
        p: &Palette,
        mode: ViewMode,
        icon: f32,
        ppp: f32,
        thumbs_on: bool,
        body: Rect,
        row: &Row,
        query: Option<&crate::query::Query>,
    ) {
        let dim = row.flags & (crate::index::flags::HIDDEN | crate::index::flags::SYSTEM) != 0;
        let name_color = if dim { p.muted } else { p.text };
        let ranges = query.map(|q| q.highlights(&row.name)).unwrap_or_default();
        match mode {
            ViewMode::List | ViewMode::SmallIcons => {
                let ir = Rect::from_center_size(
                    pos2(body.left() + 14.0, body.center().y),
                    vec2(18.0, 18.0),
                );
                let tex = if self.demo {
                    None
                } else if !row.is_dir && crate::shell::has_own_icon(&row.ext) {
                    let path = row.full_path();
                    self.icons.get(&row.ext, false, Some(&path))
                } else {
                    self.icons.get(&row.ext, row.is_dir, None)
                };
                match tex {
                    Some(t) => {
                        ui.painter().image(
                            t.id(),
                            ir,
                            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    None => icons::paint_glyph(ui, ir, &row.ext, row.is_dir),
                }
                let text = Rect::from_min_max(
                    pos2(body.left() + 30.0, body.top()),
                    body.max - vec2(6.0, 0.0),
                );
                paint_name(
                    ui, text, &row.name, &ranges, 13.5, name_color, p.accent, 1, false,
                );
            }
            ViewMode::Tiles => {
                let pic = Rect::from_min_size(
                    pos2(body.left() + 8.0, body.center().y - 32.0),
                    vec2(64.0, 64.0),
                );
                self.paint_picture(ui, pic, ppp, thumbs_on, row, true);
                let x = pic.right() + 12.0;
                let w = body.right() - 8.0 - x;
                let line = |k: f32| {
                    Rect::from_min_size(pos2(x, body.top() + 6.0 + 18.0 * k), vec2(w, 18.0))
                };
                paint_name(
                    ui,
                    line(0.0),
                    &row.name,
                    &ranges,
                    14.0,
                    name_color,
                    p.accent,
                    1,
                    false,
                );
                let kind = self.type_name(&row.ext, row.is_dir);
                let second = if row.is_dir {
                    kind
                } else {
                    format!("{kind} · {}", util::fmt_size(row.size))
                };
                widgets::text_in(ui, line(1.0), &second, regular(12.5), p.muted);
                widgets::text_in(
                    ui,
                    line(2.0),
                    &util::fmt_time(row.mtime, self.utc_offset),
                    regular(12.5),
                    p.faint,
                );
                self.paint_rating(ui, p, line(3.0), row);
            }
            ViewMode::Content => {
                let pic = Rect::from_min_size(
                    pos2(body.left() + 8.0, body.center().y - 28.0),
                    vec2(56.0, 56.0),
                );
                self.paint_picture(ui, pic, ppp, thumbs_on, row, true);
                ui.painter().hline(
                    body.x_range(),
                    body.bottom() + 2.5,
                    Stroke::new(1.0_f32, p.border.gamma_multiply(0.6)),
                );
                let x0 = pic.right() + 14.0;
                let w = body.right() - x0 - 8.0;
                let c1 = Rect::from_min_size(pos2(x0, body.top() + 10.0), vec2(w * 0.45, 22.0));
                paint_name(
                    ui, c1, &row.name, &ranges, 14.5, name_color, p.accent, 1, false,
                );
                widgets::text_in(
                    ui,
                    c1.translate(vec2(0.0, 24.0)),
                    &row.dir,
                    regular(12.5),
                    p.muted,
                );
                let x1 = x0 + w * 0.47;
                let c2 = Rect::from_min_size(pos2(x1, body.top() + 10.0), vec2(w * 0.34, 22.0));
                let kind = self.type_name(&row.ext, row.is_dir);
                widgets::text_in(ui, c2, &kind, regular(12.5), p.muted);
                widgets::text_in(
                    ui,
                    c2.translate(vec2(0.0, 24.0)),
                    &format!("Modified {}", util::fmt_time(row.mtime, self.utc_offset)),
                    regular(12.5),
                    p.faint,
                );
                let c3 = Rect::from_min_max(
                    pos2(x0 + w * 0.82, body.top() + 10.0),
                    pos2(body.right() - 10.0, body.top() + 32.0),
                );
                if !row.is_dir {
                    widgets::text_in_right(
                        ui,
                        c3,
                        &util::fmt_size(row.size),
                        regular(12.5),
                        p.text,
                    );
                }
                let stars = Rect::from_min_max(
                    pos2(c3.right() - 96.0, c3.bottom() + 2.0),
                    pos2(c3.right(), c3.bottom() + 24.0),
                );
                self.paint_rating(ui, p, stars, row);
            }
            _ => {
                // Icon grids: the picture, then up to two lines of name.
                let side = icon.min(body.width() - 8.0);
                let pic = Rect::from_min_size(
                    pos2(body.center().x - side / 2.0, body.top() + 6.0),
                    vec2(side, side),
                );
                self.paint_picture(ui, pic, ppp, thumbs_on, row, true);
                let text = Rect::from_min_max(
                    pos2(body.left() + 4.0, pic.bottom() + 4.0),
                    pos2(body.right() - 4.0, body.bottom() - 2.0),
                );
                paint_name(
                    ui, text, &row.name, &ranges, 13.0, name_color, p.accent, 2, true,
                );
            }
        }
    }

    fn paint_rating(&mut self, ui: &Ui, p: &Palette, rect: Rect, row: &Row) {
        if row.is_dir {
            return;
        }
        let ratings = self.engine.ratings().clone();
        let cell = Rect::from_min_size(rect.min, vec2(96.0f32.min(rect.width()), rect.height()));
        match ratings.lookup(&row.full_path(), &row.ext, row.is_dir, row.mtime, row.size) {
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
                widgets::paint_stars(ui, cell, 0, star_color(p), p.faint.gamma_multiply(0.22));
            }
            crate::rating::Lookup::NotApplicable => {}
        }
    }

    /// The items of the "View" menus (toolbar, ⋯ menu, right-click).
    pub(super) fn view_menu_items(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        ui.set_min_width(240.0);
        ui.label(egui::RichText::new("View").size(12.0).color(p.faint));
        for m in ViewMode::ALL {
            let on = self.settings.view_mode == m;
            let text = format!("{}  {}", if on { "●" } else { "  " }, m.label());
            if ui
                .add(
                    egui::Button::new(text)
                        .shortcut_text(format!("Ctrl+Shift+{}", m.shortcut()))
                        .frame(false),
                )
                .clicked()
            {
                self.set_view(m);
                ui.close_menu();
            }
        }
        ui.separator();
        if ui
            .add(egui::Button::new(super::theme::Icon::SORT_DOWN.with("Sort by…")).frame(false))
            .clicked()
        {
            self.sort_open = true;
            ui.close_menu();
        }
        let mut thumbs = self.settings.show_thumbnails;
        if ui.checkbox(&mut thumbs, "Show thumbnails").changed() {
            self.set_thumbnails(thumbs);
            ui.close_menu();
        }
        ui.separator();
        let label = if self.settings.sidebar_pinned {
            "Unpin the sidebar"
        } else {
            "Pin the sidebar"
        };
        if ui
            .add(
                egui::Button::new(super::theme::Icon::PIN.with(label))
                    .shortcut_text("Ctrl+Shift+B")
                    .frame(false),
            )
            .clicked()
        {
            self.toggle_sidebar_pin();
            ui.close_menu();
        }
    }

    /// Switches the view (menus, Ctrl+Shift+1…8).
    pub(super) fn set_view(&mut self, m: ViewMode) {
        if self.settings.view_mode != m
            || (m.is_icon_grid() && self.settings.icon_size != m.default_icon_size())
        {
            self.settings.view_mode = m;
            if m.is_icon_grid() {
                self.settings.icon_size = m.default_icon_size();
            }
            self.zoom_anchor = None;
            self.scroll_to_cursor = true;
            self.save_settings();
        }
    }

    pub(super) fn set_thumbnails(&mut self, on: bool) {
        self.settings.show_thumbnails = on;
        self.thumbs.clear();
        self.preview.forget();
        self.save_settings();
    }
}

/// A name in `rect`: one line, or wrapped to `lines` (at most two) with an
/// ellipsis, centred or from the left; matches in the `mark` colour.
/// Right-to-left names are drawn by Windows (see `bidi`).
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_name(
    ui: &Ui,
    rect: Rect,
    name: &str,
    ranges: &[std::ops::Range<usize>],
    size: f32,
    color: Color32,
    mark: Color32,
    lines: usize,
    center: bool,
) {
    if super::bidi::needs_native(name) {
        let line_h = size * 1.35;
        let fits =
            |t: &str| super::bidi::measure(ui, t, size, false).is_some_and(|m| m.x <= rect.width());
        let (first, rest) = if lines >= 2 {
            layout::split_two_lines(name, fits)
        } else {
            (name.to_string(), None)
        };
        let place = |t: &str, k: f32| {
            let w = super::bidi::measure(ui, t, size, false)
                .map(|m| m.x.min(rect.width()))
                .unwrap_or(rect.width());
            let left = if center {
                rect.center().x - w / 2.0
            } else {
                rect.left()
            };
            let top = if lines >= 2 {
                rect.top() + k * line_h
            } else {
                rect.center().y - line_h / 2.0
            };
            Rect::from_min_size(pos2(left, top), vec2(w, line_h))
        };
        let ok = match &rest {
            None => {
                super::bidi::paint_marked(ui, place(&first, 0.0), &first, size, color, mark, ranges)
            }
            Some(r) => {
                super::bidi::paint(ui, place(&first, 0.0), &first, size, false, color, false)
                    .and_then(|_| {
                        super::bidi::paint(ui, place(r, 1.0), r, size, false, color, false)
                    })
            }
        };
        if ok.is_some() {
            return;
        }
    }
    let job = name_job_wrapped(
        name,
        ranges,
        color,
        mark,
        rect.width(),
        size,
        lines,
        if center { Align::Center } else { Align::LEFT },
    );
    let galley = ui.fonts(|f| f.layout_job(job));
    let x = if center { rect.center().x } else { rect.left() };
    let y = if lines >= 2 {
        rect.top()
    } else {
        rect.center().y - galley.size().y / 2.0
    };
    ui.painter().galley(pos2(x, y), galley, color);
}
