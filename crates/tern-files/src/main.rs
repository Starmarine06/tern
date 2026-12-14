#![windows_subsystem = "windows"]

mod actions;
mod context;
mod icons;
mod input;
mod list;
mod pages;
mod places;
mod preview;
mod search;
mod settings;
mod tabs;
#[cfg(test)]
mod tests;
mod view;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui;
use notify::Watcher;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tern_core::{Entry, Selection, SortBy};
use tern_win::{dnd, thumbs};

use actions::{Done, History, Progress};
use places::{Drive, Place};
use settings::Settings;

/// Pages that aren't folders are held in the same history as paths that can't
/// exist on disk.
const HOME: &str = "::home";
const GALLERY: &str = "::gallery";
const SETTINGS: &str = "::settings";

type Listing = (std::io::Result<Vec<Entry>>, Duration);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Folder,
    Home,
    Gallery,
    Settings,
    /// The shares of a `\\\\server`.
    Server,
    /// Results for what is typed in the search box.
    Search,
}

struct Renaming {
    index: usize,
    text: String,
    focus: bool,
}

/// A thumbnail, and the file time it was made from.
type Picture = (Option<SystemTime>, Option<egui::TextureHandle>);

struct Files {
    tabs: Vec<tabs::Tab>,
    active: usize,
    next_tab: u64,
    closed: Vec<tabs::Tab>,
    /// One file of each type, whose icon stands for the rest.
    icon_samples: HashMap<String, PathBuf>,
    dir: PathBuf,
    path_text: String,
    editing_path: bool,
    focus_path: bool,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    entries: Vec<Entry>,
    shown: Vec<usize>,
    query: String,
    searcher: search::Searcher,
    sort_by: SortBy,
    ascending: bool,
    selection: Selection,
    scroll_to_selected: bool,
    loading: Option<Receiver<Listing>>,
    failed: bool,
    /// Replaces the item summary in the status bar, for errors.
    message: Option<String>,
    timing: String,
    places: Vec<Place>,
    drives: Vec<Drive>,
    drives_loading: Option<Receiver<Vec<Drive>>>,

    settings: Settings,
    /// Where settings are saved; the tests use none.
    settings_file: Option<PathBuf>,
    renaming: Option<Renaming>,
    /// Names to select once the next listing arrives.
    select_after: Vec<String>,
    /// Start renaming the selected item once it is listed, as after "New folder".
    rename_after: bool,
    /// Cut items are drawn faded until pasted.
    cut: HashSet<PathBuf>,
    /// The window that owns Windows' progress and confirmation dialogs.
    owner: isize,
    /// Suppresses those dialogs; only the tests set it.
    quiet: bool,
    jobs: (Sender<Done>, Receiver<Done>),
    busy: usize,
    history: History,
    /// Set while the fast copier runs, for the progress bar.
    progress: Option<Arc<Progress>>,
    shell_menu: Option<tern_win::menu::Menu>,
    popup: Option<context::Popup>,
    watcher: Option<notify::RecommendedWatcher>,
    changed: Arc<AtomicBool>,
    refreshed: Instant,
    /// Letters typed to jump to a name, and when the last one arrived.
    typed: (String, Instant),
    modifiers_before: egui::Modifiers,
    /// The selection rectangle being dragged.
    band: Option<list::Band>,
    /// What the last drag took with it.
    dragged: Vec<PathBuf>,
    /// Folders drawn this frame, offered to drag and drop.
    zones: Vec<dnd::Zone>,
    board: dnd::Shared,
    thumbs: thumbs::Thumbs,
    pictures: HashMap<thumbs::Key, Picture>,
    text_preview: preview::Text,
    /// Hosts document and video previews; none without a real window.
    previewer: Option<tern_win::previewer::Previewer>,
    live: preview::Live,
}

