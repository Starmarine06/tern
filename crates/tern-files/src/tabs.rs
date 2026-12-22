//! Tabs. The tab on screen lives in `Files`; the others are parked here.

use std::path::PathBuf;

use eframe::egui::{self, CornerRadius, Rect, Role, Sense, Ui, WidgetInfo, pos2, vec2};
use tern_core::SortBy;
use tern_ui::{icon, palette};
use tern_win::dnd::Zone;

use crate::view::{glyph, highlight, icon_button, text};
use crate::{BIN, Files, GALLERY, HOME, NETWORK, PC, SETTINGS};

/// Width of the minimise, maximise and close buttons.
const BUTTON: f32 = 46.0;

#[derive(Clone)]
pub struct Tab {
    /// Stays the same when tabs are moved, so each keeps its scroll position.
    pub id: u64,
    pub dir: PathBuf,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    query: String,
    everywhere: bool,
    selected: Vec<String>,
    sort_by: SortBy,
    ascending: bool,
}

impl Tab {
    pub fn new(id: u64, dir: PathBuf) -> Self {
        Self {
            id,
            dir,
            back: Vec::new(),
            forward: Vec::new(),
            query: String::new(),
            everywhere: false,
            selected: Vec::new(),
            sort_by: SortBy::Name,
            ascending: true,
        }
    }
}

/// Whether a dragged tab has left the row far enough to become a window.
pub fn torn(pointer: egui::Pos2, tab: Rect, window: Rect) -> bool {
    pointer.y > tab.bottom() + 40.0 || !window.contains(pointer)
}

fn title(dir: &std::path::Path, query: &str) -> String {
    if !query.trim().is_empty() {
        return format!("Search: {query}");
    }
    match dir.to_str() {
        Some(HOME) => "Home".into(),
        Some(GALLERY) => "Gallery".into(),
        Some(SETTINGS) => "Settings".into(),
        Some(PC) => "This PC".into(),
        Some(BIN) => "Recycle Bin".into(),
        Some(NETWORK) => "Network".into(),
        Some(d) if d.starts_with("shell|") => d.split('|').nth(1).unwrap_or("Device").into(),
        _ => dir.file_name().map_or_else(
            || dir.display().to_string().trim_end_matches('\\').to_owned(),
            |n| n.to_string_lossy().into_owned(),
        ),
    }
}

impl Files {
    pub fn tab_id(&self) -> u64 {
        self.tabs[self.active].id
    }

    /// Writes what is on screen back into its tab.
    fn park(&mut self) {
        let selected = self
            .selection
            .iter()
            .filter_map(|i| self.entries.get(i).map(|e| e.name.clone()))
            .collect();
        let tab = &mut self.tabs[self.active];
        tab.dir = self.dir.clone();
        tab.back = self.back.clone();
        tab.forward = self.forward.clone();
        tab.query = self.query.clone();
        tab.everywhere = self.searcher.everywhere;
        tab.selected = selected;
        tab.sort_by = self.sort_by;
        tab.ascending = self.ascending;
    }

    /// Puts the active tab on screen.
    fn unpark(&mut self, ctx: &egui::Context) {
        let tab = self.tabs[self.active].clone();
        self.sort_by = tab.sort_by;
        self.ascending = tab.ascending;
        self.searcher.everywhere = tab.everywhere;
        self.load(tab.dir, ctx);
        self.back = tab.back;
        self.forward = tab.forward;
        if !tab.query.is_empty() {
            self.query = tab.query;
            self.query_changed(ctx);
        }
        self.select_after = tab.selected;
    }

    pub fn switch_tab(&mut self, to: usize, ctx: &egui::Context) {
        if to != self.active && to < self.tabs.len() {
            self.park();
            self.active = to;
            self.unpark(ctx);
        }
    }

    /// Opens a tab to the right of this one, showing it if `focus`.
    pub fn new_tab(&mut self, dir: PathBuf, focus: bool, ctx: &egui::Context) {
        let tab = Tab::new(self.next_tab, dir);
        self.next_tab += 1;
        let at = self.active + 1;
        self.tabs.insert(at, tab);
        if focus {
            self.switch_tab(at, ctx);
        }
    }

    /// Closing the last tab closes the window.
    pub fn close_tab(&mut self, at: usize, ctx: &egui::Context) {
        if self.tabs.len() == 1 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if at >= self.tabs.len() {
            return;
        }
        if at == self.active {
            self.park();
        }
        self.closed.push(self.tabs[at].clone());
        if at == self.active {
            self.tabs.remove(at);
            self.active = at.min(self.tabs.len() - 1);
            self.unpark(ctx);
        } else {
            self.tabs.remove(at);
            if at < self.active {
                self.active -= 1;
            }
        }
    }

