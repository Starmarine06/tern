//! The user's choices, kept in a small text file under %APPDATA%\Tern.

use std::path::{Path, PathBuf};

use eframe::egui::ThemePreference;

/// How one folder was last shown.
#[derive(Debug, Clone, PartialEq)]
pub struct Remembered {
    pub folder: PathBuf,
    pub view: usize,
    pub sort: usize,
    pub ascending: bool,
}

/// Only the most recently changed folders are kept.
const REMEMBERED: usize = 500;

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub theme: ThemePreference,
    pub show_hidden: bool,
    pub preview: bool,
    pub fast_copy: bool,
    pub start_home: bool,
    pub pins: Vec<PathBuf>,
    /// Index into `tern_ui::ACCENTS`, or one past it for the Windows colour.
    pub accent: usize,
    pub black: bool,
    /// Wear the colours of the dock's theme.
    pub follow_dock: bool,
    /// 0 compact, 1 comfortable, 2 roomy.
    pub density: usize,
    /// Percent.
    pub zoom: u32,
    pub stripes: bool,
    pub rich_preview: bool,
    pub preview_width: u32,
    /// Window size in points.
    pub window: (u32, u32),
    /// 0 name, 1 size, 2 date.
    pub sort: usize,
    pub ascending: bool,
    /// Index into `grid::VIEWS`.
    pub view: usize,
    /// Which of the Modified, Type and Size columns are shown.
    pub columns: [bool; 3],
    /// Widths of the Modified and Type columns.
    pub widths: (u32, u32),
    /// The view of folders that haven't had one chosen.
    pub default_view: usize,
    pub folders: Vec<Remembered>,
    /// Folders whose grouping by date was switched on or off by hand.
    pub grouped: Vec<(PathBuf, bool)>,
    /// Addresses typed before, oldest first.
    pub typed: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
            show_hidden: false,
            preview: true,
            fast_copy: true,
            start_home: true,
            pins: Vec::new(),
            accent: 0,
            black: false,
            follow_dock: true,
            density: 1,
            zoom: 100,
            stripes: false,
            rich_preview: true,
            preview_width: 320,
            window: (1180, 720),
            sort: 0,
            ascending: true,
            view: 0,
            columns: [true; 3],
            widths: (150, 110),
            default_view: 0,
            folders: Vec::new(),
            grouped: Vec::new(),
            typed: Vec::new(),
        }
    }
}

pub fn default_file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Tern\\settings.txt"))
}

