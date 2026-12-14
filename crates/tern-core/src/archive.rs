//! Looking inside zip files, taking things out and changing them.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use zip::ZipArchive;

use crate::Entry;

/// Splits `C:\a.zip\sub` into the archive and the folder inside it. `None` for
/// an ordinary path.
pub fn split(path: &Path) -> Option<(PathBuf, String)> {
    // Cheap test first: this is asked about every folder.
    if !path.to_string_lossy().to_ascii_lowercase().contains(".zip") {
        return None;
    }
    let archive = path
        .ancestors()
        .find(|a| a.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) && a.is_file())?;
    let inner = path.strip_prefix(archive).ok()?;
    let inner = inner.to_string_lossy().replace('\\', "/");
    Some((archive.to_path_buf(), inner))
}

fn open(archive: &Path) -> io::Result<ZipArchive<fs::File>> {
    ZipArchive::new(fs::File::open(archive)?).map_err(io::Error::other)
}

/// What is directly inside `folder` of the archive. Zips often leave folders
/// out of their index, so they are worked out from the file paths.
pub fn list(archive: &Path, folder: &str) -> io::Result<Vec<Entry>> {
    let mut zip = open(archive)?;
    let prefix = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    let mut found: BTreeMap<String, (bool, u64)> = BTreeMap::new();
    for i in 0..zip.len() {
        let file = zip.by_index_raw(i).map_err(io::Error::other)?;
        // Names that would escape the archive are never shown.
        if file.enclosed_name().is_none() {
            continue;
        }
        let name = file.name().map_err(io::Error::other)?.replace('\\', "/");
        let Some(rest) = name.strip_prefix(&prefix) else {
            continue;
        };
        match rest.split_once('/') {
            Some((child, _)) if !child.is_empty() => {
                found.insert(child.into(), (true, 0));
            }
            None if !rest.is_empty() => {
                found.insert(rest.into(), (false, file.size()));
            }
            _ => {}
        }
    }
    Ok(found
        .into_iter()
        .map(|(name, (is_dir, size))| Entry::plain(name, is_dir, size))
        .collect())
}

/// Copies the named items in `folder` of the archive into `into`, returning what
/// was made. Existing files are never overwritten.
pub fn extract(
    archive: &Path,
    folder: &str,
    names: &[String],
    into: &Path,
) -> io::Result<Vec<PathBuf>> {
    let mut zip = open(archive)?;
    let prefix = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).map_err(io::Error::other)?;
        let Some(safe) = file.enclosed_name() else {
            continue;
        };
        let name = safe.to_string_lossy().replace('\\', "/");
        let Some(rest) = name.strip_prefix(&prefix) else {
            continue;
        };
        let top = rest.split('/').next().unwrap_or_default();
        if !names.iter().any(|n| n == top) {
            continue;
        }
        let target = into.join(rest);
        if file.is_dir() {
            fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            io::copy(&mut file, &mut fs::File::create_new(&target)?)?;
        }
    }
    Ok(names
        .iter()
        .map(|n| into.join(n))
        .filter(|p| p.exists())
        .collect())
}

fn inside(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.into()
    } else {
        format!("{folder}/{name}")
    }
}

