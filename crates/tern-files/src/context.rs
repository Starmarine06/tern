//! Tern's right-click menu. "More options" opens Windows' own, so nothing other
//! programs add is lost.

use std::path::PathBuf;

use eframe::egui::{self, Align2, CornerRadius, Pos2, Role, Sense, Ui, WidgetInfo, pos2, vec2};
use tern_core::SortBy;
use tern_ui::{icon, palette};
use tern_win::shell;

use crate::view::{font, glyph, highlight, text};
use crate::{Files, Page};

const WIDTH: f32 = 250.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Items,
    Background,
    Views,
    Columns,
    /// After a right-button drag.
    Dropped,
}

pub struct Popup {
    at: Pos2,
    kind: Kind,
}

impl Popup {
    pub fn at(at: Pos2, kind: Kind) -> Self {
        Self { at, kind }
    }

    pub fn below(button: egui::Rect, kind: Kind) -> Self {
        Self::at(button.left_bottom() + vec2(0.0, 4.0), kind)
    }
}

#[derive(Clone)]
enum Do {
    ViewEverywhere,
    WhosUsing,
    View(usize),
    Column(usize),
    Group,
    DropCopy,
    DropMove,
    DropShortcut,
    Cancel,
    Restore,
    Purge,
    EmptyBin,
    ExtractAll,
    Open,
    Preview,
    RunAsAdmin(PathBuf),
    Shortcut(PathBuf),
    NewTab(PathBuf),
    NewWindow(PathBuf),
    OpenWith(PathBuf),
    OpenLocation(PathBuf),
    Cut,
    Copy,
    PasteInto(PathBuf),
    CopyPath,
    Rename,
    Delete,
    Zip,
    Extract(PathBuf),
    ExtractRemove(PathBuf),
    Pin(PathBuf),
    Unpin(PathBuf),
    Terminal(PathBuf),
    Properties(PathBuf),
    More(bool),
    NewFolder,
    NewFile,
    Paste,
    Undo,
    Redo,
    SelectAll,
    Sort(SortBy),
    Refresh,
}

/// One line of the menu: icon, label and keyboard shortcut.
fn entry(ui: &mut Ui, symbol: &str, label: &str, keys: &str, enabled: bool) -> bool {
    let p = palette(ui.ctx());
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(WIDTH, 28.0), sense);
    if enabled {
        highlight(ui, rect, &response, false, p);
    }
    let color = if enabled {
        p.text
    } else {
        p.muted.gamma_multiply(0.6)
    };
    let y = rect.center().y;
    glyph(ui, pos2(rect.left() + 17.0, y), symbol, 13.0, color);
    text(ui, pos2(rect.left() + 36.0, y), 150.0, label, 13.5, color);
    ui.painter().text(
        pos2(rect.right() - 10.0, y),
        Align2::RIGHT_CENTER,
        keys,
        font(11.5),
        p.muted,
    );
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    enabled && response.clicked()
}

/// The four commands people reach for most, as a row of buttons.
fn quick_row(ui: &mut Ui, buttons: &[(&str, &str, bool)]) -> Option<usize> {
    let p = palette(ui.ctx());
    let mut picked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let width = WIDTH / buttons.len() as f32;
        for (n, (symbol, label, enabled)) in buttons.iter().enumerate() {
            let (rect, response) = ui.allocate_exact_size(vec2(width, 44.0), Sense::click());
            if *enabled {
                highlight(ui, rect, &response, false, p);
            }
            let color = if *enabled {
                p.text
            } else {
                p.muted.gamma_multiply(0.6)
            };
            glyph(
                ui,
                pos2(rect.center().x, rect.top() + 15.0),
                symbol,
                14.0,
                color,
            );
            ui.painter().text(
                pos2(rect.center().x, rect.bottom() - 9.0),
                Align2::CENTER_CENTER,
                *label,
                font(11.0),
                p.muted,
            );
            response.widget_info(|| {
                WidgetInfo::labeled(Role::Button, *enabled, format!("{label} selection"))
            });
            if *enabled && response.clicked() {
                picked = Some(n);
            }
        }
    });
    picked
}

fn divider(ui: &mut Ui) {
    let p = palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(WIDTH, 7.0), Sense::hover());
    ui.painter()
        .hline(rect.x_range().shrink(8.0), rect.center().y, (1.0, p.line));
}

impl Files {
    pub fn open_popup(&mut self, ui: &Ui, kind: Kind) {
        if let Some(at) = ui.input(|i| i.pointer.interact_pos()) {
            self.popup = Some(Popup { at, kind });
        }
    }

