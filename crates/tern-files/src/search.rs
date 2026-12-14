//! Runs searches in the background and keeps the index of the PC fresh.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use eframe::egui;
use notify::Watcher;
use tern_core::Entry;
use tern_core::search::{Index, Query, walk_find};

use crate::{Files, Page};

const LIMIT: usize = 1000;
/// Wait for typing to pause before searching.
const PAUSE: Duration = Duration::from_millis(180);
/// Renamed folders make the index stale, so it is rebuilt now and then.
const MAX_AGE: Duration = Duration::from_secs(30 * 60);
/// More new files than this and the next search rebuilds instead.
const MAX_ADDED: usize = 20_000;

/// 1234567 as "1,234,567".
fn grouped(count: usize) -> String {
    let digits = count.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub struct Results {
    generation: u64,
    entries: Vec<Entry>,
    done: bool,
}

#[derive(Default)]
struct Shared {
    index: RwLock<Option<Arc<Index>>>,
    building: AtomicBool,
    count: AtomicUsize,
    built: Mutex<Option<Instant>>,
    /// Files created since the index was built.
    added: Mutex<Vec<PathBuf>>,
}

impl Shared {
    fn publish(&self, index: Index, built: Instant) {
        if let Ok(mut slot) = self.index.write() {
            *slot = Some(Arc::new(index));
        }
        if let Ok(mut slot) = self.built.lock() {
            *slot = Some(built);
        }
    }
}

pub struct Searcher {
    shared: Arc<Shared>,
    /// What the index covers.
    pub roots: Vec<PathBuf>,
    /// Where the index is kept between runs; the tests keep none.
    file: Option<PathBuf>,
    send: Sender<Results>,
    receive: Receiver<Results>,
    /// The newest search; older ones stop when they see it change.
    generation: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    watchers: Vec<notify::RecommendedWatcher>,
    due: Option<Instant>,
    pub running: bool,
    pub everywhere: bool,
}

impl Searcher {
    pub fn new(roots: Vec<PathBuf>, file: Option<PathBuf>) -> Self {
        let (send, receive) = channel();
        Self {
            shared: Arc::default(),
            roots,
            file,
            send,
            receive,
            generation: Arc::default(),
            cancel: Arc::default(),
            watchers: Vec::new(),
            due: None,
            running: false,
            everywhere: false,
        }
    }

    /// Starts indexing unless a usable index is already there or on its way.
    pub fn prepare(&mut self, ctx: &egui::Context) {
        let stale = self
            .shared
            .built
            .lock()
            .ok()
            .and_then(|b| *b)
            .is_some_and(|b| b.elapsed() > MAX_AGE)
            || self.shared.added.lock().is_ok_and(|a| a.len() >= MAX_ADDED);
        let have = self.shared.index.read().is_ok_and(|i| i.is_some());
        if (have && !stale) || self.shared.building.swap(true, Ordering::SeqCst) {
            return;
        }
        self.watch();
        let (shared, roots, ctx) = (self.shared.clone(), self.roots.clone(), ctx.clone());
        let file = self.file.clone();
        std::thread::spawn(move || {
            // Last run's index answers searches while a new one is made.
            let empty = shared.index.read().is_ok_and(|i| i.is_none());
            let age = file
                .as_deref()
                .and_then(|f| f.metadata().ok()?.modified().ok()?.elapsed().ok());
            if empty && let Some(saved) = file.as_deref().and_then(Index::load) {
                shared.count.store(saved.len(), Ordering::Relaxed);
                let built = age.and_then(|a| Instant::now().checked_sub(a));
                shared.publish(saved, built.unwrap_or_else(Instant::now));
                ctx.request_repaint();
                if age.is_some_and(|a| a < MAX_AGE) {
                    shared.building.store(false, Ordering::SeqCst);
                    return;
                }
            }
            let count = AtomicUsize::new(0);
            let progress = shared.index.read().is_ok_and(|i| i.is_none());
            let index = Index::build(
                &roots,
                if progress { &shared.count } else { &count },
                &AtomicBool::new(false),
            );
            shared.count.store(index.len(), Ordering::Relaxed);
            if let Some(file) = &file {
                // Without it the next run simply indexes again.
                let _ = index.save(file);
            }
            shared.publish(index, Instant::now());
            shared.building.store(false, Ordering::SeqCst);
            ctx.request_repaint();
        });
    }

    /// Notes new files as they appear. Deleted ones drop out of results on their
    /// own, because every result is checked on disk before it is shown.
    fn watch(&mut self) {
        if let Ok(mut added) = self.shared.added.lock() {
            added.clear();
        }
        if !self.watchers.is_empty() {
            return;
        }
        for root in &self.roots {
            let shared = self.shared.clone();
            let watcher =
                notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                    let Ok(event) = event else { return };
                    use notify::EventKind::{Create, Modify};
                    let renamed = matches!(event.kind, Modify(notify::event::ModifyKind::Name(_)));
                    if !(matches!(event.kind, Create(_)) || renamed) {
                        return;
                    }
                    if let Ok(mut added) = shared.added.lock()
                        && added.len() < MAX_ADDED
                    {
                        added.extend(event.paths);
                    }
                });
            if let Ok(mut watcher) = watcher
                && watcher
                    .watch(root, notify::RecursiveMode::Recursive)
                    .is_ok()
            {
                self.watchers.push(watcher);
            }
        }
    }

    /// What to say above the results.
    pub fn status(&self) -> String {
        let count = self.shared.count.load(Ordering::Relaxed);
        let building = self.shared.building.load(Ordering::Relaxed);
        if self.shared.index.read().is_ok_and(|i| i.is_some()) {
            let updating = if building { " · updating" } else { "" };
            format!("{} items indexed{updating}", grouped(count))
        } else if building {
            let count = grouped(count);
            format!("Indexing your PC for the first time… {count} items so far")
        } else {
            String::new()
        }
    }

    /// Cancels whatever is running and searches after a short pause.
    pub fn schedule(&mut self) {
        self.stop();
        self.due = Some(Instant::now() + PAUSE);
        self.running = true;
    }

    pub fn stop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.due = None;
        self.running = false;
    }

    fn start(&mut self, query: Query, scope: Option<PathBuf>, hidden: bool, ctx: &egui::Context) {
        self.cancel = Arc::default();
        let job = Job {
            query,
            roots: self.roots.clone(),
            scope,
            hidden,
            shared: self.shared.clone(),
            send: self.send.clone(),
            generation: self.generation.load(Ordering::SeqCst),
            latest: self.generation.clone(),
            cancel: self.cancel.clone(),
            ctx: ctx.clone(),
        };
        std::thread::spawn(move || job.run());
    }
}

