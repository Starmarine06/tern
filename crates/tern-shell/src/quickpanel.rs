//! The panel behind the network, sound and battery icons: volume, brightness,
//! where the sound goes, and buttons the user can add to and take away.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_NODEREFERENCELINKS,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use tern_win::{apps, outputs, radios, screen};

use crate::dock::{self, ui};
use crate::look::Look;
use crate::paint::{Area, Canvas};
use crate::panel::{self, After, Kind, View};
use crate::tiles::{self, Act, KNOWN, Switch, Tile};
use crate::{place, quicklinks, toggles, tray};

const WORDS: &str = "Segoe UI";
const SYMBOLS: &str = "Segoe Fluent Icons";
const WIDE: i32 = 344;
const PAD: i32 = 14;
const SLIDER: i32 = 40;
const TILE: i32 = 60;
const ACROSS: usize = 4;
const LINE: i32 = 32;
const LABEL: i32 = 24;
const FOOT: i32 = 46;

const VOLUME: usize = 1;
const MUTE: usize = 2;
const BRIGHTNESS: usize = 3;
const OUTPUTS: usize = 4;
const EDIT: usize = 5;
const SETTINGS: usize = 6;
const ADD_FILE: usize = 7;
const THEMES: usize = 8;
const OUTPUT: usize = 100;
const SHOWN: usize = 200;
const SPARE: usize = 300;

/// What Wi-Fi and Bluetooth say, asked away from the dock.
#[derive(Clone, Copy)]
struct Radios {
    wifi: Option<bool>,
    bluetooth: Option<bool>,
}

static RADIOS: Mutex<Radios> = Mutex::new(Radios {
    wifi: None,
    bluetooth: None,
});
static WINDOW: AtomicIsize = AtomicIsize::new(0);

fn radios_now() -> Radios {
    RADIOS.lock().map_or(
        Radios {
            wifi: None,
            bluetooth: None,
        },
        |r| *r,
    )
}

/// Does `act` away from the dock, then asks the radios again and shows them.
fn ask_radios(act: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        act();
        let now = Radios {
            wifi: radios::is_on(radios::Kind::Wifi),
            bluetooth: radios::is_on(radios::Kind::Bluetooth),
        };
        if let Ok(mut held) = RADIOS.lock() {
            *held = now;
        }
        let window = WINDOW.load(Ordering::Relaxed) as HWND;
        // SAFETY: a window that has gone takes no message.
        unsafe { PostMessageW(window, panel::WM_REFRESH, 0, 0) };
    });
}

fn expect_radios(change: impl FnOnce(&mut Radios)) {
    if let Ok(mut held) = RADIOS.lock() {
        change(&mut held);
    }
}

/// Whether the switch is on, or `None` if this PC has nothing to switch.
fn state(switch: Switch) -> Option<bool> {
    let radios = radios_now();
    match switch {
        Switch::Wifi => radios.wifi,
        Switch::Bluetooth => radios.bluetooth,
        Switch::Airplane => {
            let any = radios.wifi.is_some() || radios.bluetooth.is_some();
            any.then(|| radios.wifi != Some(true) && radios.bluetooth != Some(true))
        }
        Switch::Night => Some(toggles::night()),
        Switch::Dark => Some(toggles::dark()),
        // Lit while the microphone is listening.
        Switch::Mic => apps::microphone_muted().map(|muted| !muted),
        Switch::Awake => Some(toggles::awake()),
        Switch::Power => Some(toggles::power() != toggles::Power::Balanced),
    }
}

