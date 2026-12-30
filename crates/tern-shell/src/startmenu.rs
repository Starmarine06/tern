//! The dock's own Start: every installed app, narrowed by typing, and the
//! power buttons. The list is read on another thread and kept, so opening is
//! immediate.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};

use tern_win::thumbs::Thumbs;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_RETURN, VK_UP};
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::dock::{self, ui};
use crate::look::Look;
use crate::paint::{Area, Canvas, Picture};
use crate::panel::{self, After, Kind, View};
use crate::{place, quicklinks};

const WORDS: &str = "Segoe UI";
const SYMBOLS: &str = "Segoe Fluent Icons";
const WIDE: i32 = 420;
const SEARCH: i32 = 56;
const ROW: i32 = 40;
const ROWS: usize = 11;
const FOOT: i32 = 52;
const PAD: i32 = 8;
/// Ids of the power buttons start here; rows are their place in the list.
const POWER: usize = 100_000;

#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub name: String,
    /// What Windows opens it by, inside the apps folder.
    pub id: String,
}

static APPS: Mutex<Vec<App>> = Mutex::new(Vec::new());
/// The window to tell when the list or an icon arrives.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

fn tell() {
    let window = WINDOW.load(Ordering::Relaxed);
    // SAFETY: a closed window's handle makes this fail harmlessly.
    unsafe { PostMessageW(window as HWND, panel::WM_REFRESH, 0, 0) };
}

/// Reads the installed apps again, on another thread.
pub fn gather() {
    std::thread::spawn(|| {
        let Ok(found) = tern_win::namespace::list("shell:AppsFolder") else {
            return;
        };
        let mut apps: Vec<App> = found
            .into_iter()
            // Some installers list their web pages as apps.
            .filter(|i| !i.parsing.starts_with("http"))
            .map(|i| App {
                name: i.name,
                id: i.parsing,
            })
            .collect();
        apps.sort_by_key(|a| a.name.to_lowercase());
        if let Ok(mut kept) = APPS.lock() {
            *kept = apps;
        }
        tell();
    });
}

/// The apps matching what was typed: names that begin with it first, then names
/// with a word that does, then any that contain it.
fn matching<'a>(apps: &'a [App], typed: &str) -> Vec<&'a App> {
    if typed.is_empty() {
        return apps.iter().collect();
    }
    let typed = typed.to_lowercase();
    let mut found: Vec<(u8, &App)> = apps
        .iter()
        .filter_map(|app| {
            let name = app.name.to_lowercase();
            let rank = if name.starts_with(&typed) {
                0
            } else if name.split(' ').any(|w| w.starts_with(&typed)) {
                1
            } else if name.contains(&typed) {
                2
            } else {
                return None;
            };
            Some((rank, app))
        })
        .collect();
    found.sort_by_key(|f| f.0);
    found.into_iter().map(|f| f.1).collect()
}

struct Start {
    look: Look,
    typed: String,
    /// The first row on show, and the one Enter would open.
    top: usize,
    chosen: usize,
    hits: Vec<(Area, usize)>,
    icons: HashMap<String, Option<Picture>>,
    loader: Thumbs,
}

fn address(id: &str) -> String {
    format!("shell:AppsFolder\\{id}")
}

