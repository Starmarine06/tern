//! The theme editor: ready-made and saved themes, a colour picker for the
//! background, the accent and the words, and how solid, big and round the dock
//! is. Every change shows on the dock as it is made.

use std::path::PathBuf;
use std::sync::Mutex;

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;

use tern_win::clipboard;

use crate::dock::{self, ui};
use crate::look::{CLEAREST, Look, ROUNDEST, SIZES, colour};
use crate::paint::{Area, Canvas};
use crate::panel::{self, After, Kind, View};
use crate::place;
use crate::themes::{self, Theme};

const WORDS: &str = "Segoe UI";
const SYMBOLS: &str = "Segoe Fluent Icons";
const WIDE: i32 = 364;
const PAD: i32 = 14;
const HEAD: i32 = 40;
/// One theme swatch with its name.
const SWATCH: i32 = 52;
const ACROSS: usize = 6;
const NAMING: i32 = 36;
const TABS: i32 = 36;
const SQUARE: i32 = 128;
const HUES: i32 = 26;
const HEX: i32 = 40;
const SLIDER: i32 = 32;
const WARN: i32 = 18;
const FOOT: i32 = 46;

const SHADE: usize = 1;
const HUE: usize = 2;
const SOLID: usize = 3;
const SIZE: usize = 4;
const ROUND: usize = 5;
const FIELD: usize = 6;
const AUTO: usize = 7;
const SAVE: usize = 8;
const IMPORT: usize = 9;
const EXPORT: usize = 10;
const UNDO: usize = 11;
const NAME: usize = 12;
const KEEP: usize = 13;
const PART: usize = 20;
const READY: usize = 100;
const OWN: usize = 200;
const REMOVE: usize = 300;

/// A theme file that was opened, waiting for the dock to wear it.
static PICKED: Mutex<Option<Theme>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Background,
    Accent,
    Text,
}

const PARTS: [(Part, &str); 3] = [
    (Part::Background, "Background"),
    (Part::Accent, "Accent"),
    (Part::Text, "Text and icons"),
];

/// Hue in degrees, saturation and brightness 0 to 1.
type Hsv = (f32, f32, f32);

fn hsv_of(color: u32) -> Hsv {
    let [_, r, g, b] = color.to_be_bytes();
    let [r, g, b] = [r, g, b].map(|c| f32::from(c) / 255.0);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let span = most - least;
    let hue = if span == 0.0 {
        0.0
    } else if most == r {
        60.0 * ((g - b) / span).rem_euclid(6.0)
    } else if most == g {
        60.0 * ((b - r) / span + 2.0)
    } else {
        60.0 * ((r - g) / span + 4.0)
    };
    let saturation = if most == 0.0 { 0.0 } else { span / most };
    (hue, saturation, most)
}

fn color_of((hue, saturation, value): Hsv) -> u32 {
    let part = |n: f32| {
        let k = (n + hue / 60.0).rem_euclid(6.0);
        let c = value - value * saturation * k.min(4.0 - k).clamp(0.0, 1.0);
        (c * 255.0).round() as u32
    };
    part(5.0) << 16 | part(3.0) << 8 | part(1.0)
}

/// How far along `from..from + long` a point is, 0 to 1.
fn along(point: i32, from: i32, long: i32) -> f32 {
    ((point - from) as f32 / (long - 1).max(1) as f32).clamp(0.0, 1.0)
}

struct Themes {
    look: Look,
    /// How it was when the editor opened.
    before: Look,
    part: Part,
    /// Kept apart from the colour, so black does not forget its hue.
    hsv: Hsv,
    hex: String,
    typing_hex: bool,
    /// The name being typed for a theme to save.
    name: Option<String>,
    own: Vec<(String, Theme)>,
    message: String,
    size: (i32, i32),
    hits: Vec<(Area, usize)>,
}

impl Themes {
    /// The colour that the picker is showing.
    fn color(&self) -> u32 {
        match self.part {
            Part::Background => self.look.color,
            Part::Accent => self.look.accent() & 0x00FF_FFFF,
            Part::Text => self.look.ink(255) & 0x00FF_FFFF,
        }
    }

