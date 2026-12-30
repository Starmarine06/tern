//! The address bar: breadcrumbs with drop-downs, and typing with suggestions.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{
    self, Color32, CornerRadius, Key, Modifiers, Pos2, Rect, Response, Role, Sense, Ui, WidgetInfo,
    pos2, vec2,
};
use tern_ui::{icon, palette};
use tern_win::dnd::Zone;

use crate::view::{glyph, highlight, text};
use crate::{BIN, Files, GALLERY, HOME, NETWORK, PC, Page, SETTINGS};

/// Most suggestions or folders shown in a drop-down.
const SHOWN: usize = 12;

#[derive(Clone)]
pub struct Choice {
    pub label: String,
    /// What the address bar would hold, or where the entry goes.
    pub target: PathBuf,
}

#[derive(Default)]
pub struct Address {
    pub suggestions: Vec<Choice>,
    pick: Option<usize>,
    /// The text the suggestions were made for.
    made_for: Option<String>,
    looking: Option<Receiver<Vec<Choice>>>,
    /// A drop-down from a breadcrumb or the right-click menu.
    menu: Option<Menu>,
    /// The open menu is the edit menu of the typed address.
    edit_menu: bool,
}

struct Menu {
    at: Pos2,
    items: Vec<(&'static str, String, Action)>,
    /// Folders still being read.
    loading: Option<Receiver<Vec<Choice>>>,
}

#[derive(Clone)]
enum Action {
    Go(PathBuf),
    Copy(String),
    Edit,
    NewTab(PathBuf),
    Terminal(PathBuf),
    /// Edit-menu actions on the text being typed.
    Cut,
    CopySelected,
    Paste,
    PasteAndGo,
    SelectAll,
    /// Goes to an address taken from the clipboard.
    GoTyped(String),
}

/// What the clipboard should put in the address bar: the first line, without
/// the quotes Explorer's "Copy as path" wraps around it.
pub fn clean_pasted(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty());
    line.unwrap_or_default().trim_matches('"').trim().to_owned()
}

/// The address on the clipboard: text, or else the first copied file.
fn clipboard_address() -> Option<String> {
    let text = tern_win::clipboard::text()
        .map(|t| clean_pasted(&t))
        .filter(|t| !t.is_empty());
    text.or_else(|| {
        tern_win::clipboard::files()
            .and_then(|(files, _)| files.into_iter().next())
            .map(|f| f.display().to_string())
    })
}

fn address_id() -> egui::Id {
    egui::Id::unique("tern-address")
}

impl Address {
    pub fn open(&self) -> bool {
        self.menu.is_some() || !self.suggestions.is_empty()
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }
}

/// Splits typed text into the folder to look in and the start of a name.
pub fn split_typed(typed: &str) -> Option<(PathBuf, String)> {
    let typed = typed.trim_start_matches('"').replace('/', "\\");
    let at = typed.rfind('\\')?;
    // A lone "\\server" has no folder to list yet.
    if at < 2 {
        return None;
    }
    let (folder, name) = typed.split_at(at + 1);
    Some((folder.into(), name.to_lowercase()))
}

/// The folders inside `folder` whose names start with `prefix`.
fn folders(folder: &Path, prefix: &str, hidden: bool) -> Vec<Choice> {
    let Ok(mut entries) = tern_core::list_dir(folder) else {
        return Vec::new();
    };
    entries.retain(|e| {
        e.is_dir && (hidden || !e.hidden || !prefix.is_empty()) && e.key.starts_with(prefix)
    });
    tern_core::sort(&mut entries, tern_core::SortBy::Name, true);
    entries
        .into_iter()
        .take(200)
        .map(|e| Choice {
            target: folder.join(&e.name),
            label: e.name,
        })
        .collect()
}

fn load(
    ctx: egui::Context,
    job: impl FnOnce() -> Vec<Choice> + Send + 'static,
) -> Receiver<Vec<Choice>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        // Fails only if the bar has moved on.
        let _ = tx.send(job());
        ctx.request_repaint();
    });
    rx
}

