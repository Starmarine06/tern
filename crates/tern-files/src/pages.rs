//! Home, Gallery and Settings.

use std::path::PathBuf;

use eframe::egui::{
    self, CornerRadius, Rect, Role, Sense, ThemePreference, Ui, WidgetInfo, pos2, vec2,
};
use tern_core::{Kind, human_size};
use tern_ui::{icon, palette};
use tern_win::defaults::Takeover;
use tern_win::dnd::Zone;

use crate::Files;
use crate::list::file_name;
use crate::view::{glyph, highlight, text};

const CELL: f32 = 168.0;

impl Files {
    /// A clickable card for a folder or drive.
    fn card(
        &mut self,
        ui: &mut Ui,
        symbol: &str,
        name: &str,
        detail: Option<(String, f32)>,
        folder: PathBuf,
    ) {
        let p = palette(ui.ctx());
        let (rect, response) = ui.allocate_exact_size(vec2(176.0, 58.0), Sense::click());
        ui.painter()
            .rect_filled(rect, CornerRadius::same(10), p.surface);
        highlight(ui, rect, &response, false, p);
        let tint = if symbol == icon::DRIVE {
            p.accent
        } else {
            p.folder
        };
        let at = pos2(rect.left() + 26.0, rect.center().y);
        let real = if symbol == icon::DRIVE {
            self.drive_icon(ui, &folder, 30.0)
        } else {
            self.file_icon(ui, &folder, true, None, 30.0)
        };
        match real {
            Some(texture) => crate::icons::paint(ui, &texture, at, 30.0, 1.0),
            None => glyph(ui, at, symbol, 22.0, tint),
        }
        let x = rect.left() + 50.0;
        let width = rect.width() - 58.0;
        match detail {
            Some((line, used)) => {
                text(ui, pos2(x, rect.top() + 17.0), width, name, 14.0, p.text);
                text(ui, pos2(x, rect.top() + 34.0), width, &line, 11.5, p.muted);
                let bar = Rect::from_min_size(pos2(x, rect.top() + 46.0), vec2(width, 4.0));
                ui.painter().rect_filled(bar, CornerRadius::same(2), p.line);
                let fill = Rect::from_min_size(bar.min, vec2(width * used, 4.0));
                let color = if used > 0.9 { p.bad } else { p.accent };
                ui.painter().rect_filled(fill, CornerRadius::same(2), color);
            }
            None => {
                text(ui, pos2(x, rect.center().y), width, name, 14.0, p.text);
            }
        }
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{name} card")));
        self.zones.push(Zone {
            rect: [rect.left(), rect.top(), rect.right(), rect.bottom()],
            folder: folder.clone(),
        });
        if response.clicked() {
            let ctx = ui.ctx().clone();
            self.go(folder, &ctx);
        }
    }

    pub fn search_page(&mut self, ui: &mut Ui) {
        let p = palette(ui.ctx());
        let in_folder = !self.dir.to_string_lossy().starts_with("::");
        ui.horizontal(|ui| {
            if in_folder {
                let name = self.dir.file_name().unwrap_or(self.dir.as_os_str());
                let here = format!("In {}", name.to_string_lossy());
                let mut everywhere = self.searcher.everywhere;
                ui.selectable_value(&mut everywhere, false, here);
                ui.selectable_value(&mut everywhere, true, "Everywhere");
                if everywhere != self.searcher.everywhere {
                    self.searcher.everywhere = everywhere;
                    let ctx = ui.ctx().clone();
                    self.query_changed(&ctx);
                }
            }
            ui.add_space(8.0);
            if self.searcher.running {
                ui.spinner();
            }
            let status = self.searcher.status();
            ui.label(egui::RichText::new(status).small().color(p.muted));
        });
        self.folder_page(ui);
    }