    /// Points the picker at the colour now worn.
    fn follow(&mut self) {
        self.hsv = hsv_of(self.color());
        self.hex = format!("{:06x}", self.color());
    }

    fn set_color(&mut self, color: u32) {
        match self.part {
            Part::Background => self.look.color = color,
            Part::Accent => self.look.accent = Some(color),
            Part::Text => self.look.text = Some(color),
        }
    }

    fn pick(&mut self, hsv: Hsv) {
        self.hsv = hsv;
        let color = color_of(hsv);
        self.set_color(color);
        self.hex = format!("{color:06x}");
        self.typing_hex = false;
    }

    fn wear(&mut self, theme: Theme) {
        self.look = theme.apply(self.look);
        self.follow();
        dock::wear(self.look);
    }

    /// The hex box changed: use it once it is a whole colour.
    fn entered(&mut self) {
        if let Some(color) = colour(&self.hex) {
            self.set_color(color);
            self.hsv = hsv_of(color);
            dock::wear(self.look);
        }
    }

    fn keep(&mut self) {
        let Some(name) = self.name.as_deref().map(themes::tidy_name) else {
            return;
        };
        if name.is_empty() {
            return;
        }
        let new = !self.own.iter().any(|o| o.0.eq_ignore_ascii_case(&name));
        if new && self.own.len() >= themes::MOST_OWN {
            self.message = "Remove one of your themes first.".into();
            return;
        }
        match themes::keep(&name, Theme::of(self.look)) {
            Ok(()) => {
                self.name = None;
                self.message.clear();
                self.own = themes::own();
            }
            Err(err) => self.message = format!("Could not save: {err}"),
        }
    }

    fn swatch_rows(&self) -> i32 {
        // Ready-made, the user's own, and the one that saves.
        (themes::BUILT_IN.len() + self.own.len() + 1).div_ceil(ACROSS) as i32
    }

    fn tall(&self) -> i32 {
        let naming = if self.name.is_some() { NAMING } else { 0 };
        HEAD + SWATCH * self.swatch_rows()
            + naming
            + TABS
            + SQUARE
            + HUES
            + HEX
            + SLIDER * 3
            + WARN
            + FOOT
    }

    fn place(&self) -> RECT {
        let size = (ui(WIDE), ui(self.tall()));
        let (x, y) = place::popup(
            dock::edge(),
            dock::screen_size(),
            dock::clearance(),
            ui(8),
            dock::pill_at(),
            size,
        );
        dock::rect_at(x, y, size)
    }

    fn area_of(&self, id: usize) -> Option<Area> {
        self.hits.iter().find(|h| h.1 == id).map(|h| h.0)
    }

    fn button(&mut self, canvas: &Canvas, at: Area, id: usize, text: &str, lit: bool, hover: bool) {
        let look = self.look;
        self.hits.push((at, id));
        let (fill, ink) = if lit {
            (look.accent(), look.on_accent())
        } else {
            (look.ink(if hover { 40 } else { 18 }), look.ink(235))
        };
        canvas.fill(at, look.corner(ui(7)), fill);
        canvas.text(at, text, WORDS, ui(11), ink);
    }

    fn swatch(&self, canvas: &Canvas, at: Area, theme: Option<Theme>, name: &str, hover: bool) {
        let look = self.look;
        let tile = Area {
            x: at.x + ui(5),
            y: at.y + ui(2),
            w: at.w - ui(10),
            h: ui(30),
        };
        let round = look.corner(ui(8));
        match theme {
            Some(theme) => {
                let worn = theme.keeping_size(look).is_worn(look);
                canvas.fill(tile, round, 0xFF00_0000 | theme.color);
                let dot = Area {
                    x: tile.x + tile.w - ui(17),
                    y: tile.y + tile.h - ui(17),
                    w: ui(12),
                    h: ui(12),
                };
                canvas.fill(dot, ui(6), theme.apply(look).accent());
                let ring = if worn {
                    look.accent()
                } else {
                    look.ink(if hover { 170 } else { 60 })
                };
                canvas.outline(tile, round, ring);
            }
            None => {
                canvas.fill(tile, round, look.ink(if hover { 40 } else { 18 }));
                canvas.text(tile, "\u{E710}", SYMBOLS, ui(13), look.ink(235));
            }
        }
        let under = Area {
            y: at.y + ui(33),
            h: ui(16),
            ..at
        };
        canvas.text(under, name, WORDS, ui(9), look.ink(180));
    }