    /// Brings back the tab closed last, with its history.
    pub fn reopen_tab(&mut self, ctx: &egui::Context) {
        if let Some(tab) = self.closed.pop() {
            let at = self.active + 1;
            self.tabs.insert(at, tab);
            self.switch_tab(at, ctx);
        }
    }

    /// `step` of 1 or -1, wrapping round.
    pub fn cycle_tab(&mut self, step: isize, ctx: &egui::Context) {
        let count = self.tabs.len() as isize;
        let next = (self.active as isize + step).rem_euclid(count);
        self.switch_tab(next as usize, ctx);
    }

    /// Minimise, maximise and close, and tells Windows which parts of the row
    /// behave like a title bar.
    fn window_buttons(&mut self, ui: &mut Ui, top: f32) {
        let p = palette(ui.ctx());
        let ctx = ui.ctx().clone();
        let scale = ctx.pixels_per_point();
        let maximised = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let row = ui.min_rect();
        let start = ui.cursor().left();
        let left = ctx.content_rect().right() - 3.0 * BUTTON;
        let over_maximize = self.chrome.lock().is_ok_and(|a| a.over_maximize);
        let mut maximize = [0.0; 4];
        for (n, label) in ["Minimize window", "Maximize window", "Close window"]
            .into_iter()
            .enumerate()
        {
            let rect = Rect::from_min_size(pos2(left + n as f32 * BUTTON, top), vec2(BUTTON, 40.0));
            let response = ui.interact(rect, ui.scope_id().with(label), Sense::click());
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
            let hot = response.hovered() || (n == 1 && over_maximize);
            let pill = Rect::from_center_size(rect.center(), vec2(36.0, 30.0));
            let close = n == 2;
            if hot {
                let fill = if close {
                    egui::Color32::from_rgb(0xE5, 0x48, 0x4D)
                } else {
                    p.field
                };
                ui.painter().rect_filled(pill, CornerRadius::same(9), fill);
            }
            let color = match (hot, close) {
                (true, true) => egui::Color32::WHITE,
                (true, false) => p.text,
                _ => p.muted,
            };
            let symbol = match n {
                0 => "\u{E921}",
                1 if maximised => "\u{E923}",
                1 => "\u{E922}",
                _ => "\u{E8BB}",
            };
            glyph(ui, rect.center(), symbol, 10.0, color);
            if n == 1 {
                maximize = [rect.left(), rect.top(), rect.right(), rect.bottom()];
            }
            if response.clicked() {
                use egui::ViewportCommand;
                ctx.send_viewport_cmd(match n {
                    0 => ViewportCommand::Minimized(true),
                    1 => ViewportCommand::Maximized(!maximised),
                    _ => ViewportCommand::Close,
                });
            }
        }
        if let Ok(mut areas) = self.chrome.lock() {
            let pixels = |r: [f32; 4]| r.map(|v| v * scale);
            areas.maximize = pixels(maximize);
            areas.caption = vec![
                // The gap after the tabs, and the sliver above them.
                pixels([start + 4.0, top, left, row.bottom().max(top + 38.0)]),
                pixels([0.0, top, left, top + 5.0]),
            ];
        }
    }

    /// Where tab `n` is drawn. It slides to its slot when tabs move, open or
    /// close, and while it is being dragged it sticks to the pointer.
    fn glide(
        &self,
        ui: &Ui,
        response: &egui::Response,
        slot: Rect,
        n: usize,
        follow: bool,
    ) -> Rect {
        let ctx = ui.ctx();
        let id = ui.scope_id().with(("tab-glide", self.tabs[n].id));
        let pointer = ctx.input(|i| i.pointer.interact_pos());
        if response.drag_started() {
            let grab = pointer.map_or(slot.width() / 2.0, |at| at.x - slot.left());
            ctx.data_mut(|d| d.insert_temp(id.with("grab"), grab));
        }
        let grab = ctx
            .data(|d| d.get_temp::<f32>(id.with("grab")))
            .unwrap_or(slot.width() / 2.0);
        let following = response.dragged() && follow;
        let target = match pointer {
            Some(at) if following => (at.x - grab).max(ui.max_rect().left()),
            _ => slot.left(),
        };
        let time = if following { 0.0 } else { 0.14 };
        let left = ctx.animate_value_with_time(id.with("x"), target, time);
        let width = ctx.animate_value_with_time(id.with("w"), slot.width(), 0.14);
        Rect::from_min_size(pos2(left, slot.top()), vec2(width, slot.height()))
    }