fn flip(switch: Switch) {
    let Some(on) = state(switch) else {
        return;
    };
    let wanted = !on;
    match switch {
        Switch::Wifi => {
            expect_radios(|r| r.wifi = Some(wanted));
            ask_radios(move || {
                radios::set(radios::Kind::Wifi, wanted);
            });
        }
        Switch::Bluetooth => {
            expect_radios(|r| r.bluetooth = Some(wanted));
            ask_radios(move || {
                radios::set(radios::Kind::Bluetooth, wanted);
            });
        }
        Switch::Airplane => {
            expect_radios(|r| {
                r.wifi = r.wifi.map(|_| !wanted);
                r.bluetooth = r.bluetooth.map(|_| !wanted);
            });
            ask_radios(move || {
                radios::set(radios::Kind::Wifi, !wanted);
                radios::set(radios::Kind::Bluetooth, !wanted);
            });
        }
        Switch::Night => {
            toggles::set_night(wanted);
        }
        Switch::Dark => toggles::set_dark(wanted),
        Switch::Mic => apps::mute_microphone(!wanted),
        Switch::Awake => toggles::set_awake(wanted),
        Switch::Power => {
            toggles::set_power(toggles::power().next());
        }
    }
}

/// Asks for a file and puts it among the buttons. On a thread of its own: the
/// dialog waits, and the panel has closed by then.
fn add_file() {
    std::thread::spawn(|| {
        let filter = tray::wide("Anything\0*.*\0");
        let title = tray::wide("Add a button for a file or program");
        let mut file = [0u16; 260];
        // SAFETY: every string and the buffer outlive the dialog, which is modal.
        let chosen = unsafe {
            let mut names: OPENFILENAMEW = std::mem::zeroed();
            names.lStructSize = size_of::<OPENFILENAMEW>() as u32;
            names.lpstrFilter = filter.as_ptr();
            names.lpstrFile = file.as_mut_ptr();
            names.nMaxFile = file.len() as u32;
            names.lpstrTitle = title.as_ptr();
            names.Flags =
                OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_NODEREFERENCELINKS;
            GetOpenFileNameW(&mut names) != 0
        };
        if !chosen {
            return;
        }
        let end = file.iter().position(|&c| c == 0).unwrap_or(file.len());
        let path = PathBuf::from(String::from_utf16_lossy(&file[..end]));
        let mut kept = tiles::load();
        let tile = Tile::Own(path);
        if !kept.contains(&tile) && kept.len() < tiles::MOST {
            kept.push(tile);
            tiles::save(&kept);
        }
    });
}

struct Quick {
    look: Look,
    volume: Option<(u32, bool)>,
    brightness: Option<u32>,
    outputs: Vec<outputs::Output>,
    /// Whether the list of outputs is open.
    listing: bool,
    tiles: Vec<Tile>,
    editing: bool,
    size: (i32, i32),
    hits: Vec<(Area, usize)>,
}

/// How far along a slider's track `x` is, in percent.
fn percent(x: i32, track: Area) -> u32 {
    ((x - track.x) * 100 / track.w.max(1)).clamp(0, 100) as u32
}

fn rows(count: usize) -> i32 {
    count.div_ceil(ACROSS) as i32
}