    pub fn home_page(&mut self, ui: &mut Ui) {
        let p = palette(ui.ctx());
        let heading = |ui: &mut Ui, title: &str| {
            ui.add_space(8.0);
            ui.label(egui::RichText::new(title).color(p.muted));
        };
        heading(ui, "Folders");
        let folders: Vec<_> = self
            .places
            .iter()
            .map(|place| (place.icon, place.name.clone(), place.path.clone()))
            .chain(self.settings.pins.iter().map(|pin| {
                let name = pin.file_name().unwrap_or(pin.as_os_str());
                (icon::PIN, name.to_string_lossy().into_owned(), pin.clone())
            }))
            .collect();
        ui.horizontal_wrapped(|ui| {
            for (symbol, name, path) in folders {
                self.card(ui, symbol, &name, None, path);
            }
        });
        heading(ui, "Drives");
        let drives: Vec<_> = self
            .drives
            .iter()
            .map(|d| {
                let used = if d.total == 0 {
                    0.0
                } else {
                    1.0 - d.free as f32 / d.total as f32
                };
                let line = match (d.total, &d.remote) {
                    (0, Some(_)) => "Not reachable".to_owned(),
                    _ => format!("{} free of {}", human_size(d.free), human_size(d.total)),
                };
                (d.name.clone(), (line, used), d.path.clone())
            })
            .collect();
        ui.horizontal_wrapped(|ui| {
            for (name, detail, path) in drives {
                self.card(ui, icon::DRIVE, &name, Some(detail), path);
            }
        });
        heading(ui, "Recent files");
        self.background(ui);
        self.rows(ui);
    }

    pub fn gallery_page(&mut self, ui: &mut Ui) {
        let p = palette(ui.ctx());
        self.background(ui);
        if self.shown.is_empty() {
            self.empty_note(ui);
            return;
        }
        let across = ((ui.available_width() / CELL) as usize).max(1);
        let rows = self.shown.len().div_ceil(across);
        let jump = std::mem::take(&mut self.scroll_to_selected)
            .then(|| {
                let lead = self.selection.lead()?;
                self.shown.iter().position(|&i| i == lead)
            })
            .flatten();
        let mut opened = None;
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        Self::scroll_area()
            .id_salt("gallery")
            .show_rows(ui, CELL, rows, |ui, range| {
                let left = ui.max_rect().left();
                let top = ui.max_rect().top() - range.start as f32 * CELL;
                let cell = move |n: usize| {
                    let at = pos2((n % across) as f32 * CELL, (n / across) as f32 * CELL);
                    Rect::from_min_size(at, vec2(CELL, CELL))
                };
                if let Some(n) = jump {
                    ui.scroll_to_rect(cell(n).translate(vec2(left, top)), None);
                }
                for row in range {
                    ui.horizontal(|ui| {
                        for n in row * across..((row + 1) * across).min(self.shown.len()) {
                            let index = self.shown[n];
                            let entry = &self.entries[index];
                            let (path, modified) = (self.dir.join(&entry.name), entry.modified);
                            let video = entry.kind() == Kind::Video;
                            let name = file_name(&entry.name).to_owned();
                            let (rect, response) =
                                ui.allocate_exact_size(vec2(CELL, CELL), Sense::click_and_drag());
                            let selected = self.selection.contains(index);
                            highlight(ui, rect.shrink(3.0), &response, selected, p);
                            let frame = rect.shrink(10.0);
                            if let Some(texture) = self.picture(&path, modified, 256, false) {
                                let full = texture.resolution_vec2();
                                let scale = (frame.width() / full.x).min(frame.height() / full.y);
                                let target = Rect::from_center_size(frame.center(), full * scale);
                                egui::Image::new(&texture)
                                    .corner_radius(6)
                                    .paint_at(ui, target);
                            } else {
                                ui.painter()
                                    .rect_filled(frame, CornerRadius::same(6), p.surface);
                            }
                            if video {
                                glyph(ui, frame.center(), icon::VIDEO, 26.0, egui::Color32::WHITE);
                            }
                            response.widget_info(|| {
                                WidgetInfo::selected(Role::Button, true, selected, &name)
                            });
                            let response = response.on_hover_text(&name);
                            if self.item_input(ui, &response, index, true) {
                                opened = Some(index);
                            }
                        }
                    });
                }
                self.update_band(ui, pos2(left, top), cell);
            });
        if let Some(index) = opened {
            let ctx = ui.ctx().clone();
            self.open(index, &ctx);
        }
    }

