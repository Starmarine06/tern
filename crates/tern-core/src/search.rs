//! Finding files by name, either by walking a folder or from an index of the
//! whole PC. Neither needs administrator rights.

use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use crate::{Kind, kind_of};

const THREADS: usize = 8;
/// Folders that are never searched: they hold deleted files and system records.
const SKIPPED: [&str; 2] = ["$recycle.bin", "system volume information"];
/// Matches under these rank lower: they are rarely what someone is looking for.
const NOISY: [&str; 6] = [
    "\\windows\\",
    "\\appdata\\",
    "\\node_modules\\",
    "\\programdata\\",
    "\\target\\",
    // Tool caches such as .cargo, .git and .vscode.
    "\\.",
];

/// What was typed: every word must appear in the name. `ext:pdf`, `*.pdf` and
/// `kind:picture` narrow it further.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Query {
    words: Vec<String>,
    extension: Option<String>,
    kind: Option<Kind>,
    min_size: Option<u64>,
    max_size: Option<u64>,
    /// Changed within this long.
    within: Option<Duration>,
    /// Lowercased text the file must contain.
    contents: Option<String>,
}

/// Larger files are not read when searching contents.
const READABLE: u64 = 4 << 20;

fn bytes(text: &str) -> Option<u64> {
    let split = text
        .find(|c: char| c.is_ascii_alphabetic())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let scale: u64 = match unit {
        "" | "b" => 1,
        "k" | "kb" => 1 << 10,
        "m" | "mb" => 1 << 20,
        "g" | "gb" => 1 << 30,
        _ => return None,
    };
    let number: f64 = number.parse().ok()?;
    Some((number * scale as f64) as u64)
}

impl Query {
    /// `None` if nothing searchable was typed.
    pub fn parse(text: &str) -> Option<Self> {
        let mut query = Self::default();
        let mut text = text.to_lowercase();
        // Everything after `content:` is one phrase, spaces included.
        if let Some(at) = text.find("content:") {
            let phrase = text[at + 8..].trim().trim_matches('"').to_owned();
            query.contents = (!phrase.is_empty()).then_some(phrase);
            text.truncate(at);
        }
        for word in text.split_whitespace() {
            if let Some(ext) = word
                .strip_prefix("ext:")
                .or_else(|| word.strip_prefix("*."))
            {
                query.extension = (!ext.is_empty()).then(|| ext.trim_start_matches('.').into());
            } else if let Some(size) = word.strip_prefix("size:") {
                if let Some(least) = size.strip_prefix('>') {
                    query.min_size = bytes(least);
                } else if let Some(most) = size.strip_prefix('<') {
                    query.max_size = bytes(most);
                }
            } else if let Some(age) = word.strip_prefix("date:") {
                let days = match age {
                    "today" => Some(1),
                    "week" => Some(7),
                    "month" => Some(31),
                    "year" => Some(366),
                    _ => None,
                };
                query.within = days.map(|d| Duration::from_secs(d * 86_400));
            } else if let Some(kind) = word.strip_prefix("kind:") {
                query.kind = match kind {
                    "folder" => Some(Kind::Folder),
                    "picture" | "image" | "photo" => Some(Kind::Picture),
                    "video" => Some(Kind::Video),
                    "music" | "audio" => Some(Kind::Music),
                    "zip" | "archive" => Some(Kind::Archive),
                    "code" => Some(Kind::Code),
                    "app" => Some(Kind::App),
                    "document" | "doc" => Some(Kind::Document),
                    _ => None,
                };
            } else {
                query.words.push(word.into());
            }
        }
        (query != Self::default()).then_some(query)
    }

    /// Size, date and contents aren't in the index, so these read the disk.
    pub fn needs_disk(&self) -> bool {
        self.min_size.is_some()
            || self.max_size.is_some()
            || self.within.is_some()
            || self.contents.is_some()
    }

