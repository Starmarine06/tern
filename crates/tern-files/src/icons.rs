//! The icons Explorer shows, asked for only when something is on screen.

use std::path::Path;
use std::time::SystemTime;

use eframe::egui::{self, Color32, Pos2, Rect, Ui};
use tern_core::{Kind, kind_of};

use crate::Files;

/// File types whose icon is their own rather than their type's.
const OWN: [&str; 6] = ["exe", "lnk", "ico", "url", "cur", "msc"];

/// Draws an icon or thumbnail centred on `at`, within a square of `side`.
pub fn paint(ui: &Ui, texture: &egui::TextureHandle, at: Pos2, side: f32, fade: f32) {
    let full = texture.resolution_vec2();
    let scale = side / full.x.max(full.y).max(1.0);
    egui::Image::new(texture)
        .tint(Color32::WHITE.gamma_multiply(fade))
        .paint_at(ui, Rect::from_center_size(at, full * scale));
}

impl Files {
    /// The icon for a path, `side` points across. `None` until Windows has
    /// supplied it, so the caller draws a stand-in.
    pub fn file_icon(
        &mut self,
        ui: &Ui,
        path: &Path,
        is_dir: bool,
        modified: Option<SystemTime>,
        side: f32,
    ) -> Option<egui::TextureHandle> {
        let pixels = (side * ui.ctx().pixels_per_point()).round() as u32;
        let name = path.file_name()?.to_string_lossy().to_lowercase();
        let extension = match path.extension() {
            Some(e) => e.to_string_lossy().to_lowercase(),
            None => String::new(),
        };
        if matches!(kind_of(&name, is_dir), Kind::Picture | Kind::Video) {
            return self.picture(path, modified, pixels, false);
        }
        if is_dir || OWN.contains(&extension.as_str()) {
            return self.picture(path, modified, pixels, true);
        }
        // Every other file of a type looks the same, so one request serves all.
        let sample = self
            .icon_samples
            .entry(extension)
            .or_insert_with(|| path.to_path_buf())
            .clone();
        self.picture(&sample, None, pixels, true)
    }

    /// Drive roots have no file name, so they need their own route.
    pub fn drive_icon(&mut self, ui: &Ui, root: &Path, side: f32) -> Option<egui::TextureHandle> {
        let pixels = (side * ui.ctx().pixels_per_point()).round() as u32;
        self.picture(root, None, pixels, true)
    }
}
