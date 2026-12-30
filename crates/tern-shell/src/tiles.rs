//! What can sit among the quick settings, and which of them the user kept.
//! `%APPDATA%\Tern\tiles.txt` holds one per line: a name from the list below,
//! or the full path of a file or program of their own.

use std::path::{Path, PathBuf};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_CONTROL, VK_LWIN, VK_OEM_PERIOD, VK_OEM_PLUS, VK_SHIFT,
};

/// Far more than fit on screen together.
pub const MOST: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    Wifi,
    Bluetooth,
    Airplane,
    Night,
    Dark,
    Mic,
    Awake,
    Power,
}

#[derive(Clone, Copy, Debug)]
pub enum Act {
    Switch(Switch),
    /// Keys Windows already answers to.
    Keys(&'static [u16]),
    /// A program or a page.
    Open(&'static str),
    Lock,
    /// The dock's own list of Wi-Fi networks.
    Networks,
    /// The dock's theme editor.
    Themes,
    Sleep,
    ScreenOff,
}

pub struct Known {
    pub id: &'static str,
    pub symbol: &'static str,
    pub label: &'static str,
    pub act: Act,
}

const fn known(id: &'static str, symbol: &'static str, label: &'static str, act: Act) -> Known {
    Known {
        id,
        symbol,
        label,
        act,
    }
}

const S: u16 = b'S' as u16;

pub const KNOWN: [Known; 30] = [
    known("wifi", "\u{E701}", "Wi-Fi", Act::Switch(Switch::Wifi)),
    known(
        "bluetooth",
        "\u{E702}",
        "Bluetooth",
        Act::Switch(Switch::Bluetooth),
    ),
    known(
        "airplane",
        "\u{E709}",
        "Airplane",
        Act::Switch(Switch::Airplane),
    ),
    known(
        "night",
        "\u{E793}",
        "Night light",
        Act::Switch(Switch::Night),
    ),
    known("dark", "\u{E708}", "Dark mode", Act::Switch(Switch::Dark)),
    known("mic", "\u{E720}", "Microphone", Act::Switch(Switch::Mic)),
    known(
        "awake",
        "\u{EC32}",
        "Keep awake",
        Act::Switch(Switch::Awake),
    ),
    known(
        "power",
        "\u{EC4A}",
        "Power mode",
        Act::Switch(Switch::Power),
    ),
    known(
        "snip",
        "\u{E7A8}",
        "Screenshot",
        Act::Keys(&[VK_LWIN, VK_SHIFT, S]),
    ),
    known(
        "project",
        "\u{E7F4}",
        "Project",
        Act::Keys(&[VK_LWIN, b'P' as u16]),
    ),
    known(
        "cast",
        "\u{E7F5}",
        "Cast",
        Act::Keys(&[VK_LWIN, b'K' as u16]),
    ),
    known("networks", "\u{E774}", "Networks", Act::Networks),
    known("theme", "\u{E790}", "Theme", Act::Themes),
    known(
        "captions",
        "\u{E7F0}",
        "Captions",
        Act::Keys(&[VK_LWIN, VK_CONTROL, b'L' as u16]),
    ),
    known(
        "clipboard",
        "\u{E77F}",
        "Clipboard",
        Act::Keys(&[VK_LWIN, b'V' as u16]),
    ),
    known(
        "emoji",
        "\u{E76E}",
        "Emoji",
        Act::Keys(&[VK_LWIN, VK_OEM_PERIOD]),
    ),
    known(
        "magnifier",
        "\u{E71E}",
        "Magnifier",
        Act::Keys(&[VK_LWIN, VK_OEM_PLUS]),
    ),
    known("keyboard", "\u{E765}", "Keyboard", Act::Open("osk.exe")),
    known("screenoff", "\u{E7FB}", "Screen off", Act::ScreenOff),
    known("lock", "\u{E72E}", "Lock", Act::Lock),
    known("sleep", "\u{E823}", "Sleep", Act::Sleep),
    known(
        "taskmanager",
        "\u{E9D9}",
        "Task Mgr",
        Act::Open("taskmgr.exe"),
    ),
    known(
        "calculator",
        "\u{E8EF}",
        "Calculator",
        Act::Open("calc.exe"),
    ),
    known(
        "hotspot",
        "\u{E704}",
        "Hotspot",
        Act::Open("ms-settings:network-mobilehotspot"),
    ),
    known(
        "saver",
        "\u{E83F}",
        "Saver",
        Act::Open("ms-settings:batterysaver"),
    ),
    known(
        "accessibility",
        "\u{E776}",
        "Accessibility",
        Act::Open("ms-settings:easeofaccess"),
    ),
    known(
        "quiet",
        "\u{E7ED}",
        "Do not disturb",
        Act::Open("ms-settings:notifications"),
    ),
    known("sound", "\u{E767}", "Sound", Act::Open("ms-settings:sound")),
    known(
        "display",
        "\u{E7F8}",
        "Display",
        Act::Open("ms-settings:display"),
    ),
    known(
        "settings",
        "\u{E713}",
        "Settings",
        Act::Open("ms-settings:"),
    ),
];

/// What a new user sees.
const FIRST: [&str; 12] = [
    "wifi",
    "bluetooth",
    "airplane",
    "night",
    "dark",
    "mic",
    "awake",
    "power",
    "snip",
    "project",
    "cast",
    "networks",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tile {
    /// A place in `KNOWN`.
    Known(usize),
    Own(PathBuf),
}

impl Tile {
    pub fn line(&self) -> String {
        match self {
            Self::Known(n) => KNOWN[*n].id.to_owned(),
            Self::Own(path) => path.to_string_lossy().into_owned(),
        }
    }
}

fn find(id: &str) -> Option<Tile> {
    KNOWN.iter().position(|k| k.id == id).map(Tile::Known)
}

pub fn parse(text: &str) -> Vec<Tile> {
    let mut tiles = Vec::new();
    for line in text.lines().map(str::trim) {
        let tile = find(line).or_else(|| {
            let path = Path::new(line);
            path.is_absolute().then(|| Tile::Own(path.to_path_buf()))
        });
        if let Some(tile) = tile
            && !tiles.contains(&tile)
            && tiles.len() < MOST
        {
            tiles.push(tile);
        }
    }
    tiles
}

/// Those in `KNOWN` that are not on show.
pub fn spare(shown: &[Tile]) -> Vec<Tile> {
    (0..KNOWN.len())
        .map(Tile::Known)
        .filter(|t| !shown.contains(t))
        .collect()
}

fn file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Tern\\tiles.txt"))
}

pub fn load() -> Vec<Tile> {
    let saved = file().and_then(|f| std::fs::read_to_string(f).ok());
    match saved {
        Some(text) => parse(&text),
        None => FIRST.iter().filter_map(|id| find(id)).collect(),
    }
}

pub fn save(tiles: &[Tile]) {
    let Some(file) = file() else {
        return;
    };
    if let Some(folder) = file.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let text: String = tiles.iter().map(|t| t.line() + "\n").collect();
    let _ = std::fs::write(file, text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_known_names_and_own_files_once_each() {
        let tiles = parse("wifi\r\nnonsense\nC:\\a.exe\nwifi\n..\\b.exe\n");
        let lines: Vec<String> = tiles.iter().map(Tile::line).collect();
        assert_eq!(lines, ["wifi", "C:\\a.exe"]);
        assert_eq!(spare(&tiles).len(), KNOWN.len() - 1);
        assert_eq!(FIRST.iter().filter_map(|id| find(id)).count(), FIRST.len());
    }
}
