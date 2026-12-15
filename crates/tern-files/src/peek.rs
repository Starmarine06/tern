//! Quick look: Space on a file shows it large, over the whole window. Arrows go
//! to the next one, Enter opens it and Space or Esc closes.

use std::path::{Path, PathBuf};

use eframe::egui::{self, Key, Modifiers, Ui, Vec2, vec2};
use tern_core::{Cloud, Entry, Kind, human_size};
use tern_ui::palette;

use crate::preview::{self, is_document};
use crate::view::kind_icon;
use crate::{Files, Page};

/// The most of a text file that is read.
const TEXT: u64 = 256 * 1024;
/// The most entries of a folder that are listed.
const LISTED: usize = 500;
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
}

impl Default for Peek {
    fn default() -> Self {
        Self {
            of: PathBuf::new(),
            zoom: 1.0,
            offset: Vec2::ZERO,
            listing: Vec::new(),
            text: preview::Text::reading(TEXT),
        }
    }
}

/// What is inside a folder: folders first, then by name.
fn contents(folder: &Path) -> Vec<(String, bool, u64)> {
    let Ok(read) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut found: Vec<_> = read
        .flatten()
        .take(LISTED)
        .map(|entry| {
            let info = entry.metadata().ok();
            let folder = info.as_ref().is_some_and(std::fs::Metadata::is_dir);
            let size = info.map_or(0, |i| i.len());
            let name = entry.file_name().to_string_lossy().into_owned();
            (name, folder, size)
        })
        .collect();
    found.sort_by_key(|(name, folder, _)| (!folder, name.to_lowercase()));
    found
}

/// The size that fits `full` inside `room` without enlarging it.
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
        if matches!(entry.kind(), Kind::Document | Kind::Code | Kind::Other) {
            let text = self
                .peek
                .as_mut()
                .and_then(|peek| peek.text.get(path, entry.modified, &ctx).map(str::to_owned));
            if let Some(text) = text {
                return Self::peek_text(ui, &text, entry.size);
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
        let Some(peek) = &self.peek else {
            return;
        };
        let count = peek.listing.len();
        let items = match count {
            1 => "1 item".to_owned(),
            LISTED => format!("{count} or more items"),
            _ => format!("{count} items"),
        };
        ui.label(egui::RichText::new(items).color(p.muted));
        let height = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(ui, height, count, |ui, range| {
                for (name, folder, size) in &peek.listing[range] {
                    let kind = tern_core::kind_of(name, *folder);
                    let (symbol, color) = kind_icon(kind, p);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(symbol).color(color));
                        ui.label(name.as_str());
                        if !folder {
                            ui.label(egui::RichText::new(human_size(*size)).color(p.muted));
                        }
                    });
                }
            });
    }

    /// Text and code, numbered and not wrapped. Only the lines in view are laid out.
    fn peek_text(ui: &mut Ui, text: &str, full: u64) {
        let p = palette(ui.ctx());
        let lines: Vec<&str> = text.lines().collect();
        if full > TEXT {
            let note = format!("Showing the first {}", human_size(TEXT));
            ui.label(egui::RichText::new(note).small().color(p.muted));
        }
        let font = egui::FontId::monospace(12.0);
        let height = ui.ctx().fonts_mut(|f| f.row_height(&font));
        let digits = lines.len().max(1).ilog10() as usize + 1;
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show_rows(ui, height, lines.len(), |ui, range| {
                for n in range {
                    let line = format!("{:>digits$}  {}", n + 1, lines[n]);
                    ui.add(egui::Label::new(egui::RichText::new(line).font(font.clone())).extend());
                }
            });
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