impl Settings {
    fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let on = value == "true";
            match key {
                "theme" => {
                    settings.theme = match value {
                        "light" => ThemePreference::Light,
                        "dark" => ThemePreference::Dark,
                        _ => ThemePreference::System,
                    }
                }
                "show_hidden" => settings.show_hidden = on,
                "preview" => settings.preview = on,
                "fast_copy" => settings.fast_copy = on,
                "start_home" => settings.start_home = on,
                "pin" => settings.pins.push(value.into()),
                "typed" => settings.typed.push(value.to_owned()),
                "default_view" => settings.default_view = value.parse().unwrap_or(0).min(6),
                "folder" => {
                    let mut parts = value.splitn(4, '|');
                    let mut number = || parts.next()?.parse::<usize>().ok();
                    let (Some(view), Some(sort), Some(ascending)) = (number(), number(), number())
                    else {
                        continue;
                    };
                    if let Some(folder) = parts.next() {
                        settings.folders.push(Remembered {
                            folder: folder.into(),
                            view: view.min(6),
                            sort: sort.min(2),
                            ascending: ascending != 0,
                        });
                    }
                }
                "group" => {
                    if let Some((on, folder)) = value.split_once('|') {
                        settings.grouped.push((folder.into(), on == "1"));
                    }
                }
                "black" => settings.black = on,
                "follow_dock" => settings.follow_dock = on,
                "stripes" => settings.stripes = on,
                "view" => settings.view = value.parse().unwrap_or(0).min(6),
                "col_modified" => settings.columns[0] = on,
                "col_type" => settings.columns[1] = on,
                "col_size" => settings.columns[2] = on,
                "w_modified" => settings.widths.0 = value.parse().unwrap_or(150).clamp(60, 500),
                "w_type" => settings.widths.1 = value.parse().unwrap_or(110).clamp(60, 500),
                "rich_preview" => settings.rich_preview = on,
                "ascending" => settings.ascending = on,
                // Numbers are clamped so a hand-edited file can't break the window.
                "accent" => settings.accent = value.parse().unwrap_or(0).min(6),
                "density" => settings.density = value.parse().unwrap_or(1).min(2),
                "sort" => settings.sort = value.parse().unwrap_or(0).min(2),
                "zoom" => settings.zoom = value.parse().unwrap_or(100).clamp(80, 160),
                "preview_width" => {
                    settings.preview_width = value.parse().unwrap_or(320).clamp(240, 900);
                }
                "width" => settings.window.0 = value.parse().unwrap_or(1180).clamp(640, 8000),
                "height" => settings.window.1 = value.parse().unwrap_or(720).clamp(360, 8000),
                // Written by a newer version.
                _ => {}
            }
        }
        settings
    }

    fn to_text(&self) -> String {
        let theme = match self.theme {
            ThemePreference::Light => "light",
            ThemePreference::Dark => "dark",
            ThemePreference::System => "system",
        };
        let mut text = format!(
            "theme={theme}\nshow_hidden={}\npreview={}\nfast_copy={}\nstart_home={}\n",
            self.show_hidden, self.preview, self.fast_copy, self.start_home
        );
        text.push_str(&format!(
            "accent={}\nblack={}\ndensity={}\nzoom={}\nstripes={}\nrich_preview={}\n\
             preview_width={}\nwidth={}\nheight={}\nsort={}\nascending={}\n",
            self.accent,
            self.black,
            self.density,
            self.zoom,
            self.stripes,
            self.rich_preview,
            self.preview_width,
            self.window.0,
            self.window.1,
            self.sort,
            self.ascending
        ));
        text.push_str(&format!("follow_dock={}\n", self.follow_dock));
        let [modified, kind, size] = self.columns;
        text.push_str(&format!(
            "view={}\ncol_modified={modified}\ncol_type={kind}\ncol_size={size}\n\
             w_modified={}\nw_type={}\n",
            self.view, self.widths.0, self.widths.1
        ));
        text.push_str(&format!("default_view={}\n", self.default_view));
        for r in &self.folders {
            text.push_str(&format!(
                "folder={}|{}|{}|{}\n",
                r.view,
                r.sort,
                u8::from(r.ascending),
                r.folder.display()
            ));
        }
        for (folder, on) in &self.grouped {
            text.push_str(&format!("group={}|{}\n", u8::from(*on), folder.display()));
        }
        for typed in &self.typed {
            text.push_str(&format!("typed={typed}\n"));
        }
        for pin in &self.pins {
            text.push_str(&format!("pin={}\n", pin.display()));
        }
        text
    }

    pub fn remembered(&self, folder: &Path) -> Option<&Remembered> {
        self.folders.iter().find(|r| r.folder == folder)
    }

    /// Downloads starts grouped, as in Explorer.
    pub fn is_grouped(&self, folder: &Path) -> bool {
        let chosen = self.grouped.iter().find(|(f, _)| f == folder);
        chosen.map_or_else(
            || dirs::download_dir().is_some_and(|d| d == folder),
            |&(_, on)| on,
        )
    }

    pub fn set_grouped(&mut self, folder: PathBuf, on: bool) {
        self.grouped.retain(|(f, _)| *f != folder);
        self.grouped.push((folder, on));
        if self.grouped.len() > REMEMBERED {
            self.grouped.remove(0);
        }
    }

    pub fn remember(&mut self, entry: Remembered) {
        self.folders.retain(|r| r.folder != entry.folder);
        self.folders.push(entry);
        if self.folders.len() > REMEMBERED {
            self.folders.remove(0);
        }
    }

    /// A missing file means a first run.
    pub fn load(file: &Path) -> Self {
        std::fs::read_to_string(file).map_or_else(|_| Self::default(), |t| Self::parse(&t))
    }

    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(file, self.to_text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip_and_ignores_unknown_lines() {
        let settings = Settings {
            theme: ThemePreference::Light,
            show_hidden: true,
            preview: false,
            fast_copy: false,
            start_home: false,
            pins: vec!["C:\\a=b".into(), "D:\\x y".into()],
            accent: 3,
            black: true,
            follow_dock: false,
            density: 2,
            zoom: 115,
            stripes: true,
            rich_preview: false,
            preview_width: 500,
            window: (900, 600),
            sort: 2,
            ascending: false,
            view: 4,
            columns: [true, false, true],
            widths: (200, 90),
            default_view: 2,
            typed: vec!["cmd /c a=b".into()],
            grouped: vec![("C:\\a|b".into(), false)],
            folders: vec![Remembered {
                folder: "C:\\a|b".into(),
                view: 3,
                sort: 1,
                ascending: false,
            }],
        };
        let text = settings.to_text() + "from_the_future=1\n";
        assert_eq!(Settings::parse(&text), settings);
        assert_eq!(Settings::parse(""), Settings::default());
    }
}
