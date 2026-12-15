//! Folder listing, sorting and filtering, with no UI code.

pub mod archive;
pub mod consume;
pub mod fastcopy;
pub mod recycle;
pub mod rename;
pub mod search;
mod select;

use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::Path;
use std::time::SystemTime;

pub use select::Selection;

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    /// Lowercased once at load time so sorting and filtering don't allocate.
    pub key: String,
    pub is_dir: bool,
    pub hidden: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub cloud: Cloud,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Size,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Folder,
    Picture,
    Video,
    Music,
    Archive,
    Code,
    App,
    Document,
    Other,
}

/// Where a OneDrive (or other cloud) file's contents are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Cloud {
    #[default]
    Local,
    /// Only a placeholder is here: reading it downloads it.
    Online,
    /// Marked to be kept on this PC.
    Kept,
}

impl Entry {
    /// An item that isn't a file on disk, such as one inside a zip.
    pub fn plain(name: String, is_dir: bool, size: u64) -> Self {
        Self {
            key: name.to_lowercase(),
            name,
            is_dir,
            hidden: false,
            size,
            modified: None,
            cloud: Cloud::Local,
        }
    }

    fn extension(&self) -> Option<&str> {
        let (stem, ext) = self.key.rsplit_once('.')?;
        (!stem.is_empty()).then_some(ext)
    }

    pub fn kind(&self) -> Kind {
        kind_of(&self.key, self.is_dir)
    }

    pub fn type_label(&self) -> String {
        match (self.is_dir, self.extension()) {
            (true, _) => "Folder".into(),
            (false, Some(ext)) if ext.eq_ignore_ascii_case("lnk") => "Shortcut".into(),
            (false, Some(ext)) if ext.eq_ignore_ascii_case("url") => "Internet shortcut".into(),
            (false, Some(ext)) => format!("{} file", ext.to_uppercase()),
            (false, None) => "File".into(),
        }
    }
}

/// The kind of a file, from its lowercased name.
pub fn kind_of(name: &str, is_dir: bool) -> Kind {
    if is_dir {
        return Kind::Folder;
    }
    let extension = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext,
        _ => "",
    };
    match extension {
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "heic" => Kind::Picture,
        "mp4" | "mkv" | "mov" | "avi" | "webm" => Kind::Video,
        "mp3" | "wav" | "flac" | "ogg" | "m4a" => Kind::Music,
        "zip" | "7z" | "rar" | "gz" | "tar" | "iso" => Kind::Archive,
        "rs" | "py" | "js" | "ts" | "c" | "cpp" | "h" | "cs" | "java" | "go" | "json" | "toml"
        | "html" | "css" | "ps1" | "sh" => Kind::Code,
        "exe" | "msi" | "bat" | "cmd" | "lnk" | "appx" | "msix" => Kind::App,
        "txt" | "md" | "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "csv" | "log" => {
            Kind::Document
        }
        _ => Kind::Other,
    }
}

pub fn list_dir(path: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in fs::read_dir(path)? {
        let item = item?;
        let name = item.file_name().to_string_lossy().into_owned();
        // On Windows this comes from the directory scan, with no extra disk call.
        let meta = item.metadata().ok();
        // Junctions and folder symlinks report as links, so follow those.
        let is_dir = match &meta {
            Some(m) if m.is_symlink() => item.path().is_dir(),
            Some(m) => m.is_dir(),
            None => false,
        };
        entries.push(Entry {
            key: name.to_lowercase(),
            is_dir,
            hidden: meta.as_ref().is_some_and(is_hidden),
            size: meta.as_ref().filter(|_| !is_dir).map_or(0, |m| m.len()),
            cloud: meta.as_ref().map(cloud).unwrap_or_default(),
            modified: meta.and_then(|m| m.modified().ok()),
            name,
        });
    }
    Ok(entries)
}

fn cloud_state(attributes: u32) -> Cloud {
    const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    const PINNED: u32 = 0x0008_0000;
    if attributes & RECALL_ON_DATA_ACCESS != 0 {
        Cloud::Online
    } else if attributes & PINNED != 0 {
        Cloud::Kept
    } else {
        Cloud::Local
    }
}

