//! Drawing: toolbar, sidebar, file list and status bar.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Instant;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Rect, Response, Role, Sense, Ui, WidgetInfo, pos2,
    vec2,
};
use tern_core::{Entry, Kind, human_size};
use tern_ui::{Palette, icon, palette};

use tern_win::dnd::Zone;

use crate::{BIN, Files, GALLERY, HOME, PC, Page, SETTINGS, context};

pub fn font(size: f32) -> FontId {
    FontId::proportional(size)
}

/// One line of text, vertically centred on `left`, ending in an ellipsis when it
/// does not fit. Returns its width.
pub fn text(ui: &Ui, left: egui::Pos2, width: f32, value: &str, size: f32, color: Color32) -> f32 {
    let mut job = egui::text::LayoutJob::simple_singleline(value.to_owned(), font(size), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    let galley = ui.painter().layout_job(job);
    let at = pos2(left.x, left.y - galley.size().y / 2.0);
    let used = galley.size().x;
    ui.painter().galley(at, galley, color);
    used
}

pub fn glyph(ui: &Ui, center: egui::Pos2, value: &str, size: f32, color: Color32) {
    ui.painter()
        .text(center, Align2::CENTER_CENTER, value, font(size), color);
}

/// Rounded background for hover and selection.
pub fn highlight(ui: &Ui, rect: Rect, response: &Response, selected: bool, p: Palette) {
    let fill = if selected {
        p.selected
    } else if response.hovered() {
        p.hover
    } else {
        return;
    };
    ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
}

pub fn icon_button(ui: &mut Ui, symbol: &str, label: &str, enabled: bool) -> Response {
    let p = palette(ui.ctx());
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(32.0, 32.0), sense);
    if enabled {
        highlight(ui, rect, &response, false, p);
    }
    let color = if enabled {
        p.text
    } else {
        p.muted.gamma_multiply(0.5)
    };
    glyph(ui, rect.center(), symbol, 14.0, color);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    response.on_hover_text(label)
}

pub fn kind_icon(kind: Kind, p: Palette) -> (&'static str, Color32) {
    match kind {
        Kind::Folder => (icon::FOLDER, p.folder),
        Kind::Picture => (icon::PICTURE, p.accent),
        Kind::Video => (icon::VIDEO, p.accent),
        Kind::Music => (icon::MUSIC, p.accent),
        Kind::Archive => (icon::ARCHIVE, p.folder),
        Kind::Code => (icon::CODE, p.accent),
        Kind::App => (icon::APP, p.text),
        Kind::Document => (icon::DOCUMENT, p.muted),
        Kind::Other => (icon::FILE, p.muted),
    }
}

