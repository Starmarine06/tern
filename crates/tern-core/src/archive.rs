//! Looking inside zip files and taking things out, read only.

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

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
