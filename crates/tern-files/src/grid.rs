//! Icon, list and tile views. Gallery is the same grid at its own size.

use eframe::egui::{self, Align2, Rect, Role, Sense, Ui, Vec2, WidgetInfo, pos2, vec2};
use tern_core::{Cloud, Kind, human_size};
use tern_ui::{icon, palette};
use tern_win::dnd::Zone;

use crate::list::rename_box;
use crate::view::{font, glyph, highlight, kind_icon, text};
use crate::{Files, Page};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Caption {
    /// Under the picture, as in the icon views.
    Below,
    /// Beside it, as in the list view.
    Beside,
    /// Beside it with the type and size, as in tiles.
    Tile,
    None,
}

#[derive(Clone, Copy)]
pub struct Shape {
    cell: Vec2,
    side: f32,
    caption: Caption,
}

/// The views on offer. Details is the list and is drawn elsewhere.
pub const VIEWS: [&str; 7] = [
    "Details",
    "List",
    "Tiles",
    "Small icons",
    "Medium icons",
    "Large icons",
    "Extra large icons",
];

const fn shape(width: f32, height: f32, side: f32, caption: Caption) -> Shape {
    Shape {
        cell: Vec2::new(width, height),
        side,
        caption,
    }
}

pub const GALLERY: Shape = shape(168.0, 168.0, 148.0, Caption::None);

pub fn view_shape(view: usize) -> Shape {
    match view {
        1 => shape(240.0, 28.0, 20.0, Caption::Beside),
        2 => shape(260.0, 60.0, 44.0, Caption::Tile),
        3 => shape(84.0, 68.0, 32.0, Caption::Below),
        4 => shape(116.0, 108.0, 64.0, Caption::Below),
        5 => shape(160.0, 156.0, 112.0, Caption::Below),
        _ => shape(280.0, 276.0, 232.0, Caption::Below),
    }
}

