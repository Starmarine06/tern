#![windows_subsystem = "windows"]

mod actions;
mod address;
mod context;
mod dialogs;
mod grid;
mod group;
mod icons;
mod input;
mod inside;
mod list;
mod pages;
mod peek;
mod places;
mod preview;
mod reveal;
mod search;
mod settings;
mod special;
mod tabs;
#[cfg(test)]
mod tests;
mod view;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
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
const PC: &str = "::pc";
const BIN: &str = "::bin";
const NETWORK: &str = "::net";

type Listing = (
    std::io::Result<Vec<Entry>>,
    Duration,
    HashMap<String, special::Label>,
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Folder,
    Home,
    Gallery,
    Settings,
    /// The shares of a `\\\\server`.
    Server,
    /// This PC: folders and drives.
    Pc,
    /// The Recycle Bin.
    Bin,
    /// Inside a zip file, which is read only.
    Zip,
    /// Computers on the network.
    Network,
    /// A folder on a phone or camera.
    Device,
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
    /// Phones and cameras, listed in the sidebar while plugged in.
    devices: Vec<tern_win::namespace::Item>,
    devices_loading: Option<Receiver<Vec<tern_win::namespace::Item>>>,
    /// Free space may have changed; reread when a moment has passed.
    drives_stale: bool,
    drives_read: Instant,
    /// When the refresh button last started turning.
    spun: Option<Instant>,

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
    /// The parts of the tab row that act as a title bar.
    chrome: tern_win::chrome::Shared,
    /// Frames left before the window is told to redo its frame.
    settle_frame: u8,
    thumbs: thumbs::Thumbs,
    pictures: HashMap<thumbs::Key, Picture>,
    text_preview: preview::Text,
    look: inside::Look,
    /// The quick look, while it is open.
    peek: Option<peek::Peek>,
    /// The archive and folder within it, when looking inside a zip.
    zip: Option<(PathBuf, String)>,
    /// Real names for Recycle Bin entries.
    labels: HashMap<String, special::Label>,
    /// How many items a grid row holds, for the arrow keys.
    columns_across: usize,
    /// A right-button drag waiting for the user to say what to do.
    asking: Option<dnd::Dropped>,
    /// The folder under a drag, and since when.
    springing: Option<(PathBuf, Instant)>,
    /// Files copied from a phone, which the clipboard can't describe.
    device_clip: Vec<PathBuf>,
    address: address::Address,
    dialog: Option<dialogs::Dialog>,
    /// Where a zip taken out of another zip really lives.
    outer: HashMap<PathBuf, PathBuf>,
    /// Where the pointer last was during a drag.
    drop_point: Option<egui::Pos2>,
    /// Hosts document and video previews; none without a real window.
    previewer: Option<tern_win::previewer::Previewer>,
    live: preview::Live,
    reveal: reveal::Reveal,
    /// The date headings of the list, when it is grouped.
    headers: Vec<group::Header>,
    /// Headings closed by hand, until another folder is opened.
    folded: HashSet<group::Group>,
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
            devices: Vec::new(),
            devices_loading: None,
            drives_stale: false,
            drives_read: Instant::now(),
            spun: None,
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
            chrome: Default::default(),
            settle_frame: 0,
            thumbs: thumbs::Thumbs::new(move || wake.request_repaint()),
            pictures: HashMap::new(),
            text_preview: preview::Text::default(),
            look: Default::default(),
            peek: None,
            zip: None,
            labels: HashMap::new(),
            columns_across: 1,
            asking: None,
            springing: None,
            device_clip: Vec::new(),
            address: Default::default(),
            dialog: None,
            outer: HashMap::new(),
            drop_point: None,
            previewer: None,
            live: preview::Live::default(),
            reveal: reveal::Reveal::default(),
            headers: Vec::new(),
            folded: HashSet::new(),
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
            Some(PC) => Page::Pc,
            Some(BIN) => Page::Bin,
            Some(NETWORK) => Page::Network,
            _ if special::device_parts(&self.dir).is_some() => Page::Device,
            _ if self.zip.is_some() => Page::Zip,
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
        let (found, devices) = channel();
        self.devices_loading = Some(devices);
        let wake = ctx.clone();
        std::thread::spawn(move || {
            // Fails only if a newer listing replaced this one.
            let _ = found.send(tern_win::namespace::devices());
            wake.request_repaint();
        });
        std::thread::spawn(move || {
            places::drives(|list| {
                // Fails only if a newer listing replaced this one.
                let _ = tx.send(list);
                ctx.request_repaint();
            });
        });
        self.drives_loading = Some(rx);
        self.drives_stale = false;
        self.drives_read = Instant::now();
    }

    /// Reads the page on another thread so a slow drive never freezes the window.
    fn read(&mut self, ctx: &egui::Context) {
        if self.page() == Page::Search {
            return self.run_search(ctx);
        }
        let (tx, rx) = channel();
        let zip = self.zip.clone();
        let (target, page, ctx2) = (self.dir.clone(), self.page(), ctx.clone());
        std::thread::spawn(move || {
            let start = Instant::now();
            let mut labels = HashMap::new();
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
                Page::Pc => {
                    let (entries, found) = special::shell_entries(tern_win::namespace::devices());
                    labels = found;
                    Ok(entries)
                }
                Page::Network => tern_win::namespace::computers()
                    .map(|items| {
                        let (entries, found) = special::shell_entries(items);
                        labels = found;
                        entries
                    })
                    .map_err(|e| std::io::Error::other(e.message())),
                Page::Device => match special::device_parts(&target) {
                    Some((_, parsing)) => tern_win::namespace::list(parsing)
                        .map(|items| {
                            let (entries, found) = special::shell_entries(items);
                            labels = found;
                            entries
                        })
                        .map_err(|e| std::io::Error::other(e.message())),
                    None => Ok(Vec::new()),
                },
                Page::Bin => {
                    let (entries, found) = special::recycled();
                    labels = found;
                    Ok(entries)
                }
                Page::Zip => match &zip {
                    Some((archive, folder)) => tern_core::archive::list(archive, folder),
                    None => Ok(Vec::new()),
                },
            };
            // Fails only if the user already moved on to another folder.
            let _ = tx.send((result, start.elapsed(), labels));
            ctx2.request_repaint();
        });
        self.loading = Some(rx);
    }

    /// Shows a different folder or page.
    fn load(&mut self, dir: PathBuf, ctx: &egui::Context) {
        self.drives_stale = true;
        self.path_text = dir.display().to_string();
        self.zip = tern_core::archive::split(&dir);
        self.labels.clear();
        self.asking = None;
        self.dir = dir;
        self.address.close();
        self.recall_view();
        self.entries.clear();
        self.shown.clear();
        self.headers.clear();
        self.folded.clear();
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
        self.drives_stale = true;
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
        if !matches!(self.page(), Page::Folder | Page::Zip | Page::Server) {
            return;
        }
        let folder = self.dir.clone();
        if let Some(outer) = self.outer.get(&folder).cloned() {
            return self.go(outer, ctx);
        }
        if let Some(parent) = folder.parent().filter(|p| !p.as_os_str().is_empty()) {
            // Leaves the folder we came from selected.
            let from = folder.file_name().map(|n| n.to_string_lossy().into_owned());
            self.go(parent.to_path_buf(), ctx);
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

    /// What the address bar does with Enter: go there, or else run it.
    fn go_to_typed(&mut self, ctx: &egui::Context) {
        let mut typed = tern_core::expand(self.path_text.trim());
        // A path written with forward slashes, rather than a command's switches.
        let looks_like_path = typed.get(1..3) == Some(":/") || typed.starts_with("//");
        if looks_like_path {
            typed = typed.replace('/', "\\");
        }
        if typed.is_empty() {
            return;
        }
        let bare = typed.trim_matches('"');
        let page = match bare.to_lowercase().as_str() {
            "home" => Some(HOME),
            "this pc" => Some(PC),
            "recycle bin" => Some(BIN),
            "gallery" => Some(GALLERY),
            "settings" => Some(SETTINGS),
            _ => None,
        };
        if let Some(page) = page {
            return self.go(page.into(), ctx);
        }
        let folder = self.folder();
        let target = if bare.to_lowercase().starts_with("shell:") {
            tern_win::shell::resolve(bare).unwrap_or_else(|| bare.into())
        } else {
            // Names typed on their own are looked for in the current folder.
            match &folder {
                Some(here) if !bare.is_empty() => here.join(bare),
                _ => bare.into(),
            }
        };
        // Checking a server can take a while, so a network path is simply opened.
        let network = bare.starts_with("\\\\");
        if network || target.is_dir() || tern_core::archive::split(&target).is_some() {
            self.remember_typed(&typed);
            return self.go(target, ctx);
        }
        match tern_win::shell::run(self.owner, &typed, folder.as_deref()) {
            Ok(()) => self.remember_typed(&typed),
            Err(err) => {
                self.message = Some(format!("Could not run \"{typed}\": {}", err.message()));
            }
        }
    }

    fn open(&mut self, index: usize, ctx: &egui::Context) {
        if self.open_special(index, ctx) {
            return;
        }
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
        self.headers.clear();
        if self.grouping() {
            let oldest_first = self.sort_by == SortBy::Modified && self.ascending;
            let group = |i: usize| group::of(self.entries[i].modified);
            (self.shown, self.headers) =
                group::arrange(&self.shown, group, oldest_first, &self.folded);
        }
        self.selection.retain(&self.shown);
    }

    /// Whether the list on screen is under date headings.
    fn grouping(&self) -> bool {
        self.settings.view == 0
            && self.page() == Page::Folder
            && self.settings.is_grouped(&self.dir)
    }

    fn toggle_group(&mut self) {
        let on = !self.settings.is_grouped(&self.dir);
        self.settings.set_grouped(self.dir.clone(), on);
        self.folded.clear();
        self.save_settings();
        // Puts the items back in their plain order first.
        self.resort();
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

    /// Holding a drag over a folder opens it, as in Explorer.
    fn spring_open(&mut self, ctx: &egui::Context) {
        let over = self
            .board
            .lock()
            .ok()
            .and_then(|b| b.hover.as_ref().map(|z| z.folder.clone()))
            .filter(|folder| *folder != self.dir);
        let Some(over) = over else {
            self.springing = None;
            return;
        };
        match &self.springing {
            Some((folder, since)) if *folder == over => {
                let wait = Duration::from_millis(900).saturating_sub(since.elapsed());
                if wait.is_zero() {
                    self.springing = None;
                    self.go(over, ctx);
                } else {
                    ctx.request_repaint_after(wait);
                }
            }
            _ => {
                self.springing = Some((over, Instant::now()));
                ctx.request_repaint_after(Duration::from_millis(900));
            }
        }
    }

    /// Applies the view and sort this folder was last shown with.
    fn recall_view(&mut self) {
        let remembered = self.settings.remembered(&self.dir);
        // A grouped folder not yet sorted by hand lists the newest first.
        let (sort, ascending) = if self.settings.is_grouped(&self.dir) {
            (2, false)
        } else {
            (self.settings.sort, self.settings.ascending)
        };
        let (view, sort, ascending) = remembered
            .map_or((self.settings.default_view, sort, ascending), |r| {
                (r.view, r.sort, r.ascending)
            });
        self.settings.view = view;
        self.sort_by = [SortBy::Name, SortBy::Size, SortBy::Modified][sort];
        self.ascending = ascending;
    }

    fn remember_view(&mut self) {
        if self.page() == Page::Folder {
            let entry = settings::Remembered {
                folder: self.dir.clone(),
                view: self.settings.view,
                sort: match self.sort_by {
                    SortBy::Name => 0,
                    SortBy::Size => 1,
                    SortBy::Modified => 2,
                },
                ascending: self.ascending,
            };
            self.settings.remember(entry);
        }
        self.save_settings();
    }

    fn set_view(&mut self, view: usize) {
        self.settings.view = view;
        self.remember_view();
        // Only the list is grouped.
        if self.page() == Page::Folder {
            self.resort();
        }
    }

    /// Makes the view on screen the one every folder opens with.
    fn view_everywhere(&mut self) {
        self.settings.default_view = self.settings.view;
        self.settings.folders.clear();
        self.save_settings();
    }

    fn remember_sort(&mut self) {
        // In a folder the sort belongs to that folder alone.
        if self.page() != Page::Folder {
            self.settings.sort = match self.sort_by {
                SortBy::Name => 0,
                SortBy::Size => 1,
                SortBy::Modified => 2,
            };
            self.settings.ascending = self.ascending;
        }
        self.remember_view();
    }

    fn select_names(&mut self, names: &[String]) {
        let names: HashSet<&str> = names.iter().map(String::as_str).collect();
        let found = (0..self.entries.len()).filter(|&i| names.contains(&*self.entries[i].name));
        self.selection.set(found);
    }

    /// Puts on a theme that has just been changed on the dock.
    fn follow_theme(&self, ctx: &egui::Context) {
        if THEME_CHANGED.swap(false, Ordering::Relaxed) && self.settings.follow_dock {
            self.apply_look(ctx);
            ctx.request_repaint();
        }
    }

    /// Applies the look chosen in Settings.
    fn apply_look(&self, ctx: &egui::Context) {
        let theme = self.settings.follow_dock.then(dock_theme).flatten();
        let accent = tern_ui::ACCENTS
            .get(self.settings.accent)
            .map(|a| a.1)
            .or_else(tern_win::shell::accent)
            .unwrap_or(tern_ui::ACCENTS[0].1);
        let black = self.settings.black;
        tern_ui::set_look(
            ctx,
            tern_ui::Look {
                accent,
                black,
                theme,
            },
        );
        ctx.set_theme(match theme {
            Some(t) if t.is_light() => egui::ThemePreference::Light,
            Some(_) => egui::ThemePreference::Dark,
            None => self.settings.theme,
        });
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
        if let Some(Ok(devices)) = self.devices_loading.as_ref().map(Receiver::try_recv) {
            self.devices = devices;
            self.devices_loading = None;
        }
        while let Some(Ok(drives)) = self.drives_loading.as_ref().map(Receiver::try_recv) {
            let mut drives = drives;
            for drive in &mut drives {
                if drive.total == 0
                    && drive.remote.is_some()
                    && let Some(known) = self.drives.iter().find(|d| d.path == drive.path)
                {
                    (drive.free, drive.total) = (known.free, known.total);
                }
            }
            self.drives = drives;
        }
        // Many changes in a burst still mean only one reread.
        if self.drives_stale {
            let wait = Duration::from_secs(1).saturating_sub(self.drives_read.elapsed());
            if wait.is_zero() {
                self.load_drives(ctx);
            } else {
                ctx.request_repaint_after(wait);
            }
        }
        self.receive_jobs(ctx);
        self.receive_drops(ctx);
        self.receive_search(ctx);
        self.receive_wanted(ctx);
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
        let Some(Ok((result, took, labels))) = self.loading.as_ref().map(Receiver::try_recv) else {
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
                self.labels = labels;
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
        // Once the window is showing, make the surface match the new frame.
        if self.settle_frame > 0 {
            self.settle_frame -= 1;
            if self.settle_frame == 0 {
                tern_win::chrome::refresh(self.owner);
                tern_win::chrome::fit(self.owner);
                tern_win::hotkey::take_focus(self.owner);
            }
            ctx.request_repaint();
        }
        self.receive(&ctx);
        self.shortcuts(&ctx);
        let bar = |fill, x, y| {
            egui::Frame::new()
                .fill(fill)
                .inner_margin(egui::Margin::symmetric(x, y))
        };
        let title = egui::Frame::new()
            .fill(p.surface)
            .inner_margin(egui::Margin {
                left: 8,
                right: 0,
                top: 0,
                bottom: 0,
            });
        egui::Panel::top("titlebar")
            .show_separator_line(false)
            .frame(title)
            .show(ui, |ui| self.tab_strip(ui));
        // The quick look takes the whole window below the tabs.
        if self.peek.is_some() {
            egui::CentralPanel::default_margins()
                .frame(bar(p.window, 14, 10))
                .show(ui, |ui| self.peek_page(ui));
            self.dialogs(&ctx);
            self.sync_previews(&ctx);
            self.announce();
            self.remember_window(&ctx);
            return;
        }
        egui::Panel::top("toolbar")
            .show_separator_line(false)
            .frame(bar(p.surface, 8, 8))
            .show(ui, |ui| {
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
                Page::Folder
                | Page::Server
                | Page::Bin
                | Page::Zip
                | Page::Network
                | Page::Device => self.folder_page(ui),
                Page::Pc => self.home_page(ui),
                Page::Home => self.home_page(ui),
                Page::Gallery => self.gallery_page(ui),
                Page::Settings => self.settings_page(ui),
                Page::Search => self.search_page(ui),
            });
        self.context_popup(&ctx);
        self.dialogs(&ctx);
        self.sync_previews(&ctx);
        self.publish_zones(&ctx);
        self.spring_open(&ctx);
        self.announce();
        self.remember_window(&ctx);
    }
}

impl eframe::App for Files {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.follow_theme(ui.ctx());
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

/// Set when the dock's theme is no longer what it was.
static THEME_CHANGED: AtomicBool = AtomicBool::new(false);

/// Watches the dock's theme, and wakes the window when it changes, so that it
/// changes too without being clicked on first.
fn watch_theme(ctx: egui::Context) {
    std::thread::spawn(move || {
        let mut worn = dock_theme();
        loop {
            std::thread::sleep(std::time::Duration::from_millis(150));
            // A file caught half written reads as nothing: look again.
            let now = dock_theme();
            if now.is_some() && now != worn {
                worn = now;
                THEME_CHANGED.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            }
        }
    });
}

/// The colours of the dock's theme, if it has saved one.
fn dock_theme() -> Option<tern_ui::Colours> {
    let file = std::path::PathBuf::from(std::env::var_os("APPDATA")?).join("Tern\\dock.txt");
    tern_ui::Colours::from_dock(&std::fs::read_to_string(file).ok()?)
}

fn main() -> eframe::Result {
    // Recovery switches, so Explorer can be put back without opening a window.
    if let Some(arg) = std::env::args().nth(1) {
        let done = match arg.as_str() {
            "--make-default" => Some(tern_win::defaults::enable().map(drop)),
            "--restore-explorer" => Some(tern_win::defaults::disable()),
            // The sign-in task can outlive a restore done from the .reg file
            // alone, so the listener only runs while Tern owns Win+E.
            "--hotkey" if !tern_win::defaults::Takeover::default().is_on() => Some(Ok(())),
            "--hotkey" => Some(
                std::env::current_exe()
                    .and_then(|exe| tern_win::hotkey::listen(exe).map_err(std::io::Error::other)),
            ),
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
    let mut place = None;
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some(a) if a.starts_with("--at=") => {
                place = a[5..]
                    .split_once(',')
                    .and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)));
            }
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
            watch_theme(cc.egui_ctx.clone());
            files.select_after.extend(chosen);
            if let Ok(RawWindowHandle::Win32(window)) = cc.window_handle().map(|h| h.as_raw()) {
                files.owner = window.hwnd.get();
                let redraw = cc.egui_ctx.clone();
                files.settle_frame = 3;
                if let Some((x, y)) = place {
                    tern_win::chrome::move_to(files.owner, x, y);
                }
                let (areas, again) = (files.chrome.clone(), cc.egui_ctx.clone());
                if let Err(err) = tern_win::chrome::install(files.owner, areas, move || {
                    again.request_repaint();
                }) {
                    files.message =
                        Some(format!("Could not draw the title bar: {}", err.message()));
                }
                files.previewer = tern_win::previewer::Previewer::new(files.owner, move || {
                    redraw.request_repaint();
                });
                let wake = cc.egui_ctx.clone();
                let board = files.board.clone();
                if let Err(err) = dnd::register(files.owner, board, move || wake.request_repaint())
                {
                    files.message = Some(format!("Drag and drop is off: {}", err.message()));
                }
                files.join_folder_list(&cc.egui_ctx);
            }
            Ok(Box::new(files))
        }),
    )
}