    /// A named track with its value.
    fn slider(&mut self, canvas: &Canvas, y: i32, id: usize, name: &str, value: u32) {
        let look = self.look;
        let pad = ui(PAD);
        let (low, high) = limits(id);
        let row = Area {
            x: pad,
            y,
            w: ui(70),
            h: ui(SLIDER),
        };
        canvas.words(row, name, WORDS, ui(11), look.ink(200));
        let track = Area {
            x: pad + ui(76),
            y,
            w: canvas.width - pad * 2 - ui(122),
            h: ui(SLIDER),
        };
        self.hits.push((track, id));
        let line = Area {
            y: y + (ui(SLIDER) - ui(4)) / 2,
            h: ui(4),
            ..track
        };
        canvas.fill(line, ui(2), look.ink(50));
        let full = track.w * value.saturating_sub(low) as i32 / (high - low) as i32;
        canvas.fill(
            Area {
                w: full.max(1),
                ..line
            },
            ui(2),
            look.accent(),
        );
        let knob = Area {
            x: track.x + full - ui(7),
            y: y + (ui(SLIDER) - ui(14)) / 2,
            w: ui(14),
            h: ui(14),
        };
        let knob_color = if look.is_light() {
            look.accent()
        } else {
            0xFFFF_FFFF
        };
        canvas.fill(knob, ui(7), knob_color);
        let number = Area {
            x: track.x + track.w + ui(8),
            y,
            w: ui(40),
            h: ui(SLIDER),
        };
        canvas.text(number, &format!("{value}%"), WORDS, ui(11), look.ink(200));
    }
}

fn limits(id: usize) -> (u32, u32) {
    match id {
        SOLID => (CLEAREST, 100),
        SIZE => SIZES,
        _ => (0, ROUNDEST),
    }
}

/// A round mark over the place chosen on a picker.
fn mark(canvas: &Canvas, x: i32, y: i32) {
    for (side, color) in [(ui(13), 0xFF00_0000), (ui(11), 0xFFFF_FFFF)] {
        let ring = Area {
            x: x - side / 2,
            y: y - side / 2,
            w: side,
            h: side,
        };
        canvas.outline(ring, side / 2, color);
    }
}

