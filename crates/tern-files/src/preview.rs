//! The pane on the right: a picture or the start of the text, then the details.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, Ui, vec2};
use tern_core::{Kind, human_size};
use tern_ui::{icon, palette};
use tern_win::previewer::can_preview;

use crate::inside::{self, Info, Line};
use crate::view::kind_icon;
use crate::{Files, Page};

/// The most of a text file that is read.
const HEAD: u64 = 24 * 1024;

/// How long a selection must rest before a document is loaded.
const REST: Duration = Duration::from_millis(250);

/// A preview drawn by Windows in its own child window.
#[derive(Clone, PartialEq)]
struct Shown {
    path: PathBuf,
    /// Position and size in pixels.
    rect: [i32; 4],
    media: bool,
}

#[derive(Default)]
pub struct Live {
    /// What this frame's pane asked for.
    wanted: Option<Shown>,
    shown: Option<Shown>,
    /// The media file the user pressed play on.
    pub(crate) playing: Option<PathBuf>,
    muted: bool,
    /// The selection and when it was made.
    resting: Option<(PathBuf, Instant)>,
}

/// Text and code are shown by Tern itself, which is quicker and themed.
pub(crate) fn is_document(path: &Path) -> bool {
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let plain = matches!(
        extension.as_str(),
        "txt" | "log" | "csv" | "json" | "toml" | "ini"
    );
    let code = tern_core::kind_of(&format!("x.{extension}"), false) == Kind::Code;
    !plain && !code && can_preview(path)
}

pub struct Text {
    /// The most of the file that is read.
    limit: u64,
    of: Option<(PathBuf, Option<SystemTime>)>,
    text: Option<Body>,
    loading: Option<Receiver<Option<Body>>>,
}

/// The start of a file, ready to draw.
pub(crate) struct Body {
    pub(crate) lines: Vec<Line>,
    /// A hex dump rather than text.
    pub(crate) binary: bool,
}

impl Default for Text {
    fn default() -> Self {
        Self::reading(HEAD)
    }
}

/// Text in UTF-16 with a byte order mark, as Notepad and PowerShell write it.
fn utf16(bytes: &[u8]) -> Option<String> {
    let big = match bytes.get(..2)? {
        [0xFF, 0xFE] => false,
        [0xFE, 0xFF] => true,
        _ => return None,
    };
    let units: Vec<u16> = bytes[2..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| {
            if big {
                u16::from_be_bytes(pair)
            } else {
                u16::from_le_bytes(pair)
            }
        })
        .collect();
    Some(String::from_utf16_lossy(&units))
}

/// The beginning of a file as coloured lines, or a hex dump if it is binary.
fn head(path: &Path, limit: u64) -> Option<Body> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(limit)
        .read_to_end(&mut bytes)
        .ok()?;
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let text = match utf16(&bytes) {
        Some(text) => text,
        None if bytes.contains(&0) => {
            bytes.truncate(1024);
            return Some(Body {
                lines: inside::hex_dump(&bytes),
                binary: true,
            });
        }
        None => String::from_utf8_lossy(&bytes).into_owned(),
    };
    let text = if extension == "json" && text.lines().count() <= 3 && text.len() > 80 {
        inside::tidy_json(&text)
    } else {
        text
    };
    Some(Body {
        lines: inside::tokenise(&text, &extension),
        binary: false,
    })
}

impl Text {
    pub fn reading(limit: u64) -> Self {
        Self {
            limit,
            of: None,
            text: None,
            loading: None,
        }
    }