impl Files {
    pub fn toolbar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if icon_button(ui, icon::BACK, "Back", !self.back.is_empty()).clicked() {
                self.go_back(&ctx);
            }
            if icon_button(ui, icon::FORWARD, "Forward", !self.forward.is_empty()).clicked() {
                self.go_forward(&ctx);
            }
            if icon_button(
                ui,
                icon::UP,
                "Up one folder",
                self.folder().is_some_and(|f| f.parent().is_some()),
            )
            .clicked()
            {
                self.up(&ctx);
            }
            if self.refresh_button(ui).clicked() {
                self.spun = Some(Instant::now());
                self.refresh(&ctx);
            }
            ui.add_space(8.0);
            let search_width = (ui.available_width() * 0.3).clamp(140.0, 260.0);
            let bar_width = (ui.available_width() - search_width - 42.0).max(80.0);
            self.address_bar(ui, bar_width);
            ui.add_space(6.0);
            self.search_box(ui, search_width);
            ui.add_space(4.0);
            let (eye, label) = if self.settings.show_hidden {
                (icon::EYE, "Hide hidden files")
            } else {
                (icon::EYE_OFF, "Show hidden files")
            };
            if icon_button(ui, eye, label, true).clicked() {
                self.settings.show_hidden = !self.settings.show_hidden;
                self.save_settings();
                self.refresh_view();
            }
        });
    }

    fn refresh_button(&mut self, ui: &mut Ui) -> Response {
        const TURN: f32 = 0.6;
        let p = palette(ui.ctx());
        let (rect, response) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
        highlight(ui, rect, &response, false, p);
        let elapsed = self.spun.map(|s| s.elapsed().as_secs_f32());
        // A slow folder keeps it turning; a fast one still gets a full turn.
        let turning = elapsed.is_some_and(|t| t < TURN || self.loading.is_some());
        let angle = if turning {
            ui.ctx().request_repaint();
            let part = elapsed.unwrap_or_default() / TURN;
            // Eases in and out over one turn.
            let eased = part.fract() * part.fract() * (3.0 - 2.0 * part.fract());
            eased * std::f32::consts::TAU
        } else {
            self.spun = None;
            0.0
        };
        let color = if turning { p.accent } else { p.text };
        let galley = ui
            .painter()
            .layout_no_wrap(icon::REFRESH.to_owned(), font(14.0), color);
        let corner = rect.center() - galley.size() / 2.0;
        let shape = egui::epaint::TextShape::new(corner, galley, color)
            .with_angle_and_anchor(angle, Align2::CENTER_CENTER);
        ui.painter().add(shape);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Refresh"));
        response.on_hover_text("Refresh (F5)")
    }

    pub fn command_bar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let p = palette(&ctx);
        let some = !self.selection.is_empty();
        let here = self.folder().is_some();
        let one = self.selection.len() == 1 && here;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if icon_button(ui, icon::NEW_FOLDER, "New folder", here).clicked() {
                self.create(true, &ctx);
            }
            ui.add_space(10.0);
            if icon_button(ui, icon::CUT, "Cut", some).clicked() {
                self.copy(true);
            }
            if icon_button(ui, icon::COPY, "Copy", some).clicked() {
                self.copy(false);
            }
            if icon_button(ui, icon::PASTE, "Paste", here).clicked() {
                self.paste(&ctx);
            }
            if icon_button(ui, icon::RENAME, "Rename", one).clicked() {
                self.start_rename();
            }
            if icon_button(ui, icon::DELETE, "Delete", some).clicked() {
                self.delete(false, &ctx);
            }
            ui.add_space(10.0);
            if icon_button(ui, icon::UNDO, "Undo", self.can_undo()).clicked() {
                self.undo(&ctx);
            }
            if icon_button(ui, icon::REDO, "Redo", self.can_redo()).clicked() {
                self.redo(&ctx);
            }
            ui.add_space(10.0);
            let view = icon_button(ui, icon::VIEW, "Change view", true);
            if view.clicked() {
                self.popup = Some(context::Popup::below(view.rect, context::Kind::Views));
            }
            if icon_button(ui, icon::PANE, "Preview pane", true).clicked() {
                self.settings.preview = !self.settings.preview;
                self.save_settings();
            }
            if self.busy > 0 {
                ui.add_space(10.0);
                ui.spinner();
                match &self.progress {
                    Some(progress) if progress.total.load(Ordering::Relaxed) > 0 => {
                        let done = progress.done.load(Ordering::Relaxed);
                        let total = progress.total.load(Ordering::Relaxed);
                        let bar = egui::ProgressBar::new(done as f32 / total as f32)
                            .desired_width(180.0)
                            .text(format!("{done} of {total}"));
                        ui.add(bar);
                        if ui.button("Cancel").clicked() {
                            progress.cancel.store(true, Ordering::Relaxed);
                        }
                        ctx.request_repaint_after(std::time::Duration::from_millis(100));
                    }
                    _ => {
                        ui.label(egui::RichText::new("Working…").small().color(p.muted));
                    }
                }
            }
        });
    }

    fn address_bar(&mut self, ui: &mut Ui, width: f32) {
        let ctx = ui.ctx().clone();
        let p = palette(&ctx);
        let (rect, response) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), p.field);
        let inner = rect.shrink2(vec2(8.0, 2.0));
        let mut bar = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        bar.set_clip_rect(inner);

        if self.editing_path {
            let edit = egui::TextEdit::singleline(&mut self.path_text)
                .frame(egui::Frame::NONE)
                .desired_width(inner.width());
            let edit = bar.add(edit);
            if std::mem::take(&mut self.focus_path) {
                edit.request_focus();
            } else if edit.lost_focus() {
                self.editing_path = false;
                if bar.input(|i| i.key_pressed(egui::Key::Enter)) {
                    self.go_to_typed(&ctx);
                }
            }
            return;
        }

        let title = match self.page() {
            Page::Folder => None,
            Page::Home => Some("Home"),
            Page::Gallery => Some("Gallery"),
            Page::Settings => Some("Settings"),
            Page::Search => Some("Search results"),
            Page::Server | Page::Zip => None,
            Page::Pc => Some("This PC"),
            Page::Bin => Some("Recycle Bin"),
        };
        if let Some(title) = title {
            bar.label(title);
            if response.clicked() {
                self.edit_path();
            }
            return;
        }

        let mut parts: Vec<PathBuf> = self.dir.ancestors().map(PathBuf::from).collect();
        parts.reverse();
        parts.retain(|p| !p.as_os_str().is_empty() && p.as_os_str() != "\\\\");
        // Keep the drive and the last few folders, which is what people aim for.
        let room = ((inner.width() / 130.0) as usize).clamp(1, 5);
        let hidden = parts.len().saturating_sub(room + 1);
        let mut target = None;
        bar.spacing_mut().item_spacing.x = 0.0;
        bar.spacing_mut().button_padding = vec2(6.0, 3.0);
        bar.spacing_mut().interact_size.y = 24.0;
        bar.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        for (i, part) in parts.iter().enumerate() {
            if i > 0 && i <= hidden {
                if i == 1 {
                    bar.label(
                        egui::RichText::new(icon::CHEVRON_RIGHT)
                            .size(9.0)
                            .color(p.muted),
                    );
                    bar.label(egui::RichText::new(" … ").color(p.muted));
                }
                continue;
            }
            if i > 0 {
                bar.label(
                    egui::RichText::new(icon::CHEVRON_RIGHT)
                        .size(9.0)
                        .color(p.muted),
                );
            }
            let name = part.file_name().map_or_else(
                || part.display().to_string().trim_end_matches('\\').to_owned(),
                |n| n.to_string_lossy().into_owned(),
            );
            let crumb = bar.button(name);
            let r = crumb.rect;
            self.zones.push(Zone {
                rect: [r.left(), r.top(), r.right(), r.bottom()],
                folder: part.clone(),
            });
            if crumb.clicked() {
                target = Some(part.clone());
            }
        }
        if let Some(dir) = target {
            self.go(dir, &ctx);
        } else if response.clicked() {
            self.edit_path();
        }
    }

    fn search_box(&mut self, ui: &mut Ui, width: f32) {
        let p = palette(ui.ctx());
        let (rect, _) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), p.field);
        glyph(
            ui,
            pos2(rect.left() + 16.0, rect.center().y),
            icon::SEARCH,
            13.0,
            p.muted,
        );
        let area = Rect::from_min_max(rect.min + vec2(30.0, 5.0), rect.max - vec2(8.0, 5.0));
        let hint = if self.folder().is_some() {
            "Search here and below"
        } else {
            "Search your PC"
        };
        let edit = egui::TextEdit::singleline(&mut self.query)
            .frame(egui::Frame::NONE)
            .hint_text(hint)
            .desired_width(area.width());
        let edit = ui.put(area, edit);
        let wanted = ui.input_mut(|i| {
            i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)
                || i.consume_key(egui::Modifiers::COMMAND, egui::Key::E)
        });
        if wanted {
            edit.request_focus();
        }
        let ctx = ui.ctx().clone();
        // Indexing starts as soon as the box is used, so it is ready sooner.
        if edit.gained_focus() {
            self.searcher.prepare(&ctx);
        }
        if edit.changed() {
            self.query_changed(&ctx);
        }
        // Enter or the down arrow moves on to the results.
        let onward =
            ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::ArrowDown));
        if edit.lost_focus()
            && onward
            && self.selection.is_empty()
            && let Some(&first) = self.shown.first()
        {
            self.selection.only(first);
        }
    }

    /// One sidebar line; folders also accept drops.
    fn side_item(&mut self, ui: &mut Ui, symbol: &str, name: &str, path: PathBuf) {
        let p = palette(ui.ctx());
        let active = path == self.dir;
        let size = vec2(ui.available_width(), 30.0);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        highlight(ui, rect, &response, active, p);
        let color = if active { p.accent } else { p.muted };
        let at = pos2(rect.left() + 18.0, rect.center().y);
        let folder = !path.to_string_lossy().starts_with("::");
        let real = folder.then(|| self.file_icon(ui, &path, true, None, 18.0));
        match real.flatten() {
            Some(texture) => crate::icons::paint(ui, &texture, at, 18.0, 1.0),
            None => glyph(ui, at, symbol, 14.0, color),
        }
        let at = pos2(rect.left() + 36.0, rect.center().y);
        text(ui, at, rect.width() - 42.0, name, 14.0, p.text);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
        if !path.to_string_lossy().starts_with("::") {
            self.zones.push(Zone {
                rect: [rect.left(), rect.top(), rect.right(), rect.bottom()],
                folder: path.clone(),
            });
        }
        if response.clicked() {
            let ctx = ui.ctx().clone();
            self.go(path, &ctx);
        }
    }

    pub fn sidebar(&mut self, ui: &mut Ui) {
        let p = palette(ui.ctx());
        ui.spacing_mut().item_spacing.y = 2.0;
        let folders: Vec<_> = self
            .places
            .iter()
            .map(|place| (place.icon, place.name.clone(), place.path.clone()))
            .collect();
        let pins = self.settings.pins.clone();
        let drives: Vec<_> = self
            .drives
            .iter()
            .map(|d| {
                (
                    d.name.clone(),
                    d.free,
                    d.total,
                    d.path.clone(),
                    d.remote.clone(),
                )
            })
            .collect();
        // Pinned to the bottom, so a short window can't push it out of sight.
        egui::Panel::bottom("settings-link")
            .show_separator_line(false)
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                self.side_item(ui, icon::SETTINGS, "Settings", SETTINGS.into());
            });
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                self.side_item(ui, icon::HOME, "Home", HOME.into());
                self.side_item(ui, icon::PC, "This PC", PC.into());
                self.side_item(ui, icon::GALLERY, "Gallery", GALLERY.into());
                ui.add_space(10.0);
                for (symbol, name, path) in folders {
                    self.side_item(ui, symbol, &name, path);
                }
                for pin in pins {
                    let name = pin.file_name().unwrap_or(pin.as_os_str()).to_string_lossy();
                    self.side_item(ui, icon::PIN, &name, pin.clone());
                }
                self.side_item(ui, icon::BIN, "Recycle Bin", BIN.into());
                ui.add_space(10.0);
                for (name, free, total, path, remote) in drives {
                    let size = vec2(ui.available_width(), 42.0);
                    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                    highlight(ui, rect, &response, path == self.dir, p);
                    let top = rect.top();
                    let at = pos2(rect.left() + 18.0, top + 15.0);
                    match self.drive_icon(ui, &path, 18.0) {
                        Some(texture) => crate::icons::paint(ui, &texture, at, 18.0, 1.0),
                        None => glyph(ui, at, icon::DRIVE, 14.0, p.muted),
                    }
                    let x = rect.left() + 36.0;
                    let width = rect.width() - 46.0;
                    let label = match (total, &remote) {
                        (0, Some(_)) => format!("{name}  (not reachable)"),
                        _ => format!("{name}  {} free", human_size(free)),
                    };
                    text(ui, pos2(x, top + 15.0), width, &label, 13.0, p.text);
                    let bar = Rect::from_min_size(pos2(x, top + 29.0), vec2(width, 4.0));
                    let used = if total == 0 {
                        0.0
                    } else {
                        1.0 - free as f32 / total as f32
                    };
                    ui.painter().rect_filled(bar, CornerRadius::same(2), p.line);
                    let fill = Rect::from_min_size(bar.min, vec2(width * used, 4.0));
                    let color = if used > 0.9 { p.bad } else { p.accent };
                    ui.painter().rect_filled(fill, CornerRadius::same(2), color);
                    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
                    self.zones.push(Zone {
                        rect: [rect.left(), top, rect.right(), rect.bottom()],
                        folder: path.clone(),
                    });
                    let response = match &remote {
                        Some(share) => response.on_hover_text(share),
                        None => response,
                    };
                    if response.clicked() {
                        let ctx = ui.ctx().clone();
                        self.go(path, &ctx);
                    }
                }
                let mapped = self.drives.iter().any(|d| d.remote.is_some());
                for (label, map) in [
                    ("Map network drive…", true),
                    ("Disconnect network drive…", false),
                ] {
                    if !map && !mapped {
                        continue;
                    }
                    let link = egui::RichText::new(label).small().color(p.muted);
                    if ui.add(egui::Button::new(link).frame(false)).clicked() {
                        self.network_dialog(map, ui.ctx());
                    }
                }
            });
    }

    /// Gives drag and drop this frame's folders, and outlines the one under a drag.
    pub fn publish_zones(&mut self, ctx: &egui::Context) {
        let scale = ctx.pixels_per_point();
        let mut hover = None;
        if let Ok(mut board) = self.board.lock() {
            board.zones = std::mem::take(&mut self.zones);
            for zone in &mut board.zones {
                zone.rect = zone.rect.map(|v| v * scale);
            }
            hover = board.hover.as_ref().map(|z| z.rect.map(|v| v / scale));
        }
        if let Some([left, top, right, bottom]) = hover {
            let p = palette(ctx);
            let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop"));
            ctx.layer_painter(layer).rect_stroke(
                Rect::from_min_max(pos2(left, top), pos2(right, bottom)),
                CornerRadius::same(6),
                (2.0, p.accent),
                egui::StrokeKind::Inside,
            );
        }
    }

    pub fn status_bar(&mut self, ui: &mut Ui) {
        let p = palette(ui.ctx());
        let mut line = match self.shown.len() {
            1 => "1 item".to_owned(),
            n => format!("{n} items"),
        };
        let chosen: Vec<&Entry> = self
            .selection
            .iter()
            .filter_map(|i| self.entries.get(i))
            .collect();
        if !chosen.is_empty() {
            match chosen.as_slice() {
                [one] => line.push_str(&format!("   ·   {}", one.name)),
                many => line.push_str(&format!("   ·   {} selected", many.len())),
            }
            if chosen.iter().all(|e| !e.is_dir) {
                let total = chosen.iter().map(|e| e.size).sum();
                line.push_str(&format!("  ({})", human_size(total)));
            }
        }
        let line = self.message.clone().unwrap_or(line);
        let color = if self.message.is_some() {
            p.bad
        } else {
            p.muted
        };
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(&self.timing).small().color(p.muted));
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let label = egui::RichText::new(line).small().color(color);
                    ui.add(egui::Label::new(label).truncate());
                });
            });
        });
    }
}
