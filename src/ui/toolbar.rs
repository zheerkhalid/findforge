//! The tools above the results that came with 1.3: the View button, the
//! Sort by dialog (several levels) and the size limit (popup and chip).

use super::app::{App, SizeEdit};
use super::theme::{pal, pal_ctx, regular, semibold, Icon};
use super::widgets;
use crate::size_limit::{self, SizeLimit, UNITS};
use eframe::egui::{
    self, vec2, Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, Stroke, Ui,
};

/// Sortable fields and their names in the Sort dialog.
pub(super) const SORT_FIELDS: [(&str, &str); 7] = [
    ("name", "Name"),
    ("path", "Path"),
    ("type", "Type (extension)"),
    ("size", "Size"),
    ("modified", "Date modified"),
    ("created", "Date created"),
    ("rating", "Rating"),
];

fn field_label(id: &str) -> &'static str {
    SORT_FIELDS
        .iter()
        .find(|(k, _)| *k == id)
        .map(|(_, l)| *l)
        .unwrap_or("Name")
}

impl App {
    /// The View button: the current view and a menu of all of them.
    pub(super) fn view_button(&mut self, ui: &mut Ui, compact: bool) {
        let p = pal(ui);
        let label = if compact {
            format!("{} {}", Icon::GRID.glyph(), Icon::CHEVRON_DOWN.glyph())
        } else {
            format!(
                "{}  {}  {}",
                Icon::GRID.glyph(),
                self.settings.view_mode.label(),
                Icon::CHEVRON_DOWN.glyph()
            )
        };
        let b = egui::Button::new(RichText::new(label).size(13.0).color(p.muted))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(8))
            .min_size(vec2(0.0, 30.0));
        let resp = ui
            .add(b)
            .on_hover_text("Change the view (Ctrl+Shift+1…8, or Ctrl+mouse wheel)");
        let id = ui.make_persistent_id("view-menu");
        if resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(id));
        }
        egui::popup::popup_below_widget(
            ui,
            id,
            &resp,
            egui::PopupCloseBehavior::CloseOnClick,
            |ui| self.view_menu_items(ui),
        );
    }

    /// The Sort button: the sort in a few words; opens the Sort dialog.
    pub(super) fn sort_button(&mut self, ui: &mut Ui, compact: bool) {
        let p = pal(ui);
        let levels = self.sort_levels();
        let first = levels
            .first()
            .map(|(k, a)| format!("{} {}", field_label(k), if *a { "↑" } else { "↓" }))
            .unwrap_or_default();
        let text = if compact {
            Icon::SORT.glyph().to_string()
        } else if levels.len() > 1 {
            format!("{}  {first} +{}", Icon::SORT.glyph(), levels.len() - 1)
        } else {
            format!("{}  {first}", Icon::SORT.glyph())
        };
        let b = egui::Button::new(RichText::new(text).size(13.0).color(p.muted))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(8))
            .min_size(vec2(0.0, 30.0));
        let tip = levels
            .iter()
            .enumerate()
            .map(|(i, (k, a))| {
                format!(
                    "{}. {} {}",
                    i + 1,
                    field_label(k),
                    if *a { "ascending" } else { "descending" }
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        if ui
            .add(b)
            .on_hover_text(format!("Sort by…\n{tip}"))
            .clicked()
        {
            self.sort_open = true;
        }
    }

    /// The Sort by dialog: an ordered list of levels.
    pub(super) fn sort_dialog(&mut self, ctx: &egui::Context) {
        if !self.sort_open {
            return;
        }
        let p = pal_ctx(ctx);
        let mut levels = self.sort_levels();
        let from_box = self.checked.sort.is_some();
        let mut changed = false;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("sort-dialog"))
            .frame(
                Frame::new()
                    .fill(p.card)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(22)),
            )
            .show(ctx, |ui| {
                ui.set_width(520.0);
                ui.label(RichText::new("Sort by").font(semibold(19.0)));
                ui.label(
                    RichText::new(
                        "Results are sorted by the first level; ties by the next one, and so on. Last of all by name and folder.",
                    )
                    .color(p.muted),
                );
                if from_box {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("The search box has a sort: term; it is used instead of these levels until you remove it.")
                            .color(p.warn),
                    );
                }
                ui.add_space(10.0);
                let n = levels.len();
                let mut remove = None;
                let mut swap = None;
                for i in 0..n {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(if i == 0 {
                                "Sort by".to_string()
                            } else {
                                "then by".to_string()
                            })
                            .color(p.muted),
                        );
                        ui.add_space(4.0);
                        let current = levels[i].0.clone();
                        egui::ComboBox::from_id_salt(("sort-field", i))
                            .width(170.0)
                            .selected_text(field_label(&current))
                            .show_ui(ui, |ui| {
                                for (id, label) in SORT_FIELDS {
                                    let used = levels.iter().enumerate().any(|(j, l)| j != i && l.0 == id);
                                    if ui
                                        .add_enabled(!used, egui::Button::new(label).frame(false))
                                        .clicked()
                                    {
                                        levels[i] = (id.to_string(), super::layout::default_ascending(id));
                                        changed = true;
                                        ui.close_menu();
                                    }
                                }
                            });
                        let dir = if levels[i].1 { 0 } else { 1 };
                        if let Some(d) = widgets::segmented(ui, &["Ascending", "Descending"], dir) {
                            levels[i].1 = d == 0;
                            changed = true;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_enabled(n > 1, egui::Button::new(Icon::CLOSE.glyph()).frame(false))
                                .on_hover_text("Remove this level")
                                .clicked()
                            {
                                remove = Some(i);
                            }
                            if ui
                                .add_enabled(i + 1 < n, egui::Button::new("↓").frame(false))
                                .on_hover_text("Move down")
                                .clicked()
                            {
                                swap = Some((i, i + 1));
                            }
                            if ui
                                .add_enabled(i > 0, egui::Button::new("↑").frame(false))
                                .on_hover_text("Move up")
                                .clicked()
                            {
                                swap = Some((i - 1, i));
                            }
                        });
                    });
                    ui.add_space(4.0);
                }
                if let Some(i) = remove {
                    levels.remove(i);
                    changed = true;
                }
                if let Some((a, b)) = swap {
                    levels.swap(a, b);
                    changed = true;
                }
                ui.add_space(4.0);
                let can_add = levels.len() < crate::query::MAX_SORT_LEVELS;
                if widgets::ghost_button_enabled(ui, &Icon::ADD.with("Add a level"), can_add)
                    .clicked()
                {
                    if let Some((id, _)) = SORT_FIELDS
                        .iter()
                        .find(|(id, _)| !levels.iter().any(|l| l.0 == *id))
                    {
                        levels.push((id.to_string(), super::layout::default_ascending(id)));
                        changed = true;
                    }
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Tip: Shift+click a column header adds it as the next level. In the search box: sort:rating-desc,size-desc")
                        .size(12.0)
                        .color(p.faint),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if widgets::ghost_button(ui, "Reset to name").clicked() {
                        levels = vec![("name".to_string(), true)];
                        changed = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::primary_button(ui, "Done", true).clicked() {
                            close = true;
                        }
                    });
                });
            });
        if changed {
            self.set_sort_levels(levels);
        }
        if close || modal.should_close() {
            self.sort_open = false;
        }
    }

    /// The size-limit chip in the filter bar (when a limit is on), with ✕.
    pub(super) fn size_chip(&mut self, ui: &mut Ui) {
        if !self.size_limit.is_active() {
            return;
        }
        let remembered = self.settings.size_limit.is_some();
        let label = format!("{}  {}", self.size_limit.label(), Icon::CLOSE.glyph());
        let tip = format!(
            "Size limit{}: {}.\nClick to remove it.",
            if remembered { " (remembered)" } else { "" },
            if self.size_limit.folders_too {
                "folders are hidden too"
            } else {
                "folders are still shown"
            }
        );
        if widgets::chip(ui, &label, None, true)
            .on_hover_text(tip)
            .clicked()
        {
            self.set_size_limit(SizeLimit::default());
        }
    }

    pub(super) fn set_size_limit(&mut self, limit: SizeLimit) {
        self.size_limit = limit;
        if self.settings.size_limit.is_some() {
            self.settings.size_limit = limit.is_active().then_some(limit);
            self.save_settings();
        }
    }

    /// The Size button and its popup: quick picks, or a minimum and a
    /// maximum with units, whether folders are hidden, and remembering.
    pub(super) fn size_button(&mut self, ui: &mut Ui, compact: bool) {
        let p = pal(ui);
        let active = self.size_limit.is_active();
        let text = if compact {
            format!("{} Size", Icon::FILTER.glyph())
        } else {
            format!(
                "{}  {}",
                Icon::FILTER.glyph(),
                if active {
                    self.size_limit.label()
                } else {
                    "Size".to_string()
                }
            )
        };
        let (fg, stroke) = if active {
            (p.accent, Stroke::new(1.0_f32, p.accent.gamma_multiply(0.6)))
        } else {
            (p.muted, Stroke::new(1.0_f32, p.border))
        };
        let b = egui::Button::new(RichText::new(text).size(13.0).color(fg))
            .fill(Color32::TRANSPARENT)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(8))
            .min_size(vec2(0.0, 30.0));
        let resp = ui
            .add(b)
            .on_hover_text("Hide files smaller or larger than a size");
        let id = ui.make_persistent_id("size-popup");
        if resp.clicked() {
            if !ui.memory(|m| m.is_popup_open(id)) {
                self.size_edit = edit_from(&self.size_limit);
            }
            ui.memory_mut(|m| m.toggle_popup(id));
        }
        let mut apply: Option<SizeLimit> = None;
        let mut close = false;
        egui::popup::popup_below_widget(
            ui,
            id,
            &resp,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                ui.set_width(320.0);
                ui.label(RichText::new("Size limit").font(semibold(15.0)));
                ui.label(
                    RichText::new("Combined with the search and the filter.")
                        .size(12.0)
                        .color(p.faint),
                );
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if widgets::chip(ui, "Any size", None, !self.size_limit.is_active()).clicked() {
                        apply = Some(SizeLimit {
                            min: None,
                            max: None,
                            ..self.size_limit
                        });
                        close = true;
                    }
                    for min in size_limit::QUICK_PICKS {
                        let on = self.size_limit.min == Some(min) && self.size_limit.max.is_none();
                        let label = format!("≥ {}", size_limit::fmt_amount(min));
                        if widgets::chip(ui, &label, None, on).clicked() {
                            apply = Some(SizeLimit {
                                min: Some(min),
                                max: None,
                                ..self.size_limit
                            });
                            close = true;
                        }
                    }
                });
                ui.add_space(8.0);
                widgets::section(ui, "Custom");
                let mut edit = self.size_edit.clone();
                let mut edited = false;
                for (label, text, unit) in [
                    ("At least", &mut edit.min, &mut edit.min_unit),
                    ("At most", &mut edit.max, &mut edit.max_unit),
                ] {
                    ui.horizontal(|ui| {
                        ui.add_sized(vec2(64.0, 24.0), egui::Label::new(label));
                        let r = ui.add(
                            egui::TextEdit::singleline(text)
                                .hint_text("any")
                                .desired_width(90.0)
                                .font(regular(14.0)),
                        );
                        edited |= r.changed();
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            edited = true;
                        }
                        egui::ComboBox::from_id_salt((label, "unit"))
                            .width(60.0)
                            .selected_text(UNITS[(*unit).min(3)].0)
                            .show_ui(ui, |ui| {
                                for (k, (name, _)) in UNITS.iter().enumerate() {
                                    if ui.selectable_label(*unit == k, *name).clicked() {
                                        *unit = k;
                                        edited = true;
                                    }
                                }
                            });
                    });
                }
                let mut folders_too = self.size_limit.folders_too;
                if widgets::checkbox(ui, &mut folders_too, "Hide folders too").changed() {
                    apply = Some(SizeLimit {
                        folders_too,
                        ..self.size_limit
                    });
                }
                let mut remember = self.settings.size_limit.is_some();
                if widgets::checkbox(
                    ui,
                    &mut remember,
                    "Remember this limit (use it at every start)",
                )
                .changed()
                {
                    self.settings.size_limit =
                        (remember && self.size_limit.is_active()).then_some(self.size_limit);
                    if remember && !self.size_limit.is_active() {
                        // Remembered once a limit is set.
                        self.settings.size_limit = Some(SizeLimit::default());
                    }
                    self.save_settings();
                }
                if edited {
                    let min = size_limit::parse_input(&edit.min, edit.min_unit);
                    let max = size_limit::parse_input(&edit.max, edit.max_unit);
                    match (min, max) {
                        (Ok(min), Ok(max)) => {
                            edit.error = None;
                            apply = Some(SizeLimit {
                                min,
                                max,
                                ..self.size_limit
                            });
                        }
                        (Err(e), _) | (_, Err(e)) => edit.error = Some(e),
                    }
                }
                if let Some(e) = &edit.error {
                    ui.label(RichText::new(e).size(12.0).color(p.danger));
                }
                self.size_edit = edit;
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if widgets::ghost_button(ui, "Clear").clicked() {
                        apply = Some(SizeLimit {
                            min: None,
                            max: None,
                            ..self.size_limit
                        });
                        self.size_edit = SizeEdit::default();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::primary_button(ui, "Done", true).clicked() {
                            close = true;
                        }
                    });
                });
            },
        );
        if let Some(l) = apply {
            let remembered = self.settings.size_limit.is_some();
            self.size_limit = l;
            if remembered {
                self.settings.size_limit = Some(l);
                self.save_settings();
            }
            if close {
                self.size_edit = edit_from(&l);
            }
        }
        if close {
            ui.memory_mut(|m| m.close_popup());
        }
    }
}

/// The edit boxes for a limit.
fn edit_from(l: &SizeLimit) -> SizeEdit {
    let part = |v: Option<u64>| match v {
        Some(b) => size_limit::split_amount(b),
        None => (String::new(), 1),
    };
    let (min, min_unit) = part(l.min);
    let (max, max_unit) = part(l.max);
    SizeEdit {
        min,
        min_unit,
        max,
        max_unit,
        error: None,
    }
}
