//! This PC, the Recycle Bin and the inside of zip files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui;
use tern_core::{Entry, archive, recycle};
use tern_win::ops::Op;
use tern_win::shell;

use crate::actions::{Done, Why};
use crate::places::fixed_roots;
use crate::{Files, Page};

/// What to show for an entry whose path isn't its name: the Recycle Bin's.
pub struct Label {
    pub name: String,
    /// The folder it was deleted from.
    pub from: PathBuf,
}

/// Everything in the Recycle Bin of each internal drive, newest first.
pub fn recycled() -> (Vec<Entry>, HashMap<String, Label>) {
    let mut found: Vec<_> = fixed_roots()
        .iter()
        .flat_map(|root| recycle::read_bin(&root.join("$Recycle.Bin")))
        .collect();
    found.sort_by_key(|d| std::cmp::Reverse(d.when));
    let mut labels = HashMap::new();
    let entries = found
        .into_iter()
        .filter_map(|deleted| {
            let data = deleted.data.to_string_lossy().into_owned();
            let name = deleted.original.file_name()?.to_string_lossy().into_owned();
            let mut entry = Entry::plain(data.clone(), deleted.is_dir, deleted.size);
            entry.key = name.to_lowercase();
            // For these the date column means when it was deleted.
            entry.modified = deleted.when;
            let from = deleted.original.parent()?.to_path_buf();
            labels.insert(data, Label { name, from });
            Some(entry)
        })
        .collect();
    (entries, labels)
}

/// Where files taken out of a zip for opening or copying are put.
fn holding() -> std::io::Result<PathBuf> {
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let folder = std::env::temp_dir().join(format!("Tern\\{}", time.as_nanos()));
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

impl Files {
    /// The name to show for an entry.
    pub fn label<'a>(&'a self, entry: &'a Entry) -> &'a str {
        match self.labels.get(&entry.name) {
            Some(label) => &label.name,
            None => crate::list::file_name(&entry.name),
        }
    }

    /// The selection, extracted from the zip so other things can use it.
    pub fn extract_selection(&mut self) -> Vec<PathBuf> {
        let Some((zip, folder)) = self.zip.clone() else {
            return Vec::new();
        };
        let names: Vec<String> = self
            .selected_paths()
            .iter()
            .filter_map(|p| Some(p.file_name()?.to_string_lossy().into_owned()))
            .collect();
        if names.is_empty() {
            return Vec::new();
        }
        match holding().and_then(|into| archive::extract(&zip, &folder, &names, &into)) {
            Ok(made) => made,
            Err(err) => {
                self.message = Some(format!("Could not take that out of the zip: {err}"));
                Vec::new()
            }
        }
    }

    /// Unpacks the folder on screen beside the zip, then shows it.
    pub fn extract_all(&mut self, ctx: &egui::Context) {
        let Some((zip, folder)) = self.zip.clone() else {
            return;
        };
        let (Some(beside), Some(stem)) = (zip.parent(), zip.file_stem()) else {
            return;
        };
        let stem = stem.to_string_lossy().into_owned();
        let into = std::iter::once(beside.join(&stem))
            .chain((2..).map(|n| beside.join(format!("{stem} ({n})"))))
            .find(|p| !p.exists())
            .expect("the numbers never run out");
        let names: Vec<String> = self.entries.iter().map(|e| e.name.clone()).collect();
        let done = std::fs::create_dir(&into)
            .and_then(|()| archive::extract(&zip, &folder, &names, &into));
        match done {
            Ok(_) => self.go(into, ctx),
            Err(err) => self.message = Some(format!("Could not extract: {err}")),
        }
    }

    /// Puts the selected Recycle Bin items back where they were.
    pub fn restore_selection(&mut self, ctx: &egui::Context) {
        let pairs: Vec<(PathBuf, PathBuf)> = self
            .selected_paths()
            .into_iter()
            .filter_map(|data| {
                let label = self.labels.get(data.to_str()?)?;
                let original = label.from.join(&label.name);
                // The folder it came from may have gone too.
                std::fs::create_dir_all(&label.from).ok()?;
                Some((data, original))
            })
            .collect();
        if !pairs.is_empty() {
            self.run(Op::Restore { pairs }, Why::Quiet, ctx);
        }
    }

    pub fn purge_selection(&mut self, ctx: &egui::Context) {
        let items = self.selected_paths();
        let count = items.len();
        let question = format!("Permanently delete {count} item(s)? This can't be undone.");
        if count == 0 || (!self.quiet && !shell::confirm(self.owner, &question)) {
            return;
        }
        self.task(String::new(), ctx, move || {
            for data in items {
                if data.is_dir() {
                    std::fs::remove_dir_all(&data)?;
                } else {
                    std::fs::remove_file(&data)?;
                }
                drop_record(&data);
            }
            Ok(())
        });
    }

    pub fn empty_bin(&mut self, ctx: &egui::Context) {
        let (tx, ctx, owner) = (self.jobs.0.clone(), ctx.clone(), self.owner);
        std::thread::spawn(move || {
            // Windows asks first, and shows its own progress.
            shell::empty_bin(owner);
            let _ = tx.send(Done::Network { error: None });
            ctx.request_repaint();
        });
    }

    /// Opening something that isn't an ordinary file or folder. Returns false
    /// if it should be opened the usual way.
    pub fn open_special(&mut self, index: usize, ctx: &egui::Context) -> bool {
        let Some(entry) = self.entries.get(index) else {
            return true;
        };
        let (path, is_dir) = (self.dir.join(&entry.name), entry.is_dir);
        let is_zip = !is_dir
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
        match self.page() {
            Page::Bin => {
                self.message = Some("Restore it first, then open it".into());
                true
            }
            Page::Zip if is_dir => false,
            Page::Zip => {
                self.selection.only(index);
                if let Some(file) = self.extract_selection().first()
                    && let Err(err) = open::that_detached(file)
                {
                    self.message = Some(format!("Could not open it: {err}"));
                }
                true
            }
            // A zip opens like a folder, as in Explorer.
            _ if is_zip => {
                self.go(path, ctx);
                true
            }
            _ => false,
        }
    }
}

fn drop_record(data: &Path) {
    if let Some(rest) = data
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix("$R"))
    {
        // Harmless if it is already gone.
        let _ = std::fs::remove_file(data.with_file_name(format!("$I{rest}")));
    }
}