    /// The short menus: views, columns, right-drop, Recycle Bin and zip items.
    fn short_menu(&mut self, ui: &mut Ui, kind: Kind) -> Option<Do> {
        let mut chosen = None;
        let mut line = |ui: &mut Ui, symbol: &str, label: &str, action: Do| {
            if entry(ui, symbol, label, "", true) {
                chosen = Some(action);
            }
        };
        let tick = |on: bool| if on { icon::KEPT } else { " " };
        match kind {
            Kind::Views => {
                for (n, name) in crate::grid::VIEWS.iter().enumerate() {
                    line(ui, tick(self.settings.view == n), name, Do::View(n));
                }
                divider(ui);
                if self.settings.view == 0 && self.page() == Page::Folder {
                    let on = self.settings.is_grouped(&self.dir);
                    line(ui, tick(on), "Group by date", Do::Group);
                }
                line(ui, " ", "Use for all folders", Do::ViewEverywhere);
            }
            Kind::Columns => {
                for (n, name) in ["Modified", "Type", "Size"].iter().enumerate() {
                    line(ui, tick(self.settings.columns[n]), name, Do::Column(n));
                }
                if self.page() == Page::Folder {
                    divider(ui);
                    let on = self.settings.is_grouped(&self.dir);
                    line(ui, tick(on), "Group by date", Do::Group);
                }
            }
            Kind::Dropped => {
                line(ui, icon::COPY, "Copy here", Do::DropCopy);
                line(ui, icon::CUT, "Move here", Do::DropMove);
                line(ui, icon::LINK, "Create shortcut here", Do::DropShortcut);
                divider(ui);
                line(ui, " ", "Cancel", Do::Cancel);
            }
            _ if self.page() == Page::Bin => {
                if !self.selection.is_empty() && kind == Kind::Items {
                    line(ui, icon::RESTORE, "Restore", Do::Restore);
                    line(ui, icon::DELETE, "Delete permanently", Do::Purge);
                    divider(ui);
                }
                line(ui, icon::BIN, "Empty Recycle Bin", Do::EmptyBin);
                line(ui, icon::REFRESH, "Refresh", Do::Refresh);
            }
            _ => {
                if kind == Kind::Items {
                    line(ui, icon::OPEN, "Open", Do::Open);
                    line(ui, icon::COPY, "Copy", Do::Copy);
                    line(ui, icon::RENAME, "Rename", Do::Rename);
                    line(ui, icon::DELETE, "Delete from zip", Do::Delete);
                    divider(ui);
                } else {
                    line(ui, icon::PASTE, "Paste into zip", Do::Paste);
                    line(ui, icon::NEW_FOLDER, "New folder", Do::NewFolder);
                }
                line(ui, icon::ARCHIVE, "Extract all", Do::ExtractAll);
                line(ui, icon::SELECT_ALL, "Select all", Do::SelectAll);
            }
        }
        chosen
    }

    fn item_menu(&mut self, ui: &mut Ui) -> Option<Do> {
        let paths = self.selected_paths();
        let first = paths.first()?.clone();
        let one = paths.len() == 1;
        let folder = one && first.is_dir();
        let here = self.folder().is_some();
        let mut chosen = None;
        let actions = [Do::Cut, Do::Copy, Do::Rename, Do::Delete];
        if let Some(n) = quick_row(
            ui,
            &[
                (icon::CUT, "Cut", true),
                (icon::COPY, "Copy", true),
                (icon::RENAME, "Rename", here),
                (icon::DELETE, "Delete", true),
            ],
        ) {
            chosen = Some(actions[n].clone());
        }
        divider(ui);
        let mut line = |ui: &mut Ui, symbol, label: &str, keys, enabled, action: Do| {
            if entry(ui, symbol, label, keys, enabled) {
                chosen = Some(action);
            }
        };
        line(ui, icon::OPEN, "Open", "Enter", one, Do::Open);
        line(ui, icon::PICTURE, "Quick look", "Space", one, Do::Preview);
        let ends = |wanted: &[&str]| {
            first
                .extension()
                .is_some_and(|e| wanted.iter().any(|w| e.eq_ignore_ascii_case(w)))
        };
        if one && !folder && ends(&["exe", "lnk", "bat", "cmd", "msi"]) {
            let run = Do::RunAsAdmin(first.clone());
            line(ui, icon::LOCK, "Run as administrator", "", true, run);
        }
        if one
            && ends(&["lnk"])
            && let Some(target) = shell::target_of(&first).ok().filter(|t| t.exists())
        {
            let location = Do::OpenLocation(target);
            line(ui, icon::FOLDER, "Open target location", "", true, location);
        }
        if folder {
            let tab = Do::NewTab(first.clone());
            line(ui, icon::OPEN, "Open in new tab", "", true, tab);
            let new = Do::NewWindow(first.clone());
            line(ui, icon::PANE, "Open in new window", "", true, new);
            let terminal = Do::Terminal(first.clone());
            line(ui, icon::TERMINAL, "Open in Terminal", "", true, terminal);
            if self.settings.pins.contains(&first) {
                let unpin = Do::Unpin(first.clone());
                line(ui, icon::PIN, "Unpin from sidebar", "", true, unpin);
            } else {
                line(
                    ui,
                    icon::PIN,
                    "Pin to sidebar",
                    "",
                    true,
                    Do::Pin(first.clone()),
                );
            }
            let paste = Do::PasteInto(first.clone());
            line(ui, icon::PASTE, "Paste into folder", "", true, paste);
        } else if one {
            let with = Do::OpenWith(first.clone());
            line(ui, icon::OPEN_WITH, "Open with…", "", true, with);
        }
        if one && !here {
            let location = Do::OpenLocation(first.clone());
            line(ui, icon::FOLDER, "Open file location", "", true, location);
        }
        divider(ui);
        line(
            ui,
            icon::LINK,
            "Copy as path",
            "Ctrl+Shift+C",
            true,
            Do::CopyPath,
        );
        line(ui, icon::ARCHIVE, "Compress to ZIP", "", here, Do::Zip);
        if one {
            let link = Do::Shortcut(first.clone());
            line(ui, icon::LINK, "Create shortcut", "", here, link);
        }
        let zipped = one
            && first
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
        if zipped {
            let extract = Do::Extract(first.clone());
            line(ui, icon::OPEN, "Extract all", "", here, extract);
            let consume = Do::ExtractRemove(first.clone());
            line(ui, icon::OPEN, "Extract and remove zip", "", here, consume);
        }
        divider(ui);
        line(ui, icon::LOCK, "Who's using this?", "", true, Do::WhosUsing);
        let properties = Do::Properties(first);
        line(ui, icon::INFO, "Properties", "Alt+Enter", one, properties);
        line(
            ui,
            icon::MORE,
            "More options…",
            "Shift+F10",
            true,
            Do::More(false),
        );
        chosen
    }