    pub fn settings_page(&mut self, ui: &mut Ui) {
        let p = palette(ui.ctx());
        let before = self.settings.clone();
        let mut failed = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.add_space(8.0);
                let section = |ui: &mut Ui, title: &str, body: &mut dyn FnMut(&mut Ui)| {
                    egui::Frame::new()
                        .fill(p.surface)
                        .corner_radius(10)
                        .inner_margin(16)
                        .show(ui, |ui| {
                            ui.set_width(520.0_f32.min(ui.available_width()));
                            ui.heading(title);
                            ui.add_space(4.0);
                            body(ui);
                        });
                    ui.add_space(10.0);
                };
                let note = |ui: &mut Ui, line: &str| {
                    ui.label(egui::RichText::new(line).small().color(p.muted));
                };
                let settings = &mut self.settings;
                section(ui, "Appearance", &mut |ui| {
                    ui.horizontal(|ui| {
                        for (label, theme) in [
                            ("Follow Windows", ThemePreference::System),
                            ("Light", ThemePreference::Light),
                            ("Dark", ThemePreference::Dark),
                        ] {
                            ui.radio_value(&mut settings.theme, theme, label);
                        }
                    });
                    ui.checkbox(&mut settings.black, "Pure black background in dark mode");
                    ui.add_space(6.0);
                    ui.label("Accent colour");
                    ui.horizontal(|ui| {
                        let windows = tern_win::shell::accent().map(|c| ("Windows", c));
                        let choices = tern_ui::ACCENTS.into_iter().map(Some).chain([windows]);
                        for (n, choice) in choices.enumerate() {
                            let Some((name, [r, g, b])) = choice else {
                                continue;
                            };
                            let size = vec2(30.0, 30.0);
                            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                            let color = egui::Color32::from_rgb(r, g, b);
                            ui.painter().circle_filled(rect.center(), 10.0, color);
                            if settings.accent == n {
                                ui.painter()
                                    .circle_stroke(rect.center(), 13.5, (2.0, p.text));
                            }
                            response.widget_info(|| {
                                WidgetInfo::labeled(Role::Button, true, format!("{name} accent"))
                            });
                            if response.on_hover_text(name).clicked() {
                                settings.accent = n;
                            }
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label("Row spacing");
                        for (n, label) in ["Compact", "Comfortable", "Roomy"].iter().enumerate() {
                            ui.radio_value(&mut settings.density, n, *label);
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Text and icon size");
                        for zoom in [90, 100, 115, 130] {
                            ui.radio_value(&mut settings.zoom, zoom, format!("{zoom}%"));
                        }
                    });
                    ui.checkbox(&mut settings.stripes, "Shade every other row");
                });
                section(ui, "Files", &mut |ui| {
                    ui.checkbox(&mut settings.show_hidden, "Show hidden files");
                    ui.checkbox(&mut settings.preview, "Show the preview pane (Alt+P)");
                    ui.checkbox(
                        &mut settings.fast_copy,
                        "Fast copy for folders of small files",
                    );
                    note(
                        ui,
                        "Copies several files at once when nothing would be overwritten. \
                         Windows handles everything else.",
                    );
                });
                section(ui, "Startup", &mut |ui| {
                    ui.radio_value(&mut settings.start_home, true, "Open on Home");
                    ui.radio_value(&mut settings.start_home, false, "Open in my user folder");
                });
                section(ui, "Default file manager", &mut |ui| {
                    let takeover = Takeover::default();
                    let mut on = takeover.is_on();
                    let text = "Open folders and Win+E in Tern";
                    if ui.checkbox(&mut on, text).changed() {
                        let done = if on {
                            tern_win::defaults::enable().map(drop)
                        } else {
                            takeover.turn_off()
                        };
                        if let Err(err) = done {
                            failed = Some(format!("Could not change the default: {err}"));
                        }
                    }
                    note(
                        ui,
                        "Untick to give Explorer back. If Tern will not start, double-click \
                         %LOCALAPPDATA%\\Tern\\restore-explorer.reg.",
                    );
                });
                section(ui, "Pinned folders", &mut |ui| {
                    if settings.pins.is_empty() {
                        note(ui, "Right-click a folder and choose \"Pin to sidebar\".");
                    }
                    let mut remove = None;
                    for (n, pin) in settings.pins.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.button("Unpin").clicked() {
                                remove = Some(n);
                            }
                            ui.label(pin.display().to_string());
                        });
                    }
                    if let Some(n) = remove {
                        settings.pins.remove(n);
                    }
                });
            });
        if failed.is_some() {
            self.message = failed;
        }
        if self.settings != before {
            self.apply_look(ui.ctx());
            self.save_settings();
        }
    }
}