    pub fn tab_strip(&mut self, ui: &mut Ui) {
        let p = palette(ui.ctx());
        let ctx = ui.ctx().clone();
        let (mut switch, mut close, mut swap, mut tear) = (None, None, None, None);
        let top = ui.cursor().top();
        ui.add_space(6.0);
        let count = self.tabs.len();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            // Leaves space for "+", a place to grab the window, and its buttons.
            let room = ui.available_width() - 40.0 - 90.0 - 3.0 * BUTTON;
            let width = (room / count as f32 - 3.0).clamp(44.0, 210.0);
            for n in 0..count {
                let active = n == self.active;
                let (dir, query) = if active {
                    (self.dir.clone(), self.query.clone())
                } else {
                    (self.tabs[n].dir.clone(), self.tabs[n].query.clone())
                };
                let name = title(&dir, &query);
                let (slot, response) =
                    ui.allocate_exact_size(vec2(width, 32.0), Sense::click_and_drag());
                // Pulled away from the row, a tab becomes its own window.
                let pointer = ui.input(|i| i.pointer.latest_pos());
                let away = pointer.is_some_and(|at| torn(at, slot, ui.ctx().content_rect()));
                // A tab being dragged follows the pointer; every other move glides.
                let rect = self.glide(ui, &response, slot, n, count > 1 && !away);
                if active {
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(8), p.field);
                } else {
                    highlight(ui, rect, &response, false, p);
                }
                let text_dir = dir.to_string_lossy();
                let folder = !text_dir.starts_with("::") && !text_dir.starts_with("shell|");
                let at = pos2(rect.left() + 16.0, rect.center().y);
                let symbol = match dir.to_str() {
                    Some(HOME) => icon::HOME,
                    Some(GALLERY) => icon::GALLERY,
                    Some(SETTINGS) => icon::SETTINGS,
                    Some(PC) => icon::PC,
                    Some(BIN) => icon::BIN,
                    Some(NETWORK) => icon::NETWORK,
                    _ => icon::FOLDER,
                };
                let real = folder.then(|| self.file_icon(ui, &dir, true, None, 16.0));
                match real.flatten() {
                    Some(texture) => crate::icons::paint(ui, &texture, at, 16.0, 1.0),
                    None => glyph(ui, at, symbol, 13.0, p.muted),
                }
                let color = if active { p.text } else { p.muted };
                let left = pos2(rect.left() + 30.0, rect.center().y);
                text(ui, left, rect.width() - 56.0, &name, 13.0, color);

                response.widget_info(|| {
                    WidgetInfo::selected(Role::Button, true, active, format!("Tab {name}"))
                });
                let cross = Rect::from_center_size(
                    pos2(rect.right() - 14.0, rect.center().y),
                    vec2(20.0, 20.0),
                );
                // Drawn after the tab so that it gets the click.
                let button = ui.interact(cross, ui.scope_id().with(("close", n)), Sense::click());
                highlight(ui, cross, &button, false, p);
                glyph(ui, cross.center(), "\u{E8BB}", 8.0, p.muted);
                button.widget_info(|| {
                    WidgetInfo::labeled(Role::Button, true, format!("Close tab {name}"))
                });
                if button.clicked() || response.middle_clicked() {
                    close = Some(n);
                } else if response.clicked() {
                    switch = Some(n);
                }
                if response.drag_started() && count == 1 {
                    // The only tab drags the whole window.
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if response.dragged() && count > 1 && away {
                    let size = ui.ctx().content_rect().size() * ui.ctx().pixels_per_point();
                    tern_win::ghost::follow(&name, size.x as i32, size.y as i32);
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    ui.ctx().request_repaint();
                } else if response.dragged() {
                    tern_win::ghost::hide();
                }
                if response.drag_stopped() {
                    tern_win::ghost::hide();
                    if count > 1 && away {
                        tear = Some((n, dir.clone()));
                    }
                }
                if response.dragged()
                    && let Some(pointer) = ui.input(|i| i.pointer.interact_pos())
                {
                    let over = if pointer.x > slot.right() && n + 1 < count {
                        Some(n + 1)
                    } else if pointer.x < slot.left() && n > 0 {
                        Some(n - 1)
                    } else {
                        None
                    };
                    swap = over.map(|to| (n, to)).or(swap);
                }
                if folder {
                    self.zones.push(Zone {
                        rect: [slot.left(), slot.top(), slot.right(), slot.bottom()],
                        folder: dir,
                    });
                }
            }
            if icon_button(ui, "\u{E710}", "New tab", true).clicked() {
                self.new_tab(HOME.into(), true, &ctx);
            }
            self.window_buttons(ui, top);
        });
        if let Some((from, to)) = swap {
            self.park();
            self.tabs.swap(from, to);
            if self.active == from {
                self.active = to;
            } else if self.active == to {
                self.active = from;
            }
        }
        if let Some((n, dir)) = tear {
            let (x, y) = tern_win::chrome::pointer();
            let grab = tern_win::ghost::GRAB;
            self.new_window_at(&dir, Some((x - grab.0, y - grab.1)));
            self.close_tab(n, &ctx);
        } else if let Some(n) = close {
            self.close_tab(n, &ctx);
        } else if let Some(n) = switch {
            self.switch_tab(n, &ctx);
        }
    }
}