    fn folder_menu(&mut self, ui: &mut Ui) -> Option<Do> {
        let folder = self.folder();
        let here = folder.is_some();
        let mut chosen = None;
        let mut line = |ui: &mut Ui, symbol, label: &str, keys, enabled, action: Do| {
            if entry(ui, symbol, label, keys, enabled) {
                chosen = Some(action);
            }
        };
        line(
            ui,
            icon::NEW_FOLDER,
            "New folder",
            "Ctrl+Shift+N",
            here,
            Do::NewFolder,
        );
        line(
            ui,
            icon::DOCUMENT,
            "New text document",
            "",
            here,
            Do::NewFile,
        );
        line(ui, icon::PASTE, "Paste", "Ctrl+V", here, Do::Paste);
        divider(ui);
        line(ui, icon::UNDO, "Undo", "Ctrl+Z", self.can_undo(), Do::Undo);
        line(ui, icon::REDO, "Redo", "Ctrl+Y", self.can_redo(), Do::Redo);
        divider(ui);
        line(
            ui,
            icon::SELECT_ALL,
            "Select all",
            "Ctrl+A",
            true,
            Do::SelectAll,
        );
        if self.page() == Page::Folder {
            for (label, by) in [
                ("Sort by name", SortBy::Name),
                ("Sort by date", SortBy::Modified),
                ("Sort by size", SortBy::Size),
            ] {
                let mark = if self.sort_by == by {
                    icon::CHEVRON_RIGHT
                } else {
                    " "
                };
                line(ui, mark, label, "", true, Do::Sort(by));
            }
        }
        line(ui, icon::REFRESH, "Refresh", "F5", true, Do::Refresh);
        if let Some(folder) = folder {
            divider(ui);
            let terminal = Do::Terminal(folder.clone());
            line(ui, icon::TERMINAL, "Open in Terminal", "", true, terminal);
            let properties = Do::Properties(folder);
            line(ui, icon::INFO, "Properties", "", true, properties);
            line(ui, icon::MORE, "More options…", "", true, Do::More(true));
        }
        chosen
    }