    /// The checks that need the file itself, made after the name has matched.
    fn matches_file(&self, path: &Path, meta: &fs::Metadata) -> bool {
        let sized = self.min_size.is_some() || self.max_size.is_some();
        if (sized || self.contents.is_some()) && meta.is_dir() {
            return false;
        }
        if self.min_size.is_some_and(|m| meta.len() < m)
            || self.max_size.is_some_and(|m| meta.len() > m)
        {
            return false;
        }
        if let Some(within) = self.within {
            let age = meta.modified().ok().and_then(|m| m.elapsed().ok());
            if age.is_none_or(|a| a > within) {
                return false;
            }
        }
        let Some(phrase) = &self.contents else {
            return true;
        };
        // Reading an online-only file would download it.
        if meta.len() > READABLE || crate::cloud(meta) == crate::Cloud::Online {
            return false;
        }
        fs::read(path).is_ok_and(|data| {
            !data.contains(&0)
                && String::from_utf8_lossy(&data)
                    .to_lowercase()
                    .contains(phrase)
        })
    }

    /// How well a lowercased name matches; lower is better. `None` if it doesn't.
    pub fn score(&self, name: &str, is_dir: bool) -> Option<u32> {
        if let Some(wanted) = &self.extension {
            let found = name.rsplit_once('.').map(|(_, e)| e);
            if is_dir || found != Some(wanted) {
                return None;
            }
        }
        if let Some(kind) = self.kind
            && kind_of(name, is_dir) != kind
        {
            return None;
        }
        let mut score = 0;
        for word in &self.words {
            let at = name.find(word.as_str())?;
            let starts_word = name[..at]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric());
            score += match (at, starts_word) {
                (0, _) => 0,
                (_, true) => 100,
                _ => 200,
            };
        }
        let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
        if self.words.len() == 1 && (name == self.words[0] || stem == self.words[0]) {
            return Some(0);
        }
        // Among equals, the shorter name is the closer match.
        Some(10 + score + name.len().min(90) as u32)
    }
}

/// Extra cost for where a match lives: deeper and system folders sink.
fn place(path: &str) -> u32 {
    let path = path.to_lowercase();
    // Each noisy level adds up, so a package cache inside AppData sinks further.
    let noise = 400 * NOISY.iter().filter(|n| path.contains(*n)).count() as u32;
    noise + 3 * path.matches('\\').count() as u32
}

/// Best matches first.
fn rank(mut found: Vec<(u32, PathBuf)>, limit: usize) -> Vec<PathBuf> {
    for (score, path) in &mut found {
        *score += place(&path.to_string_lossy());
    }
    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    found.truncate(limit);
    found.into_iter().map(|f| f.1).collect()
}

struct Child {
    name: String,
    is_dir: bool,
    hidden: bool,
}

fn children(folder: &Path) -> Vec<Child> {
    // Folders that can't be opened are simply not searched.
    let Ok(listing) = fs::read_dir(folder) else {
        return Vec::new();
    };
    listing
        .flatten()
        .filter_map(|item| {
            let kind = item.file_type().ok()?;
            let meta = item.metadata().ok();
            Some(Child {
                name: item.file_name().to_string_lossy().into_owned(),
                // Links and junctions are listed but never followed.
                is_dir: kind.is_dir(),
                hidden: meta.as_ref().is_some_and(crate::is_hidden),
            })
        })
        .collect()
}

/// Visits every folder under `roots`, several at a time. `visit` gets a folder's
/// contents with its tag and returns the subfolders to go into.
fn walk<T: Send>(
    roots: Vec<(PathBuf, T)>,
    cancel: &AtomicBool,
    visit: impl Fn(&Path, &T, Vec<Child>) -> Vec<(PathBuf, T)> + Sync,
) {
    struct Queue<T> {
        folders: VecDeque<(PathBuf, T)>,
        busy: usize,
    }
    let queue = Mutex::new(Queue {
        folders: roots.into(),
        busy: 0,
    });
    let changed = Condvar::new();
    std::thread::scope(|scope| {
        for _ in 0..THREADS {
            scope.spawn(|| {
                loop {
                    let next = {
                        let Ok(mut q) = queue.lock() else { return };
                        loop {
                            if cancel.load(Ordering::Relaxed) {
                                return;
                            }
                            if let Some(folder) = q.folders.pop_front() {
                                q.busy += 1;
                                break folder;
                            }
                            if q.busy == 0 {
                                return;
                            }
                            let Ok(woken) = changed.wait(q) else { return };
                            q = woken;
                        }
                    };
                    let more = visit(&next.0, &next.1, children(&next.0));
                    let Ok(mut q) = queue.lock() else { return };
                    q.folders.extend(more);
                    q.busy -= 1;
                    changed.notify_all();
                }
            });
        }
    });
}

