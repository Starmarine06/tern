//! Copies many small files several at a time.
//!
//! It only takes a job where nothing at the destination can be overwritten.
//! Everything else is left to Windows, which knows how to ask the user.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Below this many files Windows is quick enough, and its dialog is worth having.
pub const WORTHWHILE: usize = 64;
const THREADS: usize = 8;

#[derive(Debug)]
pub struct Plan {
    dirs: Vec<PathBuf>,
    files: Vec<(PathBuf, PathBuf)>,
    /// The new top-level items, one per thing the user copied.
    pub roots: Vec<(PathBuf, PathBuf)>,
}

impl Plan {
    pub fn files(&self) -> usize {
        self.files.len()
    }
}

fn walk(from: &Path, to: &Path, plan: &mut Plan) -> io::Result<bool> {
    let meta = fs::symlink_metadata(from)?;
    // Links and junctions need Windows' handling.
    if meta.file_type().is_symlink() {
        return Ok(false);
    }
    if !meta.is_dir() {
        plan.files.push((from.to_path_buf(), to.to_path_buf()));
        return Ok(true);
    }
    plan.dirs.push(to.to_path_buf());
    for child in fs::read_dir(from)? {
        let child = child?;
        if !walk(&child.path(), &to.join(child.file_name()), plan)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `None` if any destination name is taken, a folder would be copied into itself,
/// or the tree holds something unusual.
pub fn plan(items: &[PathBuf], into: &Path) -> Option<Plan> {
    let mut plan = Plan {
        dirs: Vec::new(),
        files: Vec::new(),
        roots: Vec::new(),
    };
    for item in items {
        let target = into.join(item.file_name()?);
        if target.exists() || into.starts_with(item) || plan.roots.iter().any(|r| r.1 == target) {
            return None;
        }
        if !walk(item, &target, &mut plan).ok()? {
            return None;
        }
        plan.roots.push((item.clone(), target));
    }
    Some(plan)
}

/// Copies everything in `plan`. `done` counts finished files for a progress bar.
pub fn run(plan: &Plan, done: &AtomicUsize, cancel: &AtomicBool) -> Result<(), String> {
    let fail = |path: &Path, err: io::Error| format!("Could not copy {}: {err}", path.display());
    for dir in &plan.dirs {
        fs::create_dir(dir).map_err(|e| fail(dir, e))?;
    }
    let next = AtomicUsize::new(0);
    let error = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..THREADS.min(plan.files.len()) {
            scope.spawn(|| {
                while !cancel.load(Ordering::Relaxed) {
                    let Some((from, to)) = plan.files.get(next.fetch_add(1, Ordering::Relaxed))
                    else {
                        break;
                    };
                    // `create_new` closes the gap between planning and copying.
                    let claimed = fs::File::create_new(to).map(drop);
                    if let Err(err) = claimed.and_then(|()| fs::copy(from, to).map(drop)) {
                        if let Ok(mut slot) = error.lock() {
                            slot.get_or_insert_with(|| fail(from, err));
                        }
                        cancel.store(true, Ordering::Relaxed);
                    } else {
                        done.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
        }
    });
    match error.into_inner() {
        Ok(Some(err)) => Err(err),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_a_tree_and_refuses_anything_that_would_overwrite() {
        let root = std::env::temp_dir().join(format!("tern-fast-{}", std::process::id()));
        let (from, to) = (root.join("from"), root.join("to"));
        fs::create_dir_all(from.join("sub/empty")).unwrap();
        fs::create_dir_all(&to).unwrap();
        for i in 0..100 {
            fs::write(from.join(format!("sub/{i}.txt")), i.to_string()).unwrap();
        }
        let items = vec![from.clone()];
        let ready = plan(&items, &to).unwrap();
        assert_eq!(ready.files(), 100);
        let done = AtomicUsize::new(0);
        run(&ready, &done, &AtomicBool::new(false)).unwrap();
        assert_eq!(done.load(Ordering::Relaxed), 100);
        assert_eq!(
            fs::read_to_string(to.join("from/sub/42.txt")).unwrap(),
            "42"
        );
        assert!(to.join("from/sub/empty").is_dir());

        assert!(plan(&items, &to).is_none(), "destination exists");
        assert!(plan(&items, &from.join("sub")).is_none(), "into itself");
        fs::remove_dir_all(&root).unwrap();
    }
}
