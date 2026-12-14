//! The details list: header, rows, inline rename, drag-to-select and drag out.

use eframe::egui::{
    self, Align2, CornerRadius, Pos2, Rect, Response, Role, Sense, Ui, WidgetInfo, pos2,
    scroll_area::ScrollSource, vec2,
};
use tern_core::{Cloud, Entry, SortBy, human_size};
use tern_ui::{Palette, icon, palette};
use tern_win::dnd::Zone;

use crate::group::{Header, Line, line, line_of};
use crate::view::{font, glyph, highlight, kind_icon, text};
use crate::{Files, Page, Renaming, context};

/// A drag-to-select rectangle, measured from the top left of the scrolled
/// content so it stays put while the list moves.
pub struct Band {
    pub start: Pos2,
    /// False until `start` has been converted from screen coordinates.
    anchored: bool,
    /// What was selected before, kept when Ctrl is held.
    base: Vec<usize>,
}

/// Left edge and width of each column for a given list width.
struct Columns {
    name: (f32, f32),
    modified: Option<(f32, f32)>,
    kind: Option<(f32, f32)>,
    size_right: Option<f32>,
}

/// The user's column choices. `wide` gives the third column room for a path.
#[derive(Clone, Copy)]
struct Layout {
    show: [bool; 3],
    widths: (f32, f32),
    wide: bool,
}

fn columns(rect: Rect, layout: Layout) -> Columns {
    let [show_modified, show_kind, show_size] = layout.show;
    let right = rect.right() - 16.0;
    let size_right = show_size.then_some(right);
    let mut edge = if show_size { right - 90.0 } else { right };
    // Columns that would squeeze the name away are dropped.
    let mut take = |wanted: bool, width: f32| {
        (wanted && edge - width - rect.left() > 220.0).then(|| {
            edge -= width;
            (edge, width - 12.0)
        })
    };
    let third = if layout.wide {
        (rect.width() * 0.34).max(160.0)
    } else {
        layout.widths.1
    };
    let kind = take(show_kind || layout.wide, third);
    let modified = take(show_modified, layout.widths.0);
    let start = rect.left() + 40.0;
    Columns {
        name: (start, edge - start - 12.0),
        modified,
        kind,
        size_right,
    }
}

impl Files {
    pub fn start_band(&mut self, ui: &Ui, at: Pos2) {
        let base = if ui.input(|i| i.modifiers.command) {
            self.selection.iter().collect()
        } else {
            Vec::new()
        };
        self.band = Some(Band {
            start: at,
            anchored: false,
            base,
        });
    }

    /// Selects whatever the dragged rectangle touches. `cell` gives the place of
    /// the n-th visible item relative to the top left of the content.
    pub fn update_band(&mut self, ui: &mut Ui, top_left: Pos2, cell: impl Fn(usize) -> Rect) {
        let Some(band) = &mut self.band else { return };
        let (down, pointer) = ui.input(|i| (i.pointer.primary_down(), i.pointer.interact_pos()));
        let (Some(pointer), true) = (pointer, down) else {
            self.band = None;
            return;
        };
        if !std::mem::replace(&mut band.anchored, true) {
            band.start = (band.start - top_left).to_pos2();
        }
        let area = Rect::from_two_pos(band.start, (pointer - top_left).to_pos2());
        let mut chosen = band.base.clone();
        chosen.extend(
            self.shown
                .iter()
                .enumerate()
                .filter(|(n, _)| cell(*n).intersects(area))
                .map(|(_, &i)| i),
        );
        self.selection.set(chosen);

        let p = palette(ui.ctx());
        let drawn = area.translate(top_left.to_vec2());
        ui.painter()
            .rect_filled(drawn, CornerRadius::same(2), p.accent.gamma_multiply(0.18));
        ui.painter().rect_stroke(
            drawn,
            CornerRadius::same(2),
            (1.0, p.accent),
            egui::StrokeKind::Inside,
        );
        // Dragging past an edge scrolls.
        let view = ui.clip_rect();
        let scroll = if pointer.y > view.bottom() - 8.0 {
            -14.0
        } else if pointer.y < view.top() + 8.0 {
            14.0
        } else {
            0.0
        };
        if scroll != 0.0 {
            ui.scroll_with_delta(vec2(0.0, scroll));
            ui.ctx().request_repaint();
        }
    }