fn searched(name: &str) -> bool {
    !SKIPPED.iter().any(|s| name.eq_ignore_ascii_case(s))
}

/// Searches one folder directly, handing over matches as they turn up.
pub fn walk_find(
    root: &Path,
    query: &Query,
    hidden: bool,
    cancel: &AtomicBool,
    found: impl Fn(Vec<(u32, PathBuf)>) + Sync,
) {
    walk(
        vec![(root.to_path_buf(), ())],
        cancel,
        |folder, (), list| {
            let mut hits = Vec::new();
            let mut next = Vec::new();
            for child in list {
                if child.hidden && !hidden {
                    continue;
                }
                if let Some(score) = query.score(&child.name.to_lowercase(), child.is_dir) {
                    let path = folder.join(&child.name);
                    let fits = !query.needs_disk()
                        || fs::metadata(&path).is_ok_and(|m| query.matches_file(&path, &m));
                    if fits {
                        let score = score + place(&path.to_string_lossy());
                        hits.push((score, path));
                    }
                }
                if child.is_dir && searched(&child.name) {
                    next.push((folder.join(&child.name), ()));
                }
            }
            if !hits.is_empty() {
                found(hits);
            }
            next
        },
    );
}

const NO_PARENT: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct Item {
    parent: u32,
    start: u32,
    len: u16,
    is_dir: bool,
    hidden: bool,
}

/// Every file name under some folders, held compactly: each item stores its own
/// name and the number of its parent.
#[derive(Default)]
pub struct Index {
    items: Vec<Item>,
    names: String,
}

/// Start of a saved index; the digit changes with the layout.
const MAGIC: &[u8; 8] = b"TERNIDX1";
const RECORD: usize = 11;

/// Lowercases into a reused buffer, so searching doesn't allocate per name.
fn fold<'a>(name: &str, into: &'a mut String) -> &'a str {
    into.clear();
    if name.is_ascii() {
        into.push_str(name);
        into.make_ascii_lowercase();
    } else {
        into.extend(name.chars().flat_map(char::to_lowercase));
    }
    into
}

impl Index {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Roughly the memory held.
    pub fn bytes(&self) -> usize {
        self.items.capacity() * size_of::<Item>() + self.names.capacity()
    }

    fn push(&mut self, parent: u32, name: &str, is_dir: bool, hidden: bool) -> u32 {
        let item = Item {
            parent,
            start: self.names.len() as u32,
            len: name.len().min(u16::MAX as usize) as u16,
            is_dir,
            hidden,
        };
        self.names.push_str(name);
        self.items.push(item);
        self.items.len() as u32 - 1
    }

