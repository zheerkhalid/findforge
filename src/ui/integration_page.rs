//! Settings › Windows integration: every way FindForge can reach into
//! Windows, each off until turned on, with what it changes on the PC, and
//! "Remove all integration". Also the one-time offer on first start.

use super::app::{App, SettingsPage, Tab};
use super::pages::{setting, small_field, switch};
use super::theme::{pal, pal_ctx, semibold, Icon};
use super::widgets;
use crate::desktop;
use crate::integration::hotkeys::{self, Severity};
use crate::integration::launcher::PopupRequest;
use crate::integration::{self, registry, shortcut, Status};
use eframe::egui::{self, vec2, Align, CornerRadius, Frame, Key, Layout, Margin, RichText, Ui};
use std::time::{Duration, Instant};

/// State of the page.
#[derive(Default)]
pub(super) struct PageState {
    /// What is registered in Windows, read now and then.
    status: Option<(Status, Instant)>,
    /// The demo pretends; nothing is read or written.
    pub demo_status: Status,
    /// The text in the hotkey field.
    hotkey_text: String,
    /// Waiting for a key combination to be pressed.
    recording: bool,
    /// The Win key is part of the recorded combination (egui cannot see it).
    record_win: bool,
    /// Last check of whether another program holds the combination.
    free: Option<(String, bool)>,
    /// "Remove all" was clicked once; a second click within a few seconds
    /// confirms.
    confirm_remove: Option<Instant>,
    /// The first-run offer is shown.
    pub offer_open: bool,
    /// Scroll the page to here once (screenshots).
    pub scroll_to: Option<f32>,
}

/// The name of a key for hotkey text, if it can be part of a hotkey.
fn key_text(key: Key) -> Option<String> {
    let name = key.name();
    match key {
        Key::Space => Some("Space".into()),
        _ if name.len() == 1 && name.chars().all(|c| c.is_ascii_alphanumeric()) => {
            Some(name.to_ascii_uppercase())
        }
        _ if name.starts_with('F')
            && name[1..]
                .parse::<u32>()
                .is_ok_and(|n| (1..=24).contains(&n)) =>
        {
            Some(name.to_string())
        }
        _ => None,
    }
}

fn note(ui: &mut Ui, text: &str) {
    let p = pal(ui);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(RichText::new(Icon::INFO.glyph()).size(12.5).color(p.info));
        ui.label(RichText::new(text).size(12.5).color(p.muted));
    });
}

/// "What this changes on your PC" under a setting.
fn changes(ui: &mut Ui, text: &str) {
    let p = pal(ui);
    Frame::new()
        .fill(p.bg)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(
                    RichText::new(Icon::REGISTRY.glyph())
                        .size(12.0)
                        .color(p.faint),
                );
                ui.label(
                    RichText::new("Changes on this PC:")
                        .size(12.0)
                        .color(p.faint),
                );
                ui.label(RichText::new(text).size(12.0).color(p.muted));
            });
        });
    ui.add_space(6.0);
}

impl App {
    /// The status, read from Windows at most every two seconds.
    fn integration_status(&mut self) -> Status {
        if self.demo {
            let mut s = self.integration.demo_status.clone();
            s.autostart = self.autostart;
            return s;
        }
        match &self.integration.status {
            Some((s, at)) if at.elapsed() < Duration::from_secs(2) => s.clone(),
            _ => {
                let s = integration::status();
                self.integration.status = Some((s.clone(), Instant::now()));
                s
            }
        }
    }

    fn forget_status(&mut self) {
        self.integration.status = None;
    }

    pub(super) fn settings_page_switch(&mut self, ui: &mut Ui) {
        let current = match self.settings_page {
            SettingsPage::General => 0,
            SettingsPage::Integration => 1,
        };
        if let Some(i) = widgets::segmented(ui, &["General", "Windows integration"], current) {
            self.settings_page = [SettingsPage::General, SettingsPage::Integration][i];
            self.forget_status();
        }
    }