impl Quick {
    fn tall(&self) -> i32 {
        let sliders = i32::from(self.volume.is_some()) + i32::from(self.brightness.is_some());
        let mut tall = 8 + SLIDER * sliders;
        if !self.outputs.is_empty() {
            tall += LINE;
            if self.listing {
                tall += LINE * self.outputs.len() as i32;
            }
        }
        tall += 6 + TILE * rows(self.tiles.len());
        if self.editing {
            // The spare ones, and the one that adds a file.
            tall += LABEL * 2 + TILE * rows(tiles::spare(&self.tiles).len() + 1);
        }
        tall + FOOT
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

    fn track(&self, id: usize) -> Option<Area> {
        self.hits.iter().find(|h| h.1 == id).map(|h| h.0)
    }

    /// An icon, a track filled to `level`, and the number.
    fn slider(&mut self, canvas: &Canvas, y: i32, id: usize, level: u32, symbol: &str) {
        let look = self.look;
        let pad = ui(PAD);
        let icon = Area {
            x: pad,
            y,
            w: ui(28),
            h: ui(SLIDER),
        };
        canvas.text(icon, symbol, SYMBOLS, ui(16), look.ink(230));
        if id == VOLUME {
            self.hits.push((icon, MUTE));
        }
        let track = Area {
            x: pad + ui(38),
            y,
            w: canvas.width - pad * 2 - ui(78),
            h: ui(SLIDER),
        };
        self.hits.push((track, id));
        let line = Area {
            y: y + (ui(SLIDER) - ui(4)) / 2,
            h: ui(4),
            ..track
        };
        canvas.fill(line, ui(2), look.ink(50));
        let full = track.w * level as i32 / 100;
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
        // White, except on a light surface where it would be lost.
        let knob_color = if look.is_light() {
            look.accent()
        } else {
            0xFFFF_FFFF
        };
        canvas.fill(knob, ui(7), knob_color);
        let number = Area {
            x: track.x + track.w + ui(8),
            y,
            w: ui(32),
            h: ui(SLIDER),
        };
        canvas.text(number, &level.to_string(), WORDS, ui(12), look.ink(200));
    }

    /// One square button. `cross` marks it as one to take away.
    fn tile(
        &mut self,
        canvas: &Canvas,
        at: Area,
        id: usize,
        tile: &Tile,
        hover: bool,
        cross: bool,
    ) {
        let look = self.look;
        let (symbol, mut label, on) = match tile {
            Tile::Known(n) => {
                let known = &KNOWN[*n];
                let on = match known.act {
                    Act::Switch(switch) => state(switch),
                    _ => Some(false),
                };
                (known.symbol, known.label.to_owned(), on)
            }
            Tile::Own(path) => {
                let name = path.file_stem().map(|n| n.to_string_lossy().into_owned());
                ("\u{E8A7}", name.unwrap_or_default(), Some(false))
            }
        };
        if matches!(tile, Tile::Known(n) if matches!(KNOWN[*n].act, Act::Switch(Switch::Power))) {
            label = toggles::power().name().to_owned();
        }
        let lit = !self.editing && on == Some(true);
        let fill = match (lit, hover) {
            (true, _) => look.accent(),
            (false, true) => look.ink(40),
            (false, false) => look.ink(18),
        };
        self.hits.push((at, id));
        canvas.fill(at, look.corner(ui(9)), fill);
        // Faded if this PC has no such thing.
        let strength = if on.is_none() { 90 } else { 240 };
        let ink = if lit {
            look.on_accent()
        } else {
            look.ink(strength)
        };
        canvas.text(Area { h: ui(34), ..at }, symbol, SYMBOLS, ui(16), ink);
        let under = Area {
            x: at.x + ui(2),
            y: at.y + ui(31),
            w: at.w - ui(4),
            h: ui(20),
        };
        canvas.text(under, &label, WORDS, ui(10), ink);
        if cross {
            let mark = Area {
                x: at.x + at.w - ui(18),
                y: at.y + ui(2),
                w: ui(16),
                h: ui(16),
            };
            canvas.fill(mark, ui(8), 0xFFC4_2B1C);
            canvas.text(mark, "\u{E711}", SYMBOLS, ui(7), 0xFFFF_FFFF);
        }
    }

    fn cell(&self, canvas: &Canvas, y: i32, n: usize) -> Area {
        let each = (canvas.width - ui(PAD) * 2) / ACROSS as i32;
        Area {
            x: ui(PAD) + each * (n % ACROSS) as i32 + ui(2),
            y: y + ui(TILE) * (n / ACROSS) as i32 + ui(2),
            w: each - ui(4),
            h: ui(TILE) - ui(4),
        }
    }

    fn press(&mut self, tile: &Tile) -> After {
        let known = match tile {
            Tile::Own(path) => {
                dock::launch(path);
                return After::Close;
            }
            Tile::Known(n) => &KNOWN[*n],
        };
        match known.act {
            Act::Switch(switch) => {
                flip(switch);
                return After::Stay;
            }
            Act::Keys(keys) => dock::press(keys),
            Act::Open(what) => dock::launch(Path::new(what)),
            Act::Networks => {
                dock::ask_for_wifi();
            }
            Act::Themes => {
                dock::ask_for_themes();
            }
            Act::Lock => {
                let _ = Command::new("rundll32.exe")
                    .arg("user32.dll,LockWorkStation")
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn();
            }
            // The same as Sleep under Start's right click.
            Act::Sleep => quicklinks::perform(104),
            Act::ScreenOff => toggles::screen_off(),
        }
        After::Close
    }
}

impl View for Quick {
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
        let row = |y, h| Area {
            x: pad,
            y,
            w: canvas.width - pad * 2,
            h,
        };
        let mut y = ui(8);
        if let Some((level, muted)) = self.volume {
            let symbol = if muted { "\u{E74F}" } else { "\u{E995}" };
            self.slider(canvas, y, VOLUME, level, symbol);
            y += ui(SLIDER);
        }
        if let Some(level) = self.brightness {
            self.slider(canvas, y, BRIGHTNESS, level, "\u{E706}");
            y += ui(SLIDER);
        }
        if !self.outputs.is_empty() {
            let line = row(y, ui(LINE - 4));
            self.hits.push((line, OUTPUTS));
            let lit = hover == Some(OUTPUTS);
            canvas.fill(
                line,
                look.corner(ui(7)),
                look.ink(if lit { 30 } else { 12 }),
            );
            let name = self
                .outputs
                .iter()
                .find(|o| o.current)
                .map_or("Choose where sound goes", |o| o.name.as_str());
            let words = Area {
                x: line.x + ui(10),
                w: line.w - ui(40),
                ..line
            };
            canvas.words(words, name, WORDS, ui(11), look.ink(220));
            let arrow = Area {
                x: line.x + line.w - ui(30),
                w: ui(26),
                ..line
            };
            let symbol = if self.listing { "\u{E70E}" } else { "\u{E70D}" };
            canvas.text(arrow, symbol, SYMBOLS, ui(9), look.ink(200));
            y += ui(LINE);
            if self.listing {
                for (n, output) in self.outputs.iter().enumerate() {
                    let line = row(y, ui(LINE - 4));
                    self.hits.push((line, OUTPUT + n));
                    if hover == Some(OUTPUT + n) {
                        canvas.fill(line, look.corner(ui(7)), look.ink(30));
                    }
                    if output.current {
                        let tick = Area { w: ui(28), ..line };
                        canvas.text(tick, "\u{E73E}", SYMBOLS, ui(11), look.accent());
                    }
                    let words = Area {
                        x: line.x + ui(30),
                        w: line.w - ui(34),
                        ..line
                    };
                    canvas.words(words, &output.name, WORDS, ui(11), look.ink(220));
                    y += ui(LINE);
                }
            }
        }
        y += ui(6);
        let shown = self.tiles.clone();
        for (n, tile) in shown.iter().enumerate() {
            let at = self.cell(canvas, y, n);
            let id = SHOWN + n;
            self.tile(canvas, at, id, tile, hover == Some(id), self.editing);
        }
        y += ui(TILE) * rows(shown.len());
        if self.editing {
            canvas.words(row(y, ui(LABEL)), "Add", WORDS, ui(11), look.ink(160));
            y += ui(LABEL);
            let spare = tiles::spare(&shown);
            for (n, tile) in spare.iter().enumerate() {
                let at = self.cell(canvas, y, n);
                let id = SPARE + n;
                self.tile(canvas, at, id, tile, hover == Some(id), false);
            }
            let at = self.cell(canvas, y, spare.len());
            self.hits.push((at, ADD_FILE));
            let lit = hover == Some(ADD_FILE);
            canvas.fill(at, look.corner(ui(9)), look.ink(if lit { 40 } else { 18 }));
            let ink = look.ink(240);
            canvas.text(Area { h: ui(34), ..at }, "\u{E710}", SYMBOLS, ui(16), ink);
            let under = Area {
                y: at.y + ui(31),
                h: ui(20),
                ..at
            };
            canvas.text(under, "File or app", WORDS, ui(10), ink);
            y += ui(TILE) * rows(spare.len() + 1);
            let hint = row(y, ui(LABEL));
            canvas.words(
                hint,
                "Press \u{2715} to take a button away.",
                WORDS,
                ui(10),
                look.ink(140),
            );
        }
        let foot = canvas.height - ui(FOOT - 6);
        let gear = Area {
            x: canvas.width - pad - ui(36),
            y: foot,
            w: ui(36),
            h: ui(32),
        };
        let edit = Area {
            x: pad,
            y: foot,
            w: canvas.width - pad * 2 - ui(88),
            h: ui(32),
        };
        let paint = Area {
            x: gear.x - ui(44),
            ..gear
        };
        for (at, id) in [(edit, EDIT), (paint, THEMES), (gear, SETTINGS)] {
            self.hits.push((at, id));
            let lit = hover == Some(id);
            canvas.fill(at, look.corner(ui(8)), look.ink(if lit { 40 } else { 18 }));
        }
        let words = if self.editing {
            "Done"
        } else {
            "Add or remove buttons"
        };
        canvas.text(edit, words, WORDS, ui(12), look.ink(240));
        canvas.text(paint, "\u{E790}", SYMBOLS, ui(14), look.ink(240));
        canvas.text(gear, "\u{E713}", SYMBOLS, ui(14), look.ink(240));
    }