fn under(path: &str, item: &str) -> bool {
    path.strip_prefix(item)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// A change to an archive.
pub enum Change<'a> {
    /// Copy files and folders from disk into `folder`.
    Add(&'a [PathBuf]),
    NewFolder(&'a str),
    Delete(&'a [String]),
    Rename(&'a str, &'a str),
}

fn add_tree<W: io::Write + io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    from: &Path,
    name: String,
) -> io::Result<()> {
    let options = zip::write::SimpleFileOptions::default().large_file(true);
    if fs::symlink_metadata(from)?.is_dir() {
        zip.add_directory(name.clone(), options)
            .map_err(io::Error::other)?;
        for child in fs::read_dir(from)? {
            let child = child?;
            let below = format!("{name}/{}", child.file_name().to_string_lossy());
            add_tree(zip, &child.path(), below)?;
        }
    } else {
        zip.start_file(name, options).map_err(io::Error::other)?;
        io::copy(&mut fs::File::open(from)?, zip)?;
    }
    Ok(())
}

/// Applies `change` to what is in `folder` of the archive. The new archive is
/// written beside the old one and swapped in only once it is complete, so a
/// failure leaves the original as it was. Names that already exist are refused.
pub fn change(archive: &Path, folder: &str, change: Change) -> io::Result<()> {
    let mut old = open(archive)?;
    let taken: Vec<String> = list(archive, folder)?.into_iter().map(|e| e.key).collect();
    let refuse = |name: &str| {
        if taken.contains(&name.to_lowercase()) {
            Err(io::Error::other(format!("{name} is already in the zip")))
        } else {
            Ok(())
        }
    };
    match &change {
        Change::Add(items) => {
            for item in *items {
                let name = item.file_name().unwrap_or_default().to_string_lossy();
                refuse(&name)?;
                if archive.starts_with(item) {
                    return Err(io::Error::other("a zip can't be put inside itself"));
                }
            }
        }
        Change::NewFolder(name) => refuse(name)?,
        Change::Rename(from, to) if !from.eq_ignore_ascii_case(to) => refuse(to)?,
        _ => {}
    }
    let partial = archive.with_extension("zip.tern-partial");
    let written = (|| -> io::Result<()> {
        let mut new = zip::ZipWriter::new(fs::File::create_new(&partial)?);
        for i in 0..old.len() {
            let file = old.by_index_raw(i).map_err(io::Error::other)?;
            let name = file.name().map_err(io::Error::other)?.replace('\\', "/");
            let trimmed = name.trim_end_matches('/');
            let renamed = match &change {
                Change::Delete(names)
                    if names.iter().any(|n| under(trimmed, &inside(folder, n))) =>
                {
                    continue;
                }
                Change::Rename(from, to) if under(trimmed, &inside(folder, from)) => {
                    let rest = &name[inside(folder, from).len()..];
                    format!("{}{rest}", inside(folder, to))
                }
                _ => name.clone(),
            };
            // Copied still compressed, so nothing is unpacked and repacked.
            new.raw_copy_file_rename(file, renamed)
                .map_err(io::Error::other)?;
        }
        match change {
            Change::Add(items) => {
                for item in items {
                    let name = item.file_name().unwrap_or_default().to_string_lossy();
                    add_tree(&mut new, item, inside(folder, &name))?;
                }
            }
            Change::NewFolder(name) => {
                new.add_directory(
                    inside(folder, name),
                    zip::write::SimpleFileOptions::default(),
                )
                .map_err(io::Error::other)?;
            }
            _ => {}
        }
        new.finish().map_err(io::Error::other)?;
        Ok(())
    })();
    drop(old);
    let result = written.and_then(|()| fs::rename(&partial, archive));
    if result.is_err() {
        // Nothing to do if it was never made.
        let _ = fs::remove_file(&partial);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    #[test]
    fn adds_renames_and_deletes_without_losing_anything_else() {
        let root = std::env::temp_dir().join(format!("tern-zedit-{}", std::process::id()));
        fs::create_dir_all(root.join("src/sub")).unwrap();
        fs::write(root.join("src/sub/new.txt"), "new").unwrap();
        let path = root.join("a.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        for name in ["keep.txt", "old/one.txt", "old/two.txt"] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(b"hi").unwrap();
        }
        zip.finish().unwrap();
        let names = |folder: &str| -> Vec<String> {
            let mut list: Vec<_> = list(&path, folder)
                .unwrap()
                .into_iter()
                .map(|e| e.name)
                .collect();
            list.sort();
            list
        };

        change(&path, "", Change::Add(&[root.join("src")])).unwrap();
        change(&path, "", Change::Rename("old", "renamed")).unwrap();
        change(&path, "renamed", Change::Delete(&["one.txt".into()])).unwrap();
        change(&path, "", Change::NewFolder("empty")).unwrap();
        assert_eq!(names(""), ["empty", "keep.txt", "renamed", "src"]);
        assert_eq!(names("renamed"), ["two.txt"]);
        assert_eq!(names("src/sub"), ["new.txt"]);

        let before = fs::read(&path).unwrap();
        assert!(change(&path, "", Change::Rename("keep.txt", "src")).is_err());
        assert!(change(&path, "", Change::Add(&[root.join("src")])).is_err());
        assert!(change(&path, "", Change::Add(&[root.join("missing")])).is_err());
        assert_eq!(
            fs::read(&path).unwrap(),
            before,
            "a refused change does nothing"
        );
        assert!(!path.with_extension("zip.tern-partial").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn lists_and_extracts_without_escaping_or_overwriting() {
        let root = std::env::temp_dir().join(format!("tern-arch-{}", std::process::id()));
        fs::create_dir_all(root.join("out")).unwrap();
        let path = root.join("a.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        for name in [
            "top.txt",
            "docs/one.txt",
            "docs/deep/two.txt",
            "../evil.txt",
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(b"hi").unwrap();
        }
        zip.finish().unwrap();

        assert_eq!(
            split(&path.join("docs\\deep")),
            Some((path.clone(), "docs/deep".into()))
        );
        assert_eq!(split(&root), None);
        let names = |folder| -> Vec<(String, bool)> {
            let mut list = list(&path, folder).unwrap();
            list.sort_by(|a, b| a.name.cmp(&b.name));
            list.into_iter().map(|e| (e.name, e.is_dir)).collect()
        };
        assert_eq!(
            names(""),
            [("docs".into(), true), ("top.txt".into(), false)]
        );
        assert_eq!(
            names("docs"),
            [("deep".into(), true), ("one.txt".into(), false)]
        );

        let out = root.join("out");
        let made = extract(&path, "", &["docs".into()], &out).unwrap();
        assert_eq!(made, [out.join("docs")]);
        assert_eq!(
            fs::read_to_string(out.join("docs/deep/two.txt")).unwrap(),
            "hi"
        );
        assert!(
            extract(&path, "", &["docs".into()], &out).is_err(),
            "no overwrite"
        );
        extract(&path, "", &["..".into()], &out).unwrap();
        assert!(!root.join("evil.txt").exists());
        fs::remove_dir_all(&root).unwrap();
    }
}
