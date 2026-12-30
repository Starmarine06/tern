//! What the user has put at the right end of the dock: apps, files and folders,
//! one path to a line.

use std::path::{Path, PathBuf};

/// More than this and the pill runs into the dock.
pub const MOST: usize = 6;

fn file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Tern\\pill.txt"))
}

pub fn parse(text: &str) -> Vec<PathBuf> {
    let lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    lines.take(MOST).map(PathBuf::from).collect()
}

/// Adds at the end, unless it is there already or there is no room.
pub fn add(items: &mut Vec<PathBuf>, item: PathBuf) -> bool {
    let room = items.len() < MOST
        && !items
            .iter()
            .any(|i| i.as_os_str().eq_ignore_ascii_case(item.as_os_str()));
    if room {
        items.push(item);
    }
    room
}

pub fn load() -> Vec<PathBuf> {
    file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map_or_else(Vec::new, |t| parse(&t))
}

pub fn save(items: &[PathBuf]) {
    let Some(file) = file() else { return };
    let text: String = items
        .iter()
        .map(|i: &PathBuf| format!("{}\n", Path::display(i)))
        .collect();
    let made = file.parent().map_or(Ok(()), std::fs::create_dir_all);
    if let Err(err) = made.and_then(|()| std::fs::write(file, text)) {
        eprintln!("could not save what is on the pill: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_thing_is_added_once_and_only_while_there_is_room() {
        let mut items = parse("c:\\a.exe\n\n  c:\\b  \n");
        assert_eq!(items.len(), 2);
        assert!(!add(&mut items, "C:\\A.EXE".into()));
        for n in 0..MOST {
            add(&mut items, format!("c:\\{n}").into());
        }
        assert_eq!(items.len(), MOST);
    }
}