struct Job {
    query: Query,
    roots: Vec<PathBuf>,
    /// `None` searches the whole PC.
    scope: Option<PathBuf>,
    hidden: bool,
    shared: Arc<Shared>,
    send: Sender<Results>,
    generation: u64,
    latest: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    ctx: egui::Context,
}

/// Looks each path up on disk, which drops anything since deleted.
fn entries(paths: impl IntoIterator<Item = PathBuf>) -> Vec<Entry> {
    paths
        .into_iter()
        .filter_map(|p| tern_core::entry_for(&p))
        .take(LIMIT)
        .collect()
}

impl Job {
    fn stale(&self) -> bool {
        self.latest.load(Ordering::SeqCst) != self.generation
    }

    fn report(&self, entries: Vec<Entry>, done: bool) {
        if !self.stale() {
            // Fails only if the window has closed.
            let _ = self.send.send(Results {
                generation: self.generation,
                entries,
                done,
            });
            self.ctx.request_repaint();
        }
    }

    fn index(&self) -> Option<Arc<Index>> {
        self.shared.index.read().ok()?.clone()
    }

    fn search_index(&self, index: &Index) {
        let scope = self.scope.as_deref();
        let mut paths = index.find(&self.query, self.hidden, scope, LIMIT);
        let new = self
            .shared
            .added
            .lock()
            .map(|a| a.clone())
            .unwrap_or_default();
        for path in new {
            let inside = scope.is_none_or(|s| path.starts_with(s));
            let matches = path.file_name().is_some_and(|n| {
                let name = n.to_string_lossy().to_lowercase();
                self.query.score(&name, path.is_dir()).is_some()
            });
            if inside && matches && !paths.contains(&path) {
                paths.insert(0, path);
            }
        }
        self.report(entries(paths), true);
    }