    /// Scrolling by wheel and scrollbar only, so that dragging can select.
    pub fn scroll_area() -> egui::ScrollArea {
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .scroll_source(ScrollSource::SCROLL_BAR | ScrollSource::MOUSE_WHEEL)
    }

    /// The blank part of the page: a click clears, a drag selects, a right-click
    /// offers folder commands. Call before drawing items so they win the click.
    pub fn background(&mut self, ui: &mut Ui) {
        let area = ui.available_rect_before_wrap();
        let response = ui.interact(
            area,
            ui.scope_id().with("background"),
            Sense::click_and_drag(),
        );
        let target = self
            .folder()
            .or_else(|| self.zip.as_ref().map(|_| self.dir.clone()));
        if let Some(folder) = target {
            self.zones.push(Zone {
                rect: [area.left(), area.top(), area.right(), area.bottom()],
                folder,
            });
        }
        if response.clicked() {
            self.selection.clear();
        }
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(at) = ui.input(|i| i.pointer.press_origin())
        {
            self.start_band(ui, at);
        }
        if response.secondary_clicked() {
            self.selection.clear();
            self.open_popup(ui, context::Kind::Background);
        }
    }

    fn layout(&self) -> Layout {
        Layout {
            show: self.settings.columns,
            widths: (self.settings.widths.0 as f32, self.settings.widths.1 as f32),
            wide: matches!(self.page(), Page::Search | Page::Bin),
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        let p = palette(ui.ctx());
        let size = vec2(ui.available_width(), 28.0);
        let (rect, whole) = ui.allocate_exact_size(size, Sense::click());
        let cols = columns(rect, self.layout());
        let y = rect.center().y;
        let page = self.page();
        let mut clicked = None;
        let mut menu = whole.secondary_clicked();
        let mut title = |ui: &mut Ui, label: &str, left: f32, width: f32, by: Option<SortBy>| {
            let area = Rect::from_min_size(pos2(left - 8.0, rect.top()), vec2(width, 26.0));
            let sorted = by.is_some() && by == Some(self.sort_by);
            let color = if sorted { p.text } else { p.muted };
            if let Some(by) = by {
                let response = ui.interact(area, ui.scope_id().with(label), Sense::click());
                highlight(ui, area, &response, false, p);
                response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
                if response.clicked() {
                    clicked = Some(by);
                }
                menu |= response.secondary_clicked();
            }
            text(ui, pos2(left, y), width, label, 12.0, color);
            if sorted {
                let arrow = if self.ascending {
                    icon::CHEVRON_UP
                } else {
                    icon::CHEVRON_DOWN
                };
                let x = left + label.len() as f32 * 6.0 + 12.0;
                glyph(ui, pos2(x, y), arrow, 8.0, color);
            }
        };
        title(ui, "Name", cols.name.0, 90.0, Some(SortBy::Name));
        if let Some((x, w)) = cols.modified {
            let label = if page == Page::Bin {
                "Deleted"
            } else {
                "Modified"
            };
            title(ui, label, x, w, Some(SortBy::Modified));
        }
        if let Some((x, w)) = cols.kind {
            let label = match page {
                Page::Search => "Folder",
                Page::Bin => "Was in",
                _ => "Type",
            };
            title(ui, label, x, w, None);
        }
        if let Some(right) = cols.size_right {
            title(ui, "Size", right - 40.0, 56.0, Some(SortBy::Size));
        }
        ui.painter()
            .hline(rect.x_range(), rect.bottom(), (1.0, p.line));
        // Drag the left edge of a column to change its width.
        let mut widths = self.settings.widths;
        for (n, column) in [cols.modified, cols.kind].into_iter().enumerate() {
            let Some((x, _)) = column else { continue };
            if n == 1 && matches!(page, Page::Search | Page::Bin) {
                continue;
            }
            let grip = Rect::from_center_size(pos2(x - 8.0, y), vec2(10.0, rect.height()));
            let drag = ui.interact(grip, ui.scope_id().with(("grip", n)), Sense::drag());
            if drag.hovered() || drag.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                ui.painter().vline(x - 8.0, grip.y_range(), (1.0, p.accent));
            }
            let slot = if n == 0 { &mut widths.0 } else { &mut widths.1 };
            *slot = (*slot as f32 - drag.drag_delta().x).clamp(60.0, 500.0) as u32;
            if drag.drag_stopped() {
                self.save_settings();
            }
        }
        self.settings.widths = widths;
        if menu {
            self.open_popup(ui, context::Kind::Columns);
        }
        if let Some(by) = clicked {
            self.ascending = self.sort_by != by || !self.ascending;
            self.sort_by = by;
            self.resort();
            self.remember_sort();
        }
    }

