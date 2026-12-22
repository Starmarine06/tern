//! Quick look: Space on a file shows it large, over the whole window. Arrows go
//! to the next one, Enter opens it and Space or Esc closes.

use std::path::{Path, PathBuf};

use eframe::egui::{self, Key, Modifiers, Ui, Vec2, vec2};
use tern_core::{Cloud, Entry, Kind, human_size};
use tern_ui::palette;

use crate::inside::{self, Info, contents};
use crate::preview::{self, is_document};
use crate::view::kind_icon;
use crate::{Files, Page};

/// The most of a text file that is read.
const TEXT: u64 = 256 * 1024;
/// The longest side asked of Windows for a picture.
const SHARP: u32 = 2048;

pub struct Peek {
    /// What is on screen, so that a change can be noticed.
    of: PathBuf,
    zoom: f32,
    offset: Vec2,
    /// A folder's contents: name, whether a folder, size.
    listing: Vec<(String, bool, u64)>,
    text: preview::Text,
    look: inside::Look,
}

impl Default for Peek {
    fn default() -> Self {
        Self {
            of: PathBuf::new(),
            zoom: 1.0,
            offset: Vec2::ZERO,
            listing: Vec::new(),
            text: preview::Text::reading(TEXT),
            look: Default::default(),
        }
    }
}

fn fitted(full: Vec2, room: Vec2) -> Vec2 {
    let scale = (room.x / full.x.max(1.0))
        .min(room.y / full.y.max(1.0))
        .min(1.0);
    full * scale
}

impl Files {
    fn peekable(&self) -> bool {
        matches!(
            self.page(),
            Page::Folder | Page::Home | Page::Gallery | Page::Search
        )
    }

    /// The selected entry, when exactly it can be looked at.
    fn peeked(&self) -> Option<usize> {
        self.selection
            .lead()
            .filter(|&i| self.selection.contains(i) && i < self.entries.len())
    }

    pub fn toggle_peek(&mut self) {
        if self.peek.is_some() {
            self.close_peek();
        } else if self.peekable() && self.peeked().is_some() {
            self.peek = Some(Peek::default());
        }
    }

    pub fn close_peek(&mut self) {
        self.peek = None;
        self.live.playing = None;
        self.pictures.retain(|(_, size, _), _| *size != SHARP);
        self.scroll_to_selected = true;
    }