impl Start {
    fn found(&self) -> Vec<App> {
        APPS.lock()
            .map(|apps| matching(&apps, &self.typed).into_iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Moves the list so that the chosen row is on show.
    fn follow(&mut self) {
        self.top = self.top.min(self.chosen);
        self.top = self.top.max((self.chosen + 1).saturating_sub(ROWS));
    }

    fn open(&self, at: usize) -> After {
        match self.found().get(at) {
            Some(app) => {
                dock::launch(std::path::Path::new(&address(&app.id)));
                After::Close
            }
            None => After::Stay,
        }
    }

    fn icon(&mut self, id: &str) -> Option<Picture> {
        for ((path, ..), image) in self.loader.finished() {
            let picture = image.map(|i| Picture::from_rgba(i.width, i.height, i.rgba));
            self.icons
                .insert(path.to_string_lossy().into_owned(), picture);
        }
        let path = address(id);
        match self.icons.get(&path) {
            Some(found) => found.clone(),
            None => {
                self.loader
                    .request(std::path::Path::new(&path), ui(32) as u32, true);
                // Asked for once.
                self.icons.insert(path, None);
                None
            }
        }
    }
}

impl View for Start {
    fn paint(&mut self, canvas: &Canvas, hover: Option<usize>) {
        let look = self.look;
        let ink = look.ink(240);
        let whole = Area {
            x: 0,
            y: 0,
            w: canvas.width,
            h: canvas.height,
        };
        canvas.fill(whole, 0, look.surface(0) | 0xFF00_0000);
        self.hits.clear();
        let pad = ui(PAD);
        let field = Area {
            x: pad,
            y: pad,
            w: canvas.width - pad * 2,
            h: ui(SEARCH) - pad * 2,
        };
        canvas.fill(field, look.corner(ui(8)), look.ink(20));
        let glass = Area { w: ui(36), ..field };
        canvas.text(glass, "\u{E721}", SYMBOLS, ui(14), look.ink(170));
        let words = Area {
            x: field.x + ui(36),
            w: field.w - ui(44),
            ..field
        };
        if self.typed.is_empty() {
            canvas.words(words, "Type to find an app", WORDS, ui(13), look.ink(130));
        } else {
            canvas.words(words, &format!("{}|", self.typed), WORDS, ui(14), ink);
        }
        let found = self.found();
        self.chosen = self.chosen.min(found.len().saturating_sub(1));
        for (n, app) in found.iter().enumerate().skip(self.top).take(ROWS) {
            let row = Area {
                x: pad,
                y: ui(SEARCH) + ui(ROW) * (n - self.top) as i32,
                w: canvas.width - pad * 2,
                h: ui(ROW),
            };
            self.hits.push((row, n));
            if n == self.chosen || hover == Some(n) {
                let strength = if n == self.chosen { 34 } else { 20 };
                canvas.fill(row, look.corner(ui(8)), look.ink(strength));
            }
            let side = ui(24);
            let at = Area {
                x: row.x + ui(10),
                y: row.y + (row.h - side) / 2,
                w: side,
                h: side,
            };
            match self.icon(&app.id) {
                Some(picture) => canvas.picture(&picture, at),
                None => canvas.text(at, "\u{E8FC}", SYMBOLS, ui(16), look.ink(120)),
            }
            let name = Area {
                x: row.x + ui(46),
                w: row.w - ui(54),
                ..row
            };
            canvas.words(name, &app.name, WORDS, ui(13), ink);
        }
        if found.is_empty() {
            let empty = Area {
                x: 0,
                y: ui(SEARCH),
                w: canvas.width,
                h: ui(ROW),
            };
            let text = if self.typed.is_empty() {
                "Reading your apps…"
            } else {
                "No app by that name"
            };
            canvas.text(empty, text, WORDS, ui(12), look.ink(140));
        }
        let foot = canvas.height - ui(FOOT);
        let line = Area {
            x: pad,
            y: foot,
            w: canvas.width - pad * 2,
            h: 1,
        };
        canvas.fill(line, 0, look.ink(40));
        let each = (canvas.width - pad * 2) / quicklinks::LEAVE.len() as i32;
        for (n, entry) in quicklinks::LEAVE.iter().enumerate() {
            let button = Area {
                x: pad + each * n as i32,
                y: foot + pad,
                w: each,
                h: ui(FOOT) - pad * 2,
            };
            self.hits.push((button, POWER + entry.id));
            if hover == Some(POWER + entry.id) {
                canvas.fill(button, look.corner(ui(8)), look.ink(30));
            }
            canvas.text(button, entry.label, WORDS, ui(11), ink);
        }
    }

    fn hits(&self) -> &[(Area, usize)] {
        &self.hits
    }

    fn choose(&mut self, id: usize, _x: i32) -> After {
        if id >= POWER {
            quicklinks::perform(id - POWER);
            return After::Close;
        }
        self.open(id)
    }

    fn key(&mut self, key: u16) -> After {
        match key {
            VK_RETURN => return self.open(self.chosen),
            VK_DOWN => {
                self.chosen = (self.chosen + 1).min(self.found().len().saturating_sub(1));
            }
            VK_UP => self.chosen = self.chosen.saturating_sub(1),
            _ => return After::Stay,
        }
        self.follow();
        After::Stay
    }

    fn typed(&mut self, letter: char) {
        match letter {
            '\u{8}' => {
                self.typed.pop();
            }
            letter if !letter.is_control() => self.typed.push(letter),
            _ => return,
        }
        (self.top, self.chosen) = (0, 0);
    }

    fn wheel(&mut self, up: bool) {
        let most = self.found().len().saturating_sub(ROWS);
        self.top = if up {
            self.top.saturating_sub(3)
        } else {
            (self.top + 3).min(most)
        };
        // So that the chosen row stays on show.
        self.chosen = self.chosen.clamp(self.top, self.top + ROWS - 1);
    }

    fn opened(&mut self, window: HWND) {
        WINDOW.store(window as isize, Ordering::Relaxed);
    }
}

/// Opens Start beside the dock's button, or closes it if open.
pub fn toggle(look: Look) {
    if panel::close(Kind::Start) {
        return;
    }
    let view = Start {
        look,
        typed: String::new(),
        top: 0,
        chosen: 0,
        hits: Vec::new(),
        icons: HashMap::new(),
        loader: Thumbs::new(tell),
    };
    let size = (ui(WIDE), ui(SEARCH + ROW * ROWS as i32 + FOOT));
    let (x, y) = place::popup(
        dock::edge(),
        dock::screen_size(),
        dock::clearance(),
        ui(8),
        dock::start_at(),
        size,
    );
    panel::show(Kind::Start, Box::new(view), dock::rect_at(x, y, size));
    // Picks up anything installed since.
    gather();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_begin_with_what_was_typed_come_first() {
        let apps: Vec<App> = ["Character Map", "Google Chrome", "Chess", "Mochi"]
            .into_iter()
            .map(|name| App {
                name: name.into(),
                id: name.into(),
            })
            .collect();
        let names = |typed| {
            matching(&apps, typed)
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names("ch"),
            ["Character Map", "Chess", "Google Chrome", "Mochi"]
        );
        assert_eq!(names("chr"), ["Google Chrome"]);
        assert_eq!(names("zz"), Vec::<&str>::new());
        assert_eq!(names("").len(), 4);
    }
}