    /// Without an index yet, reads the folder directly and shows matches as they come.
    fn search_disk(&self, folders: &[PathBuf]) {
        let hits = Mutex::new((Vec::<(u32, PathBuf)>::new(), Instant::now()));
        let best = |found: &mut Vec<(u32, PathBuf)>| {
            found.sort();
            found.truncate(LIMIT);
            entries(found.iter().map(|f| f.1.clone()))
        };
        for folder in folders {
            walk_find(folder, &self.query, self.hidden, &self.cancel, |batch| {
                let Ok(mut hits) = hits.lock() else { return };
                hits.0.extend(batch);
                if hits.1.elapsed() > Duration::from_millis(150) {
                    self.report(best(&mut hits.0), false);
                    hits.1 = Instant::now();
                }
            });
        }
        if let Ok(mut hits) = hits.into_inner() {
            self.report(best(&mut hits.0), true);
        }
    }

    fn run(self) {
        // Size, date and contents aren't in the index.
        if self.query.needs_disk() {
            return match self.scope.clone() {
                Some(folder) => self.search_disk(&[folder]),
                None => self.search_disk(&self.roots.clone()),
            };
        }
        if let Some(index) = self.index() {
            return self.search_index(&index);
        }
        if let Some(folder) = self.scope.clone() {
            return self.search_disk(&[folder]);
        }
        while self.shared.building.load(Ordering::SeqCst) && self.index().is_none() {
            if self.stale() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        match self.index() {
            Some(index) => self.search_index(&index),
            None => self.report(Vec::new(), true),
        }
    }
}

impl Files {
    /// The folder a search looks in; `None` for the whole PC.
    fn scope(&self) -> Option<PathBuf> {
        let folder = matches!(self.dir.to_str(), Some(d) if !d.starts_with("::") && !d.starts_with("shell|"));
        // A zip isn't on disk as a folder, so searching there means everywhere.
        (folder && self.zip.is_none() && !self.searcher.everywhere).then(|| self.dir.clone())
    }

    /// Call after the search text or scope changes.
    pub fn query_changed(&mut self, ctx: &egui::Context) {
        self.selection.clear();
        self.renaming = None;
        self.timing.clear();
        self.entries.clear();
        self.shown.clear();
        if Query::parse(&self.query).is_some() {
            // Any folder listing still on its way would overwrite the results.
            self.loading = None;
            self.searcher.prepare(ctx);
            self.searcher.schedule();
        } else {
            self.searcher.stop();
            self.read(ctx);
        }
    }

    pub fn clear_search(&mut self, ctx: &egui::Context) {
        self.query.clear();
        self.query_changed(ctx);
    }

    pub fn run_search(&mut self, ctx: &egui::Context) {
        let Some(query) = Query::parse(&self.query) else {
            return;
        };
        self.searcher.prepare(ctx);
        self.searcher.running = true;
        let (scope, hidden) = (self.scope(), self.settings.show_hidden);
        self.searcher.start(query, scope, hidden, ctx);
    }

    pub fn receive_search(&mut self, ctx: &egui::Context) {
        if let Some(due) = self.searcher.due {
            let wait = due.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                self.searcher.due = None;
                self.run_search(ctx);
            } else {
                ctx.request_repaint_after(wait);
            }
        }
        while let Ok(results) = self.searcher.receive.try_recv() {
            let current = self.searcher.generation.load(Ordering::SeqCst);
            if results.generation != current || self.page() != Page::Search {
                continue;
            }
            // Keep what is selected selected while more results stream in.
            let mut chosen: Vec<String> = self
                .selection
                .iter()
                .filter_map(|i| self.entries.get(i).map(|e| e.name.clone()))
                .collect();
            // Or what was selected when this tab was last on screen.
            if chosen.is_empty() {
                chosen = std::mem::take(&mut self.select_after);
            }
            self.entries = results.entries;
            self.select_names(&chosen);
            self.shown = (0..self.entries.len()).collect();
            self.selection.retain(&self.shown);
            self.searcher.running = !results.done;
        }
        if self.searcher.running {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }
}
