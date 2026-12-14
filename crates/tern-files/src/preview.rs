//! The pane on the right: a picture or the start of the text, then the details.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::SystemTime;

use eframe::egui::{self, Ui, vec2};
use tern_core::{Kind, human_size};
use tern_ui::{icon, palette};

use crate::Files;
use crate::list::file_name;
use crate::view::kind_icon;

/// The most of a text file that is read.
const HEAD: u64 = 6 * 1024;

#[derive(Default)]
pub struct Text {
    of: Option<(PathBuf, Option<SystemTime>)>,
    text: Option<String>,
    loading: Option<Receiver<Option<String>>>,
}

/// The beginning of a file, or `None` if it looks binary.
fn head(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(HEAD)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.contains(&0) {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

impl Text {
    fn get(
        &mut self,
        path: &Path,
        modified: Option<SystemTime>,
        ctx: &egui::Context,
    ) -> Option<&str> {
        let wanted = Some((path.to_path_buf(), modified));
        if self.of != wanted {
            let (tx, rx) = channel();
            let (path, ctx) = (path.to_path_buf(), ctx.clone());
            std::thread::spawn(move || {
                // Fails only if the selection has already moved on.
                let _ = tx.send(head(&path));
                ctx.request_repaint();
            });
            self.of = wanted;
            self.text = None;
            self.loading = Some(rx);
        }
        if let Some(Ok(text)) = self.loading.as_ref().map(Receiver::try_recv) {
            self.text = text;
            self.loading = None;
        }
        self.text.as_deref()
    }
}

impl Files {
    /// The thumbnail for a file, requesting it the first time. `None` while it
    /// is being made or if Windows has none.
    pub fn picture(
        &mut self,
        path: &Path,
        modified: Option<SystemTime>,
        size: u32,
        icon: bool,
    ) -> Option<egui::TextureHandle> {
        let key = (path.to_path_buf(), size, icon);
        match self.pictures.get(&key) {
            Some((made, texture)) if *made == modified => texture.clone(),
            _ => {
                self.thumbs.request(path, size, icon);
                self.pictures.insert(key, (modified, None));
                None
            }
        }
    }

    pub fn receive_pictures(&mut self, ctx: &egui::Context) {
        let finished: Vec<_> = self.thumbs.finished().collect();
        for (key, image) in finished {
            let Some(slot) = self.pictures.get_mut(&key) else {
                continue;
            };
            if image.is_none() {
                // Try another file of this type next time.
                self.icon_samples.retain(|_, sample| *sample != key.0);
            }
            slot.1 = image.map(|image| {
                let pixels = egui::ColorImage::from_rgba_premultiplied(
                    [image.width, image.height],
                    &image.rgba,
                );
                ctx.load_texture("thumbnail", pixels, egui::TextureOptions::LINEAR)
            });
        }
        // Textures are cheap to make again, so simply start over when there are many.
        if self.pictures.len() > 1500 {
            self.pictures.clear();
        }
    }

    pub fn preview_pane(&mut self, ui: &mut Ui) {
        let p = palette(ui.ctx());
        let lead = self
            .selection
            .lead()
            .filter(|&i| self.selection.contains(i));
        let muted = |text: String| egui::RichText::new(text).small().color(p.muted);
        if self.selection.len() > 1 {
            let size: u64 = self
                .selection
                .iter()
                .filter_map(|i| self.entries.get(i))
                .map(|e| e.size)
                .sum();
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(icon::SELECT_ALL)
                        .size(44.0)
                        .color(p.accent),
                );
                ui.heading(format!("{} items selected", self.selection.len()));
                ui.label(muted(format!("{} in files", human_size(size))));
            });
            return;
        }
        let Some(entry) = lead.and_then(|i| self.entries.get(i)).cloned() else {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new(icon::INFO).size(36.0).color(p.line));
                ui.label(muted("Select a file to preview it".into()));
            });
            return;
        };
        let path = self.dir.join(&entry.name);
        let width = ui.available_width();
        let text = matches!(entry.kind(), Kind::Document | Kind::Code | Kind::Other)
            .then(|| {
                let ctx = ui.ctx().clone();
                self.text_preview
                    .get(&path, entry.modified, &ctx)
                    .map(str::to_owned)
            })
            .flatten();
        if let Some(text) = text {
            egui::Frame::new()
                .fill(p.window)
                .corner_radius(8)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.set_width(width - 20.0);
                    egui::ScrollArea::vertical()
                        .max_height(260.0)
                        .show(ui, |ui| {
                            let code = egui::RichText::new(text).monospace().size(11.0);
                            ui.add(egui::Label::new(code).wrap());
                        });
                });
        } else {
            let (area, _) = ui.allocate_exact_size(vec2(width, 220.0), egui::Sense::hover());
            if let Some(texture) = self.picture(&path, entry.modified, 512, false) {
                let full = texture.resolution_vec2();
                let scale = (area.width() / full.x).min(area.height() / full.y).min(1.0);
                let target = egui::Rect::from_center_size(area.center(), full * scale);
                egui::Image::new(&texture)
                    .corner_radius(6)
                    .paint_at(ui, target);
            } else {
                let (symbol, color) = kind_icon(entry.kind(), p);
                ui.painter().text(
                    area.center(),
                    egui::Align2::CENTER_CENTER,
                    symbol,
                    egui::FontId::proportional(64.0),
                    color,
                );
            }
        }
        ui.add_space(10.0);
        ui.add(egui::Label::new(egui::RichText::new(file_name(&entry.name)).size(16.0)).wrap());
        ui.label(muted(entry.type_label()));
        ui.add_space(8.0);
        egui::Grid::new("details")
            .num_columns(2)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                let row = |ui: &mut Ui, name: &str, value: String| {
                    ui.label(muted(name.into()));
                    ui.add(egui::Label::new(egui::RichText::new(value).small()).truncate());
                    ui.end_row();
                };
                if !entry.is_dir {
                    row(ui, "Size", human_size(entry.size));
                }
                if let Some(time) = entry.modified {
                    let local: chrono::DateTime<chrono::Local> = time.into();
                    row(ui, "Modified", local.format("%d %b %Y, %H:%M").to_string());
                }
                if let Some(folder) = path.parent() {
                    row(ui, "Folder", folder.display().to_string());
                }
                // The thumbnail's own size is not the picture's, so no dimensions here.
            });
    }
}
