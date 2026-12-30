//! Dock themes: a few built-in looks, and theme files that can be saved from the
//! dock and shared. A theme file only ever sets the colour, opacity and size of
//! the dock. It is untrusted input, so it is read strictly and its numbers are
//! clamped; anything else in it is an error.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MessageBoxW,
};

use crate::look::{CLEAREST, Look, ROUNDEST, SIZES};
use crate::tray;

/// Menu ids. Built-in themes take `FIRST_ID..FIRST_ID + BUILT_IN.len()`.
pub const FIRST_ID: usize = 400;
pub const SAVE_ID: usize = 410;
pub const LOAD_ID: usize = 411;

const MAGIC: &str = "tern-theme 1";
/// Far more than any theme needs; anything bigger is not one.
const LIMIT: usize = 1024;
const EXTENSION: &str = "ternheme";

/// The look a theme sets. Sign-in and animations are never part of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// `0xRRGGBB`.
    pub color: u32,
    /// Percent solid.
    pub opacity: u32,
    /// Percent of the full size.
    pub size: u32,
    /// The colour of what is switched on; `None` picks one to suit.
    pub accent: Option<u32>,
    /// The colour of words and icons; `None` picks black or white.
    pub text: Option<u32>,
    /// How rounded corners are, in percent.
    pub round: u32,
}

/// A few good looks, offered in the dock's menu. Choosing one keeps the dock's
/// size.
pub const BUILT_IN: [(&str, Theme); 7] = [
    (
        "Dusk",
        Theme {
            color: 0x22_1E_2E,
            opacity: 70,
            size: 75,
            accent: None,
            text: None,
            round: 100,
        },
    ),
    (
        "Ember",
        Theme {
            color: 0x3A_1E_2E,
            opacity: 80,
            size: 75,
            accent: None,
            text: None,
            round: 100,
        },
    ),
    (
        "Midnight",
        Theme {
            color: 0x0E_1016,
            opacity: 84,
            size: 75,
            accent: None,
            text: None,
            round: 100,
        },
    ),
    (
        "Graphite",
        Theme {
            color: 0x1D_1E_21,
            opacity: 88,
            size: 75,
            accent: None,
            text: None,
            round: 100,
        },
    ),
    (
        "Forest",
        Theme {
            color: 0x14_241D,
            opacity: 84,
            size: 75,
            accent: None,
            text: None,
            round: 100,
        },
    ),
    (
        "Plum",
        Theme {
            color: 0x29_1A36,
            opacity: 82,
            size: 75,
            accent: None,
            text: None,
            round: 100,
        },
    ),
    (
        "Paper",
        Theme {
            color: 0xF4_F1EC,
            opacity: 92,
            size: 75,
            accent: None,
            text: None,
            round: 100,
        },
    ),
];

impl Theme {
    /// The theme that `look` is already wearing.
    pub fn of(look: Look) -> Self {
        Self {
            color: look.color,
            opacity: look.opacity,
            size: look.size,
            accent: look.accent,
            text: look.text,
            round: look.round,
        }
    }

    pub fn is_worn(self, look: Look) -> bool {
        self == Self::of(look)
    }

    /// The same colour and solidness, at the size the dock already is.
    pub fn keeping_size(self, look: Look) -> Self {
        Self {
            size: look.size,
            ..self
        }
    }

    /// `look` with this theme's colour, opacity and size. Everything else is kept.
    pub fn apply(self, look: Look) -> Look {
        Look {
            color: self.color,
            opacity: self.opacity,
            size: self.size,
            accent: self.accent,
            text: self.text,
            round: self.round,
            ..look
        }
    }
}

/// The text of a theme file for `theme`.
pub fn render(theme: Theme) -> String {
    let mut text = format!(
        "{MAGIC}\ncolor={:06x}\nopacity={}\nsize={}\n",
        theme.color, theme.opacity, theme.size
    );
    // Only what was chosen, so a plain theme still opens in an older Tern.
    for (key, value) in [("accent", theme.accent), ("text", theme.text)] {
        if let Some(value) = value {
            text.push_str(&format!("{key}={value:06x}\n"));
        }
    }
    if theme.round != 100 {
        text.push_str(&format!("round={}\n", theme.round));
    }
    text
}

