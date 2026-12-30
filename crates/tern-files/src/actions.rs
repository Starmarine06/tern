//! Everything that changes files, and the undo history.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use eframe::egui;
use tern_core::fastcopy;
use tern_win::menu::Chosen;
use tern_win::ops::{self, Change, Op, Report};
use tern_win::{clipboard, shell};

use crate::context::{Kind, Popup};
use crate::{Files, Page, Renaming};

/// Why an operation ran, which decides what it does to the history.
pub enum Why {
    User,
    /// Carries the operation being reversed, so it can be redone.
    Undo(Op),
    Redo,
    /// Leaves the history alone.
    Quiet,
}

/// A finished background job.
pub enum Done {
    Op {
        op: Op,
        why: Why,
        result: Result<Report, String>,
    },
    /// A delete left these behind, and this is what has them.
    Blocked {
        paths: Vec<PathBuf>,
        found: tern_win::holders::Found,
    },
    /// A network dialog closed: the drives may have changed.
    Network { error: Option<String> },
    Menu {
        result: Result<Chosen, String>,
        target: PathBuf,
    },
    /// Zip or unzip; `made` is the new item to select.
    Task {
        result: Result<(), String>,
        made: String,
    },
}

#[derive(Default)]
pub struct History {
    pub undo: Vec<(Op, Vec<Change>)>,
    pub redo: Vec<Op>,
}

/// How far the fast copier has got.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicUsize,
    pub total: AtomicUsize,
    pub cancel: AtomicBool,
}

/// Copies with several files in flight when that is safe and worth it, and
/// leaves every other case to Windows.
fn perform(op: &Op, owner: isize, quiet: bool, fast: Option<&Progress>) -> Result<Report, String> {
    if let (Some(progress), Op::Copy { items, into }) = (fast, op)
        && let Some(plan) = fastcopy::plan(items, into)
        && plan.files() >= fastcopy::WORTHWHILE
    {
        progress.total.store(plan.files(), Ordering::Relaxed);
        let outcome = fastcopy::run(&plan, &progress.done, &progress.cancel);
        let finished = !progress.cancel.load(Ordering::Relaxed);
        // Even a partial copy is recorded, so undo can clear it away.
        let changes = plan
            .roots
            .iter()
            .filter(|(_, to)| to.exists())
            .map(|(from, to)| Change {
                from: Some(from.clone()),
                to: Some(to.clone()),
            })
            .collect();
        return match outcome {
            Err(err) => Err(err),
            Ok(()) => Ok(Report {
                finished,
                changes,
                replaced: false,
            }),
        };
    }
    ops::run(op, owner, quiet).map_err(|e| e.message())
}