    /// Shown instead of the items when there are none.
    pub fn empty_note(&mut self, ui: &mut Ui) {
        let p = palette(ui.ctx());
        let message = if self.loading.is_some() {
            "Loading…"
        } else if self.failed {
            "This folder can't be opened"
        } else if self.page() == Page::Search {
            if self.searcher.running {
                "Searching…"
            } else {
                "Nothing found"
            }
        } else {
            match self.page() {
                Page::Home => "Files you open will show up here",
                Page::Gallery => "No pictures or videos in your Pictures folder",
                _ => "This folder is empty",
            }
        };
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new(icon::FOLDER).size(40.0).color(p.line));
            ui.label(egui::RichText::new(message).color(p.muted));
            let network = self.dir.to_string_lossy().starts_with("\\\\");
            if self.failed && network && ui.button("Sign in…").clicked() {
                self.sign_in(ui.ctx());
            }
        });
    }

    pub fn folder_page(&mut self, ui: &mut Ui) {
        if self.settings.view == 0 {
            self.header(ui);
            self.background(ui);
            self.rows(ui);
        } else {
            self.background(ui);
            self.grid(ui, crate::grid::view_shape(self.settings.view));
        }
    }

    /// Handles what a click or drag on an item means, in the list and the gallery.
    /// `on_name` says whether a drag from here takes the file with it.
    pub fn item_input(
        &mut self,
        ui: &Ui,
        response: &Response,
        index: usize,
        on_name: bool,
    ) -> bool {
        let selected = self.selection.contains(index);
        if response.clicked() {
            let m = ui.input(|i| i.modifiers);
            self.selection.click(&self.shown, index, m.command, m.shift);
        }
        // A right-button drag takes the file too, and asks what to do on release.
        if response.drag_started_by(egui::PointerButton::Secondary) {
            if !selected {
                self.selection.only(index);
            }
            self.begin_drag();
        }
        if response.drag_started_by(egui::PointerButton::Primary) {
            if selected || on_name {
                if !selected {
                    self.selection.only(index);
                }
                self.begin_drag();
            } else if let Some(at) = ui.input(|i| i.pointer.press_origin()) {
                self.start_band(ui, at);
            }
        }
        if response.middle_clicked()
            && let Some(entry) = self.entries.get(index)
            && entry.is_dir
        {
            let folder = self.dir.join(&entry.name);
            self.new_tab(folder, false, ui.ctx());
        }
        if response.secondary_clicked() {
            if !selected {
                self.selection.only(index);
            }
            // Shift gives Windows' own menu straight away.
            if ui.input(|i| i.modifiers.shift) {
                self.more_options(false, ui.ctx());
            } else {
                self.open_popup(ui, context::Kind::Items);
            }
        }
        response.double_clicked()
    }

    pub fn rows(&mut self, ui: &mut Ui) {
        let p = palette(ui.ctx());
        if self.shown.is_empty() && self.headers.is_empty() {
            self.empty_note(ui);
            return;
        }
        let jump = std::mem::take(&mut self.scroll_to_selected)
            .then(|| {
                let lead = self.selection.lead()?;
                self.shown.iter().position(|&i| i == lead)
            })
            .flatten();
        let searching = matches!(self.page(), Page::Search | Page::Bin);
        let layout = self.layout();
        let zipped = self.page() == Page::Zip;
        let height = [26.0, 32.0, 40.0][self.settings.density];
        let stripes = self.settings.stripes;
        let mut opened = None;
        let mut rename_done = None;
        let mut fold = None;
        let headers = self.headers.clone();
        ui.spacing_mut().item_spacing.y = 0.0;
        Self::scroll_area()
            .id_salt((self.tab_id(), &self.dir))
            .show_rows(ui, height, self.shown.len() + headers.len(), |ui, range| {
                let left = ui.max_rect().left();
                let top = ui.max_rect().top() - range.start as f32 * height;
                let width = ui.available_width();
                if let Some(item) = jump {
                    let row = line_of(&headers, item);
                    let at = pos2(left, top + row as f32 * height);
                    ui.scroll_to_rect(Rect::from_min_size(at, vec2(1.0, height)), None);
                }
                for number in range {
                    let n = match line(&headers, number) {
                        Line::Item(n) => n,
                        Line::Heading(i) => {
                            let size = vec2(width, height);
                            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                            if heading(ui, rect, &response, headers[i], p) {
                                fold = Some(headers[i].group);
                            }
                            continue;
                        }
                    };
                    let Some(&index) = self.shown.get(n) else {
                        break;
                    };
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(width, height), Sense::click_and_drag());
                    let entry = &self.entries[index];
                    let path = self.dir.join(&entry.name);
                    let (is_dir, modified) = (entry.is_dir, entry.modified);
                    // Thumbnails of online-only files would download them.
                    let picture = if zipped {
                        None
                    } else if entry.cloud == Cloud::Online {
                        self.picture(&path, None, 20, true)
                    } else {
                        self.file_icon(ui, &path, is_dir, modified, 20.0)
                    };
                    let entry = &self.entries[index];
                    let shown_name = self.label(entry).to_owned();
                    let from = self.labels.get(&entry.name).map(|l| l.from.clone());
                    let selected = self.selection.contains(index);
                    let faded = entry.hidden || self.cut.contains(&path);
                    let renaming = self.renaming.as_mut().filter(|r| r.index == index);
                    let look = Look {
                        selected,
                        faded,
                        named: renaming.is_none(),
                        searching,
                        picture,
                        layout,
                        name: shown_name,
                        from,
                    };
                    if stripes && n % 2 == 1 {
                        let fill = p.hover.gamma_multiply(0.45);
                        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
                    }
                    let name_end = row(ui, rect, &response, entry, look, p);
                    if let Some(renaming) = renaming {
                        rename_done =
                            rename_box(ui, name_area(rect, layout), renaming, entry.is_dir);
                    }
                    if entry.is_dir {
                        self.zones.push(Zone {
                            rect: [rect.left(), rect.top(), rect.right(), rect.bottom()],
                            folder: path,
                        });
                    }
                    let on_name = ui
                        .input(|i| i.pointer.press_origin())
                        .is_some_and(|at| at.x <= name_end);
                    if self.item_input(ui, &response, index, on_name) {
                        opened = Some(index);
                    }
                }
                self.update_band(ui, pos2(left, top), |n| {
                    let row = line_of(&headers, n);
                    Rect::from_min_size(pos2(0.0, row as f32 * height), vec2(width, height))
                });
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
        if let Some(group) = fold {
            if !self.folded.remove(&group) {
                self.folded.insert(group);
            }
            self.resort();
        }
    }
}