    fn carry_out(&mut self, action: Do, ctx: &egui::Context) {
        match action {
            Do::View(view) => self.set_view(view),
            Do::ViewEverywhere => self.view_everywhere(),
            Do::WhosUsing => self.whos_using(ctx),
            Do::Group => self.toggle_group(),
            Do::Column(n) => {
                self.settings.columns[n] = !self.settings.columns[n];
                self.save_settings();
            }
            Do::DropCopy | Do::DropMove | Do::DropShortcut => {
                if let Some(mut drop) = self.asking.take() {
                    if matches!(action, Do::DropShortcut) {
                        for item in &drop.items {
                            if let Err(err) = shell::shortcut(item, &drop.into) {
                                self.message = Some(err.message());
                            }
                        }
                        self.refresh(ctx);
                    } else {
                        drop.copy = matches!(action, Do::DropCopy);
                        drop.ask = false;
                        if let Ok(mut board) = self.board.lock() {
                            board.dropped.push(drop);
                        }
                        ctx.request_repaint();
                    }
                }
            }
            Do::Cancel => self.asking = None,
            Do::Restore => self.restore_selection(ctx),
            Do::Purge => self.purge_selection(ctx),
            Do::EmptyBin => self.empty_bin(ctx),
            Do::ExtractAll => self.extract_all(ctx),
            Do::Open => {
                if let Some(index) = self.selection.lead() {
                    self.open(index, ctx);
                }
            }
            Do::Preview => self.toggle_peek(),
            Do::RunAsAdmin(file) => {
                // Saying no to Windows' question also reports an error.
                let _ = shell::run_as_admin(self.owner, &file);
            }
            Do::Shortcut(item) => {
                if let Some(folder) = item.parent() {
                    if let Err(err) = shell::shortcut(&item, folder) {
                        self.message = Some(err.message());
                    }
                    self.refresh(ctx);
                }
            }
            Do::NewTab(folder) => self.new_tab(folder, true, ctx),
            Do::NewWindow(folder) => self.new_window(&folder),
            Do::OpenWith(file) => {
                // Closing the dialog without choosing also reports an error.
                let _ = shell::open_with(self.owner, &file);
            }
            Do::OpenLocation(file) => {
                if let Some(folder) = file.parent() {
                    let name = file.file_name().map(|n| n.to_string_lossy().into_owned());
                    self.go(folder.to_path_buf(), ctx);
                    self.select_after.extend(name);
                }
            }
            Do::Cut => self.copy(true),
            Do::Copy => self.copy(false),
            Do::PasteInto(folder) => self.paste_into(folder, ctx),
            Do::CopyPath => self.copy_paths(ctx),
            Do::Rename => self.start_rename(),
            Do::Delete => self.delete(false, ctx),
            Do::Zip => self.compress(ctx),
            Do::Extract(archive) => self.extract(archive, ctx),
            Do::ExtractRemove(archive) => self.extract_remove(archive, ctx),
            Do::Pin(folder) => {
                self.settings.pins.push(folder);
                self.save_settings();
            }
            Do::Unpin(folder) => {
                self.settings.pins.retain(|p| *p != folder);
                self.save_settings();
            }
            Do::Terminal(folder) => {
                if let Err(err) = shell::terminal(&folder) {
                    self.message = Some(format!("Could not open a terminal: {err}"));
                }
            }
            Do::Properties(path) => {
                if !shell::properties(self.owner, &path) {
                    self.message = Some("Windows could not show the properties".into());
                }
            }
            Do::More(folder) => self.more_options(folder, ctx),
            Do::NewFolder => self.create(true, ctx),
            Do::NewFile => self.create(false, ctx),
            Do::Paste => self.paste(ctx),
            Do::Undo => self.undo(ctx),
            Do::Redo => self.redo(ctx),
            Do::SelectAll => self.selection.all(&self.shown),
            Do::Sort(by) => {
                self.ascending = self.sort_by != by || !self.ascending;
                self.sort_by = by;
                self.resort();
                self.remember_sort();
            }
            Do::Refresh => self.refresh(ctx),
        }
    }

    /// Quoted and one per line, ready to paste into a terminal.
    pub fn copy_paths(&mut self, ctx: &egui::Context) {
        let list: Vec<String> = self
            .selected_paths()
            .iter()
            .map(|p| format!("\"{}\"", p.display()))
            .collect();
        if !list.is_empty() {
            ctx.copy_text(list.join("\r\n"));
        }
    }

    pub fn context_popup(&mut self, ctx: &egui::Context) {
        let Some(popup) = &self.popup else { return };
        let (at, kind) = (popup.at, popup.kind);
        let mut chosen = None;
        let shown = egui::Area::new(egui::Id::unique("context-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(at)
            .constrain(true)
            .show(ctx, |ui| {
                let p = palette(ui.ctx());
                egui::Frame::new()
                    .fill(p.surface)
                    .stroke((1.0, p.line))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(6)
                    .shadow(ui.style().visuals.popup_shadow)
                    .show(ui, |ui| {
                        ui.set_width(WIDTH);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let special = matches!(self.page(), Page::Bin | Page::Zip);
                        chosen = match kind {
                            Kind::Items if !special => self.item_menu(ui),
                            Kind::Background if !special => self.folder_menu(ui),
                            _ => self.short_menu(ui, kind),
                        };
                    });
            });
        let outside = ctx.input(|i| {
            i.key_pressed(egui::Key::Escape)
                || (i.pointer.any_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|at| !shown.response.rect.contains(at)))
        });
        if let Some(action) = chosen {
            self.popup = None;
            self.carry_out(action, ctx);
        } else if outside {
            self.popup = None;
        }
    }
}