    pub(super) fn integration_ui(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let ctx = ui.ctx().clone();
        let status = self.integration_status();
        let mut desktop_changed = false;
        let mut changed = false;
        if self.integration.hotkey_text.is_empty() {
            self.integration.hotkey_text = self.settings.quick_hotkey.clone();
        }
        let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if let Some(y) = self.integration.scroll_to {
            area = area.vertical_scroll_offset(y);
            if !self.taking_screenshot() {
                self.integration.scroll_to = None;
            }
        }
        area.show(ui, |ui| {
                ui.set_width(ui.available_width() - 12.0);

                // ---- Summary ----
                let mut on: Vec<&str> = Vec::new();
                if self.settings.quick_enabled {
                    on.push("quick search popup");
                }
                if self.settings.quick_replace_search && self.settings.quick_enabled {
                    on.push("Windows search take-over");
                }
                if status.explorer_menu {
                    on.push("Explorer menu item");
                }
                if status.launcher_shortcut {
                    on.push("launcher shortcut");
                }
                if status.autostart {
                    on.push("start with Windows");
                }
                if self.settings.tray_icon {
                    on.push("tray icon");
                }
                if self.settings.hotkey_enabled {
                    on.push("main window hotkey");
                }
                widgets::card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(Icon::SHIELD.glyph()).size(16.0).color(p.ok));
                        ui.label(
                            RichText::new(if on.is_empty() {
                                "Nothing is turned on. FindForge changes nothing in Windows until you turn something on here.".to_string()
                            } else {
                                format!("Turned on: {}.", on.join(", "))
                            })
                            .size(14.0),
                        );
                    });
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(
                            "Everything here is for your Windows account only (no administrator rights), can be turned off one by one, and is removed by “Remove all integration” below and by the uninstaller.",
                        )
                        .size(12.5)
                        .color(p.muted),
                    );
                });
                ui.add_space(4.0);

                // ---- Quick search popup ----
                widgets::card(ui, |ui| {
                    widgets::section(ui, "Quick search popup");
                    setting(
                        ui,
                        "Quick search popup",
                        "A small search window next to the taskbar, opened with a key combination from anywhere. Type, Enter opens, Ctrl+Enter shows in folder, right-click gives the Explorer menu, Esc or a click elsewhere closes it.",
                        |ui| {
                            if switch(ui, &mut self.settings.quick_enabled) {
                                desktop_changed = true;
                            }
                        },
                    );
                    changes(
                        ui,
                        "nothing is stored. The key combination is reserved with Windows only while FindForge runs, and released when it ends.",
                    );
                    self.quick_hotkey_row(ui, &mut desktop_changed);
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if widgets::primary_button(ui, "Try it", true)
                            .on_hover_text("Opens the popup now (Esc closes it)")
                            .clicked()
                        {
                            self.open_quick_here(&ctx, PopupRequest::default());
                        }
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("Opens the popup now, next to the taskbar of the screen the mouse is on.")
                                .size(12.5)
                                .color(p.muted),
                        );
                    });
                    ui.add_space(6.0);
                    setting(
                        ui,
                        "Search the open folder when File Explorer is in front",
                        "With an Explorer window in front, the popup searches only the folder it shows (click the folder chip to search everywhere).",
                        |ui| {
                            let enabled = self.settings.quick_enabled;
                            let mut v = self.settings.quick_explorer_scope && enabled;
                            if widgets::toggle(ui, v, enabled).clicked() {
                                v = !v;
                                self.settings.quick_explorer_scope = v;
                                changed = true;
                            }
                        },
                    );
                    changes(
                        ui,
                        "nothing. When you press the key, FindForge asks Windows' list of open folder windows which folder that window shows.",
                    );
                });
                ui.add_space(4.0);

                // ---- Taskbar launcher ----
                widgets::card(ui, |ui| {
                    widgets::section(ui, "Taskbar button");
                    setting(
                        ui,
                        "“FindForge Quick Search” in the Start menu",
                        "A Start menu entry that opens the popup. For a taskbar button, find it in Start, right-click it and choose Pin to taskbar. FindForge never pins anything itself.",
                        |ui| {
                            let has = status.launcher_shortcut;
                            let label = if has { "Remove" } else { "Add to Start menu" };
                            if widgets::ghost_button(ui, label).clicked() {
                                self.toggle_launcher(!has);
                            }
                        },
                    );
                    changes(
                        ui,
                        "creates the shortcut %APPDATA%\\Microsoft\\Windows\\Start Menu\\Programs\\FindForge Quick Search.lnk (FindForge.exe --popup).",
                    );
                });
                ui.add_space(4.0);

                // ---- File Explorer ----
                widgets::card(ui, |ui| {
                    widgets::section(ui, "File Explorer");
                    setting(
                        ui,
                        "“Search with FindForge” in folder menus",
                        "Right-click a folder, a drive or the empty space in a folder window: the popup opens searching only that folder. On Windows 11 the item is under “Show more options”.",
                        |ui| {
                            let mut v = status.explorer_menu;
                            if switch(ui, &mut v) {
                                self.set_explorer_menu(v);
                            }
                        },
                    );
                    changes(
                        ui,
                        "adds the keys HKCU\\Software\\Classes\\Directory\\shell\\FindForge.Search, …\\Directory\\Background\\shell\\FindForge.Search and …\\Drive\\shell\\FindForge.Search.",
                    );
                });
                ui.add_space(4.0);

                // ---- Windows search ----
                widgets::card(ui, |ui| {
                    widgets::section(ui, "Windows search (experimental)");
                    setting(
                        ui,
                        "Open FindForge instead of Windows search",
                        "When you press Win+S, or open Start and begin typing, Windows search closes and the popup opens with what you typed. Shortcuts with Ctrl, Alt or Win are left alone. Needs the quick search popup, and FindForge running.",
                        |ui| {
                            let enabled = self.settings.quick_enabled;
                            let mut v = self.settings.quick_replace_search && enabled;
                            if widgets::toggle(ui, v, enabled).clicked() {
                                v = !v;
                                self.settings.quick_replace_search = v;
                                desktop_changed = true;
                            }
                        },
                    );
                    changes(
                        ui,
                        "nothing is stored. While it is on and FindForge runs, FindForge notes which window is in front; only while Start or Windows search is open does it read the keyboard, to hand your typing over, and it stops when they close. No program is modified and no keys are kept.",
                    );
                    note(
                        ui,
                        "Experimental: Start and Windows search are part of Windows and change with its updates. If anything feels wrong, turn this off; everything goes back to normal at once.",
                    );
                });
                ui.add_space(4.0);

                // ---- Background ----
                widgets::card(ui, |ui| {
                    widgets::section(ui, "Running in the background");
                    setting(
                        ui,
                        "Tray icon",
                        "Show FindForge in the notification area.",
                        |ui| {
                            if switch(ui, &mut self.settings.tray_icon) {
                                desktop_changed = true;
                            }
                        },
                    );
                    setting(
                        ui,
                        "Keep running when the window is closed",
                        "The close button hides the window; the index stays live, and the popup opens instantly. Needs the tray icon.",
                        |ui| {
                            let enabled = self.settings.tray_icon;
                            let mut v = self.settings.close_to_tray && enabled;
                            if widgets::toggle(ui, v, enabled).clicked() {
                                v = !v;
                                self.settings.close_to_tray = v;
                                changed = true;
                            }
                        },
                    );
                    setting(
                        ui,
                        "Start with Windows (in the tray)",
                        "Start hidden in the tray when you sign in, so the popup is ready at once.",
                        |ui| {
                            let mut v = status.autostart;
                            if switch(ui, &mut v) {
                                if self.demo {
                                    self.autostart = v;
                                } else {
                                    match desktop::set_autostart(v) {
                                        Ok(()) => {
                                            self.autostart = v;
                                            if v && !self.settings.tray_icon {
                                                self.settings.tray_icon = true;
                                                desktop_changed = true;
                                            }
                                        }
                                        Err(e) => self.toast(e, true),
                                    }
                                }
                                self.forget_status();
                            }
                        },
                    );
                    changes(
                        ui,
                        "adds the value “FindForge” to HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run.",
                    );
                    setting(
                        ui,
                        "Hotkey for the main window",
                        "Bring the full FindForge window to the front from anywhere; press again to put it away.",
                        |ui| {
                            if switch(ui, &mut self.settings.hotkey_enabled) {
                                desktop_changed = true;
                            }
                            let resp = small_field(ui, &mut self.hotkey_text, "Ctrl+Alt+F", 120.0);
                            let valid = desktop::parse_hotkey(&self.hotkey_text).is_some();
                            if resp.changed() && valid {
                                self.settings.hotkey = self.hotkey_text.trim().to_string();
                                desktop_changed = true;
                            }
                            if !valid {
                                ui.label(RichText::new("Not a hotkey").size(12.5).color(p.danger))
                                    .on_hover_text(
                                        "Use Ctrl, Alt or Win (optionally Shift) plus a letter, digit, Space or F1 to F24, for example Ctrl+Alt+F.",
                                    );
                            }
                        },
                    );
                    setting(
                        ui,
                        "Always run as administrator",
                        "Ask for administrator rights at every start, for the fastest indexing of NTFS drives.",
                        |ui| changed |= switch(ui, &mut self.settings.always_admin),
                    );
                });
                ui.add_space(4.0);

                // ---- Remove all ----
                widgets::card(ui, |ui| {
                    widgets::section(ui, "Remove all integration");
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), 46.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.vertical(|ui| {
                                ui.set_max_width((ui.available_width() - 260.0).max(200.0));
                                ui.label(
                                    RichText::new(
                                        "Turns everything on this page off and removes what FindForge added to Windows: the startup entry, the Explorer menu item and the launcher shortcut. Your index, bookmarks and history stay.",
                                    )
                                    .size(12.5)
                                    .color(p.muted),
                                );
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let armed = self
                                    .integration
                                    .confirm_remove
                                    .is_some_and(|t| t.elapsed() < Duration::from_secs(5));
                                let label = if armed {
                                    "Click again to remove"
                                } else {
                                    "Remove all integration"
                                };
                                if widgets::danger_button(ui, label, true).clicked() {
                                    if armed {
                                        self.integration.confirm_remove = None;
                                        self.remove_all_integration();
                                    } else {
                                        self.integration.confirm_remove = Some(Instant::now());
                                        ctx.request_repaint_after(Duration::from_secs(5));
                                    }
                                }
                            });
                        },
                    );
                });
                ui.add_space(12.0);
            });
        if desktop_changed {
            self.apply_desktop_settings();
            changed = true;
        }
        if changed {
            self.save_settings();
        }
    }

    /// The hotkey picker of the popup: a field, a Record button, a Win
    /// switch, and what the combination clashes with.
    fn quick_hotkey_row(&mut self, ui: &mut Ui, desktop_changed: &mut bool) {
        let p = pal(ui);
        if self.integration.recording {
            let mut picked = None;
            let mut cancel = false;
            ui.ctx().input_mut(|i| {
                for e in &i.events {
                    if let egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } = e
                    {
                        if *key == Key::Escape {
                            cancel = true;
                        } else if let Some(name) = key_text(*key) {
                            let mut parts: Vec<&str> = Vec::new();
                            if modifiers.ctrl {
                                parts.push("Ctrl");
                            }
                            if modifiers.alt {
                                parts.push("Alt");
                            }
                            if modifiers.shift {
                                parts.push("Shift");
                            }
                            if self.integration.record_win {
                                parts.push("Win");
                            }
                            picked = Some(format!("{}+{name}", parts.join("+")));
                        }
                    }
                }
                if picked.is_some() || cancel {
                    i.events.clear();
                }
            });
            if cancel {
                self.integration.recording = false;
            }
            if let Some(t) = picked {
                self.integration.recording = false;
                self.integration.hotkey_text = t.trim_start_matches('+').to_string();
            }
        }
        let parsed = hotkeys::parse_hotkey(&self.integration.hotkey_text);
        let others: Vec<(&str, hotkeys::Hotkey)> = if self.settings.hotkey_enabled {
            hotkeys::parse_hotkey(&self.settings.hotkey)
                .map(|h| vec![("Show the main window", h)])
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let clashes = parsed
            .map(|h| hotkeys::clashes(h, &others))
            .unwrap_or_default();
        let worst = hotkeys::worst(&clashes);
        setting(
            ui,
            "Key combination",
            "Click Record and press the keys, or type them (Ctrl, Alt, Shift, Win + a letter, digit, Space or F1–F24).",
            |ui| {
                let recording = self.integration.recording;
                if widgets::ghost_button(ui, if recording { "Press keys… (Esc)" } else { "Record" })
                    .clicked()
                {
                    self.integration.recording = !recording;
                }
                let r = widgets::checkbox(ui, &mut self.integration.record_win, "Win");
                r.on_hover_text("Include the Windows key (it cannot be recorded by pressing it).");
                small_field(ui, &mut self.integration.hotkey_text, hotkeys::DEFAULT_QUICK_HOTKEY, 150.0);
            },
        );
        // Apply a new, usable combination.
        if let Some(h) = parsed {
            let text = h.text();
            if text != self.settings.quick_hotkey && worst != Some(Severity::Blocked) {
                self.settings.quick_hotkey = text;
                self.integration.free = None;
                *desktop_changed = true;
            }
        }
        // Problems with it.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            match parsed {
                None => {
                    ui.label(
                        RichText::new(Icon::ERROR.glyph())
                            .size(12.5)
                            .color(p.danger),
                    );
                    ui.label(
                        RichText::new(
                            "Not a key combination FindForge can use; the last good one stays.",
                        )
                        .size(12.5)
                        .color(p.danger),
                    );
                }
                Some(_) if clashes.is_empty() => {
                    ui.label(RichText::new(Icon::CHECK.glyph()).size(12.5).color(p.ok));
                    ui.label(
                        RichText::new(format!(
                            "{} is not one of the shortcuts Windows keeps for itself.",
                            self.settings.quick_hotkey
                        ))
                        .size(12.5)
                        .color(p.muted),
                    );
                }
                Some(_) => {}
            }
        });
        for c in &clashes {
            let (icon, color) = match c.severity {
                Severity::Blocked => (Icon::ERROR, p.danger),
                Severity::Warning => (Icon::WARNING, p.warn),
                Severity::Note => (Icon::INFO, p.info),
            };
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new(icon.glyph()).size(12.5).color(color));
                ui.label(RichText::new(&c.text).size(12.5).color(color));
            });
        }
        if worst == Some(Severity::Blocked) {
            note(ui, "This combination is not used; pick another.");
        }
        // Is another program holding it? (Checked when asked; FindForge's
        // own registration of it counts as held, so it is not checked then.)
        if let Some(h) = parsed.filter(|_| worst != Some(Severity::Blocked)) {
            ui.horizontal(|ui| {
                let own = self.settings.quick_enabled && h.text() == self.settings.quick_hotkey;
                let can_check = !self.demo && !own;
                if widgets::ghost_button_enabled(ui, "Check if it is free", can_check)
                    .on_hover_text(if own {
                        "FindForge holds this combination right now; turn the popup off to check it."
                    } else {
                        "Asks Windows whether another running program uses it"
                    })
                    .clicked()
                {
                    self.integration.free = Some((h.text(), desktop::hotkey_free(h)));
                }
                if let Some((t, free)) = &self.integration.free {
                    if *t == h.text() {
                        ui.label(
                            RichText::new(if *free {
                                format!("{t} is free.")
                            } else {
                                format!("{t} is used by another running program.")
                            })
                            .size(12.5)
                            .color(if *free { p.ok } else { p.danger }),
                        );
                    }
                }
            });
        }
    }

    fn toggle_launcher(&mut self, on: bool) {
        if self.demo {
            self.integration.demo_status.launcher_shortcut = on;
            return;
        }
        let Some(link) = shortcut::start_menu_shortcut() else {
            self.toast("Could not find your Start menu folder.", true);
            return;
        };
        let result = if on {
            match std::env::current_exe() {
                Ok(exe) => shortcut::create(&link, &exe),
                Err(e) => Err(format!("Could not find the program path: {e}")),
            }
        } else {
            shortcut::remove(&link)
        };
        match result {
            Ok(()) => self.toast(
                if on {
                    "Added “FindForge Quick Search” to the Start menu. Right-click it there › Pin to taskbar for a taskbar button."
                } else {
                    "Removed the Start menu shortcut. A taskbar button pinned from it can be unpinned with a right-click."
                },
                false,
            ),
            Err(e) => self.toast(e, true),
        }
        self.forget_status();
    }

    fn set_explorer_menu(&mut self, on: bool) {
        if self.demo {
            self.integration.demo_status.explorer_menu = on;
            return;
        }
        let Some(exe) = integration::exe_path() else {
            self.toast("Could not find the program path.", true);
            return;
        };
        match registry::set_explorer_menu(&registry::Hive::real(), &exe, on) {
            Ok(()) => {
                if on {
                    self.toast(
                        "Added “Search with FindForge” to the menus of folders and drives.",
                        false,
                    );
                }
            }
            Err(e) => self.toast(e, true),
        }
        self.forget_status();
    }

    /// Turns everything off and removes what was added to Windows.
    pub(super) fn remove_all_integration(&mut self) {
        self.settings.quick_enabled = false;
        self.settings.quick_replace_search = false;
        self.settings.quick_explorer_scope = false;
        self.settings.hotkey_enabled = false;
        self.settings.tray_icon = false;
        self.settings.close_to_tray = false;
        self.autostart = false;
        self.apply_desktop_settings();
        self.save_settings();
        if self.demo {
            self.integration.demo_status = Status::default();
            self.toast("Demo: every integration is off.", false);
            return;
        }
        let errors = integration::remove_all();
        self.forget_status();
        if errors.is_empty() {
            self.toast(
                "All Windows integration is off and removed. If you pinned the launcher to the taskbar, unpin it with a right-click.",
                false,
            );
        } else {
            self.toast(errors.join(" "), true);
        }
    }

    /// The one-time offer, on the first start after installing or updating.
    pub(super) fn integration_offer(&mut self, ctx: &egui::Context) {
        let due = !self.demo
            && !self.screenshot_run()
            && !self.settings.integration_offer_done
            && !self.modal_open();
        if due {
            self.integration.offer_open = true;
        }
        if !self.integration.offer_open {
            return;
        }
        let p = pal_ctx(ctx);
        let mut answer: Option<bool> = None;
        let modal = egui::Modal::new(egui::Id::new("integration-offer"))
            .frame(
                Frame::new()
                    .fill(p.card)
                    .stroke(egui::Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(22)),
            )
            .show(ctx, |ui| {
                ui.set_width(520.0);
                ui.label(RichText::new("Search from anywhere?").font(semibold(19.0)));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "FindForge can open a small search popup next to the taskbar with a key combination, add “Search with FindForge” to File Explorer's folder menus, give you a taskbar button for it, and more.",
                    )
                    .color(p.muted),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "All of it is off until you turn it on, it is for your account only, and “Remove all integration” undoes it in one click.",
                    )
                    .size(13.0)
                    .color(p.muted),
                );
                ui.add_space(12.0);
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 34.0),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        if widgets::primary_button(ui, "Show the options", true).clicked() {
                            answer = Some(true);
                        }
                        if widgets::ghost_button(ui, "Not now").clicked() {
                            answer = Some(false);
                        }
                    },
                );
            });
        if modal.should_close() && answer.is_none() {
            answer = Some(false);
        }
        if let Some(show) = answer {
            self.integration.offer_open = false;
            self.settings.integration_offer_done = true;
            self.save_settings();
            if show {
                self.tab = Tab::Settings;
                self.settings_page = SettingsPage::Integration;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_keys_become_hotkey_text() {
        assert_eq!(key_text(Key::A).as_deref(), Some("A"));
        assert_eq!(key_text(Key::Num7).as_deref(), Some("7"));
        assert_eq!(key_text(Key::F12).as_deref(), Some("F12"));
        assert_eq!(key_text(Key::Space).as_deref(), Some("Space"));
        assert_eq!(key_text(Key::Enter), None);
        assert_eq!(key_text(Key::ArrowUp), None);
        // What the recorder makes parses back.
        for k in [Key::A, Key::Num0, Key::F1, Key::F24, Key::Space] {
            let t = format!("Ctrl+Alt+{}", key_text(k).unwrap());
            assert!(hotkeys::parse_hotkey(&t).is_some(), "{t}");
        }
    }
}