#[cfg(windows)]
fn cloud(meta: &fs::Metadata) -> Cloud {
    use std::os::windows::fs::MetadataExt;
    cloud_state(meta.file_attributes())
}

#[cfg(not(windows))]
fn cloud(_: &fs::Metadata) -> Cloud {
    cloud_state(0)
}

#[cfg(windows)]
fn is_hidden(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
}

#[cfg(not(windows))]
fn is_hidden(_: &fs::Metadata) -> bool {
    false
}

/// An entry for something outside the current folder, as in Recent and Gallery:
/// `name` is the full path, while sorting and filtering still use the file name.
pub fn entry_for(path: &Path) -> Option<Entry> {
    let meta = fs::metadata(path).ok()?;
    Some(Entry {
        name: path.to_string_lossy().into_owned(),
        key: path.file_name()?.to_string_lossy().to_lowercase(),
        is_dir: meta.is_dir(),
        hidden: is_hidden(&meta),
        size: if meta.is_dir() { 0 } else { meta.len() },
        modified: meta.modified().ok(),
        cloud: cloud(&meta),
    })
}

/// A folder on a server. Its details aren't read, which would mean a trip to the
/// server for every share.
pub fn share_entry(path: &Path) -> Entry {
    let name = path.to_string_lossy().into_owned();
    let share = name.rsplit('\\').next().unwrap_or_default().to_lowercase();
    Entry {
        key: share,
        name,
        is_dir: true,
        hidden: false,
        size: 0,
        modified: None,
        cloud: Cloud::Local,
    }
}

/// Pictures and videos under `root`, newest first, at most `limit`.
pub fn media(root: &Path, limit: usize) -> Vec<Entry> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        // Folders that can't be read are simply left out of the gallery.
        let Ok(listing) = fs::read_dir(&folder) else {
            continue;
        };
        for item in listing.flatten() {
            let Ok(kind) = item.file_type() else { continue };
            if kind.is_dir() {
                folders.push(item.path());
            } else if kind.is_file()
                && let Some(entry) = entry_for(&item.path())
                && matches!(entry.kind(), Kind::Picture | Kind::Video)
                && !entry.hidden
            {
                found.push(entry);
            }
        }
    }
    found.sort_by_key(|a| std::cmp::Reverse(a.modified));
    found.truncate(limit);
    found
}

/// Folders always come first; `ascending` only flips the order inside each group.
pub fn sort(entries: &mut [Entry], by: SortBy, ascending: bool) {
    entries.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            let order = match by {
                SortBy::Name => Ordering::Equal,
                SortBy::Size => a.size.cmp(&b.size),
                SortBy::Modified => a.modified.cmp(&b.modified),
            }
            .then_with(|| a.key.cmp(&b.key));
            if ascending { order } else { order.reverse() }
        })
    });
}

/// Indices of the entries to show.
pub fn visible(entries: &[Entry], show_hidden: bool) -> Vec<usize> {
    (0..entries.len())
        .filter(|&i| show_hidden || !entries[i].hidden)
        .collect()
}

/// Fills in `%NAME%` from the environment, leaving unknown names as typed.
pub fn expand(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        let Some(length) = rest[start + 1..].find('%') else {
            break;
        };
        let name = &rest[start + 1..start + 1 + length];
        out.push_str(&rest[..start]);
        match std::env::var(name) {
            Ok(value) if !name.is_empty() => out.push_str(&value),
            _ => out.push_str(&rest[start..start + length + 2]),
        }
        rest = &rest[start + length + 2..];
    }
    out + rest
}

/// Windows forbids these in a file name.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.ends_with('.')
        && !name
            .chars()
            .any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
}