/// Reads a theme file strictly: exactly the magic line, then `color`, `opacity`
/// and `size` once each, in any order. Numbers out of range are clamped to the
/// limits the dock already uses.
pub fn parse(text: &str) -> Result<Theme, &'static str> {
    let body = text.strip_suffix('\n').unwrap_or(text);
    let mut lines = body.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l));
    if lines.next() != Some(MAGIC) {
        return Err("That file is not a Tern theme.");
    }
    let (mut color, mut opacity, mut size) = (None, None, None);
    let (mut accent, mut words, mut round) = (None, None, None);
    for line in lines {
        let (key, value) = line
            .split_once('=')
            .ok_or("A line in the theme is not a setting.")?;
        match key {
            "color" => set(&mut color, hex(value)?)?,
            "opacity" => set(&mut opacity, number(value)?)?,
            "size" => set(&mut size, number(value)?)?,
            "accent" => set(&mut accent, hex(value)?)?,
            "text" => set(&mut words, hex(value)?)?,
            "round" => set(&mut round, number(value)?)?,
            _ => return Err("The theme has a setting Tern does not know."),
        }
    }
    let missing = "The theme is missing a setting.";
    Ok(Theme {
        color: color.ok_or(missing)?,
        opacity: opacity.ok_or(missing)?.clamp(CLEAREST, 100),
        size: size.ok_or(missing)?.clamp(SIZES.0, SIZES.1),
        accent,
        text: words,
        round: round.unwrap_or(100).min(ROUNDEST),
    })
}

fn set<T>(slot: &mut Option<T>, value: T) -> Result<(), &'static str> {
    if slot.is_some() {
        return Err("The theme repeats a setting.");
    }
    *slot = Some(value);
    Ok(())
}

/// Exactly six hex digits.
fn hex(value: &str) -> Result<u32, &'static str> {
    let bad = "The theme colour is not six hex digits.";
    if value.len() != 6 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad);
    }
    u32::from_str_radix(value, 16).map_err(|_| bad)
}

/// Digits only, short enough that it cannot overflow.
fn number(value: &str) -> Result<u32, &'static str> {
    let bad = "A theme number is not a whole number.";
    if value.is_empty() || value.len() > 6 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad);
    }
    value.parse().map_err(|_| bad)
}

/// Reads the theme in `path`, or says why it cannot be used.
pub fn read(path: &Path) -> Result<Theme, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut text = String::new();
    // One byte more than the limit, so that an oversize file shows as one.
    file.take(LIMIT as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| "That file is not a Tern theme.".to_owned())?;
    if text.len() > LIMIT {
        return Err("That file is too big to be a Tern theme.".to_owned());
    }
    parse(&text).map_err(str::to_owned)
}

/// Writes `theme` to `path`.
pub fn write(path: &Path, theme: Theme) -> io::Result<()> {
    std::fs::write(path, render(theme))
}

/// Says why something did not happen.
pub fn tell(owner: HWND, text: &str) {
    let text = tray::wide(text);
    let title = tray::wide("Tern dock");
    // SAFETY: both strings are null terminated and outlive the call.
    unsafe {
        MessageBoxW(
            owner,
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONWARNING | MB_SETFOREGROUND,
        )
    };
}

/// The folder that theme files are kept in, which the dialogs start from.
fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Tern\\themes"))
}

/// The most of the user's own themes that are listed.
pub const MOST_OWN: usize = 10;
const LONGEST_NAME: usize = 24;

/// A name fit for a theme's file: letters, numbers, spaces, `-` and `_`.
pub fn tidy_name(name: &str) -> String {
    let kept: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .take(LONGEST_NAME)
        .collect();
    kept.trim().to_owned()
}