impl View for Themes {
    fn paint(&mut self, canvas: &Canvas, hover: Option<usize>) {
        let look = self.look;
        let pad = ui(PAD);
        let whole = Area {
            x: 0,
            y: 0,
            w: canvas.width,
            h: canvas.height,
        };
        canvas.fill(whole, 0, look.surface(0) | 0xFF00_0000);
        self.hits.clear();
        let wide = canvas.width - pad * 2;
        let row = |y, h| Area {
            x: pad,
            y,
            w: wide,
            h,
        };
        canvas.words(
            row(ui(6), ui(HEAD - 8)),
            "Theme",
            WORDS,
            ui(15),
            look.ink(240),
        );
        let mut y = ui(HEAD);

        let each = wide / ACROSS as i32;
        let cell = |n: usize| Area {
            x: pad + each * (n % ACROSS) as i32,
            y: y + ui(SWATCH) * (n / ACROSS) as i32,
            w: each,
            h: ui(SWATCH),
        };
        for (n, (name, theme)) in themes::BUILT_IN.iter().enumerate() {
            let at = cell(n);
            self.hits.push((at, READY + n));
            let lit = hover == Some(READY + n);
            self.swatch(canvas, at, Some(*theme), name, lit);
        }
        let own = self.own.clone();
        for (n, (name, theme)) in own.iter().enumerate() {
            let at = cell(themes::BUILT_IN.len() + n);
            self.hits.push((at, OWN + n));
            let lit = hover == Some(OWN + n) || hover == Some(REMOVE + n);
            self.swatch(canvas, at, Some(*theme), name, lit);
            if lit {
                let cross = Area {
                    x: at.x + at.w - ui(16),
                    y: at.y,
                    w: ui(16),
                    h: ui(16),
                };
                self.hits.push((cross, REMOVE + n));
                canvas.fill(cross, ui(8), 0xFFC4_2B1C);
                canvas.text(cross, "\u{E711}", SYMBOLS, ui(7), 0xFFFF_FFFF);
            }
        }
        let save = cell(themes::BUILT_IN.len() + own.len());
        self.hits.push((save, SAVE));
        self.swatch(canvas, save, None, "Save this", hover == Some(SAVE));
        y += ui(SWATCH) * self.swatch_rows();

        if let Some(name) = self.name.clone() {
            let field = Area {
                w: wide - ui(70),
                ..row(y, ui(NAMING - 6))
            };
            self.hits.push((field, NAME));
            canvas.fill(field, look.corner(ui(7)), look.ink(18));
            canvas.outline(field, look.corner(ui(7)), look.accent());
            let inside = Area {
                x: field.x + ui(10),
                w: field.w - ui(16),
                ..field
            };
            let (typed, shade) = if name.is_empty() {
                ("Name this theme".to_owned(), 130)
            } else {
                (format!("{name}|"), 240)
            };
            canvas.words(inside, &typed, WORDS, ui(12), look.ink(shade));
            let keep = Area {
                x: pad + wide - ui(64),
                w: ui(64),
                ..field
            };
            let ready = !themes::tidy_name(&name).is_empty();
            self.button(canvas, keep, KEEP, "Save", ready, hover == Some(KEEP));
            y += ui(NAMING);
        }

        let tab = wide / PARTS.len() as i32;
        for (n, (part, name)) in PARTS.iter().enumerate() {
            let at = Area {
                x: pad + tab * n as i32,
                y: y + ui(2),
                w: tab - ui(4),
                h: ui(TABS - 10),
            };
            let id = PART + n;
            self.button(canvas, at, id, name, *part == self.part, hover == Some(id));
        }
        y += ui(TABS);

        let square = row(y, ui(SQUARE));
        self.hits.push((square, SHADE));
        let (hue, saturation, value) = self.hsv;
        canvas.shade(square, |across, down| color_of((hue, across, 1.0 - down)));
        mark(
            canvas,
            square.x + (saturation * (square.w - 1) as f32) as i32,
            square.y + ((1.0 - value) * (square.h - 1) as f32) as i32,
        );
        y += ui(SQUARE);
        let hues = row(y + ui(8), ui(12));
        self.hits.push((row(y + ui(2), ui(HUES - 4)), HUE));
        canvas.shade(hues, |across, _| color_of((across * 359.0, 0.85, 0.95)));
        let at = hues.x + (hue / 359.0 * (hues.w - 1) as f32) as i32;
        mark(canvas, at, hues.y + hues.h / 2);
        y += ui(HUES);

        let sample = Area {
            x: pad,
            y: y + ui(5),
            w: ui(30),
            h: ui(30),
        };
        canvas.fill(sample, look.corner(ui(8)), 0xFF00_0000 | self.color());
        canvas.outline(sample, look.corner(ui(8)), look.ink(90));
        let field = Area {
            x: pad + ui(38),
            w: ui(110),
            ..sample
        };
        self.hits.push((field, FIELD));
        canvas.fill(field, look.corner(ui(7)), look.ink(18));
        if self.typing_hex {
            canvas.outline(field, look.corner(ui(7)), look.accent());
        }
        let caret = if self.typing_hex { "|" } else { "" };
        let typed = format!("#{}{caret}", self.hex);
        canvas.text(field, &typed, WORDS, ui(12), look.ink(240));
        let chosen = match self.part {
            Part::Background => None,
            Part::Accent => Some(look.accent.is_some()),
            Part::Text => Some(look.text.is_some()),
        };
        if let Some(chosen) = chosen {
            let auto = Area {
                x: pad + wide - ui(92),
                w: ui(92),
                ..sample
            };
            self.button(
                canvas,
                auto,
                AUTO,
                "Automatic",
                !chosen,
                hover == Some(AUTO),
            );
        }
        y += ui(HEX);

        for (id, name, value) in [
            (SOLID, "How solid", look.opacity),
            (SIZE, "Size", look.size),
            (ROUND, "Corners", look.round),
        ] {
            self.slider(canvas, y, id, name, value);
            y += ui(SLIDER);
        }

        let warn = row(y, ui(WARN));
        let words = if !look.text_reads() {
            "That text colour would not show, so it is not used."
        } else {
            self.message.as_str()
        };
        canvas.words(warn, words, WORDS, ui(10), look.ink(180));

        let third = wide / 3;
        let foot = canvas.height - ui(FOOT - 6);
        let changed = self.look != self.before;
        for (n, (id, name)) in [
            (IMPORT, "Import"),
            (EXPORT, "Export"),
            (UNDO, "Undo changes"),
        ]
        .into_iter()
        .enumerate()
        {
            let at = Area {
                x: pad + third * n as i32,
                y: foot,
                w: third - ui(4),
                h: ui(32),
            };
            let over = hover == Some(id) && (id != UNDO || changed);
            self.button(canvas, at, id, name, false, over);
        }
    }

