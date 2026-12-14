//! The user's choices, kept in a small text file under %APPDATA%\Tern.

use std::path::{Path, PathBuf};

use eframe::egui::ThemePreference;

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub theme: ThemePreference,
    pub show_hidden: bool,
    pub preview: bool,
    pub fast_copy: bool,
    pub start_home: bool,
    pub pins: Vec<PathBuf>,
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
        for pin in &self.pins {
            text.push_str(&format!("pin={}\n", pin.display()));
        }
        text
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
        };
        let text = settings.to_text() + "from_the_future=1\n";
        assert_eq!(Settings::parse(&text), settings);
        assert_eq!(Settings::parse(""), Settings::default());
    }
}