fn path_of(name: &str) -> Option<PathBuf> {
    let name = tidy_name(name);
    if name.is_empty() {
        return None;
    }
    Some(folder()?.join(format!("{name}.{EXTENSION}")))
}

/// The themes the user saved, by name.
pub fn own() -> Vec<(String, Theme)> {
    let Some(entries) = folder().and_then(|f| std::fs::read_dir(f).ok()) else {
        return Vec::new();
    };
    let mut found: Vec<(String, Theme)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == EXTENSION))
        .filter_map(|p| {
            let name = p.file_stem()?.to_string_lossy().into_owned();
            Some((name, read(&p).ok()?))
        })
        .collect();
    found.sort_by_key(|f| f.0.to_lowercase());
    found.truncate(MOST_OWN);
    found
}

/// Saves `theme` under `name`, replacing one of the same name.
pub fn keep(name: &str, theme: Theme) -> io::Result<()> {
    let path = path_of(name).ok_or_else(|| io::Error::other("the theme needs a name"))?;
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    write(&path, theme)
}

/// Removes one of the user's own themes.
pub fn remove(name: &str) {
    if let Some(path) = path_of(name) {
        let _ = std::fs::remove_file(path);
    }
}

/// Asks for a file to save the theme to. Its extension is added if it has none.
pub fn save_dialog(owner: HWND) -> Option<PathBuf> {
    dialog(owner, true)
}

/// Asks for a theme file to load.
pub fn open_dialog(owner: HWND) -> Option<PathBuf> {
    dialog(owner, false)
}