    fn hits(&self) -> &[(Area, usize)] {
        &self.hits
    }

    fn slides(&self, id: usize) -> bool {
        matches!(id, SHADE | HUE | SOLID | SIZE | ROUND)
    }

    fn press_at(&mut self, id: usize, x: i32, y: i32) -> After {
        if !self.slides(id) {
            return self.choose(id, x);
        }
        let Some(area) = self.area_of(id) else {
            return After::Stay;
        };
        let across = along(x, area.x, area.w);
        let (hue, saturation, value) = self.hsv;
        match id {
            SHADE => self.pick((hue, across, 1.0 - along(y, area.y, area.h))),
            HUE => self.pick((across * 359.0, saturation, value)),
            _ => {
                let (low, high) = limits(id);
                let chosen = low + (across * (high - low) as f32).round() as u32;
                match id {
                    SOLID => self.look.opacity = chosen,
                    SIZE => self.look.size = chosen,
                    _ => self.look.round = chosen,
                }
            }
        }
        dock::preview(self.look);
        After::Stay
    }

    fn released(&mut self) {
        dock::wear(self.look);
    }

    fn choose(&mut self, id: usize, _x: i32) -> After {
        match id {
            FIELD => {
                self.typing_hex = true;
                self.hex.clear();
            }
            AUTO => {
                match self.part {
                    Part::Accent => self.look.accent = None,
                    Part::Text => self.look.text = None,
                    Part::Background => {}
                }
                self.follow();
                dock::wear(self.look);
            }
            SAVE => {
                self.name = match self.name {
                    Some(_) => None,
                    None => Some(String::new()),
                };
                self.typing_hex = false;
            }
            KEEP => self.keep(),
            NAME => self.typing_hex = false,
            IMPORT => {
                import();
                return After::Close;
            }
            EXPORT => {
                export(Theme::of(self.look));
                return After::Close;
            }
            UNDO => {
                self.look = self.before;
                self.follow();
                dock::wear(self.look);
            }
            PART..READY => {
                if let Some(&(part, _)) = PARTS.get(id - PART) {
                    self.part = part;
                    self.typing_hex = false;
                    self.follow();
                }
            }
            READY..OWN => {
                if let Some((_, theme)) = themes::BUILT_IN.get(id - READY) {
                    self.wear(theme.keeping_size(self.look));
                }
            }
            OWN..REMOVE => {
                if let Some(&(_, theme)) = self.own.get(id - OWN) {
                    self.wear(theme);
                }
            }
            REMOVE.. => {
                if let Some((name, _)) = self.own.get(id - REMOVE) {
                    themes::remove(name);
                    self.own = themes::own();
                }
            }
            _ => {}
        }
        After::Stay
    }

    fn key(&mut self, key: u16) -> After {
        if key == VK_RETURN {
            self.keep();
            self.typing_hex = false;
            self.hex = format!("{:06x}", self.color());
        }
        After::Stay
    }