impl Files {
    fn new(
        dir: PathBuf,
        settings: Settings,
        settings_file: Option<PathBuf>,
        ctx: &egui::Context,
    ) -> Self {
        let wake = ctx.clone();
        let index_file = settings_file.as_ref().and_then(|_| {
            let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
            Some(local.join("Tern\\index.bin"))
        });
        let mut app = Self {
            tabs: vec![tabs::Tab::new(0, dir.clone())],
            active: 0,
            next_tab: 1,
            closed: Vec::new(),
            icon_samples: HashMap::new(),
            path_text: String::new(),
            editing_path: false,
            focus_path: false,
            dir: dir.clone(),
            back: Vec::new(),
            forward: Vec::new(),
            entries: Vec::new(),
            shown: Vec::new(),
            query: String::new(),
            searcher: search::Searcher::new(places::fixed_roots(), index_file),
            sort_by: [SortBy::Name, SortBy::Size, SortBy::Modified][settings.sort],
            ascending: settings.ascending,
            selection: Selection::default(),
            scroll_to_selected: false,
            loading: None,
            failed: false,
            message: None,
            timing: String::new(),
            places: places::folders(),
            drives: Vec::new(),
            drives_loading: None,
            settings,
            settings_file,
            renaming: None,
            select_after: Vec::new(),
            rename_after: false,
            cut: HashSet::new(),
            owner: 0,
            quiet: false,
            jobs: channel(),
            busy: 0,
            history: History::default(),
            progress: None,
            shell_menu: tern_win::menu::Menu::new(),
            popup: None,
            watcher: None,
            changed: Arc::default(),
            refreshed: Instant::now(),
            typed: (String::new(), Instant::now()),
            modifiers_before: egui::Modifiers::NONE,
            band: None,
            dragged: Vec::new(),
            zones: Vec::new(),
            board: dnd::Shared::default(),
            thumbs: thumbs::Thumbs::new(move || wake.request_repaint()),
            pictures: HashMap::new(),
            text_preview: preview::Text::default(),
            previewer: None,
            live: preview::Live::default(),
        };
        app.load_drives(ctx);
        app.load(dir, ctx);
        app
    }

    fn page(&self) -> Page {
        if tern_core::search::Query::parse(&self.query).is_some() {
            return Page::Search;
        }
        match self.dir.to_str() {
            Some(HOME) => Page::Home,
            Some(GALLERY) => Page::Gallery,
            Some(SETTINGS) => Page::Settings,
            _ if tern_win::network::server_of(&self.dir).is_some() => Page::Server,
            _ => Page::Folder,
        }
    }

    /// The folder on screen, if it is one. Paste and "New" need this.
    fn folder(&self) -> Option<PathBuf> {
        (self.page() == Page::Folder).then(|| self.dir.clone())
    }