fn dialog(owner: HWND, save: bool) -> Option<PathBuf> {
    let filter = tray::wide("Tern theme\0*.ternheme\0");
    let start = folder().map(|f| {
        let _ = std::fs::create_dir_all(&f);
        tray::wide(&f.to_string_lossy())
    });
    let title = tray::wide(if save {
        "Save the dock's look as a theme"
    } else {
        "Load a Tern theme"
    });
    let ext = tray::wide(EXTENSION);
    // Room for a full path. Holds the file name as typed, and the chosen one.
    let mut file = [0u16; 260];
    let base = if save {
        OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR
    } else {
        OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR
    };
    // SAFETY: every string and the buffer outlive the dialog, which is modal.
    unsafe {
        let mut names: OPENFILENAMEW = std::mem::zeroed();
        names.lStructSize = size_of::<OPENFILENAMEW>() as u32;
        names.hwndOwner = owner;
        names.lpstrFilter = filter.as_ptr();
        names.lpstrFile = file.as_mut_ptr();
        names.nMaxFile = file.len() as u32;
        names.lpstrInitialDir = start.as_ref().map_or(null_mut(), |s| s.as_ptr());
        names.lpstrTitle = title.as_ptr();
        names.lpstrDefExt = ext.as_ptr();
        names.Flags = base;
        let ok = if save {
            GetSaveFileNameW(&mut names) != 0
        } else {
            GetOpenFileNameW(&mut names) != 0
        };
        if !ok {
            return None;
        }
    }
    let end = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    (end > 0).then(|| PathBuf::from(String::from_utf16_lossy(&file[..end])))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(text: &str) -> Theme {
        parse(text).expect("should read")
    }

    #[test]
    fn built_in_themes_are_already_in_range() {
        for (name, theme) in BUILT_IN {
            assert!(
                theme.opacity.clamp(CLEAREST, 100) == theme.opacity,
                "{name}"
            );
            assert!(theme.size.clamp(SIZES.0, SIZES.1) == theme.size, "{name}");
        }
    }

    #[test]
    fn a_theme_sets_only_its_three_settings() {
        let look = Look {
            signin: false,
            animate: false,
            ..Look::default()
        };
        let applied = BUILT_IN[1].1.apply(look);
        assert!(BUILT_IN[1].1.is_worn(applied));
        assert!(!applied.signin && !applied.animate);
    }

    #[test]
    fn a_saved_theme_reads_back_the_same() {
        let theme = BUILT_IN[6].1;
        assert_eq!(parse(&render(theme)), Ok(theme));
        let full = Theme {
            accent: Some(0x11_2233),
            text: Some(0x44_5566),
            round: 0,
            ..theme
        };
        assert_eq!(parse(&render(full)), Ok(full));
        assert_eq!(tidy_name("  ../My: theme*  "), "My theme");
        assert_eq!(
            ok("tern-theme 1\r\ncolor=00ff00\r\nopacity=50\r\nsize=90\r\n").size,
            90
        );
    }

    #[test]
    fn numbers_are_clamped_to_the_dock_limits() {
        let low = ok("tern-theme 1\ncolor=000000\nopacity=0\nsize=0\n");
        assert_eq!((low.opacity, low.size), (CLEAREST, SIZES.0));
        let high = ok("tern-theme 1\ncolor=000000\nopacity=999999\nsize=000160\n");
        assert_eq!((high.opacity, high.size), (100, SIZES.1));
    }

    #[test]
    fn any_setting_in_any_order() {
        let t = ok("tern-theme 1\nsize=80\nopacity=60\ncolor=ABCDEF\n");
        assert_eq!((t.color, t.opacity, t.size), (0xABCDEF, 60, 80));
    }

    #[test]
    fn rejects_what_is_not_a_theme() {
        for text in [
            "",
            "\n",
            "color=000000\nopacity=70\nsize=75\n",
            "\u{feff}tern-theme 1\ncolor=000000\nopacity=70\nsize=75\n",
            "tern-theme 2\ncolor=000000\nopacity=70\nsize=75\n",
            "tern-theme 1 \ncolor=000000\nopacity=70\nsize=75\n",
            "tern-theme 1\n\0\0\0\0",
            "<html>nope</html>",
        ] {
            assert!(parse(text).is_err(), "accepted {text:?}");
        }
    }

    #[test]
    fn rejects_settings_it_should_not_take() {
        let base = "tern-theme 1\ncolor=000000\nopacity=70\nsize=75\n";
        // Sign-in and animations are not part of a theme.
        assert!(parse(&format!("{base}signin=0\n")).is_err());
        assert!(parse(&format!("{base}animate=0\n")).is_err());
        assert!(parse(&format!("{base}position=top\n")).is_err());
        assert!(parse(&format!("{base}color=111111\n")).is_err());
        assert!(parse(&format!("{base}\n")).is_err(), "blank line");
        assert!(parse(&format!("{base}  opacity=70\n")).is_err());
    }

    #[test]
    fn rejects_bad_colours() {
        for color in [
            "", "fff", "0000000", "0x0000", "+00000", "-00000", "gg0000", "00 000", "ffffffff",
        ] {
            let text = format!("tern-theme 1\ncolor={color}\nopacity=70\nsize=75\n");
            assert!(parse(&text).is_err(), "accepted colour {color:?}");
        }
    }

    #[test]
    fn rejects_bad_numbers() {
        for value in [
            "",
            "-5",
            "+5",
            "1e3",
            " 70",
            "70 ",
            "7.5",
            "0x46",
            "99999999999999999999",
            "1234567",
        ] {
            let text = format!("tern-theme 1\ncolor=000000\nopacity={value}\nsize=75\n");
            assert!(parse(&text).is_err(), "accepted opacity {value:?}");
        }
    }

    #[test]
    fn rejects_repeated_and_missing_settings() {
        assert!(parse("tern-theme 1\ncolor=000000\ncolor=111111\nopacity=70\nsize=75\n").is_err());
        assert!(parse("tern-theme 1\ncolor=000000\nopacity=70\n").is_err());
        assert!(parse("tern-theme 1\ncolor=000000\nsize=75\n").is_err());
    }

    #[test]
    fn a_line_with_no_equals_or_a_long_one_is_refused() {
        assert!(parse("tern-theme 1\ncolor 000000\nopacity=70\nsize=75\n").is_err());
        let long = format!(
            "tern-theme 1\ncolor={}\nopacity=70\nsize=75\n",
            "a".repeat(5000)
        );
        assert!(parse(&long).is_err());
    }
}