/// "New folder", then "New folder (2)" and so on.
pub fn unique_name(entries: &[Entry], stem: &str, extension: &str) -> String {
    let taken = |name: &str| {
        let key = name.to_lowercase();
        entries.iter().any(|e| e.key == key)
    };
    std::iter::once(format!("{stem}{extension}"))
        .chain((2..).map(|n| format!("{stem} ({n}){extension}")))
        .find(|name| !taken(name))
        .expect("the numbers never run out")
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, is_dir: bool, size: u64) -> Entry {
        Entry {
            name: name.into(),
            key: name.to_lowercase(),
            is_dir,
            hidden: false,
            size,
            modified: None,
            cloud: Cloud::Local,
        }
    }

    fn names(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn folders_stay_first_in_both_directions() {
        let mut list = vec![
            entry("b.txt", false, 1),
            entry("Zed", true, 0),
            entry("A.txt", false, 9),
        ];
        sort(&mut list, SortBy::Name, true);
        assert_eq!(names(&list), ["Zed", "A.txt", "b.txt"]);
        sort(&mut list, SortBy::Size, false);
        assert_eq!(names(&list), ["Zed", "A.txt", "b.txt"]);
        sort(&mut list, SortBy::Size, true);
        assert_eq!(names(&list), ["Zed", "b.txt", "A.txt"]);
    }

    #[test]
    fn hidden_entries_are_left_out_unless_asked_for() {
        let mut list = vec![entry("a", false, 1), entry("b", false, 1)];
        list[1].hidden = true;
        assert_eq!(visible(&list, false), [0]);
        assert_eq!(visible(&list, true), [0, 1]);
    }

    #[test]
    fn lists_a_real_folder() {
        let dir = std::env::temp_dir().join(format!("tern-test-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.bin"), [0u8; 10]).unwrap();
        let mut list = list_dir(&dir).unwrap();
        sort(&mut list, SortBy::Name, true);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(names(&list), ["sub", "a.bin"]);
        assert_eq!(list[1].size, 10);
        assert!(list_dir(&dir).is_err());
    }

    #[test]
    fn names_file_types() {
        assert_eq!(entry("a.PNG", false, 0).kind(), Kind::Picture);
        assert_eq!(entry("a.PNG", false, 0).type_label(), "PNG file");
        assert_eq!(entry(".gitignore", false, 0).type_label(), "File");
        assert_eq!(entry("x.zip", true, 0).kind(), Kind::Folder);
    }

    #[test]
    fn checks_and_numbers_new_names() {
        assert!(valid_name("a b.txt"));
        for bad in ["", "a/b", "a:b", "what?", "dot."] {
            assert!(!valid_name(bad), "{bad}");
        }
        let taken = [
            entry("new folder", true, 0),
            entry("New folder (2)", true, 0),
        ];
        assert_eq!(unique_name(&taken, "New folder", ""), "New folder (3)");
        assert_eq!(unique_name(&taken, "New file", ".txt"), "New file.txt");
    }

    #[test]
    fn gallery_finds_media_in_subfolders() {
        let dir = std::env::temp_dir().join(format!("tern-media-{}", std::process::id()));
        fs::create_dir_all(dir.join("trip")).unwrap();
        fs::write(dir.join("trip/Beach.JPG"), "x").unwrap();
        fs::write(dir.join("notes.txt"), "x").unwrap();
        let found = media(&dir, 10);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].key, "beach.jpg");
        assert!(found[0].name.ends_with("Beach.JPG") && found[0].name.len() > 9);
    }

    #[test]
    fn expands_environment_names_only_when_they_exist() {
        let temp = std::env::var("TEMP").unwrap();
        assert_eq!(expand("%TEMP%\\x"), format!("{temp}\\x"));
        assert_eq!(expand("%nope_404%\\100%"), "%nope_404%\\100%");
    }

    #[test]
    fn reads_cloud_attributes() {
        assert_eq!(cloud_state(0x20), Cloud::Local);
        assert_eq!(cloud_state(0x0040_0020), Cloud::Online);
        assert_eq!(cloud_state(0x0008_0020), Cloud::Kept);
    }

    #[test]
    fn formats_sizes() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(3 * 1024 * 1024 * 1024), "3.0 GB");
    }
}