    /// Lists the drives in the background, updating as network ones answer.
    fn load_drives(&mut self, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            places::drives(|list| {
                // Fails only if a newer listing replaced this one.
                let _ = tx.send(list);
                ctx.request_repaint();
            });
        });
        self.drives_loading = Some(rx);
    }

    /// Reads the page on another thread so a slow drive never freezes the window.
    fn read(&mut self, ctx: &egui::Context) {
        if self.page() == Page::Search {
            return self.run_search(ctx);
        }
        let (tx, rx) = channel();
        let (target, page, ctx2) = (self.dir.clone(), self.page(), ctx.clone());
        std::thread::spawn(move || {
            let start = Instant::now();
            let result = match page {
                Page::Folder => tern_core::list_dir(&target),
                Page::Home => Ok(tern_win::shell::recent(30)
                    .iter()
                    .filter_map(|p| tern_core::entry_for(p))
                    .collect()),
                Page::Gallery => Ok(dirs::picture_dir()
                    .map(|root| tern_core::media(&root, 5000))
                    .unwrap_or_default()),
                Page::Server => tern_win::network::server_of(&target)
                    .map_or_else(
                        || Ok(Vec::new()),
                        |server| tern_win::network::shares(&server),
                    )
                    .map(|found| found.iter().map(|s| tern_core::share_entry(s)).collect()),
                // Searches run elsewhere.
                Page::Settings | Page::Search => Ok(Vec::new()),
            };
            // Fails only if the user already moved on to another folder.
            let _ = tx.send((result, start.elapsed()));
            ctx2.request_repaint();
        });
        self.loading = Some(rx);
    }

    /// Shows a different folder or page.
    fn load(&mut self, dir: PathBuf, ctx: &egui::Context) {
        self.path_text = dir.display().to_string();
        self.dir = dir;
        self.entries.clear();
        self.shown.clear();
        self.selection.clear();
        self.select_after.clear();
        self.rename_after = false;
        self.renaming = None;
        self.popup = None;
        self.band = None;
        self.query.clear();
        self.searcher.stop();
        self.typed.0.clear();
        self.editing_path = false;
        self.failed = false;
        self.message = None;
        self.timing.clear();
        self.watch(ctx);
        self.read(ctx);
    }

    /// Rereads the current page, keeping the selection.
    fn refresh(&mut self, ctx: &egui::Context) {
        if self.select_after.is_empty() {
            self.select_after = self
                .selection
                .iter()
                .filter_map(|i| self.entries.get(i).map(|e| e.name.clone()))
                .collect();
        }
        self.refreshed = Instant::now();
        self.read(ctx);
    }

    /// Notices changes made by other programs, as Explorer does.
    fn watch(&mut self, ctx: &egui::Context) {
        let changed = Arc::new(AtomicBool::new(false));
        let (flag, ctx2) = (changed.clone(), ctx.clone());
        let folder = self.folder();
        let watcher = folder.and_then(|folder| {
            let mut watcher = notify::recommended_watcher(move |_| {
                flag.store(true, Ordering::Relaxed);
                ctx2.request_repaint();
            })
            .ok()?;
            // Some network and virtual folders can't be watched; F5 still works there.
            watcher
                .watch(&folder, notify::RecursiveMode::NonRecursive)
                .ok()?;
            Some(watcher)
        });
        self.watcher = watcher;
        self.changed = changed;
    }

    fn go(&mut self, dir: PathBuf, ctx: &egui::Context) {
        if dir != self.dir {
            self.back.push(self.dir.clone());
            self.forward.clear();
        }
        self.load(dir, ctx);
    }

    fn go_back(&mut self, ctx: &egui::Context) {
        if let Some(dir) = self.back.pop() {
            self.forward.push(self.dir.clone());
            self.load(dir, ctx);
        }
    }

    fn go_forward(&mut self, ctx: &egui::Context) {
        if let Some(dir) = self.forward.pop() {
            self.back.push(self.dir.clone());
            self.load(dir, ctx);
        }
    }

    fn up(&mut self, ctx: &egui::Context) {
        let Some(folder) = self.folder() else { return };
        if let Some(parent) = folder.parent().map(Path::to_path_buf) {
            // Leaves the folder we came from selected.
            let from = folder.file_name().map(|n| n.to_string_lossy().into_owned());
            self.go(parent, ctx);
            self.select_after.extend(from);
        }
    }

    fn edit_path(&mut self) {
        self.path_text = self
            .folder()
            .map(|f| f.display().to_string())
            .unwrap_or_default();
        self.editing_path = true;
        self.focus_path = true;
    }

    fn go_to_typed(&mut self, ctx: &egui::Context) {
        let typed = tern_core::expand(self.path_text.trim().trim_matches('"'));
        let target = if typed.to_lowercase().starts_with("shell:") {
            tern_win::shell::resolve(&typed).unwrap_or_else(|| typed.clone().into())
        } else {
            PathBuf::from(typed)
        };
        // Checking a server can take a while, so a network path is simply opened.
        if target.to_string_lossy().starts_with("\\\\") || target.is_dir() {
            self.go(target, ctx);
        } else {
            self.message = Some(format!("Not a folder: {}", target.display()));
        }
    }

    fn open(&mut self, index: usize, ctx: &egui::Context) {
        let Some(entry) = self.entries.get(index) else {
            return;
        };
        let path = self.dir.join(&entry.name);
        if entry.is_dir {
            self.go(path, ctx);
        } else if let Err(err) = open::that_detached(&path) {
            self.message = Some(format!("Could not open {}: {err}", path.display()));
        }
    }

    fn refresh_view(&mut self) {
        self.message = None;
        let hidden = self.settings.show_hidden;
        // Search has already applied the setting.
        let hidden = hidden || self.page() == Page::Search;
        self.shown = tern_core::visible(&self.entries, hidden);
        self.selection.retain(&self.shown);
    }

    fn resort(&mut self) {
        let chosen: Vec<String> = self
            .selection
            .iter()
            .map(|i| self.entries[i].name.clone())
            .collect();
        tern_core::sort(&mut self.entries, self.sort_by, self.ascending);
        self.select_names(&chosen);
        self.refresh_view();
    }

    fn remember_sort(&mut self) {
        self.settings.sort = match self.sort_by {
            SortBy::Name => 0,
            SortBy::Size => 1,
            SortBy::Modified => 2,
        };
        self.settings.ascending = self.ascending;
        self.save_settings();
    }

    fn select_names(&mut self, names: &[String]) {
        let names: HashSet<&str> = names.iter().map(String::as_str).collect();
        let found = (0..self.entries.len()).filter(|&i| names.contains(&*self.entries[i].name));
        self.selection.set(found);
    }

    /// Applies the look chosen in Settings.
    fn apply_look(&self, ctx: &egui::Context) {
        let accent = tern_ui::ACCENTS
            .get(self.settings.accent)
            .map(|a| a.1)
            .or_else(tern_win::shell::accent)
            .unwrap_or(tern_ui::ACCENTS[0].1);
        let black = self.settings.black;
        tern_ui::set_look(ctx, tern_ui::Look { accent, black });
        ctx.set_theme(self.settings.theme);
        ctx.set_zoom_factor(self.settings.zoom as f32 / 100.0);
    }

    fn remember_window(&mut self, ctx: &egui::Context) {
        let (closing, size) = ctx.input(|i| {
            let view = i.viewport();
            let maximised = view.maximized.unwrap_or(false);
            (
                view.close_requested(),
                view.inner_rect.filter(|_| !maximised).map(|r| r.size()),
            )
        });
        if closing && let Some(size) = size {
            let zoom = self.settings.zoom as f32 / 100.0;
            self.settings.window = ((size.x * zoom) as u32, (size.y * zoom) as u32);
            self.save_settings();
        }
    }

    fn save_settings(&mut self) {
        if let Some(file) = &self.settings_file
            && let Err(err) = self.settings.save(file)
        {
            self.message = Some(format!("Could not save settings: {err}"));
        }
    }

    fn receive(&mut self, ctx: &egui::Context) {
        while let Some(Ok(drives)) = self.drives_loading.as_ref().map(Receiver::try_recv) {
            self.drives = drives;
        }
        self.receive_jobs(ctx);
        self.receive_drops(ctx);
        self.receive_search(ctx);
        self.receive_listing();
        self.receive_pictures(ctx);

        // Indices change on reload, so wait while a rename box or a drag is open.
        let settled = self.loading.is_none() && self.renaming.is_none() && self.band.is_none();
        if settled && self.changed.load(Ordering::Relaxed) {
            let wait = Duration::from_millis(300).saturating_sub(self.refreshed.elapsed());
            if wait.is_zero() {
                self.changed.store(false, Ordering::Relaxed);
                self.refresh(ctx);
            } else {
                ctx.request_repaint_after(wait);
            }
        }
    }

    fn receive_listing(&mut self) {
        let Some(Ok((result, took))) = self.loading.as_ref().map(Receiver::try_recv) else {
            return;
        };
        self.loading = None;
        match result {
            Ok(mut entries) => {
                // Home and Gallery arrive already in their own order, newest first.
                if self.page() == Page::Folder {
                    self.timing = format!("listed in {:.1} ms", took.as_secs_f64() * 1000.0);
                    tern_core::sort(&mut entries, self.sort_by, self.ascending);
                }
                self.entries = entries;
                self.failed = false;
                let wanted = std::mem::take(&mut self.select_after);
                self.select_names(&wanted);
                let message = self.message.take();
                self.refresh_view();
                // An error from a file operation outlives the reload that follows it.
                self.message = message;
                if !wanted.is_empty() && !self.selection.is_empty() {
                    self.scroll_to_selected = true;
                    if std::mem::take(&mut self.rename_after) {
                        self.start_rename();
                    }
                }
            }
            Err(err) => {
                self.failed = true;
                self.entries.clear();
                self.shown.clear();
                self.selection.clear();
                self.message = Some(format!("Could not read this folder: {err}"));
            }
        }
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let p = tern_ui::palette(&ctx);
        self.zones.clear();
        self.receive(&ctx);
        self.shortcuts(&ctx);
        let bar = |fill, x, y| {
            egui::Frame::new()
                .fill(fill)
                .inner_margin(egui::Margin::symmetric(x, y))
        };
        egui::Panel::top("toolbar")
            .show_separator_line(false)
            .frame(bar(p.surface, 8, 8))
            .show(ui, |ui| {
                self.tab_strip(ui);
                self.toolbar(ui);
                self.command_bar(ui);
            });
        egui::Panel::bottom("status")
            .show_separator_line(false)
            .frame(bar(p.surface, 14, 2))
            .show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("places")
            .exact_size(190.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(bar(p.surface, 8, 8))
            .show(ui, |ui| self.sidebar(ui));
        // The pane gives way first when the window is narrow.
        if self.settings.preview && self.page() != Page::Settings && ui.available_width() > 640.0 {
            let widest = (ui.available_width() - 360.0).max(240.0);
            let shown = egui::Panel::right("preview")
                .default_size(self.settings.preview_width as f32)
                .size_range(240.0..=widest)
                .resizable(true)
                .show_separator_line(false)
                .frame(bar(p.surface, 14, 10))
                .show(ui, |ui| self.preview_pane(ui));
            // Saved once the drag ends, not on every frame of it.
            let width = shown.response.rect.width().round() as u32;
            let settled = !ctx.input(|i| i.pointer.any_down());
            if settled && width.abs_diff(self.settings.preview_width) > 2 {
                self.settings.preview_width = width;
                self.save_settings();
            }
        }
        egui::CentralPanel::default_margins()
            .frame(bar(p.window, 8, 4))
            .show(ui, |ui| match self.page() {
                Page::Folder | Page::Server => self.folder_page(ui),
                Page::Home => self.home_page(ui),
                Page::Gallery => self.gallery_page(ui),
                Page::Settings => self.settings_page(ui),
                Page::Search => self.search_page(ui),
            });
        self.context_popup(&ctx);
        self.sync_previews(&ctx);
        self.publish_zones(&ctx);
        self.remember_window(&ctx);
    }
}

