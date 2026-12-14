//! Copy, move, delete, rename and create through `IFileOperation`, so progress,
//! name clashes, admin prompts and the Recycle Bin behave as they do in Explorer.
//!
//! Every run reports what actually changed, which is what undo and "select the
//! pasted files" are built on.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::HWND;
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NO_UI, FOF_RENAMEONCOLLISION, FOF_WANTNUKEWARNING,
    FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
    IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
    SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::core::{HRESULT, PCWSTR, Ref, Result, implement};

use crate::wide;

#[derive(Debug, Clone)]
pub enum Op {
    Copy {
        items: Vec<PathBuf>,
        into: PathBuf,
    },
    Move {
        items: Vec<PathBuf>,
        into: PathBuf,
    },
    Delete {
        items: Vec<PathBuf>,
        permanent: bool,
    },
    Rename {
        item: PathBuf,
        name: String,
    },
    NewFolder {
        parent: PathBuf,
        name: String,
    },
    NewFile {
        parent: PathBuf,
        name: String,
    },
    /// Moves each item back to an exact path; used to undo.
    Restore {
        pairs: Vec<(PathBuf, PathBuf)>,
    },
}

/// One thing that happened to one item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Where it was. `None` for something newly created.
    pub from: Option<PathBuf>,
    /// Where it is now (inside the Recycle Bin for a recycled item). `None` once
    /// deleted for good.
    pub to: Option<PathBuf>,
}

#[derive(Debug, Default)]
pub struct Report {
    /// False if the user cancelled part of it.
    pub finished: bool,
    pub changes: Vec<Change>,
    /// Something already at the destination was overwritten or merged into, so
    /// that part can't be undone.
    pub replaced: bool,
}

/// Collects what the engine reports while it works.
#[implement(IFileOperationProgressSink)]
struct Sink(Arc<Mutex<Vec<Change>>>);

fn path_of(item: Ref<IShellItem>) -> Option<PathBuf> {
    let item = item.as_ref()?;
    // SAFETY: the returned string is ours to free once copied.
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0.cast()));
        path.map(PathBuf::from)
    }
}

impl Sink_Impl {
    fn note(&self, result: HRESULT, from: Option<Ref<IShellItem>>, to: Ref<IShellItem>) {
        if result.is_err() {
            return;
        }
        let change = Change {
            from: from.and_then(path_of),
            to: path_of(to),
        };
        if let Ok(mut list) = self.0.lock() {
            list.push(change);
        }
    }
}

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for Sink_Impl {
    fn StartOperations(&self) -> Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        item: Ref<IShellItem>,
        _: &PCWSTR,
        result: HRESULT,
        new: Ref<IShellItem>,
    ) -> Result<()> {
        self.note(result, Some(item), new);
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> Result<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        item: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        result: HRESULT,
        new: Ref<IShellItem>,
    ) -> Result<()> {
        self.note(result, Some(item), new);
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> Result<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        item: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        result: HRESULT,
        new: Ref<IShellItem>,
    ) -> Result<()> {
        self.note(result, Some(item), new);
        Ok(())
    }
    fn PreDeleteItem(&self, _: u32, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn PostDeleteItem(
        &self,
        _: u32,
        item: Ref<IShellItem>,
        result: HRESULT,
        recycled: Ref<IShellItem>,
    ) -> Result<()> {
        self.note(result, Some(item), recycled);
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        result: HRESULT,
        new: Ref<IShellItem>,
    ) -> Result<()> {
        self.note(result, None, new);
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> Result<()> {
        Ok(())
    }
}

fn item(path: &Path) -> Result<IShellItem> {
    let path = wide(path);
    // SAFETY: the path is null terminated and outlives the call.
    unsafe { SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None) }
}

fn flags(op: &Op) -> FILEOPERATION_FLAGS {
    let undo = FOF_ALLOWUNDO | FOFX_ADDUNDORECORD;
    match op {
        // Windows asks before destroying anything, including items too big to recycle.
        Op::Delete {
            permanent: true, ..
        } => FILEOPERATION_FLAGS(0),
        Op::Delete { .. } => undo | FOFX_RECYCLEONDELETE | FOF_WANTNUKEWARNING,
        // Pasting into the same folder makes "name - Copy" instead of an error.
        Op::Copy { items, into } if items.iter().any(|i| i.parent() == Some(into)) => {
            undo | FOF_RENAMEONCOLLISION
        }
        _ => undo,
    }
}