/// A date heading. True when clicked, to fold or unfold it.
fn heading(ui: &Ui, rect: Rect, response: &Response, header: Header, p: Palette) -> bool {
    highlight(ui, rect.shrink2(vec2(0.0, 1.0)), response, false, p);
    let label = header.group.label();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    let y = rect.center().y;
    let arrow = if header.folded {
        icon::CHEVRON_RIGHT
    } else {
        icon::CHEVRON_DOWN
    };
    glyph(ui, pos2(rect.left() + 10.0, y), arrow, 8.0, p.muted);
    let at = pos2(rect.left() + 22.0, y);
    text(ui, at, rect.width() - 30.0, label, 13.0, p.text);
    response.clicked()
}

struct Look {
    selected: bool,
    faded: bool,
    /// False while the rename box stands where the name would be.
    named: bool,
    /// Show where each result lives instead of its type.
    searching: bool,
    /// The real icon, once Windows has supplied it.
    picture: Option<egui::TextureHandle>,
    layout: Layout,
    name: String,
    /// Where a recycled item was.
    from: Option<std::path::PathBuf>,
}

fn name_area(row: Rect, layout: Layout) -> Rect {
    let cols = columns(row, layout);
    Rect::from_min_size(
        pos2(cols.name.0 - 6.0, row.top() + 2.0),
        vec2(cols.name.1 + 6.0, row.height() - 4.0),
    )
}