impl eframe::App for Files {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

/// A folder Windows passed us. Quoting a drive root, `"C:\"`, arrives as `C:"`.
fn folder_argument(arg: std::ffi::OsString) -> PathBuf {
    match arg.to_str().and_then(|a| a.strip_suffix('"')) {
        Some(drive) => format!("{drive}\\").into(),
        None => arg.into(),
    }
}

fn main() -> eframe::Result {
    // Recovery switches, so Explorer can be put back without opening a window.
    if let Some(arg) = std::env::args().nth(1) {
        let done = match arg.as_str() {
            "--make-default" => Some(tern_win::defaults::enable().map(drop)),
            "--restore-explorer" => Some(tern_win::defaults::Takeover::default().turn_off()),
            _ => None,
        };
        if let Some(result) = done {
            std::process::exit(i32::from(result.is_err()));
        }
    }
    let settings_file = settings::default_file();
    let mut settings = settings_file
        .as_deref()
        .map(Settings::load)
        .unwrap_or_default();
    let mut start = None;
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--light") => settings.theme = egui::ThemePreference::Light,
            Some("--dark") => settings.theme = egui::ThemePreference::Dark,
            // A folder on the command line is how Windows will hand folders to us later.
            _ => start = Some(folder_argument(arg)),
        }
    }
    let start = start.unwrap_or_else(|| match dirs::home_dir() {
        Some(home) if !settings.start_home => home,
        _ => HOME.into(),
    });
    // A file opens its folder with the file selected.
    let mut chosen = None;
    let start = match (start.is_file(), start.parent(), start.file_name()) {
        (true, Some(folder), Some(name)) => {
            chosen = Some(name.to_string_lossy().into_owned());
            folder.to_path_buf()
        }
        _ => start,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([settings.window.0 as f32, settings.window.1 as f32])
            .with_min_inner_size([640.0, 360.0])
            // Our own drop target replaces the toolkit's, which can't move files.
            .with_drag_and_drop(false)
            .with_icon(tern_ui::app_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "Tern",
        options,
        Box::new(move |cc| {
            tern_ui::install(&cc.egui_ctx);
            let mut files = Files::new(start, settings, settings_file, &cc.egui_ctx);
            files.apply_look(&cc.egui_ctx);
            files.select_after.extend(chosen);
            if let Ok(RawWindowHandle::Win32(window)) = cc.window_handle().map(|h| h.as_raw()) {
                files.owner = window.hwnd.get();
                let redraw = cc.egui_ctx.clone();
                files.previewer = tern_win::previewer::Previewer::new(files.owner, move || {
                    redraw.request_repaint();
                });
                let wake = cc.egui_ctx.clone();
                let board = files.board.clone();
                if let Err(err) = dnd::register(files.owner, board, move || wake.request_repaint())
                {
                    files.message = Some(format!("Drag and drop is off: {}", err.message()));
                }
            }
            Ok(Box::new(files))
        }),
    )
}