    fn hits(&self) -> &[(Area, usize)] {
        &self.hits
    }

    fn slides(&self, id: usize) -> bool {
        matches!(id, VOLUME | BRIGHTNESS)
    }

    fn choose(&mut self, id: usize, x: i32) -> After {
        match id {
            VOLUME => {
                if let Some(track) = self.track(VOLUME) {
                    let level = percent(x, track);
                    apps::set_volume(level);
                    self.volume = Some((level, false));
                }
            }
            MUTE => {
                if let Some((level, muted)) = self.volume {
                    apps::set_mute(!muted);
                    self.volume = Some((level, !muted));
                }
            }
            BRIGHTNESS => {
                if let Some(track) = self.track(BRIGHTNESS) {
                    let level = percent(x, track);
                    screen::set_brightness(level);
                    self.brightness = Some(level);
                }
            }
            OUTPUTS => self.listing = !self.listing,
            EDIT => self.editing = !self.editing,
            THEMES => {
                dock::ask_for_themes();
                return After::Close;
            }
            SETTINGS => {
                dock::launch(Path::new("ms-settings:"));
                return After::Close;
            }
            ADD_FILE => {
                add_file();
                return After::Close;
            }
            OUTPUT..SHOWN => {
                if let Some(output) = self.outputs.get(id - OUTPUT) {
                    outputs::choose(&output.id);
                    self.outputs = outputs::list();
                    self.volume = apps::volume();
                    self.listing = false;
                }
            }
            SHOWN..SPARE => {
                let n = id - SHOWN;
                if let Some(tile) = self.tiles.get(n).cloned() {
                    if !self.editing {
                        return self.press(&tile);
                    }
                    self.tiles.remove(n);
                    tiles::save(&self.tiles);
                }
            }
            _ => {
                let spare = tiles::spare(&self.tiles);
                let tile = id.checked_sub(SPARE).and_then(|n| spare.get(n));
                if let Some(tile) = tile
                    && self.tiles.len() < tiles::MOST
                {
                    self.tiles.push(tile.clone());
                    tiles::save(&self.tiles);
                }
            }
        }
        After::Stay
    }

    fn opened(&mut self, window: HWND) {
        WINDOW.store(window as isize, Ordering::Relaxed);
    }

    fn wants(&mut self) -> Option<RECT> {
        let place = self.place();
        let size = (place.right - place.left, place.bottom - place.top);
        (std::mem::replace(&mut self.size, size) != size).then_some(place)
    }
}

/// Opens beside the pill, or closes if open.
pub fn toggle(look: Look) {
    if panel::close(Kind::Quick) {
        return;
    }
    let mut view = Quick {
        look,
        volume: apps::volume(),
        brightness: screen::brightness(),
        outputs: outputs::list(),
        listing: false,
        tiles: tiles::load(),
        editing: false,
        size: (0, 0),
        hits: Vec::new(),
    };
    let place = view.wants().unwrap_or_else(|| view.place());
    panel::show(Kind::Quick, Box::new(view), place);
    ask_radios(|| {});
}