impl Files {
    /// Recomputes suggestions when the typed text changes.
    fn suggest(&mut self, ctx: &egui::Context) {
        let typed = self.path_text.clone();
        if self.address.made_for.as_deref() != Some(&typed) {
            self.address.made_for = Some(typed.clone());
            self.address.pick = None;
            let lower = typed.to_lowercase();
            // Addresses used before, newest first, then folders that match.
            let mut history: Vec<Choice> = self
                .settings
                .typed
                .iter()
                .rev()
                .filter(|t| t.to_lowercase().contains(&lower) && **t != typed)
                .map(|t| Choice {
                    label: t.clone(),
                    target: t.into(),
                })
                .collect();
            // The box starts out holding the current folder, which suggests nothing.
            let untouched = self.folder().is_some_and(|f| f.to_string_lossy() == typed);
            if untouched || typed.is_empty() {
                self.address.suggestions.clear();
                self.address.looking = None;
                return;
            }
            history.truncate(4);
            let here = self.folder();
            let hidden = self.settings.show_hidden;
            self.address.looking = Some(load(ctx.clone(), move || {
                let found = match split_typed(&typed) {
                    Some((folder, prefix)) => folders(&folder, &prefix, hidden),
                    // A bare name is looked for in the current folder.
                    None => here
                        .map(|h| folders(&h, &typed.to_lowercase(), hidden))
                        .unwrap_or_default(),
                };
                for choice in found {
                    if !history.iter().any(|h| h.target == choice.target) {
                        history.push(Choice {
                            label: choice.target.display().to_string(),
                            target: choice.target,
                        });
                    }
                }
                history.truncate(SHOWN);
                history
            }));
        }
        if let Some(Ok(found)) = self.address.looking.as_ref().map(Receiver::try_recv) {
            self.address.suggestions = found;
            self.address.looking = None;
        }
    }

    /// Every address used before, for F4 and the arrow at the end of the bar.
    pub fn show_history(&mut self) {
        self.edit_path();
        self.address.made_for = Some(self.path_text.clone());
        self.address.suggestions = self
            .settings
            .typed
            .iter()
            .rev()
            .take(SHOWN)
            .map(|t| Choice {
                label: t.clone(),
                target: t.into(),
            })
            .collect();
    }

    /// Keeps what was typed and worked, newest last.
    pub fn remember_typed(&mut self, typed: &str) {
        self.settings.typed.retain(|t| t != typed);
        self.settings.typed.push(typed.to_owned());
        if self.settings.typed.len() > 30 {
            self.settings.typed.remove(0);
        }
        self.save_settings();
    }

    fn accept(&mut self, choice: &Choice, ctx: &egui::Context) {
        self.path_text = choice.target.display().to_string();
        self.editing_path = false;
        self.address.close();
        self.go_to_typed(ctx);
    }