    pub(crate) fn get(
        &mut self,
        path: &Path,
        modified: Option<SystemTime>,
        ctx: &egui::Context,
    ) -> Option<&Body> {
        let wanted = Some((path.to_path_buf(), modified));
        if self.of != wanted {
            let (tx, rx) = channel();
            let (path, ctx, limit) = (path.to_path_buf(), ctx.clone(), self.limit);
            std::thread::spawn(move || {
                // Fails only if the selection has already moved on.
                let _ = tx.send(head(&path, limit));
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
        self.text.as_ref()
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

    /// Where a preview would go, in the main window's pixels.
    fn pixels(ui: &Ui, area: egui::Rect) -> [i32; 4] {
        let scale = ui.ctx().pixels_per_point();
        [area.left(), area.top(), area.width(), area.height()].map(|v| (v * scale).round() as i32)
    }

    /// A video or audio file: its picture until play is pressed, then the player.
    pub(crate) fn media_preview(&mut self, ui: &mut Ui, path: &Path, entry: &tern_core::Entry) {
        let p = palette(ui.ctx());
        let width = ui.available_width();
        let video = entry.kind() == Kind::Video;
        // Room is left for the controls underneath.
        let tallest = (ui.available_height() - 70.0).max(160.0);
        let height = if video {
            (width * 9.0 / 16.0).min(tallest)
        } else {
            160.0
        };
        let (area, response) = ui.allocate_exact_size(vec2(width, height), egui::Sense::click());
        ui.painter().rect_filled(area, 8.0, egui::Color32::BLACK);
        let started = self.live.playing.as_deref() == Some(path);
        if started && video {
            self.live.wanted = Some(Shown {
                path: path.into(),
                rect: Self::pixels(ui, area),
                media: true,
            });
        } else {
            if let Some(texture) = self.picture(path, entry.modified, 512, false) {
                let full = texture.resolution_vec2();
                let scale = (area.width() / full.x).min(area.height() / full.y);
                crate::icons::paint(ui, &texture, area.center(), full.max_elem() * scale, 1.0);
            }
            if started {
                // Sound has nothing to draw, so the player is put out of sight.
                let unseen = egui::Rect::from_min_size(egui::pos2(-32.0, -32.0), vec2(16.0, 16.0));
                self.live.wanted = Some(Shown {
                    path: path.into(),
                    rect: Self::pixels(ui, unseen),
                    media: true,
                });
            }
        }
        if !started {
            ui.painter()
                .circle_filled(area.center(), 26.0, egui::Color32::from_black_alpha(170));
            ui.painter().text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                "\u{E768}",
                egui::FontId::proportional(20.0),
                egui::Color32::WHITE,
            );
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, "Play preview")
            });
            if response.clicked() {
                self.live.playing = Some(path.into());
            }
            return;
        }
        let Some(previewer) = &self.previewer else {
            return;
        };
        let now = previewer
            .status
            .lock()
            .map(|s| s.playback)
            .unwrap_or_default();
        let clock = |seconds: f32| format!("{}:{:02}", seconds as u32 / 60, seconds as u32 % 60);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let symbol = if now.playing { "\u{E769}" } else { "\u{E768}" };
            if ui.button(symbol).clicked() {
                previewer.toggle();
            }
            let sound = if self.live.muted {
                "\u{E74F}"
            } else {
                "\u{E767}"
            };
            if ui.button(sound).clicked() {
                self.live.muted = !self.live.muted;
                previewer.mute(self.live.muted);
            }
            let text = format!("{} / {}", clock(now.position), clock(now.length));
            ui.label(egui::RichText::new(text).small().color(p.muted));
        });
        let mut at = now.position / now.length.max(0.1);
        ui.spacing_mut().slider_width = width;
        let slider = egui::Slider::new(&mut at, 0.0..=1.0).show_value(false);
        if ui.add(slider).changed() {
            previewer.seek(at);
        }
    }

    /// A document Windows can render: PDF, Office, Markdown and so on.
    pub(crate) fn document_preview(&mut self, ui: &mut Ui, path: &Path, below: f32) {
        let p = palette(ui.ctx());
        let height = (ui.available_height() - below).max(220.0);
        let size = vec2(ui.available_width(), height);
        let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        ui.painter().rect_filled(area, 8.0, p.window);
        let failed = self.previewer.as_ref().is_some_and(|v| {
            v.status
                .lock()
                .is_ok_and(|s| s.failed.as_deref() == Some(path))
        });
        let message = if failed {
            "Windows couldn't preview this file"
        } else {
            "Loading preview…"
        };
        ui.painter().text(
            area.center(),
            egui::Align2::CENTER_CENTER,
            message,
            egui::FontId::proportional(13.0),
            p.muted,
        );
        let since = match &self.live.resting {
            Some((resting, since)) if resting == path => *since,
            _ => {
                let now = Instant::now();
                self.live.resting = Some((path.into(), now));
                now
            }
        };
        if failed {
            return;
        }
        if since.elapsed() >= REST {
            self.live.wanted = Some(Shown {
                path: path.into(),
                rect: Self::pixels(ui, area),
                media: false,
            });
        } else {
            ui.ctx().request_repaint_after(REST);
        }
    }

    /// Brings the child window into line with what this frame's pane asked for.
    pub fn sync_previews(&mut self, ctx: &egui::Context) {
        let mut wanted = self.live.wanted.take();
        let Some(previewer) = &self.previewer else {
            return;
        };
        // It sits above everything Tern draws, so it steps aside for menus.
        if (self.popup.is_some()
            || self.dialog.is_some()
            || self.address.open()
            || egui::Popup::is_any_open(ctx))
            && let Some(wanted) = &mut wanted
        {
            wanted.rect[2] = 0;
        }
        if wanted == self.live.shown {
            return;
        }
        match (&wanted, &self.live.shown) {
            (Some(new), Some(old)) if new.path == old.path && new.media == old.media => {
                previewer.place(new.rect);
            }
            (Some(new), _) if new.media => previewer.media(&new.path, new.rect),
            (Some(new), _) => previewer.document(&new.path, new.rect),
            (None, _) => {
                previewer.hide();
                self.live.playing = None;
            }
        }
        self.live.shown = wanted;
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
        // Reading an online-only file would download it.
        let online = entry.cloud == tern_core::Cloud::Online;
        let inside = self.page() == Page::Zip;
        let rich = self.settings.rich_preview
            && self.previewer.is_some()
            && !entry.is_dir
            && !online
            && !inside;
        if self
            .live
            .playing
            .as_ref()
            .is_some_and(|playing| *playing != path)
        {
            self.live.playing = None;
        }
        if rich && matches!(entry.kind(), Kind::Video | Kind::Music) {
            self.media_preview(ui, &path, &entry);
            self.details(ui, &path, &entry, None);
            return;
        }
        if rich && is_document(&path) {
            self.document_preview(ui, &path, 170.0);
            self.details(ui, &path, &entry, None);
            return;
        }
        let extension = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let ctx = ui.ctx().clone();
        let readable = !online && !inside;
        // A picture's size, or what a folder or zip holds.
        let info = readable
            .then(|| self.look.get(&path, entry.is_dir, entry.modified, &ctx))
            .flatten();
        let mut dimensions = None;
        let mut items = None;
        match info {
            Some(Info::Pixels(w, h)) => dimensions = Some((*w, *h)),
            Some(Info::Folder(found) | Info::Archive(found)) => items = Some(found.clone()),
            _ => {}
        }
        // An SVG is drawn if Windows can, and shown as its markup if not.
        let svg = extension == "svg";
        let sharp = (readable && svg)
            .then(|| self.picture(&path, entry.modified, 512, false))
            .flatten();
        let wants_text = readable
            && sharp.is_none()
            && !entry.is_dir
            && (svg || matches!(entry.kind(), Kind::Document | Kind::Code | Kind::Other));
        let body = wants_text
            .then(|| {
                self.text_preview
                    .get(&path, entry.modified, &ctx)
                    .filter(|b| !b.binary || entry.kind() == Kind::Other)
                    .map(|b| b.lines.clone())
            })
            .flatten();
        if let Some(lines) = body {
            egui::Frame::new()
                .fill(p.window)
                .corner_radius(8)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.set_width(width - 20.0);
                    inside::paint_lines(ui, &lines, false, 11.0, Some(280.0), p);
                });
        } else if let Some(items) = items {
            egui::Frame::new()
                .fill(p.window)
                .corner_radius(8)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.set_width(width - 20.0);
                    inside::paint_items(ui, &items, Some(280.0), p);
                });
        } else {
            let (area, _) = ui.allocate_exact_size(vec2(width, 220.0), egui::Sense::hover());
            let large = if sharp.is_some() {
                sharp
            } else {
                readable
                    .then(|| self.picture(&path, entry.modified, 512, false))
                    .flatten()
            };
            if let Some(texture) = large {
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
        self.details(ui, &path, &entry, dimensions);
    }

    fn details(
        &mut self,
        ui: &mut Ui,
        path: &Path,
        entry: &tern_core::Entry,
        dimensions: Option<(u32, u32)>,
    ) {
        let p = palette(ui.ctx());
        let muted = |text: String| egui::RichText::new(text).small().color(p.muted);
        ui.add_space(10.0);
        ui.add(
            egui::Label::new(egui::RichText::new(self.label(entry).to_owned()).size(16.0)).wrap(),
        );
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
                if let Some((w, h)) = dimensions {
                    row(ui, "Dimensions", format!("{w} × {h}"));
                }
                if let Some(time) = entry.modified {
                    row(ui, "Modified", tern_win::locale::date_time(time));
                }
                if let Some(folder) = path.parent() {
                    row(ui, "Folder", folder.display().to_string());
                }
            });
    }
}