impl Files {
    pub fn grid(&mut self, ui: &mut Ui, shape: Shape) {
        let p = palette(ui.ctx());
        if self.shown.is_empty() {
            self.empty_note(ui);
            return;
        }
        let Shape {
            cell,
            side,
            caption,
        } = shape;
        let across = ((ui.available_width() / cell.x) as usize).max(1);
        // Arrow up and down move by a whole row.
        self.columns_across = across;
        let rows = self.shown.len().div_ceil(across);
        let jump = std::mem::take(&mut self.scroll_to_selected)
            .then(|| {
                let lead = self.selection.lead()?;
                self.shown.iter().position(|&i| i == lead)
            })
            .flatten();
        let zipped = self.page() == Page::Zip;
        let (mut opened, mut rename_done) = (None, None);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        Self::scroll_area()
            .id_salt((self.tab_id(), &self.dir, cell.x as u32))
            .show_rows(ui, cell.y, rows, |ui, range| {
                let left = ui.max_rect().left();
                let top = ui.max_rect().top() - range.start as f32 * cell.y;
                let place = move |n: usize| {
                    let at = pos2((n % across) as f32 * cell.x, (n / across) as f32 * cell.y);
                    Rect::from_min_size(at, cell)
                };
                if let Some(n) = jump {
                    ui.scroll_to_rect(place(n).translate(vec2(left, top)), None);
                }
                for row in range {
                    ui.horizontal(|ui| {
                        for n in row * across..((row + 1) * across).min(self.shown.len()) {
                            let index = self.shown[n];
                            let entry = self.entries[index].clone();
                            let path = self.dir.join(&entry.name);
                            let name = self.label(&entry).to_owned();
                            let (rect, response) =
                                ui.allocate_exact_size(cell, Sense::click_and_drag());
                            let selected = self.selection.contains(index);
                            highlight(ui, rect.shrink(2.0), &response, selected, p);
                            let fade = if entry.hidden || self.cut.contains(&path) {
                                0.55
                            } else {
                                1.0
                            };
                            let frame = match caption {
                                Caption::Below => Rect::from_center_size(
                                    pos2(rect.center().x, rect.top() + 8.0 + side / 2.0),
                                    Vec2::splat(side),
                                ),
                                Caption::None => rect.shrink(10.0),
                                _ => Rect::from_center_size(
                                    pos2(rect.left() + 10.0 + side / 2.0, rect.center().y),
                                    Vec2::splat(side),
                                ),
                            };
                            // Thumbnails of online-only files would download them.
                            let texture = if zipped {
                                None
                            } else if entry.cloud == Cloud::Online {
                                self.picture(&path, None, side as u32, true)
                            } else {
                                self.file_icon(ui, &path, entry.is_dir, entry.modified, side)
                            };
                            match texture {
                                Some(texture) => crate::icons::paint(
                                    ui,
                                    &texture,
                                    frame.center(),
                                    frame.width().min(frame.height()),
                                    fade,
                                ),
                                None => {
                                    let (symbol, color) = kind_icon(entry.kind(), p);
                                    let size = side.min(cell.y - 8.0) * 0.7;
                                    glyph(ui, frame.center(), symbol, size, color);
                                }
                            }
                            if caption == Caption::None && entry.kind() == Kind::Video {
                                glyph(ui, frame.center(), icon::VIDEO, 26.0, egui::Color32::WHITE);
                            }
                            let color = p.text.gamma_multiply(fade);
                            let beside = rect.left() + side + 18.0;
                            let room = rect.right() - beside - 6.0;
                            let label_area = match caption {
                                Caption::Below => {
                                    let area = Rect::from_min_max(
                                        pos2(rect.left() + 4.0, frame.bottom() + 2.0),
                                        pos2(rect.right() - 4.0, rect.bottom() - 2.0),
                                    );
                                    let mut job = egui::text::LayoutJob::simple(
                                        name.clone(),
                                        font(12.5),
                                        color,
                                        area.width(),
                                    );
                                    job.wrap.max_rows = 2;
                                    job.wrap.break_anywhere = true;
                                    job.halign = egui::Align::Center;
                                    let galley = ui.painter().layout_job(job);
                                    ui.painter().galley(
                                        pos2(area.center().x, area.top()),
                                        galley,
                                        color,
                                    );
                                    Some(area)
                                }
                                Caption::Beside => {
                                    let at = pos2(beside, rect.center().y);
                                    text(ui, at, room, &name, 13.5, color);
                                    Some(Rect::from_min_size(
                                        pos2(beside, rect.top()),
                                        vec2(room, cell.y),
                                    ))
                                }
                                Caption::Tile => {
                                    let y = rect.center().y;
                                    text(ui, pos2(beside, y - 9.0), room, &name, 13.5, color);
                                    let detail = if entry.is_dir {
                                        entry.type_label()
                                    } else {
                                        let size = human_size(entry.size);
                                        format!("{} · {size}", entry.type_label())
                                    };
                                    text(ui, pos2(beside, y + 9.0), room, &detail, 12.0, p.muted);
                                    Some(Rect::from_min_size(
                                        pos2(beside, y - 20.0),
                                        vec2(room, 22.0),
                                    ))
                                }
                                Caption::None => None,
                            };
                            if entry.cloud == Cloud::Online {
                                let at = rect.right_top() + vec2(-14.0, 12.0);
                                ui.painter().text(
                                    at,
                                    Align2::CENTER_CENTER,
                                    icon::CLOUD,
                                    font(12.0),
                                    p.muted,
                                );
                            }
                            response.widget_info(|| {
                                WidgetInfo::selected(Role::Button, true, selected, &name)
                            });
                            if entry.is_dir && self.folder().is_some() {
                                self.zones.push(Zone {
                                    rect: [rect.left(), rect.top(), rect.right(), rect.bottom()],
                                    folder: path,
                                });
                            }
                            let response = response.on_hover_text(&name);
                            let renaming = self.renaming.as_mut().filter(|r| r.index == index);
                            if let (Some(renaming), Some(area)) = (renaming, label_area) {
                                let line = Rect::from_min_size(area.min, vec2(area.width(), 24.0));
                                rename_done = rename_box(ui, line, renaming, entry.is_dir);
                            }
                            if self.item_input(ui, &response, index, true) {
                                opened = Some(index);
                            }
                        }
                    });
                }
                self.update_band(ui, pos2(left, top), place);
            });
        let ctx = ui.ctx().clone();
        match rename_done {
            Some(true) => self.finish_rename(&ctx),
            Some(false) => self.renaming = None,
            None => {}
        }
        if let Some(index) = opened {
            self.open(index, &ctx);
        }
    }
}
