//! "Show in folder": other programs ask Windows to select a file, and Windows
//! asks us. See `tern_win::reveal` for how the request gets here.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use eframe::egui;
use tern_win::reveal::{DESELECT_OTHERS, EDIT, Entry, SELECT, Wanted};

use crate::Files;

#[derive(Default)]
pub struct Reveal {
    /// Our entry in Windows' list of open folders; none in the tests.
    entry: Option<Entry>,
    /// The folder last written into that entry.
    announced: Option<Option<PathBuf>>,
    /// Requests waiting for the next frame.
    pub wanted: Arc<Mutex<Vec<Wanted>>>,
}

impl Files {
    /// Call once the window exists and OLE is initialised.
    pub(crate) fn join_folder_list(&mut self, ctx: &egui::Context) {
        let (queue, ctx) = (self.reveal.wanted.clone(), ctx.clone());
        let folder = self.folder();
        let entry = Entry::new(self.owner, folder.as_deref(), move |wanted| {
            if let Ok(mut queue) = queue.lock() {
                queue.push(wanted);
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.request_repaint();
        });
        match entry {
            Ok(entry) => {
                self.reveal.announced = Some(folder);
                self.reveal.entry = Some(entry);
            }
            Err(err) => {
                self.message = Some(format!("\"Show in folder\" is off: {}", err.message()));
            }
        }
    }

    /// Keeps the folder Windows thinks we show up to date. Only folders that
    /// have listed, so an unreachable network path is never looked up here.
    pub(crate) fn announce(&mut self) {
        let Some(entry) = &self.reveal.entry else {
            return;
        };
        if self.loading.is_some() || self.failed {
            return;
        }
        let folder = self.folder();
        if self.reveal.announced.as_ref() != Some(&folder) {
            // If Windows can't be told, the file is simply not selected.
            let _ = entry.showing(folder.as_deref());
            self.reveal.announced = Some(folder);
        }
    }

    pub(crate) fn receive_wanted(&mut self, ctx: &egui::Context) {
        let waiting = match self.reveal.wanted.lock() {
            Ok(mut queue) => std::mem::take(&mut *queue),
            Err(_) => return,
        };
        for wanted in waiting {
            self.select_wanted(wanted, ctx);
        }
    }

    fn select_wanted(&mut self, wanted: Wanted, ctx: &egui::Context) {
        let lower = |p: &std::path::Path| p.as_os_str().to_string_lossy().to_lowercase();
        let here = wanted.path.parent().map(lower) == Some(lower(&self.dir));
        let Some(name) = wanted.path.file_name().filter(|_| here) else {
            return;
        };
        let name = name.to_string_lossy().into_owned();
        if wanted.flags & SELECT == 0 {
            return;
        }
        // A search would hide the folder's own listing.
        self.query.clear();
        self.searcher.stop();
        let mut names = if wanted.flags & DESELECT_OTHERS != 0 {
            self.select_after.clear();
            Vec::new()
        } else if self.select_after.is_empty() {
            let chosen = self.selection.iter();
            chosen.map(|i| self.entries[i].name.clone()).collect()
        } else {
            std::mem::take(&mut self.select_after)
        };
        names.push(name);
        let listed = |n: &String| self.entries.iter().any(|e| e.name == *n);
        if self.loading.is_none() && names.iter().all(listed) {
            self.select_after.clear();
            // What was asked for may be under a closed heading.
            self.folded.clear();
            self.refresh_view();
            self.select_names(&names);
            self.refresh_view();
            self.scroll_to_selected = true;
            if wanted.flags & EDIT == EDIT {
                self.start_rename();
            }
        } else {
            // Not listed yet, as with a download that has only just finished.
            self.rename_after = wanted.flags & EDIT == EDIT;
            self.select_after = names;
            if self.loading.is_none() {
                self.refresh(ctx);
            }
        }
    }
}