    /// `count` rises as items are found, for a progress note.
    pub fn build(roots: &[PathBuf], count: &AtomicUsize, cancel: &AtomicBool) -> Self {
        let index = Mutex::new(Self::default());
        let starts = match index.lock() {
            Ok(mut index) => roots
                .iter()
                .map(|r| {
                    let name = r.to_string_lossy();
                    let id = index.push(NO_PARENT, name.trim_end_matches('\\'), true, false);
                    (r.clone(), id)
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        walk(starts, cancel, |folder, &parent, list| {
            count.fetch_add(list.len(), Ordering::Relaxed);
            let mut next = Vec::new();
            let Ok(mut index) = index.lock() else {
                return next;
            };
            for child in list {
                let id = index.push(parent, &child.name, child.is_dir, child.hidden);
                if child.is_dir && searched(&child.name) {
                    next.push((folder.join(&child.name), id));
                }
            }
            next
        });
        let mut index = index.into_inner().unwrap_or_default();
        index.items.shrink_to_fit();
        index.names.shrink_to_fit();
        index
    }

    /// Writes the index so the next run can search at once.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut data = Vec::with_capacity(16 + self.items.len() * RECORD + self.names.len());
        data.extend_from_slice(MAGIC);
        data.extend_from_slice(&(self.items.len() as u64).to_le_bytes());
        for item in &self.items {
            data.extend_from_slice(&item.parent.to_le_bytes());
            data.extend_from_slice(&item.start.to_le_bytes());
            data.extend_from_slice(&item.len.to_le_bytes());
            data.push(u8::from(item.is_dir) | (u8::from(item.hidden) << 1));
        }
        data.extend_from_slice(self.names.as_bytes());
        // Written aside and renamed, so a crash can't leave half a file.
        let partial = file.with_extension("partial");
        fs::write(&partial, data)?;
        fs::rename(partial, file)
    }

    /// `None` if the file is missing, from another version or damaged.
    pub fn load(file: &Path) -> Option<Self> {
        let data = fs::read(file).ok()?;
        let rest = data.strip_prefix(MAGIC)?;
        let (count, rest) = rest.split_first_chunk::<8>()?;
        let count = usize::try_from(u64::from_le_bytes(*count)).ok()?;
        let (records, names) = rest.split_at_checked(count.checked_mul(RECORD)?)?;
        let names = String::from_utf8(names.to_vec()).ok()?;
        let mut items = Vec::with_capacity(count);
        for (id, record) in records.as_chunks::<RECORD>().0.iter().enumerate() {
            let item = Item {
                parent: u32::from_le_bytes(record[0..4].try_into().ok()?),
                start: u32::from_le_bytes(record[4..8].try_into().ok()?),
                len: u16::from_le_bytes(record[8..10].try_into().ok()?),
                is_dir: record[10] & 1 != 0,
                hidden: record[10] & 2 != 0,
            };
            // Parents come first, which also rules out loops.
            let sound = item.parent == NO_PARENT || (item.parent as usize) < id;
            let end = (item.start as usize).checked_add(item.len as usize)?;
            if !sound || names.get(item.start as usize..end).is_none() {
                return None;
            }
            items.push(item);
        }
        Some(Self { items, names })
    }

    fn name(&self, item: &Item) -> &str {
        let start = item.start as usize;
        &self.names[start..start + item.len as usize]
    }

    fn path(&self, id: u32) -> PathBuf {
        let mut parts = Vec::new();
        let mut at = id;
        while at != NO_PARENT {
            let item = &self.items[at as usize];
            parts.push(self.name(item));
            at = item.parent;
        }
        parts.reverse();
        let mut path = parts.join("\\");
        // A bare drive letter means "current folder there", not its root.
        if parts.len() == 1 {
            path.push('\\');
        }
        PathBuf::from(path)
    }

    /// The best `limit` matches, optionally only inside `scope`.
    pub fn find(
        &self,
        query: &Query,
        hidden: bool,
        scope: Option<&Path>,
        limit: usize,
    ) -> Vec<PathBuf> {
        let per_thread = self.items.len() / THREADS + 1;
        let mut found: Vec<(u32, u32)> = std::thread::scope(|threads| {
            let workers: Vec<_> = self
                .items
                .chunks(per_thread)
                .enumerate()
                .map(|(n, chunk)| {
                    threads.spawn(move || {
                        let mut buffer = String::new();
                        chunk
                            .iter()
                            .enumerate()
                            .filter(|(_, item)| {
                                item.parent != NO_PARENT && (hidden || !item.hidden)
                            })
                            .filter_map(|(i, item)| {
                                let name = fold(self.name(item), &mut buffer);
                                let score = query.score(name, item.is_dir)?;
                                Some((score, (n * per_thread + i) as u32))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            workers
                .into_iter()
                .flat_map(|w| w.join().unwrap_or_default())
                .collect()
        });
        // Building paths is the costly part, so only the most promising get one.
        found.sort_unstable();
        let inside = scope.map(|s| {
            let mut prefix = s.to_string_lossy().to_lowercase();
            if !prefix.ends_with('\\') {
                prefix.push('\\');
            }
            prefix
        });
        let paths = found
            .into_iter()
            .map(|(score, id)| (score, self.path(id)))
            .filter(|(_, path)| {
                inside
                    .as_ref()
                    .is_none_or(|p| path.to_string_lossy().to_lowercase().starts_with(p))
            })
            .take(limit.saturating_mul(4))
            .collect();
        rank(paths, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(text: &str) -> Query {
        Query::parse(text).unwrap()
    }

    fn tree(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("tern-search-{name}-{}", std::process::id()));
        fs::create_dir_all(root.join("docs/Old")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        for file in [
            "docs/Report.pdf",
            "docs/Old/annual report 2024.txt",
            "docs/Old/unreported.txt",
            "node_modules/pkg/report.js",
            "Ünïcode Report.png",
        ] {
            fs::write(root.join(file), "x").unwrap();
        }
        root
    }

    fn names(paths: &[PathBuf]) -> Vec<String> {
        paths
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn parses_words_and_filters() {
        assert_eq!(Query::parse("   "), None);
        assert_eq!(q("*.PDF"), q("ext:.pdf"));
        assert!(q("rep kind:picture").score("report.png", false).is_some());
        assert!(q("rep kind:picture").score("report.pdf", false).is_none());
        assert!(q("ext:pdf").score("a.pdf", true).is_none());
        assert!(
            q("2024 annual")
                .score("annual report 2024.txt", false)
                .is_some()
        );
    }

    #[test]
    fn exact_beats_start_beats_middle() {
        let score = |name| q("report").score(name, false).unwrap();
        assert!(score("report.pdf") < score("reports.pdf"));
        assert!(score("reports.pdf") < score("annual report.pdf"));
        assert!(score("annual report.pdf") < score("unreported.pdf"));
    }

    #[test]
    fn index_and_walk_agree_and_rank_useful_matches_first() {
        let root = tree("both");
        let count = AtomicUsize::new(0);
        let index = Index::build(std::slice::from_ref(&root), &count, &AtomicBool::new(false));
        assert_eq!(count.load(Ordering::Relaxed), 9);

        let found = index.find(&q("report"), false, None, 100);
        assert_eq!(found[0], root.join("docs\\Report.pdf"));
        assert_eq!(*names(&found).last().unwrap(), "report.js", "noise sinks");
        assert!(found.iter().all(|p| p.exists()), "{found:?}");

        let walked = Mutex::new(Vec::new());
        walk_find(
            &root,
            &q("report"),
            false,
            &AtomicBool::new(false),
            |hits| {
                walked.lock().unwrap().extend(hits);
            },
        );
        let walked = rank_again(walked.into_inner().unwrap());
        let mut a = names(&walked);
        let mut b = names(&found);
        a.sort();
        b.sort();
        assert_eq!(a, b);

        let scoped = index.find(&q("report"), false, Some(&root.join("docs\\Old")), 100);
        assert_eq!(scoped.len(), 2);
        assert_eq!(index.find(&q("ünïcode"), false, None, 100).len(), 1);
        assert_eq!(index.find(&q("report"), false, None, 2).len(), 2);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_saved_index_loads_and_a_damaged_one_is_refused() {
        let root = tree("save");
        let index = Index::build(
            std::slice::from_ref(&root),
            &AtomicUsize::new(0),
            &AtomicBool::new(false),
        );
        let file = root.join("saved/index.bin");
        index.save(&file).unwrap();
        let loaded = Index::load(&file).unwrap();
        assert_eq!(
            loaded.find(&q("report"), false, None, 10),
            index.find(&q("report"), false, None, 10)
        );
        let good = fs::read(&file).unwrap();
        for bad in [&good[..20], b"not an index", &[0xFF; 64]] {
            fs::write(&file, bad).unwrap();
            assert!(Index::load(&file).is_none());
        }
        // A record pointing past the names must not be trusted.
        let mut broken = good.clone();
        broken[16 + 4..16 + 8].copy_from_slice(&u32::MAX.to_le_bytes());
        fs::write(&file, broken).unwrap();
        assert!(Index::load(&file).is_none());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn filters_by_size_date_and_contents() {
        let root = tree("filters");
        fs::write(root.join("docs/big.log"), vec![b'x'; 3000]).unwrap();
        fs::write(root.join("docs/note.md"), "The Quarterly Numbers").unwrap();
        let find = |text: &str| {
            let hits = Mutex::new(Vec::new());
            walk_find(&root, &q(text), false, &AtomicBool::new(false), |h| {
                hits.lock().unwrap().extend(h);
            });
            names(&rank_again(hits.into_inner().unwrap()))
        };
        assert_eq!(find("size:>2kb"), ["big.log"]);
        assert_eq!(find("note content:quarterly numbers"), ["note.md"]);
        assert!(find("content:absent phrase").is_empty());
        assert_eq!(find("big date:today"), ["big.log"]);
        assert!(q("content:x").needs_disk() && !q("report").needs_disk());
        fs::remove_dir_all(&root).unwrap();
    }

    fn rank_again(found: Vec<(u32, PathBuf)>) -> Vec<PathBuf> {
        found.into_iter().map(|f| f.1).collect()
    }
}