fn queue(engine: &IFileOperation, op: &Op) -> Result<()> {
    // SAFETY: every pointer passed here is a live COM interface or a null
    // terminated string that outlives its call.
    unsafe {
        match op {
            Op::Copy { items, into } => {
                let target = item(into)?;
                for path in items {
                    engine.CopyItem(&item(path)?, &target, PCWSTR::null(), None)?;
                }
            }
            Op::Move { items, into } => {
                let target = item(into)?;
                for path in items {
                    engine.MoveItem(&item(path)?, &target, PCWSTR::null(), None)?;
                }
            }
            Op::Delete { items, .. } => {
                for path in items {
                    engine.DeleteItem(&item(path)?, None)?;
                }
            }
            Op::Rename { item: path, name } => {
                let name = wide(Path::new(name));
                engine.RenameItem(&item(path)?, PCWSTR(name.as_ptr()), None)?;
            }
            Op::NewFolder { parent, name } | Op::NewFile { parent, name } => {
                let attributes = if matches!(op, Op::NewFolder { .. }) {
                    FILE_ATTRIBUTE_DIRECTORY
                } else {
                    FILE_ATTRIBUTE_NORMAL
                };
                let name = wide(Path::new(name));
                engine.NewItem(
                    &item(parent)?,
                    attributes.0,
                    PCWSTR(name.as_ptr()),
                    PCWSTR::null(),
                    None,
                )?;
            }
            Op::Restore { pairs } => {
                for (now, before) in pairs {
                    let (Some(parent), Some(name)) = (before.parent(), before.file_name()) else {
                        continue;
                    };
                    let name = wide(Path::new(name));
                    engine.MoveItem(&item(now)?, &item(parent)?, PCWSTR(name.as_ptr()), None)?;
                }
            }
        }
    }
    Ok(())
}

/// Destination names that are already taken before the operation starts.
fn taken(op: &Op) -> HashSet<PathBuf> {
    match op {
        Op::Copy { items, into } | Op::Move { items, into } => items
            .iter()
            .filter_map(|i| Some(into.join(i.file_name()?)))
            .filter(|p| p.exists())
            .collect(),
        _ => HashSet::new(),
    }
}

/// Keeps changes to the requested items only, not every file inside a folder, and
/// leaves out anything that landed on top of something else.
fn tidy(op: &Op, taken: &HashSet<PathBuf>, raw: Vec<Change>) -> (Vec<Change>, bool) {
    let asked: Option<HashSet<&PathBuf>> = match op {
        Op::Copy { items, .. } | Op::Move { items, .. } | Op::Delete { items, .. } => {
            Some(items.iter().collect())
        }
        _ => None,
    };
    let mut replaced = false;
    let changes = raw
        .into_iter()
        .filter(|c| match (&asked, &c.from) {
            (Some(asked), Some(from)) => asked.contains(from),
            _ => true,
        })
        .filter(|c| {
            let onto = c.to.as_ref().is_some_and(|to| taken.contains(to));
            replaced |= onto;
            !onto
        })
        .collect();
    (changes, replaced)
}

/// A recycled file is a `$R…` data file and a `$I…` record beside it. Once the
/// data is moved back, the record would be left behind.
fn drop_recycle_record(recycled: &Path) {
    let Some(name) = recycled.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    if !recycled
        .to_string_lossy()
        .to_ascii_lowercase()
        .contains("$recycle.bin")
    {
        return;
    }
    if let Some(rest) = name.strip_prefix("$R")
        && !recycled.exists()
    {
        // Harmless if it is already gone.
        let _ = std::fs::remove_file(recycled.with_file_name(format!("$I{rest}")));
    }
}

fn perform(op: &Op, owner: isize, silent: bool) -> Result<Report> {
    let taken = taken(op);
    let log = Arc::new(Mutex::new(Vec::new()));
    // SAFETY: COM is initialised on this thread by the caller.
    let finished = unsafe {
        let engine: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        let extra = if silent {
            FOF_NO_UI
        } else {
            FILEOPERATION_FLAGS(0)
        };
        engine.SetOperationFlags(flags(op) | extra)?;
        if owner != 0 {
            engine.SetOwnerWindow(HWND(owner as *mut _))?;
        }
        let sink: IFileOperationProgressSink = Sink(log.clone()).into();
        let cookie = engine.Advise(&sink)?;
        queue(&engine, op)?;
        engine.PerformOperations()?;
        engine.Unadvise(cookie)?;
        !engine.GetAnyOperationsAborted()?.as_bool()
    };
    let raw = log
        .lock()
        .map(|mut l| std::mem::take(&mut *l))
        .unwrap_or_default();
    if let Op::Restore { pairs } = op {
        pairs.iter().for_each(|(now, _)| drop_recycle_record(now));
    }
    let (changes, replaced) = tidy(op, &taken, raw);
    Ok(Report {
        finished,
        changes,
        replaced,
    })
}