/// `Some(true)` to apply the new name, `Some(false)` to drop it.
pub fn rename_box(ui: &mut Ui, area: Rect, renaming: &mut Renaming, folder: bool) -> Option<bool> {
    let id = ui.scope_id().with("rename");
    let edit = egui::TextEdit::singleline(&mut renaming.text)
        .id(id)
        .desired_width(area.width());
    let edit = ui.put(area, edit);
    if std::mem::take(&mut renaming.focus) {
        edit.request_focus();
        // Select the name but not the extension, as Explorer does.
        let end = match renaming.text.rfind('.') {
            Some(dot) if dot > 0 && !folder => renaming.text[..dot].chars().count(),
            _ => renaming.text.chars().count(),
        };
        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        let range = egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(end),
        );
        state.cursor.set_char_range(Some(range));
        state.store(ui.ctx(), id);
        return None;
    }
    edit.lost_focus()
        .then(|| !ui.input(|i| i.key_pressed(egui::Key::Escape)))
}

/// The label of an entry: Recent and Gallery hold full paths.
pub fn file_name(name: &str) -> &str {
    name.rsplit(['\\', '/']).next().unwrap_or(name)
}

/// Draws one row and returns where the name text ends.
fn row(ui: &Ui, rect: Rect, response: &Response, entry: &Entry, look: Look, p: Palette) -> f32 {
    highlight(ui, rect.shrink2(vec2(0.0, 1.0)), response, look.selected, p);
    let name = look.name.as_str();
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, look.selected, name));
    let cols = columns(rect, look.layout);
    let y = rect.center().y;
    let fade = if look.faded { 0.55 } else { 1.0 };
    let at = pos2(rect.left() + 20.0, y);
    if let Some(picture) = &look.picture {
        crate::icons::paint(ui, picture, at, 20.0, fade);
    } else {
        let (symbol, color) = kind_icon(entry.kind(), p);
        glyph(ui, at, symbol, 16.0, color.gamma_multiply(fade));
    }
    let mut name_end = cols.name.0;
    if look.named {
        let color = p.text.gamma_multiply(fade);
        name_end += text(ui, pos2(cols.name.0, y), cols.name.1, name, 14.0, color) + 8.0;
        let mark = match entry.cloud {
            Cloud::Online => Some(icon::CLOUD),
            Cloud::Kept => Some(icon::KEPT),
            Cloud::Local => None,
        };
        if let Some(mark) = mark {
            glyph(ui, pos2(name_end + 4.0, y), mark, 11.0, p.muted);
        }
    }
    if let (Some((x, w)), Some(time)) = (cols.modified, entry.modified) {
        let value = tern_win::locale::date_time(time);
        text(ui, pos2(x, y), w, &value, 13.0, p.muted);
    }
    if let Some((x, w)) = cols.kind {
        let value = match (&look.from, std::path::Path::new(&entry.name).parent()) {
            (Some(from), _) => from.display().to_string(),
            (None, Some(folder)) if look.searching => folder.display().to_string(),
            _ => entry.type_label(),
        };
        text(ui, pos2(x, y), w, &value, 13.0, p.muted);
    }
    if let (false, Some(right)) = (entry.is_dir, cols.size_right) {
        let at = pos2(right, y);
        let value = human_size(entry.size);
        ui.painter()
            .text(at, Align2::RIGHT_CENTER, value, font(13.0), p.muted);
    }
    name_end
}