impl Files {
    /// Selected paths, in the order they appear on screen.
    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.shown
            .iter()
            .filter(|&&i| self.selection.contains(i))
            .map(|&i| self.dir.join(&self.entries[i].name))
            .collect()
    }

    /// Runs on its own thread so the window stays usable during a long copy.
    pub fn run(&mut self, op: Op, why: Why, ctx: &egui::Context) {
        let (tx, ctx) = (self.jobs.0.clone(), ctx.clone());
        let (owner, quiet) = (self.owner, self.quiet);
        let fast = (self.settings.fast_copy
            && self.progress.is_none()
            && matches!((&op, &why), (Op::Copy { .. }, Why::User)))
        .then(Arc::<Progress>::default);
        if fast.is_some() {
            self.progress = fast.clone();
        }
        self.busy += 1;
        self.message = None;
        std::thread::spawn(move || {
            let result = perform(&op, owner, quiet, fast.as_deref());
            // Fails only if the window closed first.
            let _ = tx.send(Done::Op { op, why, result });
            ctx.request_repaint();
        });
    }

    pub fn can_undo(&self) -> bool {
        self.busy == 0 && !self.history.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        self.busy == 0 && !self.history.redo.is_empty()
    }

    pub fn undo(&mut self, ctx: &egui::Context) {
        if !self.can_undo() {
            return;
        }
        if let Some((op, changes)) = self.history.undo.pop()
            && let Some(back) = ops::inverse(&op, &changes)
        {
            self.run(back, Why::Undo(op), ctx);
        }
    }

    pub fn redo(&mut self, ctx: &egui::Context) {
        if !self.can_redo() {
            return;
        }
        if let Some(op) = self.history.redo.pop() {
            self.run(op, Why::Redo, ctx);
        }
    }

    pub fn copy(&mut self, cut: bool) {
        // From a zip, the files are taken out first and only ever copied.
        if self.page() == Page::Device {
            self.device_clip = self.selected_paths();
            // Otherwise an older copy on the clipboard would be pasted instead.
            let _ = clipboard::clear();
            return;
        }
        self.device_clip.clear();
        let (paths, cut) = match self.page() {
            Page::Zip => (self.extract_selection(), false),
            Page::Bin => {
                self.message = Some("Restore it first".into());
                return;
            }
            _ => (self.selected_paths(), cut),
        };
        if paths.is_empty() {
            return;
        }
        match clipboard::set_files(&paths, cut) {
            Ok(()) => {
                self.cut = if cut {
                    paths.into_iter().collect()
                } else {
                    Default::default()
                };
            }
            Err(err) => self.message = Some(format!("Could not copy: {}", err.message())),
        }
    }

    pub fn paste(&mut self, ctx: &egui::Context) {
        if self.page() == Page::Zip {
            if let Some((items, _)) = clipboard::files() {
                self.add_to_zip(items, ctx);
            }
            return;
        }
        if let Some(into) = self.folder() {
            self.paste_into(into, ctx);
        }
    }

    pub fn paste_into(&mut self, into: PathBuf, ctx: &egui::Context) {
        let from_device =
            || (!self.device_clip.is_empty()).then(|| (self.device_clip.clone(), false));
        let Some((items, cut)) = clipboard::files().or_else(from_device) else {
            return;
        };
        // Moving something onto itself would only produce an error.
        if items.is_empty() || (cut && items.iter().all(|i| i.parent() == Some(&into))) {
            return;
        }
        let op = if cut {
            Op::Move { items, into }
        } else {
            Op::Copy { items, into }
        };
        self.run(op, Why::User, ctx);
    }

    pub fn receive_drops(&mut self, ctx: &egui::Context) {
        let dropped = self
            .board
            .lock()
            .map(|mut b| std::mem::take(&mut b.dropped))
            .unwrap_or_default();
        for drop in dropped {
            let (items, into) = (drop.items.clone(), drop.into.clone());
            if items.is_empty() {
                continue;
            }
            // Dropping onto a zip on screen adds to it.
            if into == self.dir && self.zip.is_some() {
                self.add_to_zip(items, ctx);
                continue;
            }
            if drop.ask {
                self.asking = Some(tern_win::dnd::Dropped {
                    items,
                    into,
                    ..drop
                });
                self.popup = self.drop_point.map(|at| Popup::at(at, Kind::Dropped));
                continue;
            }
            let op = if drop.copy {
                Op::Copy { items, into }
            } else {
                Op::Move { items, into }
            };
            self.run(op, Why::User, ctx);
        }
    }

    /// Hands the selection to Windows' drag and drop.
    pub fn begin_drag(&mut self) {
        self.dragged = match self.page() {
            Page::Zip => self.extract_selection(),
            Page::Bin | Page::Network | Page::Device => Vec::new(),
            _ => self.selected_paths(),
        };
        tern_win::dnd::start(self.owner, self.dragged.clone());
    }

    pub fn delete(&mut self, permanent: bool, ctx: &egui::Context) {
        match self.page() {
            Page::Device | Page::Network => {
                self.message = Some("That can't be deleted from here".into());
                return;
            }
            Page::Zip => {
                return self.delete_from_zip(ctx);
            }
            Page::Bin => return self.purge_selection(ctx),
            _ => {}
        }
        let items = self.selected_paths();
        if !items.is_empty() {
            self.run(Op::Delete { items, permanent }, Why::User, ctx);
        }
    }

    pub fn start_rename(&mut self) {
        if self.selection.len() > 1 {
            return self.bulk_rename();
        }
        if !matches!(self.page(), Page::Folder | Page::Zip) {
            return;
        }
        let Some(index) = self
            .selection
            .lead()
            .filter(|i| self.selection.contains(*i))
        else {
            return;
        };
        self.scroll_to_selected = true;
        let entry = &self.entries[index];
        // A shortcut is renamed by the name it shows.
        let hidden = if entry.is_dir {
            0
        } else {
            crate::special::hidden_ending(&entry.name).len()
        };
        self.renaming = Some(Renaming {
            index,
            text: entry.name[..entry.name.len() - hidden].to_owned(),
            focus: true,
        });
    }

    pub fn finish_rename(&mut self, ctx: &egui::Context) {
        let Some(renaming) = self.renaming.take() else {
            return;
        };
        let Some(entry) = self.entries.get(renaming.index) else {
            return;
        };
        let mut name = renaming.text.trim().to_owned();
        if name.is_empty() {
            return;
        }
        // Put back what the box didn't show.
        if !entry.is_dir {
            let hidden = crate::special::hidden_ending(&entry.name);
            if !crate::special::hidden_ending(&name).eq_ignore_ascii_case(hidden) {
                name.push_str(hidden);
            }
        }
        if name == entry.name {
            return;
        }
        if !tern_core::valid_name(&name) {
            self.message = Some("A name can't contain \\ / : * ? \" < > |".into());
            return;
        }
        if self.page() == Page::Zip {
            let from = entry.name.clone();
            return self.rename_in_zip(from, name, ctx);
        }
        let item = self.dir.join(&entry.name);
        let extension = |n: &str| Path::new(n).extension().map(|e| e.to_ascii_lowercase());
        if !entry.is_dir
            && !self.quiet
            && extension(&entry.name).is_some()
            && extension(&entry.name) != extension(&name)
            && !shell::confirm(
                self.owner,
                "If you change a file name extension, the file might become unusable.\n\n\
                 Change it anyway?",
            )
        {
            return;
        }
        self.run(Op::Rename { item, name }, Why::User, ctx);
    }

    pub fn create(&mut self, folder: bool, ctx: &egui::Context) {
        if folder && self.page() == Page::Zip {
            return self.new_folder_in_zip(ctx);
        }
        let Some(parent) = self.folder() else { return };
        let (stem, extension) = if folder {
            ("New folder", "")
        } else {
            ("New text document", ".txt")
        };
        let name = tern_core::unique_name(&self.entries, stem, extension);
        self.rename_after = true;
        let op = if folder {
            Op::NewFolder { parent, name }
        } else {
            Op::NewFile { parent, name }
        };
        self.run(op, Why::User, ctx);
    }

    pub fn task(
        &mut self,
        made: String,
        ctx: &egui::Context,
        job: impl FnOnce() -> std::io::Result<()> + Send + 'static,
    ) {
        let (tx, ctx) = (self.jobs.0.clone(), ctx.clone());
        self.busy += 1;
        std::thread::spawn(move || {
            let result = job().map_err(|e| e.to_string());
            let _ = tx.send(Done::Task { result, made });
            ctx.request_repaint();
        });
    }

    fn stem(path: &Path) -> String {
        path.file_stem()
            .map_or_else(|| "Archive".into(), |s| s.to_string_lossy().into_owned())
    }

    pub fn compress(&mut self, ctx: &egui::Context) {
        let (Some(folder), items) = (self.folder(), self.selected_paths()) else {
            return;
        };
        let Some(first) = items.first() else { return };
        let name = tern_core::unique_name(&self.entries, &Self::stem(first), ".zip");
        let zip = folder.join(&name);
        self.task(name, ctx, move || shell::compress(&items, &zip));
    }

    pub fn extract(&mut self, archive: PathBuf, ctx: &egui::Context) {
        let Some(folder) = self.folder() else { return };
        let name = tern_core::unique_name(&self.entries, &Self::stem(&archive), "");
        let into = folder.join(&name);
        self.task(name, ctx, move || shell::extract(&archive, &into));
    }

    /// Unpacks the zip into a new folder, taking each file out of the zip as it
    /// goes so no spare disk space is needed.
    pub fn extract_remove(&mut self, archive: PathBuf, ctx: &egui::Context) {
        let Some(folder) = self.folder() else { return };
        let name = tern_core::unique_name(&self.entries, &Self::stem(&archive), "");
        let into = folder.join(&name);
        self.task(name, ctx, move || {
            tern_core::consume::extract_and_remove(&archive, &into).map(|_| ())
        });
    }

    /// Explorer's own menu for the selection, or for `folder` itself.
    pub fn more_options(&mut self, folder_itself: bool, ctx: &egui::Context) {
        let items = if folder_itself {
            self.folder().into_iter().collect()
        } else {
            self.selected_paths()
        };
        let Some(first) = items.first().cloned() else {
            return;
        };
        let Some(menu) = &self.shell_menu else {
            self.message = Some("The Windows menu is not available".into());
            return;
        };
        let is_folder = items.len() == 1 && first.is_dir();
        let (tx, ctx) = (self.jobs.0.clone(), ctx.clone());
        menu.show(items, is_folder, move |result| {
            let _ = tx.send(Done::Menu {
                result,
                target: first,
            });
            ctx.request_repaint();
        });
    }

    /// The dialogs have their own message loops, so they run off the UI thread.
    pub fn network_dialog(&mut self, map: bool, ctx: &egui::Context) {
        let (tx, ctx, owner) = (self.jobs.0.clone(), ctx.clone(), self.owner);
        std::thread::spawn(move || {
            if map {
                tern_win::network::map_drive(owner);
            } else {
                tern_win::network::disconnect_drive(owner);
            }
            let _ = tx.send(Done::Network { error: None });
            ctx.request_repaint();
        });
    }

    pub fn sign_in(&mut self, ctx: &egui::Context) {
        let (tx, ctx, owner) = (self.jobs.0.clone(), ctx.clone(), self.owner);
        let share = self.dir.clone();
        std::thread::spawn(move || {
            let error = tern_win::network::sign_in(owner, &share)
                .err()
                .map(|e| format!("Could not sign in: {e}"));
            let _ = tx.send(Done::Network { error });
            ctx.request_repaint();
        });
    }

    pub fn new_window(&mut self, at: &Path) {
        self.new_window_at(at, None);
    }

    pub fn new_window_at(&mut self, at: &Path, place: Option<(i32, i32)>) {
        let started = std::env::current_exe().and_then(|exe| {
            let mut command = std::process::Command::new(exe);
            if let Some((x, y)) = place {
                command.arg(format!("--at={x},{y}"));
            }
            command.arg(at).spawn()
        });
        if let Err(err) = started {
            self.message = Some(format!("Could not open a new window: {err}"));
        }
    }

    /// Selects what an operation produced, if it landed in the folder on screen.
    fn select_results(&mut self, changes: &[Change], ctx: &egui::Context) {
        let Some(folder) = self.folder() else {
            self.changed.store(true, Ordering::Relaxed);
            return;
        };
        let names: Vec<String> = changes
            .iter()
            .filter_map(|c| c.to.as_ref())
            .filter(|to| to.parent() == Some(&folder))
            .filter_map(|to| Some(to.file_name()?.to_string_lossy().into_owned()))
            .collect();
        if names.is_empty() {
            self.changed.store(true, Ordering::Relaxed);
        } else {
            self.select_after = names;
            self.read(ctx);
        }
    }

    fn finish_op(&mut self, op: Op, why: Why, report: Report, ctx: &egui::Context) {
        self.drives_stale = true;
        if report.finished && matches!(op, Op::Move { .. }) && !self.cut.is_empty() {
            self.cut.clear();
            // Only a courtesy; a stale cut list just fails to paste.
            let _ = clipboard::clear();
        }
        if report.replaced {
            self.message = Some("Some files were replaced, so that part can't be undone".into());
        }
        self.select_results(&report.changes, ctx);
        let reversible = ops::inverse(&op, &report.changes).is_some();
        match why {
            Why::User => {
                if reversible {
                    self.history.undo.push((op, report.changes));
                    self.history.redo.clear();
                }
            }
            Why::Quiet => {}
            Why::Redo => {
                if reversible {
                    self.history.undo.push((op, report.changes));
                }
            }
            Why::Undo(original) => {
                if report.finished {
                    self.history.redo.push(original);
                }
            }
        }
    }

    /// After a delete, finds out whether what is still there is in use. A delete
    /// the user called off leaves things too, so nothing shows unless it is.
    fn explain_leftovers(&mut self, items: &[PathBuf], ctx: &egui::Context) {
        let paths: Vec<PathBuf> = items
            .iter()
            .filter(|i| i.symlink_metadata().is_ok())
            .cloned()
            .collect();
        if paths.is_empty() {
            return;
        }
        let (tx, ctx) = (self.jobs.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            // If Windows can't tell, it has already said the delete failed.
            if let Ok(found) = tern_win::holders::find(&paths)
                && (!found.holders.is_empty() || !found.stuck.is_empty())
            {
                // Fails only if the window closed first.
                let _ = tx.send(Done::Blocked { paths, found });
                ctx.request_repaint();
            }
        });
    }

    pub fn receive_jobs(&mut self, ctx: &egui::Context) {
        while let Ok(done) = self.jobs.1.try_recv() {
            match done {
                Done::Op { op, why, result } => {
                    self.busy -= 1;
                    if matches!(op, Op::Copy { .. }) {
                        self.progress = None;
                    }
                    if let Op::Delete { items, .. } = &op {
                        self.explain_leftovers(items, ctx);
                    }
                    match result {
                        Ok(report) => self.finish_op(op, why, report, ctx),
                        Err(err) => {
                            self.message = Some(err);
                            self.rename_after = false;
                            self.changed.store(true, Ordering::Relaxed);
                        }
                    }
                }
                Done::Task { result, made } => {
                    self.rename_after &= result.is_ok();
                    self.busy -= 1;
                    self.drives_stale = true;
                    match result {
                        Ok(()) => {
                            self.select_after = vec![made];
                            self.read(ctx);
                        }
                        Err(err) => self.message = Some(err),
                    }
                }
                Done::Blocked { paths, found } => self.show_blocked(paths, found),
                Done::Network { error } => {
                    self.load_drives(ctx);
                    self.refresh(ctx);
                    self.message = error;
                }
                Done::Menu { result, target } => match result {
                    Ok(Chosen::Open) => self.go(target, ctx),
                    Ok(Chosen::Rename) => self.start_rename(),
                    Ok(Chosen::Done) => {}
                    Err(err) => self.message = Some(err),
                },
            }
        }
    }
}