/// Runs to completion, showing Explorer's own dialogs unless `silent`. Blocks, so
/// call it from a worker thread.
pub fn run(op: &Op, owner: isize, silent: bool) -> Result<Report> {
    // SAFETY: paired with CoUninitialize below on this same thread.
    let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let result = perform(op, owner, silent);
    if started.is_ok() {
        // SAFETY: balances the successful CoInitializeEx above.
        unsafe { CoUninitialize() };
    }
    result
}

/// The operation that reverses `op`, given what it changed. `None` if it can't be.
pub fn inverse(op: &Op, changes: &[Change]) -> Option<Op> {
    let pairs = || -> Vec<(PathBuf, PathBuf)> {
        changes
            .iter()
            .filter_map(|c| Some((c.to.clone()?, c.from.clone()?)))
            .collect()
    };
    let created = || -> Vec<PathBuf> { changes.iter().filter_map(|c| c.to.clone()).collect() };
    match op {
        Op::Copy { .. } | Op::NewFolder { .. } | Op::NewFile { .. } => {
            let items = created();
            (!items.is_empty()).then_some(Op::Delete {
                items,
                permanent: false,
            })
        }
        Op::Delete {
            permanent: true, ..
        } => None,
        Op::Move { .. } | Op::Delete { .. } | Op::Rename { .. } | Op::Restore { .. } => {
            let pairs = pairs();
            (!pairs.is_empty()).then_some(Op::Restore { pairs })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("tern-{name}-{}", std::process::id()));
        // The engine reports long paths, and the temp folder may be a short one.
        fs::create_dir_all(&root).unwrap();
        let (a, b) = (root.join("a"), root.join("b"));
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        (root, a, b)
    }

    fn go(op: &Op) -> Report {
        let report = run(op, 0, true).unwrap();
        assert!(report.finished, "{op:?}");
        report
    }

    fn undo(op: &Op, report: &Report) {
        go(&inverse(op, &report.changes).expect("undoable"));
    }

    #[test]
    fn every_operation_reports_itself_and_can_be_undone() {
        let (root, a, b) = scratch("ops");
        let file = a.join("one.txt");
        fs::write(&file, "1").unwrap();

        let op = Op::Copy {
            items: vec![file.clone()],
            into: b.clone(),
        };
        let report = go(&op);
        assert_eq!(report.changes[0].to, Some(b.join("one.txt")));
        undo(&op, &report);
        assert!(file.exists() && !b.join("one.txt").exists());

        // A copy beside the original reports the new name Windows chose.
        let op = Op::Copy {
            items: vec![file.clone()],
            into: a.clone(),
        };
        let report = go(&op);
        let copy = report.changes[0].to.clone().unwrap();
        assert!(copy != file && copy.exists());
        undo(&op, &report);
        assert!(!copy.exists());

        for op in [
            Op::Move {
                items: vec![file.clone()],
                into: b.clone(),
            },
            Op::Rename {
                item: file.clone(),
                name: "two.txt".into(),
            },
            Op::Delete {
                items: vec![file.clone()],
                permanent: false,
            },
        ] {
            let report = go(&op);
            assert!(!file.exists(), "{op:?}");
            undo(&op, &report);
            assert_eq!(fs::read_to_string(&file).unwrap(), "1", "{op:?}");
        }

        let op = Op::NewFolder {
            parent: a.clone(),
            name: "New folder".into(),
        };
        let report = go(&op);
        assert!(a.join("New folder").is_dir());
        undo(&op, &report);
        assert!(!a.join("New folder").exists());

        let gone = Op::Delete {
            items: vec![file.clone()],
            permanent: true,
        };
        let report = go(&gone);
        assert!(!file.exists() && inverse(&gone, &report.changes).is_none());

        fs::remove_dir_all(&root).unwrap();
    }

    /// Undoing a merge must never delete what was there before.
    #[test]
    fn merging_into_an_existing_folder_is_not_undoable() {
        let (root, a, b) = scratch("merge");
        fs::create_dir_all(a.join("dir")).unwrap();
        fs::write(a.join("dir/new.txt"), "n").unwrap();
        fs::create_dir_all(b.join("dir")).unwrap();
        fs::write(b.join("dir/old.txt"), "o").unwrap();
        let op = Op::Copy {
            items: vec![a.join("dir")],
            into: b.clone(),
        };
        let report = go(&op);
        assert!(report.replaced);
        assert!(inverse(&op, &report.changes).is_none());
        assert!(b.join("dir/old.txt").exists());
        fs::remove_dir_all(&root).unwrap();
    }
}
