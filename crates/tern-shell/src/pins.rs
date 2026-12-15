//! What is pinned to the dock. It starts as a copy of the taskbar's pins and is
//! the dock's own from then on, so unpinning here changes nothing in Windows.

use std::path::{Path, PathBuf};

use tern_win::apps::{self, Pin};

fn file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Tern\\pins.txt"))
}

/// One pin to a line: what to open, then what to call it.
fn parse(text: &str) -> Vec<(PathBuf, String)> {
    text.lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(link, _)| !link.is_empty())
        .map(|(link, name)| (link.into(), name.to_owned()))
        .collect()
}

fn lines(pins: &[Pin]) -> String {
    pins.iter()
        .map(|p| format!("{}\t{}\n", p.link.display(), p.name))
        .collect()
}

/// The dock's pins, or the taskbar's the first time.
pub fn load() -> Vec<Pin> {
    let saved = file().and_then(|f| std::fs::read_to_string(f).ok());
    match saved {
        Some(text) => parse(&text)
            .into_iter()
            .map(|(link, name)| apps::pin(&link, name))
            .collect(),
        None => {
            let mut pins = apps::pins();
            prefer_tern(&mut pins);
            save(&pins);
            pins
        }
    }
}

/// The taskbar's File Explorer becomes Tern, once Tern is in the Start menu.
fn prefer_tern(pins: &mut [Pin]) {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return;
    };
    let tern = PathBuf::from(appdata).join("Microsoft\\Windows\\Start Menu\\Programs\\Tern.lnk");
    let explorer = pins.iter_mut().find(|p| {
        p.link
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("File Explorer.lnk"))
    });
    if let Some(pin) = explorer
        && tern.exists()
    {
        *pin = apps::pin(&tern, "Tern".into());
    }
}

pub fn save(pins: &[Pin]) {
    let Some(file) = file() else {
        return;
    };
    let written = file
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&file, lines(pins)));
    if let Err(err) = written {
        eprintln!("could not save the dock's pins: {err}");
    }
}

/// The name a file or folder goes by when pinned.
pub fn name_of(path: &Path) -> String {
    path.file_stem()
        .or_else(|| path.file_name())
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Puts a pin at this place. One already there moves instead of doubling.
pub fn insert(pins: &mut Vec<Pin>, at: usize, pin: Pin) {
    let mut at = at.min(pins.len());
    let same = |p: &Pin| {
        p.link
            .as_os_str()
            .eq_ignore_ascii_case(pin.link.as_os_str())
    };
    if let Some(old) = pins.iter().position(same) {
        pins.remove(old);
        at = at.min(pins.len());
    }
    pins.insert(at, pin);
}

/// Moves the pin at `from` to `to`. False if nothing changed.
pub fn shift(pins: &mut Vec<Pin>, from: usize, to: usize) -> bool {
    if from >= pins.len() {
        return false;
    }
    let to = to.min(pins.len() - 1);
    if from == to {
        return false;
    }
    let pin = pins.remove(from);
    pins.insert(to, pin);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(name: &str) -> Pin {
        Pin {
            name: name.into(),
            link: format!("C:\\{name}.lnk").into(),
            id: None,
            target: PathBuf::new(),
        }
    }

    fn names(pins: &[Pin]) -> String {
        pins.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn what_is_saved_reads_back() {
        let pins = [pin("a"), pin("b c")];
        let back = parse(&lines(&pins));
        assert_eq!(back[1], (PathBuf::from("C:\\b c.lnk"), "b c".to_owned()));
        assert_eq!(parse("\nnonsense\n\tno link\n"), []);
    }

    #[test]
    fn pinning_and_dragging_keep_one_of_each() {
        let mut pins = vec![pin("a"), pin("b"), pin("c")];
        insert(&mut pins, 9, pin("d"));
        assert_eq!(names(&pins), "abcd");
        insert(&mut pins, 0, pin("c"));
        assert_eq!(names(&pins), "cabd");
        assert!(shift(&mut pins, 0, 2));
        assert_eq!(names(&pins), "abcd");
        assert!(!shift(&mut pins, 3, 99) && !shift(&mut pins, 7, 0));
    }
}