    /// The keys while the quick look is open; nothing else reaches the list.
    pub fn peek_keys(&mut self, ctx: &egui::Context) {
        let pressed = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if pressed(Modifiers::NONE, Key::Escape)
            || pressed(Modifiers::COMMAND, Key::Space)
            || pressed(Modifiers::NONE, Key::Space)
        {
            self.close_peek();
            return;
        }
        for (key, step) in [
            (Key::ArrowRight, 1),
            (Key::ArrowDown, 1),
            (Key::ArrowLeft, -1),
            (Key::ArrowUp, -1),
        ] {
            if pressed(Modifiers::NONE, key) {
                self.selection.step(&self.shown, step, false);
            }
        }
        if pressed(Modifiers::NONE, Key::Enter)
            && let Some(index) = self.peeked()
        {
            self.close_peek();
            self.open(index, ctx);
        }
        if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            self.copy(false);
        }
        if pressed(Modifiers::NONE, Key::Delete) {
            self.delete(false, ctx);
        }
    }

    pub fn peek_page(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let p = palette(&ctx);
        let Some((index, mut peek)) = self.peeked().and_then(|i| Some((i, self.peek.take()?)))
        else {
            // The file went away, or the folder changed under us.
            self.close_peek();
            return;
        };
        let entry = self.entries[index].clone();
        let path = self.dir.join(&entry.name);
        if peek.of != path {
            // Large pictures are too big to keep every one of.
            self.pictures.retain(|(_, size, _), _| *size != SHARP);
            peek.of = path.clone();
            peek.zoom = 1.0;
            peek.offset = Vec2::ZERO;
            peek.listing = if entry.is_dir {
                contents(&path)
            } else {
                Vec::new()
            };
            // Video and sound start by themselves.
            self.live.playing =
                matches!(entry.kind(), Kind::Video | Kind::Music).then(|| path.clone());
        }
        self.peek = Some(peek);
        let at = self.shown.iter().position(|&i| i == index);
        let mut facts = vec![entry.type_label()];
        if !entry.is_dir {
            facts.push(human_size(entry.size));
        }
        if let Some(time) = entry.modified {
            facts.push(tern_win::locale::date_time(time));
        }
        if let Some(at) = at {
            facts.push(format!("{} of {}", at + 1, self.shown.len()));
        }
        let name = self.label(&entry).to_owned();
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    self.close_peek();
                }
                if ui.button("Open").clicked() {
                    self.close_peek();
                    self.open(index, &ctx);
                }
                if ui.button("Next ›").clicked() {
                    self.selection.step(&self.shown, 1, false);
                }
                if ui.button("‹ Previous").clicked() {
                    self.selection.step(&self.shown, -1, false);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.vertical(|ui| {
                        ui.add(egui::Label::new(egui::RichText::new(name).size(17.0)).truncate());
                        let facts = facts.join("   ·   ");
                        ui.add(
                            egui::Label::new(egui::RichText::new(facts).small().color(p.muted))
                                .truncate(),
                        );
                    });
                });
            });
        });
        ui.add_space(8.0);
        if self.peek.is_none() {
            return;
        }
        self.peek_body(ui, &path, &entry);
    }

    fn peek_body(&mut self, ui: &mut Ui, path: &Path, entry: &Entry) {
        let ctx = ui.ctx().clone();
        let p = palette(&ctx);
        // Reading an online-only file would download it.
        if entry.cloud == Cloud::Online {
            ui.vertical_centered(|ui| {
                ui.add_space(60.0);
                ui.label("This file is online only. Open it to download it.");
            });
            return;
        }
        if entry.is_dir {
            return self.peek_folder(ui);
        }
        let rich = self.settings.rich_preview && self.previewer.is_some();
        if rich && matches!(entry.kind(), Kind::Video | Kind::Music) {
            return self.media_preview(ui, path, entry);
        }
        if rich && is_document(path) {
            return self.document_preview(ui, path, 0.0);
        }
        // The inside of a zip.
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
            && let Some(peek) = self.peek.as_mut()
            && let Some(Info::Archive(found)) = peek.look.get(path, false, entry.modified, &ctx)
        {
            let found = found.clone();
            return inside::paint_items(ui, &found, None, p);
        }
        // An SVG is drawn if Windows can, and shown as its markup if not.
        let svg = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
        let drawn = svg && self.picture(path, entry.modified, SHARP, false).is_some();
        if !drawn && (svg || matches!(entry.kind(), Kind::Document | Kind::Code | Kind::Other)) {
            let body = self.peek.as_mut().and_then(|peek| {
                peek.text
                    .get(path, entry.modified, &ctx)
                    .filter(|b| !b.binary || entry.kind() == Kind::Other)
                    .map(|b| (b.lines.clone(), b.binary))
            });
            if let Some((lines, binary)) = body {
                let note = if binary {
                    Some("Binary file. Showing the first 1 KB".to_owned())
                } else {
                    (entry.size > TEXT).then(|| format!("Showing the first {}", human_size(TEXT)))
                };
                if let Some(note) = note {
                    ui.label(egui::RichText::new(note).small().color(p.muted));
                }
                return inside::paint_lines(ui, &lines, !binary, 12.0, None, p);
            }
        }
        let (area, response) = ui.allocate_exact_size(
            ui.available_size().max(vec2(100.0, 100.0)),
            egui::Sense::click_and_drag(),
        );
        ui.painter().rect_filled(area, 8.0, p.surface);
        let Some(texture) = self.picture(path, entry.modified, SHARP, false) else {
            let (symbol, color) = kind_icon(entry.kind(), p);
            ui.painter().text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                symbol,
                egui::FontId::proportional(96.0),
                color,
            );
            return;
        };
        let Some(peek) = self.peek.as_mut() else {
            return;
        };
        if response.hovered() {
            let wheel = ui.input(|i| i.smooth_scroll_delta().y);
            peek.zoom = (peek.zoom * (wheel / 300.0).exp()).clamp(0.2, 12.0);
        }
        peek.offset += response.drag_delta();
        if response.double_clicked() {
            (peek.zoom, peek.offset) = (1.0, Vec2::ZERO);
        }
        let size = fitted(texture.resolution_vec2(), area.size()) * peek.zoom;
        let target = egui::Rect::from_center_size(area.center() + peek.offset, size);
        let painter = ui.painter_at(area);
        painter.image(
            texture.id(),
            target,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    }

    fn peek_folder(&mut self, ui: &mut Ui) {
        let p = palette(ui.ctx());
        if let Some(peek) = &self.peek {
            inside::paint_items(ui, &peek.listing, None, p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_shrink_to_fit_but_never_grow() {
        let room = vec2(400.0, 300.0);
        assert_eq!(fitted(vec2(800.0, 400.0), room), vec2(400.0, 200.0));
        assert_eq!(fitted(vec2(20.0, 10.0), room), vec2(20.0, 10.0));
    }

    #[test]
    fn a_folder_lists_folders_first() {
        let root = std::env::temp_dir().join(format!("tern-peek-{}", std::process::id()));
        std::fs::create_dir_all(root.join("zed")).unwrap();
        std::fs::write(root.join("Apple.txt"), "12").unwrap();
        let found = contents(&root);
        assert_eq!(found[0].0, "zed");
        assert_eq!(found[1], ("Apple.txt".to_owned(), false, 2));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