    fn typed(&mut self, letter: char) {
        let pasted = || clipboard::text().unwrap_or_default();
        if self.typing_hex {
            match letter {
                '\u{8}' => {
                    self.hex.pop();
                }
                // Ctrl+V.
                '\u{16}' => {
                    if let Some(color) = colour(&pasted()) {
                        self.hex = format!("{color:06x}");
                        self.entered();
                    }
                }
                c if c.is_ascii_hexdigit() && self.hex.len() < 6 => {
                    self.hex.push(c.to_ascii_lowercase());
                    self.entered();
                }
                _ => {}
            }
        } else if let Some(name) = &mut self.name {
            match letter {
                '\u{8}' => {
                    name.pop();
                }
                '\u{16}' => *name = themes::tidy_name(&format!("{name}{}", pasted())),
                c if !c.is_control() => {
                    // Tidied without trimming, so a space between words stays.
                    let fits = c.is_alphanumeric() || matches!(c, ' ' | '-' | '_');
                    if fits && name.chars().count() < 24 {
                        name.push(c);
                    }
                }
                _ => {}
            }
        }
    }

    fn wants(&mut self) -> Option<RECT> {
        let place = self.place();
        let size = (place.right - place.left, place.bottom - place.top);
        (std::mem::replace(&mut self.size, size) != size).then_some(place)
    }
}

/// Asks for a theme file, away from the dock since the dialog waits, then has
/// the dock wear it.
fn import() {
    std::thread::spawn(|| {
        let none = std::ptr::null_mut();
        let Some(path) = themes::open_dialog(none) else {
            return;
        };
        match themes::read(&path) {
            Ok(theme) => {
                keep_a_copy(&path, theme);
                if let Ok(mut picked) = PICKED.lock() {
                    *picked = Some(theme);
                }
                dock::ask_for_themes();
            }
            Err(text) => themes::tell(none, &text),
        }
    });
}

/// An imported theme joins the user's own, if there is room for it.
fn keep_a_copy(path: &std::path::Path, theme: Theme) {
    let name = path.file_stem().map(|n| n.to_string_lossy().into_owned());
    if let Some(name) = name
        && themes::own().len() < themes::MOST_OWN
    {
        let _ = themes::keep(&name, theme);
    }
}

fn export(theme: Theme) {
    std::thread::spawn(move || {
        let none = std::ptr::null_mut();
        let Some(path): Option<PathBuf> = themes::save_dialog(none) else {
            return;
        };
        if let Err(err) = themes::write(&path, theme) {
            themes::tell(none, &format!("The theme could not be saved: {err}"));
        }
    });
}

/// Opens beside the pill, or closes if open. An imported theme is put on first.
pub fn toggle(look: Look) {
    let picked = PICKED.lock().ok().and_then(|mut p| p.take());
    if picked.is_none() && panel::close(Kind::Themes) {
        return;
    }
    let before = look;
    let look = picked.map_or(look, |theme| theme.apply(look));
    if picked.is_some() {
        dock::wear(look);
    }
    let mut view = Themes {
        look,
        before,
        part: Part::Background,
        hsv: (0.0, 0.0, 0.0),
        hex: String::new(),
        typing_hex: false,
        name: None,
        own: themes::own(),
        message: String::new(),
        size: (0, 0),
        hits: Vec::new(),
    };
    view.follow();
    let place = view.place();
    view.size = (place.right - place.left, place.bottom - place.top);
    panel::show(Kind::Themes, Box::new(view), place);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_survives_the_picker() {
        for color in [
            0x00_0000, 0xFF_FFFF, 0x22_1E2E, 0x3A_1E2E, 0xF4_F1EC, 0xFF_0000, 0x00_FF00, 0x00_00FF,
            0x80_7F01,
        ] {
            assert_eq!(color_of(hsv_of(color)), color, "{color:06x}");
        }
        assert_eq!(color_of((120.0, 1.0, 1.0)), 0x00_FF00);
    }

    #[test]
    fn a_drag_stays_inside_its_track() {
        assert_eq!(along(-50, 10, 100), 0.0);
        assert_eq!(along(500, 10, 100), 1.0);
        assert_eq!(along(10, 10, 100), 0.0);
        assert_eq!(along(109, 10, 100), 1.0);
    }
}