    fn typing(&mut self, ui: &mut Ui, bar: &mut Ui, outer: Rect, inner: Rect) {
        let ctx = ui.ctx().clone();
        let count = self.address.suggestions.len();
        let pressed = |key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let mut moved = false;
        if count > 0 && pressed(Key::ArrowDown) {
            self.address.pick = Some(self.address.pick.map_or(0, |p| (p + 1) % count));
            moved = true;
        }
        if count > 0 && pressed(Key::ArrowUp) {
            self.address.pick = Some(
                self.address
                    .pick
                    .map_or(count - 1, |p| (p + count - 1) % count),
            );
            moved = true;
        }
        // Tab fills in the chosen suggestion and carries on typing inside it.
        let complete = count > 0 && pressed(Key::Tab);
        if complete {
            let choice = self.address.suggestions[self.address.pick.unwrap_or(0)].clone();
            self.path_text = format!("{}\\", choice.target.display()).replace("\\\\\\", "\\\\");
        } else if moved && let Some(pick) = self.address.pick {
            self.path_text = self.address.suggestions[pick].target.display().to_string();
            // Arrowing through the list shouldn't change the list.
            self.address.made_for = Some(self.path_text.clone());
        }

        let id = address_id();
        // Pasted text is tidied, and copied files paste as their path.
        ctx.input_mut(|i| {
            for event in &mut i.events {
                if let egui::Event::Paste(text) = event {
                    *text = clean_pasted(text);
                }
            }
            // The UI library keeps Ctrl+V going down to itself and says nothing
            // when it finds files rather than text: the key coming up is all
            // there is. Text has already been pasted by then.
            let asked = i.events.iter().any(|e| {
                matches!(e, egui::Event::Key { key: Key::V, pressed: false, modifiers, .. }
                    if modifiers.command && !modifiers.shift)
            });
            if asked
                && tern_win::clipboard::text().is_none_or(|t| t.is_empty())
                && let Some(address) = clipboard_address()
            {
                i.events.push(egui::Event::Paste(address));
            }
        });
        let edit = egui::TextEdit::singleline(&mut self.path_text)
            .id(id)
            .lock_focus(true)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .align(egui::Align2::LEFT_CENTER)
            .min_size(inner.size())
            .desired_width(inner.width());
        let edit = bar.put(inner, edit);
        edit.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Address"));
        let first = std::mem::take(&mut self.focus_path);
        if first {
            edit.request_focus();
        }
        // A click on the text puts the cursor there; on the space after it,
        // the whole address is selected.
        let past_text = !first
            && edit.clicked()
            && edit.interact_pointer_pos().is_some_and(|at| {
                let font = egui::FontId::proportional(14.0);
                let shown =
                    bar.painter()
                        .layout_no_wrap(self.path_text.clone(), font, Color32::WHITE);
                at.x > inner.left() + shown.size().x + 4.0
            });
        if first || complete || moved || past_text {
            // The whole address on entry, ready to be typed over; the end after.
            let end = self.path_text.chars().count();
            let start = if first || past_text { 0 } else { end };
            let mut state = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(start),
                    egui::text::CCursor::new(end),
                )));
            state.store(&ctx, id);
        }
        if edit.secondary_clicked()
            && let Some(at) = ctx.input(|i| i.pointer.interact_pos())
        {
            self.edit_items(at, &ctx);
        }
        self.suggest(&ctx);

        let mut clicked = None;
        let mut over_list = false;
        if !self.address.suggestions.is_empty() {
            let p = palette(&ctx);
            let shown = egui::Area::new(egui::Id::unique("tern-suggestions"))
                .order(egui::Order::Foreground)
                .fixed_pos(outer.left_bottom() + vec2(0.0, 4.0))
                .show(&ctx, |ui| {
                    egui::Frame::new()
                        .fill(p.surface)
                        .stroke((1.0, p.line))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(4)
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for (n, choice) in self.address.suggestions.iter().enumerate() {
                                let size = vec2(outer.width() - 10.0, 26.0);
                                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                                let chosen = self.address.pick == Some(n);
                                highlight(ui, rect, &response, chosen, p);
                                let at = pos2(rect.left() + 10.0, rect.center().y);
                                text(ui, at, rect.width() - 16.0, &choice.label, 13.0, p.text);
                                response.widget_info(|| {
                                    WidgetInfo::labeled(Role::Button, true, &choice.label)
                                });
                                if response.clicked() {
                                    clicked = Some(choice.clone());
                                }
                            }
                        });
                });
            over_list = ctx.input(|i| {
                i.pointer
                    .latest_pos()
                    .is_some_and(|at| shown.response.rect.contains(at))
            });
        }
        if let Some(choice) = clicked {
            return self.accept(&choice, &ctx);
        }
        // The edit menu takes focus when clicked; the bar stays open for it.
        if edit.lost_focus()
            && !over_list
            && !(self.address.menu.is_some() && self.address.edit_menu)
        {
            let enter = ctx.input(|i| i.key_pressed(Key::Enter));
            self.editing_path = false;
            self.address.close();
            if enter {
                self.go_to_typed(&ctx);
            }
        }
    }

    /// The drop-down of folders beside a breadcrumb.
    fn crumb_menu(&mut self, at: Pos2, folder: PathBuf, ctx: &egui::Context) {
        let hidden = self.settings.show_hidden;
        self.address.menu = Some(Menu {
            at,
            items: Vec::new(),
            loading: Some(load(ctx.clone(), move || folders(&folder, "", hidden))),
        });
    }

    fn places_menu(&mut self, at: Pos2) {
        let mut items: Vec<(&'static str, String, Action)> = [
            (icon::HOME, "Home", HOME),
            (icon::PC, "This PC", PC),
            (icon::GALLERY, "Gallery", GALLERY),
            (icon::BIN, "Recycle Bin", BIN),
            (icon::NETWORK, "Network", NETWORK),
            (icon::SETTINGS, "Settings", SETTINGS),
        ]
        .into_iter()
        .map(|(symbol, label, to)| (symbol, label.to_owned(), Action::Go(to.into())))
        .collect();
        for drive in &self.drives {
            items.push((
                icon::DRIVE,
                drive.name.clone(),
                Action::Go(drive.path.clone()),
            ));
        }
        self.address.menu = Some(Menu {
            at,
            items,
            loading: None,
        });
    }

    /// The right-click menu while typing an address.
    fn edit_items(&mut self, at: Pos2, ctx: &egui::Context) {
        let selected = self.selected_text(ctx).is_some();
        let has_clip = clipboard_address().is_some();
        let mut items = Vec::new();
        if selected {
            items.push((icon::CUT, "Cut".to_owned(), Action::Cut));
            items.push((icon::COPY, "Copy".to_owned(), Action::CopySelected));
        }
        if has_clip {
            items.push((icon::PASTE, "Paste".to_owned(), Action::Paste));
            items.push((icon::OPEN, "Paste and go".to_owned(), Action::PasteAndGo));
        }
        items.push((icon::SELECT_ALL, "Select all".to_owned(), Action::SelectAll));
        self.address.edit_menu = true;
        self.address.menu = Some(Menu {
            at,
            items,
            loading: None,
        });
    }

    /// The selected range of the address, as character positions.
    fn selection(&self, ctx: &egui::Context) -> Option<(usize, usize)> {
        let range = egui::TextEdit::load_state(ctx, address_id())?
            .cursor
            .char_range()?;
        let (a, b) = (range.primary.index.0, range.secondary.index.0);
        (a != b).then(|| (a.min(b), a.max(b)))
    }

    fn selected_text(&self, ctx: &egui::Context) -> Option<String> {
        let (from, to) = self.selection(ctx)?;
        Some(self.path_text.chars().skip(from).take(to - from).collect())
    }

    /// Puts the cursor at a character position, or selects a range.
    fn place_cursor(&self, ctx: &egui::Context, from: usize, to: usize) {
        let id = address_id();
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(from),
                egui::text::CCursor::new(to),
            )));
        state.store(ctx, id);
    }

    /// Cut, copy, paste and select all on the address being typed.
    fn edit_action(&mut self, action: Action, ctx: &egui::Context) {
        let length = self.path_text.chars().count();
        let (from, to) = self.selection(ctx).unwrap_or_else(|| {
            // With nothing selected the cursor is the place to paste at.
            let at = egui::TextEdit::load_state(ctx, address_id())
                .and_then(|s| s.cursor.char_range())
                .map_or(length, |r| r.primary.index.0.min(length));
            (at, at)
        });
        let splice = |text: &str, with: &str| {
            let before: String = text.chars().take(from).collect();
            let after: String = text.chars().skip(to).collect();
            (
                format!("{before}{with}{after}"),
                before.chars().count() + with.chars().count(),
            )
        };
        match action {
            Action::Cut | Action::CopySelected => {
                if let Some(chosen) = self.selected_text(ctx) {
                    ctx.copy_text(chosen);
                    if matches!(action, Action::Cut) {
                        let (text, at) = splice(&self.path_text, "");
                        self.path_text = text;
                        self.place_cursor(ctx, at, at);
                    }
                }
            }
            Action::Paste | Action::PasteAndGo => {
                if let Some(address) = clipboard_address() {
                    if matches!(action, Action::PasteAndGo) {
                        self.path_text = address;
                        self.editing_path = false;
                        self.address.close();
                        return self.go_to_typed(ctx);
                    }
                    let (text, at) = splice(&self.path_text, &address);
                    self.path_text = text;
                    self.place_cursor(ctx, at, at);
                }
            }
            Action::SelectAll => self.place_cursor(ctx, 0, length),
            _ => {}
        }
    }

    fn context_items(&mut self, at: Pos2) {
        let shown = self
            .folder()
            .map_or_else(|| self.path_text.clone(), |f| f.display().to_string());
        let mut items = vec![
            (icon::COPY, "Copy address".to_owned(), Action::Copy(shown)),
            (icon::RENAME, "Edit address".to_owned(), Action::Edit),
            (
                icon::PANE,
                "Open in new tab".to_owned(),
                Action::NewTab(self.dir.clone()),
            ),
        ];
        if let Some(address) = clipboard_address() {
            items.insert(
                1,
                (
                    icon::PASTE,
                    "Paste and go".to_owned(),
                    Action::GoTyped(address),
                ),
            );
        }
        if let Some(folder) = self.folder() {
            items.push((
                icon::TERMINAL,
                "Open in Terminal".to_owned(),
                Action::Terminal(folder),
            ));
        }
        self.address.menu = Some(Menu {
            at,
            items,
            loading: None,
        });
    }

    fn show_menu(&mut self, ctx: &egui::Context) {
        let Some(menu) = &mut self.address.menu else {
            return;
        };
        if let Some(Ok(found)) = menu.loading.as_ref().map(Receiver::try_recv) {
            menu.items = found
                .into_iter()
                .map(|c| (icon::FOLDER, c.label, Action::Go(c.target)))
                .collect();
            menu.loading = None;
            if menu.items.is_empty() {
                self.address.menu = None;
                return;
            }
        }
        let p = palette(ctx);
        let mut chosen = None;
        let shown = egui::Area::new(egui::Id::unique("tern-address-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(menu.at)
            .constrain(true)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(p.surface)
                    .stroke((1.0, p.line))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(4)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if menu.loading.is_some() {
                            ui.spinner();
                        }
                        egui::ScrollArea::vertical()
                            .max_height(360.0)
                            .show(ui, |ui| {
                                for (symbol, label, action) in &menu.items {
                                    let size = vec2(240.0, 28.0);
                                    let (rect, response) =
                                        ui.allocate_exact_size(size, Sense::click());
                                    highlight(ui, rect, &response, false, p);
                                    let y = rect.center().y;
                                    glyph(ui, pos2(rect.left() + 16.0, y), symbol, 13.0, p.muted);
                                    let at = pos2(rect.left() + 34.0, y);
                                    text(ui, at, 196.0, label, 13.0, p.text);
                                    response.widget_info(|| {
                                        WidgetInfo::labeled(Role::Button, true, label)
                                    });
                                    if response.clicked() {
                                        chosen = Some(action.clone());
                                    }
                                }
                            });
                    });
            });
        let dismissed = ctx.input(|i| {
            i.key_pressed(Key::Escape)
                || (i.pointer.any_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|at| !shown.response.rect.contains(at)))
        });
        if chosen.is_some() || dismissed {
            self.address.edit_menu = false;
        }
        if let Some(action) = chosen {
            self.address.menu = None;
            match action {
                Action::Go(to) => self.go(to, ctx),
                Action::Copy(address) => ctx.copy_text(address),
                Action::Edit => self.edit_path(),
                Action::GoTyped(address) => {
                    self.path_text = address;
                    self.go_to_typed(ctx);
                }
                edit @ (Action::Cut
                | Action::CopySelected
                | Action::Paste
                | Action::PasteAndGo
                | Action::SelectAll) => {
                    self.edit_action(edit, ctx);
                    // Back into the box, with its selection kept.
                    if self.editing_path {
                        ctx.memory_mut(|m| m.request_focus(address_id()));
                    }
                }
                Action::NewTab(folder) => self.new_tab(folder, true, ctx),
                Action::Terminal(folder) => {
                    if let Err(err) = tern_win::shell::terminal(&folder) {
                        self.message = Some(format!("Could not open a terminal: {err}"));
                    }
                }
            }
        } else if dismissed {
            self.address.menu = None;
            if self.editing_path {
                ctx.memory_mut(|m| m.request_focus(address_id()));
            }
        }
    }

    pub fn address_bar(&mut self, ui: &mut Ui, width: f32) {
        let ctx = ui.ctx().clone();
        let p = palette(&ctx);
        let (rect, response) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), p.field);
        // The arrow at the end lists addresses used before.
        let end = Rect::from_min_max(pos2(rect.right() - 26.0, rect.top()), rect.max);
        let history = ui.interact(end, ui.scope_id().with("history"), Sense::click());
        highlight(ui, end, &history, false, p);
        glyph(ui, end.center(), icon::CHEVRON_DOWN, 10.0, p.muted);
        history.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Previous addresses"));
        let beside = end.translate(vec2(-end.width(), 0.0));
        let copy = ui.interact(beside, ui.scope_id().with("copy"), Sense::click());
        highlight(ui, beside, &copy, false, p);
        glyph(ui, beside.center(), icon::COPY, 12.0, p.muted);
        copy.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Copy this address"));
        if copy.on_hover_text("Copy this address").clicked() {
            let address = match self.folder() {
                Some(folder) if !self.editing_path => folder.display().to_string(),
                _ => self.path_text.clone(),
            };
            ctx.copy_text(address);
        }
        if self.editing_path {
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(8),
                (1.5, p.accent),
                egui::StrokeKind::Inside,
            );
        }
        let inner = Rect::from_min_max(rect.min + vec2(10.0, 2.0), rect.max - vec2(56.0, 2.0));
        let mut bar = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        bar.set_clip_rect(inner);
        if history.clicked() {
            self.show_history();
        }
        if self.editing_path {
            self.typing(ui, &mut bar, rect, inner);
        } else {
            self.breadcrumbs(&mut bar, &response);
            if response.clicked() {
                self.edit_path();
            }
            if response.secondary_clicked()
                && let Some(at) = ctx.input(|i| i.pointer.interact_pos())
            {
                self.context_items(at);
            }
        }
        self.show_menu(&ctx);
    }

    fn breadcrumbs(&mut self, bar: &mut Ui, background: &Response) {
        let ctx = bar.ctx().clone();
        let p = palette(&ctx);
        let under = |r: &Response| r.rect.left_bottom() + vec2(0.0, 6.0);
        bar.spacing_mut().item_spacing.x = 0.0;
        bar.spacing_mut().button_padding = vec2(6.0, 3.0);
        bar.spacing_mut().interact_size.y = 24.0;
        bar.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        // Jumps anywhere: drives and the other places.
        let places = bar.button(egui::RichText::new(icon::PC).color(p.muted));
        places.widget_info(|| WidgetInfo::labeled(Role::Button, true, "All places"));
        if places.clicked() {
            self.places_menu(under(&places));
        }
        let dir = self.dir.clone();
        let title = match self.page() {
            Page::Home => Some("Home"),
            Page::Gallery => Some("Gallery"),
            Page::Settings => Some("Settings"),
            Page::Search => Some("Search results"),
            Page::Pc => Some("This PC"),
            Page::Bin => Some("Recycle Bin"),
            Page::Network => Some("Network"),
            Page::Device => crate::special::device_parts(&dir).map(|(name, _)| name),
            Page::Server | Page::Zip | Page::Folder => None,
        };
        if let Some(title) = title {
            bar.label(title);
            return;
        }

        let mut parts: Vec<PathBuf> = dir.ancestors().map(PathBuf::from).collect();
        parts.reverse();
        parts.retain(|p| !p.as_os_str().is_empty() && p.as_os_str() != "\\\\");
        let name_of = |part: &Path| {
            part.file_name().map_or_else(
                || {
                    let whole = part.display().to_string();
                    whole.trim_end_matches('\\').to_owned()
                },
                |n| n.to_string_lossy().into_owned(),
            )
        };
        // Keep the drive and the last few folders, which is what people aim for.
        let room = ((bar.max_rect().width() / 130.0) as usize).clamp(1, 6);
        let hidden = parts.len().saturating_sub(room + 1);
        let mut target = None;
        let mut new_tab = None;
        for (i, part) in parts.iter().enumerate() {
            if i > 0 && i <= hidden {
                if i == 1 {
                    let more = bar.button(egui::RichText::new("…").color(p.muted));
                    more.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Hidden folders"));
                    if more.clicked() {
                        let items = parts[1..=hidden]
                            .iter()
                            .map(|f| (icon::FOLDER, name_of(f), Action::Go(f.clone())))
                            .collect();
                        self.address.menu = Some(Menu {
                            at: under(&more),
                            items,
                            loading: None,
                        });
                    }
                }
                continue;
            }
            let name = name_of(part);
            let crumb = bar.button(&name);
            let r = crumb.rect;
            self.zones.push(Zone {
                rect: [r.left(), r.top(), r.right(), r.bottom()],
                folder: part.clone(),
            });
            if crumb.clicked() {
                target = Some(part.clone());
            }
            if crumb.middle_clicked() {
                new_tab = Some(part.clone());
            }
            if crumb.secondary_clicked() {
                self.context_items(under(&crumb));
            }
            let chevron = egui::RichText::new(icon::CHEVRON_RIGHT)
                .size(9.0)
                .color(p.muted);
            bar.spacing_mut().button_padding = vec2(3.0, 3.0);
            let arrow = bar.button(chevron);
            bar.spacing_mut().button_padding = vec2(6.0, 3.0);
            arrow.widget_info(|| {
                WidgetInfo::labeled(Role::Button, true, format!("Folders in {name}"))
            });
            if arrow.clicked() {
                self.crumb_menu(under(&arrow), part.clone(), &ctx);
            }
        }
        if let Some(folder) = new_tab {
            self.new_tab(folder, false, &ctx);
        }
        if let Some(to) = target {
            self.go(to, &ctx);
        } else if background.double_clicked() {
            self.edit_path();
        }
    }
}
